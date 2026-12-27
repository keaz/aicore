/*
 * Small blocks.
 *
 * Most blocks of a program are small and live for a short time. The allocator of the
 * system needs more time for one than the program needs to use it, so counted blocks of
 * up to AIC_RT_SMALL_BYTES come from here.
 *
 * - One large range of addresses holds pages of 4 KB. Each page has blocks of one size
 *   and belongs to the pool of one thread. Its AicRtPage is in a table in front of the
 *   pages, so the address of a block leads to its page without a search. The address also
 *   tells whether a block is from here or from the system.
 * - Only the thread of a pool takes blocks from its pages and puts them back, without a
 *   lock and without atomic operations. A thread that ends a block of another pool puts
 *   it into the list `returned` of that pool. The thread of the pool looks there before
 *   it takes another page.
 * - 16 pages are a chunk. A chunk without a page in use rests for a moment, and then
 *   its memory goes back to the system.
 * - The pool of a thread that ends waits for the next thread, together with the pages
 *   that still have blocks in use.
 *
 * A thread that waits for a long time does not look into its list. So a thread that
 * needs more memory first looks there for blocks of the size it needs, and uses them for
 * its own values. They stay blocks of the other pool. It takes no more than a page has,
 * and sorts the others for the next one that looks, because nobody else can reach the
 * blocks that a thread keeps for itself.
 *
 * The system allocates everything in builds that check memory or threads, in builds with
 * `--system-allocator`, on other systems than macOS and Linux, and when the range of
 * addresses is not available, for example under a limit for them.
 */
#ifdef AIC_RT_HAS_SMALL_BLOCKS
#define AIC_RT_SMALL_STEP 16
#define AIC_RT_SMALL_SIZES (AIC_RT_SMALL_BYTES / AIC_RT_SMALL_STEP + 1)
#define AIC_RT_PAGE_BITS 12
#define AIC_RT_PAGE_BYTES ((size_t)1 << AIC_RT_PAGE_BITS)
#define AIC_RT_CHUNK_PAGES 16
#define AIC_RT_CHUNK_BYTES (AIC_RT_PAGE_BYTES * AIC_RT_CHUNK_PAGES)
#define AIC_RT_CHUNK_ALL_FREE ((1u << AIC_RT_CHUNK_PAGES) - 1)
/* Addresses for 64 GB of blocks. They need no memory before their first use. */
#define AIC_RT_PAGES_BYTES ((size_t)1 << 36)
/* The program can use this many bytes more after each call of the system. */
#define AIC_RT_PAGES_STEP ((size_t)4 * 1024 * 1024)
/* A pool keeps this many empty pages. */
#define AIC_RT_POOL_EMPTY_PAGES 8
/* A chunk that nobody needed for this long goes back to the system. */
#define AIC_RT_CHUNK_REST_NS INT64_C(200000000)
/* A thread gets a pool after so many blocks. Most tasks of some programs only wait and need
 * fewer, and a page for each size would be more memory than all their values. */
#define AIC_RT_POOL_AFTER 128
#ifdef __APPLE__
#define AIC_RT_CHUNK_CLOCK CLOCK_MONOTONIC_RAW_APPROX
#else
#define AIC_RT_CHUNK_CLOCK CLOCK_MONOTONIC_COARSE
#endif
/* A thread that needs a chunk looks into the lists of so many other pools. */
#define AIC_RT_POOLS_TO_ASK 16

/* Free blocks of one size, linked by their first word. */
typedef struct {
    void* first;
    uint32_t used; /* the blocks in use, and one more while the pool takes blocks here */
    uint32_t size; /* in steps */
} AicRtFreeBlocks;

/* Only the thread of the pool uses a page. The others read `pool`, which stays the same
 * while a block of the page is in use. The last three fields are for the whole chunk, in
 * its first page, and belong to the lock. Two threads never write to one cache line. */
