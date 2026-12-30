/* 10,000 connections without TLS and 10,000 with TLS wait in one process for their next bytes
 * (#753). One thread waits for all of them, and it sleeps. The connections are pairs of local
 * sockets, so the test needs no ports. It writes the memory for each connection to stderr. */
#if defined(__linux__) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE 1
#endif
#include <assert.h>
#include <poll.h>
#include <pthread.h>
#include <stdatomic.h>
#include <sys/resource.h>
#if defined(__linux__)
#include <sys/epoll.h>
#elif defined(__APPLE__)
#include <mach/mach.h>
#include <sys/event.h>
#endif

static atomic_int waits;
static atomic_int threads;

static int counted(void) {
    return atomic_fetch_add(&waits, 1) * 0;
}

static int test_create(pthread_t* t, const pthread_attr_t* a, void* (*run)(void*), void* arg) {
    atomic_fetch_add(&threads, 1);
    return pthread_create(t, a, run, arg);
}

#define pthread_create test_create
#define poll(p, n, t) (counted() + (poll)(p, n, t))
#if defined(__linux__)
#define epoll_wait(q, e, n, t) (counted() + (epoll_wait)(q, e, n, t))
#elif defined(__APPLE__)
#define kevent(q, c, n, e, m, t) (((n) > 0 ? 0 : counted()) + (kevent)(q, c, n, e, m, t))
#endif
#include "runtime.c"
#undef pthread_create

enum { count = 10000, step = 100, helpers = 4 };

typedef struct {
    int peer;
    int64_t handle;
    int64_t op;
    SSL* ssl; /* the other end of a connection with TLS that gets bytes later */
} Connection;

static Connection plain[count], secure[count];
static SSL_CTX* client;
static int64_t server;

static double memory(void) {
#if defined(__APPLE__)
    task_vm_info_data_t info;
    mach_msg_type_number_t size = TASK_VM_INFO_COUNT;
    assert(task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&info, &size) == 0);
    return (double)info.phys_footprint;
#else
    long pages = 0;
    FILE* file = fopen("/proc/self/statm", "r");
    assert(file != NULL && fscanf(file, "%*d %ld", &pages) == 1 && fclose(file) == 0);
    return (double)pages * (double)sysconf(_SC_PAGESIZE);
#endif
}

