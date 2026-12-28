/* tests/runtime_functions_tests.rs builds this with the runtime and sanitizers. */
#include "runtime.c"
#include <assert.h>
#include <stddef.h>

typedef struct {
    _Alignas(16) int64_t number;
    int64_t other;
} Value;

typedef struct {
    int64_t key;
    Value value;
} Entry;

static const AicRtMapType table = {
    .id = 1, .key_kind = AIC_RT_MAP_KEY_INT, .key_size = sizeof(int64_t),
    .value_offset = offsetof(Entry, value), .value_size = sizeof(Value), .entry_size = sizeof(Entry),
};
static int64_t handle;

/* Use the full range of each width without allocating a very large map. */
static void check_cells(size_t cap, size_t width) {
    assert(aic_rt_map_index_width(cap) == width);
    AicMapSlot slot = {.cap = cap, .index = calloc(3, width)};
    AicMapIndex index = aic_rt_map_index(&slot);
    aic_rt_map_index_set(index, 0, (uint32_t)cap);
    aic_rt_map_index_set(index, 2, (uint32_t)cap - 1);
    assert(aic_rt_map_index_get(index, 0) == cap);
    assert(aic_rt_map_index_get(index, 1) == 0);
    assert(aic_rt_map_index_get(index, 2) == cap - 1);
    free(slot.index);
}

#ifdef AIC_RT_CHECK_LEAKS
/* Exercise the size and allocator failures without actually exhausting memory. */
static void check_failure(size_t len, int64_t bytes) {
    pid_t child = fork();
    assert(child >= 0);
    if (child == 0) {
        alarm(5);
        if (len == 0 && bytes == sizeof(Entry)) {
            assert(setenv("AIC_TEST_FAIL_ALLOCATION", "1", 1) == 0);
        }
        AicRtMapType type = {.entry_size = bytes};
        AicMapSlot slot = {.len = len, .type = &type};
        aic_rt_map_rebuild(&slot);
        _Exit(1);
    }
    int status;
    assert(waitpid(child, &status, 0) == child);
    assert(WIFEXITED(status) && WEXITSTATUS(status) == AIC_RT_EXIT_OUT_OF_MEMORY);
}
#endif

/* The first keys share a hash near the end of the index and wrap around. */
static int64_t hash_of(int64_t key) {
    return key < 64 ? 8 : key;
}

static void put(int64_t key) {
    Value value = {key, ~key};
    aic_rt_map_insert(&table, handle, hash_of(key), &key, &value);
}

static void take_out(int64_t key) {
    Entry entry;
    aic_rt_map_remove(&table, handle, hash_of(key), &key, &entry);
    assert(entry.key == key && entry.value.number == key && entry.value.other == ~key);
}

static void check(int64_t key) {
    Value value;
    assert(aic_rt_map_get(&table, handle, hash_of(key), &key, &value));
    assert(value.number == key && value.other == ~key);
}

static void* add_lane(void* lane) {
    for (int64_t i = (intptr_t)lane; i < 65536; i += 4) {
        put(i);
        check(i);
    }
    return NULL;
}

int main(void) {
#ifdef AIC_RT_CHECK_LEAKS
    check_failure(SIZE_MAX, sizeof(Entry));
    check_failure(0, INT64_MAX);
    check_failure(0, sizeof(Entry));
#endif
    check_cells(32768, 2);
    check_cells(65536, 4);
    check_cells(1u << 30, 4);
    assert(aic_rt_map_new(&table, &handle) == 0);
    for (int i = 0; i < 64; ++i) {
        put(i);
    }
    for (int i = 0; i < 64; i += 2) {
        take_out(i);
    }
    for (int i = 0; i < 64; i += 2) {
        put(i);
    }
    /* A rebuild during an update discards the reserved place. */
    int64_t key = 3, saved_key;
    Value first = {0}, saved;
    AicMapPlace place;
    aic_rt_map_take(&table, handle, hash_of(key), &key, &first, &saved_key, &saved, &place);
    for (int i = 64; i < 65536; ++i) {
        put(i);
    }
    aic_rt_map_put_back(&table, handle, hash_of(key), &saved_key, &saved, place.entry, place.changes);
    for (int i = 0; i < 65536; ++i) {
        check(i);
    }
    {
        AIC_RT_USE_MAP(slot, handle);
        assert(slot->cap == 65536 && slot->used == 65536);
    }
    for (int i = 65535; i >= 7; --i) {
        take_out(i);
    }
    put(7);
    {
        AIC_RT_USE_MAP(slot, handle);
        assert(slot->cap == 16 && slot->used == 8);
        int64_t keys[] = {1, 5, 0, 2, 4, 6, 3, 7};
        for (size_t i = 0; i < slot->used; ++i) {
            assert(*(int64_t*)aic_rt_map_key_at(slot, i) == keys[i]);
            assert((uintptr_t)aic_rt_map_value_at(slot, i) % _Alignof(Value) == 0);
        }
    }
    aic_rt_map_clear(handle);
    aic_rt_map_expose(handle);
    pthread_t threads[4];
    for (intptr_t i = 0; i < 4; ++i) {
        assert(pthread_create(&threads[i], NULL, add_lane, (void*)i) == 0);
    }
    for (int i = 0; i < 4; ++i) {
        assert(pthread_join(threads[i], NULL) == 0);
    }
    for (int i = 0; i < 65536; ++i) {
        check(i);
    }
    aic_rt_map_close(handle);
    puts("map released");
    return 0;
}
