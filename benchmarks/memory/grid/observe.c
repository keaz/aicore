// Probe builds only. Sample the vectors while they are live, then sample
// process counters on both sides of the same drop. Never time these builds.
#if defined(__linux__)
#define _GNU_SOURCE 1
#include <malloc.h>
#include <unistd.h>
#elif defined(__APPLE__)
#include <mach/mach.h>
#include <malloc/malloc.h>
#endif
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#ifdef GRID_AIC
#define aic_rt_vec_release grid_real_release
#include "runtime.c"
#undef aic_rt_vec_release
#define HEADER AIC_RT_BLOCK_HEADER
#else
#define HEADER 0
#endif

typedef struct {
    int64_t rss, heap_in_use, heap_reserved;
} Sample;

static Sample sample(void) {
    Sample result = {-1, -1, -1};
#ifdef __APPLE__
    mach_task_basic_info_data_t info;
    mach_msg_type_number_t count = MACH_TASK_BASIC_INFO_COUNT;
    if (task_info(mach_task_self(), MACH_TASK_BASIC_INFO, (task_info_t)&info, &count) == KERN_SUCCESS)
        result.rss = info.resident_size;
    malloc_statistics_t stats;
    malloc_zone_statistics(NULL, &stats);
    result.heap_in_use = stats.size_in_use;
    result.heap_reserved = stats.size_allocated;
#elif defined(__linux__)
    FILE* statm = fopen("/proc/self/statm", "r");
    long pages;
    if (statm) {
        if (fscanf(statm, "%*d%ld", &pages) == 1)
            result.rss = pages * sysconf(_SC_PAGESIZE);
        fclose(statm);
    }
#if defined(__GLIBC__) && defined(__GLIBC_PREREQ)
#if __GLIBC_PREREQ(2, 33)
    struct mallinfo2 stats = mallinfo2();
    result.heap_in_use = stats.uordblks + stats.hblkhd;
    result.heap_reserved = stats.arena + stats.hblkhd;
#endif
#endif
#endif
    return result;
}

static size_t usable(const void* data) {
    const void* allocation = (const unsigned char*)data - HEADER;
#ifdef AIC_RT_HAS_SMALL_BLOCKS
    uintptr_t offset = aic_rt_small_offset((void*)allocation);
    if (offset < AIC_RT_PAGES_BYTES)
        return aic_rt_page_at(offset)->blocks.size * AIC_RT_SMALL_STEP;
#endif
#ifdef __APPLE__
    return malloc_size(allocation);
#elif defined(__linux__)
    return malloc_usable_size((void*)allocation);
#else
    return 0;
#endif
}

static struct {
    size_t rows, outer_capacity, outer_usable, cells, slots, row_usable;
    Sample before;
} group;

void grid_begin(size_t rows, size_t capacity, const void* storage) {
    memset(&group, 0, sizeof(group));
    assert(rows > 0 && rows <= capacity && storage);
    group.rows = rows;
    group.outer_capacity = capacity;
    group.outer_usable = usable(storage);
    assert(group.outer_usable >= capacity * 24 + HEADER);
}

void grid_row(size_t len, size_t capacity, const void* storage) {
    assert(len > 0 && len <= capacity && storage);
    size_t bytes = usable(storage);
    assert(bytes >= capacity * 8 + HEADER);
    group.cells += len;
    group.slots += capacity;
    group.row_usable += bytes;
}

void grid_before_drop(void) {
    group.before = sample();
}

void grid_after_drop(void) {
    Sample after = sample();
    fprintf(stderr, "%zu %zu %zu %zu %zu %zu %zu %lld %lld %lld %lld %lld %lld\n",
        group.rows, group.outer_capacity, group.outer_usable, group.cells, group.slots,
        group.row_usable, (size_t)HEADER,
        (long long)group.before.rss, (long long)group.before.heap_in_use,
        (long long)group.before.heap_reserved, (long long)after.rss,
        (long long)after.heap_in_use, (long long)after.heap_reserved);
}

#ifdef GRID_AIC
// The measured phases contain only dense vectors of unique numeric rows.
// Copy the metadata rather than aliasing generated LLVM values as C structs.
typedef struct { uint64_t data; int64_t len, capacity; } Row;
_Static_assert(sizeof(Row) == 24, "requires the 64-bit vector layout");

void aic_rt_vec_release(const unsigned char* ptr, int64_t capacity, int64_t elem,
                        const AicRtElemOps* ops) {
    int grid = ptr && elem == sizeof(Row) && ops && aic_rt_block_count(aic_rt_block_of(ptr)) == 1;
    if (grid) {
        int64_t rows = aic_rt_vec_committed(aic_rt_block_of(ptr));
        grid_begin(rows, capacity, ptr);
        for (int64_t i = 0; i < rows; i++) {
            Row row;
            memcpy(&row, ptr + i * sizeof(Row), sizeof(row));
            const unsigned char* data = (const void*)(uintptr_t)row.data;
            assert(data && aic_rt_block_count(aic_rt_block_of(data)) == 1);
            grid_row(row.len, row.capacity, data);
        }
        grid_before_drop();
    }
    grid_real_release(ptr, capacity, elem, ops);
    if (grid)
        grid_after_drop();
}
#endif
