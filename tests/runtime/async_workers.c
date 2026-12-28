/* Count actual launches and make one fail without a switch in the runtime.
 * Exercise the TLS worker even without OpenSSL. An invalid stream handle
 * gives a known error from the worker, after a successful submission. */
#if defined(__linux__) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE 1
#endif
#include <assert.h>
#include <errno.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdlib.h>

static atomic_int launches, exited, reject, blocked, entered;

typedef struct {
    void* (*run)(void*);
    void* arg;
} TestStart;

static void* test_run(void* raw) {
    TestStart start = *(TestStart*)raw;
    free(raw);
    void* result = start.run(start.arg);
    atomic_fetch_add(&exited, 1);
    return result;
}

static int test_create(
    pthread_t* thread,
    const pthread_attr_t* attr,
    void* (*run)(void*),
    void* arg
) {
    if (atomic_load(&reject)) {
        return EAGAIN;
    }
    TestStart* start = (TestStart*)malloc(sizeof(TestStart));
    assert(start != NULL);
    *start = (TestStart){run, arg};
    int error = pthread_create(thread, attr, test_run, start);
    if (error == 0) {
        atomic_fetch_add(&launches, 1);
    } else {
        free(start);
    }
    return error;
}

#define pthread_create test_create
#include "runtime.c"
#undef pthread_create

static int64_t test_capture(void) {
    int64_t* captured = (int64_t*)aic_rt_box_alloc(sizeof(int64_t), NULL);
    *captured = 42;
    return (int64_t)(intptr_t)captured;
}

static int64_t test_entry(void* env) {
    assert(env != NULL && *(const int64_t*)env == 42);
    atomic_fetch_add(&entered, 1);
    while (atomic_load(&blocked)) {
        aic_rt_time_sleep_ms(1);
    }
    int64_t* answer = (int64_t*)aic_rt_box_alloc(sizeof(int64_t), NULL);
    *answer = *(const int64_t*)env;
    return (int64_t)(intptr_t)answer;
}

static int64_t test_submit(int service, int64_t status) {
    int64_t task = 0;
    int64_t error = (service ? aic_rt_fs_async_spawn : aic_rt_conc_spawn_fn_named)(
        (int64_t)(intptr_t)test_entry, test_capture(), "fs.read_text", 12, 12, &task
    );
    assert(error == status && (task == 0) == (error != 0));
    return task;
}

static void test_join(int64_t task) {
    int64_t answer = 0;
    assert(aic_rt_conc_join(task, &answer) == 0 && answer == 42);
    assert(aic_rt_conc_join(task, &answer) == 1);
    assert(aic_rt_conc_task_end(task) == 0);
}

static void test_pressure(int64_t expected) {
    int64_t active, queued, limit, capacity;
    assert(aic_rt_fs_async_pressure(&active, &queued, &limit, &capacity) == 0);
    assert(active == expected && limit == 8 && queued == 0 && capacity == 0);
}

static void test_tls(int64_t status) {
    int64_t op = 0;
    assert(aic_rt_tls_async_send_submit(0, "a", 1, 1, 5000, &op) == status);
    if (status == 0) {
        assert(aic_rt_tls_async_wait_int(op, 5000, NULL) == 5);
        assert(aic_rt_async_op_end(op) == 0);
    } else {
        assert(op == 0);
    }
    int64_t active, occupied;
    assert(aic_rt_tls_async_pressure(&active, &occupied, NULL, NULL) == 0);
    assert(active == 0 && occupied == 0);
}

/* Hold all the tasks until the last submitter has tried to reserve a place. */
static atomic_int submit_now;
typedef struct {
    int64_t status;
    int64_t task;
} TestSubmission;

static void* test_compete(void* raw) {
    TestSubmission* result = (TestSubmission*)raw;
    while (!atomic_load(&submit_now)) {
        aic_rt_time_sleep_ms(1);
    }
    result->status = aic_rt_fs_async_spawn(
        (int64_t)(intptr_t)test_entry, test_capture(), "fs.read_text", 12, 12, &result->task
    );
    return NULL;
}