typedef struct AicRtPage {
    AicRtFreeBlocks blocks;
    struct AicRtPool* pool;
    struct AicRtPage* next;
    struct AicRtPage* prev;
    struct AicRtPage* next_chunk;
    struct AicRtPage* prev_chunk;
    uint32_t free_pages; /* a bit for each page without a pool */
} __attribute__((aligned(128))) AicRtPage;

/* The part of the table for so many bytes of blocks. */
#define AIC_RT_PAGE_TABLE_BYTES(bytes) (((bytes) >> AIC_RT_PAGE_BITS) * sizeof(AicRtPage))

typedef struct AicRtPool {
    /* The page for the next block of a size, or an entry of `borrowed`, or
     * aic_rt_no_blocks. */
    AicRtFreeBlocks* current[AIC_RT_SMALL_SIZES];
    /* Other pages that have free blocks. A page without one is in no list. */
    AicRtPage* partial[AIC_RT_SMALL_SIZES];
    /* Blocks of other pools. An entry has none when it is not in `current`. */
    AicRtFreeBlocks borrowed[AIC_RT_SMALL_SIZES];
    AicRtPage* empty;
    int empty_len;
    /* These four belong to the lock. */
    int has_thread;
    struct AicRtPool* next; /* the ring of all pools */
    struct AicRtPool* next_idle;
    void* sorted[AIC_RT_SMALL_SIZES]; /* blocks of this pool from `returned`, by size */
    unsigned char gap[128];
    _Atomic(void*) returned;
    atomic_int has_sorted;
    unsigned char end_gap[128];
} AicRtPool;

static AicRtFreeBlocks aic_rt_no_blocks;
/* The pool of a thread that has none. It is never written. */
static AicRtPool aic_rt_no_pool = {
    .current = {[0 ... AIC_RT_SMALL_SIZES - 1] = &aic_rt_no_blocks}
};
static _Thread_local AicRtPool* aic_rt_pool = &aic_rt_no_pool;
static _Thread_local int aic_rt_blocks_without_pool;

/* The address of the first page. Without the range, no block is near it. */
static _Atomic uintptr_t aic_rt_pages_at = UINTPTR_MAX / 2;

/* The system did not give the range of addresses. */
static atomic_int aic_rt_pages_missing;

/* Everything about pages without a pool, and about pools. It is the innermost lock. */
static pthread_mutex_t aic_rt_pages_lock = PTHREAD_MUTEX_INITIALIZER;
static struct {
    int is_open;
    size_t ready;        /* the bytes behind the first page that can be used */
    size_t used;         /* the bytes that a chunk had at least once */
    AicRtPage* partial;  /* chunks with some free pages */
    AicRtPage* empty;    /* chunks with free pages only */
    AicRtPage* resting;  /* the same, and their memory went back to the system */
    size_t empty_len;
    size_t empty_least;  /* the smallest `empty_len` since `rest_from` */
    int64_t rest_from;
    size_t sorted_len[AIC_RT_SMALL_SIZES]; /* the blocks in `sorted` of all pools */
    AicRtPool* pools;    /* any pool of the ring */
    AicRtPool* idle;     /* the pools without a thread */
    pthread_key_t key;   /* tells when a thread ends */
} aic_rt_pages;

static AicRtPage* aic_rt_page_at(uintptr_t offset) {
    uintptr_t table = atomic_load_explicit(&aic_rt_pages_at, memory_order_relaxed) -
        AIC_RT_PAGE_TABLE_BYTES(AIC_RT_PAGES_BYTES);
    return (AicRtPage*)table + (offset >> AIC_RT_PAGE_BITS);
}

/* Where the block is behind the first page. AIC_RT_PAGES_BYTES and more for a block of
 * the system. */
static uintptr_t aic_rt_small_offset(const void* block) {
    return (uintptr_t)block - atomic_load_explicit(&aic_rt_pages_at, memory_order_relaxed);
}

static size_t aic_rt_page_index(const AicRtPage* page) {
    return (size_t)(page - aic_rt_page_at(0));
}

