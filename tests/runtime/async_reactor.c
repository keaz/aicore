/* Tests the loop that waits for all sockets with async operations. Interpose only at the calls
 * of the system, so the same scenarios cover the native poller and `poll` on both hosts. */
#if defined(__linux__) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE 1
#endif
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <stdatomic.h>
#include <unistd.h>
#if defined(__linux__)
#include <sys/epoll.h>
#elif defined(__APPLE__)
#include <sys/event.h>
#endif

static atomic_int fail_open; /* the system gives no poller */
static atomic_int fail_add;  /* it refuses the change with this number, or 0 */
static atomic_int adds;
static atomic_int waits;
static atomic_int threads;
static atomic_int last_poller = -1;

/* Opens nothing when it fails, because the tests look at the numbers of descriptors. */
static int test_open(int (*open)(void)) {
    int poller = -1;
    if (atomic_load(&fail_open)) {
        errno = EMFILE;
    } else {
        poller = open();
    }
    atomic_store(&last_poller, poller);
    return poller;
}

static int reject(void) {
    if (atomic_fetch_add(&adds, 1) + 1 == atomic_load(&fail_add)) {
        errno = ENOSPC;
        return 1;
    }
    return 0;
}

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
static int open_epoll(void) {
    return epoll_create1(EPOLL_CLOEXEC);
}
#define epoll_create1(flags) test_open(open_epoll)
#define epoll_ctl(q, op, fd, ev) (reject() ? -1 : (epoll_ctl)(q, op, fd, ev))
#define epoll_wait(q, e, n, t) (counted() + (epoll_wait)(q, e, n, t))
#elif defined(__APPLE__)
#define kqueue() test_open(kqueue)
#define kevent(q, c, n, e, m, t) \
    ((n) > 0 && reject() ? -1 : ((n) > 0 ? 0 : counted()) + (kevent)(q, c, n, e, m, t))
#endif
#include "runtime.c"
#undef pthread_create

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

static int64_t start_read(Stream s, int64_t timeout_ms) {
    int64_t op = 0;
    assert(aic_rt_net_async_recv_submit(s.handle, 1, timeout_ms, &op) == 0);
    return op;
}

