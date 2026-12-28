/* Count the bytes requested from memcmp separately from the time it takes.
 * The runtime has one input length for failed trials and at most one needle
 * length to check its period. A long prefix must not be tried at every byte. */
#if defined(__linux__) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE 1
#endif
#include <assert.h>
#include <string.h>

static size_t requested;

static int measured_compare(const void* a, const void* b, size_t len) {
    requested += len;
    return memcmp(a, b, len);
}

#define memcmp measured_compare
#include "runtime.c"
#undef memcmp

int main(void) {
    char text[32768], needle[1024];
    memset(text, 'a', sizeof(text));
    for (size_t back = 1; back <= 2; ++back) {
        memset(needle, 'a', sizeof(needle));
        needle[sizeof(needle) - back] = 'b';
        requested = 0;
        assert(aic_rt_string_find_first_raw(text, sizeof(text), needle, sizeof(needle), 0) == -1);
        assert(requested <= sizeof(text) + sizeof(needle));
        requested = 0;
        assert(aic_rt_string_find_last_raw(text, sizeof(text), needle, sizeof(needle)) == -1);
        assert(requested <= sizeof(text) + sizeof(needle));
    }
    puts("bounded");
    return 0;
}