static unsigned char* aic_rt_page_bytes(const AicRtPage* page) {
    uintptr_t at = atomic_load_explicit(&aic_rt_pages_at, memory_order_relaxed);
    return (unsigned char*)(at + (aic_rt_page_index(page) << AIC_RT_PAGE_BITS));
}

static void aic_rt_chunk_link(AicRtPage** list, AicRtPage* chunk) {
    chunk->prev_chunk = NULL;
    chunk->next_chunk = *list;
    if (*list != NULL) {
        (*list)->prev_chunk = chunk;
    }
    *list = chunk;
}

static void aic_rt_chunk_unlink(AicRtPage** list, AicRtPage* chunk) {
    if (chunk->prev_chunk != NULL) {
        chunk->prev_chunk->next_chunk = chunk->next_chunk;
    } else {
        *list = chunk->next_chunk;
    }
    if (chunk->next_chunk != NULL) {
        chunk->next_chunk->prev_chunk = chunk->prev_chunk;
    }
}

/* The caller has the lock. */
static void aic_rt_page_give(AicRtPage* page) {
    size_t place = aic_rt_page_index(page) % AIC_RT_CHUNK_PAGES;
    AicRtPage* chunk = page - place;
    page->pool = NULL;
    if (chunk->free_pages == 0) {
        aic_rt_chunk_link(&aic_rt_pages.partial, chunk);
    }
    chunk->free_pages |= 1u << place;
    if (chunk->free_pages == AIC_RT_CHUNK_ALL_FREE) {
        aic_rt_chunk_unlink(&aic_rt_pages.partial, chunk);
        aic_rt_chunk_link(&aic_rt_pages.empty, chunk);
        aic_rt_pages.empty_len += 1;
    }
}

/* Gives the memory of the chunks back that nobody needed for a while. The caller has the
 * lock, which is free during the calls of the system. */
static void aic_rt_chunks_rest(void) {
    if (aic_rt_pages.empty_len == 0) {
        aic_rt_pages.empty_least = 0;
        return;
    }
    struct timespec moment;
    (void)clock_gettime(AIC_RT_CHUNK_CLOCK, &moment);
    int64_t now = (int64_t)moment.tv_sec * INT64_C(1000000000) + moment.tv_nsec;
    if (now - aic_rt_pages.rest_from < AIC_RT_CHUNK_REST_NS) {
        return;
    }
    size_t count = aic_rt_pages.empty_least;
    AicRtPage* chunks = NULL;
    for (size_t i = 0; i < count; ++i) {
        AicRtPage* chunk = aic_rt_pages.empty;
        aic_rt_chunk_unlink(&aic_rt_pages.empty, chunk);
        aic_rt_chunk_link(&chunks, chunk);
    }
    aic_rt_pages.empty_len -= count;
    aic_rt_pages.empty_least = aic_rt_pages.empty_len;
    aic_rt_pages.rest_from = now;
    if (count == 0) {
        return;
    }
    (void)pthread_mutex_unlock(&aic_rt_pages_lock);
    for (AicRtPage* chunk = chunks; chunk != NULL; chunk = chunk->next_chunk) {
#ifdef __APPLE__
        (void)madvise(aic_rt_page_bytes(chunk), AIC_RT_CHUNK_BYTES, MADV_FREE_REUSABLE);
#else
        (void)madvise(aic_rt_page_bytes(chunk), AIC_RT_CHUNK_BYTES, MADV_DONTNEED);
#endif
    }
    (void)pthread_mutex_lock(&aic_rt_pages_lock);
    while (chunks != NULL) {
        AicRtPage* chunk = chunks;
        chunks = chunk->next_chunk;
        aic_rt_chunk_link(&aic_rt_pages.resting, chunk);
    }
}

