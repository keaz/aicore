// POSIX operations with no equivalent in std.fs. The Liyana package owns
// admission policy and validates package-relative names before dispatch.
#define _GNU_SOURCE
#define _DARWIN_C_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <signal.h>
#include <spawn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#ifdef __APPLE__
#include <sys/mount.h>
#elif defined(__linux__)
#include <sys/vfs.h>
#include <linux/magic.h>
#endif

typedef struct {
    const char *ptr;
    int64_t len, cap;
} View;

#define PATH_ARG const char *ptr, int64_t len, int64_t cap
#define READ_PATH(name, fail) \
    (void)cap; \
    char name[PATH_MAX]; \
    if (!ptr || len <= 0 || len >= PATH_MAX || memchr(ptr, 0, (size_t)len)) return fail; \
    memcpy(name, ptr, (size_t)len); \
    name[len] = 0

static View view(const char *s) {
    return (View){s, (int64_t)strlen(s), 0};
}

// Never pass a coordinator listener, registry or unrelated open handle
// to the client. Only the local app server inherits operator pipes.
int64_t team_seal_fds(void) {
    struct rlimit limit;
    if (getrlimit(RLIMIT_NOFILE, &limit) < 0 || limit.rlim_cur > 1048576) return 0;
    for (int fd = 3; fd < (int)limit.rlim_cur; fd++) {
        int flags = fcntl(fd, F_GETFD);
        if (flags < 0 && errno == EBADF) continue;
        if (flags < 0 || fcntl(fd, F_SETFD, flags | FD_CLOEXEC) < 0) return 0;
    }
    return 1;
}

View team_realpath(PATH_ARG) {
    READ_PATH(path, view(""));
    static _Thread_local char resolved[PATH_MAX];
    return view(realpath(path, resolved) ? resolved : "");
}

View team_scratch(PATH_ARG) {
    READ_PATH(path, view(""));
    static _Thread_local char result[PATH_MAX];
    int n = snprintf(result, sizeof(result), "%s/.team-XXXXXX", path);
    return view(n > 0 && n < (int)sizeof(result) && mkdtemp(result) ? result : "");
}

int64_t team_kind(PATH_ARG) {
    READ_PATH(path, -1);
    struct stat st;
    if (lstat(path, &st) < 0) return errno == ENOENT ? 0 : -1;
    if (S_ISDIR(st.st_mode)) return 1;
    if (S_ISREG(st.st_mode)) return 2;
    return 3;
}

int64_t team_uid(void) {
    return (int64_t)geteuid();
}

int64_t team_private(PATH_ARG) {
    READ_PATH(path, 0);
    struct stat st;
    return lstat(path, &st) == 0 && S_ISDIR(st.st_mode)
        && st.st_uid == geteuid() && (st.st_mode & 0777) == 0700;
}

View team_volume(PATH_ARG) {
    READ_PATH(path, view(""));
    struct statfs info;
    if (statfs(path, &info) < 0) return view("");
#ifdef __APPLE__
    if (!(info.f_flags & MNT_LOCAL)) return view("network");
    if (!strcmp(info.f_fstypename, "apfs")) return view("apfs");
#elif defined(__linux__)
    if (info.f_type == EXT4_SUPER_MAGIC) return view("ext");
    if (info.f_type == XFS_SUPER_MAGIC) return view("xfs");
    if (info.f_type == NFS_SUPER_MAGIC) return view("network");
#endif
    return view("unsupported");
}

int64_t team_device(PATH_ARG) {
    READ_PATH(path, -1);
    struct stat st;
    return stat(path, &st) < 0 ? -1 : (int64_t)st.st_dev;
}

// Use independent open file descriptions. A successful acquisition alone
// does not establish exclusion. Check contention in both directions.
static int busy(int fd, int op) {
    return flock(fd, op | LOCK_NB) < 0 && (errno == EAGAIN || errno == EWOULDBLOCK);
}

