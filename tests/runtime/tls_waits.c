/* A blocking reader can miss a change between checking for a byte and entering poll.
 * Stop the reader there. Neither the handoff nor the returned byte makes the socket readable. */
#if defined(__linux__) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE 1
#endif
#include <assert.h>
#include <poll.h>
#include <pthread.h>
#include <sched.h>
#include <stdatomic.h>
#include <unistd.h>

static _Thread_local int reader;
static atomic_int registered, hold;
static atomic_int wake_fd;

static int wait_at_poll(struct pollfd* fds, nfds_t count, int timeout) {
    if (reader) {
        assert(count == 2 && timeout > 30000);
        atomic_store(&wake_fd, fds[1].fd);
        atomic_store(&registered, 1);
        while (atomic_load(&hold)) {
            sched_yield();
        }
    }
    return poll(fds, count, timeout);
}

#define poll(fds, count, timeout) wait_at_poll(fds, count, timeout)
#include "runtime.c"
#undef poll

typedef struct {
    int64_t handle;
    enum { HANDOFF, RETURN_BYTE, CLOSE } test;
} Read;

static void* receive(void* raw) {
    Read* read = raw;
    char* text = NULL;
    int64_t len = 0;
    reader = 1;
    if (read->test == HANDOFF) {
        assert(aic_rt_net_tcp_recv_exact(read->handle, 1, 60000, &text, &len) == 8);
    } else if (read->test == RETURN_BYTE) {
        assert(aic_rt_tls_recv(read->handle, 1, 60000, &text, &len) == 0);
        assert(len == 1 && text[0] == 'z');
    } else {
        assert(aic_rt_tls_recv_exact(read->handle, 2, 60000, &text, &len) == 6);
    }
    free(text);
    return NULL;
}

static pthread_t start(Read* read) {
    pthread_t thread;
    atomic_store(&registered, 0);
    atomic_store(&hold, read->test != HANDOFF);
    assert(pthread_create(&thread, NULL, receive, read) == 0);
    while (!atomic_load(&registered)) {
        sched_yield();
    }
    return thread;
}

static void* handshake(void* peer) {
    assert(SSL_connect(peer) == 1);
    return NULL;
}

int main(void) {
    alarm(30);
    int pair[2];
    int64_t tcp, tls, op, sent;
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
    assert(aic_rt_net_alloc_handle(pair[0], AIC_RT_NET_KIND_TCP_STREAM, &tcp) == 0);
    Read old = {tcp, HANDOFF};
    pthread_t thread = start(&old);
    {
        AIC_RT_USE_SOCKET(slot, tcp);
        assert(aic_rt_net_socket_give_away(slot));
    }
    assert(pthread_join(thread, NULL) == 0);
    /* The former TCP reader stopped without shutting down the socket. */
    assert(send(pair[1], "x", 1, 0) == 1);
    char byte;
    assert(recv(pair[0], &byte, 1, 0) == 1 && byte == 'x');

    SSL_CTX* server = SSL_CTX_new(TLS_server_method());
    SSL_CTX* client = SSL_CTX_new(TLS_client_method());
    EVP_PKEY* key = EVP_PKEY_Q_keygen(NULL, NULL, "EC", "P-256");
    X509* cert = X509_new();
    assert(key && cert && server && client);
    X509_gmtime_adj(X509_getm_notBefore(cert), 0);
    X509_gmtime_adj(X509_getm_notAfter(cert), 3600);
    assert(X509_set_pubkey(cert, key) && X509_sign(cert, key, EVP_sha256()) > 0);
    assert(SSL_CTX_use_certificate(server, cert) && SSL_CTX_use_PrivateKey(server, key));
    X509_free(cert);
    EVP_PKEY_free(key);
    SSL* ssl = SSL_new(server);
    SSL* peer = SSL_new(client);
    assert(ssl && peer && SSL_set_fd(ssl, pair[0]) && SSL_set_fd(peer, pair[1]));
    assert(pthread_create(&thread, NULL, handshake, peer) == 0);
    assert(SSL_accept(ssl) == 1 && pthread_join(thread, NULL) == 0);
    assert(aic_rt_net_alloc_handle(pair[0], AIC_RT_NET_KIND_TCP_STREAM, &tcp) == 0);
    {
        AIC_RT_USE_SOCKET(slot, tcp);
        assert(aic_rt_tls_adopt(ssl, server, slot, &tls) == 0);
    }

    /* Leave the result of a completed async read unclaimed. */
    assert(aic_rt_tls_async_recv_submit(tls, 1, 60000, &op) == 0);
    assert(SSL_write(peer, "z", 1) == 1);
    {
        AIC_RT_USE_ASYNC_OP(done, op);
        assert(done);
        pthread_mutex_lock(&done->mutex);
        while (!done->done) {
            pthread_cond_wait(&done->cond, &done->mutex);
        }
        assert(!done->err_code && done->out_string_len == 1);
        pthread_mutex_unlock(&done->mutex);
    }
    Read returned = {tls, RETURN_BYTE};
    thread = start(&returned);
    assert(aic_rt_tls_send(tls, "a", 1, 1, &sent) == 0 && sent == 1);
    assert(SSL_read(peer, &byte, 1) == 1 && byte == 'a');
    /* The peer sends nothing else. Only dropping the result can wake the reader. */
    struct pollfd wake = {atomic_load(&wake_fd), POLLIN, 0};
    assert(poll(&wake, 1, 0) == 0);
    assert(aic_rt_async_op_end(op) == 0);
    assert(poll(&wake, 1, 0) == 1 && (wake.revents & POLLIN));
    atomic_store(&hold, 0);
    assert(pthread_join(thread, NULL) == 0);

    Read last = {tls, CLOSE};
    thread = start(&last);
    assert(aic_rt_tls_close(tls) == 0);
    atomic_store(&hold, 0);
    assert(pthread_join(thread, NULL) == 0);
    assert(aic_rt_tls_async_shutdown() == 0);
    SSL_free(peer);
    SSL_CTX_free(client);
    assert(close(pair[1]) == 0);
    puts("readers woke without another byte");
    return 0;
}
