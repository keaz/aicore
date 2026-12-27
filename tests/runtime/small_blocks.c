/* Tests the allocator for small blocks, `src/codegen/runtime/small_blocks.c`.
 *
 * `tests/runtime_functions_tests.rs` puts the runtime next to this file as `runtime.c`
 * and builds both as one file, because the functions are `static`. Each block is full of
 * bytes that depend on its address, so two owners of the same memory do not stay hidden.
 * ThreadSanitizer looks at the order of the accesses. */
#include "runtime.c"

#define TEST_THREADS 6
#define TEST_SLOTS 512

/* The first word of a block is its size. */
typedef struct {
    size_t bytes;
    unsigned char rest[];
} TestBlock;

static uint64_t test_random(uint64_t* state) {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    return (*state * UINT64_C(0x2545F4914F6CDD1D)) >> 16;
}

static void test_check(int is_right, const char* what) {
    if (!is_right) {
        printf("wrong: %s\n", what);
        exit(1);
    }
}

static unsigned char test_byte(const TestBlock* block) {
    return (unsigned char)(((uintptr_t)block >> 4) * 31 + block->bytes);
}

static void test_fill(TestBlock* block, size_t bytes) {
    test_check(block != NULL && (uintptr_t)block % 16 == 0, "address");
    block->bytes = bytes;
    memset(block->rest, test_byte(block), bytes - sizeof(TestBlock));
}

static TestBlock* test_make(uint64_t* random) {
    size_t limit = test_random(random) % 8 == 0 ? 1200 : 120;
    size_t bytes = sizeof(TestBlock) + test_random(random) % limit;
    TestBlock* block;
    if (test_random(random) % 4 == 0) {
        block = (TestBlock*)aic_rt_small_calloc(bytes);
        for (size_t i = 0; i < bytes; ++i) {
            test_check(((unsigned char*)block)[i] == 0, "calloc");
        }
    } else {
        block = (TestBlock*)aic_rt_small_alloc(bytes);
    }
    test_fill(block, bytes);
    return block;
}

static void test_look(const TestBlock* block, unsigned char byte, size_t bytes) {
    for (size_t i = 0; i < bytes - sizeof(TestBlock); ++i) {
        test_check(block->rest[i] == byte, "contents");
    }
}

static void test_end(TestBlock* block) {
    if (block != NULL) {
        test_look(block, test_byte(block), block->bytes);
        aic_rt_small_free(block);
    }
}

static TestBlock* test_resize(TestBlock* block, uint64_t* random) {
    size_t old = block->bytes;
    size_t bytes = sizeof(TestBlock) + test_random(random) % 1200;
    unsigned char byte = test_byte(block);
    block = (TestBlock*)aic_rt_small_realloc(block, bytes);
    test_look(block, byte, old < bytes ? old : bytes);
    test_fill(block, bytes);
    return block;
}

/* The blocks that threads give to each other. */
static _Atomic(TestBlock*) test_slots[TEST_SLOTS];

static void* test_trade(void* raw) {
    uint64_t random = (uint64_t)(uintptr_t)raw * UINT64_C(0x9E3779B97F4A7C15) + 1;
    TestBlock* own[64] = {NULL};
    for (int i = 0; i < 40000; ++i) {
        size_t at = test_random(&random) % 64;
        if (own[at] == NULL) {
            own[at] = test_make(&random);
        } else if (test_random(&random) % 8 == 0) {
            own[at] = test_resize(own[at], &random);
        } else if (test_random(&random) % 2 == 0) {
            size_t slot = test_random(&random) % TEST_SLOTS;
            own[at] = atomic_exchange(&test_slots[slot], own[at]);
        } else {
            test_end(own[at]);
            own[at] = NULL;
        }
    }
    for (size_t i = 0; i < 64; ++i) {
        test_end(own[i]);
    }
    return NULL;
}

static void test_run(void* (*body)(void*), void* arg) {
    pthread_t thread;
    test_check(pthread_create(&thread, NULL, body, arg) == 0, "thread");
    test_check(pthread_join(thread, NULL) == 0, "join");
}

/* Threads that come and go use the pages of the ones before them. */
static void test_threads(void) {
    for (uintptr_t round = 0; round < 6; ++round) {
        pthread_t threads[TEST_THREADS];
        for (uintptr_t i = 0; i < TEST_THREADS; ++i) {
            void* seed = (void*)(round * TEST_THREADS + i + 1);
            test_check(pthread_create(&threads[i], NULL, test_trade, seed) == 0, "thread");
        }
        for (int i = 0; i < TEST_THREADS; ++i) {
            test_check(pthread_join(threads[i], NULL) == 0, "join");
        }
    }
    int pools = 0;
    for (AicRtPool* pool = aic_rt_pages.idle; pool != NULL; pool = pool->next_idle) {
        pools += 1;
    }
    test_check(pools <= TEST_THREADS, "a pool for each thread that ended");
    for (int i = 0; i < TEST_SLOTS; ++i) {
        test_end(atomic_exchange(&test_slots[i], NULL));
    }
}

