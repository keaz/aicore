/* Drive the real network worker one turn at a time. Interpose only at poller
 * creation and registration, so the same scenarios cover poll on both hosts. */
#if defined(__linux__) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE 1
#endif
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#if defined(__linux__)
#include <sys/epoll.h>
#elif defined(__APPLE__)
#include <sys/event.h>
#endif

static int fail_open;
static int fail_add;
static int opens;
static int adds;
static int last_poller = -1;

static int test_open(void) {
    ++opens;
    if (fail_open) {
        errno = EMFILE;
        return -1;
    }
#if defined(__linux__)
    last_poller = epoll_create1(EPOLL_CLOEXEC);
#elif defined(__APPLE__)
    last_poller = kqueue();
#endif
    return last_poller;
}

static int reject(void) {
    if (++adds == fail_add) {
        errno = ENOSPC;
        return 1;
    }
    return 0;
}

#if defined(__linux__)
#define epoll_create1(flags) test_open()
#define epoll_ctl(q, op, fd, ev) (reject() ? -1 : (epoll_ctl)(q, op, fd, ev))
#elif defined(__APPLE__)
#define kqueue() test_open()
#define kevent(q, c, n, e, m, t) ((n) > 0 && reject() ? -1 : (kevent)(q, c, n, e, m, t))
#endif
#include "runtime.c"

typedef struct {
    int fd;
    int peer;
    int64_t handle;
} Stream;