static void connect_pair(Connection* c) {
    int pair[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
    c->peer = pair[1];
    assert(aic_rt_net_alloc_handle(pair[0], AIC_RT_NET_KIND_TCP_STREAM, &c->handle) == 0);
}

/* A certificate for the server that it signed itself, and its key, both as PEM. */
static void make_server(void) {
    EVP_PKEY* key = EVP_PKEY_Q_keygen(NULL, NULL, "EC", "P-256");
    X509* certificate = X509_new();
    assert(key != NULL && certificate != NULL);
    X509_gmtime_adj(X509_getm_notBefore(certificate), 0);
    X509_gmtime_adj(X509_getm_notAfter(certificate), 3600);
    X509_set_pubkey(certificate, key);
    assert(X509_sign(certificate, key, EVP_sha256()) > 0);
    BIO* bio = BIO_new(BIO_s_mem());
    char* text = NULL;
    assert(PEM_write_bio_X509(bio, certificate) == 1);
    long certificate_len = BIO_get_mem_data(bio, &text);
    assert(PEM_write_bio_PrivateKey(bio, key, NULL, NULL, 0, NULL, NULL) == 1);
    long len = BIO_get_mem_data(bio, &text);
    assert(aic_rt_tls_server_new(text, certificate_len, certificate_len, text + certificate_len,
               len - certificate_len, len - certificate_len, 0, "", 0, 0, 0, &server) == 0);
    BIO_free(bio);
    X509_free(certificate);
    EVP_PKEY_free(key);
}

static void* run_clients(void* arg) {
    for (int i = (int)(intptr_t)arg; i < count; i += helpers) {
        SSL* ssl = SSL_new(client);
        assert(SSL_set_fd(ssl, secure[i].peer) == 1);
        assert(SSL_connect(ssl) == 1);
        if (i % step == 0) {
            secure[i].ssl = ssl;
        } else {
            SSL_free(ssl);
        }
    }
    return NULL;
}

static void* run_servers(void* arg) {
    for (int i = (int)(intptr_t)arg; i < count; i += helpers) {
        int64_t handle = 0;
        assert(aic_rt_tls_server_accept(server, secure[i].handle, 60000, &handle) == 0);
        secure[i].handle = handle;
    }
    return NULL;
}

int main(void) {
    struct rlimit files;
    assert(getrlimit(RLIMIT_NOFILE, &files) == 0);
    files.rlim_cur = 4 * count + 200;
    if (setrlimit(RLIMIT_NOFILE, &files) != 0) {
        fprintf(stderr, "this test needs %d open files\n", 4 * count + 200);
        return 1;
    }
    int64_t set = 0;
    assert(aic_rt_net_async_set_new(&set) == 0);

    double before = memory();
    for (int i = 0; i < count; ++i) {
        connect_pair(&plain[i]);
        assert(aic_rt_net_async_recv_submit(plain[i].handle, 100, 600000, &plain[i].op) == 0);
        assert(aic_rt_net_async_set_add(set, plain[i].op, i) == 0);
    }
    double after = memory();
    fprintf(stderr, "bytes for a connection without TLS: %.0f\n", (after - before) / count);

    make_server();
    client = SSL_CTX_new(TLS_client_method());
    for (int i = 0; i < count; ++i) {
        connect_pair(&secure[i]);
    }
    pthread_t helper[2 * helpers];
    for (int i = 0; i < helpers; ++i) {
        assert(pthread_create(&helper[2 * i], NULL, run_clients, (void*)(intptr_t)i) == 0);
        assert(pthread_create(&helper[2 * i + 1], NULL, run_servers, (void*)(intptr_t)i) == 0);
    }
    for (int i = 0; i < 2 * helpers; ++i) {
        assert(pthread_join(helper[i], NULL) == 0);
    }
    for (int i = 0; i < count; ++i) {
        assert(aic_rt_tls_async_recv_submit(secure[i].handle, 100, 600000, &secure[i].op) == 0);
        assert(aic_rt_net_async_set_add(set, secure[i].op, count + i) == 0);
    }
    fprintf(stderr, "bytes for a connection with TLS: %.0f\n", (memory() - after) / count);

    int64_t active = 0, secure_active = 0;
    assert(aic_rt_net_async_pressure(&active, NULL, NULL, NULL) == 0);
    assert(aic_rt_tls_async_pressure(&secure_active, NULL, NULL, NULL) == 0);
    assert(active == count && secure_active == count);
    assert(atomic_load(&threads) == 1);
    int64_t key = 0;
    assert(aic_rt_net_async_set_next(set, 200, &key) == 4);
    int quiet = atomic_load(&waits);
    assert(aic_rt_net_async_set_next(set, 300, &key) == 4);
    assert(atomic_load(&waits) - quiet <= 4);

    int64_t start = aic_rt_time_monotonic_ms();
    for (int i = 0; i < 2 * count; i += step) {
        Connection* c = i < count ? &plain[i] : &secure[i - count];
        char byte = (char)(i / step);
        if (c->ssl != NULL) {
            assert(SSL_write(c->ssl, &byte, 1) == 1);
        } else {
            assert(send(c->peer, &byte, 1, 0) == 1);
        }
        assert(aic_rt_net_async_set_next(set, 10000, &key) == 0 && key == i);
        char* data = NULL;
        int64_t len = 0;
        assert((c->ssl != NULL ? aic_rt_tls_async_wait_string : aic_rt_net_async_wait_string)(
                   c->op, 0, &data, &len) == 0);
        assert(len == 1 && data[0] == byte);
        free(data);
    }
    fprintf(stderr, "ms for %d results: %lld\n", 2 * count / step,
        (long long)(aic_rt_time_monotonic_ms() - start));

    for (int i = 0; i < count; ++i) {
        assert(aic_rt_net_tcp_close(plain[i].handle) == 0);
        SSL_free(secure[i].ssl);
        assert(aic_rt_tls_close(secure[i].handle) == 0);
    }
    for (int i = 0; i < 2 * count - 2 * count / step; ++i) {
        assert(aic_rt_net_async_set_next(set, 10000, &key) == 0);
    }
    assert(aic_rt_net_async_set_next(set, 0, &key) == 1);
    assert(atomic_load(&threads) == 1);
    puts("one thread for 20000 connections");
    return 0;
}