#define TEST_WAITING 1000

static void* test_end_all(void* raw) {
    (void)raw;
    for (int i = 0; i < 2000000; ++i) {
        TestBlock* block;
        while ((block = atomic_exchange(&test_slots[i % TEST_SLOTS], NULL)) == NULL) {
            sched_yield();
        }
        test_end(block);
    }
    return NULL;
}

/* One thread makes blocks and another one ends them: the memory does not grow. */
static void test_pipeline(void) {
    size_t before = aic_rt_pages.used;
    pthread_t thread;
    test_check(pthread_create(&thread, NULL, test_end_all, NULL) == 0, "thread");
    uint64_t random = 7;
    for (int i = 0; i < 2000000; ++i) {
        TestBlock* block = (TestBlock*)aic_rt_small_alloc(24 + test_random(&random) % 64);
        test_fill(block, 24);
        while (atomic_load(&test_slots[i % TEST_SLOTS]) != NULL) {
            sched_yield();
        }
        atomic_store(&test_slots[i % TEST_SLOTS], block);
    }
    test_check(pthread_join(thread, NULL) == 0, "join");
    test_check(aic_rt_pages.used - before <= (size_t)1024 * 1024, "a pipeline needs more memory");
}

#define TEST_LIST 400000
static TestBlock* test_list[TEST_LIST];

static void test_list_make(void) {
    for (int i = 0; i < TEST_LIST; ++i) {
        test_list[i] = (TestBlock*)aic_rt_small_alloc(48);
        test_fill(test_list[i], 48);
    }
}

static void* test_list_change(void* raw) {
    (void)raw;
    for (int i = 0; i < TEST_LIST; ++i) {
        test_end(test_list[i]);
        test_list[i] = (TestBlock*)aic_rt_small_alloc(48);
        test_fill(test_list[i], 48);
    }
    return NULL;
}

static void test_list_end(void) {
    for (int i = 0; i < TEST_LIST; ++i) {
        test_end(test_list[i]);
    }
}

/* A thread ends the blocks of one that waits, and makes as many new ones. */
static void test_waiting(void) {
    test_list_make();
    size_t before = aic_rt_pages.used;
    test_run(test_list_change, NULL);
    test_check(aic_rt_pages.used - before <= (size_t)1024 * 1024, "the blocks of a thread that waits");
    test_list_end();
}

static void* test_mixed_change(void* raw) {
    uint64_t random = 5;
    for (int i = 0; i < TEST_LIST; ++i) {
        test_end(test_list[i]);
        test_list[i] = test_make(&random);
    }
    return raw;
}

/* The same with blocks of all sizes. */
static void test_waiting_mixed(void) {
    uint64_t random = 9;
    for (int i = 0; i < TEST_LIST; ++i) {
        test_list[i] = test_make(&random);
    }
    size_t before = aic_rt_pages.used;
    test_run(test_mixed_change, NULL);
    test_check(aic_rt_pages.used - before <= before / 10, "the mixed blocks of a thread that waits");
    test_list_end();
}

static atomic_int test_step;

static void test_wait_for(int step) {
    while (atomic_load(&test_step) != step) {
        sched_yield();
    }
}

static void* test_make_twice(void* raw) {
    test_list_make();
    atomic_store(&test_step, 1);
    test_wait_for(2);
    /* All blocks came back, so this needs no other page. */
    size_t before = aic_rt_pages.used;
    test_list_make();
    test_check(aic_rt_pages.used - before <= (size_t)1024 * 1024, "blocks that another thread keeps");
    test_list_end();
    return raw;
}

/* A thread that looks for blocks of one size leaves the other sizes to the other threads. */
static void test_other_size(void) {
    pthread_t thread;
    test_check(pthread_create(&thread, NULL, test_make_twice, NULL) == 0, "thread");
    test_wait_for(1);
    test_list_end();
    /* A block from a page that no thread had before: the thread looked everywhere else. */
    size_t before = aic_rt_pages.used;
    TestBlock* blocks = NULL;
    while (aic_rt_pages.used == before) {
        TestBlock* block = (TestBlock*)aic_rt_small_alloc(200);
        test_fill(block, 200);
        *(TestBlock**)(void*)block->rest = blocks;
        blocks = block;
    }
    atomic_store(&test_step, 2);
    test_check(pthread_join(thread, NULL) == 0, "join");
    while (blocks != NULL) {
        TestBlock* next = *(TestBlock**)(void*)blocks->rest;
        aic_rt_small_free(blocks);
        blocks = next;
    }
}