/* Gives the empty pages of the pool back, but for `keep` of them. */
static void aic_rt_pool_give(AicRtPool* pool, int keep) {
    if (pool->empty_len <= keep) {
        return;
    }
    (void)pthread_mutex_lock(&aic_rt_pages_lock);
    while (pool->empty_len > keep) {
        AicRtPage* page = pool->empty;
        pool->empty = page->next;
        pool->empty_len -= 1;
        aic_rt_page_give(page);
    }
    aic_rt_chunks_rest();
    (void)pthread_mutex_unlock(&aic_rt_pages_lock);
}

static void aic_rt_page_link(AicRtPool* pool, AicRtPage* page) {
    AicRtPage** list = &pool->partial[page->blocks.size];
    page->prev = NULL;
    page->next = *list;
    if (*list != NULL) {
        (*list)->prev = page;
    }
    *list = page;
}

static void aic_rt_page_unlink(AicRtPool* pool, AicRtPage* page) {
    if (page->prev != NULL) {
        page->prev->next = page->next;
    } else {
        pool->partial[page->blocks.size] = page->next;
    }
    if (page->next != NULL) {
        page->next->prev = page->prev;
    }
}

/* A block came back to a page that had no other free block, or that has no block in use
 * any more. */
static AIC_RT_NOINLINE void aic_rt_page_changed(AicRtPool* pool, AicRtPage* page, int was_full) {
    if (pool->current[page->blocks.size] == &page->blocks) {
        return;
    }
    if (was_full) {
        aic_rt_page_link(pool, page);
    }
    if (page->blocks.used == 0) {
        aic_rt_page_unlink(pool, page);
        page->next = pool->empty;
        pool->empty = page;
        pool->empty_len += 1;
        /* The pool of another thread has none, and the caller has the lock. */
        if (pool->empty_len > 2 * AIC_RT_POOL_EMPTY_PAGES && pool == aic_rt_pool) {
            aic_rt_pool_give(pool, AIC_RT_POOL_EMPTY_PAGES);
        }
    }
}

/* Puts a block back into a page of `pool`. Only the thread of the pool does that. */
static AIC_RT_INLINE void aic_rt_pool_put(AicRtPool* pool, AicRtPage* page, void* block) {
    void* first = page->blocks.first;
    *(void**)block = first;
    page->blocks.first = block;
    page->blocks.used -= 1;
    if (first == NULL || page->blocks.used == 0) {
        aic_rt_page_changed(pool, page, first == NULL);
    }
}

/* The blocks from the list for other threads. */
static void* aic_rt_pool_take_returned(AicRtPool* pool) {
    if (atomic_load_explicit(&pool->returned, memory_order_relaxed) == NULL) {
        return NULL;
    }
    return atomic_exchange_explicit(&pool->returned, NULL, memory_order_acquire);
}

static void aic_rt_pool_put_all(AicRtPool* pool, void* block) {
    while (block != NULL) {
        void* next = *(void**)block;
        aic_rt_pool_put(pool, aic_rt_page_at(aic_rt_small_offset(block)), block);
        block = next;
    }
}

static void aic_rt_pool_collect(AicRtPool* pool) {
    aic_rt_pool_put_all(pool, aic_rt_pool_take_returned(pool));
}

/* Another thread looks for blocks of one size. The caller has the lock. */
static void aic_rt_pool_sort(AicRtPool* pool) {
    void* block = aic_rt_pool_take_returned(pool);
    if (block != NULL) {
        atomic_store_explicit(&pool->has_sorted, 1, memory_order_relaxed);
    }
    while (block != NULL) {
        void* next = *(void**)block;
        size_t size = aic_rt_page_at(aic_rt_small_offset(block))->blocks.size;
        *(void**)block = pool->sorted[size];
        pool->sorted[size] = block;
        aic_rt_pages.sorted_len[size] += 1;
        block = next;
    }
}

