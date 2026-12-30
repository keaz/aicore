/* A thread that waits for a socket sleeps until something happens (#748). The program counts
 * the calls of `poll`, so it finds a loop that looks again and again. Each wait has a limit of
 * a minute, so a thread that nobody wakes is found by the time. */
#if defined(__linux__) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE 1
#endif
#include <assert.h>
#include <errno.h>
#include <poll.h>
#include <stdatomic.h>
#include <unistd.h>

static atomic_int polls;
static atomic_int fail_pipes;

static int counted_poll(struct pollfd* fds, nfds_t count, int timeout) {
    atomic_fetch_add(&polls, 1);
    return poll(fds, count, timeout);
}

static int test_pipe(int ends[2]) {
    if (atomic_load(&fail_pipes)) {
        errno = EMFILE;
        return -1;
    }
    return pipe(ends);
}

#define poll(fds, count, timeout) counted_poll(fds, count, timeout)
#define pipe(ends) test_pipe(ends)
#include "runtime.c"

enum { LIMIT_MS = 60000, SOON_MS = 20000 };

typedef enum { READ, READ_EXACT, SEND, ACCEPT, RECEIVE_FROM } Call;

typedef struct {
    Call call;
    int64_t handle;
    int64_t error;
    char text[16];
    atomic_int is_over;
    pthread_t thread;
} Waiter;

static void* wait_in_call(void* raw) {
    Waiter* waiter = raw;
    char* text = NULL;
    char* from = NULL;
    int64_t len = 0, from_len = 0, other = 0;
    static char large[1 << 26]; /* more than the system holds for a connection */
    switch (waiter->call) {
        case READ:
            waiter->error = aic_rt_net_tcp_recv(waiter->handle, 8, LIMIT_MS, &text, &len);
            break;
        case READ_EXACT:
            waiter->error = aic_rt_net_tcp_recv_exact(waiter->handle, 4, LIMIT_MS, &text, &len);
            break;
        case SEND:
            /* The peer never reads. */
            waiter->error = aic_rt_net_tcp_send_timeout(
                waiter->handle, large, sizeof(large), sizeof(large), LIMIT_MS, &other
            );
            break;
        case ACCEPT:
            waiter->error = aic_rt_net_tcp_accept(waiter->handle, LIMIT_MS, &other);
            break;
        case RECEIVE_FROM:
            waiter->error = aic_rt_net_udp_recv_from(
                waiter->handle, 8, LIMIT_MS, &from, &from_len, &text, &len
            );
            break;
    }
    if (text != NULL) {
        memcpy(waiter->text, text, (size_t)len);
    }
    free(text);
    free(from);
    atomic_store(&waiter->is_over, 1);
    return NULL;
}

static AicNetSlot* slot_of(int64_t handle) {
    AicNetSlot* slot = (AicNetSlot*)aic_rt_slot_enter(&aic_rt_net_sockets, handle);
    assert(slot != NULL);
    (void)aic_rt_net_socket_leave(slot);
    return slot;
}

/* Returns when the thread has left the first read, which ends by itself, and sleeps. */
static void start(Waiter* waiter, Call call, int64_t handle) {
    memset(waiter, 0, sizeof(*waiter));
    waiter->call = call;
    waiter->handle = handle;
    AicNetSlot* slot = slot_of(handle);
    int before = atomic_load(&slot->news.waiting);
    assert(pthread_create(&waiter->thread, NULL, wait_in_call, waiter) == 0);
    while (atomic_load(&slot->news.waiting) == before) {
        assert(!atomic_load(&waiter->is_over));
        aic_rt_time_sleep_ms(1);
    }
}

static void finish(Waiter* waiter, int64_t error, const char* text, int64_t started_ms) {
    assert(pthread_join(waiter->thread, NULL) == 0);
    assert(waiter->error == error);
    assert(strcmp(waiter->text, text) == 0);
    assert(aic_rt_clock_monotonic_ms() - started_ms < SOON_MS);
}

typedef struct {
    int64_t handle;
    int peer;
} Stream;

/* A real connection, because a pair of local sockets ends in another way. */
static Stream stream(int64_t listener) {
    char* addr = NULL;
    int64_t len = 0;
    Stream made = {0, -1};
    int64_t client = 0, server = 0;
    assert(aic_rt_net_tcp_local_addr(listener, &addr, &len) == 0);
    assert(aic_rt_net_tcp_connect(addr, len, len, 5000, &client) == 0);
    assert(aic_rt_net_tcp_accept(listener, 5000, &server) == 0);
    made.handle = client;
    made.peer = dup(slot_of(server)->fd);
    assert(made.peer >= 0 && aic_rt_net_tcp_close(server) == 0);
    free(addr);
    return made;
}

static int64_t listen_local(void) {
    int64_t listener = 0;
    assert(aic_rt_net_tcp_listen("127.0.0.1:0", 11, 11, &listener) == 0);
    return listener;
}

static int64_t bind_local(void) {
    int64_t socket_handle = 0;
    assert(aic_rt_net_udp_bind("127.0.0.1:0", 11, 11, &socket_handle) == 0);
    return socket_handle;
}

