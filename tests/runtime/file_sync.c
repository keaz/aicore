/* tests/runtime_functions_tests.rs builds this with the runtime. The calls that force data to
 * disk go through the functions below, which count them and can let them fail. */
#ifndef _GNU_SOURCE
#define _GNU_SOURCE /* as in the runtime, which comes after these headers */
#endif
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <sys/stat.h>
#include <unistd.h>

static int forced;       /* calls of the system that worked */
static int plain;        /* how many of them were `fsync` */
static int next_error;   /* the next call fails with this one */
static int full_error;   /* each F_FULLFSYNC fails with this one */
static off_t size_then;  /* the size of the file at the last call */

static int fails(void) {
    errno = next_error;
    next_error = 0;
    return errno != 0;
}

static int note(int fd, int result) {
    struct stat info;
    forced += result != -1;
    size_then = fstat(fd, &info) == 0 ? info.st_size : -1;
    return result;
}

static int test_fsync(int fd) {
    if (fails()) {
        return -1;
    }
    plain += 1;
    return note(fd, fsync(fd));
}

static int test_fcntl(int fd, int command, ...) {
    va_list list;
    va_start(list, command);
    void* argument = va_arg(list, void*);
    va_end(list);
#ifdef F_FULLFSYNC
    if (command == F_FULLFSYNC) {
        if (full_error != 0) {
            errno = full_error;
            return -1;
        }
        return fails() ? -1 : note(fd, fcntl(fd, command));
    }
#endif
    return fcntl(fd, command, argument);
}

#define fsync test_fsync
#define fcntl test_fcntl
#include "runtime.c"

static int64_t open_new(const char* path) {
    int64_t handle;
    assert(aic_rt_fs_open_write(path, (int64_t)strlen(path), 0, &handle) == 0);
    return handle;
}

static void add(int64_t file, const char* text) {
    assert(aic_rt_fs_file_write_str(file, text, (int64_t)strlen(text), 0) == 0);
}

static int64_t sync_dir(const char* path) {
    return aic_rt_fs_sync_dir(path, (int64_t)strlen(path), 0);
}

int main(int argc, char** argv) {
    assert(argc == 2 && chdir(argv[1]) == 0);
    assert(mkdir("inner", 0777) == 0 && mkdir("other", 0777) == 0);

    /* The text that waits goes to the system first. */
    int64_t file = open_new("a.txt");
    add(file, "hello");
    assert(aic_rt_fs_file_sync(file) == 0);
    assert(forced == 1 && size_then == 5);
#ifdef F_FULLFSYNC
    assert(plain == 0);
    /* A file system without the call of macOS. */
    full_error = ENOTSUP;
    assert(aic_rt_fs_file_sync(file) == 0 && forced == 2 && plain == 1);
    full_error = 0;
#else
    assert(plain == 1);
#endif
    /* A signal is no error. */
    next_error = EINTR;
    int before = forced;
    assert(aic_rt_fs_file_sync(file) == 0 && forced == before + 1);

    /* An error stays, although the system would report a success now. */
    next_error = EIO;
    assert(aic_rt_fs_file_sync(file) == 5);
    before = forced;
    assert(aic_rt_fs_file_sync(file) == 5 && forced == before);
    assert(aic_rt_fs_file_close(file) == 5);
    assert(aic_rt_fs_file_sync(file) == 4);

    /* It belongs to that handle: the content is written again here. */
    file = open_new("a.txt");
    add(file, "again");
    assert(aic_rt_fs_file_sync(file) == 0 && aic_rt_fs_file_close(file) == 0);

    /* Each call opens a directory again, and an error stays with the directory. */
    before = forced;
    assert(sync_dir("inner") == 0 && forced == before + 1);
    next_error = EIO;
    assert(sync_dir("inner") == 5 && forced == before + 1);
    assert(sync_dir("inner/../inner") == 5 && forced == before + 1);
    assert(sync_dir("other") == 0 && forced == before + 2);
    assert(sync_dir("missing") == 1 && sync_dir("a.txt") == 5 && sync_dir("") == 4);

    int64_t dir;
    assert(aic_rt_fs_dir_open(".", 1, 0, &dir) == 0);
    assert(aic_rt_fs_dir_sync(dir, ".", 1, 0) == 0 && forced == before + 3);
    assert(aic_rt_fs_dir_sync(dir, "other", 5, 0) == 0 && forced == before + 4);
    assert(aic_rt_fs_dir_sync(dir, "inner", 5, 0) == 5 && forced == before + 4);
    assert(aic_rt_fs_dir_sync(dir, "..", 2, 0) == 2 && forced == before + 4);
    assert(aic_rt_fs_file_close(dir) == 0);

    /* An error without a loss does not stay. */
    file = open_new("b.txt");
    next_error = EINVAL;
#ifdef F_FULLFSYNC
    full_error = ENOTSUP;
#endif
    assert(aic_rt_fs_file_sync(file) == 4);
    assert(aic_rt_fs_file_sync(file) == 0 && aic_rt_fs_file_close(file) == 0);
    puts("on disk");
    return 0;
}
