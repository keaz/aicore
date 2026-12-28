// A small parent keeps Python's peak resident size out of Linux measurements.
#define _DEFAULT_SOURCE
#include <stdio.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <unistd.h>

static long long micros(struct timeval time) {
    return 1000000LL * time.tv_sec + time.tv_usec;
}

int main(int argc, char** argv) {
    if (argc < 2)
        return 2;
    pid_t child = fork();
    if (child == 0) {
        execv(argv[1], argv + 1);
        _exit(127);
    }
    struct rusage usage;
    int status;
    if (child < 0 || wait4(child, &status, 0, &usage) != child ||
        !WIFEXITED(status) || WEXITSTATUS(status) != 0)
        return 1;
    long long peak = usage.ru_maxrss;
#ifdef __linux__
    peak *= 1024;
#endif
    fprintf(stderr, "%lld %lld %lld\n", micros(usage.ru_utime), micros(usage.ru_stime), peak);
    return 0;
}