static void give(Stream s, const char* bytes) {
    assert(send(s.peer, bytes, strlen(bytes), 0) == (ssize_t)strlen(bytes));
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

static int64_t active(void) {
    int64_t count = -1;
    assert(aic_rt_net_async_pressure(&count, NULL, NULL, NULL) == 0);
    return count;
}

/* The loop sleeps while nothing happens. The numbers leave room for what came before. */
static void quiet(void) {
    aic_rt_time_sleep_ms(20);
    int before = atomic_load(&waits);
    aic_rt_time_sleep_ms(200);
    assert(atomic_load(&waits) - before <= 4);
}

/* Each operation gets its own bytes in the order of the starts, and a send does not wait for
 * the receives of the same stream. */
static void ordered(void) {
    Stream a = stream(), b = stream();
    int64_t first = start_read(a, 60000), other = start_read(b, 60000);
    int64_t second = start_read(a, 60000), last = start_read(a, 300);
    int64_t sent = 0, count = 0;
    assert(aic_rt_net_async_send_submit(a.handle, "w", 1, 1, &sent) == 0);
    assert(active() == 4);
    quiet();
    give(a, "ab");
    give(b, "c");
    expect(second, 0, 'b');
    expect(first, 0, 'a');
    expect(other, 0, 'c');
    char byte = 0;
    assert(aic_rt_net_async_wait_int(sent, 5000, &count) == 0 && count == 1);
    assert(recv(a.peer, &byte, 1, 0) == 1 && byte == 'w');
    expect(last, 4, 0);
    /* Nobody waits for these bytes, so they must not wake the loop again and again. */
    give(a, "d");
    give(b, "e");
    quiet();
    expect(start_read(a, 1000), 0, 'd');
    end(a);
    end(b);
    assert(active() == 0);
}

/* The parts of two long messages must not mix. */
static void whole_messages(void) {
    enum { size = 4 * 1024 * 1024 };
    Stream s = stream();
    char* text = (char*)malloc(size);
    int64_t ops[2];
    for (int i = 0; i < 2; ++i) {
        memset(text, 'x' + i, size);
        assert(aic_rt_net_async_send_submit(s.handle, text, size, size, &ops[i]) == 0);
    }
    assert(active() == 2);
    int64_t total = 0;
    while (total < 2 * size) {
        ssize_t got = recv(s.peer, text, size, 0);
        assert(got > 0);
        for (ssize_t i = 0; i < got; i += 1021) {
            assert(text[i] == (total + i < size ? 'x' : 'y'));
        }
        total += got;
    }
    for (int i = 0; i < 2; ++i) {
        int64_t count = 0;
        assert(aic_rt_net_async_wait_int(ops[i], 5000, &count) == 0 && count == size);
    }
    free(text);
    end(s);
}

/* The number of a descriptor and the slot come back at once with another handle. The new
 * operation must not see an event of the old socket. Returns 0 when the loop got the number
 * first, for a new poller. */
static int descriptor_reuse(void) {
    Stream old = stream();
    int64_t op = start_read(old, 60000);
    AicNetSlot* slot = (AicNetSlot*)aic_rt_slot_enter(&aic_rt_net_sockets, old.handle);
    uint64_t data = aic_rt_async_event_data(&slot->async);
    (void)aic_rt_net_socket_leave(slot);
    give(old, "o");
    int64_t cancelled = 0;
    assert(aic_rt_net_async_cancel(op, &cancelled) == 0);
    end(old);
    expect(op, cancelled ? 9 : 0, 'o');
    Stream fresh = stream();
    if (fresh.fd != old.fd) {
        end(fresh);
        return 0;
    }
    assert(fresh.handle != old.handle && (uint32_t)fresh.handle == (uint32_t)old.handle);
    assert(aic_rt_async_socket_enter((int)(data & 1), (int64_t)(data >> 1)) == NULL);
    int64_t next = start_read(fresh, 60000);
    int64_t text_len = 0;
    char* text = NULL;
    assert(aic_rt_net_async_poll_string_once(next, &text, &text_len) == -1);
    give(fresh, "n");
    expect(next, 0, 'n');
    end(fresh);
    return 1;
}

/* A close ends all operations of the socket before it returns. */
static void close_ends_all(void) {
    Stream s = stream();
    int64_t ops[8];
    for (int i = 0; i < 8; ++i) {
        ops[i] = start_read(s, 60000);
    }
    end(s);
    assert(active() == 0);
    for (int i = 0; i < 8; ++i) {
        expect(ops[i], 8, 0);
    }
    expect(start_read(s, 1000), 8, 0);
}

/* What a forgotten receive got goes to the next one, although the socket has nothing. */
static void bytes_go_back(void) {
    Stream s = stream();
    int64_t first = start_read(s, 60000), second = start_read(s, 60000);
    give(s, "f");
    for (int i = 0; active() == 2 && i < 5000; ++i) {
        aic_rt_time_sleep_ms(1);
    }
    assert(active() == 1);
    assert(aic_rt_async_op_end(first) == 0);
    expect(second, 0, 'f');
    /* A forgotten one that has nothing ends at once. */
    assert(aic_rt_async_op_end(start_read(s, 60000)) == 0);
    assert(active() == 0);
    end(s);
}

/* The descriptor stays open when a TLS stream takes it over. The poller must forget it. */
static void given_away(void) {
    Stream s = stream();
    int64_t op = start_read(s, 60000);
    {
        AIC_RT_USE_SOCKET(slot, s.handle);
        assert(aic_rt_net_socket_give_away(slot));
    }
    expect(op, 8, 0);
    assert(aic_rt_net_alloc_handle(s.fd, AIC_RT_NET_KIND_TCP_STREAM, &s.handle) == 0);
    op = start_read(s, 60000);
    give(s, "g");
    expect(op, 0, 'g');
    end(s);
}

static void next_is(int64_t set, int64_t error, int64_t key) {
    int64_t found = -1;
    assert(aic_rt_net_async_set_next(set, error == 4 ? 20 : 5000, &found) == error);
    assert(error != 0 || found == key);
}

static void ready_sets(void) {
    Stream s[4];
    int64_t ops[4], set = 0;
    assert(aic_rt_net_async_set_new(&set) == 0);
    next_is(set, 1, 0);
    for (int i = 0; i < 4; ++i) {
        s[i] = stream();
        ops[i] = start_read(s[i], 60000);
        assert(aic_rt_net_async_set_add(set, ops[i], 10 + i) == 0);
    }
    next_is(set, 4, 0);
    give(s[2], "2");
    next_is(set, 0, 12);
    expect(ops[2], 0, '2');
    give(s[0], "0");
    next_is(set, 0, 10);
    /* An operation that is over already, and one that a thread forgot. */
    assert(aic_rt_net_async_set_add(set, ops[0], 20) == 0);
    next_is(set, 0, 20);
    expect(ops[0], 0, '0');
    assert(aic_rt_net_async_set_add(set, ops[0], 21) == 1);
    int64_t cancelled = 0;
    assert(aic_rt_net_async_cancel(ops[1], &cancelled) == 0 && cancelled == 1);
    next_is(set, 0, 11);
    expect(ops[1], 9, 0);
    /* The set is an owner, so this one goes on until the set ends. */
    assert(aic_rt_async_op_end(ops[3]) == 0);
    next_is(set, 4, 0);
    assert(active() == 1);
    assert(aic_rt_net_async_set_close(set) == 0);
    assert(active() == 0);
    assert(aic_rt_net_async_set_next(set, 0, NULL) == 6);
    for (int i = 0; i < 4; ++i) {
        end(s[i]);
    }
}

static void retain_read(void* slot) {
    aic_rt_async_op_retain(*(int64_t*)slot);
}

static void release_read(void* slot) {
    aic_rt_async_op_end(*(int64_t*)slot);
}

static const AicRtElemOps reads = {
    .retain = retain_read, .release = release_read, .ordered = AIC_RT_ELEM_LEAVES
};

static void add_read(AicVecValue* v, int64_t id) {
    aic_rt_vec_push_counted(&v->ptr, &v->len, &v->cap, sizeof(id),
        (const unsigned char*)&id, &reads);
}

static void replace_read(AicVecValue* v, int64_t i, int64_t id) {
    assert(aic_rt_vec_set(&v->ptr, &v->len, &v->cap, i, sizeof(id),
               (const unsigned char*)&id, &reads) == 1);
}

static void first_is(AicVecValue v, int64_t timeout, int64_t error, int64_t expected) {
    int64_t index = -1;
    assert(aic_rt_net_async_first(v.ptr, v.len, v.cap, timeout, &index) == error);
    assert(index == expected);
}

/* Shorter views, detached copies, moves and replacements must never select
 * the previous contents of a slot. A timeout must not hold the operation. */
static void changed_reads(void) {
    Stream s = stream();
    AicVecValue v = {0};
    first_is(v, 0, 6, 0);
    int64_t a = start_read(s, 60000), b = start_read(s, 60000), c = start_read(s, 60000);
    add_read(&v, a);
    add_read(&v, b);
    add_read(&v, c);
    first_is(v, -1, 6, 0);
    first_is(v, 1, 4, 0);
    assert(aic_rt_net_async_cancel(c, NULL) == 0);
    assert(aic_rt_net_async_cancel(b, NULL) == 0);
    first_is(v, 0, 0, 1);
    expect(b, 9, 0);
    int64_t fresh = start_read(s, 60000);
    replace_read(&v, 1, fresh);
    first_is(v, 0, 0, 2);
    /* An already consumed id is an error only ahead of the first ready one. */
    add_read(&v, b);
    first_is(v, 0, 0, 2);
    expect(c, 9, 0);
    replace_read(&v, 2, start_read(s, 60000));
    first_is(v, 0, 1, 0);
    replace_read(&v, 3, 0);
    first_is(v, 0, 6, 0);
    aic_rt_vec_pop(&v.ptr, &v.len, &v.cap, sizeof(a), &reads);
    first_is(v, 0, 4, 0);
    AicVecValue other = v;
    aic_rt_vec_retain(other.ptr, other.cap, sizeof(a));
    replace_read(&other, 1, 0);
    first_is(other, 0, 6, 0);
    first_is(v, 0, 4, 0);
    aic_rt_vec_release(other.ptr, other.cap, sizeof(a), &reads);

    aic_rt_async_op_retain(fresh);
    add_read(&v, fresh);
    first_is(v, 0, 4, 0);
    assert(aic_rt_net_async_cancel(fresh, NULL) == 0);
    first_is(v, 0, 0, 1);
    int64_t taken;
    assert(aic_rt_vec_swap_remove(&v.ptr, &v.len, &v.cap, 0, sizeof(a),
               (unsigned char*)&taken, &reads) == 1 && taken == a);
    first_is(v, 0, 0, 0);
    aic_rt_async_op_end(taken);
    aic_rt_vec_reverse(&v.ptr, &v.len, &v.cap, sizeof(a), &reads);
    first_is(v, 0, 0, 1);
    aic_rt_vec_remove_at(&v.ptr, &v.len, &v.cap, 0, sizeof(a), &reads);
    first_is(v, 0, 0, 0);
    expect(fresh, 9, 0);
    replace_read(&v, 0, start_read(s, 60000));
    expect(fresh, 1, 0);
    replace_read(&v, 1, start_read(s, 60000));
    /* Repeated edits to one pending slot, followed by growth. */
    for (int i = 0; i < 64; ++i) {
        replace_read(&v, 1, start_read(s, 60000));
        add_read(&v, start_read(s, 60000));
        first_is(v, 0, 4, 0);
    }
    assert(active() == v.len);
    /* Nested ordered releases can put the last reference on the work list.
     * That path must detach even when the buffer is no longer a full view. */
    aic_rt_vec_remove_at(&v.ptr, &v.len, &v.cap, 0, sizeof(a), &reads);
    first_is(v, 0, 4, 0);
    AicRtReleaseWork drop = {
        AIC_RT_DROP_REFERENCE, aic_rt_vec_base(v.ptr, v.cap, sizeof(a)), 0, NULL, &reads, sizeof(a)
    };
    aic_rt_release_defer(&drop);
    aic_rt_release_drain();
    assert(active() == 0);
    for (size_t i = 0; i < AIC_RT_ASYNC_INDEX_BUCKETS; ++i) {
        assert(aic_rt_async_indices[i] == NULL);
    }
    end(s);
}

typedef struct {
    AicVecValue view;
    int64_t expected;
} Reader;

static void* wait_for_read(void* arg) {
    Reader* r = (Reader*)arg;
    first_is(r->view, 10000, 0, r->expected);
    return NULL;
}

/* Observe registration without depending on how the threads are scheduled. */
static void sleeping(AicVecValue v, int expected) {
    int64_t deadline = aic_rt_time_monotonic_ms() + 5000;
    for (;;) {
        pthread_mutex_lock(&aic_rt_async_index_lock);
        AicAsyncIndex* index = *aic_rt_async_index_find(aic_rt_block_of(v.ptr));
        pthread_mutex_unlock(&aic_rt_async_index_lock);
        int count = 0;
        if (index != NULL) {
            pthread_mutex_lock(&index->mutex);
            for (AicAsyncWait* w = index->waiters; w != NULL; w = w->next) {
                ++count;
            }
            pthread_mutex_unlock(&index->mutex);
        }
        if (count == expected) {
            return;
        }
        assert(aic_rt_time_monotonic_ms() < deadline);
        sched_yield();
    }
}

static void shared_reads(void) {
    Stream s = stream();
    AicVecValue v = {0};
    int64_t ops[5];
    for (int i = 0; i < 5; ++i) {
        ops[i] = start_read(s, 60000);
        add_read(&v, ops[i]);
    }
    aic_rt_vec_hand_over(&v, sizeof(int64_t), &reads, AIC_RT_SHARE);
    AicVecValue suffix = {v.ptr + 2 * sizeof(int64_t), 3, aic_rt_vec_pack_cap(v.cap - 2, 2)};
    AicVecValue prefix = {v.ptr, 2, v.cap};
    Reader readers[] = {{v, 4}, {v, 4}, {suffix, 2}, {prefix, 1}};
    pthread_t threads[4];
    for (int i = 0; i < 4; ++i) {
        assert(pthread_create(&threads[i], NULL, wait_for_read, &readers[i]) == 0);
    }
    sleeping(v, 4);
    assert(pthread_cancel(threads[1]) == 0);
    void* result;
    assert(pthread_join(threads[1], &result) == 0 && result == PTHREAD_CANCELED);
    sleeping(v, 3);
    assert(aic_rt_net_async_cancel(ops[4], NULL) == 0);
    assert(aic_rt_net_async_cancel(ops[1], NULL) == 0);
    for (int i = 0; i < 4; ++i) {
        if (i != 1) {
            assert(pthread_join(threads[i], &result) == 0 && result == NULL);
        }
    }
    sleeping(v, 0);
    first_is(v, 0, 0, 1);
    first_is(suffix, 0, 0, 2);
    aic_rt_vec_release(v.ptr, v.cap, sizeof(int64_t), &reads);
    assert(active() == 0);
    end(s);
}

/* Threads that start, cancel, forget and close against the loop. */
static atomic_int race_number;

static void* race(void* arg) {
    (void)arg;
    unsigned dice = 7u * (unsigned)atomic_fetch_add(&race_number, 1) + 1;
    for (int round = 0; round < 60; ++round) {
        Stream s = stream();
        int64_t set = 0;
        assert(aic_rt_net_async_set_new(&set) == 0);
        int64_t ops[4];
        for (int i = 0; i < 4; ++i) {
            ops[i] = start_read(s, i == 3 ? 1 : 60000);
            assert(aic_rt_net_async_set_add(set, ops[i], i) == 0);
            dice = dice * 1103515245u + 12345u;
            if ((dice >> 16) % 3 == 0) {
                give(s, "z");
            }
        }
        dice = dice * 1103515245u + 12345u;
        if ((dice >> 16) % 2 == 0) {
            assert(aic_rt_net_async_cancel(ops[0], NULL) == 0);
        }
        assert(aic_rt_async_op_end(ops[1]) == 0);
        end(s);
        for (int i = 0; i < 4; ++i) {
            int64_t key = 0;
            assert(aic_rt_net_async_set_next(set, 5000, &key) == 0);
        }
        assert(aic_rt_net_async_set_close(set) == 0);
        for (int i = 0; i < 4; ++i) {
            assert(aic_rt_async_op_end(ops[i]) == 0);
        }
    }
    return NULL;
}

static void races(void) {
    enum { count = 4 };
    pthread_t others[count];
    for (int i = 0; i < count; ++i) {
        assert(pthread_create(&others[i], NULL, race, NULL) == 0);
    }
    for (int i = 0; i < count; ++i) {
        assert(pthread_join(others[i], NULL) == 0);
    }
    assert(active() == 0);
}

/* A shutdown waits for the operations and ends the thread. Every other stream gets its own
 * byte regardless of the closed sockets ahead of it. */
static void shut_down(void) {
    enum { count = 32 };
    Stream streams[count];
    int64_t ops[count];
    for (int i = 0; i < count; ++i) {
        streams[i] = stream();
        ops[i] = start_read(streams[i], 5000);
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
    closed(atomic_load(&last_poller));
    assert(!aic_rt_async_loops[0].is_running);
    for (int i = 0; i < count; ++i) {
        expect(ops[i], i % 2 == 0 ? 8 : 0, (char)i);
        if (i % 2 != 0) {
            end(streams[i]);
        }
    }
}

int main(void) {
    for (int i = 0; i < 3; ++i) {
        atomic_store(&fail_open, i == 1);
        atomic_store(&adds, 0);
        atomic_store(&fail_add, i == 2 ? 3 : 0);
        atomic_store(&threads, 0);
        ordered();
        whole_messages();
        int reused = 0;
        for (int run = 0; run < 32; ++run) {
            reused += descriptor_reuse();
        }
        assert(reused >= 30);
        close_ends_all();
        bytes_go_back();
        given_away();
        ready_sets();
        changed_reads();
        shared_reads();
        races();
        assert(atomic_load(&threads) == 1);
        shut_down();
    }
#ifdef AIC_RT_CHECK_LEAKS
    assert(aic_rt_leak_live_bytes == 0);
#endif
    puts("ordered reads and no stale events");
    return 0;
}