static size_t test_chunks(const AicRtPage* chunk) {
    size_t count = 0;
    for (; chunk != NULL; chunk = chunk->next_chunk) {
        count += 1;
    }
    return count;
}

/* Memory that the program does not need any more goes back to the system. */
static void test_rest(void) {
    test_list_make();
    test_list_end();
    for (int i = 0; i < 3; ++i) {
        struct timespec moment = {0, 250000000};
        (void)nanosleep(&moment, NULL);
        for (int k = 0; k < 2000; ++k) {
            test_list[k] = (TestBlock*)aic_rt_small_alloc(48);
        }
        for (int k = 0; k < 2000; ++k) {
            aic_rt_small_free(test_list[k]);
        }
    }
    size_t resting = test_chunks(aic_rt_pages.resting);
    test_check(resting * AIC_RT_CHUNK_BYTES >= (size_t)TEST_LIST * 48 * 9 / 10, "memory stays");
    /* The program can use it again. How much of it rests then depends on the threads before. */
    size_t before = aic_rt_pages.used;
    test_list_make();
    test_check(test_chunks(aic_rt_pages.resting) < resting, "the resting memory is not used");
    test_check(aic_rt_pages.used - before <= (size_t)1024 * 1024, "the resting memory is not enough");
    test_list_end();
}

static void* test_nothing_left(void* raw) {
    (void)raw;
    uint64_t random = 3;
    test_end(test_make(&random));
    (void)pthread_mutex_lock(&aic_rt_pages_lock);
    aic_rt_pools_ask(aic_rt_pool, 1);
    (void)pthread_mutex_unlock(&aic_rt_pages_lock);
    return NULL;
}

/* Without another page, blocks come from the system, and all of them can end. */
static void test_full(void) {
    test_list_make();
    size_t used = aic_rt_pages.used;
    size_t ready = aic_rt_pages.ready;
    aic_rt_pages.used = aic_rt_pages.ready = AIC_RT_PAGES_BYTES;
    static TestBlock* more[TEST_LIST];
    int from_system = 0;
    for (int i = 0; i < TEST_LIST; ++i) {
        more[i] = (TestBlock*)aic_rt_small_alloc(200);
        test_fill(more[i], 200);
        from_system += aic_rt_small_offset(more[i]) >= AIC_RT_PAGES_BYTES;
    }
    test_check(from_system > TEST_LIST / 2, "a page behind the last one");
    for (int i = 0; i < TEST_LIST; ++i) {
        test_end(more[i]);
    }
    aic_rt_pages.used = used;
    aic_rt_pages.ready = ready;
    test_list_end();
}

/* When no block is in use and no thread runs, each page is free. */
static void test_all_free(void) {
    aic_rt_pool_end(aic_rt_pool);
    (void)pthread_setspecific(aic_rt_pages.key, NULL);
    test_run(test_nothing_left, NULL);
    AicRtPool* pool = aic_rt_pages.pools;
    do {
        for (size_t size = 1; size < AIC_RT_SMALL_SIZES; ++size) {
            test_check(pool->borrowed[size].first == NULL, "a thread that ended keeps blocks");
            test_check(pool->sorted[size] == NULL && aic_rt_pages.sorted_len[size] == 0, "sorted");
        }
        test_check(atomic_load(&pool->returned) == NULL, "returned");
        pool = pool->next;
    } while (pool != aic_rt_pages.pools);
    size_t chunks = test_chunks(aic_rt_pages.empty) + test_chunks(aic_rt_pages.resting);
    test_check(aic_rt_pages.partial == NULL, "a page that no block uses");
    test_check(chunks * AIC_RT_CHUNK_BYTES == aic_rt_pages.used, "each chunk is in a list");
    test_check(test_chunks(aic_rt_pages.empty) == aic_rt_pages.empty_len, "empty_len");
}

int main(int argc, char** argv) {
    (void)argv;
    if (argc > 1) {
        /* As when the system does not give the range of addresses. */
        atomic_store(&aic_rt_pages_missing, 1);
        test_threads();
        test_check(!aic_rt_pages.is_open, "the range of addresses");
        printf("fine without pages\n");
        return 0;
    }
    test_threads();
    test_pipeline();
    test_waiting();
    test_waiting_mixed();
    test_other_size();
    test_rest();
    test_full();
    test_all_free();
    test_check(!atomic_load(&aic_rt_pages_missing), "the range of addresses");
    printf("fine\n");
    return 0;
}