static Stream stream(void) {
    int pair[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
    Stream s = {.fd = pair[0], .peer = pair[1]};
    assert(aic_rt_net_alloc_handle(s.fd, AIC_RT_NET_KIND_TCP_STREAM, &s.handle) == 0);
    return s;
}

static void end(Stream s) {
    assert(aic_rt_net_tcp_close(s.handle) == 0);
    assert(close(s.peer) == 0);
}

/* This thread is the only worker, so it controls exactly when a submitted
 * operation is activated, registered and allowed to make progress. */
static int64_t start(Stream s, int writing) {
    int64_t op;
    aic_rt_net_async_workers_started = 1;
    aic_rt_net_async_worker_count = 1;
    if (writing) {
        assert(aic_rt_net_async_send_submit(s.handle, "w", 1, 1, &op) == 0);
    } else {
        assert(aic_rt_net_async_recv_submit(s.handle, 1, 60000, &op) == 0);
    }
    assert(aic_rt_net_async_remove_queued_op_locked(op));
    assert(aic_rt_net_async_activate_op(op));
    aic_rt_net_async_workers_started = 0;
    aic_rt_net_async_worker_count = 0;
    return op;
}

static void expect(int64_t op, int error, char byte) {
    char* result = NULL;
    int64_t length = 0;
    assert(aic_rt_net_async_wait_string(op, 5000, &result, &length) == error);
    if (error == 0) {
        assert(length == 1 && result[0] == byte);
    }
    free(result);
}

static void closed(int fd) {
    if (fd >= 0) {
        assert(fcntl(fd, F_GETFD) == -1 && errno == EBADF);
    }
}

static void mixed_interests(void) {
    AicNetAsyncReactor reactor = {.poller = -1};
    Stream a = stream(), b = stream();
    int64_t first = start(a, 0), other = start(b, 0), second = start(a, 0);
    int64_t write_op = start(a, 1), third = start(a, 0);
    int64_t active[] = {first, other, second, write_op, third};
    assert(send(a.peer, "ab", 2, 0) == 2);
    assert(send(b.peer, "c", 1, 0) == 1);
    opens = adds = 0;
    last_poller = -1;
    assert(aic_rt_net_async_reactor_wait(active, 5, &reactor));
    assert(reactor.len == 2 && opens == 1 && adds == (fail_open ? 0 : 2));
    assert(reactor.watchers[0].events ==
           (AIC_RT_NET_ASYNC_EVENT_READ | AIC_RT_NET_ASYNC_EVENT_WRITE));
    assert(!reactor.watchers[0].held && !reactor.watchers[1].held);
    if (fail_open || fail_add) {
        assert(reactor.poller == -1);
        closed(last_poller);
    } else {
        assert(reactor.poller >= 0);
        assert(aic_rt_net_async_reactor_wait(active, 5, &reactor));
        assert(opens == 1 && adds == 2);
    }
    aic_rt_net_async_dispatch(active, &reactor);
    assert(aic_rt_net_async_check_active(active, 5) == 1 && active[0] == third);
    expect(first, 0, 'a');
    expect(second, 0, 'b');
    expect(other, 0, 'c');
    int64_t count = 0;
    char byte;
    assert(aic_rt_net_async_wait_int(write_op, 0, &count) == 0 && count == 1);
    assert(recv(a.peer, &byte, 1, 0) == 1 && byte == 'w');

    /* The remaining read must respect its own, earlier deadline. */
    {
        AIC_RT_USE_NET_OP(op, third);
        op->deadline_ms = aic_rt_net_async_now_ms();
    }
    assert(aic_rt_net_async_reactor_wait(active, 1, &reactor));
    assert(opens == 2 && reactor.len == 1 && reactor.watchers[0].ready == 0);
    assert(aic_rt_net_async_check_active(active, 1) == 0);
    expect(third, 4, 0);
    aic_rt_net_async_poller_reset(&reactor);
    closed(last_poller);
    end(a);
    end(b);
}

/* Leave the socket and the watcher index unchanged. Only the requested
 * events change, so caching on descriptor and generation alone would fail. */
static void changed_mask(void) {
    AicNetAsyncReactor reactor = {.poller = -1};
    Stream s = stream();
    int64_t send_op = start(s, 1);
    int64_t active[] = {send_op};
    assert(aic_rt_net_async_reactor_wait(active, 1, &reactor));
    aic_rt_net_async_dispatch(active, &reactor);
    int64_t count;
    assert(aic_rt_net_async_wait_int(send_op, 0, &count) == 0 && count == 1);
    int before = opens;
    int64_t read_op = start(s, 0);
    active[0] = read_op;
    assert(send(s.peer, "r", 1, 0) == 1);
    assert(aic_rt_net_async_reactor_wait(active, 1, &reactor));
    assert(opens == before + 1);
    assert(reactor.watchers[0].ready == AIC_RT_NET_ASYNC_EVENT_READ);
    aic_rt_net_async_dispatch(active, &reactor);
    expect(read_op, 0, 'r');
    aic_rt_net_async_poller_reset(&reactor);
    closed(last_poller);
    end(s);
}

typedef struct {
    Stream s;
    int64_t op;
} Pending;

static void* cancel_and_close(void* arg) {
    Pending* p = arg;
    int64_t cancelled = 0;
    assert(aic_rt_net_async_cancel(p->op, &cancelled) == 0 && cancelled == 1);
    end(p->s);
    return NULL;
}

static void descriptor_reuse(void) {
    AicNetAsyncReactor reactor = {.poller = -1};
    Pending p = {.s = stream()};
    p.op = start(p.s, 0);
    assert(send(p.s.peer, "o", 1, 0) == 1);
    int64_t active[] = {p.op};
    assert(aic_rt_net_async_reactor_wait(active, 1, &reactor));
    assert(reactor.watchers[0].ready & AIC_RT_NET_ASYNC_EVENT_READ);

    /* Cancel after the kernel delivered readiness but before dispatch. Reuse
     * both the descriptor number and the slot, with a different generation. */
    pthread_t thread;
    assert(pthread_create(&thread, NULL, cancel_and_close, &p) == 0);
    assert(pthread_join(thread, NULL) == 0);
    expect(p.op, 9, 0);
    Stream fresh = stream();
    assert(fresh.fd == p.s.fd && fresh.handle != p.s.handle);
    assert((uint32_t)fresh.handle == (uint32_t)p.s.handle);
    int64_t next = start(fresh, 0);
    assert(send(fresh.peer, "n", 1, 0) == 1);
    assert(!aic_rt_net_async_try_progress(next, &reactor.watchers[0]));
    aic_rt_net_async_dispatch(active, &reactor);
    assert(active[0] == 0);
    int before = opens;
    active[0] = next;
    assert(aic_rt_net_async_reactor_wait(active, 1, &reactor));
    assert(opens == before + 1 && reactor.watchers[0].handle == fresh.handle);
    aic_rt_net_async_dispatch(active, &reactor);
    assert(active[0] == 0);
    expect(next, 0, 'n');
    aic_rt_net_async_poller_reset(&reactor);
    closed(last_poller);
    end(fresh);
}

/* A real worker races the close and the shutdown. Every other stream gets
 * its own byte regardless of the closed sockets ahead of it. */
static void worker_shutdown(void) {
    enum { count = 32 };
    Stream streams[count];
    int64_t ops[count];
    last_poller = -1;
    for (int i = 0; i < count; ++i) {
        streams[i] = stream();
        assert(aic_rt_net_async_recv_submit(streams[i].handle, 1, 5000, &ops[i]) == 0);
    }
    for (int i = 0; i < count; ++i) {
        if (i % 2 == 0) {
            end(streams[i]);
        } else {
            char byte = (char)i;
            assert(send(streams[i].peer, &byte, 1, 0) == 1);
        }
    }
    assert(aic_rt_net_async_shutdown() == 0);
    closed(last_poller);
    for (int i = 0; i < count; ++i) {
        expect(ops[i], i % 2 == 0 ? 8 : 0, (char)i);
        if (i % 2 != 0) {
            end(streams[i]);
        }
    }
}

int main(void) {
    aic_rt_net_async_limits_ensure();
    aic_rt_net_async_worker_limit = 1;
    changed_mask();
    for (int i = 0; i < 3; ++i) {
        fail_open = i == 1;
        fail_add = i == 2 ? 2 : 0;
        mixed_interests();
        for (int run = 0; run < 32; ++run) {
            descriptor_reuse();
        }
        worker_shutdown();
    }
#ifdef AIC_RT_CHECK_LEAKS
    assert(aic_rt_leak_live_bytes == 0);
#endif
    puts("ordered reads and no stale events");
    return 0;
}
