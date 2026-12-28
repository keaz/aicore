/* Observe registration under the channel lock so that no delay is needed
 * to arrange a particular order between send, close and sleep. */
#include "runtime.c"
#include <assert.h>

static int64_t channel(void) {
    int64_t id;
    assert(aic_rt_conc_channel_int(2, &id) == 0);
    return id;
}

static void end(int64_t id) {
    aic_rt_conc_sender_end(id);
    aic_rt_conc_receiver_end(id);
}

static int watchers(int64_t id) {
    int64_t status = 0;
    AicConcChannelSlot* slot = aic_rt_conc_channel_enter(id, &status);
    assert(slot != NULL);
    int count = 0;
    for (AicConcWatch* link = slot->selectors; link != NULL; link = link->next) {
        assert(link->channel == slot && *link->previous == link);
        ++count;
    }
    aic_rt_conc_channel_leave(slot);
    return count;
}

static void registered(int64_t id, int count) {
    int64_t deadline = aic_rt_conc_clock_ms() + 5000;
    while (watchers(id) != count) {
        assert(aic_rt_conc_clock_ms() < deadline);
        sched_yield();
    }
}

/* The same channel occurs more than once, with more links than fit locally. */
enum { COPIES = 10 };
static void* wait_once(void* raw) {
    int64_t* ids = raw;
    int64_t deadline = aic_rt_conc_clock_ms() + 10000;
    assert(aic_rt_conc_wait_any(ids, COPIES, deadline) == 0);
    assert(aic_rt_conc_clock_ms() < deadline);
    return NULL;
}

static pthread_t start(int64_t* ids) {
    pthread_t thread;
    assert(pthread_create(&thread, NULL, wait_once, ids) == 0);
    return thread;
}

static void join_wait(pthread_t thread) {
    void* result;
    assert(pthread_join(thread, &result) == 0 && result == NULL);
}

static void send_int(int64_t id, int64_t value) {
    assert(aic_rt_conc_send_value(id, &value, sizeof(value), NULL, 0) == 0);
}

static void take(int64_t id, int64_t expected) {
    int64_t value;
    assert(aic_rt_conc_recv_value(id, 0, &value, sizeof(value)) == 0 && value == expected);
    assert(aic_rt_conc_recv_value(id, 0, &value, sizeof(value)) == 9);
}

static void ordering(void) {
    int64_t a = channel(), b = channel();
    int64_t ids[COPIES] = {a, a, a, a, a, a, a, a, a, b | AIC_RT_HANDLE_ALIAS};
    int64_t value;
    assert(aic_rt_conc_wait_any(NULL, 1, 0) == 4);
    assert(aic_rt_conc_wait_any(ids, 0, 0) == 4);
    assert(aic_rt_conc_wait_any(ids, INT64_MAX, 0) == 4);
    /* The send falls between the empty probe and registration. The second
     * channel is already ready, so we must immediately unlink the first. */
    assert(aic_rt_conc_recv_value(b, 0, &value, sizeof(value)) == 9);
    send_int(b, 12);
    int64_t deadline = aic_rt_conc_clock_ms() + 10000;
    assert(aic_rt_conc_wait_pair(a, b, deadline) == 0);
    assert(aic_rt_conc_clock_ms() < deadline && watchers(a) == 0);
    take(b, 12);

    /* Hold the last channel until a signal has arrived on one that the
     * selector has just registered. It has not yet started waiting. */
    int64_t status = 0;
    AicConcChannelSlot* last = aic_rt_conc_channel_enter(b, &status);
    assert(last != NULL);
    pthread_t thread = start(ids);
    registered(a, COPIES - 1);
    send_int(a, 23);
    aic_rt_conc_channel_leave(last);
    join_wait(thread);
    assert(watchers(a) == 0 && watchers(b) == 0);
    take(a, 23);

    deadline = aic_rt_conc_clock_ms() + 20;
    assert(aic_rt_conc_wait_any(ids, COPIES, deadline) == 0);
    assert(aic_rt_conc_clock_ms() >= deadline);
    assert(watchers(a) == 0 && watchers(b) == 0);

    /* Remove the middle of a channel's list on cancellation. Its neighbours
     * still get the notification. Neither notification consumes the value. */
    pthread_t first = start(ids);
    registered(b, 1);
    pthread_t middle = start(ids);
    registered(b, 2);
    pthread_t third = start(ids);
    registered(b, 3);
    assert(pthread_cancel(middle) == 0);
#ifdef __APPLE__
    /* The relative wait can defer POSIX cancellation until it wakes. Send a
     * spurious wake, which the other waits must ignore. */
    AicConcChannelSlot* slot = aic_rt_conc_channel_enter(b, &status);
    for (AicConcWatch* link = slot->selectors; link != NULL; link = link->next) {
        pthread_mutex_lock(&link->select->mutex);
        pthread_cond_signal(&link->select->cond);
        pthread_mutex_unlock(&link->select->mutex);
    }
    aic_rt_conc_channel_leave(slot);
#endif
    void* result;
    assert(pthread_join(middle, &result) == 0 && result == PTHREAD_CANCELED);
    assert(watchers(b) == 2 && watchers(a) == 2 * (COPIES - 1));
    send_int(b, 34);
    join_wait(first);
    join_wait(third);
    take(b, 34);
    assert(watchers(a) == 0 && watchers(b) == 0);

    thread = start(ids);
    registered(b, 1);
    aic_rt_conc_sender_end(a);
    join_wait(thread);
    assert(watchers(a) == 0 && watchers(b) == 0);
    thread = start(ids);
    registered(b, 1);
    assert(watchers(a) == 0);
    end(b);
    join_wait(thread);
    aic_rt_conc_receiver_end(a);
    /* The old ids must not subscribe to the next use of these slots. */
    int64_t fresh = channel();
    wait_once(ids);
    assert(watchers(fresh) == 0);
    end(fresh);
}