/* All sorted blocks as one list. The caller has the lock. */
static void* aic_rt_pool_take_sorted(AicRtPool* pool) {
    if (!atomic_load_explicit(&pool->has_sorted, memory_order_relaxed)) {
        return NULL;
    }
    atomic_store_explicit(&pool->has_sorted, 0, memory_order_relaxed);
    void* blocks = NULL;
    for (size_t size = 1; size < AIC_RT_SMALL_SIZES; ++size) {
        void* block = pool->sorted[size];
        pool->sorted[size] = NULL;
        while (block != NULL) {
            void* next = *(void**)block;
            *(void**)block = blocks;
            blocks = block;
            aic_rt_pages.sorted_len[size] -= 1;
            block = next;
        }
    }
    return blocks;
}

/* The thread of the pool takes back what other threads sorted and did not use. */
static AIC_RT_NOINLINE void aic_rt_pool_collect_sorted(AicRtPool* pool) {
    (void)pthread_mutex_lock(&aic_rt_pages_lock);
    void* blocks = aic_rt_pool_take_sorted(pool);
    (void)pthread_mutex_unlock(&aic_rt_pages_lock);
    aic_rt_pool_put_all(pool, blocks);
}

/* The block belongs to the pool of another thread, or to one without a thread. */
static AIC_RT_NOINLINE void aic_rt_small_return(AicRtPool* pool, void* block) {
    void* first = atomic_load_explicit(&pool->returned, memory_order_relaxed);
    do {
        *(void**)block = first;
    } while (!atomic_compare_exchange_weak_explicit(
        &pool->returned, &first, block, memory_order_release, memory_order_relaxed
    ));
}

static AIC_RT_INLINE void aic_rt_small_free(void* block) {
    uintptr_t offset = aic_rt_small_offset(block);
    if (offset >= AIC_RT_PAGES_BYTES) {
        aic_rt_sys_free(block);
        return;
    }
    AicRtPage* page = aic_rt_page_at(offset);
    AicRtPool* pool = aic_rt_pool;
    if (page->pool != pool) {
        aic_rt_small_return(page->pool, block);
        return;
    }
    aic_rt_pool_put(pool, page, block);
}

/* The thread of the pool ended. */
static void aic_rt_pool_end(void* raw) {
    AicRtPool* pool = (AicRtPool*)raw;
    aic_rt_pool = pool; /* the system can have cleared it already */
    for (size_t size = 1; size < AIC_RT_SMALL_SIZES; ++size) {
        AicRtFreeBlocks* blocks = pool->current[size];
        pool->current[size] = &aic_rt_no_blocks;
        if (blocks == &pool->borrowed[size]) {
            while (blocks->first != NULL) {
                void* block = blocks->first;
                blocks->first = *(void**)block;
                aic_rt_small_free(block);
            }
        } else if (blocks != &aic_rt_no_blocks) {
            blocks->used -= 1;
            if (blocks->first != NULL) {
                aic_rt_page_changed(pool, (AicRtPage*)blocks, 1);
            }
        }
    }
    aic_rt_pool_collect(pool);
    aic_rt_pool_collect_sorted(pool);
    aic_rt_pool_give(pool, 0);
    aic_rt_pool = &aic_rt_no_pool;
    (void)pthread_mutex_lock(&aic_rt_pages_lock);
    pool->has_thread = 0;
    pool->next_idle = aic_rt_pages.idle;
    aic_rt_pages.idle = pool;
    (void)pthread_mutex_unlock(&aic_rt_pages_lock);
}

/* The caller has the lock. */
static int aic_rt_pages_open(void) {
    if (aic_rt_pages.is_open || atomic_load(&aic_rt_pages_missing)) {
        return aic_rt_pages.is_open;
    }
    atomic_store(&aic_rt_pages_missing, 1);
    size_t table = AIC_RT_PAGE_TABLE_BYTES(AIC_RT_PAGES_BYTES);
    size_t bytes = table + AIC_RT_PAGES_BYTES + AIC_RT_PAGES_STEP;
    void* range = mmap(NULL, bytes, PROT_NONE, MAP_PRIVATE | MAP_ANON | MAP_NORESERVE, -1, 0);
    if (range == MAP_FAILED) {
        return 0;
    }
    if (pthread_key_create(&aic_rt_pages.key, aic_rt_pool_end) != 0) {
        (void)munmap(range, bytes);
        return 0;
    }
    uintptr_t start = (uintptr_t)range + AIC_RT_PAGES_STEP - 1;
    start -= start % AIC_RT_PAGES_STEP;
    atomic_store_explicit(&aic_rt_pages_at, start + table, memory_order_relaxed);
    aic_rt_pages.is_open = 1;
    atomic_store(&aic_rt_pages_missing, 0);
    return 1;
}