static void sleeps_until_data(int64_t listener) {
    Waiter waiters[2];
    Stream quiet = stream(listener), exact = stream(listener);
    start(&waiters[0], READ, quiet.handle);
    start(&waiters[1], READ_EXACT, exact.handle);
    aic_rt_time_sleep_ms(50);
    int before = atomic_load(&polls);
    aic_rt_time_sleep_ms(500);
    assert(atomic_load(&polls) == before);
    int64_t now = aic_rt_clock_monotonic_ms();
    assert(send(quiet.peer, "data", 4, 0) == 4);
    finish(&waiters[0], 0, "data", now);
    assert(send(exact.peer, "ab", 2, 0) == 2);
    aic_rt_time_sleep_ms(20);
    assert(send(exact.peer, "cd", 2, 0) == 2);
    finish(&waiters[1], 0, "abcd", now);
    assert(aic_rt_net_tcp_close(quiet.handle) == 0 && close(quiet.peer) == 0);
    assert(aic_rt_net_tcp_close(exact.handle) == 0 && close(exact.peer) == 0);
}

/* Two threads wait for each socket, and the close wakes both. */
static void close_wakes(int64_t listener) {
    static const Call calls[] = {READ, READ_EXACT, SEND, ACCEPT, RECEIVE_FROM};
    for (size_t i = 0; i < sizeof(calls) / sizeof(calls[0]); ++i) {
        Call call = calls[i];
        Stream used = {0, -1};
        if (call == ACCEPT) {
            used.handle = listen_local();
        } else if (call == RECEIVE_FROM) {
            used.handle = bind_local();
        } else {
            used = stream(listener);
        }
        Waiter first, second;
        start(&first, call, used.handle);
        start(&second, call, used.handle);
        int64_t now = aic_rt_clock_monotonic_ms();
        int64_t closed = call == RECEIVE_FROM ? aic_rt_net_udp_close(used.handle)
                                              : aic_rt_net_tcp_close(used.handle);
        assert(closed == 0);
        finish(&first, 8, "", now);
        finish(&second, 8, "", now);
        if (used.peer >= 0) {
            assert(close(used.peer) == 0);
        }
    }
}

static void returned_bytes_wake(int64_t listener) {
    Stream used = stream(listener);
    Waiter reader;
    start(&reader, READ, used.handle);
    int64_t now = aic_rt_clock_monotonic_ms();
    assert(aic_rt_net_keep(used.handle, 0, "back", 4) == 0);
    finish(&reader, 0, "back", now);
    start(&reader, READ_EXACT, used.handle);
    assert(aic_rt_net_keep(used.handle, 0, "ba", 2) == 0);
    assert(aic_rt_net_keep(used.handle, 2, "ck", 2) == 0);
    finish(&reader, 0, "back", now);
    assert(aic_rt_net_tcp_close(used.handle) == 0 && close(used.peer) == 0);
}

typedef struct {
    int64_t handle;
    int rounds;
} Turns;

static void* take_turns(void* raw) {
    Turns* turns = raw;
    for (int i = 0; i < turns->rounds; ++i) {
        char* text = NULL;
        int64_t len = 0;
        assert(aic_rt_net_tcp_recv(turns->handle, 1, LIMIT_MS, &text, &len) == 0);
        assert(len == 1);
        free(text);
    }
    return NULL;
}

/* More sockets than groups, so a wake-up reaches threads that wait for something else. */
static void many_wake_ups(int64_t listener) {
    enum { COUNT = 40, ROUNDS = 100 };
    Stream used[COUNT];
    Turns turns[COUNT];
    pthread_t threads[COUNT];
    int64_t now = aic_rt_clock_monotonic_ms();
    for (int i = 0; i < COUNT; ++i) {
        used[i] = stream(listener);
        turns[i] = (Turns){used[i].handle, ROUNDS};
        assert(pthread_create(&threads[i], NULL, take_turns, &turns[i]) == 0);
    }
    aic_rt_time_sleep_ms(100);
    for (int round = 0; round < ROUNDS; ++round) {
        for (int i = 0; i < COUNT; ++i) {
            if ((round + i) % 4 == 0) {
                assert(send(used[i].peer, "x", 1, 0) == 1);
            } else {
                assert(aic_rt_net_keep(used[i].handle, round, "y", 1) == 0);
            }
        }
    }
    for (int i = 0; i < COUNT; ++i) {
        assert(pthread_join(threads[i], NULL) == 0);
        assert(aic_rt_net_tcp_close(used[i].handle) == 0 && close(used[i].peer) == 0);
    }
    assert(aic_rt_clock_monotonic_ms() - now < LIMIT_MS);
}

int main(void) {
    int64_t listener = listen_local();
    /* Without a pipe, a thread looks again after a short time. */
    atomic_store(&fail_pipes, 1);
    close_wakes(listener);
    returned_bytes_wake(listener);
    for (int i = 0; i < AIC_RT_NET_WAIT_GROUPS; ++i) {
        assert(!aic_rt_net_wait_groups[i].is_open);
    }
    atomic_store(&fail_pipes, 0);

    sleeps_until_data(listener);
    close_wakes(listener);
    returned_bytes_wake(listener);
    many_wake_ups(listener);
    for (int i = 0; i < AIC_RT_NET_WAIT_GROUPS; ++i) {
        assert(aic_rt_net_wait_groups[i].sleeping == 0);
        assert(!aic_rt_net_wait_groups[i].is_woken);
    }
    assert(aic_rt_net_tcp_close(listener) == 0);
    puts("every thread woke");
    return 0;
}