static int seen[3];
static void release(void* raw) {
    int64_t id;
    memcpy(&id, raw, sizeof(id));
    assert(id >= 0 && id < 3 && ++seen[id] == 1);
}

static void payloads(int64_t size) {
    memset(seen, 0, sizeof(seen));
    AicRtBoxOps ops = {.release = release, .size = size};
    int64_t a = channel(), b = channel();
    int64_t message[16] = {0};
    for (int64_t i = 0; i < 3; ++i) {
        message[0] = i;
        assert(aic_rt_conc_send_value(b, message, size, &ops, 0) == (i == 2 ? 8 : 0));
    }
    assert(seen[2] == 1); /* full */
    aic_rt_conc_sender_end(b);
    assert(aic_rt_conc_wait_pair(a, b, INT64_MAX) == 0);
    assert(seen[0] == 0 && seen[1] == 0); /* closed, still queued */
    assert(aic_rt_conc_recv_value(b, 0, message, size) == 0);
    release(message);
    assert(seen[0] == 1 && seen[1] == 0);
    aic_rt_conc_receiver_end(b);
    assert(seen[1] == 1); /* abandoned */
    end(a);
}

/* Reproduce the point after the last receiver has counted down and before
 * it enters the channel. Leaving that channel can release a queued value,
 * including while a selector still has links in other channels. */
static void fail_on_drop(void* value) {
    (void)value;
    aic_rt_panic("queued", 6, 6, 0, 0, NULL);
}

static void wait_for_drop(void* ids) {
    (void)aic_rt_conc_wait_any(ids, COPIES, INT64_MAX);
}

static void panic_during_registration(void) {
    int64_t a = channel(), b = channel(), payload = 7;
    AicRtBoxOps ops = {.release = fail_on_drop, .size = sizeof(payload), .ordered = 1};
    assert(aic_rt_conc_send_value(b, &payload, sizeof(payload), &ops, 0) == 0);
    aic_rt_conc_sender_end(b);
    AicConcChannelSlot* slot = aic_rt_conc_owned_channel(b);
    assert(slot && atomic_fetch_sub(&slot->receivers, 1) == 1);
    int64_t ids[COPIES];
    for (int i = 0; i < COPIES; ++i) {
        ids[i] = i == COPIES - 1 ? b : a;
    }
    assert(aic_rt_catch(wait_for_drop, ids) == 1);
    assert(watchers(a) == 0);
    send_int(a, 17);
    take(a, 17);
    end(a);
}

int main(void) {
    ordering();
    panic_during_registration();
    payloads(8);
    payloads(128);
#ifdef AIC_RT_CHECK_LEAKS
    assert(aic_rt_leak_live_bytes == 0);
#endif
    puts("all registrations removed");
    return 0;
}