/* Makes AIC_RT_PAGES_STEP more bytes usable, with their part of the table. */
static int aic_rt_pages_grow(void) {
    size_t from = aic_rt_pages.ready;
    size_t table = AIC_RT_PAGE_TABLE_BYTES(AIC_RT_PAGES_STEP);
#ifdef __linux__
    /* A small program must not get 2 MB for its first block. */
    if (from == 0) {
        (void)madvise(aic_rt_page_bytes(aic_rt_page_at(0)), AIC_RT_PAGES_STEP, MADV_NOHUGEPAGE);
    }
#endif
    if (from == AIC_RT_PAGES_BYTES ||
        mprotect(aic_rt_page_at(from), table, PROT_READ | PROT_WRITE) != 0 ||
        mprotect(
            aic_rt_page_bytes(aic_rt_page_at(from)), AIC_RT_PAGES_STEP, PROT_READ | PROT_WRITE
        ) != 0) {
        return 0;
    }
    aic_rt_pages.ready += AIC_RT_PAGES_STEP;
    return 1;
}

/* A pool for a new thread. The caller has the lock. NULL when there is no memory. */
static AicRtPool* aic_rt_pool_new(void) {
    AicRtPool* pool = aic_rt_pages.idle;
    if (pool != NULL) {
        aic_rt_pages.idle = pool->next_idle;
        return pool;
    }
    pool = (AicRtPool*)aic_rt_sys_try_calloc(1, sizeof(AicRtPool));
    if (pool == NULL) {
        return NULL;
    }
    for (size_t size = 0; size < AIC_RT_SMALL_SIZES; ++size) {
        pool->current[size] = &aic_rt_no_blocks;
    }
    AicRtPool* ring = aic_rt_pages.pools;
    pool->next = ring == NULL ? pool : ring->next;
    if (ring != NULL) {
        ring->next = pool;
    }
    aic_rt_pages.pools = pool;
    return pool;
}

/* The pool of this thread, which has none in `aic_rt_pool`. NULL when it can have none. */
static AicRtPool* aic_rt_pool_start(void) {
    (void)pthread_mutex_lock(&aic_rt_pages_lock);
    AicRtPool* pool = NULL;
    if (aic_rt_pages_open()) {
        /* At the end of a thread, the system can clear `aic_rt_pool` first. */
        pool = (AicRtPool*)pthread_getspecific(aic_rt_pages.key);
        if (pool == NULL && (pool = aic_rt_pool_new()) != NULL) {
            pool->has_thread = pthread_setspecific(aic_rt_pages.key, pool) == 0;
            if (!pool->has_thread) {
                pool->next_idle = aic_rt_pages.idle;
                aic_rt_pages.idle = pool;
                pool = NULL;
            }
        }
    }
    (void)pthread_mutex_unlock(&aic_rt_pages_lock);
    if (pool != NULL) {
        aic_rt_pool = pool;
    }
    return pool;
}

/* Looks for blocks that wait in the lists of other pools. A pool without a thread takes
 * them back, which can give pages. From a pool with a thread, `pool` borrows blocks of one
 * size, at most as many as a page has. The caller has the lock. */
