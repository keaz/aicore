#define _POSIX_C_SOURCE 200809L
#include <assert.h>
#include <stdint.h>
#include <time.h>

uint64_t process_ns(void) {
    struct timespec now;
    int status = clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &now);
    assert(status == 0);
    return (uint64_t)now.tv_sec * 1000000000 + now.tv_nsec;
}