int64_t team_probe_volume(PATH_ARG) {
    READ_PATH(path, 0);
    char tmp[PATH_MAX];
    if (snprintf(tmp, sizeof(tmp), "%s/.team-probe-XXXXXX", path) >= (int)sizeof(tmp)
        || !mkdtemp(tmp)) return 0;
    int dir = open(tmp, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    int first = -1, second = -1, next = -1, ok = 0;
    if (dir < 0) goto done;
    first = openat(dir, "file", O_RDWR | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
    second = openat(dir, "file", O_RDWR | O_NOFOLLOW | O_CLOEXEC);
    next = openat(dir, "next", O_RDWR | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
    if (first < 0 || second < 0 || next < 0) goto done;
    if (flock(first, LOCK_EX | LOCK_NB) || !busy(second, LOCK_SH)
        || !busy(second, LOCK_EX) || flock(first, LOCK_UN)
        || flock(first, LOCK_SH | LOCK_NB) || flock(second, LOCK_SH | LOCK_NB)
        || flock(second, LOCK_UN) || !busy(second, LOCK_EX)
        || flock(first, LOCK_UN) || flock(second, LOCK_EX | LOCK_NB)) goto done;
    if (write(first, "a", 1) != 1 || write(next, "b", 1) != 1 || fsync(next)
        || linkat(dir, "file", dir, "saved", 0) || renameat(dir, "next", dir, "file")
        || fsync(dir)) goto done;
    struct stat a, b, saved, current;
    if (fstat(first, &a) || fstat(next, &b) || fstatat(dir, "saved", &saved, 0)
        || fstatat(dir, "file", &current, 0)) goto done;
    ok = a.st_ino == saved.st_ino && b.st_ino == current.st_ino && a.st_ino != b.st_ino;
done:
    if (first >= 0) close(first);
    if (second >= 0) close(second);
    if (next >= 0) close(next);
    if (dir >= 0) {
        unlinkat(dir, "saved", 0);
        unlinkat(dir, "next", 0);
        unlinkat(dir, "file", 0);
        close(dir);
    }
    return rmdir(tmp) == 0 && ok;
}

// Match the compiler's shared .writer.lock guard. The caller never
// enters a compiler operation while it holds this descriptor.
static int64_t try_guard(PATH_ARG, int kind) {
    READ_PATH(path, -1);
    int fd = open(path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
    if (fd < 0) return -1;
    struct stat st;
    if (fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && st.st_nlink == 1
        && !flock(fd, kind | LOCK_NB)) return fd;
    close(fd);
    return -1;
}

int64_t team_reader(PATH_ARG) { return try_guard(ptr, len, cap, LOCK_SH); }
int64_t team_writer(PATH_ARG) { return try_guard(ptr, len, cap, LOCK_EX); }

// std.fs.move may replace an existing destination. The coordinator
// must keep a file that appeared after it examined a path.
int64_t team_move_new(PATH_ARG, const char *dst, int64_t n, int64_t dst_cap) {
    READ_PATH(path, 0);
    (void)dst_cap;
    char out[PATH_MAX];
    if (!dst || n <= 0 || n >= PATH_MAX || memchr(dst, 0, (size_t)n)) return 0;
    memcpy(out, dst, (size_t)n);
    out[n] = 0;
#ifdef __APPLE__
    return renamex_np(path, out, RENAME_EXCL) == 0;
#elif defined(__linux__)
    return renameat2(AT_FDCWD, path, AT_FDCWD, out, RENAME_NOREPLACE) == 0;
#else
    return 0;
#endif
}

int64_t team_end_read(int64_t descriptor) {
    return descriptor >= 3 && descriptor <= INT_MAX && !close((int)descriptor);
}

int64_t team_mode(PATH_ARG) {
    READ_PATH(path, -1);
    struct stat st;
    if (lstat(path, &st) || !S_ISREG(st.st_mode) || st.st_nlink != 1) return -1;
    return st.st_mode & 0777;
}

int64_t team_permissions(PATH_ARG, int64_t mode) {
    READ_PATH(path, 0);
    if (mode < 0 || mode > 0777) return 0;
    int fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return 0;
    struct stat st;
    int ok = !fstat(fd, &st) && S_ISREG(st.st_mode) && st.st_nlink == 1 &&
             !fchmod(fd, (mode_t)mode);
    close(fd);
    return ok;
}

// A group leader watches the coordinator independently of the compiler.
// It can signal only its own group, never a PID supplied by a client.
int64_t team_self_pid(void) { return getpid(); }

int64_t team_group_parent(void) {
    return getpid() == getpgrp() && !isatty(0) ? getppid() : -1;
}

int64_t team_orphan_stop(int64_t parent) {
    if (parent < 2 || parent > INT_MAX || getpid() != getpgrp() || getppid() == parent) return -1;
    return kill(-getpid(), SIGKILL);
}

// Do not inherit terminals, sockets or ordinary files from the caller.
int64_t team_stdio_pipes(void) {
    struct stat st;
    for (int fd = 0; fd <= 2; fd++) {
        if (fstat(fd, &st) || !S_ISFIFO(st.st_mode)) return 0;
    }
    return 1;
}

// A zero group starts the companion watcher. The validation process
// or locally attached app server joins that private group.
// The companion supplies literal argv words. No command interpreter.
int64_t team_group_start(PATH_ARG, const char *words, int64_t size, int64_t word_cap,
                         const char *report, int64_t size_out, int64_t out_cap, int64_t group,
                         int64_t pipes) {
    READ_PATH(folder, -1);
    (void)word_cap;
    (void)out_cap;
    if (group < 0 || group == 1 || group > INT_MAX) return -1;
    if (pipes && (pipes != 1 || !group || !team_stdio_pipes())) return -1;
    if (!words || size < 1 || size > 131072 || !report || size_out <= 0 || size_out >= PATH_MAX ||
        memchr(report, 0, (size_t)size_out)) return -1;
    char output[PATH_MAX];
    memcpy(output, report, (size_t)size_out);
    output[size_out] = 0;
    char *args = malloc((size_t)size + 1);
    if (!args) return -1;
    memcpy(args, words, (size_t)size);
    args[size] = 0;
    char *argv[512] = { "/usr/bin/env", "-i" };
    int n = 2;
    for (int64_t at = 0; at < size; at += (int64_t)strlen(args + at) + 1) {
        if (n >= 511) { free(args); return -1; }
        argv[n++] = args + at;
    }
    char *environment[] = { NULL };
    pid_t child = -1;
    posix_spawn_file_actions_t actions;
    posix_spawnattr_t attrs;
    if (posix_spawn_file_actions_init(&actions)) { free(args); return -1; }
    if (!posix_spawnattr_init(&attrs)) {
#if defined(__APPLE__) && __ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__ >= 260000
        int result = posix_spawn_file_actions_addchdir(&actions, folder);
#else
        int result = posix_spawn_file_actions_addchdir_np(&actions, folder);
#endif
        if (!result && !pipes) {
            result = posix_spawn_file_actions_addopen(&actions, 0, "/dev/null", O_RDONLY, 0) ||
                     posix_spawn_file_actions_addopen(&actions, 1, group ? output : "/dev/null",
                         group ? (O_WRONLY | O_CREAT | O_NOFOLLOW | O_EXCL) : O_WRONLY, 0600) ||
                     posix_spawn_file_actions_addopen(&actions, 2, "/dev/null", O_WRONLY, 0);
        }
        if (!result &&
            !posix_spawnattr_setflags(&attrs, POSIX_SPAWN_SETPGROUP) &&
            !posix_spawnattr_setpgroup(&attrs, (pid_t)group)) {
            if (posix_spawn(&child, argv[0], &actions, &attrs, argv, environment)) child = -1;
        }
        posix_spawnattr_destroy(&attrs);
    }
    posix_spawn_file_actions_destroy(&actions);
    free(args);
    return child;
}

static int exited_child(pid_t child) {
    siginfo_t info;
    memset(&info, 0, sizeof(info));
    while (waitid(P_PID, (id_t)child, &info, WEXITED | WNOHANG | WNOWAIT)) {
        if (errno != EINTR) return -1;
    }
    return info.si_pid == child;
}

static int reap_child(pid_t child) {
    int status = 0;
    while (waitpid(child, &status, 0) < 0) {
        if (errno != EINTR) return -2;
    }
    return WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
}

// Keep the leader waitable until the group is stopped. A stale PID
// after a restart cannot be used to signal an unrelated process.
int64_t team_group_poll(int64_t group, int64_t value, int64_t cancel) {
    if (group < 2 || group > INT_MAX || value > INT_MAX || (value < 2 && !(cancel && value == 0))) return -2;
    pid_t leader = (pid_t)group, child = (pid_t)value;
    int lost = exited_child(leader);
    if (lost < 0 || leader == child) return -2;
    int done = child ? exited_child(child) : 1;
    if (!cancel && !lost && !done) return -1;
    // Darwin can return EPERM when only zombies remain.
    if (kill(-leader, SIGKILL) && errno != ESRCH &&
        !(errno == EPERM && lost && done == 1)) return -2;
    int result = child && done >= 0 ? reap_child(child) : -2;
    if (reap_child(leader) < 0 || lost) return -2;
    return result;
}

// std.io.read_line cannot enforce a maximum line length or a deadline.
// Return just the available bytes. The Liyana caller handles framing.
static _Thread_local char received[16384];
int64_t team_poll_input(int64_t timeout) {
    if (timeout < 0 || timeout > 30000) return -1;
    struct pollfd input = { .fd = STDIN_FILENO, .events = POLLIN };
    int result = poll(&input, 1, (int)timeout);
    if (result == 0 || (result < 0 && errno == EINTR)) return 0;
    if (result < 0) return -1;
    ssize_t n = read(input.fd, received, sizeof(received));
    if (n < 0 && (errno == EINTR || errno == EAGAIN)) return 0;
    return n > 0 ? n : -1;
}

View team_input_bytes(int64_t count) {
    if (count <= 0 || count > (int64_t)sizeof(received)) return view("");
    return (View){ received, count, 0 };
}