static void aic_rt_pools_ask(AicRtPool* pool, size_t size) {
    size_t wanted = AIC_RT_PAGE_BYTES / (size * AIC_RT_SMALL_STEP);
    AicRtFreeBlocks* borrowed = &pool->borrowed[size];
    AicRtPool* last = aic_rt_pages.pools;
    for (int i = 0; i < AIC_RT_POOLS_TO_ASK; ++i) {
        AicRtPool* other = aic_rt_pages.pools->next;
        if (other != pool && !other->has_thread) {
            aic_rt_pool_collect(other);
            aic_rt_pool_put_all(other, aic_rt_pool_take_sorted(other));
            while (other->empty != NULL) {
                AicRtPage* page = other->empty;
                other->empty = page->next;
                aic_rt_page_give(page);
            }
            other->empty_len = 0;
        } else if (other != pool) {
            aic_rt_pool_sort(other);
            while (other->sorted[size] != NULL) {
                if (wanted == 0) {
                    return; /* and the next one starts with the same pool */
                }
                void* block = other->sorted[size];
                other->sorted[size] = *(void**)block;
                *(void**)block = borrowed->first;
                borrowed->first = block;
                aic_rt_pages.sorted_len[size] -= 1;
                wanted -= 1;
            }
        }
        aic_rt_pages.pools = other;
        if (other == last) {
            return;
        }
    }
}

/* A page without a pool. The caller has the lock. NULL when there is no memory. */
static AicRtPage* aic_rt_page_find(void) {
    AicRtPage* chunk = aic_rt_pages.partial;
    if (chunk == NULL) {
        if (aic_rt_pages.empty != NULL) {
            chunk = aic_rt_pages.empty;
            aic_rt_chunk_unlink(&aic_rt_pages.empty, chunk);
            aic_rt_pages.empty_len -= 1;
            if (aic_rt_pages.empty_len < aic_rt_pages.empty_least) {
                aic_rt_pages.empty_least = aic_rt_pages.empty_len;
            }
        } else if (aic_rt_pages.resting != NULL) {
            chunk = aic_rt_pages.resting;
            aic_rt_chunk_unlink(&aic_rt_pages.resting, chunk);
#ifdef __APPLE__
            (void)madvise(aic_rt_page_bytes(chunk), AIC_RT_CHUNK_BYTES, MADV_FREE_REUSE);
#endif
        } else if (aic_rt_pages.used < aic_rt_pages.ready || aic_rt_pages_grow()) {
            chunk = aic_rt_page_at(aic_rt_pages.used);
            aic_rt_pages.used += AIC_RT_CHUNK_BYTES;
            chunk->free_pages = AIC_RT_CHUNK_ALL_FREE;
        } else {
            return NULL;
        }
        aic_rt_chunk_link(&aic_rt_pages.partial, chunk);
    }
    unsigned place = (unsigned)__builtin_ctz(chunk->free_pages);
    chunk->free_pages &= ~(1u << place);
    if (chunk->free_pages == 0) {
        aic_rt_chunk_unlink(&aic_rt_pages.partial, chunk);
    }
    return chunk + place;
}

/* A page for blocks of one size, with all of them free. NULL when there is no memory, or
 * when blocks of other pools are there instead. */
static AicRtPage* aic_rt_page_take(AicRtPool* pool, size_t size) {
    AicRtPage* page = pool->empty;
    if (page != NULL) {
        pool->empty = page->next;
        pool->empty_len -= 1;
    } else {
        (void)pthread_mutex_lock(&aic_rt_pages_lock);
        int has_page = aic_rt_pages.partial != NULL || aic_rt_pages.empty != NULL;
        if (!has_page || aic_rt_pages.sorted_len[size] != 0) {
            aic_rt_pools_ask(pool, size);
        }
        if (pool->borrowed[size].first == NULL) {
            page = aic_rt_page_find();
            aic_rt_chunks_rest();
        }
        (void)pthread_mutex_unlock(&aic_rt_pages_lock);
        if (page == NULL) {
            return NULL;
        }
    }
    size_t bytes = size * AIC_RT_SMALL_STEP;
    unsigned char* first = aic_rt_page_bytes(page);
    unsigned char* last = first + (AIC_RT_PAGE_BYTES / bytes - 1) * bytes;
    for (unsigned char* block = first; block < last; block += bytes) {
        *(void**)(void*)block = block + bytes;
    }
    *(void**)(void*)last = NULL;
    page->pool = pool;
    page->blocks.first = first;
    page->blocks.used = 0;
    page->blocks.size = (uint32_t)size;
    return page;
}