static void test_limit(void) {
    pthread_t threads[12];
    TestSubmission results[12] = {0};
    atomic_store(&blocked, 1);
    for (int i = 0; i < 12; ++i) {
        assert(pthread_create(&threads[i], NULL, test_compete, &results[i]) == 0);
    }
    atomic_store(&submit_now, 1);
    int accepted = 0;
    for (int i = 0; i < 12; ++i) {
        assert(pthread_join(threads[i], NULL) == 0);
        if (results[i].status == 0) {
            accepted += 1;
        } else {
            assert(results[i].status == 2 && results[i].task == 0);
        }
    }
    assert(accepted == 8);
    test_pressure(8);
    atomic_store(&blocked, 0);
    for (int i = 0; i < 12; ++i) {
        if (results[i].status == 0) {
            test_join(results[i].task);
        }
    }
    test_pressure(0);
}

static size_t test_idle(AicWorkers* workers) {
    pthread_mutex_lock(&workers->mutex);
    size_t count = workers->count;
    pthread_mutex_unlock(&workers->mutex);
    return count;
}

int main(int argc, char** argv) {
    aic_rt_env_set_args(argc, argv);
    assert(setenv("AIC_RT_LIMIT_FS_ASYNC_OPS", "8", 1) == 0);
    assert(setenv("AIC_RT_LIMIT_CONC_TASKS", "64", 1) == 0);
    atomic_store(&reject, 1);
    test_submit(1, 7);
    test_pressure(0);
    test_tls(7);
    assert(atomic_load(&aic_rt_conc_task_count) == 0);

    atomic_store(&reject, 0);
    for (int i = 0; i < 256; ++i) {
        test_join(test_submit(1, 0));
        test_tls(0);
    }
    /* Allow for a pause longer than the idle timeout under a sanitizer. */
    assert(atomic_load(&launches) >= 2 && atomic_load(&launches) < 8);
    /* A name accounts for pressure, but cannot opt a task into a worker. */
    atomic_store(&reject, 1);
    test_submit(0, 7);
    atomic_store(&reject, 0);
    test_limit();
    assert(test_idle(&aic_rt_fs_workers) <= 4);
    for (int i = 0; i < 250 && (test_idle(&aic_rt_fs_workers) ||
                               test_idle(&aic_rt_tls_workers)); ++i) {
        aic_rt_time_sleep_ms(20);
    }
    assert(test_idle(&aic_rt_fs_workers) == 0);
    assert(test_idle(&aic_rt_tls_workers) == 0);

    atomic_store(&blocked, 1);
    atomic_store(&entered, 0);
    int64_t jobs[8];
    for (int i = 0; i < 8; ++i) {
        jobs[i] = test_submit(i != 0, 0);
    }
    for (int i = 0; atomic_load(&entered) < 8 && i < 5000; ++i) {
        aic_rt_time_sleep_ms(1);
    }
    assert(atomic_load(&entered) == 8);
    test_pressure(8);
    test_submit(1, 2);
    test_tls(0);
    assert(aic_rt_conc_join_poll(jobs[1], NULL) == 2);
    assert(aic_rt_conc_cancel(jobs[2], NULL) == 0);
    assert(aic_rt_conc_task_end(jobs[3]) == 0);
    assert(aic_rt_fs_async_shutdown(NULL) == 0);
    test_submit(1, 3);
    atomic_store(&blocked, 0);
    for (int i = 0; i < 8; ++i) {
        if (i == 2) {
            assert(aic_rt_conc_join(jobs[i], NULL) == 3);
            assert(aic_rt_conc_task_end(jobs[i]) == 0);
        } else if (i != 3) {
            test_join(jobs[i]);
        }
    }
    test_join(test_submit(0, 0));
    assert(aic_rt_tls_async_shutdown() == 0);
    test_tls(0);
    assert(aic_rt_tls_async_shutdown() == 0);
    for (int i = 0; atomic_load(&exited) < atomic_load(&launches) && i < 5000; ++i) {
        aic_rt_time_sleep_ms(1);
    }
    assert(atomic_load(&exited) == atomic_load(&launches));
    test_pressure(0);
    assert(atomic_load(&aic_rt_conc_task_count) == 0);
    assert(atomic_load(&aic_rt_conc_thread_count) == 0);
    assert(atomic_load(&aic_rt_tls_async_threads) == 0);
    puts("workers released");
    return 0;
}