/* `current` has no free block of this size. */
static AIC_RT_NOINLINE void* aic_rt_small_alloc_more(size_t size) {
    AicRtPool* pool = aic_rt_pool;
    if (pool == &aic_rt_no_pool) {
        if (aic_rt_blocks_without_pool < AIC_RT_POOL_AFTER) {
            aic_rt_blocks_without_pool += 1;
            pool = NULL;
        } else {
            pool = atomic_load_explicit(&aic_rt_pages_missing, memory_order_relaxed)
                ? NULL
                : aic_rt_pool_start();
        }
        if (pool == NULL) {
            return aic_rt_sys_try_malloc(size * AIC_RT_SMALL_STEP);
        }
    }
    aic_rt_pool_collect(pool);
    AicRtFreeBlocks* blocks = pool->current[size];
    if (blocks->first == NULL && pool->partial[size] == NULL && pool->empty == NULL &&
        atomic_load_explicit(&pool->has_sorted, memory_order_relaxed)) {
        aic_rt_pool_collect_sorted(pool);
    }
    if (blocks->first == NULL) {
        if (blocks != &aic_rt_no_blocks && blocks != &pool->borrowed[size]) {
            blocks->used -= 1;
        }
        blocks = &pool->borrowed[size];
        if (blocks->first == NULL) {
            AicRtPage* page = pool->partial[size];
            if (page != NULL) {
                aic_rt_page_unlink(pool, page);
            } else {
                page = aic_rt_page_take(pool, size);
            }
            if (page != NULL) {
                blocks = &page->blocks;
                blocks->used += 1;
            }
        }
        pool->current[size] = blocks;
        if (blocks->first == NULL) {
            return aic_rt_sys_try_malloc(size * AIC_RT_SMALL_STEP);
        }
    }
    void* block = blocks->first;
    blocks->first = *(void**)block;
    blocks->used += 1;
    return block;
}

static void* aic_rt_small_alloc(size_t bytes) {
    if (bytes > AIC_RT_SMALL_BYTES) {
        return aic_rt_sys_try_malloc(bytes);
    }
    size_t size = (bytes + AIC_RT_SMALL_STEP - 1) / AIC_RT_SMALL_STEP;
    AicRtFreeBlocks* blocks = aic_rt_pool->current[size];
    void* block = blocks->first;
    if (block == NULL) {
        return aic_rt_small_alloc_more(size);
    }
    blocks->first = *(void**)block;
    blocks->used += 1;
    return block;
}

static void* aic_rt_small_calloc(size_t bytes) {
    if (bytes > AIC_RT_SMALL_BYTES) {
        return aic_rt_sys_try_calloc(1, bytes);
    }
    void* block = aic_rt_small_alloc(bytes);
    return block == NULL ? NULL : memset(block, 0, bytes);
}

static void* aic_rt_small_realloc(void* block, size_t bytes) {
    uintptr_t offset = aic_rt_small_offset(block);
    if (offset >= AIC_RT_PAGES_BYTES) {
        return aic_rt_sys_try_realloc(block, bytes);
    }
    size_t room = aic_rt_page_at(offset)->blocks.size * (size_t)AIC_RT_SMALL_STEP;
    if (bytes <= room && bytes > room / 2) {
        return block;
    }
    void* other = aic_rt_small_alloc(bytes);
    if (other != NULL) {
        memcpy(other, block, bytes < room ? bytes : room);
        aic_rt_small_free(block);
    }
    return other;
}
#endif
