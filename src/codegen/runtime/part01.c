#if defined(__linux__) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE 1
#endif

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
#include <inttypes.h>
#include <limits.h>
#include <locale.h>
#include <stddef.h>
#include <stdint.h>
#include <math.h>
#include <setjmp.h>
#include <stdatomic.h>
#include <sys/stat.h>
#include <time.h>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN 1
#endif
#include <winsock2.h>
#include <ws2tcpip.h>
#include <direct.h>
#include <fcntl.h>
#include <io.h>
#include <process.h>
#include <mstcpip.h>
#include <windows.h>
#include <bcrypt.h>
#else
#include <arpa/inet.h>
#include <dirent.h>
#include <execinfo.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <pthread.h>
#include <regex.h>
#include <sched.h>
#include <unistd.h>
#include <unwind.h>
#include <signal.h>
#include <poll.h>
#include <sys/file.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/select.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/resource.h>
#include <sys/un.h>
#include <sys/wait.h>
#ifdef __linux__
#include <sys/epoll.h>
#include <sys/random.h>
#include <sys/syscall.h>
#endif
#ifdef __APPLE__
#include <libproc.h>
#include <sys/random.h>
#include <xlocale.h>
#endif
#if defined(__APPLE__) || defined(__FreeBSD__) || defined(__OpenBSD__) || defined(__NetBSD__)
#include <sys/event.h>
#endif
#endif

// The Windows compatibility shim must sit outside the platform include block above:
// it is the Windows-only branch, so nesting it under the POSIX `#else` removes it.
#ifdef _WIN32
#define AIC_RT_WINDOWS_SHARED_RUNTIME 1

// The Universal CRT (`_UCRT`) declares `struct timespec` in <time.h>; older CRTs do not.
#if !defined(_TIMESPEC_DEFINED) && !defined(_UCRT)
#define _TIMESPEC_DEFINED
struct timespec {
    time_t tv_sec;
    int64_t tv_nsec;
};
#endif

#ifndef CLOCK_REALTIME
#define CLOCK_REALTIME 0
#endif
#ifndef CLOCK_MONOTONIC
#define CLOCK_MONOTONIC 1
#endif
#ifndef ETIMEDOUT
#define ETIMEDOUT 138
#endif
#ifndef ECANCELED
#define ECANCELED 125
#endif
#ifndef SHUT_RD
#define SHUT_RD SD_RECEIVE
#endif
#ifndef SHUT_WR
#define SHUT_WR SD_SEND
#endif
#ifndef SHUT_RDWR
#define SHUT_RDWR SD_BOTH
#endif
#ifndef S_ISREG
#define S_ISREG(mode) (((mode) & _S_IFMT) == _S_IFREG)
#endif
#ifndef S_ISDIR
#define S_ISDIR(mode) (((mode) & _S_IFMT) == _S_IFDIR)
#endif

typedef int64_t suseconds_t;
typedef SSIZE_T ssize_t;
typedef SOCKET aic_rt_socket_t;

#define AIC_RT_INVALID_SOCKET INVALID_SOCKET

typedef INIT_ONCE pthread_once_t;
typedef SRWLOCK pthread_mutex_t;
typedef CONDITION_VARIABLE pthread_cond_t;
typedef HANDLE pthread_t;
typedef DWORD pthread_key_t;

#define PTHREAD_ONCE_INIT INIT_ONCE_STATIC_INIT
#define PTHREAD_MUTEX_INITIALIZER SRWLOCK_INIT
#define PTHREAD_COND_INITIALIZER CONDITION_VARIABLE_INIT

typedef struct {
    SRWLOCK state_lock;
    LONG readers;
    LONG writer;
    DWORD writer_thread;
} pthread_rwlock_t;

static int clock_gettime(int clock_id, struct timespec* out_ts) {
    if (out_ts == NULL) {
        SetLastError(ERROR_INVALID_PARAMETER);
        return -1;
    }
    if (clock_id == CLOCK_REALTIME) {
        FILETIME ft;
        ULARGE_INTEGER ticks;
        GetSystemTimeAsFileTime(&ft);
        ticks.LowPart = ft.dwLowDateTime;
        ticks.HighPart = ft.dwHighDateTime;
        unsigned long long nanos_since_windows_epoch = ticks.QuadPart * 100ULL;
        const unsigned long long unix_epoch_offset_ns = 11644473600000000000ULL;
        if (nanos_since_windows_epoch < unix_epoch_offset_ns) {
            out_ts->tv_sec = 0;
            out_ts->tv_nsec = 0;
            return 0;
        }
        unsigned long long unix_ns = nanos_since_windows_epoch - unix_epoch_offset_ns;
        out_ts->tv_sec = (time_t)(unix_ns / 1000000000ULL);
        out_ts->tv_nsec = (int64_t)(unix_ns % 1000000000ULL);
        return 0;
    }
    if (clock_id == CLOCK_MONOTONIC) {
        LARGE_INTEGER freq;
        LARGE_INTEGER counter;
        if (!QueryPerformanceFrequency(&freq)) {
            SetLastError(GetLastError());
            return -1;
        }
        if (!QueryPerformanceCounter(&counter)) {
            SetLastError(GetLastError());
            return -1;
        }
        long long seconds = counter.QuadPart / freq.QuadPart;
        long long remainder = counter.QuadPart % freq.QuadPart;
        out_ts->tv_sec = (time_t)seconds;
        out_ts->tv_nsec = (int64_t)((remainder * 1000000000LL) / freq.QuadPart);
        return 0;
    }
    SetLastError(ERROR_INVALID_PARAMETER);
    return -1;
}

static int nanosleep(const struct timespec* req, struct timespec* rem) {
    if (req == NULL || req->tv_sec < 0 || req->tv_nsec < 0 || req->tv_nsec >= 1000000000L) {
        SetLastError(ERROR_INVALID_PARAMETER);
        return -1;
    }
    unsigned long long total_ms = (unsigned long long)req->tv_sec * 1000ULL;
    total_ms += (unsigned long long)((req->tv_nsec + 999999L) / 1000000L);
    if (total_ms > 0x7fffffffULL) {
        total_ms = 0x7fffffffULL;
    }
    if (rem != NULL) {
        rem->tv_sec = 0;
        rem->tv_nsec = 0;
    }
    Sleep((DWORD)total_ms);
    return 0;
}

static BOOL CALLBACK aic_rt_pthread_once_callback(
    PINIT_ONCE init_once,
    PVOID parameter,
    PVOID* context
) {
    (void)init_once;
    (void)context;
    ((void (*)(void))parameter)();
    return TRUE;
}

static int pthread_once(pthread_once_t* once, void (*init_routine)(void)) {
    if (once == NULL || init_routine == NULL) {
        return EINVAL;
    }
    if (!InitOnceExecuteOnce(once, aic_rt_pthread_once_callback, (PVOID)init_routine, NULL)) {
        return EINVAL;
    }
    return 0;
}

static int pthread_mutex_init(pthread_mutex_t* mutex, const void* attr) {
    (void)attr;
    if (mutex == NULL) {
        return EINVAL;
    }
    InitializeSRWLock(mutex);
    return 0;
}

static int pthread_mutex_destroy(pthread_mutex_t* mutex) {
    (void)mutex;
    return 0;
}

static int pthread_mutex_lock(pthread_mutex_t* mutex) {
    if (mutex == NULL) {
        return EINVAL;
    }
    AcquireSRWLockExclusive(mutex);
    return 0;
}

static int pthread_mutex_trylock(pthread_mutex_t* mutex) {
    if (mutex == NULL) {
        return EINVAL;
    }
    return TryAcquireSRWLockExclusive(mutex) ? 0 : EBUSY;
}

static int pthread_mutex_unlock(pthread_mutex_t* mutex) {
    if (mutex == NULL) {
        return EINVAL;
    }
    ReleaseSRWLockExclusive(mutex);
    return 0;
}

static int pthread_cond_init(pthread_cond_t* cond, const void* attr) {
    (void)attr;
    if (cond == NULL) {
        return EINVAL;
    }
    InitializeConditionVariable(cond);
    return 0;
}

static int pthread_cond_destroy(pthread_cond_t* cond) {
    (void)cond;
    return 0;
}

static int pthread_cond_signal(pthread_cond_t* cond) {
    if (cond == NULL) {
        return EINVAL;
    }
    WakeConditionVariable(cond);
    return 0;
}

static int pthread_cond_broadcast(pthread_cond_t* cond) {
    if (cond == NULL) {
        return EINVAL;
    }
    WakeAllConditionVariable(cond);
    return 0;
}

static int pthread_cond_wait(pthread_cond_t* cond, pthread_mutex_t* mutex) {
    if (cond == NULL || mutex == NULL) {
        return EINVAL;
    }
    if (!SleepConditionVariableSRW(cond, mutex, INFINITE, 0)) {
        return EINVAL;
    }
    return 0;
}

static int pthread_cond_timedwait(
    pthread_cond_t* cond,
    pthread_mutex_t* mutex,
    const struct timespec* abs_timeout
) {
    if (cond == NULL || mutex == NULL || abs_timeout == NULL) {
        return EINVAL;
    }

    struct timespec now;
    if (clock_gettime(CLOCK_REALTIME, &now) != 0) {
        return EINVAL;
    }

    long long now_ms = (long long)now.tv_sec * 1000LL + (long long)(now.tv_nsec / 1000000L);
    long long deadline_ms =
        (long long)abs_timeout->tv_sec * 1000LL + (long long)(abs_timeout->tv_nsec / 1000000L);
    DWORD wait_ms = 0;
    if (deadline_ms > now_ms) {
        long long delta = deadline_ms - now_ms;
        if (delta > 0x7fffffffLL) {
            delta = 0x7fffffffLL;
        }
        wait_ms = (DWORD)delta;
    }

    if (!SleepConditionVariableSRW(cond, mutex, wait_ms, 0)) {
        DWORD err = GetLastError();
        if (err == ERROR_TIMEOUT) {
            return ETIMEDOUT;
        }
        return EINVAL;
    }
    return 0;
}

static int pthread_rwlock_init(pthread_rwlock_t* lock, const void* attr) {
    (void)attr;
    if (lock == NULL) {
        return EINVAL;
    }
    InitializeSRWLock(&lock->state_lock);
    lock->readers = 0;
    lock->writer = 0;
    lock->writer_thread = 0;
    return 0;
}

static int pthread_rwlock_destroy(pthread_rwlock_t* lock) {
    (void)lock;
    return 0;
}

static int pthread_rwlock_tryrdlock(pthread_rwlock_t* lock) {
    if (lock == NULL) {
        return EINVAL;
    }
    AcquireSRWLockExclusive(&lock->state_lock);
    if (lock->writer) {
        ReleaseSRWLockExclusive(&lock->state_lock);
        return EBUSY;
    }
    lock->readers += 1;
    ReleaseSRWLockExclusive(&lock->state_lock);
    return 0;
}

static int pthread_rwlock_trywrlock(pthread_rwlock_t* lock) {
    if (lock == NULL) {
        return EINVAL;
    }
    AcquireSRWLockExclusive(&lock->state_lock);
    if (lock->writer || lock->readers > 0) {
        ReleaseSRWLockExclusive(&lock->state_lock);
        return EBUSY;
    }
    lock->writer = 1;
    lock->writer_thread = GetCurrentThreadId();
    ReleaseSRWLockExclusive(&lock->state_lock);
    return 0;
}

static int pthread_rwlock_unlock(pthread_rwlock_t* lock) {
    if (lock == NULL) {
        return EINVAL;
    }
    AcquireSRWLockExclusive(&lock->state_lock);
    if (lock->writer && lock->writer_thread == GetCurrentThreadId()) {
        lock->writer = 0;
        lock->writer_thread = 0;
        ReleaseSRWLockExclusive(&lock->state_lock);
        return 0;
    }
    if (lock->readers > 0) {
        lock->readers -= 1;
        ReleaseSRWLockExclusive(&lock->state_lock);
        return 0;
    }
    ReleaseSRWLockExclusive(&lock->state_lock);
    return EINVAL;
}

typedef struct {
    void* (*start_routine)(void*);
    void* arg;
} AicPthreadStartContext;

static unsigned __stdcall aic_rt_pthread_start_trampoline(void* raw) {
    AicPthreadStartContext* context = (AicPthreadStartContext*)raw;
    void* (*start_routine)(void*) = context->start_routine;
    void* arg = context->arg;
    free(context);
    if (start_routine != NULL) {
        (void)start_routine(arg);
    }
    return 0;
}

static int pthread_create(
    pthread_t* thread,
    const void* attr,
    void* (*start_routine)(void*),
    void* arg
) {
    (void)attr;
    if (thread == NULL || start_routine == NULL) {
        return EINVAL;
    }
    *thread = NULL;
    AicPthreadStartContext* context =
        (AicPthreadStartContext*)malloc(sizeof(AicPthreadStartContext));
    if (context == NULL) {
        return ENOMEM;
    }
    context->start_routine = start_routine;
    context->arg = arg;
    uintptr_t handle = _beginthreadex(
        NULL,
        0,
        aic_rt_pthread_start_trampoline,
        context,
        0,
        NULL
    );
    if (handle == 0) {
        free(context);
        return EAGAIN;
    }
    *thread = (HANDLE)handle;
    return 0;
}

static int pthread_join(pthread_t thread, void** retval) {
    if (retval != NULL) {
        *retval = NULL;
    }
    if (thread == NULL) {
        return EINVAL;
    }
    DWORD wait_rc = WaitForSingleObject(thread, INFINITE);
    if (wait_rc != WAIT_OBJECT_0) {
        return EINVAL;
    }
    CloseHandle(thread);
    return 0;
}

static int pthread_detach(pthread_t thread) {
    if (thread == NULL) {
        return EINVAL;
    }
    CloseHandle(thread);
    return 0;
}

static int pthread_key_create(pthread_key_t* key, void (*destructor)(void*)) {
    if (key == NULL) {
        return EINVAL;
    }
    DWORD slot = FlsAlloc((PFLS_CALLBACK_FUNCTION)destructor);
    if (slot == FLS_OUT_OF_INDEXES) {
        return EAGAIN;
    }
    *key = slot;
    return 0;
}

static int pthread_key_delete(pthread_key_t key) {
    if (!FlsFree(key)) {
        return EINVAL;
    }
    return 0;
}

static void* pthread_getspecific(pthread_key_t key) {
    return FlsGetValue(key);
}

static int pthread_setspecific(pthread_key_t key, const void* value) {
    if (!FlsSetValue(key, (PVOID)value)) {
        return EINVAL;
    }
    return 0;
}
#else
typedef int aic_rt_socket_t;
#define AIC_RT_INVALID_SOCKET (-1)
#endif

#ifndef AIC_RT_TLS_OPENSSL
#define AIC_RT_TLS_OPENSSL 0
#endif

#if AIC_RT_TLS_OPENSSL
#include <openssl/err.h>
#include <openssl/pem.h>
#include <openssl/ssl.h>
#include <openssl/x509.h>
#include <openssl/x509v3.h>
#if OPENSSL_VERSION_NUMBER >= 0x30000000L
#include <openssl/decoder.h>
#include <openssl/encoder.h>
#include <openssl/kdf.h>
#include <openssl/store.h>
#endif
#endif

typedef struct {
    const char* ptr;
    int64_t len;
    int64_t cap;
} AicString;

typedef struct {
    unsigned char* ptr;
    int64_t len;
    int64_t cap;
} AicVec;

/* A resource handle names a table slot and one use of it: the lower 32 bits
 * hold the slot index plus one, the upper bits the number of earlier uses. A
 * handle that is closed twice, or used after its close, then never reaches the
 * resource that took over the slot. The first use of slot i has the handle
 * i + 1. Bit 62 stays clear: generated code marks with it the copies of a
 * handle that do not own the resource, and clears it before it calls the
 * runtime. */
#define AIC_RT_HANDLE_USE_MASK UINT32_C(0x3fffffff)

static int64_t aic_rt_handle_make(int64_t index, uint32_t use) {
    return (int64_t)((uint64_t)(use & AIC_RT_HANDLE_USE_MASK) << 32) | (index + 1);
}

/* The slot index of `handle`, or -1 when no slot below `limit` can have it. */
static int64_t aic_rt_handle_index(int64_t handle, int64_t limit) {
    int64_t index = (int64_t)((uint64_t)handle & UINT64_C(0xffffffff)) - 1;
    return handle > 0 && index < limit ? index : -1;
}

/* Whether `handle` belongs to the current use of its slot. */
static int aic_rt_handle_is_current(int64_t handle, uint32_t use) {
    return (uint32_t)((uint64_t)handle >> 32) == (use & AIC_RT_HANDLE_USE_MASK);
}

#define AIC_RT_INLINE inline __attribute__((always_inline))
#define AIC_RT_NOINLINE __attribute__((noinline))
#define AIC_RT_COLD __attribute__((cold, noinline))

/*
 * Running out of memory and out of stack.
 *
 * An allocation never fails without a message. The allocator itself ends the
 * process (`aic_rt_out_of_memory`), so no caller has to test the result. This
 * is not a panic: a `drop` method could need memory, so none runs, and nothing
 * in the program can catch it. Sizes that no memory can have take the same way.
 *
 * Only the functions with `try` in their name return NULL. They are for sizes
 * that the program asks about, such as `vec.try_reserve`.
 */
#define AIC_RT_EXIT_STACK_OVERFLOW 70
#define AIC_RT_EXIT_OUT_OF_MEMORY 71
#define AIC_RT_EXIT_CAPTURE_LIMIT 72

/* What has to happen before `aic_rt_stop` ends the process, or NULL. It is a pointer, so a
 * program without open files does not contain their code. It is `volatile`, because `clang`
 * makes a direct call out of a pointer that gets only one value, and then the code stays in
 * every program. The function obeys the rules of a signal handler, and waits for no lock. */
static void (*volatile _Atomic aic_rt_before_stop)(void);

/* Ends the process with a message. It needs no memory, and a signal handler can
 * call it. */
static _Noreturn void aic_rt_stop(const char* message, int exit_code) {
    size_t rest = strlen(message);
    while (rest > 0) {
#ifdef _WIN32
        int written = _write(2, message, (unsigned)rest);
#else
        ssize_t written = write(STDERR_FILENO, message, rest);
#endif
        if (written < 0 && errno == EINTR) {
            continue;
        }
        if (written <= 0) {
            break;
        }
        message += written;
        rest -= (size_t)written;
    }
    /* The program has printed this before. Another thread can have the lock of
     * the stream and wait for this one, so do not wait for the lock. */
#ifdef _WIN32
    (void)_fflush_nolock(stdout);
#else
    if (ftrylockfile(stdout) == 0) {
        (void)fflush(stdout);
    }
#endif
    void (*before_stop)(void) = atomic_load_explicit(&aic_rt_before_stop, memory_order_acquire);
    if (before_stop != NULL) {
        before_stop();
    }
    _Exit(exit_code);
}

/* There is no memory for `count` times `size` bytes. */
static _Noreturn AIC_RT_COLD void aic_rt_out_of_memory(
    size_t count,
    size_t size
) {
    char message[128];
    if (count != 0 && size > SIZE_MAX / count) {
        (void)snprintf(
            message,
            sizeof(message),
            "AICore runtime: out of memory: cannot allocate %zu times %zu bytes\n",
            count,
            size
        );
    } else {
        (void)snprintf(
            message,
            sizeof(message),
            "AICore runtime: out of memory: cannot allocate %zu bytes\n",
            count * size
        );
    }
    aic_rt_stop(message, AIC_RT_EXIT_OUT_OF_MEMORY);
}

#ifdef AIC_RT_CHECK_LEAKS
/* For tests: AIC_TEST_FAIL_ALLOCATION=n makes the n-th allocation fail. */
static int aic_rt_allocation_must_fail(void) {
    static _Atomic int64_t failing = -1; /* its number, or 0 */
    static _Atomic int64_t last = 0;
    int64_t number = atomic_load_explicit(&failing, memory_order_relaxed);
    if (number < 0) {
        /* The first allocation comes before the second thread. */
        const char* text = getenv("AIC_TEST_FAIL_ALLOCATION");
        number = text == NULL ? 0 : strtoll(text, NULL, 10);
        number = number < 0 ? 0 : number;
        atomic_store_explicit(&failing, number, memory_order_relaxed);
    }
    if (number == 0 ||
        atomic_fetch_add_explicit(&last, 1, memory_order_relaxed) + 1 != number) {
        return 0;
    }
    (void)fprintf(stderr, "AICore runtime: allocation %" PRId64 " fails for a test\n", number);
    return 1;
}
#else
#define aic_rt_allocation_must_fail() 0
#endif

/*
 * The counts of `aic run --count-memory` and `aic build --count-memory`, see
 * docs/reference/memory-counts.md. In every other build the calls below are empty
 * macros, so a program has no trace of them.
 *
 * All threads add to the same counters, so a thread that ends takes nothing with
 * it. The report exists from the start of the program and says that it is not
 * complete. The last step of the program replaces it.
 */
#ifdef AIC_RT_COUNT_MEMORY
#if defined(AIC_RT_CHECK_LEAKS) || defined(_WIN32)
#error "a build cannot count memory operations here"
#endif

/* Each operation of docs/adr/0004-cost-model.md, with what the report says about it. */
#define AIC_RT_OPERATIONS(X) \
    X(ALLOCATE, "allocate", "count") \
    X(ALLOCATE_BYTES, "allocate", "bytes") \
    X(REALLOCATE, "reallocate", "count") \
    X(REALLOCATE_BYTES, "reallocate", "bytes") \
    X(COPY, "copy", "count") \
    X(COPY_BYTES, "copy", "bytes") \
    X(DETACH, "detach", "count") \
    X(RETAIN_LOCAL, "retain", "local") \
    X(RETAIN_ATOMIC, "retain", "atomic") \
    X(RETAIN_OWNER, "retain", "owner") \
    X(RELEASE_LOCAL, "release", "local") \
    X(RELEASE_ATOMIC, "release", "atomic") \
    X(RELEASE_OWNER, "release", "owner") \
    X(RELEASE_LAST, "release", "last") \
    X(FREE, "free", "count") \
    X(CHECK_UNIQUE, "check_unique", "count") \
    X(CHECK_UNIQUE_YES, "check_unique", "unique") \
    X(CROSS_THREAD_MARK, "cross_thread", "marked") \
    X(CROSS_THREAD_COPY, "cross_thread", "copied") \
    X(BOOKKEEPING, "bookkeeping", "count") \
    X(BOOKKEEPING_BYTES, "bookkeeping", "bytes") \
    X(STATIC_RETAIN, "static_data", "retain") \
    X(STATIC_RELEASE, "static_data", "release")

typedef enum {
#define AIC_RT_OPERATION_ID(id, operation, field) AIC_RT_OP_##id,
    AIC_RT_OPERATIONS(AIC_RT_OPERATION_ID)
#undef AIC_RT_OPERATION_ID
    AIC_RT_OP_COUNT
} AicRtOperation;

/* What happened when a Vec needed another buffer to get more elements. All of it is a part
 * of the operations above, so these counters never change those. A request has one of the
 * outcomes FIRST, RESIZE, TRANSFER, SHARED and FAILED, and a TRANSFER has one reason. */
#define AIC_RT_GROWTHS(X) \
    X(REQUEST, "requests", "count") \
    X(CAPACITY, "requests", "capacity") \
    X(BYTES, "requests", "bytes") \
    X(FIRST, "first_buffer", "count") \
    X(RESIZE, "resize", "count") \
    X(TRANSFER, "transfer", "count") \
    X(TRANSFER_BYTES, "transfer", "copied_bytes") \
    X(SMALL, "transfer_reasons", "small_buffer") \
    X(SKIPPED, "transfer_reasons", "skipped_elements") \
    X(BEHIND, "transfer_reasons", "elements_behind") \
    X(GIVEN, "transfer_reasons", "crossed_threads") \
    X(HELD, "transfer_reasons", "was_in_block") \
    X(EMPTY, "transfer_reasons", "mostly_empty") \
    X(SHARED, "shared_copy", "count") \
    X(SHARED_BYTES, "shared_copy", "copied_bytes") \
    X(FAILED_SIZE, "failed", "too_large") \
    X(FAILED_MEMORY, "failed", "no_memory") \
    X(SAME_ADDRESS, "allocator", "same_address") \
    X(NEW_ADDRESS, "allocator", "new_address") \
    X(ALLOCATOR_COPY, "allocator", "copied_bytes") /* no counter, see the report */

typedef enum {
#define AIC_RT_GROWTH_ID(id, group, field) AIC_RT_GROWTH_##id,
    AIC_RT_GROWTHS(AIC_RT_GROWTH_ID)
#undef AIC_RT_GROWTH_ID
    AIC_RT_GROWTH_COUNT
} AicRtGrowth;

typedef struct {
    const char* group; /* the operation */
    const char* field;
} AicRtCountName;

#define AIC_RT_COUNT_NAME(id, group, field) {group, field},
static const AicRtCountName aic_rt_operation_names[AIC_RT_OP_COUNT] = {
    AIC_RT_OPERATIONS(AIC_RT_COUNT_NAME)
};
static const AicRtCountName aic_rt_growth_names[AIC_RT_GROWTH_COUNT] = {
    AIC_RT_GROWTHS(AIC_RT_COUNT_NAME)
};
#undef AIC_RT_COUNT_NAME
/* The report has the text "unknown" for this number. */
#define AIC_RT_COUNT_UNKNOWN UINT64_MAX

/* The compiler writes these: a JSON object that says what was built, and where
 * the report goes when the environment does not say it. */
extern const char aic_count_build[];
extern const char aic_count_output[];
/* The places in the source that the program notes: a JSON object for each of them,
 * then an empty text. */
extern const char aic_count_places[];

static _Atomic int64_t aic_rt_conc_thread_count;
static int aic_rt_panic_runs(void);

/* What runs while a panic leaves functions has counters of its own. A number above
 * INT64_MAX is an overflow. No counter gets so far that it starts again at 0. */
enum { AIC_RT_COUNTS, AIC_RT_COUNTS_WHILE_UNWINDING, AIC_RT_COUNT_PARTS };
static const char* const aic_rt_count_parts[AIC_RT_COUNT_PARTS] = {
    "counts", "counts_while_unwinding"
};
typedef _Atomic uint64_t AicRtCounts[AIC_RT_COUNT_PARTS][AIC_RT_OP_COUNT];
/* The counts of what belongs to no place, and those of each place. */
static AicRtCounts aic_rt_counts_elsewhere;
static AicRtCounts* aic_rt_counts_of_places;
typedef _Atomic uint64_t AicRtGrowthCounts[AIC_RT_GROWTH_COUNT];
static AicRtGrowthCounts aic_rt_growth_elsewhere;
static AicRtGrowthCounts* aic_rt_growth_of_places;
static size_t aic_rt_place_count; /* 0 without memory for their counts */
/* The number of the place that runs: 1 is the first one, and 0 is none. */
static _Thread_local int32_t aic_rt_place;
static FILE* aic_rt_count_file;

/* Generated code calls these two, see src/codegen/memory_counts.rs. */
void aic_rt_count_at(int32_t place) {
    aic_rt_place = place;
}

int32_t aic_rt_count_place(void) {
    return aic_rt_place;
}

static _Atomic uint64_t* aic_rt_counts_now(void) {
    int part = aic_rt_panic_runs() ? AIC_RT_COUNTS_WHILE_UNWINDING : AIC_RT_COUNTS;
    if (aic_rt_place == 0 || aic_rt_place_count == 0) {
        return aic_rt_counts_elsewhere[part];
    }
    return aic_rt_counts_of_places[aic_rt_place - 1][part];
}

static void aic_rt_count(AicRtOperation operation, uint64_t n) {
    (void)atomic_fetch_add_explicit(&aic_rt_counts_now()[operation], n, memory_order_relaxed);
}

static void aic_rt_growth_add(AicRtGrowth growth, uint64_t n) {
    _Atomic uint64_t* counts = aic_rt_place == 0 || aic_rt_place_count == 0
        ? aic_rt_growth_elsewhere
        : aic_rt_growth_of_places[aic_rt_place - 1];
    (void)atomic_fetch_add_explicit(&counts[growth], n, memory_order_relaxed);
}

/* A request for a buffer of `bytes` bytes with `cap` slots got it. */
static void aic_rt_growth_request(AicRtGrowth outcome, size_t cap, size_t bytes) {
    aic_rt_growth_add(AIC_RT_GROWTH_REQUEST, 1);
    aic_rt_growth_add(AIC_RT_GROWTH_CAPACITY, cap);
    aic_rt_growth_add(AIC_RT_GROWTH_BYTES, bytes);
    aic_rt_growth_add(outcome, 1);
}

/* `try_reserve` told the program that there is no room. The size can be too large for a
 * sum, so the report does not have it. */
static void aic_rt_growth_failed(AicRtGrowth reason) {
    aic_rt_growth_add(AIC_RT_GROWTH_REQUEST, 1);
    aic_rt_growth_add(reason, 1);
}

static void aic_rt_count_allocate(size_t bytes) {
    aic_rt_count(AIC_RT_OP_ALLOCATE, 1);
    aic_rt_count(AIC_RT_OP_ALLOCATE_BYTES, bytes);
}

/* Memory for the runtime itself. It is an `allocate` like any other, and this says
 * why there is one. */
static void aic_rt_count_bookkeeping(size_t bytes) {
    aic_rt_count_allocate(bytes);
    aic_rt_count(AIC_RT_OP_BOOKKEEPING, 1);
    aic_rt_count(AIC_RT_OP_BOOKKEEPING_BYTES, bytes);
}

static void aic_rt_count_copy(size_t bytes) {
    if (bytes > 0) {
        aic_rt_count(AIC_RT_OP_COPY, 1);
        aic_rt_count(AIC_RT_OP_COPY_BYTES, bytes);
    }
}

static void aic_rt_count_less(AicRtOperation operation, uint64_t n) {
    (void)atomic_fetch_sub_explicit(&aic_rt_counts_now()[operation], n, memory_order_relaxed);
}

/* The block of `bytes` that was just allocated takes the place of a smaller or
 * larger one of the same owner. `releases` is 1 when a release of the old block
 * follows: the owner goes on with the new one, so that is no `release`. */
static void aic_rt_count_as_reallocate(size_t bytes, int releases) {
    aic_rt_count_less(AIC_RT_OP_ALLOCATE, 1);
    aic_rt_count_less(AIC_RT_OP_ALLOCATE_BYTES, bytes);
    aic_rt_count(AIC_RT_OP_REALLOCATE, 1);
    aic_rt_count(AIC_RT_OP_REALLOCATE_BYTES, bytes);
    aic_rt_count_less(AIC_RT_OP_RELEASE_LOCAL, releases);
    aic_rt_count_less(AIC_RT_OP_RELEASE_LAST, releases);
}

/* Generated code calls this when a write into a box finds another owner. */
void aic_rt_count_detach(void) {
    aic_rt_count(AIC_RT_OP_DETACH, 1);
}

typedef uint64_t AicRtCountValues[AIC_RT_COUNT_PARTS][AIC_RT_OP_COUNT];

/* Adds `counts` to `sum`. Returns whether there are any. */
static int aic_rt_count_add_to(AicRtCountValues sum, AicRtCounts counts) {
    uint64_t any = 0;
    for (int part = 0; part < AIC_RT_COUNT_PARTS; ++part) {
        for (int i = 0; i < AIC_RT_OP_COUNT; ++i) {
            uint64_t value = atomic_load(&counts[part][i]);
            sum[part][i] += value;
            any |= value;
        }
    }
    return any != 0;
}

/* Writes the names of the counts that are too large. Returns whether there are any. */
static int aic_rt_count_write_overflows(FILE* out, AicRtCountValues counts) {
    const char* separator = "";
    for (int part = 0; part < AIC_RT_COUNT_PARTS; ++part) {
        for (int i = 0; i < AIC_RT_OP_COUNT; ++i) {
            if (counts[part][i] > INT64_MAX) {
                fprintf(
                    out,
                    "%s\"%s.%s.%s\"",
                    separator,
                    aic_rt_count_parts[part],
                    aic_rt_operation_names[i].group,
                    aic_rt_operation_names[i].field
                );
                separator = ", ";
            }
        }
    }
    return separator[0] != '\0';
}

/* Writes the counts of one part, which have these names. Those of the whole run have a line
 * for each operation. Those of a place have only the operations that happened. */
static void aic_rt_count_write_part(
    FILE* out,
    const AicRtCountName* names,
    int names_len,
    const uint64_t* counts,
    int is_whole_run
) {
    const char* before = is_whole_run ? "{\n    " : "{";
    for (int next = 0; next < names_len;) {
        const char* group = names[next].group;
        int first = next;
        uint64_t is_shown = (uint64_t)is_whole_run;
        while (next < names_len && strcmp(names[next].group, group) == 0) {
            is_shown |= counts[next];
            ++next;
        }
        if (is_shown == 0) {
            continue;
        }
        fprintf(out, "%s\"%s\": ", before, group);
        for (int i = first; i < next; ++i) {
            fprintf(out, "%s\"%s\": ", i == first ? "{" : ", ", names[i].field);
            if (counts[i] == AIC_RT_COUNT_UNKNOWN) {
                fputs("\"unknown\"", out);
            } else {
                fprintf(
                    out,
                    "%" PRIu64,
                    counts[i] > INT64_MAX ? (uint64_t)INT64_MAX : counts[i]
                );
            }
        }
        fputc('}', out);
        before = is_whole_run ? ",\n    " : ", ";
    }
    fputs(is_whole_run ? "\n  }" : before[0] == '{' ? "{}" : "}", out);
}

typedef uint64_t AicRtGrowthValues[AIC_RT_GROWTH_COUNT];

/* As aic_rt_count_add_to. */
static int aic_rt_growth_add_to(AicRtGrowthValues sum, AicRtGrowthCounts counts) {
    uint64_t any = 0;
    for (int i = 0; i < AIC_RT_GROWTH_COUNT; ++i) {
        uint64_t value = atomic_load(&counts[i]);
        sum[i] += value;
        any |= value;
    }
    return any != 0;
}

/* The allocator does not tell what it copies. A buffer that kept its address did not move.
 * For another address it can have copied the bytes, or given the same pages new addresses. */
static void aic_rt_growth_write(FILE* out, AicRtGrowthValues growth, int is_whole_run) {
    growth[AIC_RT_GROWTH_ALLOCATOR_COPY] =
        growth[AIC_RT_GROWTH_NEW_ADDRESS] == 0 ? 0 : AIC_RT_COUNT_UNKNOWN;
    fputs("\"vector_growth\": ", out);
    aic_rt_count_write_part(out, aic_rt_growth_names, AIC_RT_GROWTH_COUNT, growth, is_whole_run);
}

static void aic_rt_count_write_parts(FILE* out, AicRtCountValues counts, int is_whole_run) {
    for (int part = 0; part < AIC_RT_COUNT_PARTS; ++part) {
        fprintf(
            out,
            "%s\"%s\": ",
            part == 0 ? "" : is_whole_run ? ",\n  " : ", ",
            aic_rt_count_parts[part]
        );
        aic_rt_count_write_part(
            out, aic_rt_operation_names, AIC_RT_OP_COUNT, counts[part], is_whole_run
        );
    }
}

static void aic_rt_count_write_places(FILE* out) {
    AicRtCountValues elsewhere = {{0}};
    (void)aic_rt_count_add_to(elsewhere, aic_rt_counts_elsewhere);
    fputs("  \"unattributed\": {", out);
    aic_rt_count_write_parts(out, elsewhere, 0);
    AicRtGrowthValues growth_elsewhere = {0};
    if (aic_rt_growth_add_to(growth_elsewhere, aic_rt_growth_elsewhere)) {
        fputs(", ", out);
        aic_rt_growth_write(out, growth_elsewhere, 0);
    }
    fputs("},\n  \"places\": [", out);
    const char* before = "\n";
    const char* place = aic_count_places;
    for (size_t i = 0; i < aic_rt_place_count; ++i) {
        AicRtCountValues counts = {{0}};
        AicRtGrowthValues growth = {0};
        int has_growth = aic_rt_growth_add_to(growth, aic_rt_growth_of_places[i]);
        if (aic_rt_count_add_to(counts, aic_rt_counts_of_places[i]) || has_growth) {
            fprintf(out, "%s    {\"place\": %s, ", before, place);
            aic_rt_count_write_parts(out, counts, 0);
            if (has_growth) {
                fputs(", ", out);
                aic_rt_growth_write(out, growth, 0);
            }
            fputc('}', out);
            before = ",\n";
        }
        place += strlen(place) + 1;
    }
    fputs("\n  ]", out);
}

/* Replaces the report. `reason` is why it is not complete, or NULL. */
static void aic_rt_count_report(const char* reason, int has_counts) {
    FILE* out = aic_rt_count_file;
    rewind(out);
    int status = ftruncate(fileno(out), 0);
    AicRtCountValues counts = {{0}};
    AicRtGrowthValues growth = {0};
    if (has_counts) {
        (void)aic_rt_count_add_to(counts, aic_rt_counts_elsewhere);
        (void)aic_rt_growth_add_to(growth, aic_rt_growth_elsewhere);
        for (size_t i = 0; i < aic_rt_place_count; ++i) {
            (void)aic_rt_count_add_to(counts, aic_rt_counts_of_places[i]);
            (void)aic_rt_growth_add_to(growth, aic_rt_growth_of_places[i]);
        }
    }
    fprintf(
        out,
        "{\n  \"kind\": \"aicore_memory_counts\",\n  \"schema_version\": \"1.2\",\n"
        "  \"build\": %s,\n  \"overflowed\": [",
        aic_count_build
    );
    int has_overflow = aic_rt_count_write_overflows(out, counts);
    fprintf(
        out,
        "],\n  \"complete\": %s,\n  \"incomplete_reasons\": [",
        reason == NULL && !has_overflow ? "true" : "false"
    );
    if (reason != NULL) {
        fprintf(out, "\"%s\"%s", reason, has_overflow ? ", " : "");
    }
    fputs(has_overflow ? "\"overflow\"],\n  " : "],\n  ", out);
    if (has_counts) {
        aic_rt_count_write_parts(out, counts, 1);
        fputs(",\n  ", out);
        aic_rt_growth_write(out, growth, 1);
        fputs(",\n", out);
        aic_rt_count_write_places(out);
    } else {
        fputs(
            "\"counts\": null,\n  \"counts_while_unwinding\": null,\n"
            "  \"vector_growth\": null,\n  \"unattributed\": null,\n  \"places\": null",
            out
        );
    }
    fputs("\n}\n", out);
    if (fflush(out) != 0 || status != 0) {
        fprintf(stderr, "AICore runtime: cannot write the memory counts: %s\n", strerror(errno));
    }
}

/* A task that was joined can still clear up. One that nobody joined can run for
 * ever, so this gives up after a second. */
static int aic_rt_count_threads_run(void) {
    struct timespec moment = {0, 1000 * 1000};
    for (int waited_ms = 0; waited_ms < 1000; ++waited_ms) {
        if (atomic_load(&aic_rt_conc_thread_count) == 0) {
            return 0;
        }
        (void)nanosleep(&moment, NULL);
    }
    return 1;
}

/* Writes the counts, at the end of the program. `aic test` calls it at the end of a
 * test, so that its own work after the test does not count. */
void aic_rt_count_end(void) {
    static atomic_flag has_ended = ATOMIC_FLAG_INIT;
    if (!atomic_flag_test_and_set(&has_ended)) {
        aic_rt_count_report(aic_rt_count_threads_run() ? "threads_running" : NULL, 1);
    }
}

/* Runs before `main`. The programs that this one starts must not write to its
 * report, so they do not get the variable. */
__attribute__((constructor)) static void aic_rt_count_start(void) {
    const char* path = getenv("AIC_COUNT_MEMORY_OUTPUT");
    if (path == NULL || path[0] == '\0') {
        path = aic_count_output;
    }
    aic_rt_count_file = path[0] == '\0' ? NULL : fopen(path, "we");
    if (aic_rt_count_file == NULL) {
        if (path[0] != '\0') {
            fprintf(stderr, "AICore runtime: cannot write `%s`: %s\n", path, strerror(errno));
        }
        return;
    }
    (void)unsetenv("AIC_COUNT_MEMORY_OUTPUT");
    /* For tests: every count starts near the largest one. */
    if (getenv("AIC_TEST_COUNT_OVERFLOW") != NULL) {
        for (int i = 0; i < AIC_RT_OP_COUNT; ++i) {
            atomic_store(
                &aic_rt_counts_elsewhere[AIC_RT_COUNTS][i], (uint64_t)INT64_MAX - 1
            );
        }
    }
    size_t places = 0;
    for (const char* place = aic_count_places; place[0] != '\0'; place += strlen(place) + 1) {
        ++places;
    }
    aic_rt_counts_of_places = (AicRtCounts*)calloc(places, sizeof(AicRtCounts));
    aic_rt_growth_of_places = (AicRtGrowthCounts*)calloc(places, sizeof(AicRtGrowthCounts));
    aic_rt_place_count =
        aic_rt_counts_of_places == NULL || aic_rt_growth_of_places == NULL ? 0 : places;
    aic_rt_count_report("interrupted", 0);
    (void)atexit(aic_rt_count_end);
}

/* Copies one value, whose size is known from its type. That is no `copy` of the
 * contents of a block, so nothing counts it. */
static void aic_rt_copy_value(void* out, const void* value, size_t size) {
    memcpy(out, value, size);
}
#else
#define aic_rt_copy_value(out, value, size) memcpy((out), (value), (size))
#define aic_rt_count(operation, n) ((void)0)
#define aic_rt_count_allocate(bytes) ((void)0)
#define aic_rt_count_bookkeeping(bytes) ((void)0)
#define aic_rt_count_copy(bytes) ((void)0)
#define aic_rt_count_as_reallocate(bytes, releases) ((void)0)
#define aic_rt_growth_failed(reason) ((void)0)
#endif

/* The allocator of the C library. The runtime uses it for its own lists and
 * tables. Values of the program live in counted blocks, see there: `malloc` and
 * `free` get another meaning below. */
static AIC_RT_INLINE void* aic_rt_sys_try_malloc(size_t size) {
    return aic_rt_allocation_must_fail() ? NULL : malloc(size);
}

static AIC_RT_INLINE void* aic_rt_sys_try_calloc(size_t count, size_t size) {
    return aic_rt_allocation_must_fail() ? NULL : calloc(count, size);
}

static AIC_RT_INLINE void* aic_rt_sys_try_realloc(void* ptr, size_t size) {
    return aic_rt_allocation_must_fail() ? NULL : realloc(ptr, size);
}

static void* aic_rt_sys_malloc(size_t size) {
    aic_rt_count_bookkeeping(size);
    void* ptr = aic_rt_sys_try_malloc(size);
    if (ptr == NULL && size != 0) {
        aic_rt_out_of_memory(1, size);
    }
    return ptr;
}

static void* aic_rt_sys_calloc(size_t count, size_t size) {
    aic_rt_count_bookkeeping(count * size);
    void* ptr = aic_rt_sys_try_calloc(count, size);
    if (ptr == NULL && count != 0 && size != 0) {
        aic_rt_out_of_memory(count, size);
    }
    return ptr;
}

static void* aic_rt_sys_realloc(void* ptr, size_t size) {
    aic_rt_count_bookkeeping(size);
    void* grown = aic_rt_sys_try_realloc(ptr, size);
    if (grown == NULL && size != 0) {
        aic_rt_out_of_memory(1, size);
    }
    return grown;
}

static void aic_rt_sys_free(void* ptr) {
    free(ptr);
}

/*
 * A recursion that is too deep reaches the end of its stack, and the system
 * sends a signal. The handler runs on a stack of its own, writes a message and
 * ends the process. It takes the signal for a stack overflow when the address
 * of the fault is near the stack pointer, so it needs no limits of any stack.
 * All other faults end the process as they do without a handler.
 *
 * The main thread and tasks have the handler, because only they run code of the
 * program. In builds with a sanitizer, the sanitizer reports the overflow.
 */
static const char aic_rt_stack_overflow_message[] =
    "AICore runtime: stack overflow: the program has too many nested calls\n";

/* The stack of a task, and the room below it that a large frame cannot skip. A size that the
 * program gives goes up to the next step, so it is the same on each system. */
#define AIC_RT_TASK_STACK_BYTES ((size_t)8 * 1024 * 1024)
#define AIC_RT_STACK_STEP_BYTES ((size_t)64 * 1024)
#define AIC_RT_STACK_MIN_BYTES ((size_t)256 * 1024)
#define AIC_RT_STACK_GUARD_BYTES ((size_t)1024 * 1024)

#if defined(__has_feature)
#if __has_feature(address_sanitizer) || __has_feature(thread_sanitizer)
#define AIC_RT_HAS_SANITIZER 1
#endif
#if __has_feature(address_sanitizer)
#include <sanitizer/asan_interface.h>
#define AIC_RT_HAS_ADDRESS_SANITIZER 1
#endif
#if __has_feature(thread_sanitizer)
#define AIC_RT_HAS_THREAD_SANITIZER 1
#endif
#endif

#ifdef AIC_RT_HAS_THREAD_SANITIZER
/*
 * ThreadSanitizer writes each open call of a thread into a list with room for 65,536 calls,
 * and does not look for its end. The deepest calls stay out of the list here: a report then
 * shows the place itself and the calls further up. The compiler puts a call of the first
 * function to the start of each function, and one of the second to its end.
 *
 * On Linux, the linker sends the calls here (`--wrap`). In a library that another build links,
 * nothing does that, so the names behind it can be missing.
 */
#define AIC_RT_LISTED_CALLS 65000
#define AIC_RT_NOT_WATCHED __attribute__((disable_sanitizer_instrumentation))

static _Thread_local int64_t aic_rt_open_calls;

#ifdef __APPLE__
#include <dlfcn.h>
static _Atomic(void*) aic_rt_tsan_enter;
static _Atomic(void*) aic_rt_tsan_leave;

/* The function of the sanitizer with the same name as the one that calls this. */
AIC_RT_NOT_WATCHED static void* aic_rt_tsan_function(_Atomic(void*)* place, const char* name) {
    void* function = atomic_load_explicit(place, memory_order_relaxed);
    if (function == NULL) {
        function = dlsym(RTLD_NEXT, name);
        atomic_store_explicit(place, function, memory_order_relaxed);
    }
    return function;
}

AIC_RT_NOT_WATCHED void __tsan_func_entry(void* caller) {
    if (aic_rt_open_calls++ < AIC_RT_LISTED_CALLS) {
        void* enter = aic_rt_tsan_function(&aic_rt_tsan_enter, "__tsan_func_entry");
        ((void (*)(void*))enter)(caller);
    }
}

AIC_RT_NOT_WATCHED void __tsan_func_exit(void) {
    if (--aic_rt_open_calls < AIC_RT_LISTED_CALLS) {
        ((void (*)(void))aic_rt_tsan_function(&aic_rt_tsan_leave, "__tsan_func_exit"))();
    }
}
#else
__attribute__((weak)) void __real___tsan_func_entry(void* caller);
__attribute__((weak)) void __real___tsan_func_exit(void);

AIC_RT_NOT_WATCHED void __wrap___tsan_func_entry(void* caller) {
    if (aic_rt_open_calls++ < AIC_RT_LISTED_CALLS) {
        __real___tsan_func_entry(caller);
    }
}

AIC_RT_NOT_WATCHED void __wrap___tsan_func_exit(void) {
    if (--aic_rt_open_calls < AIC_RT_LISTED_CALLS) {
        __real___tsan_func_exit();
    }
}
#endif
#endif

#if (defined(__APPLE__) || defined(__linux__)) && \
    (defined(__aarch64__) || defined(__x86_64__)) && !defined(AIC_RT_HAS_SANITIZER)
#define AIC_RT_SIGNAL_STACK_BYTES ((size_t)64 * 1024)

static uintptr_t aic_rt_stack_pointer_of(const ucontext_t* context) {
#if defined(__APPLE__) && defined(__aarch64__)
    return (uintptr_t)__darwin_arm_thread_state64_get_sp(context->uc_mcontext->__ss);
#elif defined(__APPLE__)
    return (uintptr_t)context->uc_mcontext->__ss.__rsp;
#elif defined(__aarch64__)
    return (uintptr_t)context->uc_mcontext.sp;
#else
    return (uintptr_t)context->uc_mcontext.gregs[REG_RSP];
#endif
}

static void aic_rt_on_fault(int signo, siginfo_t* info, void* context) {
    uintptr_t at = (uintptr_t)info->si_addr;
    uintptr_t stack_pointer = aic_rt_stack_pointer_of((const ucontext_t*)context);
    /* A call writes right below the stack pointer, a new frame above it. */
    if (at + 4096 >= stack_pointer && at < stack_pointer + AIC_RT_STACK_GUARD_BYTES) {
        aic_rt_stop(aic_rt_stack_overflow_message, AIC_RT_EXIT_STACK_OVERFLOW);
    }
    /* The same instruction runs again, now without the handler. */
    struct sigaction action;
    memset(&action, 0, sizeof(action));
    action.sa_handler = SIG_DFL;
    (void)sigaction(signo, &action, NULL);
}

/* Gives the thread the stack for the handler, or takes it away (NULL). */
static void aic_rt_signal_stack_use(unsigned char* stack) {
    stack_t signal_stack;
    memset(&signal_stack, 0, sizeof(signal_stack));
    signal_stack.ss_sp = stack;
    signal_stack.ss_size = AIC_RT_SIGNAL_STACK_BYTES;
    signal_stack.ss_flags = stack == NULL ? SS_DISABLE : 0;
    (void)sigaltstack(&signal_stack, NULL);
}

static void aic_rt_stack_overflow_watch(void) {
    static unsigned char stack[AIC_RT_SIGNAL_STACK_BYTES] __attribute__((aligned(16)));
    aic_rt_signal_stack_use(stack);
    struct sigaction action;
    memset(&action, 0, sizeof(action));
    action.sa_sigaction = aic_rt_on_fault;
    action.sa_flags = SA_SIGINFO | SA_ONSTACK;
    (void)sigaction(SIGSEGV, &action, NULL);
    (void)sigaction(SIGBUS, &action, NULL);
}

typedef struct {
    void* (*run)(void*);
    void* arg;
#ifdef AIC_RT_COUNT_MEMORY
    int32_t place; /* what starts the task */
#endif
} AicTaskThread;

static void* aic_rt_task_thread_main(void* raw) {
    unsigned char stack[AIC_RT_SIGNAL_STACK_BYTES] __attribute__((aligned(16)));
    AicTaskThread task = *(AicTaskThread*)raw;
    aic_rt_sys_free(raw);
    aic_rt_signal_stack_use(stack);
#ifdef AIC_RT_COUNT_MEMORY
    aic_rt_count_at(task.place);
#endif
    void* result = task.run(task.arg);
    aic_rt_signal_stack_use(NULL);
    return result;
}
#elif defined(_WIN32)
static LONG WINAPI aic_rt_on_exception(EXCEPTION_POINTERS* info) {
    if (info->ExceptionRecord->ExceptionCode == EXCEPTION_STACK_OVERFLOW) {
        aic_rt_stop(aic_rt_stack_overflow_message, AIC_RT_EXIT_STACK_OVERFLOW);
    }
    return EXCEPTION_CONTINUE_SEARCH;
}

static void aic_rt_stack_overflow_watch(void) {
    (void)AddVectoredExceptionHandler(1, aic_rt_on_exception);
}
#else
static void aic_rt_stack_overflow_watch(void) {
    (void)aic_rt_stack_overflow_message;
}
#endif

/* Starts a thread that runs code of the program, with room for `stack_bytes` or for a normal
 * task (0). Returns 0, or an error number when there is no thread. */
static int aic_rt_task_thread_create(
    pthread_t* thread,
    void* (*run)(void*),
    void* arg,
    size_t stack_bytes
) {
#ifdef _WIN32
    if (stack_bytes != 0) {
        return ENOTSUP;
    }
    return pthread_create(thread, NULL, run, arg);
#else
    pthread_attr_t attributes;
    int error = pthread_attr_init(&attributes);
    if (error != 0) {
        return error;
    }
    (void)pthread_attr_setguardsize(&attributes, AIC_RT_STACK_GUARD_BYTES);
    size_t size = AIC_RT_TASK_STACK_BYTES + AIC_RT_STACK_GUARD_BYTES;
    if (stack_bytes != 0) {
        size_t room = stack_bytes < AIC_RT_STACK_MIN_BYTES ? AIC_RT_STACK_MIN_BYTES : stack_bytes;
        size = (room + AIC_RT_STACK_STEP_BYTES - 1) / AIC_RT_STACK_STEP_BYTES * AIC_RT_STACK_STEP_BYTES
            + AIC_RT_STACK_GUARD_BYTES;
#ifdef AIC_RT_SIGNAL_STACK_BYTES
        /* The stack for the handler is a part of it. */
        size += AIC_RT_SIGNAL_STACK_BYTES;
#endif
    }
    error = pthread_attr_setstacksize(&attributes, size);
    if (error != 0 && stack_bytes != 0) {
        (void)pthread_attr_destroy(&attributes);
        return error;
    }
#ifdef AIC_RT_SIGNAL_STACK_BYTES
    AicTaskThread* task = (AicTaskThread*)aic_rt_sys_malloc(sizeof(AicTaskThread));
    task->run = run;
    task->arg = arg;
#ifdef AIC_RT_COUNT_MEMORY
    task->place = aic_rt_count_place();
#endif
    error = pthread_create(thread, &attributes, aic_rt_task_thread_main, task);
    if (error != 0) {
        aic_rt_sys_free(task);
    }
#else
    error = pthread_create(thread, &attributes, run, arg);
#endif
    (void)pthread_attr_destroy(&attributes);
    return error;
#endif
}

/*
 * Panics.
 *
 * A panic ends at the closest boundary on the stack. On the way there it unwinds
 * the stack, and each function releases what it owns: a function of the program
 * in the landing pads that src/codegen/unwind.rs writes, and a function here with
 * AIC_RT_ON_EXIT. So a function that runs code of the program can end in the
 * middle. It has to bring its data into order before such a call, or needs an
 * AIC_RT_ON_EXIT for the rest of its work. The same holds for a lock.
 *
 * The program ends when nothing can catch the panic: no boundary is on the stack,
 * or a second panic leaves a `drop` method that runs because of the first one.
 * Windows has other tables for the unwinding, so each panic ends the program
 * there.
 */
typedef struct {
    AicString message;
    AicString file;
    int64_t line;
    int64_t column;
} AicRtPanicInfo;

typedef struct AicRtBoundary {
    jmp_buf target;
    uintptr_t frame; /* the frame of aic_rt_catch_info on the stack */
    struct AicRtBoundary* outer;
    AicRtPanicInfo* info; /* NULL when nobody asks for it */
    int is_unwinding;
#ifdef AIC_RT_COUNT_MEMORY
    int32_t place; /* what made the boundary */
#endif
#ifdef AIC_RT_HAS_THREAD_SANITIZER
    int64_t calls;
#endif
#ifndef _WIN32
    struct _Unwind_Exception exception;
#endif
} AicRtBoundary;

static _Thread_local AicRtBoundary* aic_rt_boundary;

/* Runs `body(env)`. Returns 1 when it ended with a panic, else 0. `info`, which can
 * be NULL, gets what the panic says. */
static AIC_RT_NOINLINE int aic_rt_catch_info(
    void (*body)(void*),
    void* env,
    AicRtPanicInfo* info
) {
    AicRtBoundary boundary;
    memset(&boundary, 0, sizeof(boundary));
    boundary.frame = (uintptr_t)__builtin_frame_address(0);
    boundary.outer = aic_rt_boundary;
    boundary.info = info;
#ifdef AIC_RT_COUNT_MEMORY
    boundary.place = aic_rt_count_place();
#endif
#ifdef AIC_RT_HAS_THREAD_SANITIZER
    boundary.calls = aic_rt_open_calls;
#endif
#ifndef _WIN32
    if (_setjmp(boundary.target) != 0) {
        aic_rt_boundary = boundary.outer;
#ifdef AIC_RT_COUNT_MEMORY
        aic_rt_count_at(boundary.place);
#endif
#ifdef AIC_RT_HAS_THREAD_SANITIZER
        aic_rt_open_calls = boundary.calls;
#endif
        return 1;
    }
#endif
    aic_rt_boundary = &boundary;
    body(env);
    aic_rt_boundary = boundary.outer;
    return 0;
}

static int aic_rt_catch(void (*body)(void*), void* env) {
    return aic_rt_catch_info(body, env, NULL);
}

/* Whether a panic leaves functions of this thread at the moment. */
static int aic_rt_is_unwinding(void) {
    return aic_rt_boundary != NULL && aic_rt_boundary->is_unwinding;
}

#ifdef AIC_RT_COUNT_MEMORY
/* The same, also inside a `catch` of a `drop` method that a panic runs. */
static int aic_rt_panic_runs(void) {
    const AicRtBoundary* boundary = aic_rt_boundary;
    while (boundary != NULL && !boundary->is_unwinding) {
        boundary = boundary->outer;
    }
    return boundary != NULL;
}
#endif

#ifndef _WIN32
/* The unwinder asks before it leaves a frame. */
static _Unwind_Reason_Code aic_rt_unwind_stop(
    int version,
    _Unwind_Action actions,
    _Unwind_Exception_Class exception_class,
    struct _Unwind_Exception* exception,
    struct _Unwind_Context* context,
    void* raw_boundary
) {
    (void)version;
    (void)exception_class;
    (void)exception;
    AicRtBoundary* boundary = (AicRtBoundary*)raw_boundary;
    if ((actions & _UA_END_OF_STACK) != 0 || _Unwind_GetCFA(context) > boundary->frame) {
        _longjmp(boundary->target, 1);
    }
    return _URC_NO_REASON;
}
#endif

/* Unwinds the stack to the boundary. Returns when there is none, or when it has a
 * panic already. */
static void aic_rt_unwind(void) {
#ifndef _WIN32
    AicRtBoundary* boundary = aic_rt_boundary;
    if (boundary == NULL) {
        return;
    }
    if (boundary->is_unwinding) {
        fprintf(stderr, "AICore panic: a `drop` method panicked during another panic\n");
        fflush(stderr);
        return;
    }
    boundary->is_unwinding = 1;
#ifdef AIC_RT_HAS_ADDRESS_SANITIZER
    /* The frames that go away do not say so. */
    __asan_handle_no_return();
#endif
    (void)_Unwind_ForcedUnwind(&boundary->exception, aic_rt_unwind_stop, boundary);
#endif
}

/*
 * Tables of slots that every thread can use.
 *
 * A table is a list of blocks. A block never moves and is never freed, so a
 * pointer to a slot stays valid. Block k holds 64 << k slots. Taking and
 * returning a slot is one step on a list of free slots, and finding the slot of
 * a handle reads only atomics. No lock guards the table as a whole.
 *
 * `state` holds the use counter of the slot in its upper half. The lower half
 * holds AIC_RT_SLOT_LIVE while the handle is open. A table uses one of two
 * protocols for the rest of it:
 *
 *   - Maps and buffers, and the payloads and shared values of `std.concurrent`:
 *     `aic_rt_slot_lock` and `aic_rt_slot_unlock` let one thread at a time work
 *     with the object. A map has one owner, but an `Arc` hands it out to several
 *     threads. Every slot has a lock of its own. The check of the handle and the
 *     lock are one atomic step. A close takes the lock too, so a handle that was
 *     found open stays open until the unlock.
 *   - Files, sockets, processes and other objects whose calls can block:
 *     `aic_rt_slot_enter` and `aic_rt_slot_leave` count the threads that work
 *     with the object. The check of the handle and the count are one atomic
 *     step. `aic_rt_slot_close` ends the handle at once: every later use of it
 *     is refused. The object itself is released by the last thread that leaves
 *     it, so no thread loses an object that it works with.
 *
 * A slot that is not open has no users and belongs to one thread: the one that
 * took it, has it as a spare slot, or was the last to leave it. Only this thread
 * changes its `state`, so it can do that with a load and a store. Any other thread
 * can still hold an old handle of the slot. It must not write to `state`, not even
 * for a moment: it changes `state` only with a compare-exchange from a value that
 * is open for its handle.
 */
#define AIC_RT_SLOT_LIVE UINT64_C(0x80000000)
#define AIC_RT_SLOT_USERS UINT64_C(0x7fffffff)
#define AIC_RT_SLOT_FIRST_BLOCK_BITS 6
#define AIC_RT_SLOT_BLOCKS 26
#define AIC_RT_SLOT_MAX INT64_C(0x7fffffff)

/* Two threads that write to the same line of the cache wait for each other. This is
 * the line of an Apple processor, and two lines of others, which they often load
 * together. */
#define AIC_RT_CACHE_LINE 128

/* The first member of every slot. */
typedef struct {
    _Atomic uint64_t state;
    _Atomic uint32_t next_free; /* index + 1 of the next one in the free list, or 0 */
    uint32_t next_spare;        /* the same for the next slot of a group, see AicSlotSpares */
    uint32_t index;             /* written once, before the slot is first used */
} AicSlotHeader;

typedef struct {
    size_t slot_size;
    uint32_t use_mask; /* the use counter of a slot starts again after this value */
    /* The lower half is index + 1 of the first free slot, or 0. The upper half
     * counts the changes, so that a compare-exchange with an old value fails. */
    _Atomic uint64_t free_head;
    _Atomic int64_t len; /* slots that were handed out at least once */
    _Atomic(unsigned char*) blocks[AIC_RT_SLOT_BLOCKS];
} AicSlotTable;

#define AIC_RT_SLOT_TABLE_INIT(type) \
    {.slot_size = sizeof(type), .use_mask = AIC_RT_HANDLE_USE_MASK}

/*
 * `std` hands out the ids of processes, tasks, channels and shared values as
 * `UInt32` numbers too, and some of these must not be above 2^31 - 1. Such an id
 * holds the slot index in 12 bits and the use counter above them. The counter
 * of these tables has only 18 bits. A slot beyond the first AIC_RT_ID_SLOTS has
 * no short id: its id is the handle with a mark, and no `UInt32` can hold it.
 */
#define AIC_RT_ID_SLOTS INT64_C(4096)
#define AIC_RT_ID_USE_MASK UINT32_C(0x3ffff)
#define AIC_RT_ID_LONG (INT64_C(1) << 61)
#define AIC_RT_ID_TABLE_INIT(type) \
    {.slot_size = sizeof(type), .use_mask = AIC_RT_ID_USE_MASK}

static int64_t aic_rt_id_of_handle(int64_t handle) {
    if (handle <= 0) {
        return 0;
    }
    int64_t slot = (int64_t)((uint64_t)handle & UINT32_MAX);
    return slot <= AIC_RT_ID_SLOTS ? (handle >> 32) * AIC_RT_ID_SLOTS + slot
                                   : handle | AIC_RT_ID_LONG;
}

/* The slot handle of an id, or 0, which no slot has. */
static int64_t aic_rt_handle_of_id(int64_t id) {
    if (id > AIC_RT_ID_LONG) {
        return id - AIC_RT_ID_LONG;
    }
    if (id <= 0 || id > ((int64_t)AIC_RT_ID_USE_MASK + 1) * AIC_RT_ID_SLOTS) {
        return 0;
    }
    return aic_rt_handle_make((id - 1) % AIC_RT_ID_SLOTS, (uint32_t)((id - 1) / AIC_RT_ID_SLOTS));
}

static unsigned aic_rt_slot_block_of(int64_t index, size_t* out_offset) {
    uint64_t position = (uint64_t)index + (UINT64_C(1) << AIC_RT_SLOT_FIRST_BLOCK_BITS);
    unsigned top = 63u - (unsigned)__builtin_clzll(position);
    *out_offset = (size_t)(position - (UINT64_C(1) << top));
    return top - AIC_RT_SLOT_FIRST_BLOCK_BITS;
}

/* The slot with this index, which must be below `len`. */
static void* aic_rt_slot_at(AicSlotTable* table, int64_t index) {
    size_t offset = 0;
    unsigned block = aic_rt_slot_block_of(index, &offset);
    unsigned char* base = atomic_load_explicit(&table->blocks[block], memory_order_acquire);
    return base + offset * table->slot_size;
}

static void aic_rt_slot_reserve_block(AicSlotTable* table, int64_t index) {
    size_t offset = 0;
    unsigned block = aic_rt_slot_block_of(index, &offset);
    if (atomic_load_explicit(&table->blocks[block], memory_order_acquire) != NULL) {
        return;
    }
    size_t slots = (size_t)1 << (block + AIC_RT_SLOT_FIRST_BLOCK_BITS);
    /* The slots of locks and channels start at a line of the cache. */
    unsigned char* start =
        (unsigned char*)aic_rt_sys_calloc(1, slots * table->slot_size + AIC_RT_CACHE_LINE);
    unsigned char* fresh = start + (-(uintptr_t)start & (AIC_RT_CACHE_LINE - 1));
    unsigned char* expected = NULL;
    if (!atomic_compare_exchange_strong_explicit(
            &table->blocks[block],
            &expected,
            fresh,
            memory_order_acq_rel,
            memory_order_acquire
        )) {
        /* Another thread added the block first. */
        aic_rt_sys_free(start);
    }
}

/* Takes the first slot of the free list, with its group when the table has spare
 * slots. NULL when the list is empty. */
static AicSlotHeader* aic_rt_slot_pop(AicSlotTable* table) {
    uint64_t head = atomic_load_explicit(&table->free_head, memory_order_acquire);
    while ((head & UINT64_C(0xffffffff)) != 0) {
        AicSlotHeader* slot = (AicSlotHeader*)aic_rt_slot_at(
            table,
            (int64_t)(head & UINT64_C(0xffffffff)) - 1
        );
        uint64_t next = atomic_load_explicit(&slot->next_free, memory_order_relaxed);
        uint64_t replacement = (((head >> 32) + 1) << 32) | next;
        if (atomic_compare_exchange_weak_explicit(
                &table->free_head,
                &head,
                replacement,
                memory_order_acq_rel,
                memory_order_acquire
            )) {
            return slot;
        }
    }
    return NULL;
}

/* Takes a slot that no other thread can reach, or returns NULL when `limit`
 * slots are in use. The caller fills the slot in and then calls
 * `aic_rt_slot_open`. */
static void* aic_rt_slot_take(AicSlotTable* table, int64_t limit) {
    for (;;) {
        AicSlotHeader* slot = aic_rt_slot_pop(table);
        if (slot != NULL) {
            return slot;
        }
        int64_t len = atomic_load_explicit(&table->len, memory_order_acquire);
        if (len >= limit) {
            return NULL;
        }
        aic_rt_slot_reserve_block(table, len);
        if (atomic_compare_exchange_strong_explicit(
                &table->len,
                &len,
                len + 1,
                memory_order_acq_rel,
                memory_order_acquire
            )) {
            slot = (AicSlotHeader*)aic_rt_slot_at(table, len);
            slot->index = (uint32_t)len;
            return slot;
        }
    }
}

/* The slot is not open, so no other thread changes `state` in between. */
static int64_t aic_rt_slot_open(void* slot) {
    AicSlotHeader* header = (AicSlotHeader*)slot;
    uint64_t state = atomic_load_explicit(&header->state, memory_order_relaxed);
    atomic_store_explicit(&header->state, state | AIC_RT_SLOT_LIVE, memory_order_release);
    return aic_rt_handle_make((int64_t)header->index, (uint32_t)(state >> 32));
}

/* Ends the use of a slot that is not open and belongs to this thread: handles of
 * this use are refused from now on. */
static void aic_rt_slot_retire(AicSlotTable* table, void* slot) {
    AicSlotHeader* header = (AicSlotHeader*)slot;
    uint64_t use = atomic_load_explicit(&header->state, memory_order_relaxed) >> 32;
    use = (use + 1) & table->use_mask;
    atomic_store_explicit(&header->state, use << 32, memory_order_release);
}

/* Adds a slot that is not in use to the free list, with its group when the table has
 * spare slots. */
static void aic_rt_slot_push(AicSlotTable* table, void* slot) {
    AicSlotHeader* header = (AicSlotHeader*)slot;
    uint64_t head = atomic_load_explicit(&table->free_head, memory_order_acquire);
    uint64_t replacement = 0;
    do {
        atomic_store_explicit(
            &header->next_free,
            (uint32_t)(head & UINT64_C(0xffffffff)),
            memory_order_relaxed
        );
        replacement = (((head >> 32) + 1) << 32) | (header->index + 1);
    } while (!atomic_compare_exchange_weak_explicit(
        &table->free_head,
        &head,
        replacement,
        memory_order_acq_rel,
        memory_order_acquire
    ));
}

/*
 * Free slots that one thread has for itself.
 *
 * Every thread of the program changes `free_head`, so threads that share no
 * object would still wait for each other at each map and each message. With spare
 * slots, a thread goes to the table only once for AIC_RT_SLOT_GROUP objects
 * that it opens or closes, also when it only opens them and another thread closes
 * them. The free list of such a table holds whole groups, and `next_spare` leads
 * through the slots of a group. So one step moves a group, and nothing has to walk
 * through slots that another thread used last. A thread has up to two groups: with
 * one, an object more or less at its end would move a group each time.
 *
 * Only a table without a limit can have spare slots, because they count as used for
 * the other threads.
 */
#define AIC_RT_SLOT_GROUP 16

typedef struct {
    uint32_t first; /* index + 1 of the first slot of the group in use, or 0 */
    uint32_t count; /* at least the number of its slots */
    uint32_t full;  /* the same as `first` for the second group */
} AicSlotSpares;

/* Adds a group of new slots to the table. Such a table grows only here, so a group
 * never lies in two blocks. The slots of a group lie next to each other: two threads
 * that used neighbors would wait for the same cache line. Returns index + 1 of the
 * first one, or 0 when the table is full. */
static uint32_t aic_rt_slot_new_group(AicSlotTable* table) {
    int64_t len = atomic_load_explicit(&table->len, memory_order_acquire);
    do {
        if (len > AIC_RT_SLOT_MAX - AIC_RT_SLOT_GROUP) {
            return 0;
        }
        aic_rt_slot_reserve_block(table, len);
    } while (!atomic_compare_exchange_weak_explicit(
        &table->len,
        &len,
        len + AIC_RT_SLOT_GROUP,
        memory_order_acq_rel,
        memory_order_acquire
    ));
    for (uint32_t i = 0; i < AIC_RT_SLOT_GROUP; ++i) {
        AicSlotHeader* slot = (AicSlotHeader*)aic_rt_slot_at(table, len + i);
        slot->index = (uint32_t)len + i;
        slot->next_spare = i + 1 == AIC_RT_SLOT_GROUP ? 0 : slot->index + 2;
    }
    return (uint32_t)len + 1;
}

/* Gets a group for `spares`, whose first one is empty. Returns 0 when the table is
 * full. */
static AIC_RT_NOINLINE int aic_rt_slot_next_group(AicSlotTable* table, AicSlotSpares* spares) {
    uint32_t first = spares->full;
    if (first == 0) {
        AicSlotHeader* slot = aic_rt_slot_pop(table);
        first = slot != NULL ? slot->index + 1 : aic_rt_slot_new_group(table);
    }
    *spares = (AicSlotSpares){first, AIC_RT_SLOT_GROUP, 0};
    return first != 0;
}

/* The same as `aic_rt_slot_take`, for a table with spare slots. */
static void* aic_rt_slot_take_spare(AicSlotTable* table, AicSlotSpares* spares) {
    if (spares->first == 0 && !aic_rt_slot_next_group(table, spares)) {
        return NULL;
    }
    AicSlotHeader* slot = (AicSlotHeader*)aic_rt_slot_at(table, (int64_t)spares->first - 1);
    spares->first = slot->next_spare;
    spares->count -= 1;
    return slot;
}

/* Starts a new group for closed slots. */
static AIC_RT_NOINLINE void aic_rt_slot_end_group(AicSlotTable* table, AicSlotSpares* spares) {
    if (spares->full != 0) {
        aic_rt_slot_push(table, aic_rt_slot_at(table, (int64_t)spares->full - 1));
    }
    *spares = (AicSlotSpares){0, 0, spares->first};
}

/* The same as `aic_rt_slot_push`, for a table with spare slots. */
static void aic_rt_slot_push_spare(
    AicSlotTable* table,
    AicSlotSpares* spares,
    AicSlotHeader* slot
) {
    if (spares->count == AIC_RT_SLOT_GROUP) {
        aic_rt_slot_end_group(table, spares);
    }
    slot->next_spare = spares->first;
    spares->first = slot->index + 1;
    spares->count += 1;
}

/* Moves all spare slots of a thread that ends to the free list. */
static void aic_rt_slot_give_back(AicSlotTable* table, AicSlotSpares* spares) {
    aic_rt_slot_end_group(table, spares);
    aic_rt_slot_end_group(table, spares);
}

/* Returns a slot that no thread can reach any more: one that was taken and not
 * opened, or one that was closed and left by its last thread. */
static void aic_rt_slot_put(AicSlotTable* table, void* slot) {
    aic_rt_slot_retire(table, slot);
    aic_rt_slot_push(table, slot);
}

/* The slot that `handle` names, or NULL when its block does not exist. A slot
 * that was never used is not open, and a number that is no handle has a use
 * counter that no slot has, so the caller refuses both. */
static AIC_RT_INLINE AicSlotHeader* aic_rt_slot_header(AicSlotTable* table, int64_t handle) {
    uint32_t index = (uint32_t)((uint64_t)handle & UINT64_C(0xffffffff)) - 1;
    size_t offset = index;
    unsigned block = 0;
    if (index >= (UINT32_C(1) << AIC_RT_SLOT_FIRST_BLOCK_BITS)) {
        if (index >= AIC_RT_SLOT_MAX) {
            return NULL;
        }
        block = aic_rt_slot_block_of(index, &offset);
    }
    unsigned char* base = atomic_load_explicit(&table->blocks[block], memory_order_acquire);
    return base == NULL ? NULL : (AicSlotHeader*)(void*)(base + offset * table->slot_size);
}

static int aic_rt_slot_is_open(uint64_t state, int64_t handle) {
    return (state & AIC_RT_SLOT_LIVE) != 0 &&
           aic_rt_handle_is_current(handle, (uint32_t)(state >> 32));
}

static void* aic_rt_slot_enter_with(AicSlotTable* table, int64_t handle, uint64_t cleared) {
    AicSlotHeader* slot = aic_rt_slot_header(table, handle);
    if (slot == NULL) {
        return NULL;
    }
    uint64_t state = atomic_load_explicit(&slot->state, memory_order_acquire);
    do {
        if (!aic_rt_slot_is_open(state, handle)) {
            return NULL;
        }
    } while (!atomic_compare_exchange_weak_explicit(
        &slot->state,
        &state,
        (state & ~cleared) + 1,
        memory_order_acq_rel,
        memory_order_acquire
    ));
    return slot;
}

/* Starts to work with an object that other threads can reach too. Every call
 * that does not return NULL needs one `aic_rt_slot_leave`. */
static void* aic_rt_slot_enter(AicSlotTable* table, int64_t handle) {
    return aic_rt_slot_enter_with(table, handle, 0);
}

/* Enters a slot once more. It has a user that does not leave before this returns: the caller,
 * or an object that the caller has locked. */
static void aic_rt_slot_enter_again(void* slot) {
    AicSlotHeader* header = (AicSlotHeader*)slot;
    (void)atomic_fetch_add_explicit(&header->state, 1, memory_order_relaxed);
}

/* Ends the handle. Exactly one caller gets the slot; it has entered it, and
 * leaves it like every other thread. */
static void* aic_rt_slot_close(AicSlotTable* table, int64_t handle) {
    return aic_rt_slot_enter_with(table, handle, AIC_RT_SLOT_LIVE);
}

/* The same for a thread that has entered the slot already. Returns 1 for the
 * one thread that ends the handle. */
static int aic_rt_slot_end(void* slot) {
    AicSlotHeader* header = (AicSlotHeader*)slot;
    uint64_t before =
        atomic_fetch_and_explicit(&header->state, ~AIC_RT_SLOT_LIVE, memory_order_acq_rel);
    return (before & AIC_RT_SLOT_LIVE) != 0;
}

/* Whether the handle was closed while this thread works with the slot. */
static int aic_rt_slot_is_closing(void* slot) {
    AicSlotHeader* header = (AicSlotHeader*)slot;
    return (atomic_load_explicit(&header->state, memory_order_acquire) & AIC_RT_SLOT_LIVE) == 0;
}

/* Whether another thread works with the slot that this thread has entered. */
static int aic_rt_slot_is_shared(void* slot) {
    AicSlotHeader* header = (AicSlotHeader*)slot;
    return (atomic_load_explicit(&header->state, memory_order_acquire) & AIC_RT_SLOT_USERS) > 1;
}

/* Returns 1 when the handle is closed and this was the last thread. The caller
 * then releases what the slot holds and calls `aic_rt_slot_put`. */
static int aic_rt_slot_leave(void* slot) {
    AicSlotHeader* header = (AicSlotHeader*)slot;
    uint64_t before = atomic_fetch_sub_explicit(&header->state, 1, memory_order_acq_rel);
    return (before & (AIC_RT_SLOT_LIVE | AIC_RT_SLOT_USERS)) == 1;
}

/* Lets other threads run. The holder of a slot lock does only work in memory,
 * so the wait is short unless the holder is not scheduled. */
static void aic_rt_slot_lock_wait(unsigned attempt) {
    if (attempt < 64) {
        return;
    }
#ifdef _WIN32
    if (attempt < 128) {
        (void)SwitchToThread();
    } else {
        Sleep(1);
    }
#else
    if (attempt < 128) {
        (void)sched_yield();
    } else {
        struct timespec pause = {0, 50000};
        (void)nanosleep(&pause, NULL);
    }
#endif
}

/* Waits until the other threads have left the slot. The caller has entered it and
 * ended its handle, so no new thread comes. */
static void aic_rt_slot_wait_alone(void* slot) {
    unsigned attempt = 0;
    while (aic_rt_slot_is_shared(slot)) {
        aic_rt_slot_lock_wait(attempt++);
    }
}

/* The part of `aic_rt_slot_lock` for a slot that another thread has locked, or
 * that is not open for this handle. Another thread can open the slot at this
 * moment, so a slot that is not open for this handle is left as it is. */
static AIC_RT_NOINLINE void* aic_rt_slot_lock_slow(AicSlotHeader* slot, int64_t handle) {
    unsigned attempt = 0;
    for (;;) {
        uint64_t state = atomic_load_explicit(&slot->state, memory_order_relaxed);
        if (!aic_rt_slot_is_open(state, handle)) {
            return NULL;
        }
        if ((state & AIC_RT_SLOT_USERS) == 0 &&
            atomic_compare_exchange_weak_explicit(
                &slot->state,
                &state,
                state + 1,
                memory_order_acquire,
                memory_order_relaxed
            )) {
            return slot;
        }
        aic_rt_slot_lock_wait(attempt++);
    }
}

/* Starts to work with the object as the only thread. NULL when the handle is
 * closed. Not recursive. The user count in `state` is the lock: the only state
 * that lets a thread in is the one of an open slot with this use and no user, so
 * one compare-exchange checks the handle and takes the lock. */
static AIC_RT_INLINE void* aic_rt_slot_lock(AicSlotTable* table, int64_t handle) {
    AicSlotHeader* slot = aic_rt_slot_header(table, handle);
    if (slot == NULL) {
        return NULL;
    }
    uint64_t open = ((uint64_t)handle & ~UINT64_C(0xffffffff)) | AIC_RT_SLOT_LIVE;
    if (atomic_compare_exchange_strong_explicit(
            &slot->state,
            &open,
            open + 1,
            memory_order_acquire,
            memory_order_relaxed
        )) {
        return slot;
    }
    return aic_rt_slot_lock_slow(slot, handle);
}

/* Closes the object of a slot that this thread has locked, and unlocks it. The
 * contents are released already. `spares` is NULL for a table that every thread
 * uses directly. */
static void aic_rt_slot_close_locked(
    AicSlotTable* table,
    AicSlotSpares* spares,
    void* slot,
    int64_t handle
) {
    AicSlotHeader* header = (AicSlotHeader*)slot;
    uint64_t use = (((uint64_t)handle >> 32) + 1) & table->use_mask;
    atomic_store_explicit(&header->state, use << 32, memory_order_release);
    if (spares == NULL) {
        aic_rt_slot_push(table, slot);
    } else {
        aic_rt_slot_push_spare(table, spares, header);
    }
}

static void aic_rt_slot_unlock(void* slot) {
    AicSlotHeader* header = (AicSlotHeader*)slot;
    /* Only the holder of the lock changes the state. */
    uint64_t state = atomic_load_explicit(&header->state, memory_order_relaxed);
    atomic_store_explicit(&header->state, state - 1, memory_order_release);
}

/* Whether a slot with the index of `handle` was in use before. A handle of it
 * that is not open names an object that is gone. */
static int aic_rt_slot_was_used(AicSlotTable* table, int64_t handle) {
    return aic_rt_handle_index(
               handle,
               atomic_load_explicit(&table->len, memory_order_acquire)
           ) >= 0;
}

/* The slot of an open handle that stays open while the caller works with it: its
 * table never closes a slot, or the caller has an owner of the object. */
static void* aic_rt_slot_get(AicSlotTable* table, int64_t handle) {
    AicSlotHeader* slot = aic_rt_slot_header(table, handle);
    if (slot == NULL ||
        !aic_rt_slot_is_open(atomic_load_explicit(&slot->state, memory_order_acquire), handle)) {
        return NULL;
    }
    return slot;
}

/* Runs `leave(&variable)` at each way out of the scope of the variable. */
#define AIC_RT_ON_EXIT(leave) __attribute__((cleanup(leave)))

/* For loops over a table: the handle that is open in the slot with this index,
 * or 0. It can close at any time, so the caller enters or locks it. */
static int64_t aic_rt_slot_handle_at(AicSlotTable* table, int64_t index) {
    AicSlotHeader* slot = (AicSlotHeader*)aic_rt_slot_at(table, index);
    uint64_t state = atomic_load_explicit(&slot->state, memory_order_acquire);
    if ((state & AIC_RT_SLOT_LIVE) == 0) {
        return 0;
    }
    return aic_rt_handle_make(index, (uint32_t)(state >> 32));
}

static int64_t aic_rt_slot_table_len(AicSlotTable* table) {
    return atomic_load_explicit(&table->len, memory_order_acquire);
}

#ifdef AIC_RT_CHECK_LEAKS
static size_t aic_rt_slot_open_count(AicSlotTable* table) {
    size_t count = 0;
    int64_t len = aic_rt_slot_table_len(table);
    for (int64_t i = 0; i < len; ++i) {
        count += aic_rt_slot_handle_at(table, i) != 0;
    }
    return count;
}
#endif

/* How generated code describes the elements of a heap block. */
typedef struct AicRtElemOps AicRtElemOps;

/* The kinds of keys that the runtime compares itself. */
enum {
    AIC_RT_MAP_KEY_OTHER = 0,
    AIC_RT_MAP_KEY_INT = 1,
    AIC_RT_MAP_KEY_UINT = 2,
    AIC_RT_MAP_KEY_TEXT = 3,
};

/* What `aic_rt_map_items` returns. */
enum {
    AIC_RT_MAP_KEYS = 0,
    AIC_RT_MAP_VALUES = 1,
    AIC_RT_MAP_ENTRIES = 2,
};

/* A `Map[K, V]`, see "Maps" in part02.c. Generated code has a constant with this
 * layout for each type (`map_type_operand`). */
typedef struct {
    int64_t id; /* the same for each constant of one type */
    int64_t key_kind;
    int64_t key_size;
    int64_t value_offset;
    int64_t value_size;
    int64_t entry_size;
    const AicRtElemOps* key_ops; /* NULL for plain data */
    const AicRtElemOps* value_ops;
    int64_t (*eq)(const void* left, const void* right);
    int64_t (*cmp)(const void* left, const void* right); /* NULL without `Ord` */
} AicRtMapType;

typedef struct {
    AicSlotHeader header;
    atomic_int shared;
    int index_shift;
    const AicRtMapType* type;
    unsigned char* entries;
    uint64_t* hashes;
    void* index; /* entry number plus 1, or 0; NULL for a small map */
    size_t index_mask;
    size_t len;  /* entries without the removed ones */
    size_t used; /* entries with the removed ones */
    size_t cap;
    uint64_t changes; /* grows when an entry comes, moves or goes, see AicMapPlace */
    /* How many maps use the storage, or NULL for one, see "Maps with one storage". */
    atomic_size_t* users;
} AicMapSlot;

typedef struct {
    AicSlotHeader header;
    int growable;
    unsigned char* data;
    size_t len;
    size_t cap;
    size_t max_cap;
    size_t pos;
} AicBufferSlot;

typedef struct {
    const char* key_ptr;
    int64_t key_len;
    int64_t key_cap;
    const char* value_ptr;
    int64_t value_len;
    int64_t value_cap;
} AicMapEntryString;

typedef struct {
    AicString key;
    AicString value;
} AicEnvEntry;

static AicSlotTable aic_rt_maps = AIC_RT_SLOT_TABLE_INIT(AicMapSlot);
static AicSlotTable aic_rt_buffers = AIC_RT_SLOT_TABLE_INIT(AicBufferSlot);
static _Thread_local AicSlotSpares aic_rt_map_spares;
static _Thread_local AicSlotSpares aic_rt_buffer_spares;

/* A part of `aic_rt_conc_slots_thread_ends`. */
static void aic_rt_slots_thread_ends(void) {
    aic_rt_slot_give_back(&aic_rt_maps, &aic_rt_map_spares);
    aic_rt_slot_give_back(&aic_rt_buffers, &aic_rt_buffer_spares);
}

static int aic_rt_argc = 0;
static char** aic_rt_argv = NULL;
#ifndef _WIN32
static pthread_mutex_t aic_rt_signal_lock = PTHREAD_MUTEX_INITIALIZER;
static sigset_t aic_rt_signal_mask;
static int aic_rt_signal_mask_initialized = 0;
static int aic_rt_signal_registered = 0;
#endif

/*
 * The environment of the process.
 *
 * `setenv` can move or change the text that `getenv` returned to another
 * thread. The runtime therefore changes and reads the environment only under
 * this lock, and a reader copies the text before it releases the lock. The lock
 * is also held for each `fork`, so that a child gets a complete environment.
 */
static pthread_mutex_t aic_rt_env_lock = PTHREAD_MUTEX_INITIALIZER;

/* Copies the start of the variable to `out` and returns its full length. A
 * variable that is not set has the length 0, like an empty one. */
static size_t aic_rt_env_read(const char* name, char* out, size_t size) {
    size_t len = 0;
    (void)pthread_mutex_lock(&aic_rt_env_lock);
    const char* value = getenv(name);
    if (value != NULL) {
        len = strlen(value);
        size_t copied = len < size ? len : size - 1;
        memcpy(out, value, copied);
        out[copied] = '\0';
    }
    (void)pthread_mutex_unlock(&aic_rt_env_lock);
    if (len == 0) {
        out[0] = '\0';
    }
    return len;
}

/* A copy of the variable for `aic_rt_sys_free`, or NULL when it is not set. */
static char* aic_rt_env_copy(const char* name) {
    char* copy = NULL;
    (void)pthread_mutex_lock(&aic_rt_env_lock);
    const char* value = getenv(name);
    if (value != NULL) {
        size_t bytes = strlen(value) + 1;
        copy = (char*)aic_rt_sys_malloc(bytes);
        memcpy(copy, value, bytes);
    }
    (void)pthread_mutex_unlock(&aic_rt_env_lock);
    return copy;
}

/* The same as `aic_rt_env_copy`, with `fallback` for a variable that is not
 * set or is empty. */
static char* aic_rt_env_copy_or(const char* name, const char* fallback) {
    char* copy = aic_rt_env_copy(name);
    if (copy != NULL && copy[0] != '\0') {
        return copy;
    }
    aic_rt_sys_free(copy);
    size_t bytes = strlen(fallback) + 1;
    copy = (char*)aic_rt_sys_malloc(bytes);
    memcpy(copy, fallback, bytes);
    return copy;
}

/* Several calls on one stream that belong together, such as the parts of a
 * line, hold its lock. The C library takes the same lock for each call. */
static void aic_rt_file_lock(FILE* file) {
#ifdef _WIN32
    _lock_file(file);
#else
    flockfile(file);
#endif
}

static void aic_rt_file_unlock(FILE* file) {
#ifdef _WIN32
    _unlock_file(file);
#else
    funlockfile(file);
#endif
}

/* The next character for a caller that holds the lock. `fgetc` takes the lock for each one. */
static int aic_rt_file_next(FILE* file) {
#ifdef _WIN32
    return _fgetc_nolock(file);
#else
    return getc_unlocked(file);
#endif
}

/* The allocator for blocks of a few hundred bytes is in small_blocks.c. In builds that
 * check something and on other systems, the allocator of the system has all blocks, and
 * also without AIC_RT_SMALL_BLOCKS, as for `--system-allocator`. */
#if !defined(AIC_RT_HAS_SMALL_BLOCKS) && (defined(__APPLE__) || defined(__linux__)) && \
    !defined(AIC_RT_CHECK_LEAKS) && !defined(AIC_RT_HAS_SANITIZER) && \
    defined(AIC_RT_SMALL_BLOCKS)
#define AIC_RT_HAS_SMALL_BLOCKS 1
#endif

#ifdef AIC_RT_HAS_SMALL_BLOCKS
/* The largest small block, together with its header. */
#define AIC_RT_SMALL_BYTES ((size_t)512)
/* As `malloc`, `calloc`, `realloc` and `free`. The first three return NULL without memory. */
static void* aic_rt_small_alloc(size_t bytes);
static void* aic_rt_small_calloc(size_t bytes);
static void* aic_rt_small_realloc(void* block, size_t bytes);
static void aic_rt_small_free(void* block);
#else
#define aic_rt_small_alloc(bytes) aic_rt_sys_try_malloc(bytes)
#define aic_rt_small_calloc(bytes) aic_rt_sys_try_calloc(1, (bytes))
#define aic_rt_small_realloc(block, bytes) aic_rt_sys_try_realloc((block), (bytes))
#define aic_rt_small_free(block) aic_rt_sys_free(block)
#endif

/*
 * Counted heap blocks.
 *
 * Every block the runtime or generated code allocates has an AicRtBlock header
 * right before the pointer that is handed out. `count` says who can see it:
 *   - 1 and more: that many references, all on one thread. Changing the count
 *     needs no atomic operation.
 *   - AIC_RT_COUNT_STATIC (-1): static data (string literals), which is never
 *     counted and never freed.
 *   - below -1: a block that several threads can see (see "Values that leave
 *     their thread"). It has `count - AIC_RT_COUNT_SHARED` references, and the
 *     count changes with atomic operations only.
 * A block changes from the first to the third kind while one thread has it. It
 * changes back when its last owner wants to write (see aic_rt_own). Another
 * thread can change a shared count at any time, so every read of a count is atomic
 * (relaxed), here and in generated code.
 *
 * The second word depends on what the block holds:
 *   - a Vec buffer keeps `committed`, the number of initialized element slots, with
 *     some marks (see "Vec value semantics");
 *   - a type-erased block (closure environment, `dyn` data, boxed frame) keeps
 *     `ops`, the routines for its contents;
 *   - strings and byte buffers do not use it.
 *
 * With AIC_RT_CHECK_LEAKS a tracking record precedes the header. It links the
 * live blocks for the leak report, and it detects double releases and uses of
 * freed blocks: freed blocks are filled with a pattern and stay in a
 * quarantine for a while before their memory is reused.
 */
typedef struct {
    /* NULL for contents without counted blocks and handles, as are `share`
     * and `hand_over`. */
    void (*release)(void* contents);
    /* Writes a second owner of the contents of `src` to `dst`. */
    void (*share)(void* dst, void* src);
    /* See aic_rt_string_hand_over. */
    void (*hand_over)(void* contents, int64_t mode);
    int64_t size;    /* the bytes of the contents */
    int64_t ordered; /* see AicRtElemOps */
    int64_t parts;   /* see AicRtElemOps */
} AicRtBoxOps;

typedef struct {
    int64_t count;
    union {
        int64_t committed;
        const AicRtBoxOps* ops;
    } meta;
} AicRtBlock;

#define AIC_RT_BLOCK_HEADER ((size_t)sizeof(AicRtBlock))
#define AIC_RT_COUNT_STATIC ((int64_t)-1)
#define AIC_RT_COUNT_SHARED INT64_MIN

static AicRtBlock* aic_rt_block_of(const void* ptr) {
    return (AicRtBlock*)(void*)((unsigned char*)(uintptr_t)ptr - AIC_RT_BLOCK_HEADER);
}

static int64_t aic_rt_block_count(const AicRtBlock* block) {
    return __atomic_load_n(&block->count, __ATOMIC_RELAXED);
}

/* The number of references to a block that is not static. */
static int64_t aic_rt_block_references(const AicRtBlock* block) {
    int64_t count = aic_rt_block_count(block);
    return count < 0 ? count - AIC_RT_COUNT_SHARED : count;
}

#ifdef AIC_RT_CHECK_LEAKS
#define AIC_RT_TRACK_LIVE 0xA1C0B10CA11C0DE5ULL
#define AIC_RT_TRACK_FREED 0xDEADB10CDEADB10CULL
#define AIC_RT_TRACK_POISON 0xDD
#define AIC_RT_QUARANTINE_SLOTS 8192u
#define AIC_RT_QUARANTINE_BYTES ((size_t)32 * 1024 * 1024)

typedef struct AicRtTrack {
    uint64_t magic;
    struct AicRtTrack* prev;
    struct AicRtTrack* next;
    size_t bytes;
    const char* site;
    int64_t line;
    uint64_t sequence;
    uint64_t reserved;
} AicRtTrack;

#define AIC_RT_TRACK_PREFIX ((size_t)sizeof(AicRtTrack) + AIC_RT_BLOCK_HEADER)

static AicRtTrack* aic_rt_leak_head = NULL;
static uint64_t aic_rt_leak_sequence = 0;
static size_t aic_rt_leak_live_bytes = 0;
static size_t aic_rt_leak_peak_bytes = 0;
static int aic_rt_leak_report_registered = 0;
static atomic_int aic_rt_leak_report_disabled = 0;
static AicRtTrack* aic_rt_quarantine[AIC_RT_QUARANTINE_SLOTS];
static size_t aic_rt_quarantine_next = 0;
static size_t aic_rt_quarantine_oldest = 0;
static size_t aic_rt_quarantine_len = 0;
static size_t aic_rt_quarantine_bytes = 0;

/* Guards the list of live blocks, the counters and the quarantine. It is the
 * innermost lock of the runtime: nothing is locked while it is held. */
static pthread_mutex_t aic_rt_leak_lock = PTHREAD_MUTEX_INITIALIZER;

static void aic_rt_leak_lock_acquire(void) {
    (void)pthread_mutex_lock(&aic_rt_leak_lock);
}

static void aic_rt_leak_lock_release(void) {
    (void)pthread_mutex_unlock(&aic_rt_leak_lock);
}

static void aic_rt_leak_json_write_string(const char* value) {
    const unsigned char* cursor =
        (const unsigned char*)(value == NULL ? "unknown" : value);
    fputc('"', stderr);
    while (*cursor != '\0') {
        unsigned char ch = *cursor;
        if (ch == '"') {
            fputs("\\\"", stderr);
        } else if (ch == '\\') {
            fputs("\\\\", stderr);
        } else if (ch == '\n') {
            fputs("\\n", stderr);
        } else if (ch == '\r') {
            fputs("\\r", stderr);
        } else if (ch == '\t') {
            fputs("\\t", stderr);
        } else if (ch < 0x20) {
            fprintf(stderr, "\\u%04x", (unsigned int)ch);
        } else {
            fputc((int)ch, stderr);
        }
        cursor += 1;
    }
    fputc('"', stderr);
}

static AicRtTrack* aic_rt_track_of(const void* ptr) {
    return (AicRtTrack*)(void*)((unsigned char*)(uintptr_t)ptr - AIC_RT_TRACK_PREFIX);
}

static unsigned char* aic_rt_track_payload(AicRtTrack* track) {
    return (unsigned char*)track + AIC_RT_TRACK_PREFIX;
}

/* Reports a memory error in generated or runtime code and ends the process. */
static void aic_rt_track_fail(const char* kind, const char* operation, const AicRtTrack* track) {
    fflush(stdout);
    fputs("{\"code\":\"memory_error_detected\",\"kind\":", stderr);
    aic_rt_leak_json_write_string(kind);
    fputs(",\"operation\":", stderr);
    aic_rt_leak_json_write_string(operation);
    if (track != NULL) {
        fputs(",\"allocation\":{\"site\":", stderr);
        aic_rt_leak_json_write_string(track->site);
        fprintf(stderr, ",\"line\":%" PRId64 ",\"bytes\":%zu}", track->line, track->bytes);
    }
    fputs("}\n", stderr);
    fflush(stderr);
#ifdef AIC_RT_MEMORY_ERROR_ABORT
    abort();
#else
    _Exit(1);
#endif
}

static AicRtTrack* aic_rt_track_expect_live(const void* ptr, const char* operation) {
    AicRtTrack* track = aic_rt_track_of(ptr);
    if (track->magic == AIC_RT_TRACK_LIVE) {
        return track;
    }
    if (track->magic == AIC_RT_TRACK_FREED) {
        aic_rt_track_fail("use_after_free", operation, track);
    }
    aic_rt_track_fail("unknown_pointer", operation, NULL);
    return NULL;
}

static void aic_rt_leak_report_if_needed(void);

static void aic_rt_leak_register_atexit(void) {
    if (aic_rt_leak_report_registered) {
        return;
    }
    if (atexit(aic_rt_leak_report_if_needed) == 0) {
        aic_rt_leak_report_registered = 1;
    }
}

static void* aic_rt_track_try_alloc(size_t bytes, const char* site, int line) {
    size_t payload = bytes == 0 ? 1 : bytes;
    if (payload > SIZE_MAX - AIC_RT_TRACK_PREFIX) {
        return NULL;
    }
    AicRtTrack* track = (AicRtTrack*)aic_rt_sys_try_malloc(AIC_RT_TRACK_PREFIX + payload);
    if (track == NULL) {
        return NULL;
    }
    track->magic = AIC_RT_TRACK_LIVE;
    track->prev = NULL;
    track->bytes = bytes;
    track->site = site;
    track->line = line;
    track->reserved = 0;
    unsigned char* ptr = aic_rt_track_payload(track);
    AicRtBlock* block = aic_rt_block_of(ptr);
    block->count = 1;
    block->meta.committed = 0;
    memset(ptr, 0xCD, payload);

    aic_rt_leak_lock_acquire();
    track->sequence = ++aic_rt_leak_sequence;
    track->next = aic_rt_leak_head;
    if (aic_rt_leak_head != NULL) {
        aic_rt_leak_head->prev = track;
    }
    aic_rt_leak_head = track;
    aic_rt_leak_live_bytes += bytes;
    if (aic_rt_leak_live_bytes > aic_rt_leak_peak_bytes) {
        aic_rt_leak_peak_bytes = aic_rt_leak_live_bytes;
    }
    aic_rt_leak_lock_release();
    return ptr;
}

static void* aic_rt_track_alloc(size_t bytes, const char* site, int line) {
    void* ptr = aic_rt_track_try_alloc(bytes, site, line);
    if (ptr == NULL) {
        aic_rt_out_of_memory(1, bytes);
    }
    return ptr;
}

static void* aic_rt_track_calloc(size_t count, size_t bytes, const char* site, int line) {
    if (count != 0 && bytes > SIZE_MAX / count) {
        aic_rt_out_of_memory(count, bytes);
    }
    size_t total = count * bytes;
    void* ptr = aic_rt_track_alloc(total, site, line);
    memset(ptr, 0, total == 0 ? 1 : total);
    return ptr;
}

static void aic_rt_quarantine_evict_locked(void) {
    AicRtTrack* track = aic_rt_quarantine[aic_rt_quarantine_oldest];
    aic_rt_quarantine[aic_rt_quarantine_oldest] = NULL;
    aic_rt_quarantine_oldest = (aic_rt_quarantine_oldest + 1) % AIC_RT_QUARANTINE_SLOTS;
    aic_rt_quarantine_len -= 1;
    aic_rt_quarantine_bytes -= track->bytes;
    const unsigned char* payload = aic_rt_track_payload(track);
    for (size_t i = 0; i < track->bytes; ++i) {
        if (payload[i] != AIC_RT_TRACK_POISON) {
            aic_rt_track_fail("write_after_free", "quarantine", track);
        }
    }
    aic_rt_sys_free(track);
}

static void aic_rt_track_free(void* ptr) {
    if (ptr == NULL) {
        return;
    }
    AicRtTrack* track = aic_rt_track_of(ptr);
    if (track->magic == AIC_RT_TRACK_FREED) {
        aic_rt_track_fail("double_free", "free", track);
    }
    (void)aic_rt_track_expect_live(ptr, "free");

    aic_rt_leak_lock_acquire();
    if (track->prev != NULL) {
        track->prev->next = track->next;
    } else {
        aic_rt_leak_head = track->next;
    }
    if (track->next != NULL) {
        track->next->prev = track->prev;
    }
    aic_rt_leak_live_bytes -= track->bytes;
    track->magic = AIC_RT_TRACK_FREED;
    track->prev = NULL;
    track->next = NULL;
    memset(ptr, AIC_RT_TRACK_POISON, track->bytes == 0 ? 1 : track->bytes);
    if (aic_rt_quarantine_len == AIC_RT_QUARANTINE_SLOTS) {
        aic_rt_quarantine_evict_locked();
    }
    aic_rt_quarantine[aic_rt_quarantine_next] = track;
    aic_rt_quarantine_next = (aic_rt_quarantine_next + 1) % AIC_RT_QUARANTINE_SLOTS;
    aic_rt_quarantine_len += 1;
    aic_rt_quarantine_bytes += track->bytes;
    while (aic_rt_quarantine_bytes > AIC_RT_QUARANTINE_BYTES && aic_rt_quarantine_len > 1) {
        aic_rt_quarantine_evict_locked();
    }
    aic_rt_leak_lock_release();
}

static void* aic_rt_track_realloc(void* ptr, size_t bytes, const char* site, int line) {
    if (ptr == NULL) {
        return aic_rt_track_alloc(bytes, site, line);
    }
    if (bytes == 0) {
        aic_rt_track_free(ptr);
        return NULL;
    }
    AicRtTrack* track = aic_rt_track_expect_live(ptr, "realloc");
    void* grown = aic_rt_track_alloc(bytes, site, line);
    memcpy(grown, ptr, track->bytes < bytes ? track->bytes : bytes);
    *aic_rt_block_of(grown) = *aic_rt_block_of(ptr);
    aic_rt_track_free(ptr);
    return grown;
}

static int aic_rt_leak_env_flag(const char* name) {
    char value[8];
    return aic_rt_env_read(name, value, sizeof(value)) != 0 && strcmp(value, "0") != 0;
}

/* AIC_LEAK_TRACE=1 lists every live block: where it was allocated, its size
 * and reference count, and the start of its contents. */
static void aic_rt_leak_trace(const AicRtTrack* track) {
    const unsigned char* payload = (const unsigned char*)track + AIC_RT_TRACK_PREFIX;
    fputs("leak: ", stderr);
    fprintf(
        stderr,
        "%s:%" PRId64 " bytes=%zu count=%" PRId64 " sequence=%" PRIu64 " \"",
        track->site == NULL ? "unknown" : track->site,
        track->line,
        track->bytes,
        aic_rt_block_references(aic_rt_block_of(payload)),
        track->sequence
    );
    for (size_t i = 0; i < track->bytes && i < 48; ++i) {
        fputc(payload[i] >= 0x20 && payload[i] < 0x7f ? (int)payload[i] : '.', stderr);
    }
    fputs("\"\n", stderr);
}

static void aic_rt_release_process_values(void);
static int aic_rt_report_open_handles(void);

static void aic_rt_leak_report_if_needed(void) {
    if (aic_rt_leak_report_disabled) {
        return;
    }
    aic_rt_release_process_values();
    size_t leak_count = 0;
    size_t leak_bytes = 0;
    const char* first_site = "unknown";
    int64_t first_line = 0;
    uint64_t first_sequence = UINT64_MAX;
    int trace = aic_rt_leak_env_flag("AIC_LEAK_TRACE");
    int stats = aic_rt_leak_env_flag("AIC_LEAK_STATS");

    aic_rt_leak_lock_acquire();
    for (AicRtTrack* track = aic_rt_leak_head; track != NULL; track = track->next) {
        leak_count += 1;
        leak_bytes += track->bytes;
        if (track->sequence < first_sequence) {
            first_sequence = track->sequence;
            first_site = track->site == NULL ? "unknown" : track->site;
            first_line = track->line;
        }
        if (trace) {
            aic_rt_leak_trace(track);
        }
    }
    /* AIC_LEAK_STATS=1 reports how much memory the program used: a workload in
     * constant memory has the same peak for any number of iterations. */
    if (stats) {
        fprintf(
            stderr,
            "{\"code\":\"memory_usage\",\"allocations\":%" PRIu64 ",\"peak_bytes\":%zu}\n",
            aic_rt_leak_sequence,
            aic_rt_leak_peak_bytes
        );
    }
    aic_rt_leak_lock_release();

    int open_handles = aic_rt_report_open_handles();
    if (leak_count == 0) {
        if (open_handles) {
            fflush(stderr);
            fflush(stdout);
            _Exit(1);
        }
        return;
    }

    fputs("{\"code\":\"memory_leak_detected\",\"count\":", stderr);
    fprintf(stderr, "%zu", leak_count);
    fputs(",\"bytes\":", stderr);
    fprintf(stderr, "%zu", leak_bytes);
    fputs(",\"first_allocation\":{\"site\":", stderr);
    aic_rt_leak_json_write_string(first_site);
    fputs(",\"line\":", stderr);
    fprintf(stderr, "%" PRId64, first_line);
    fputs("}}\n", stderr);
    fflush(stderr);
    fflush(stdout);
    _Exit(1);
}
#else
static AIC_RT_INLINE void* aic_rt_block_try_alloc(size_t bytes) {
    if (bytes > SIZE_MAX - AIC_RT_BLOCK_HEADER) {
        return NULL;
    }
    AicRtBlock* block = (AicRtBlock*)aic_rt_small_alloc(AIC_RT_BLOCK_HEADER + bytes);
    if (block == NULL) {
        return NULL;
    }
    block->count = 1;
    block->meta.committed = 0;
    aic_rt_count_allocate(bytes);
    return block + 1;
}

static AIC_RT_INLINE void* aic_rt_block_alloc(size_t bytes) {
    void* ptr = aic_rt_block_try_alloc(bytes);
    if (ptr == NULL) {
        aic_rt_out_of_memory(1, bytes);
    }
    return ptr;
}

static void* aic_rt_block_calloc(size_t count, size_t bytes) {
    AicRtBlock* block = NULL;
    if (count == 0 || bytes <= (SIZE_MAX - AIC_RT_BLOCK_HEADER) / count) {
        block = (AicRtBlock*)aic_rt_small_calloc(AIC_RT_BLOCK_HEADER + count * bytes);
    }
    if (block == NULL) {
        aic_rt_out_of_memory(count, bytes);
    }
    block->count = 1;
    aic_rt_count_allocate(count * bytes);
    return block + 1;
}

static void aic_rt_block_free(void* ptr) {
    if (ptr != NULL) {
        aic_rt_count(AIC_RT_OP_FREE, 1);
        aic_rt_small_free(aic_rt_block_of(ptr));
    }
}

static void* aic_rt_block_realloc(void* ptr, size_t bytes) {
    if (ptr == NULL) {
        return aic_rt_block_alloc(bytes);
    }
    AicRtBlock* grown = NULL;
    if (bytes <= SIZE_MAX - AIC_RT_BLOCK_HEADER) {
        grown = (AicRtBlock*)aic_rt_small_realloc(
            aic_rt_block_of(ptr),
            AIC_RT_BLOCK_HEADER + bytes
        );
    }
    if (grown == NULL) {
        aic_rt_out_of_memory(1, bytes);
    }
    aic_rt_count(AIC_RT_OP_REALLOCATE, 1);
    aic_rt_count(AIC_RT_OP_REALLOCATE_BYTES, bytes);
    aic_rt_count(AIC_RT_OP_FREE, 1);
    return grown + 1;
}
#endif

/* Values are still live when the program ends early (an explicit exit or a
 * panic), so a leak report would only list the values in use. */
static void aic_rt_leak_report_disable(void) {
#ifdef AIC_RT_CHECK_LEAKS
    aic_rt_leak_report_disabled = 1;
#endif
}

void* aic_rt_heap_alloc(int64_t size) {
    size_t alloc_size = size <= 0 ? 1u : (size_t)size;
#ifdef AIC_RT_CHECK_LEAKS
    return aic_rt_track_alloc(alloc_size, "generated-llvm", 0);
#else
    return aic_rt_block_alloc(alloc_size);
#endif
}

void aic_rt_heap_free(void* ptr) {
#ifdef AIC_RT_CHECK_LEAKS
    aic_rt_track_free(ptr);
#else
    aic_rt_block_free(ptr);
#endif
}

#ifdef AIC_RT_CHECK_LEAKS
#define malloc(size) aic_rt_track_alloc((size), __FILE__, __LINE__)
#define aic_rt_try_malloc(size) aic_rt_track_try_alloc((size), __FILE__, __LINE__)
#define calloc(count, size) aic_rt_track_calloc((count), (size), __FILE__, __LINE__)
#define realloc(ptr, size) aic_rt_track_realloc((ptr), (size), __FILE__, __LINE__)
#define free(ptr) aic_rt_track_free((ptr))
#else
#define malloc(size) aic_rt_block_alloc((size))
#define aic_rt_try_malloc(size) aic_rt_block_try_alloc((size))
#define calloc(count, size) aic_rt_block_calloc((count), (size))
#define realloc(ptr, size) aic_rt_block_realloc((ptr), (size))
#define free(ptr) aic_rt_block_free((ptr))
#endif

#ifdef AIC_RT_COUNT_MEMORY
/* Whether `size` is a constant expression. The answer does not depend on what the
 * optimizer knows. */
#define AIC_RT_IS_CONSTANT(size) \
    (sizeof(int) == sizeof(*(8 ? (void*)((intptr_t)(size) * 0) : (int*)8)))

/* A copy of a constant size writes a number or a value, see aic_rt_copy_value. */
#undef memcpy
#define memcpy(out, in, size) \
    (aic_rt_count_copy(AIC_RT_IS_CONSTANT(size) ? 0 : (size_t)(size)), \
     memcpy((out), (in), (size)))
#endif

/*
 * Retain and release.
 *
 * Releasing the last reference to a block releases what it holds and then
 * frees it. What it holds can go on without end: a list has its rest in a
 * `Box`, a closure can hold a closure, a `Map` its own type. So only
 * AIC_RT_RELEASE_DEPTH releases run inside each other. The work that goes
 * deeper waits in a list, and the outermost release does it.
 *
 * The program can see the order of some of the work: `drop` methods run and
 * resources close. That order is the one of a release that calls itself. For
 * this, as soon as a release puts something into the list, all later work of
 * the same release that the program can see goes there as well
 * (aic_rt_release_is_deferring). The outermost release does the work of the
 * list from the first item on, and what an item adds comes before the rest.
 */
struct AicRtElemOps {
    void (*retain)(void* slot);
    void (*release)(void* slot);
    void (*share)(void* dst, void* src);
    void (*hand_over)(void* slot, int64_t mode);
    void (*hold)(void* slot); /* before a slot gets the element, may be NULL */
    int64_t ordered; /* the program can see when a slot is released */
    int64_t parts;   /* what a slot can hold: the sum of the two values below */
};

/* A map, also behind blocks. A function value and a `dyn` value can hold one. */
#define AIC_RT_PART_MAP 1
/* A drop flag in the slot itself. `share` can change it. */
#define AIC_RT_PART_DROP_FLAG 2

/* A value of `ordered`: a removed element does not wait for the end of the
 * buffer, because it keeps a channel or a lock open. */
#define AIC_RT_ELEM_LEAVES 2

/* Marks in the upper bits of `committed`, see "Vec value semantics". HELD: a heap
 * block may refer to the buffer. GIVEN: 0, or one more than the number of the last
 * slots that no walk has seen. */
#define AIC_RT_VEC_HELD ((int64_t)1 << 62)
#define AIC_RT_VEC_GIVEN_ONE ((int64_t)1 << 41)
#define AIC_RT_VEC_GIVEN_MAX ((int64_t)0xFFFFF)
#define AIC_RT_VEC_GIVEN (AIC_RT_VEC_GIVEN_MAX * AIC_RT_VEC_GIVEN_ONE)

static int64_t aic_rt_vec_committed(const AicRtBlock* block) {
    return block->meta.committed & ~(AIC_RT_VEC_HELD | AIC_RT_VEC_GIVEN);
}

/* The slots that changed in the buffers with a GIVEN mark that this thread has. */
#define AIC_RT_VEC_CHANGES 16
static _Thread_local struct {
    size_t len;
    struct {
        const AicRtBlock* block;
        int64_t slot;
    } items[AIC_RT_VEC_CHANGES];
} aic_rt_vec_changes;

/* Takes the changed slots of the buffer out of the list, and writes them to
 * `slots` unless that is NULL. Returns how many there are. */
static size_t aic_rt_vec_take_changes(const AicRtBlock* block, int64_t* slots) {
    size_t found = 0;
    for (size_t i = 0; i < aic_rt_vec_changes.len; ++i) {
        if (aic_rt_vec_changes.items[i].block != block) {
            aic_rt_vec_changes.items[i - found] = aic_rt_vec_changes.items[i];
            continue;
        }
        if (slots != NULL) {
            slots[found] = aic_rt_vec_changes.items[i].slot;
        }
        found += 1;
    }
    aic_rt_vec_changes.len -= found;
    return found;
}

/* The next walk goes through all elements again. */
static void aic_rt_vec_forget_given(AicRtBlock* block) {
    if ((block->meta.committed & AIC_RT_VEC_GIVEN) != 0) {
        block->meta.committed &= ~AIC_RT_VEC_GIVEN;
        (void)aic_rt_vec_take_changes(block, NULL);
    }
}

/* The first of the last slots that no walk has seen. */
static int64_t aic_rt_vec_first_new(const AicRtBlock* block) {
    int64_t given = (block->meta.committed & AIC_RT_VEC_GIVEN) / AIC_RT_VEC_GIVEN_ONE;
    int64_t committed = aic_rt_vec_committed(block);
    return given == 0 || given - 1 > committed ? 0 : committed - (given - 1);
}

/* The only owner of the buffer is about to change this slot. */
static void aic_rt_vec_slot_changes(AicRtBlock* block, int64_t slot) {
    if ((block->meta.committed & AIC_RT_VEC_GIVEN) == 0 || slot >= aic_rt_vec_first_new(block)) {
        return;
    }
    for (size_t i = 0; i < aic_rt_vec_changes.len; ++i) {
        if (aic_rt_vec_changes.items[i].block == block &&
            aic_rt_vec_changes.items[i].slot == slot) {
            return;
        }
    }
    if (aic_rt_vec_changes.len == AIC_RT_VEC_CHANGES) {
        aic_rt_vec_forget_given(block);
        return;
    }
    aic_rt_vec_changes.items[aic_rt_vec_changes.len].block = block;
    aic_rt_vec_changes.items[aic_rt_vec_changes.len].slot = slot;
    aic_rt_vec_changes.len += 1;
}

/* `end` slots are initialized now: some at the end are new, or have gone. This
 * removes the mark HELD. */
static void aic_rt_vec_set_committed(AicRtBlock* block, int64_t end) {
    int64_t given = (block->meta.committed & AIC_RT_VEC_GIVEN) / AIC_RT_VEC_GIVEN_ONE;
    if (given != 0) {
        given += end - aic_rt_vec_committed(block);
        if (given > AIC_RT_VEC_GIVEN_MAX) {
            aic_rt_vec_forget_given(block);
            given = 0;
        } else if (given < 1) {
            given = 1;
        }
    }
    block->meta.committed = end | given * AIC_RT_VEC_GIVEN_ONE;
}

typedef void (*AicRtReleaseFn)(void);

typedef enum {
    AIC_RT_DROP_REFERENCE,   /* one reference to the block `ptr` */
    AIC_RT_RELEASE_CONTENTS, /* the block `ptr`, which has no reference left */
    AIC_RT_CLOSE_HANDLE,     /* `handle`, with `fn` */
    AIC_RT_DROP_FRAME        /* the frame `ptr` of a future, with `fn` */
} AicRtReleaseKind;

typedef struct {
    AicRtReleaseKind kind;
    void* ptr;
    int64_t handle;
    AicRtReleaseFn fn; /* for the block as a whole, a handle or a frame */
    const AicRtElemOps* elem_ops;
    size_t elem_size;
} AicRtReleaseWork;

#define AIC_RT_RELEASE_DEPTH 128

static _Thread_local struct {
    int64_t depth; /* the releases that run inside each other */
    size_t base;   /* the items before this one belong to a release around a `drop` */
    size_t mark;   /* the items from here on come from the work that runs now */
    AicRtReleaseWork* items;
    size_t len;
    size_t cap;
} aic_rt_releases;

static AicRtBlock* aic_rt_block_checked(const void* ptr, const char* operation) {
    AicRtBlock* block = aic_rt_block_of(ptr);
#ifdef AIC_RT_CHECK_LEAKS
    if (aic_rt_block_count(block) != AIC_RT_COUNT_STATIC) {
        (void)aic_rt_track_expect_live(ptr, operation);
    }
#else
    (void)operation;
#endif
    return block;
}

/* Ends one reference to a block that is not static. Returns whether it was the
 * last one. */
static int aic_rt_block_count_down(AicRtBlock* block, int64_t count) {
    if (count >= 0) {
        block->count = count - 1;
        aic_rt_count(AIC_RT_OP_RELEASE_LOCAL, 1);
        aic_rt_count(AIC_RT_OP_RELEASE_LAST, count <= 1);
        return count <= 1;
    }
    /* Whoever drops the last reference has seen what all others did. */
    int is_last =
        __atomic_sub_fetch(&block->count, 1, __ATOMIC_ACQ_REL) == AIC_RT_COUNT_SHARED;
    aic_rt_count(AIC_RT_OP_RELEASE_ATOMIC, 1);
    aic_rt_count(AIC_RT_OP_RELEASE_LAST, is_last);
    return is_last;
}

/* Elements whose release is not done yet. */
typedef struct {
    const AicRtElemOps* ops;
    size_t elem_size;
    unsigned char* next;
    int64_t count;
} AicRtElemsLeft;

/* A panic in a `drop` method ends this. The caller runs it again on its way out,
 * so the elements after that one are released too. */
static void aic_rt_elems_left_release(AicRtElemsLeft* left) {
    while (left->count > 0) {
        unsigned char* slot = left->next;
        left->next += left->elem_size;
        left->count -= 1;
        left->ops->release(slot);
    }
}

static void aic_rt_block_contents_free(void** ptr) {
    free(*ptr);
}

static void aic_rt_block_release_contents(const AicRtReleaseWork* work) {
    void* ptr AIC_RT_ON_EXIT(aic_rt_block_contents_free) = work->ptr;
    if (work->fn != NULL) {
        ((void (*)(void*))work->fn)(ptr);
    }
    if (work->elem_ops != NULL && work->elem_ops->release != NULL) {
        AicRtElemsLeft left AIC_RT_ON_EXIT(aic_rt_elems_left_release) = {
            work->elem_ops,
            work->elem_size,
            (unsigned char*)ptr,
            aic_rt_vec_committed(aic_rt_block_of(ptr))
        };
        aic_rt_elems_left_release(&left);
    }
}

static void aic_rt_release_handle_now(int64_t handle, AicRtReleaseFn close_fn);
static void aic_rt_release_frame_now(void* frame, AicRtReleaseFn drop_fn);

static void aic_rt_release_run(const AicRtReleaseWork* work) {
    switch (work->kind) {
    case AIC_RT_DROP_REFERENCE:
        if (aic_rt_block_count_down(
                aic_rt_block_of(work->ptr),
                aic_rt_block_count(aic_rt_block_of(work->ptr))
            )) {
            aic_rt_block_release_contents(work);
        }
        break;
    case AIC_RT_RELEASE_CONTENTS:
        aic_rt_block_release_contents(work);
        break;
    case AIC_RT_CLOSE_HANDLE:
        aic_rt_release_handle_now(work->handle, work->fn);
        break;
    case AIC_RT_DROP_FRAME:
        aic_rt_release_frame_now(work->ptr, work->fn);
        break;
    }
}

/* Whether the release that runs now has put work into the list, so that what
 * it does next has to wait as well. */
int64_t aic_rt_release_is_deferring(void) {
    return aic_rt_releases.len > aic_rt_releases.mark ? 1 : 0;
}

static void aic_rt_release_defer(const AicRtReleaseWork* work) {
    if (aic_rt_releases.len == aic_rt_releases.cap) {
        size_t next_cap = aic_rt_releases.cap == 0 ? 64 : aic_rt_releases.cap * 2;
        AicRtReleaseWork* grown = (AicRtReleaseWork*)aic_rt_sys_realloc(
            aic_rt_releases.items,
            next_cap * sizeof(AicRtReleaseWork)
        );
        aic_rt_releases.items = grown;
        aic_rt_releases.cap = next_cap;
    }
    aic_rt_releases.items[aic_rt_releases.len++] = *work;
}

/* Does the work in the list. The next item is the last one, so what an item
 * adds is turned around. */
static void aic_rt_release_drain(void) {
    for (;;) {
        AicRtReleaseWork* items = aic_rt_releases.items;
        size_t first = aic_rt_releases.mark;
        size_t end = aic_rt_releases.len;
        while (first + 1 < end) {
            end -= 1;
            AicRtReleaseWork item = items[first];
            items[first] = items[end];
            items[end] = item;
            first += 1;
        }
        if (aic_rt_releases.len == aic_rt_releases.base) {
            break;
        }
        aic_rt_releases.len -= 1;
        aic_rt_releases.mark = aic_rt_releases.len;
        AicRtReleaseWork next = items[aic_rt_releases.len];
        aic_rt_release_run(&next);
    }
    aic_rt_releases.mark = aic_rt_releases.base;
    if (aic_rt_releases.base == 0 && aic_rt_releases.items != NULL) {
        aic_rt_sys_free(aic_rt_releases.items);
        aic_rt_releases.items = NULL;
        aic_rt_releases.cap = 0;
    }
}

/* After a panic in a `drop` method, the rest of the work is still in the list. */
static void aic_rt_release_end(const int* has_panic) {
    if (*has_panic && aic_rt_releases.depth == 1) {
        aic_rt_release_drain();
    }
    aic_rt_releases.depth -= 1;
}

/* Does the work, now or after the work that has to come before. */
static void aic_rt_release_perform(const AicRtReleaseWork* work, int ordered) {
    int waits = aic_rt_releases.depth >= AIC_RT_RELEASE_DEPTH ||
        (ordered && aic_rt_releases.len > aic_rt_releases.mark);
    if (waits) {
        aic_rt_release_defer(work);
        return;
    }
    int has_panic AIC_RT_ON_EXIT(aic_rt_release_end) = 1;
    aic_rt_releases.depth += 1;
    aic_rt_release_run(work);
    if (aic_rt_releases.depth == 1) {
        aic_rt_release_drain();
    }
    has_panic = 0;
}

/* A `drop` method starts. What its body releases goes away before the body
 * continues. `saved` has three words. */
void aic_rt_release_suspend(int64_t* saved) {
    saved[0] = aic_rt_releases.depth;
    saved[1] = (int64_t)aic_rt_releases.base;
    saved[2] = (int64_t)aic_rt_releases.mark;
    aic_rt_releases.depth = 0;
    aic_rt_releases.base = aic_rt_releases.len;
    aic_rt_releases.mark = aic_rt_releases.len;
}

void aic_rt_release_resume(const int64_t* saved) {
    aic_rt_releases.depth = saved[0];
    aic_rt_releases.base = (size_t)saved[1];
    aic_rt_releases.mark = (size_t)saved[2];
}

/* Drops the reference to `ptr`. `fn` and `elem_ops` release what is in it. */
static void aic_rt_block_drop_reference(
    void* ptr,
    AicRtReleaseFn fn,
    const AicRtElemOps* elem_ops,
    size_t elem_size,
    int ordered
) {
    AicRtBlock* block = aic_rt_block_checked(ptr, "release");
    int64_t count = aic_rt_block_count(block);
    if (count == AIC_RT_COUNT_STATIC) {
        aic_rt_count(AIC_RT_OP_STATIC_RELEASE, 1);
        return;
    }
    AicRtReleaseWork work = {AIC_RT_DROP_REFERENCE, ptr, 0, fn, elem_ops, elem_size};
    if (ordered && aic_rt_release_is_deferring()) {
        aic_rt_release_defer(&work);
        return;
    }
    if (!aic_rt_block_count_down(block, count)) {
        return;
    }
    if (elem_ops != NULL) {
        aic_rt_vec_forget_given(block);
    }
    if (fn == NULL && (elem_ops == NULL || aic_rt_vec_committed(block) == 0)) {
        free(ptr);
        return;
    }
    work.kind = AIC_RT_RELEASE_CONTENTS;
    aic_rt_release_perform(&work, 0);
}

/* Adds a reference to the block `ptr` points to. */
void aic_rt_retain(void* ptr) {
    if (ptr == NULL) {
        return;
    }
    AicRtBlock* block = aic_rt_block_checked(ptr, "retain");
    int64_t count = aic_rt_block_count(block);
    if (count >= 0) {
        block->count = count + 1;
        aic_rt_count(AIC_RT_OP_RETAIN_LOCAL, 1);
    } else if (count != AIC_RT_COUNT_STATIC) {
        (void)__atomic_add_fetch(&block->count, 1, __ATOMIC_RELAXED);
        aic_rt_count(AIC_RT_OP_RETAIN_ATOMIC, 1);
    } else {
        aic_rt_count(AIC_RT_OP_STATIC_RETAIN, 1);
    }
}

/* Drops a reference. The last one runs `release_fn` (when given) on the block
 * and frees it. */
void aic_rt_release(void* ptr, void (*release_fn)(void*)) {
    if (ptr != NULL && release_fn == NULL) {
        /* Only bytes, as in a text: nothing in it has to end first. */
        AicRtBlock* block = aic_rt_block_checked(ptr, "release");
        int64_t count = aic_rt_block_count(block);
        if (count == AIC_RT_COUNT_STATIC) {
            aic_rt_count(AIC_RT_OP_STATIC_RELEASE, 1);
        } else if (aic_rt_block_count_down(block, count)) {
            free(ptr);
        }
    } else if (ptr != NULL) {
        aic_rt_block_drop_reference(
            ptr,
            (AicRtReleaseFn)release_fn,
            NULL,
            0,
            1
        );
    }
}

/* Whether the block has one reference. For blocks inside of each other, ask from the
 * outside in: when the outer one has one reference, the caller has seen what others
 * did with the inner one before. */
int64_t aic_rt_is_unique(const void* ptr) {
    if (ptr == NULL) {
        return 0;
    }
    AicRtBlock* block = aic_rt_block_checked(ptr, "is_unique");
    int64_t count = __atomic_load_n(&block->count, __ATOMIC_ACQUIRE);
    int is_unique = count == 1 || count == AIC_RT_COUNT_SHARED + 1;
    aic_rt_count(AIC_RT_OP_CHECK_UNIQUE, 1);
    aic_rt_count(AIC_RT_OP_CHECK_UNIQUE_YES, is_unique);
    return is_unique;
}

/* The same, before the caller changes the block. It must be the owner of the block,
 * and nobody else may have a block around it. A block that several threads could see
 * gets a plain count, because its new contents belong to this thread. */
int64_t aic_rt_own(const void* ptr) {
    if (!aic_rt_is_unique(ptr)) {
        return 0;
    }
    AicRtBlock* block = aic_rt_block_of(ptr);
    if (aic_rt_block_count(block) != 1) {
        block->count = 1;
    }
    return 1;
}

void aic_rt_panic(
    const char* ptr, int64_t len, int64_t cap, int64_t line, int64_t column, const char* file
);

/* Type-erased blocks: the header names the routines for the contents. */
void* aic_rt_box_alloc(int64_t size, const AicRtBoxOps* ops) {
    void* ptr = aic_rt_heap_alloc(size);
    aic_rt_block_of(ptr)->meta.ops = ops;
    return ptr;
}

/* Few releases go so deep that they need the list. */
static AIC_RT_COLD void aic_rt_release_drain_rest(void) {
    aic_rt_release_drain();
}

/* Ends a block with one owner. The program cannot see when its contents end: they have no
 * `drop` method and no handle. So nothing in them panics, and nothing has to wait for
 * other work. Only the limit for the depth stays. Returns 0 when the limit is reached. */
static AIC_RT_INLINE int aic_rt_box_end(void* ptr, void (*release)(void*)) {
    if (release != NULL) {
        if (aic_rt_releases.depth >= AIC_RT_RELEASE_DEPTH) {
            return 0;
        }
        aic_rt_releases.depth += 1;
        release(ptr);
        if (aic_rt_releases.depth == 1 && aic_rt_releases.items != NULL) {
            aic_rt_release_drain_rest();
        }
        aic_rt_releases.depth -= 1;
    }
    (void)aic_rt_block_count_down(aic_rt_block_of(ptr), 1);
    free(ptr);
    return 1;
}

void aic_rt_box_release(void* ptr) {
    if (ptr == NULL) {
        return;
    }
    AicRtBlock* block = aic_rt_block_checked(ptr, "release");
    const AicRtBoxOps* ops = block->meta.ops;
    void (*release)(void*) = ops == NULL ? NULL : ops->release;
    int ordered = ops != NULL && ops->ordered != 0;
    if (!ordered && aic_rt_block_count(block) == 1 && aic_rt_box_end(ptr, release)) {
        return;
    }
    aic_rt_block_drop_reference(ptr, (AicRtReleaseFn)release, NULL, 0, ordered);
}

/*
 * `==` on a type that contains itself. As for a release, only
 * AIC_RT_RELEASE_DEPTH comparisons run inside each other. One beyond that goes
 * into a list, and the outermost one runs it. Until then it counts as equal.
 * The list keeps no references: the operands of the outermost comparison own
 * all values in it.
 */
typedef int64_t (*AicRtEqFn)(const void* left, const void* right);

/* The size of the largest value that a comparison goes through, a `Deque`. */
#define AIC_RT_EQ_WORDS 6

typedef struct {
    AicRtEqFn run;
    int64_t left[AIC_RT_EQ_WORDS];
    int64_t right[AIC_RT_EQ_WORDS];
} AicRtEqWork;

static _Thread_local struct {
    int64_t depth;
    AicRtEqWork* items;
    size_t len;
    size_t cap;
    size_t base; /* the comparison that runs now began with this `len` */
} aic_rt_equals;

/* Returns 0 for a value that is too large for the list. */
static int aic_rt_eq_defer(AicRtEqFn run, const void* left, const void* right, int64_t size) {
    if (size > (int64_t)sizeof(aic_rt_equals.items->left)) {
        return 0;
    }
    if (aic_rt_equals.len == aic_rt_equals.cap) {
        size_t next_cap = aic_rt_equals.cap == 0 ? 64 : aic_rt_equals.cap * 2;
        AicRtEqWork* grown = (AicRtEqWork*)aic_rt_sys_realloc(
            aic_rt_equals.items,
            next_cap * sizeof(AicRtEqWork)
        );
        aic_rt_equals.items = grown;
        aic_rt_equals.cap = next_cap;
    }
    AicRtEqWork* work = &aic_rt_equals.items[aic_rt_equals.len++];
    work->run = run;
    aic_rt_copy_value(work->left, left, (size_t)size);
    aic_rt_copy_value(work->right, right, (size_t)size);
    return 1;
}

/* A step ends, perhaps with a panic in an `impl Eq`. */
static void aic_rt_eq_end(const int64_t* is_equal) {
    (void)is_equal;
    if (aic_rt_equals.depth == 1) {
        aic_rt_equals.len = aic_rt_equals.base;
        if (aic_rt_equals.base == 0 && aic_rt_equals.items != NULL) {
            aic_rt_sys_free(aic_rt_equals.items);
            aic_rt_equals.items = NULL;
            aic_rt_equals.cap = 0;
        }
    }
    aic_rt_equals.depth -= 1;
}

/* Whether the values at `left` and `right` are equal, as far as this is known
 * now. The result of the outermost call is final. */
int64_t aic_rt_eq_step(AicRtEqFn run, const void* left, const void* right, int64_t size) {
    if (aic_rt_equals.depth >= AIC_RT_RELEASE_DEPTH && aic_rt_eq_defer(run, left, right, size)) {
        return 1;
    }
    aic_rt_equals.depth += 1;
    int64_t is_equal AIC_RT_ON_EXIT(aic_rt_eq_end) = 1;
    is_equal = run(left, right);
    if (aic_rt_equals.depth == 1) {
        while (is_equal && aic_rt_equals.len > aic_rt_equals.base) {
            AicRtEqWork next = aic_rt_equals.items[--aic_rt_equals.len];
            is_equal = next.run(next.left, next.right);
        }
    }
    return is_equal;
}

/* A comparison starts whose result has to be final, perhaps in an `impl Eq`
 * that another comparison calls. `saved` has two words. */
void aic_rt_eq_suspend(int64_t* saved) {
    saved[0] = aic_rt_equals.depth;
    saved[1] = (int64_t)aic_rt_equals.base;
    aic_rt_equals.depth = 0;
    aic_rt_equals.base = aic_rt_equals.len;
}

void aic_rt_eq_resume(const int64_t* saved) {
    aic_rt_equals.depth = saved[0];
    aic_rt_equals.base = (size_t)saved[1];
}

/*
 * Owners of resources.
 *
 * A handle or a future has one owner, which closes it. A value that comes out of
 * an `Arc` or a reader-writer lock is a second owner, and so is the copy of a
 * shared value that goes to another thread; the last owner to go closes the
 * resource then. Only resources with several owners are in this table, so
 * a program that makes no such copy never takes the lock.
 */
typedef int64_t (*AicRtCloseFn)(int64_t handle);
typedef AicRtReleaseFn AicRtOwnedFn;

/* Generated code sets this bit in the handle of a second name, which is no owner. It
 * is not in the handles that generated code passes on, only in stored values. */
#define AIC_RT_HANDLE_ALIAS (INT64_C(1) << 62)

typedef struct AicRtSharedOwner {
    struct AicRtSharedOwner* next;
    int64_t key;     /* a handle, the address of a frame, or a drop flag */
    AicRtOwnedFn fn; /* tells the tables apart that `key` can belong to */
    int64_t others;  /* the owners besides the one that is released last */
} AicRtSharedOwner;

#define AIC_RT_SHARED_OWNER_BUCKETS 256

static AicRtSharedOwner* aic_rt_shared_owners[AIC_RT_SHARED_OWNER_BUCKETS];
static _Atomic int64_t aic_rt_shared_owner_count = 0;
static atomic_flag aic_rt_shared_owner_lock = ATOMIC_FLAG_INIT;

static void aic_rt_shared_owner_lock_acquire(void) {
    while (atomic_flag_test_and_set_explicit(&aic_rt_shared_owner_lock, memory_order_acquire)) {
    }
}

static void aic_rt_shared_owner_lock_release(void) {
    atomic_flag_clear_explicit(&aic_rt_shared_owner_lock, memory_order_release);
}

/* The link that points to the entry of `key`, or to the end of its bucket. */
static AicRtSharedOwner** aic_rt_shared_owner_find(int64_t key, AicRtOwnedFn fn) {
    uint64_t hash = (uint64_t)key * UINT64_C(0x9e3779b97f4a7c15);
    AicRtSharedOwner** link = &aic_rt_shared_owners[hash >> 56];
    while (*link != NULL && ((*link)->key != key || (*link)->fn != fn)) {
        link = &(*link)->next;
    }
    return link;
}

static void aic_rt_shared_owner_remove(AicRtSharedOwner** link) {
    AicRtSharedOwner* entry = *link;
    *link = entry->next;
    aic_rt_sys_free(entry);
    (void)atomic_fetch_sub_explicit(&aic_rt_shared_owner_count, 1, memory_order_seq_cst);
}

static void aic_rt_shared_owner_add(int64_t key, AicRtOwnedFn fn) {
    aic_rt_count(AIC_RT_OP_RETAIN_OWNER, 1);
    aic_rt_shared_owner_lock_acquire();
    AicRtSharedOwner** link = aic_rt_shared_owner_find(key, fn);
    if (*link == NULL) {
        AicRtSharedOwner* entry =
            (AicRtSharedOwner*)aic_rt_sys_calloc(1, sizeof(AicRtSharedOwner));
        entry->key = key;
        entry->fn = fn;
        *link = entry;
        (void)atomic_fetch_add_explicit(&aic_rt_shared_owner_count, 1, memory_order_seq_cst);
    }
    (*link)->others += 1;
    aic_rt_shared_owner_lock_release();
}

/* Removes one owner. Returns 0 when it was the last one. */
static int aic_rt_shared_owner_drop(int64_t key, AicRtOwnedFn fn) {
    aic_rt_count(AIC_RT_OP_RELEASE_OWNER, 1);
    /* Whoever has one of several owners got it after the count went up. */
    if (atomic_load_explicit(&aic_rt_shared_owner_count, memory_order_acquire) == 0) {
        return 0;
    }
    aic_rt_shared_owner_lock_acquire();
    AicRtSharedOwner** link = aic_rt_shared_owner_find(key, fn);
    int others_remain = *link != NULL;
    if (others_remain) {
        (*link)->others -= 1;
        if ((*link)->others == 0) {
            aic_rt_shared_owner_remove(link);
        }
    }
    aic_rt_shared_owner_lock_release();
    return others_remain;
}

/* The owner of a handle goes: closes the resource unless it has other owners.
 * The status of the close is lost, as nothing could handle it. */
static void aic_rt_release_handle_now(int64_t handle, AicRtReleaseFn close_fn) {
    if (!aic_rt_shared_owner_drop(handle, close_fn)) {
        (void)((AicRtCloseFn)close_fn)(handle);
    }
}

void aic_rt_handle_release(int64_t handle, AicRtCloseFn close_fn) {
    AicRtReleaseWork work = {
        AIC_RT_CLOSE_HANDLE, NULL, handle, (AicRtReleaseFn)close_fn, NULL, 0
    };
    aic_rt_release_perform(&work, 1);
}

/* The same for a handle type with a `drop` method. Returns 1 when the last
 * owner goes, which has to run `drop` and then close the resource. */
int64_t aic_rt_handle_owner_ends(int64_t handle, AicRtCloseFn close_fn) {
    return !aic_rt_shared_owner_drop(handle, (AicRtOwnedFn)close_fn);
}

/* Closes the resource after a panic in the `drop` method of its last owner. */
void aic_rt_handle_end(int64_t handle, AicRtCloseFn close_fn) {
    (void)close_fn(handle);
}

/* A second owner for the resource. */
void aic_rt_handle_share(int64_t handle, AicRtCloseFn close_fn) {
    aic_rt_shared_owner_add(handle, (AicRtOwnedFn)close_fn);
}

/* Closes the resource because the program asked for it. Its other owners are
 * left with a handle that names nothing: closing that again does nothing. */
int64_t aic_rt_handle_close(int64_t handle, AicRtCloseFn close_fn) {
    int64_t status = close_fn(handle);
    if (atomic_load_explicit(&aic_rt_shared_owner_count, memory_order_seq_cst) != 0) {
        aic_rt_shared_owner_lock_acquire();
        AicRtSharedOwner** link = aic_rt_shared_owner_find(handle, (AicRtOwnedFn)close_fn);
        if (*link != NULL) {
            aic_rt_shared_owner_remove(link);
        }
        aic_rt_shared_owner_lock_release();
    }
    return status;
}

/*
 * Drop flags. A value whose type has a `drop` method carries a flag: 0 when it
 * does not have to run `drop`, 1 when it is the only one that has to. A second
 * owner (see above) shares that duty. Both then have the same number
 * above 1, which stands for the value in the table of owners, and the last one
 * to go runs `drop`.
 */
#define AIC_RT_DROP_FLAG_SET 1

static void aic_rt_drop_flag_owner(void) {
}

/* Called for the flag of a value that is about to be copied. */
void aic_rt_drop_flag_share(int64_t* flag) {
    static int64_t last_number = AIC_RT_DROP_FLAG_SET;
    aic_rt_shared_owner_lock_acquire();
    if (*flag == AIC_RT_DROP_FLAG_SET) {
        last_number += 1;
        *flag = last_number;
    }
    int64_t number = *flag;
    aic_rt_shared_owner_lock_release();
    if (number != 0) {
        aic_rt_shared_owner_add(number, aic_rt_drop_flag_owner);
    }
}

/* A value with a number above 1 goes. Returns 1 when it was the last one, which
 * has to run `drop`. */
int64_t aic_rt_drop_flag_ends(int64_t flag) {
    return !aic_rt_shared_owner_drop(flag, aic_rt_drop_flag_owner);
}

/* A deep copy of string or byte data. */
char* aic_rt_string_clone(const char* ptr, int64_t len) {
    if (ptr == NULL || len < 0) {
        return NULL;
    }
    char* out = (char*)malloc((size_t)len + 1);
    memcpy(out, ptr, (size_t)len);
    out[len] = '\0';
    return out;
}

/*
 * Values that leave their thread.
 *
 * A plain count belongs to one thread. So before another thread can see a
 * value, one walk goes through all of its blocks and changes the value in its
 * place, in one of these ways:
 *   - AIC_RT_SEND: the value goes to one other thread. A block with one owner
 *     goes with it as it is. A block with several owners stays with the others,
 *     and the value gets a copy.
 *   - AIC_RT_SHARE: several threads will read the value. Its blocks get a
 *     shared count.
 *   - AIC_RT_LOCK: the value goes back into a lock, so it goes to one thread
 *     after the other. A block with one owner stays as it is, and a change under
 *     the lock does not copy it. The elements of a Vec, the blocks with several
 *     owners and those deep in the value get a shared count.
 *   - AIC_RT_OWN: the value has arrived. A block with a shared count and no other
 *     owner gets a plain one again. This does not go through the elements of a Vec.
 *   - AIC_RT_FORK: the value is a second owner of a value in a lock, an `Arc` or a thread-local.
 *     Each map in it becomes a map of its own (`aic_rt_map_fork`), so that no
 *     change of the value reaches the other one. The blocks around a map get a
 *     copy, and all other blocks stay.
 * Static and shared blocks stay as they are, and so does all they hold. Only
 * AIC_RT_FORK goes through shared blocks.
 *
 * A Vec buffer remembers that a walk gave its elements shared counts (the mark
 * AIC_RT_VEC_GIVEN). The next walk only goes through those that are new or changed
 * since then. So an unlock costs as much as the change under the lock, and not as
 * much as the value.
 *
 * As for a release, only AIC_RT_RELEASE_DEPTH steps run inside each other. The
 * contents of a block beyond that wait in a list, and the outermost walk goes
 * through them. Nobody reads the value before the walk is complete.
 *
 * A block that the value holds more than once gets one copy, which the value
 * then holds as often. Otherwise a value that joins two copies of itself again
 * and again would need twice the memory for each step. The references to such a
 * block end after the walk, so its address stays its own until then, and no
 * `drop` method runs during the walk.
 */
#define AIC_RT_SEND 0
#define AIC_RT_SHARE 1
#define AIC_RT_LOCK 2
#define AIC_RT_OWN 3
#define AIC_RT_EXPECT_SHARED 4 /* changes nothing, only with AIC_RT_CHECK_LEAKS */
#define AIC_RT_FORK 5

/* From this depth on, AIC_RT_LOCK gives all blocks a shared count, and AIC_RT_OWN
 * leaves it to them. Otherwise each lock would go through a long list of boxes. */
#define AIC_RT_LOCK_DEPTH 8

/* The `count` elements at `ptr`, or one value in a box (`count` is 1). */
typedef struct {
    unsigned char* ptr;
    int64_t count;
    size_t size;
    void (*hand_over)(void* slot, int64_t mode);
    int64_t mode;
} AicRtWalkWork;

/* `len` elements at `src`, or a box (`len` is -1), and their copy. */
typedef struct {
    const void* src;
    int64_t len;
    void* copy;
    int64_t refs;          /* how often the value held `src` */
    AicRtReleaseWork work; /* ends one of these references */
    int ordered;
} AicRtWalkCopy;

typedef struct {
    int64_t depth;
    AicRtWalkWork* items;
    size_t len;
    size_t cap;
    AicRtWalkCopy* copies; /* a hash table */
    size_t copies_len;
    size_t copies_cap; /* a power of two */
} AicRtWalks;

static _Thread_local AicRtWalks aic_rt_walks;

static void aic_rt_walk_run(const AicRtWalkWork* work) {
    for (int64_t i = 0; i < work->count; ++i) {
        work->hand_over(work->ptr + (size_t)i * work->size, work->mode);
    }
}

static void aic_rt_walk_defer(const AicRtWalkWork* work) {
    if (aic_rt_walks.len == aic_rt_walks.cap) {
        size_t next_cap = aic_rt_walks.cap == 0 ? 64 : aic_rt_walks.cap * 2;
        AicRtWalkWork* grown = (AicRtWalkWork*)aic_rt_sys_realloc(
            aic_rt_walks.items,
            next_cap * sizeof(AicRtWalkWork)
        );
        aic_rt_walks.items = grown;
        aic_rt_walks.cap = next_cap;
    }
    aic_rt_walks.items[aic_rt_walks.len++] = *work;
}

static void aic_rt_walk_end(void) {
    AicRtWalks ended = aic_rt_walks;
    memset(&aic_rt_walks, 0, sizeof(aic_rt_walks));
    aic_rt_sys_free(ended.items);
    for (size_t i = 0; i < ended.copies_cap; ++i) {
        const AicRtWalkCopy* entry = &ended.copies[i];
        for (int64_t ref = 0; ref < entry->refs; ++ref) {
            aic_rt_block_drop_reference(
                entry->work.ptr,
                entry->work.fn,
                entry->work.elem_ops,
                entry->work.elem_size,
                entry->ordered
            );
        }
    }
    aic_rt_sys_free(ended.copies);
}

static void aic_rt_walk(const AicRtWalkWork* work) {
    if (work->hand_over == NULL || work->count <= 0) {
        return;
    }
    if (aic_rt_walks.depth >= AIC_RT_RELEASE_DEPTH) {
        aic_rt_walk_defer(work);
        return;
    }
    aic_rt_walks.depth += 1;
    aic_rt_walk_run(work);
    if (aic_rt_walks.depth > 1) {
        aic_rt_walks.depth -= 1;
        return;
    }
    while (aic_rt_walks.len > 0) {
        AicRtWalkWork next = aic_rt_walks.items[--aic_rt_walks.len];
        aic_rt_walk_run(&next);
    }
    if (aic_rt_walks.items == NULL && aic_rt_walks.copies == NULL) {
        aic_rt_walks.depth = 0;
        return;
    }
    aic_rt_walk_end();
}

/* The entry for `src`, which is empty when it has no copy yet. */
static AicRtWalkCopy* aic_rt_walk_copy_at(const void* src, int64_t len) {
    uint64_t hash = ((uint64_t)(uintptr_t)src >> 4) ^ ((uint64_t)len << 32);
    hash *= UINT64_C(0x9E3779B97F4A7C15);
    size_t at = (size_t)(hash >> 32) & (aic_rt_walks.copies_cap - 1);
    while (aic_rt_walks.copies[at].src != NULL &&
           (aic_rt_walks.copies[at].src != src || aic_rt_walks.copies[at].len != len)) {
        at = (at + 1) & (aic_rt_walks.copies_cap - 1);
    }
    return &aic_rt_walks.copies[at];
}

/* The copy that the walk made of `src`, with a new reference for this place in
 * the value, or NULL when there is none. */
static void* aic_rt_walk_find_copy(const void* src, int64_t len) {
    AicRtWalkCopy* entry =
        aic_rt_walks.copies_cap == 0 ? NULL : aic_rt_walk_copy_at(src, len);
    if (entry == NULL || entry->src == NULL) {
        return NULL;
    }
    entry->refs += 1;
    aic_rt_retain(entry->copy);
    return entry->copy;
}

static void aic_rt_walk_remember(const AicRtWalkCopy* copy) {
    if (aic_rt_walks.copies_len * 2 >= aic_rt_walks.copies_cap) {
        size_t old_cap = aic_rt_walks.copies_cap;
        AicRtWalkCopy* old = aic_rt_walks.copies;
        size_t next_cap = old_cap == 0 ? 16 : old_cap * 2;
        AicRtWalkCopy* grown =
            (AicRtWalkCopy*)aic_rt_sys_calloc(next_cap, sizeof(AicRtWalkCopy));
        aic_rt_walks.copies = grown;
        aic_rt_walks.copies_cap = next_cap;
        for (size_t i = 0; i < old_cap; ++i) {
            if (old[i].src != NULL) {
                *aic_rt_walk_copy_at(old[i].src, old[i].len) = old[i];
            }
        }
        aic_rt_sys_free(old);
    }
    *aic_rt_walk_copy_at(copy->src, copy->len) = *copy;
    aic_rt_walks.copies_len += 1;
}

/* Ends the reference of a value that got a copy of the block. It is not the last
 * one. */
static void aic_rt_block_leave(AicRtBlock* block) {
    block->count -= 1;
    aic_rt_count(AIC_RT_OP_RELEASE_LOCAL, 1);
}

typedef enum {
    AIC_RT_BLOCK_DONE,  /* nothing to do, for the contents neither */
    AIC_RT_BLOCK_KEPT,  /* the block stays, the walk goes on with its contents */
    AIC_RT_BLOCK_COPIED /* the value needs a copy, and its reference ends */
} AicRtBlockStep;

/* The step for one block of the value. `mode` becomes the mode for its contents. */
static AicRtBlockStep aic_rt_block_hand_over(const void* ptr, int64_t* mode) {
    if (ptr == NULL) {
        return AIC_RT_BLOCK_DONE;
    }
    if (*mode == AIC_RT_OWN) {
        return aic_rt_walks.depth < AIC_RT_LOCK_DEPTH && aic_rt_own(ptr)
            ? AIC_RT_BLOCK_KEPT
            : AIC_RT_BLOCK_DONE;
    }
    AicRtBlock* block = aic_rt_block_checked(ptr, "hand over");
    int64_t count = aic_rt_block_count(block);
#ifdef AIC_RT_CHECK_LEAKS
    if (*mode == AIC_RT_EXPECT_SHARED) {
        if (count > 0) {
            aic_rt_track_fail("not_shared", "hand over", aic_rt_track_of(ptr));
        }
        return count == AIC_RT_COUNT_STATIC ? AIC_RT_BLOCK_DONE : AIC_RT_BLOCK_KEPT;
    }
#endif
    if (*mode == AIC_RT_FORK && count != AIC_RT_COUNT_STATIC) {
        aic_rt_count(AIC_RT_OP_CROSS_THREAD_COPY, 1);
        return AIC_RT_BLOCK_COPIED;
    }
    if (count < 0) {
        return AIC_RT_BLOCK_DONE;
    }
    if (*mode == AIC_RT_LOCK) {
        if (count == 1 && aic_rt_walks.depth < AIC_RT_LOCK_DEPTH) {
            return AIC_RT_BLOCK_KEPT;
        }
        *mode = AIC_RT_SHARE;
    }
    if (*mode == AIC_RT_SHARE) {
        block->count = AIC_RT_COUNT_SHARED + count;
        aic_rt_count(AIC_RT_OP_CROSS_THREAD_MARK, 1);
        return AIC_RT_BLOCK_KEPT;
    }
    aic_rt_count(AIC_RT_OP_CROSS_THREAD_COPY, count != 1);
    return count == 1 ? AIC_RT_BLOCK_KEPT : AIC_RT_BLOCK_COPIED;
}

/* `slot` holds a String. */
void aic_rt_string_hand_over(void* slot, int64_t mode) {
    AicString* value = (AicString*)slot;
    if (aic_rt_block_hand_over(value->ptr, &mode) == AIC_RT_BLOCK_COPIED) {
        AicRtBlock* block = aic_rt_block_of(value->ptr);
        value->ptr = aic_rt_string_clone(value->ptr, value->len);
        value->cap = value->len;
        aic_rt_block_leave(block);
    }
}

/* Hands over the contents of a block, or of another place, that only the caller
 * has. */
static void aic_rt_contents_hand_over(void* contents, const AicRtBoxOps* ops, int64_t mode) {
    if (ops != NULL) {
        AicRtWalkWork work = {(unsigned char*)contents, 1, 0, ops->hand_over, mode};
        aic_rt_walk(&work);
    }
}

/* The value at `contents` has arrived in this thread. This copies nothing and asks for
 * no memory: each block has one owner or a shared count, and the walk is not deep. */
static void aic_rt_contents_arrive(void* contents, const AicRtBoxOps* ops) {
    aic_rt_contents_hand_over(contents, ops, AIC_RT_OWN);
}

void aic_rt_box_contents_hand_over(void* ptr, int64_t mode) {
    if (ptr != NULL) {
        aic_rt_contents_hand_over(ptr, aic_rt_block_of(ptr)->meta.ops, mode);
    }
}

/* `slot` holds a pointer to a type-erased block. */
void aic_rt_box_hand_over(void* slot, int64_t mode) {
    void** value = (void**)slot;
    void* ptr = *value;
    if (mode == AIC_RT_FORK && ptr != NULL) {
        const AicRtBoxOps* contents = aic_rt_block_of(ptr)->meta.ops;
        if (contents == NULL || (contents->parts & AIC_RT_PART_MAP) == 0) {
            return;
        }
    }
    AicRtBlockStep step = aic_rt_block_hand_over(ptr, &mode);
    if (step == AIC_RT_BLOCK_COPIED) {
        void* copy = aic_rt_walk_find_copy(ptr, -1);
        if (copy != NULL) {
            *value = copy;
            return;
        }
        const AicRtBoxOps* ops = aic_rt_block_of(ptr)->meta.ops;
        copy = aic_rt_box_alloc(ops->size, ops);
        if (ops->share != NULL) {
            ops->share(copy, ptr);
        } else {
            aic_rt_copy_value(copy, ptr, (size_t)ops->size);
        }
        *value = copy;
        AicRtReleaseFn release = (AicRtReleaseFn)ops->release;
        AicRtWalkCopy entry = {
            ptr, -1, copy, 1,
            {AIC_RT_DROP_REFERENCE, ptr, 0, release, NULL, 0},
            ops->ordered != 0
        };
        if (ops->hand_over == NULL) {
            aic_rt_block_leave(aic_rt_block_of(ptr));
        } else {
            aic_rt_walk_remember(&entry);
        }
    }
    if (step != AIC_RT_BLOCK_DONE) {
        aic_rt_box_contents_hand_over(*value, mode);
    }
}

static int aic_rt_sandbox_flag_enabled(const char* name, int default_value) {
    char value[16];
    if (aic_rt_env_read(name, value, sizeof(value)) == 0) {
        return default_value;
    }
    if (strcmp(value, "0") == 0 || strcmp(value, "false") == 0 || strcmp(value, "FALSE") == 0) {
        return 0;
    }
    return 1;
}

/* What `aic run` or `aic test` allows this program. */
typedef struct {
    int allow_fs;
    int allow_net;
    int allow_proc;
    int allow_time;
    int no_real_io;
    int shows_json;
    char* profile;
} AicRtSandbox;

static AicRtSandbox aic_rt_sandbox_settings;
static pthread_once_t aic_rt_sandbox_once = PTHREAD_ONCE_INIT;

static int aic_rt_mock_truthy(const char* name);

static void aic_rt_sandbox_read(void) {
    AicRtSandbox* out = &aic_rt_sandbox_settings;
    out->allow_fs = aic_rt_sandbox_flag_enabled("AIC_SANDBOX_ALLOW_FS", 1);
    out->allow_net = aic_rt_sandbox_flag_enabled("AIC_SANDBOX_ALLOW_NET", 1);
    out->allow_proc = aic_rt_sandbox_flag_enabled("AIC_SANDBOX_ALLOW_PROC", 1);
    out->allow_time = aic_rt_sandbox_flag_enabled("AIC_SANDBOX_ALLOW_TIME", 1);
    out->no_real_io = aic_rt_mock_truthy("AIC_TEST_NO_REAL_IO");
    out->shows_json = aic_rt_sandbox_flag_enabled("AIC_SANDBOX_DIAGNOSTIC_JSON", 0);
    out->profile = aic_rt_env_copy_or("AIC_SANDBOX_PROFILE", "unknown");
}

/* The first call reads the variables. `aic_rt_env_set_args` makes it before the program
 * starts, so a program that changes its environment does not change its own limits. */
static const AicRtSandbox* aic_rt_sandbox(void) {
    (void)pthread_once(&aic_rt_sandbox_once, aic_rt_sandbox_read);
    return &aic_rt_sandbox_settings;
}

/* Whether the variable belongs to a limit of this program. It then stays as it is, because
 * the programs that this one starts get their limits from it. */
static int aic_rt_sandbox_keeps(const char* name, size_t len) {
    static const char prefix[] = "AIC_SANDBOX_";
    static const char no_real_io[] = "AIC_TEST_NO_REAL_IO";
    const AicRtSandbox* limits = aic_rt_sandbox();
    if (limits->no_real_io && len == sizeof(no_real_io) - 1 &&
        memcmp(name, no_real_io, len) == 0) {
        return 1;
    }
    int allows_all =
        limits->allow_fs && limits->allow_net && limits->allow_proc && limits->allow_time;
    return !allows_all && len >= sizeof(prefix) - 1 &&
        memcmp(name, prefix, sizeof(prefix) - 1) == 0;
}

static int aic_rt_sandbox_allow_fs(void) {
    return aic_rt_sandbox()->allow_fs;
}

static int aic_rt_sandbox_allow_net(void) {
    return aic_rt_sandbox()->allow_net;
}

static int aic_rt_sandbox_allow_proc(void) {
    return aic_rt_sandbox()->allow_proc;
}

static int aic_rt_sandbox_allow_time(void) {
    return aic_rt_sandbox()->allow_time;
}

static void aic_rt_write_json_escaped(FILE* out, const char* ptr, size_t len) {
    if (out == NULL || ptr == NULL) {
        return;
    }
    for (size_t i = 0; i < len; ++i) {
        unsigned char ch = (unsigned char)ptr[i];
        switch (ch) {
            case '\"':
                fputs("\\\"", out);
                break;
            case '\\':
                fputs("\\\\", out);
                break;
            case '\b':
                fputs("\\b", out);
                break;
            case '\f':
                fputs("\\f", out);
                break;
            case '\n':
                fputs("\\n", out);
                break;
            case '\r':
                fputs("\\r", out);
                break;
            case '\t':
                fputs("\\t", out);
                break;
            default:
                if (ch < 0x20) {
                    fprintf(out, "\\u%04x", (unsigned int)ch);
                } else {
                    fputc((int)ch, out);
                }
                break;
        }
    }
}

static int64_t aic_rt_sandbox_violation(const char* domain, const char* operation, int64_t error_code) {
    if (aic_rt_sandbox()->shows_json) {
        const char* profile = aic_rt_sandbox()->profile;
        char* trace_id = aic_rt_env_copy_or("AIC_TRACE_ID", "unknown");
        /* The two names come from the environment, so they can contain any character. */
        fputs("{\"code\":\"sandbox_policy_violation\",\"trace_id\":\"", stderr);
        aic_rt_write_json_escaped(stderr, trace_id, strlen(trace_id));
        fputs("\",\"profile\":\"", stderr);
        aic_rt_write_json_escaped(stderr, profile, strlen(profile));
        fprintf(
            stderr,
            "\",\"domain\":\"%s\",\"operation\":\"%s\"}\n",
            domain == NULL ? "" : domain,
            operation == NULL ? "" : operation
        );
        fflush(stderr);
        aic_rt_sys_free(trace_id);
    }
    return error_code;
}

static int aic_rt_mock_no_real_io(void);

/* An out pointer must be NULL when the call fails: generated code releases what
 * it finds there. */
#define AIC_RT_CLEAR_OUT(out) \
    do { \
        if ((out) != NULL) { \
            *(out) = NULL; \
        } \
    } while (0)

#define AIC_RT_SANDBOX_BLOCK_FS(op, code) \
    do { \
        if (aic_rt_mock_no_real_io()) { \
            return aic_rt_sandbox_violation("fs", op, code); \
        } \
        if (!aic_rt_sandbox_allow_fs()) { \
            return aic_rt_sandbox_violation("fs", op, code); \
        } \
    } while (0)

#define AIC_RT_SANDBOX_BLOCK_NET(op, code) \
    do { \
        if (aic_rt_mock_no_real_io()) { \
            return aic_rt_sandbox_violation("net", op, code); \
        } \
        if (!aic_rt_sandbox_allow_net()) { \
            return aic_rt_sandbox_violation("net", op, code); \
        } \
    } while (0)

#define AIC_RT_SANDBOX_BLOCK_PROC(op, code) \
    do { \
        if (aic_rt_mock_no_real_io()) { \
            return aic_rt_sandbox_violation("proc", op, code); \
        } \
        if (!aic_rt_sandbox_allow_proc()) { \
            return aic_rt_sandbox_violation("proc", op, code); \
        } \
    } while (0)

#define AIC_RT_SANDBOX_BLOCK_TIME(op, code) \
    do { \
        if (!aic_rt_sandbox_allow_time()) { \
            return aic_rt_sandbox_violation("time", op, code); \
        } \
    } while (0)

#define AIC_RT_SANDBOX_BLOCK_TIME_VOID(op) \
    do { \
        if (!aic_rt_sandbox_allow_time()) { \
            (void)aic_rt_sandbox_violation("time", op, 5); \
            return; \
        } \
    } while (0)

typedef struct {
    char* data;
    size_t len;
    size_t cap;
} AicRtMockBuffer;

/* Guards the mocked input and the captured output below. Their memory belongs to the
 * test runner and not to the program, so it is no counted block. */
static pthread_mutex_t aic_rt_mock_lock = PTHREAD_MUTEX_INITIALIZER;
static char* aic_rt_mock_stdin_data = NULL;
static size_t aic_rt_mock_stdin_len = 0;
static size_t aic_rt_mock_stdin_offset = 0;
static int aic_rt_mock_stdin_initialized = 0;
static int aic_rt_mock_stdin_loaded_from_env = 0;

static AicRtMockBuffer aic_rt_mock_stdout = { NULL, 0, 0 };
static AicRtMockBuffer aic_rt_mock_stderr = { NULL, 0, 0 };

static int aic_rt_mock_truthy(const char* name) {
    char value[16];
    if (aic_rt_env_read(name, value, sizeof(value)) == 0) {
        return 0;
    }
    if (strcmp(value, "0") == 0 ||
        strcmp(value, "false") == 0 ||
        strcmp(value, "FALSE") == 0 ||
        strcmp(value, "off") == 0 ||
        strcmp(value, "OFF") == 0 ||
        strcmp(value, "no") == 0 ||
        strcmp(value, "NO") == 0) {
        return 0;
    }
    return 1;
}

static int aic_rt_mock_capture_enabled(void) {
    return aic_rt_mock_truthy("AIC_TEST_IO_CAPTURE");
}

static int aic_rt_mock_no_real_io(void) {
    return aic_rt_sandbox()->no_real_io;
}

/* The most bytes that a program may have in one captured output. A loop that prints
 * would fill the memory. `src/test_program/run.rs` has the same limit for the real
 * outputs, and knows the exit code and the message. */
#define AIC_RT_CAPTURE_LIMIT ((size_t)64 * 1024 * 1024)
/* How much of each captured output the program shows then. */
#define AIC_RT_CAPTURE_SHOWN ((size_t)8 * 1024 + 1)

static void aic_rt_mock_show_start(const AicRtMockBuffer* buf, FILE* out) {
    size_t len = buf->len < AIC_RT_CAPTURE_SHOWN ? buf->len : AIC_RT_CAPTURE_SHOWN;
    if (len > 0 && aic_rt_mock_no_real_io()) {
        (void)fwrite(buf->data, 1, len, out);
        (void)fflush(out);
    }
}

/* This is not a panic, like the end of the memory. */
static _Noreturn AIC_RT_COLD void aic_rt_mock_stop_over_limit(void) {
    aic_rt_mock_show_start(&aic_rt_mock_stdout, stdout);
    aic_rt_mock_show_start(&aic_rt_mock_stderr, stderr);
    aic_rt_stop(
        "\nAICore runtime: more than 64 MiB of captured output (AIC_TEST_IO_CAPTURE)\n",
        AIC_RT_EXIT_CAPTURE_LIMIT
    );
}

static int aic_rt_mock_buffer_reserve(AicRtMockBuffer* buf, size_t needed) {
    if (buf == NULL) {
        return 0;
    }
    if (needed <= buf->cap) {
        return 1;
    }

    size_t next_cap = buf->cap == 0 ? 64 : buf->cap;
    while (next_cap < needed) {
        if (next_cap > SIZE_MAX / 2) {
            next_cap = needed;
            break;
        }
        next_cap *= 2;
    }

    char* grown = (char*)aic_rt_sys_realloc(buf->data, next_cap + 1);
    buf->data = grown;
    buf->cap = next_cap;
    if (buf->len == 0) {
        buf->data[0] = '\0';
    }
    return 1;
}

static int aic_rt_mock_buffer_append(AicRtMockBuffer* buf, const char* ptr, size_t len) {
    if (buf == NULL) {
        return 0;
    }
    if (len == 0) {
        return 1;
    }
    if (ptr == NULL) {
        return 0;
    }

    if (len > AIC_RT_CAPTURE_LIMIT - buf->len) {
        aic_rt_mock_stop_over_limit();
    }
    size_t needed = buf->len + len;
    if (!aic_rt_mock_buffer_reserve(buf, needed)) {
        return 0;
    }

    memcpy(buf->data + buf->len, ptr, len);
    buf->len = needed;
    buf->data[buf->len] = '\0';
    return 1;
}

static void aic_rt_mock_buffer_clear(AicRtMockBuffer* buf) {
    if (buf == NULL || buf->data == NULL) {
        return;
    }
    buf->len = 0;
    buf->data[0] = '\0';
}

static int64_t aic_rt_mock_take_buffer(AicRtMockBuffer* buf, char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (buf == NULL || out_ptr == NULL || out_len == NULL) {
        return 2;
    }

    (void)pthread_mutex_lock(&aic_rt_mock_lock);
    size_t len = buf->len;
    char* out = (char*)malloc(len + 1);
    if (len > 0) {
        memcpy(out, buf->data, len);
    }
    out[len] = '\0';
    *out_ptr = out;
    *out_len = (int64_t)len;
    aic_rt_mock_buffer_clear(buf);
    (void)pthread_mutex_unlock(&aic_rt_mock_lock);
    return 0;
}

static int64_t aic_rt_mock_set_stdin_locked(const char* ptr, int64_t len) {
    if (len < 0) {
        return 2;
    }
    if (len > 0 && ptr == NULL) {
        return 2;
    }

    char* next = NULL;
    if (len > 0) {
        next = (char*)aic_rt_sys_malloc((size_t)len + 1);
        memcpy(next, ptr, (size_t)len);
        next[(size_t)len] = '\0';
    }

    if (aic_rt_mock_stdin_data != NULL) {
        aic_rt_sys_free(aic_rt_mock_stdin_data);
    }
    aic_rt_mock_stdin_data = next;
    aic_rt_mock_stdin_len = len <= 0 ? 0 : (size_t)len;
    aic_rt_mock_stdin_offset = 0;
    aic_rt_mock_stdin_initialized = 1;
    return 0;
}

int64_t aic_rt_mock_io_set_stdin(const char* ptr, int64_t len, int64_t cap) {
    (void)cap;
    (void)pthread_mutex_lock(&aic_rt_mock_lock);
    int64_t result = aic_rt_mock_set_stdin_locked(ptr, len);
    (void)pthread_mutex_unlock(&aic_rt_mock_lock);
    return result;
}

static void aic_rt_mock_load_stdin_from_env_locked(void) {
    if (aic_rt_mock_stdin_loaded_from_env) {
        return;
    }
    aic_rt_mock_stdin_loaded_from_env = 1;

    char* raw = aic_rt_env_copy("AIC_TEST_IO_STDIN");
    if (raw == NULL) {
        return;
    }

    size_t len = strlen(raw);
    if (len > (size_t)INT64_MAX) {
        len = (size_t)INT64_MAX;
    }
    (void)aic_rt_mock_set_stdin_locked(raw, (int64_t)len);
    aic_rt_sys_free(raw);
}

static int64_t aic_rt_mock_read_line_locked(char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }

    if (!aic_rt_mock_stdin_initialized) {
        return 1;
    }

    if (aic_rt_mock_stdin_data == NULL || aic_rt_mock_stdin_offset >= aic_rt_mock_stdin_len) {
        return 1;
    }

    size_t start = aic_rt_mock_stdin_offset;
    size_t cursor = start;
    while (cursor < aic_rt_mock_stdin_len) {
        char ch = aic_rt_mock_stdin_data[cursor];
        if (ch == '\n' || ch == '\r') {
            break;
        }
        cursor += 1;
    }

    size_t line_len = cursor - start;
    char* line = (char*)malloc(line_len + 1);
    if (line_len > 0) {
        memcpy(line, aic_rt_mock_stdin_data + start, line_len);
    }
    line[line_len] = '\0';

    if (cursor < aic_rt_mock_stdin_len) {
        if (aic_rt_mock_stdin_data[cursor] == '\r' &&
            cursor + 1 < aic_rt_mock_stdin_len &&
            aic_rt_mock_stdin_data[cursor + 1] == '\n') {
            cursor += 2;
        } else {
            cursor += 1;
        }
    }
    aic_rt_mock_stdin_offset = cursor;

    if (out_ptr != NULL) {
        *out_ptr = line;
    } else {
        free(line);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)line_len;
    }
    return 0;
}

/* Returns 1 when no mocked input is left. */
static int64_t aic_rt_mock_read_line(char** out_ptr, int64_t* out_len) {
    (void)pthread_mutex_lock(&aic_rt_mock_lock);
    aic_rt_mock_load_stdin_from_env_locked();
    int64_t result = aic_rt_mock_read_line_locked(out_ptr, out_len);
    (void)pthread_mutex_unlock(&aic_rt_mock_lock);
    return result;
}

/* Copy at most one chunk of the mock, with its line ends. Returns 1 at EOF. */
static int64_t aic_rt_mock_read_into(char* bytes, size_t capacity, int64_t* out_len) {
    (void)pthread_mutex_lock(&aic_rt_mock_lock);
    aic_rt_mock_load_stdin_from_env_locked();
    int64_t result = 1;
    if (aic_rt_mock_stdin_data != NULL && aic_rt_mock_stdin_offset < aic_rt_mock_stdin_len) {
        size_t len = aic_rt_mock_stdin_len - aic_rt_mock_stdin_offset;
        if (len > capacity) {
            len = capacity;
        }
        memcpy(bytes, aic_rt_mock_stdin_data + aic_rt_mock_stdin_offset, len);
        aic_rt_mock_stdin_offset += len;
        *out_len = (int64_t)len;
        result = 0;
    }
    (void)pthread_mutex_unlock(&aic_rt_mock_lock);
    return result;
}

int64_t aic_rt_mock_io_take_stdout(char** out_ptr, int64_t* out_len) {
    return aic_rt_mock_take_buffer(&aic_rt_mock_stdout, out_ptr, out_len);
}

int64_t aic_rt_mock_io_take_stderr(char** out_ptr, int64_t* out_len) {
    return aic_rt_mock_take_buffer(&aic_rt_mock_stderr, out_ptr, out_len);
}

static void aic_rt_mock_write_stdout(const char* ptr, size_t len) {
    if (aic_rt_mock_capture_enabled()) {
        (void)pthread_mutex_lock(&aic_rt_mock_lock);
        (void)aic_rt_mock_buffer_append(&aic_rt_mock_stdout, ptr, len);
        (void)pthread_mutex_unlock(&aic_rt_mock_lock);
    }
}

static void aic_rt_mock_write_stderr(const char* ptr, size_t len) {
    if (aic_rt_mock_capture_enabled()) {
        (void)pthread_mutex_lock(&aic_rt_mock_lock);
        (void)aic_rt_mock_buffer_append(&aic_rt_mock_stderr, ptr, len);
        (void)pthread_mutex_unlock(&aic_rt_mock_lock);
    }
}

/* The sign and 39 digits of the longest `Int128`, and one byte more. */
#define AIC_RT_INT_TEXT_MAX 41

static const char aic_rt_two_digits[201] =
    "00010203040506070809101112131415161718192021222324252627282930313233343536373839"
    "40414243444546474849505152535455565758596061626364656667686970717273747576777879"
    "8081828384858687888990919293949596979899";

/* Writes the digits of `value` in front of `end` and returns the first one. */
static char* aic_rt_u64_digits(uint64_t value, char* end) {
    while (value >= 100) {
        uint64_t rest = value / 100;
        end -= 2;
        memcpy(end, aic_rt_two_digits + 2 * (value - rest * 100), 2);
        value = rest;
    }
    if (value >= 10) {
        end -= 2;
        memcpy(end, aic_rt_two_digits + 2 * value, 2);
    } else {
        *--end = (char)('0' + value);
    }
    return end;
}

/* Writes the text of an integer in front of `end` and returns its start. The text has
 * less than AIC_RT_INT_TEXT_MAX bytes. */
static char* aic_rt_i64_text(int64_t value, char* end) {
    end = aic_rt_u64_digits(value < 0 ? -(uint64_t)value : (uint64_t)value, end);
    if (value < 0) {
        *--end = '-';
    }
    return end;
}

/* The same for an integer of any size. */
static char* aic_rt_int_text(__int128 value, int is_unsigned, char* end) {
    if (value >= 0 && value <= INT64_MAX) {
        return aic_rt_u64_digits((uint64_t)value, end);
    }
    int is_negative = !is_unsigned && value < 0;
    unsigned __int128 rest = is_negative ? -(unsigned __int128)value : (unsigned __int128)value;
    /* A division of 128 bits is slow, so it takes 19 digits at once. */
    const uint64_t part = UINT64_C(10000000000000000000);
    while (rest > UINT64_MAX) {
        char* first = end - 19;
        end = aic_rt_u64_digits((uint64_t)(rest % part), end);
        while (end > first) {
            *--end = '0';
        }
        rest /= part;
    }
    end = aic_rt_u64_digits((uint64_t)rest, end);
    if (is_negative) {
        *--end = '-';
    }
    return end;
}

void aic_rt_print_int(int64_t x) {
    char buf[AIC_RT_INT_TEXT_MAX];
    char* end = buf + sizeof(buf);
    *--end = '\n';
    char* text = aic_rt_i64_text(x, end);
    size_t len = (size_t)(end - text) + 1;
    aic_rt_mock_write_stdout(text, len);
    if (!aic_rt_mock_no_real_io()) {
        fwrite(text, 1, len, stdout);
    }
}

/* The largest text of `aic_rt_float_text`: `-1.2345678901234567e-308`. */
#define AIC_RT_FLOAT_TEXT_MAX 32

/*
 * Writes the digits of `text`, which "%.*e" made, to `digits` without the
 * point, and returns the exponent. The point can be another sign than `.`.
 */
static int aic_rt_float_digits(const char* text, char* digits) {
    size_t count = 0;
    const char* at = text;
    for (; *at != 'e'; ++at) {
        if (*at >= '0' && *at <= '9') {
            digits[count++] = *at;
        }
    }
    digits[count] = '\0';
    return atoi(at + 1);
}

/*
 * Whether the digits `d.ddd` with the exponent read back as `value`. A
 * `Float32` also has to come back when a program reads a `Float64` and narrows
 * it, which rounds twice.
 */
static int aic_rt_float_reads_back(const char* digits, int exponent, double value, int is_single) {
    char text[AIC_RT_FLOAT_TEXT_MAX];
    /* An integer needs no point, whose sign depends on the locale. */
    int written = snprintf(
        text, sizeof(text), "%se%d", digits, exponent - (int)strlen(digits) + 1);
    if (written < 0 || (size_t)written >= sizeof(text)) {
        return 0;
    }
    double back = strtod(text, NULL);
    if (!is_single) {
        return back == value;
    }
    return (double)(float)back == value && (double)strtof(text, NULL) == value;
}

/*
 * Finds the fewest digits that read back as `value`, which is finite and above
 * zero. Of several texts with that length it takes the closest one. Returns the
 * exponent of the first digit.
 */
static int aic_rt_float_shortest(double value, int is_single, char* digits) {
    /* Each text with this number of digits belongs to a number of its own, so
     * the closest one is the shortest text when that has no more digits. Close
     * to zero the numbers have fewer digits. */
    int first = is_single ? 6 : 15;
    int most = is_single ? 9 : 17;
    if (value < (is_single ? 1.1754943508222875e-38 : 2.2250738585072014e-308)) {
        first = 1;
    }
    int unused = 0;
    int is_power_of_two = frexp(value, &unused) == 0.5;
    int exponent = 0;
    for (int count = first; count <= most; ++count) {
        char text[AIC_RT_FLOAT_TEXT_MAX];
        (void)snprintf(text, sizeof(text), "%.*e", count - 1, value);
        exponent = aic_rt_float_digits(text, digits);
        if (count == most || aic_rt_float_reads_back(digits, exponent, value, is_single)) {
            break;
        }
        /* The numbers above a power of two are twice as far apart as the ones
         * below. So the next text above can read back when the closest one,
         * which is below, does not. Nines do not get here: such a text would
         * be shorter. */
        if (is_power_of_two && digits[count - 1] != '9') {
            digits[count - 1] += 1;
            if (aic_rt_float_reads_back(digits, exponent, value, is_single)) {
                break;
            }
        }
    }
    size_t len = strlen(digits);
    while (len > 1 && digits[len - 1] == '0') {
        digits[--len] = '\0';
    }
    return exponent;
}

/*
 * Writes the text of a float to `out` and returns its length. It is the
 * shortest one that reads back as the same number, of a `Float32` when
 * `is_single` is set: `0.3`, `2.0`, `1e-07`, `NaN`, `-inf`. The exponent shows
 * below 0.0001 and from 1e16 on. Every text of a finite number has a point or
 * an exponent.
 */
static size_t aic_rt_float_text(double value, int is_single, char out[AIC_RT_FLOAT_TEXT_MAX]) {
    if (isnan(value)) {
        memcpy(out, "NaN", 4);
        return 3;
    }
    size_t len = 0;
    if (signbit(value)) {
        out[len++] = '-';
        value = -value;
    }
    if (isinf(value)) {
        memcpy(out + len, "inf", 4);
        return len + 3;
    }
    uint64_t whole = 0;
    uint64_t thousandths = 0;
    int is_short = 0;
    /* All digits of a whole number count as long as the ones next to it are
     * not further away than 1. */
    if (value <= (is_single ? 16777216.0 : 9007199254740992.0) && value == floor(value)) {
        whole = (uint64_t)value;
        is_short = 1;
    } else if (!is_single && value >= 0.001 && value < 1e12) {
        /* A number with at most three decimals has at most 15 digits here. No other text
         * with so few digits reads back as the same number, so this is the shortest one. */
        uint64_t all = (uint64_t)(value * 1000.0);
        if ((double)all / 1000.0 == value) {
            whole = all / 1000;
            thousandths = all % 1000;
            is_short = 1;
        }
    }
    if (is_short) {
        char before[AIC_RT_INT_TEXT_MAX];
        char* end = before + sizeof(before);
        char* start = aic_rt_u64_digits(whole, end);
        memcpy(out + len, start, (size_t)(end - start));
        len += (size_t)(end - start);
        out[len++] = '.';
        out[len++] = (char)('0' + thousandths / 100);
        if (thousandths % 100 != 0) {
            memcpy(out + len, aic_rt_two_digits + 2 * (thousandths % 100), 2);
            len += thousandths % 10 != 0 ? 2 : 1;
        }
        out[len] = '\0';
        return len;
    }
    char digits[AIC_RT_FLOAT_TEXT_MAX];
    int exponent = aic_rt_float_shortest(value, is_single, digits);
    int count = (int)strlen(digits);
    if (exponent < -4 || exponent >= 16) {
        int written = snprintf(
            out + len,
            AIC_RT_FLOAT_TEXT_MAX - len,
            "%c%s%se%c%02d",
            digits[0],
            count > 1 ? "." : "",
            digits + 1,
            exponent < 0 ? '-' : '+',
            exponent < 0 ? -exponent : exponent);
        return len + (size_t)written;
    }
    if (exponent < 0) {
        out[len++] = '0';
        out[len++] = '.';
        for (int zeros = exponent + 1; zeros < 0; ++zeros) {
            out[len++] = '0';
        }
        memcpy(out + len, digits, (size_t)count + 1);
        return len + (size_t)count;
    }
    for (int i = 0; i <= exponent || i < count; ++i) {
        if (i == exponent + 1) {
            out[len++] = '.';
        }
        out[len++] = i < count ? digits[i] : '0';
    }
    if (count <= exponent + 1) {
        out[len++] = '.';
        out[len++] = '0';
    }
    out[len] = '\0';
    return len;
}

void aic_rt_print_float(double x) {
    char buf[AIC_RT_FLOAT_TEXT_MAX + 1];
    size_t len = aic_rt_float_text(x, 0, buf);
    buf[len++] = '\n';
    aic_rt_mock_write_stdout(buf, len);
    if (!aic_rt_mock_no_real_io()) {
        fwrite(buf, 1, len, stdout);
    }
}

void aic_rt_print_str(const char* ptr, int64_t len, int64_t cap) {
    (void)cap;
    const char* out_ptr = ptr;
    size_t out_len = 0;
    if (ptr == NULL) {
        out_ptr = "<null>";
        out_len = 6;
    } else if (len < 0) {
        out_ptr = "<invalid-string>";
        out_len = 16;
    } else {
        out_len = (size_t)len;
    }
    aic_rt_mock_write_stdout(out_ptr, out_len);
    if (!aic_rt_mock_no_real_io()) {
        fwrite(out_ptr, 1, out_len, stdout);
    }
}

static int aic_rt_io_is_space(unsigned char ch) {
    return ch == ' ' || ch == '\t' || ch == '\n' || ch == '\r' || ch == '\f' || ch == '\v';
}

static size_t aic_rt_io_utf8_char_width(unsigned char lead) {
    if ((lead & 0x80) == 0x00) {
        return 1;
    }
    if ((lead & 0xE0) == 0xC0) {
        return 2;
    }
    if ((lead & 0xF0) == 0xE0) {
        return 3;
    }
    if ((lead & 0xF8) == 0xF0) {
        return 4;
    }
    return 0;
}

/* The caller holds the lock of `stdin`. */
static int64_t aic_rt_read_stdin_line(char** out_ptr, int64_t* out_len) {
    /* A short line needs only its final, owned allocation. EOF needs none. */
    char short_line[128];
    size_t cap = sizeof(short_line);
    char* line = short_line;

    size_t len = 0;
    int ch = EOF;
    while ((ch = aic_rt_file_next(stdin)) != EOF) {
        if (ch == '\n') {
            break;
        }
        if (ch == '\r') {
            int next = aic_rt_file_next(stdin);
            if (next != '\n' && next != EOF) {
                ungetc(next, stdin);
            }
            break;
        }
        if (len == cap) {
            if (cap > (SIZE_MAX - 1) / 2) {
                if (line != short_line) {
                    free(line);
                }
                return 3;
            }
            cap *= 2;
            if (line == short_line) {
                line = (char*)malloc(cap + 1);
                memcpy(line, short_line, len);
            } else {
                line = (char*)realloc(line, cap + 1);
            }
        }
        line[len++] = (char)ch;
    }

    if (ch == EOF && ferror(stdin)) {
        clearerr(stdin);
        if (line != short_line) {
            free(line);
        }
        return 3;
    }
    if (ch == EOF && len == 0) {
        return 1;
    }

    if (out_ptr != NULL) {
        if (line == short_line) {
            line = (char*)malloc(len + 1);
            memcpy(line, short_line, len);
        }
        line[len] = '\0';
        *out_ptr = line;
    } else if (line != short_line) {
        free(line);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)len;
    }
    return 0;
}

int64_t aic_rt_read_line(char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }

    int64_t mock_rc = aic_rt_mock_read_line(out_ptr, out_len);
    if (mock_rc != 1) {
        return mock_rc;
    }
    if (aic_rt_mock_no_real_io()) {
        return 1;
    }

    /* One line belongs to one reader. */
    aic_rt_file_lock(stdin);
    int64_t result = aic_rt_read_stdin_line(out_ptr, out_len);
    aic_rt_file_unlock(stdin);
    return result;
}

int64_t aic_rt_read_int(int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }

    char* line = NULL;
    int64_t line_len = 0;
    int64_t line_err = aic_rt_read_line(&line, &line_len);
    if (line_err != 0) {
        return line_err;
    }
    if (line == NULL) {
        return 2;
    }

    char* start = line;
    while (*start != '\0' && aic_rt_io_is_space((unsigned char)*start)) {
        start += 1;
    }
    if (*start == '\0') {
        free(line);
        return 2;
    }

    errno = 0;
    char* tail = NULL;
    intmax_t parsed = strtoimax(start, &tail, 10);
    if (tail == start || errno == ERANGE || parsed < INT64_MIN || parsed > INT64_MAX) {
        free(line);
        return 2;
    }
    while (tail != NULL && *tail != '\0' && aic_rt_io_is_space((unsigned char)*tail)) {
        tail += 1;
    }
    if (tail == NULL || *tail != '\0') {
        free(line);
        return 2;
    }

    if (out_value != NULL) {
        *out_value = (int64_t)parsed;
    }
    free(line);
    return 0;
}

int64_t aic_rt_read_char(char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }

    char* line = NULL;
    int64_t line_len = 0;
    int64_t line_err = aic_rt_read_line(&line, &line_len);
    if (line_err != 0) {
        return line_err;
    }
    if (line == NULL || line_len <= 0) {
        free(line);
        return 2;
    }

    size_t n = (size_t)line_len;
    if ((int64_t)n != line_len || n == 0) {
        free(line);
        return 2;
    }
    const unsigned char* bytes = (const unsigned char*)line;
    size_t width = aic_rt_io_utf8_char_width(bytes[0]);
    if (width == 0 || width != n) {
        free(line);
        return 2;
    }
    for (size_t i = 1; i < width; ++i) {
        if ((bytes[i] & 0xC0) != 0x80) {
            free(line);
            return 2;
        }
    }

    uint64_t codepoint = 0;
    if (width == 1) {
        codepoint = bytes[0];
        if (codepoint > 0x7F) {
            free(line);
            return 2;
        }
    } else if (width == 2) {
        codepoint = ((uint64_t)(bytes[0] & 0x1F) << 6) |
            (uint64_t)(bytes[1] & 0x3F);
        if (codepoint < 0x80 || codepoint > 0x7FF) {
            free(line);
            return 2;
        }
    } else if (width == 3) {
        codepoint = ((uint64_t)(bytes[0] & 0x0F) << 12) |
            ((uint64_t)(bytes[1] & 0x3F) << 6) |
            (uint64_t)(bytes[2] & 0x3F);
        if (codepoint < 0x800 || (codepoint >= 0xD800 && codepoint <= 0xDFFF)) {
            free(line);
            return 2;
        }
    } else {
        codepoint = ((uint64_t)(bytes[0] & 0x07) << 18) |
            ((uint64_t)(bytes[1] & 0x3F) << 12) |
            ((uint64_t)(bytes[2] & 0x3F) << 6) |
            (uint64_t)(bytes[3] & 0x3F);
        if (codepoint < 0x10000 || codepoint > 0x10FFFF) {
            free(line);
            return 2;
        }
    }

    char* out = (char*)malloc(width + 1);
    memcpy(out, line, width);
    out[width] = '\0';
    free(line);

    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)width;
    }
    return 0;
}

int64_t aic_rt_prompt(
    const char* message_ptr,
    int64_t message_len,
    int64_t message_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)message_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (message_len < 0 || (message_len > 0 && message_ptr == NULL)) {
        return 2;
    }
    if (message_len > 0) {
        size_t target = (size_t)message_len;
        aic_rt_mock_write_stdout(message_ptr, target);
        if (!aic_rt_mock_no_real_io()) {
            size_t written = fwrite(message_ptr, 1, target, stdout);
            if (written != target) {
                return 3;
            }
        }
    }
    if (!aic_rt_mock_no_real_io() && fflush(stdout) != 0) {
        return 3;
    }
    return aic_rt_read_line(out_ptr, out_len);
}

void aic_rt_eprint_str(const char* ptr, int64_t len, int64_t cap) {
    (void)cap;
    const char* out_ptr = ptr;
    size_t out_len = 0;
    if (ptr == NULL) {
        out_ptr = "<null>";
        out_len = 6;
    } else if (len < 0) {
        out_ptr = "<invalid-string>";
        out_len = 16;
    } else {
        out_len = (size_t)len;
    }
    aic_rt_mock_write_stderr(out_ptr, out_len);
    if (!aic_rt_mock_no_real_io()) {
        fwrite(out_ptr, 1, out_len, stderr);
    }
}

void aic_rt_eprint_int(int64_t x) {
    char buf[AIC_RT_INT_TEXT_MAX];
    char* end = buf + sizeof(buf);
    char* text = aic_rt_i64_text(x, end);
    size_t len = (size_t)(end - text);
    aic_rt_mock_write_stderr(text, len);
    if (!aic_rt_mock_no_real_io()) {
        fwrite(text, 1, len, stderr);
    }
}

void aic_rt_println_str(const char* ptr, int64_t len, int64_t cap) {
    (void)cap;
    const char* out_ptr = ptr;
    size_t out_len = 0;
    if (ptr == NULL) {
        out_ptr = "<null>";
        out_len = 6;
    } else if (len < 0) {
        out_ptr = "<invalid-string>";
        out_len = 16;
    } else {
        out_len = (size_t)len;
    }
    aic_rt_mock_write_stdout(out_ptr, out_len);
    aic_rt_mock_write_stdout("\n", 1);
    if (!aic_rt_mock_no_real_io()) {
        aic_rt_file_lock(stdout);
        fwrite(out_ptr, 1, out_len, stdout);
        fputc('\n', stdout);
        aic_rt_file_unlock(stdout);
    }
}

/* The values of a property for `aic test`, which reads them from the real standard output.
   So this is the only output that the test isolation lets through. */
void aic_rt_test_report(const char* ptr, int64_t len, int64_t cap) {
    (void)cap;
    if (ptr == NULL || len <= 0) {
        return;
    }
    aic_rt_file_lock(stdout);
    fwrite(ptr, 1, (size_t)len, stdout);
    aic_rt_file_unlock(stdout);
}

void aic_rt_println_int(int64_t x) {
    char buf[AIC_RT_INT_TEXT_MAX];
    char* end = buf + sizeof(buf);
    *--end = '\n';
    char* text = aic_rt_i64_text(x, end);
    size_t len = (size_t)(end - text) + 1;
    aic_rt_mock_write_stdout(text, len);
    if (!aic_rt_mock_no_real_io()) {
        fwrite(text, 1, len, stdout);
    }
}

void aic_rt_print_bool(int64_t value) {
    const char* text = value != 0 ? "true" : "false";
    size_t len = value != 0 ? 4 : 5;
    aic_rt_mock_write_stdout(text, len);
    if (!aic_rt_mock_no_real_io()) {
        fwrite(text, 1, len, stdout);
    }
}

void aic_rt_println_bool(int64_t value) {
    const char* text = value != 0 ? "true\n" : "false\n";
    size_t len = value != 0 ? 5 : 6;
    aic_rt_mock_write_stdout(text, len);
    if (!aic_rt_mock_no_real_io()) {
        fwrite(text, 1, len, stdout);
    }
}

/* `stream` is 0, 1 or 2, as the numbers of the system. A test without real input and output has
 * no terminal, and neither has input that the test wrote. */
int64_t aic_rt_io_is_terminal(int64_t stream) {
    if (stream < 0 || stream > 2 || aic_rt_mock_no_real_io()) {
        return 0;
    }
    if (stream == 0) {
        (void)pthread_mutex_lock(&aic_rt_mock_lock);
        aic_rt_mock_load_stdin_from_env_locked();
        int is_written = aic_rt_mock_stdin_initialized;
        (void)pthread_mutex_unlock(&aic_rt_mock_lock);
        if (is_written) {
            return 0;
        }
    }
#ifdef _WIN32
    return _isatty((int)stream) != 0;
#else
    return isatty((int)stream) == 1;
#endif
}

void aic_rt_flush_stdout(void) {
    if (!aic_rt_mock_no_real_io()) {
        fflush(stdout);
    }
}

void aic_rt_flush_stderr(void) {
    if (!aic_rt_mock_no_real_io()) {
        fflush(stderr);
    }
}

int64_t aic_rt_vec_len(unsigned char* ptr, int64_t len, int64_t cap) {
    (void)ptr;
    (void)cap;
    if (len < 0) {
        return 0;
    }
    return len;
}

int64_t aic_rt_vec_cap(unsigned char* ptr, int64_t len, int64_t cap) {
    (void)ptr;
    (void)len;
    if (cap < 0) {
        return 0;
    }
    return cap;
}

static int aic_rt_vec_checked_non_negative_long(int64_t value, size_t* out_value) {
    if (out_value == NULL || value < 0) {
        return 0;
    }
    size_t n = (size_t)value;
    if ((int64_t)n != value) {
        return 0;
    }
    *out_value = n;
    return 1;
}

/* The `cap` word of a Vec value holds the capacity in its low bits and the
 * number of skipped front elements above them (see "Vec value semantics"). */
#define AIC_RT_VEC_CAP_BITS 40
#define AIC_RT_VEC_CAP_MASK ((INT64_C(1) << AIC_RT_VEC_CAP_BITS) - 1)
#define AIC_RT_VEC_MAX_OFFSET ((size_t)((INT64_C(1) << 22) - 1))

static int aic_rt_vec_validate_parts(
    const unsigned char* ptr,
    int64_t len,
    int64_t cap,
    size_t* out_len,
    size_t* out_cap
) {
    size_t len_n = 0;
    size_t cap_n = 0;
    if (cap < 0 ||
        !aic_rt_vec_checked_non_negative_long(len, &len_n) ||
        !aic_rt_vec_checked_non_negative_long(cap & AIC_RT_VEC_CAP_MASK, &cap_n)) {
        return 0;
    }
    if (len_n > cap_n) {
        return 0;
    }
    if (cap_n > 0 && ptr == NULL) {
        return 0;
    }
    if (out_len != NULL) {
        *out_len = len_n;
    }
    if (out_cap != NULL) {
        *out_cap = cap_n;
    }
    return 1;
}

static void aic_rt_vec_set_empty(unsigned char** out_ptr, int64_t* out_len, int64_t* out_cap) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (out_cap != NULL) {
        *out_cap = 0;
    }
}

/*
 * Vec value semantics.
 *
 * A Vec value is {ptr, len, cap}; copying the value shares the buffer and adds
 * a reference to it. No operation may change bytes that another Vec value can
 * read, so a shared buffer is never written below the length of a value that
 * refers to it.
 *
 * The buffer's header records `committed`, the number of initialized slots,
 * which is also the largest length any value has claimed (the frontier). A
 * value whose length reaches the frontier may write the slots after it, which
 * no other value can read, and claim them, so appending is amortized O(1) even
 * when the buffer is shared. Every other change writes in place when the
 * caller holds the only reference, and goes to a copy otherwise. A buffer that
 * several threads can see never changes: an append goes to a copy as well.
 *
 * An element can hold a Vec of its own type: a closure that captures one, or
 * `struct State { past: Vec[State] }`. Appended in place to that same buffer, it would make the buffer
 * own itself, and nothing would free it. For such element types the generated
 * code marks a buffer (AIC_RT_VEC_HELD) before a heap block refers to it: a
 * closure environment, a `dyn` box, a Box or an element of a Vec. An append to a
 * shared buffer with the mark goes to a copy. A buffer without it is only
 * referred to by locals, so no element can lead to it. The mark goes away when
 * a value with the only reference changes its length.
 *
 * The mark AIC_RT_VEC_GIVEN says that a walk has given the elements shared counts
 * (see "Values that leave their thread"), and counts the slots at the end that are
 * newer. Other changed slots are in the list `aic_rt_vec_changes` of the thread that
 * has the buffer. Whoever moves elements to other slots removes the mark first with
 * aic_rt_vec_forget_given, and the next walk goes through all of them.
 *
 * The buffer owns its initialized elements: they are released with it. An
 * element that a value dropped from a shared buffer (`pop`, `remove_at`) stays
 * in the buffer until the buffer is freed or the slot is reused.
 *
 * Dropping the first element gives a view that starts one element later. The
 * view keeps its reference to the whole buffer; the number of skipped elements
 * is stored in the upper bits of `cap`, so the start of the buffer can be found
 * again.
 */
typedef struct {
    unsigned char* ptr;
    int64_t len;
    int64_t cap;
} AicVecValue;

typedef struct {
    unsigned char* ptr;  /* first element of the value */
    unsigned char* base; /* start of the buffer, NULL when there is none */
    size_t len;
    size_t cap;    /* slots from `ptr` to the end of the buffer */
    size_t offset; /* slots from `base` to `ptr` */
    size_t elem;
#ifdef AIC_RT_COUNT_MEMORY
    int gets_elements; /* another buffer is for more elements, see aic_rt_growth_moves */
#endif
} AicVecParts;

static int64_t aic_rt_vec_pack_cap(size_t cap, size_t offset) {
    return (int64_t)(((uint64_t)offset << AIC_RT_VEC_CAP_BITS) | (uint64_t)cap);
}

static unsigned char* aic_rt_vec_base(const unsigned char* ptr, int64_t cap, size_t elem_size) {
    if (ptr == NULL || cap < 0) {
        return NULL;
    }
    size_t offset = (size_t)((uint64_t)cap >> AIC_RT_VEC_CAP_BITS);
    return (unsigned char*)(uintptr_t)ptr - offset * elem_size;
}

/* Reads a value from the io slots. An invalid value becomes the empty Vec. */
static int aic_rt_vec_load(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t elem_size,
    AicVecParts* out
) {
    memset(out, 0, sizeof(*out));
    if (io_ptr == NULL || io_len == NULL || io_cap == NULL ||
        !aic_rt_vec_checked_non_negative_long(elem_size, &out->elem) ||
        out->elem == 0) {
        return 0;
    }
    if (!aic_rt_vec_validate_parts(*io_ptr, *io_len, *io_cap, &out->len, &out->cap) ||
        out->len > SIZE_MAX / out->elem) {
        aic_rt_vec_set_empty(io_ptr, io_len, io_cap);
        out->len = 0;
        out->cap = 0;
        return 1;
    }
    out->ptr = *io_ptr;
    out->base = aic_rt_vec_base(*io_ptr, *io_cap, out->elem);
    out->offset = out->ptr == NULL ? 0 : (size_t)(out->ptr - out->base) / out->elem;
    return 1;
}

/* Writes a value back. */
static AIC_RT_INLINE void aic_rt_vec_store(
    const AicVecParts* value,
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap
) {
    *io_ptr = value->ptr;
    *io_len = (int64_t)value->len;
    *io_cap = aic_rt_vec_pack_cap(value->cap, value->offset);
}

typedef struct {
    const AicVecParts* value;
    unsigned char** io_ptr;
    int64_t* io_len;
    int64_t* io_cap;
} AicVecChange;

static AIC_RT_INLINE void aic_rt_vec_change_end(const AicVecChange* change) {
    aic_rt_vec_store(change->value, change->io_ptr, change->io_len, change->io_cap);
}

/* The function changes `value`, which came from the io slots. They get it back at
 * the end of the function, also after a panic in a `drop` method. So `value` has
 * to be in order before each release. */
#define AIC_RT_CHANGE_VEC(value, io_ptr, io_len, io_cap) \
    const AicVecChange change AIC_RT_ON_EXIT(aic_rt_vec_change_end) = { \
        &(value), io_ptr, io_len, io_cap \
    }

static void aic_rt_vec_elem_release(const AicRtElemOps* ops, unsigned char* slot) {
    if (ops != NULL && ops->release != NULL) {
        ops->release(slot);
    }
}

/* Releases `count` elements that no value can read any more. */
static void aic_rt_vec_elems_release(
    const AicRtElemOps* ops,
    unsigned char* first,
    int64_t count,
    size_t elem_size
) {
    if (ops != NULL && ops->release != NULL) {
        AicRtElemsLeft left AIC_RT_ON_EXIT(aic_rt_elems_left_release) = {
            ops, elem_size, first, count
        };
        aic_rt_elems_left_release(&left);
    }
}

/* An element that a function owns until it puts it into a container. The end of the
 * function releases it, also after a panic, unless `ops` is NULL then. */
typedef struct {
    const AicRtElemOps* ops;
    unsigned char* slot;
} AicRtOwnedElem;

static AIC_RT_INLINE void aic_rt_owned_elem_release(AicRtOwnedElem* elem) {
    aic_rt_vec_elem_release(elem->ops, elem->slot);
}

#define AIC_RT_OWN_ELEM(name, ops, slot) \
    AicRtOwnedElem name AIC_RT_ON_EXIT(aic_rt_owned_elem_release) = { \
        ops, (unsigned char*)(uintptr_t)(slot) \
    }

static void aic_rt_swap(unsigned char* left, unsigned char* right, size_t size) {
    for (size_t i = 0; i < size; ++i) {
        unsigned char byte = left[i];
        left[i] = right[i];
        right[i] = byte;
    }
}

static void aic_rt_vec_elems_retain(
    const AicRtElemOps* ops,
    unsigned char* first,
    size_t count,
    size_t elem_size
) {
    if (ops == NULL || ops->retain == NULL) {
        return;
    }
    for (size_t i = 0; i < count; ++i) {
        ops->retain(first + i * elem_size);
    }
}

/* Copies `count` elements to `out`, for a second buffer. When an element has one owner,
 * such as a map, the two buffers own it together: either of them can go first. */
static void aic_rt_vec_elems_copy(
    const AicRtElemOps* ops,
    unsigned char* out,
    const unsigned char* src,
    size_t count,
    size_t elem_size
) {
    if (ops == NULL || ops->share == NULL || ops->ordered == 0) {
        aic_rt_copy_value(out, src, count * elem_size);
        aic_rt_vec_elems_retain(ops, out, count, elem_size);
        return;
    }
    for (size_t i = 0; i < count; ++i) {
        ops->share(out + i * elem_size, (unsigned char*)(uintptr_t)src + i * elem_size);
    }
}

static void aic_rt_vec_elem_hold(const AicRtElemOps* ops, const unsigned char* value_ptr) {
    if (ops != NULL && ops->hold != NULL) {
        ops->hold((unsigned char*)(uintptr_t)value_ptr);
    }
}

/* Releases the initialized slots after the value's last element. Only the
 * holder of the sole reference may do this: no value can read those slots. */
static void aic_rt_vec_trim_tail(const AicVecParts* value, const AicRtElemOps* ops) {
    AicRtBlock* block = aic_rt_block_of(value->base);
    int64_t end = (int64_t)(value->offset + value->len);
    int64_t committed = aic_rt_vec_committed(block);
    aic_rt_vec_set_committed(block, end);
    if (committed > end) {
        aic_rt_vec_elems_release(
            ops,
            value->base + (size_t)end * value->elem,
            committed - end,
            value->elem
        );
    }
}

static void aic_rt_vec_drop_buffer(
    unsigned char* base,
    size_t elem_size,
    const AicRtElemOps* ops
) {
    if (base != NULL) {
        int ordered = ops != NULL && ops->ordered != 0;
        aic_rt_block_drop_reference(base, NULL, ops, elem_size, ordered);
    }
}

/* A reference to a Vec buffer that ends with the function, unless `base` is NULL then. */
typedef struct {
    unsigned char* base;
    size_t elem;
    const AicRtElemOps* ops;
} AicRtOwnedBuffer;

static void aic_rt_owned_buffer_release(const AicRtOwnedBuffer* buffer) {
    aic_rt_vec_drop_buffer(buffer->base, buffer->elem, buffer->ops);
}

static size_t aic_rt_vec_grown_capacity(size_t current, size_t need) {
    size_t next_cap = current < 4 ? 4 : current;
    while (next_cap < need) {
        if (next_cap > (size_t)AIC_RT_VEC_CAP_MASK / 2) {
            return need;
        }
        next_cap *= 2;
    }
    return next_cap;
}

/* Whether a Vec can have a buffer of `cap` slots. No object may have more than
 * PTRDIFF_MAX bytes. */
static int aic_rt_vec_capacity_exists(size_t cap, size_t elem_size) {
    return cap <= (size_t)AIC_RT_VEC_CAP_MASK && cap <= (size_t)PTRDIFF_MAX / elem_size;
}

/* Allocates a buffer of `cap` slots, none of them initialized. */
static unsigned char* aic_rt_vec_alloc_buffer(size_t cap, size_t elem_size) {
    if (!aic_rt_vec_capacity_exists(cap, elem_size)) {
        aic_rt_out_of_memory(cap, elem_size);
    }
    return (unsigned char*)malloc(cap * elem_size);
}

/* Puts copies of the first `keep` elements at `src` into the new buffer `out`. */
static void aic_rt_vec_fill_buffer(
    unsigned char* out,
    const unsigned char* src,
    size_t keep,
    size_t elem_size,
    const AicRtElemOps* ops
) {
    if (keep > 0 && src != NULL) {
        aic_rt_vec_elems_copy(ops, out, src, keep, elem_size);
    }
    aic_rt_block_of(out)->meta.committed = (int64_t)keep;
}

/* Allocates a buffer of `cap` slots that starts with copies of the first
 * `keep` elements at `src`. */
static unsigned char* aic_rt_vec_copy_buffer(
    const unsigned char* src,
    size_t keep,
    size_t cap,
    size_t elem_size,
    const AicRtElemOps* ops
) {
    unsigned char* out = aic_rt_vec_alloc_buffer(cap, elem_size);
    aic_rt_vec_fill_buffer(out, src, keep, elem_size, ops);
    aic_rt_count_copy(keep * elem_size);
    return out;
}

/* From this size, `realloc` gives a growing buffer more pages, or moves its pages. So
 * the old and the new buffer do not need memory at the same time. A smaller buffer
 * moves anyway, and `realloc` only adds work. The leak check has no limit, so that it
 * sees more. */
#ifdef AIC_RT_CHECK_LEAKS
#define AIC_RT_VEC_RESIZE_BYTES 0
#else
#define AIC_RT_VEC_RESIZE_BYTES (16 * 1024)
#endif

#ifdef AIC_RT_COUNT_MEMORY
/* The program adds elements to the value, or asks for room for them. Another buffer from
 * here on is a growth. A write to an element and a removal can need one too, and do not
 * say this. */
static void aic_rt_growth_starts(AicVecParts* value) {
    value->gets_elements = 1;
}

/* Why aic_rt_vec_can_resize says no to a value with the only reference and with elements to
 * move. The order is the one of its conditions, and the first reason counts. */
static AicRtGrowth aic_rt_growth_reason(const AicVecParts* value) {
    const AicRtBlock* block = aic_rt_block_of(value->base);
    if (value->cap * value->elem < AIC_RT_VEC_RESIZE_BYTES) {
        return AIC_RT_GROWTH_SMALL;
    }
    if (value->offset != 0) {
        return AIC_RT_GROWTH_SKIPPED;
    }
    if (aic_rt_vec_committed(block) != (int64_t)value->len) {
        return AIC_RT_GROWTH_BEHIND;
    }
    if ((block->meta.committed & AIC_RT_VEC_GIVEN) != 0) {
        return AIC_RT_GROWTH_GIVEN;
    }
    return (block->meta.committed & AIC_RT_VEC_HELD) != 0 ? AIC_RT_GROWTH_HELD
                                                          : AIC_RT_GROWTH_EMPTY;
}

/* The value, which is as before, gets a new buffer with `cap` slots. */
static void aic_rt_growth_moves(const AicVecParts* value, size_t cap, int unique) {
    if (!value->gets_elements) {
        return;
    }
    size_t used = value->len * value->elem;
    if (value->base == NULL) {
        aic_rt_growth_request(AIC_RT_GROWTH_FIRST, cap, cap * value->elem);
    } else if (unique) {
        aic_rt_growth_request(AIC_RT_GROWTH_TRANSFER, cap, cap * value->elem);
        aic_rt_growth_add(AIC_RT_GROWTH_TRANSFER_BYTES, used);
        aic_rt_growth_add(aic_rt_growth_reason(value), 1);
    } else {
        aic_rt_growth_request(AIC_RT_GROWTH_SHARED, cap, cap * value->elem);
        aic_rt_growth_add(AIC_RT_GROWTH_SHARED_BYTES, used);
    }
}

/* The allocator gave the buffer room for `cap` slots. */
static void aic_rt_growth_resized(const AicVecParts* value, size_t cap, int has_same_address) {
    aic_rt_growth_request(AIC_RT_GROWTH_RESIZE, cap, cap * value->elem);
    aic_rt_growth_add(
        has_same_address ? AIC_RT_GROWTH_SAME_ADDRESS : AIC_RT_GROWTH_NEW_ADDRESS, 1
    );
}
#else
#define aic_rt_growth_starts(value) ((void)0)
#define aic_rt_growth_moves(value, cap, unique) ((void)0)
#endif

/* Whether `realloc` can give the buffer room for `cap` elements. The caller holds the
 * only reference.
 *
 * `committed` counts the slots before and after the value too, and has the marks in its
 * upper bits. So it is equal to `len` only when the buffer holds nothing else, and
 * no list of changed slots has its address (see AIC_RT_VEC_GIVEN). Half of the slots
 * are in use, because `realloc` copies the others too. */
static int aic_rt_vec_can_resize(const AicVecParts* value, size_t cap) {
    return cap > value->cap && value->cap * value->elem >= AIC_RT_VEC_RESIZE_BYTES &&
        aic_rt_block_of(value->base)->meta.committed == (int64_t)value->len &&
        value->len >= value->cap / 2;
}

/* Gives the buffer room for `cap` elements. They stay in their slots, and nothing is
 * retained or released. Returns 0 when there is no memory, and then the value is as
 * before. */
static int aic_rt_vec_try_resize(AicVecParts* value, size_t cap) {
    size_t bytes = cap * value->elem;
#ifdef AIC_RT_CHECK_LEAKS
    /* The buffer moves each time, so the check finds every use of the old one. */
    unsigned char* out = (unsigned char*)aic_rt_try_malloc(bytes);
    if (out == NULL) {
        return 0;
    }
    memcpy(out, value->base, value->len * value->elem);
    *aic_rt_block_of(out) = *aic_rt_block_of(value->base);
    free(value->base);
#else
#ifdef AIC_RT_COUNT_MEMORY
    uintptr_t before = (uintptr_t)aic_rt_block_of(value->base);
#endif
    AicRtBlock* block = (AicRtBlock*)aic_rt_sys_try_realloc(
        aic_rt_block_of(value->base),
        AIC_RT_BLOCK_HEADER + bytes
    );
    if (block == NULL) {
        return 0;
    }
    unsigned char* out = (unsigned char*)(block + 1);
#ifdef AIC_RT_COUNT_MEMORY
    aic_rt_growth_resized(value, cap, (uintptr_t)block == before);
#endif
    aic_rt_count(AIC_RT_OP_REALLOCATE, 1);
    aic_rt_count(AIC_RT_OP_REALLOCATE_BYTES, bytes);
    aic_rt_count(AIC_RT_OP_FREE, 1);
#endif
    value->ptr = out;
    value->base = out;
    value->cap = cap;
    return 1;
}

/* Gives the value the new buffer `out` with `cap` slots. The elements move there
 * when the caller holds the only reference to the old buffer, and are copied
 * when not. The release of the old buffer can run `drop` methods, so it comes
 * last. */
static void aic_rt_vec_move_into(
    AicVecParts* value,
    unsigned char* out,
    size_t cap,
    int unique,
    const AicRtElemOps* ops
) {
    unsigned char* before = value->base;
    aic_rt_growth_moves(value, cap, unique);
    aic_rt_vec_fill_buffer(out, value->ptr, value->len, value->elem, unique ? NULL : ops);
    if (unique) {
        aic_rt_count_as_reallocate(cap * value->elem, 1);
        AicRtBlock* block = aic_rt_block_of(before);
        aic_rt_vec_forget_given(block);
        if (aic_rt_vec_committed(block) == (int64_t)(value->offset + value->len)) {
            /* The elements moved; only skipped ones are left in the old buffer. */
            block->meta.committed = (int64_t)value->offset;
        } else {
            /* There are more behind them. A zeroed slot holds nothing. */
            memset(value->ptr, 0, value->len * value->elem);
        }
    } else if (before != NULL) {
        aic_rt_count(AIC_RT_OP_DETACH, 1);
        aic_rt_count_copy(value->len * value->elem);
    }
    value->ptr = out;
    value->base = out;
    value->cap = cap;
    value->offset = 0;
    aic_rt_vec_drop_buffer(before, value->elem, ops);
}

static AIC_RT_NOINLINE void aic_rt_vec_move_to(AicVecParts* value, size_t cap, const AicRtElemOps* ops) {
    int unique = value->base != NULL && aic_rt_own(value->base);
    if (unique && aic_rt_vec_can_resize(value, cap)) {
        if (!aic_rt_vec_capacity_exists(cap, value->elem) || !aic_rt_vec_try_resize(value, cap)) {
            aic_rt_out_of_memory(cap, value->elem);
        }
        return;
    }
    aic_rt_vec_move_into(value, aic_rt_vec_alloc_buffer(cap, value->elem), cap, unique, ops);
}

/* Turns the caller's reference to `value` into sole ownership of a buffer with
 * at least `min_cap` slots after `value->ptr`, holding the value's elements and
 * nothing after them. */
static AIC_RT_INLINE void aic_rt_vec_take(
    AicVecParts* value,
    size_t min_cap,
    const AicRtElemOps* ops
) {
    if (min_cap <= value->cap && value->base != NULL && aic_rt_own(value->base)) {
        aic_rt_vec_trim_tail(value, ops);
        return;
    }
    aic_rt_vec_move_to(value, min_cap > value->cap ? min_cap : value->cap, ops);
}

/* A removal gives back the room of buffers of this many bytes and more. */
#define AIC_RT_VEC_LARGE_BYTES 1024

/* Prepares a removal that leaves the removed element in the buffer, and returns
 * whether the caller holds the only reference to it. When another value reads
 * the buffer and the elements hold a channel or a lock, the value gets a buffer
 * of its own first. In the common one, the element would stay for as long as the
 * value that no longer has it. */
static int aic_rt_vec_start_removal(AicVecParts* value, const AicRtElemOps* ops) {
    if (aic_rt_own(value->base)) {
        return 1;
    }
    if (ops == NULL || ops->ordered != AIC_RT_ELEM_LEAVES) {
        return 0;
    }
    aic_rt_vec_take(value, value->cap, ops);
    return 1;
}

/* The end of a removal. When the value uses less than a quarter of a large buffer
 * that no other value reads, its elements move to a buffer with room for twice as
 * many. They move again after as many pushes, or after half of them went, so a
 * removal costs O(1) on average. */
static void aic_rt_vec_end_removal(AicVecParts* value, const AicRtElemOps* ops) {
    size_t slots = value->offset + value->cap;
    size_t cap = value->len < 2 ? 4 : value->len * 2;
    if (value->len < slots / 4 && cap <= slots / 2 &&
        slots * value->elem >= AIC_RT_VEC_LARGE_BYTES && aic_rt_own(value->base)) {
        aic_rt_vec_move_to(value, cap, ops);
    }
}

/* Returns a buffer whose slots [len, need) after the value's elements the
 * caller must write now, and gives the caller a new reference to it: the
 * value's own buffer when those slots are free, otherwise a copy. The caller's
 * reference to `value` is only borrowed. Every copy of the value was counted, so
 * a count of one proves that no other value reads the buffer. */
static void aic_rt_vec_extend(AicVecParts* value, size_t need, const AicRtElemOps* ops) {
    if (value->base != NULL && need <= value->cap) {
        AicRtBlock* block = aic_rt_block_checked(value->base, "append");
        int64_t end = (int64_t)(value->offset + value->len);
        int64_t count = aic_rt_block_count(block);
        /* Another thread can read the buffer, or append to it as well. */
        int is_shared = count < AIC_RT_COUNT_STATIC;
        aic_rt_count(AIC_RT_OP_CHECK_UNIQUE, 1);
        aic_rt_count(AIC_RT_OP_CHECK_UNIQUE_YES, count == 1);
        if (aic_rt_vec_committed(block) != end && count == 1) {
            aic_rt_vec_trim_tail(value, ops);
        }
        /* A buffer with the mark HELD is not equal to `end`. */
        if (!is_shared && (block->meta.committed & ~AIC_RT_VEC_GIVEN) == end) {
            aic_rt_vec_set_committed(block, (int64_t)(value->offset + need));
            aic_rt_retain(value->base);
            return;
        }
    }
    size_t next_cap =
        aic_rt_vec_grown_capacity(value->cap > value->len ? value->cap : value->len, need);
    aic_rt_growth_starts(value);
    aic_rt_growth_moves(value, next_cap, 0);
    unsigned char* out =
        aic_rt_vec_copy_buffer(value->ptr, value->len, next_cap, value->elem, ops);
    aic_rt_block_of(out)->meta.committed = (int64_t)need;
    value->ptr = out;
    value->base = out;
    value->cap = next_cap;
    value->offset = 0;
}

/* Extends the buffer of the value, if it has the room and holds nothing after the value.
 * Other values of this thread can read the buffer, because they end before the new slots. That
 * is the rule of `aic_rt_vec_extend`, without a new reference in place of the old one. */
static AIC_RT_INLINE int aic_rt_vec_extend_in_place(const AicVecParts* value, size_t need) {
    if (value->base == NULL || need > value->cap) {
        return 0;
    }
    AicRtBlock* block = aic_rt_block_of(value->base);
    int64_t end = (int64_t)(value->offset + value->len);
    if (aic_rt_own(value->base) ? aic_rt_vec_committed(block) != end
                                : aic_rt_block_count(block) <= 1 ||
                (block->meta.committed & ~AIC_RT_VEC_GIVEN) != end) {
        return 0;
    }
    aic_rt_vec_set_committed(block, (int64_t)(value->offset + need));
    return 1;
}

/* Like aic_rt_vec_extend, but takes over the caller's reference to `value`: a
 * buffer that nobody else reads is extended or moved without touching the
 * counts of its elements. */
static void aic_rt_vec_extend_owned(AicVecParts* value, size_t need, const AicRtElemOps* ops) {
    unsigned char* base = value->base;
    if (aic_rt_vec_extend_in_place(value, need)) {
        return;
    }
    if (base != NULL && aic_rt_own(base)) {
        /* A queue can have enough room before the view. Reuse it only after
         * skipping at least half as many slots as we move, so repeated pushes
         * cost constant time on average. A skipped slot can still hold an
         * element if the buffer used to be shared. Leave observable releases,
         * marks and elements behind the view to the ordinary path. */
        if (need > value->cap && need <= value->offset + value->cap &&
            value->offset >= (value->len + 1) / 2 && (ops == NULL || !ops->ordered) &&
            aic_rt_block_of(base)->meta.committed == (int64_t)(value->offset + value->len)) {
            aic_rt_vec_elems_release(ops, base, (int64_t)value->offset, value->elem);
            memmove(value->base, value->ptr, value->len * value->elem);
            aic_rt_count_copy(value->len * value->elem);
            value->ptr = base;
            value->cap += value->offset;
            value->offset = 0;
            aic_rt_block_of(base)->meta.committed = (int64_t)need;
            return;
        }
        size_t min_cap =
            need <= value->cap ? value->cap : aic_rt_vec_grown_capacity(value->cap, need);
        aic_rt_growth_starts(value);
        aic_rt_vec_take(value, min_cap, ops);
        aic_rt_vec_set_committed(aic_rt_block_of(value->base), (int64_t)(value->offset + need));
        return;
    }
    aic_rt_vec_extend(value, need, ops);
    if (base != NULL && value->base != base) {
        aic_rt_count(AIC_RT_OP_DETACH, 1);
        /* Another thread can have dropped its reference in the meantime. Then this
         * is the last one, and a `drop` method can panic before the caller has
         * written the slots. A zeroed slot holds nothing. */
        memset(value->ptr + value->len * value->elem, 0, (need - value->len) * value->elem);
    }
    aic_rt_vec_drop_buffer(base, value->elem, ops);
}

/* Adds a reference to a Vec value's buffer. */
void aic_rt_vec_retain(const unsigned char* ptr, int64_t cap, int64_t elem_size) {
    aic_rt_retain(aic_rt_vec_base(ptr, cap, (size_t)elem_size));
}

/* Marks the buffer of a Vec that a heap block is about to refer to. */
void aic_rt_vec_hold(const unsigned char* ptr, int64_t cap, int64_t elem_size) {
    unsigned char* base = elem_size > 0 ? aic_rt_vec_base(ptr, cap, (size_t)elem_size) : NULL;
    /* A buffer that several threads can see got the mark from the walk. */
    if (base != NULL && aic_rt_block_count(aic_rt_block_of(base)) > 0) {
        aic_rt_block_of(base)->meta.committed |= AIC_RT_VEC_HELD;
    }
}

/* Drops a Vec value's reference to its buffer. The last one releases the
 * elements and frees the buffer. */
void aic_rt_vec_release(
    const unsigned char* ptr,
    int64_t cap,
    int64_t elem_size,
    const AicRtElemOps* ops
) {
    aic_rt_vec_drop_buffer(
        aic_rt_vec_base(ptr, cap, (size_t)elem_size),
        (size_t)elem_size,
        ops
    );
}

/* Releases the Vec that a call had to change when a panic left it. */
void aic_rt_vec_slots_release(
    unsigned char** ptr,
    const int64_t* cap,
    int64_t elem_size,
    const AicRtElemOps* ops
) {
    if (*ptr != NULL) {
        aic_rt_vec_release(*ptr, *cap, elem_size, ops);
    }
}

/* Marks an array another runtime function returned as a Vec buffer with `len`
 * initialized elements, which the buffer owns from now on. */
void aic_rt_vec_adopt(unsigned char* ptr, int64_t len) {
    if (ptr != NULL && len > 0) {
        aic_rt_block_checked(ptr, "adopt")->meta.committed = len;
    }
}

/* A new buffer with a copy of each element, which `ops->share` makes. It can
 * run code of the program (`impl Clone`). */
void aic_rt_vec_clone(
    const unsigned char* ptr,
    int64_t len,
    int64_t elem_size,
    const AicRtElemOps* ops,
    unsigned char** out_ptr,
    int64_t* out_len,
    int64_t* out_cap
) {
    aic_rt_vec_set_empty(out_ptr, out_len, out_cap);
    if (ptr == NULL || len <= 0 || elem_size <= 0) {
        return;
    }
    size_t count = (size_t)len;
    size_t elem_n = (size_t)elem_size;
    unsigned char* out = aic_rt_vec_copy_buffer(ptr, count, count, elem_n, NULL);
    AicRtBlock* block = aic_rt_block_of(out);
    block->meta.committed = 0;
    AicRtOwnedBuffer unfinished AIC_RT_ON_EXIT(aic_rt_owned_buffer_release) = {out, elem_n, ops};
    for (size_t i = 0; i < count; ++i) {
        ops->share(out + i * elem_n, (unsigned char*)(uintptr_t)ptr + i * elem_n);
        block->meta.committed += 1;
    }
    unfinished.base = NULL;
    *out_ptr = out;
    *out_len = len;
    *out_cap = len;
}

/* Hands over the elements of a buffer that only the caller has, also those that the
 * value skips or dropped. */
static void aic_rt_vec_elems_hand_over(
    unsigned char* base,
    size_t elem_size,
    const AicRtElemOps* ops,
    int64_t mode
) {
    AicRtBlock* block = aic_rt_block_of(base);
#ifdef AIC_RT_CHECK_LEAKS
    /* Others can read the buffer. */
    if (mode == AIC_RT_EXPECT_SHARED) {
        AicRtWalkWork all = {base, aic_rt_vec_committed(block), elem_size, ops->hand_over, mode};
        aic_rt_walk(&all);
        return;
    }
#endif
    if (mode == AIC_RT_FORK) {
        /* The buffer is a new copy, and the maps in it are not shared any more. */
        AicRtWalkWork all = {base, aic_rt_vec_committed(block), elem_size, ops->hand_over, mode};
        aic_rt_walk(&all);
        return;
    }
    int64_t first_new = aic_rt_vec_first_new(block);
    int64_t committed = aic_rt_vec_committed(block);
    int64_t changed[AIC_RT_VEC_CHANGES];
    size_t changed_len = 0;
    if ((block->meta.committed & AIC_RT_VEC_GIVEN) != 0) {
        changed_len = aic_rt_vec_take_changes(block, changed);
    }
    if (mode != AIC_RT_SEND) {
        /* Nobody reads the value before the walk is complete. */
        block->meta.committed = committed | (block->meta.committed & AIC_RT_VEC_HELD);
        if (ops->hand_over != NULL) {
            block->meta.committed |= AIC_RT_VEC_GIVEN_ONE;
        }
        if (mode == AIC_RT_SHARE && ops->hold != NULL) {
            /* aic_rt_vec_hold does not mark a buffer with a shared count. */
            block->meta.committed |= AIC_RT_VEC_HELD;
        }
        mode = AIC_RT_SHARE;
    } else if (changed_len > 0) {
        /* The other thread does not have the list. */
        block->meta.committed &= ~AIC_RT_VEC_GIVEN;
    }
    AicRtWalkWork work = {
        base + (size_t)first_new * elem_size,
        committed - first_new,
        elem_size,
        ops->hand_over,
        mode
    };
    aic_rt_walk(&work);
    for (size_t i = 0; i < changed_len; ++i) {
        if (changed[i] < first_new) {
            work.ptr = base + (size_t)changed[i] * elem_size;
            work.count = 1;
            aic_rt_walk(&work);
        }
    }
#ifdef AIC_RT_CHECK_LEAKS
    /* The elements that the walk left out must not have a plain count. A changed one
     * still has it when the value goes to one thread. */
    if (aic_rt_walks.depth < AIC_RT_RELEASE_DEPTH &&
        (mode == AIC_RT_SHARE || changed_len == 0)) {
        AicRtWalkWork check = {base, first_new, elem_size, ops->hand_over, AIC_RT_EXPECT_SHARED};
        aic_rt_walk(&check);
    }
#endif
}

/* `slot` holds a Vec, see aic_rt_string_hand_over. */
void aic_rt_vec_hand_over(
    void* slot,
    int64_t elem_size,
    const AicRtElemOps* ops,
    int64_t mode
) {
    AicVecValue* vec = (AicVecValue*)slot;
    AicVecParts value;
    if (!aic_rt_vec_load(&vec->ptr, &vec->len, &vec->cap, elem_size, &value) ||
        value.base == NULL) {
        return;
    }
    if (mode == AIC_RT_FORK &&
        (ops == NULL || (ops->parts & AIC_RT_PART_MAP) == 0 || value.len == 0)) {
        return;
    }
    AicRtBlockStep step = aic_rt_block_hand_over(value.base, &mode);
    if (step == AIC_RT_BLOCK_DONE || mode == AIC_RT_OWN) {
        return;
    }
    if (step == AIC_RT_BLOCK_COPIED) {
        AicRtBlock* block = aic_rt_block_of(value.base);
        if (value.len == 0) {
            aic_rt_block_leave(block);
            aic_rt_vec_set_empty(&vec->ptr, &vec->len, &vec->cap);
            return;
        }
        int64_t len = (int64_t)value.len;
        unsigned char* copy = (unsigned char*)aic_rt_walk_find_copy(value.ptr, len);
        int is_known = copy != NULL;
        if (!is_known) {
            copy = aic_rt_vec_copy_buffer(value.ptr, value.len, value.len, value.elem, NULL);
            for (size_t i = 0; ops != NULL && ops->share != NULL && i < value.len; ++i) {
                ops->share(copy + i * value.elem, value.ptr + i * value.elem);
            }
            aic_rt_block_of(copy)->meta.committed |= block->meta.committed & AIC_RT_VEC_HELD;
            AicRtWalkCopy entry = {
                value.ptr, len, copy, 1,
                {AIC_RT_DROP_REFERENCE, value.base, 0, NULL, ops, value.elem},
                ops != NULL && ops->ordered != 0
            };
            if (ops == NULL || ops->hand_over == NULL) {
                aic_rt_block_leave(block);
            } else {
                aic_rt_walk_remember(&entry);
            }
        }
        value.ptr = copy;
        value.base = copy;
        value.cap = value.len;
        value.offset = 0;
        aic_rt_vec_store(&value, &vec->ptr, &vec->len, &vec->cap);
        if (is_known) {
            return;
        }
    }
    if (ops != NULL) {
        aic_rt_vec_elems_hand_over(value.base, value.elem, ops, mode);
    }
}

void aic_rt_vec_new(unsigned char** out_ptr, int64_t* out_len, int64_t* out_cap) {
    aic_rt_vec_set_empty(out_ptr, out_len, out_cap);
}

void aic_rt_vec_with_capacity(
    int64_t capacity,
    int64_t elem_size,
    unsigned char** out_ptr,
    int64_t* out_len,
    int64_t* out_cap
) {
    aic_rt_vec_set_empty(out_ptr, out_len, out_cap);
    size_t cap_n = 0;
    size_t elem_n = 0;
    if (out_ptr == NULL ||
        out_len == NULL ||
        out_cap == NULL ||
        !aic_rt_vec_checked_non_negative_long(capacity, &cap_n) ||
        !aic_rt_vec_checked_non_negative_long(elem_size, &elem_n) ||
        elem_n == 0 ||
        cap_n == 0) {
        return;
    }
    *out_ptr = aic_rt_vec_alloc_buffer(cap_n, elem_n);
    *out_cap = (int64_t)cap_n;
}

/* The value moves into the new buffer, which has room for `room` elements. */
void aic_rt_vec_of(
    const unsigned char* value_ptr,
    int64_t elem_size,
    int64_t room,
    unsigned char** out_ptr,
    int64_t* out_len,
    int64_t* out_cap
) {
    aic_rt_vec_set_empty(out_ptr, out_len, out_cap);
    size_t elem_n = 0;
    size_t room_n = 0;
    if (!aic_rt_vec_checked_non_negative_long(elem_size, &elem_n) ||
        !aic_rt_vec_checked_non_negative_long(room, &room_n) ||
        elem_n == 0 ||
        room_n == 0 ||
        value_ptr == NULL ||
        out_ptr == NULL ||
        out_len == NULL ||
        out_cap == NULL) {
        return;
    }
    unsigned char* out = aic_rt_vec_alloc_buffer(room_n, elem_n);
    aic_rt_vec_fill_buffer(out, value_ptr, 1, elem_n, NULL);
    *out_ptr = out;
    *out_len = 1;
    *out_cap = room;
}

/* Copies the element's bytes out; the caller adds the references it keeps. */
int64_t aic_rt_vec_get(
    const unsigned char* ptr,
    int64_t len,
    int64_t cap,
    int64_t index,
    int64_t elem_size,
    unsigned char* out_value
) {
    size_t len_n = 0;
    size_t cap_n = 0;
    size_t elem_n = 0;
    if (out_value == NULL ||
        index < 0 ||
        !aic_rt_vec_validate_parts(ptr, len, cap, &len_n, &cap_n) ||
        !aic_rt_vec_checked_non_negative_long(elem_size, &elem_n) ||
        elem_n == 0 ||
        len_n > SIZE_MAX / elem_n) {
        return 0;
    }
    size_t idx = (size_t)index;
    if (idx >= len_n || idx > SIZE_MAX / elem_n) {
        return 0;
    }
    aic_rt_copy_value(out_value, ptr + (idx * elem_n), elem_n);
    return 1;
}

/*
 * Ownership in the functions below.
 *
 * The functions that change a Vec take over the reference of the value in the
 * io slots and leave the changed value with exactly one reference in its place.
 * An element passed by pointer always moves into the callee, which releases it
 * when it is not stored. `ops` is NULL for elements that hold no shared values.
 */
void aic_rt_vec_push_counted(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t elem_size,
    const unsigned char* value_ptr,
    const AicRtElemOps* ops
) {
    AicVecParts value;
    if (value_ptr == NULL || !aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value)) {
        return;
    }
    aic_rt_vec_elem_hold(ops, value_ptr);
    size_t need = value.len + 1;
    if (aic_rt_vec_extend_in_place(&value, need)) {
        /* No code of the program runs here, so no panic can come. */
        aic_rt_copy_value(value.ptr + (value.len * value.elem), value_ptr, value.elem);
        *io_len = (int64_t)need;
        return;
    }
    AIC_RT_CHANGE_VEC(value, io_ptr, io_len, io_cap);
    AIC_RT_OWN_ELEM(added, ops, value_ptr);
    aic_rt_vec_extend_owned(&value, need, ops);
    aic_rt_copy_value(value.ptr + (value.len * value.elem), value_ptr, value.elem);
    value.len = need;
    added.ops = NULL;
}

void aic_rt_vec_pop(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t elem_size,
    const AicRtElemOps* ops
) {
    AicVecParts value;
    if (!aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value) || value.len == 0) {
        return;
    }
    AIC_RT_CHANGE_VEC(value, io_ptr, io_len, io_cap);
    int unique = aic_rt_vec_start_removal(&value, ops);
    value.len -= 1;
    if (unique) {
        aic_rt_vec_trim_tail(&value, ops);
    }
    aic_rt_vec_end_removal(&value, ops);
}

/* The address of element `index` for a write in place: the value in the io
 * slots gets a buffer of its own first when it shares one. NULL when the index
 * is out of bounds. The value keeps its reference. */
unsigned char* aic_rt_vec_element_mut(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t index,
    int64_t elem_size,
    const AicRtElemOps* ops
) {
    AicVecParts value;
    if (!aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value) || index < 0 ||
        (size_t)index >= value.len) {
        return NULL;
    }
    AicRtBlock* block = aic_rt_block_of(value.base);
    int unique = aic_rt_own(value.base);
    if (unique && aic_rt_vec_committed(block) == (int64_t)(value.offset + value.len)) {
        aic_rt_vec_slot_changes(block, (int64_t)value.offset + index);
        return value.ptr + (size_t)index * value.elem;
    }
    /* The Vec itself can be a part of an element of another one. */
    int64_t held = block->meta.committed & AIC_RT_VEC_HELD;
    AIC_RT_CHANGE_VEC(value, io_ptr, io_len, io_cap);
    if (unique) {
        aic_rt_vec_trim_tail(&value, ops);
    } else {
        aic_rt_vec_move_to(&value, value.cap, ops);
    }
    block = aic_rt_block_of(value.base);
    block->meta.committed |= held;
    aic_rt_vec_slot_changes(block, (int64_t)value.offset + index);
    return value.ptr + (size_t)index * value.elem;
}

/* Whether the buffer of the value ends where the value ends, and has no mark. */
static int aic_rt_vec_is_at_end(const AicVecParts* value) {
    return aic_rt_block_of(value->base)->meta.committed == (int64_t)(value->offset + value->len);
}

/* Whether a write finds the buffer of the value ready: it has one owner, elements with
 * parts end where the value ends, and no mark asks for more work. */
static int aic_rt_vec_is_ready(const AicVecParts* value, const AicRtElemOps* ops) {
    return aic_rt_block_count(aic_rt_block_of(value->base)) == 1 &&
        (ops == NULL || aic_rt_vec_is_at_end(value));
}

#ifdef AIC_RT_CHECK_LEAKS
static void aic_rt_wrong_owner_mark(void) {
    fflush(stdout);
    fputs("{\"code\":\"memory_error_detected\",\"kind\":\"wrong_owner_mark\"}\n", stderr);
    abort();
}
#endif

/* aic_rt_vec_element_mut for a local that remembers an earlier answer (`owner_marks.rs`).
 * `*io_mark` tells whether the last write found the buffer ready and nothing changed
 * that since, and then whether the next write can rely on it. Generated code comes here
 * with a mark only in a build that counts or checks memory. With --check-leaks, a wrong mark
 * ends the program. The table of the costs leaves that part out, see `LEFT_OUT`. */
unsigned char* aic_rt_vec_element_marked(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t index,
    int64_t elem_size,
    const AicRtElemOps* ops,
    int8_t* io_mark
) {
    AicVecParts value;
    if (*io_mark == 0) {
        unsigned char* element =
            aic_rt_vec_element_mut(io_ptr, io_len, io_cap, index, elem_size, ops);
        *io_mark = element != NULL &&
            aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value) &&
            aic_rt_vec_is_ready(&value, ops);
        return element;
    }
    if (!aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value) || index < 0 ||
        (size_t)index >= value.len) {
        return NULL;
    }
#ifdef AIC_RT_CHECK_LEAKS
    if (!aic_rt_vec_is_ready(&value, ops)) {
        aic_rt_wrong_owner_mark();
    }
#endif
    return value.ptr + (size_t)index * value.elem;
}

/* The same for a push, which needs the end for each type of element. */
static int8_t aic_rt_vec_has_room_mark(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t elem_size
) {
    AicVecParts value;
    return aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value) && value.base != NULL &&
        aic_rt_vec_is_ready(&value, NULL) && aic_rt_vec_is_at_end(&value);
}

/* aic_rt_vec_push_counted for a local with such a mark, in a build that counts or checks
 * memory. Generated code does a push with the mark alone in the other builds. For a push the
 * mark says more: the buffer also ends where the value ends, for each type of element. */
void aic_rt_vec_push_checked(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t elem_size,
    const unsigned char* value_ptr,
    const AicRtElemOps* ops,
    int8_t* io_mark
) {
#ifdef AIC_RT_CHECK_LEAKS
    if (*io_mark != 0 && !aic_rt_vec_has_room_mark(io_ptr, io_len, io_cap, elem_size)) {
        aic_rt_wrong_owner_mark();
    }
#endif
    aic_rt_vec_push_counted(io_ptr, io_len, io_cap, elem_size, value_ptr, ops);
    *io_mark = aic_rt_vec_has_room_mark(io_ptr, io_len, io_cap, elem_size);
}

int64_t aic_rt_vec_set(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t index,
    int64_t elem_size,
    const unsigned char* value_ptr,
    const AicRtElemOps* ops
) {
    AicVecParts value;
    if (value_ptr == NULL || !aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value)) {
        return 0;
    }
    /* The new element, and then the old one. */
    AIC_RT_OWN_ELEM(unused, ops, value_ptr);
    if (index < 0 || (size_t)index >= value.len) {
        return 0;
    }
    AIC_RT_CHANGE_VEC(value, io_ptr, io_len, io_cap);
    aic_rt_vec_take(&value, value.cap, ops);
    aic_rt_vec_elem_hold(ops, value_ptr);
    aic_rt_vec_slot_changes(aic_rt_block_of(value.base), (int64_t)value.offset + index);
    unsigned char* slot = value.ptr + ((size_t)index * value.elem);
    if (ops == NULL) {
        aic_rt_copy_value(slot, value_ptr, value.elem);
    } else {
        aic_rt_swap(slot, unused.slot, value.elem);
    }
    return 1;
}

void aic_rt_vec_insert(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t index,
    int64_t elem_size,
    const unsigned char* value_ptr,
    const AicRtElemOps* ops
) {
    AicVecParts value;
    if (value_ptr == NULL || !aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value)) {
        return;
    }
    AIC_RT_OWN_ELEM(added, ops, value_ptr);
    if (index < 0 || (size_t)index > value.len) {
        return;
    }
    AIC_RT_CHANGE_VEC(value, io_ptr, io_len, io_cap);
    aic_rt_vec_elem_hold(ops, value_ptr);
    size_t idx = (size_t)index;
    size_t need = value.len + 1;
    if (idx == value.len) {
        aic_rt_vec_extend_owned(&value, need, ops);
        aic_rt_copy_value(value.ptr + (value.len * value.elem), value_ptr, value.elem);
        value.len = need;
        added.ops = NULL;
        return;
    }
    size_t min_cap = need <= value.cap ? value.cap : aic_rt_vec_grown_capacity(value.cap, need);
    aic_rt_growth_starts(&value);
    aic_rt_vec_take(&value, min_cap, ops);
    unsigned char* slot = value.ptr + (idx * value.elem);
    memmove(slot + value.elem, slot, (value.len - idx) * value.elem);
    aic_rt_copy_value(slot, value_ptr, value.elem);
    value.len = need;
    aic_rt_vec_forget_given(aic_rt_block_of(value.base));
    aic_rt_block_of(value.base)->meta.committed = (int64_t)(value.offset + need);
    added.ops = NULL;
}

/* An element that leaves a buffer which nobody else reads. */
typedef struct {
    AicVecParts* value;
    size_t index;
} AicVecGap;

/* A slot in front of the elements stays, and a zeroed one holds nothing. */
static void aic_rt_vec_first_gap_close(const AicVecGap* gap) {
    size_t elem = gap->value->elem;
    memset(gap->value->ptr - elem, 0, elem);
}

static void aic_rt_vec_skip_first(AicVecParts* value) {
    value->ptr += value->elem;
    value->offset += 1;
    value->len -= 1;
    value->cap -= 1;
}

static void aic_rt_vec_gap_close(const AicVecGap* gap) {
    AicVecParts* value = gap->value;
    unsigned char* slot = value->ptr + gap->index * value->elem;
    value->len -= 1;
    memmove(slot, slot + value->elem, (value->len - gap->index) * value->elem);
    aic_rt_vec_forget_given(aic_rt_block_of(value->base));
    aic_rt_block_of(value->base)->meta.committed = (int64_t)(value->offset + value->len);
}

/* Removes and releases element `idx`. */
static void aic_rt_vec_remove(AicVecParts* value, size_t idx, const AicRtElemOps* ops) {
    int unique = aic_rt_vec_start_removal(value, ops);
    if (idx + 1 == value->len) {
        /* Dropping the last element only shortens the value. */
        value->len = idx;
        if (unique) {
            aic_rt_vec_trim_tail(value, ops);
        }
    } else if (idx == 0) {
        if (value->offset >= AIC_RT_VEC_MAX_OFFSET) {
            /* The skip count is full: start over in a fresh buffer. */
            aic_rt_vec_take(value, value->cap + 1, ops);
            unique = 1;
        }
        /* Dropping the first element is a view of the same buffer starting
         * one element later. No value can read the skipped slot when the
         * reference is the only one, so its element is released now; a zeroed
         * slot holds nothing. Vec iteration relies on this being O(1). */
        aic_rt_vec_skip_first(value);
        if (unique) {
            const AicVecGap gap AIC_RT_ON_EXIT(aic_rt_vec_first_gap_close) = {value, 0};
            aic_rt_vec_elem_release(ops, value->ptr - value->elem);
        }
    } else {
        aic_rt_vec_take(value, value->cap, ops);
        const AicVecGap gap AIC_RT_ON_EXIT(aic_rt_vec_gap_close) = {value, idx};
        aic_rt_vec_elem_release(ops, value->ptr + idx * value->elem);
    }
}

void aic_rt_vec_remove_at(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t index,
    int64_t elem_size,
    const AicRtElemOps* ops
) {
    AicVecParts value;
    if (index < 0 || !aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value) ||
        (size_t)index >= value.len) {
        return;
    }
    AIC_RT_CHANGE_VEC(value, io_ptr, io_len, io_cap);
    aic_rt_vec_remove(&value, (size_t)index, ops);
    aic_rt_vec_end_removal(&value, ops);
}

/* Takes element `index` out of the Vec. The element moves to `out_value`, or a
 * copy of it goes there when another value still reads the buffer. Returns 0,
 * with a zeroed `out_value`, when the index is out of bounds. */
static AIC_RT_NOINLINE int64_t aic_rt_vec_take_slow(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t index,
    int64_t elem_size,
    unsigned char* out_value,
    const AicRtElemOps* ops
) {
    AicVecParts value;
    if (!aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value)) {
        return 0;
    }
    memset(out_value, 0, value.elem);
    if (index < 0 || (size_t)index >= value.len) {
        return 0;
    }
    AIC_RT_CHANGE_VEC(value, io_ptr, io_len, io_cap);
    /* The caller only gets the element when this function returns. */
    AIC_RT_OWN_ELEM(taken, ops, out_value);
    int unique = aic_rt_vec_start_removal(&value, ops);
    unsigned char* slot = value.ptr + ((size_t)index * value.elem);
    if (unique) {
        aic_rt_copy_value(out_value, slot, value.elem);
        /* A zeroed slot holds nothing. */
        memset(slot, 0, value.elem);
    } else {
        aic_rt_vec_elems_copy(ops, out_value, slot, 1, value.elem);
    }
    if (index == 0 && value.offset < AIC_RT_VEC_MAX_OFFSET) {
        aic_rt_vec_skip_first(&value);
    } else {
        aic_rt_vec_remove(&value, (size_t)index, ops);
    }
    aic_rt_vec_end_removal(&value, ops);
    taken.ops = NULL;
    return 1;
}

/* A deque often takes the first element. Let clang inline just the view
 * for plain elements, even when the index becomes known only after inlining
 * vec.take_at. Neither this value nor another one needs to clear the slot.
 * At a quarter of the buffer the ordinary path decides whether to shrink. */
__attribute__((always_inline)) int64_t aic_rt_vec_take_at(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t index,
    int64_t elem_size,
    unsigned char* out_value,
    const AicRtElemOps* ops
) {
    if (ops == NULL && index == 0) {
        AicVecParts value;
        if (!aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value)) {
            return 0;
        }
        if (value.len > (value.offset + value.cap) / 4 && value.offset < AIC_RT_VEC_MAX_OFFSET) {
            aic_rt_copy_value(out_value, value.ptr, value.elem);
            aic_rt_vec_skip_first(&value);
            aic_rt_vec_store(&value, io_ptr, io_len, io_cap);
            return 1;
        }
    }
    return aic_rt_vec_take_slow(io_ptr, io_len, io_cap, index, elem_size, out_value, ops);
}

/* Like aic_rt_vec_take_at, but the last element moves to the free place, so
 * the others stay where they are. */
int64_t aic_rt_vec_swap_remove(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t index,
    int64_t elem_size,
    unsigned char* out_value,
    const AicRtElemOps* ops
) {
    AicVecParts value;
    if (!aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value)) {
        return 0;
    }
    if (index < 0 || (size_t)index + 1 >= value.len) {
        return aic_rt_vec_take_at(io_ptr, io_len, io_cap, index, elem_size, out_value, ops);
    }
    memset(out_value, 0, value.elem);
    AIC_RT_CHANGE_VEC(value, io_ptr, io_len, io_cap);
    AIC_RT_OWN_ELEM(taken, ops, out_value);
    aic_rt_vec_take(&value, value.cap, ops);
    unsigned char* slot = value.ptr + ((size_t)index * value.elem);
    value.len -= 1;
    aic_rt_copy_value(out_value, slot, value.elem);
    aic_rt_copy_value(slot, value.ptr + (value.len * value.elem), value.elem);
    AicRtBlock* block = aic_rt_block_of(value.base);
    aic_rt_vec_slot_changes(block, (int64_t)value.offset + index);
    aic_rt_vec_set_committed(block, (int64_t)(value.offset + value.len));
    aic_rt_vec_end_removal(&value, ops);
    taken.ops = NULL;
    return 1;
}

void aic_rt_vec_reserve(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t additional,
    int64_t elem_size,
    const AicRtElemOps* ops
) {
    AicVecParts value;
    if (additional <= 0 || !aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value)) {
        return;
    }
    size_t need = value.len + (size_t)additional;
    if (need > value.cap) {
        AIC_RT_CHANGE_VEC(value, io_ptr, io_len, io_cap);
        aic_rt_growth_starts(&value);
        aic_rt_vec_take(&value, aic_rt_vec_grown_capacity(value.cap, need), ops);
    }
}

/* Like aic_rt_vec_reserve, for a size that can be too large. Returns 0 when
 * there is room, 1 when no Vec can have so many elements, and 2 when there is no
 * memory. In the last two cases the value stays as it was. */
int64_t aic_rt_vec_try_reserve(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t additional,
    int64_t elem_size,
    const AicRtElemOps* ops
) {
    AicVecParts value;
    if (additional <= 0 || !aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value)) {
        return 0;
    }
    size_t need = value.len + (size_t)additional;
    if (need <= value.cap) {
        return 0;
    }
    if (!aic_rt_vec_capacity_exists(need, value.elem)) {
        aic_rt_growth_failed(AIC_RT_GROWTH_FAILED_SIZE);
        return 1;
    }
    aic_rt_growth_starts(&value);
    size_t cap = aic_rt_vec_grown_capacity(value.cap, need);
    int unique = value.base != NULL && aic_rt_own(value.base);
    if (unique && aic_rt_vec_can_resize(&value, cap)) {
        AIC_RT_CHANGE_VEC(value, io_ptr, io_len, io_cap);
        if (aic_rt_vec_capacity_exists(cap, value.elem) && aic_rt_vec_try_resize(&value, cap)) {
            return 0;
        }
        if (cap != need && aic_rt_vec_try_resize(&value, need)) {
            return 0;
        }
        aic_rt_growth_failed(AIC_RT_GROWTH_FAILED_MEMORY);
        return 2;
    }
    unsigned char* out = NULL;
    if (aic_rt_vec_capacity_exists(cap, value.elem)) {
        out = (unsigned char*)aic_rt_try_malloc(cap * value.elem);
    }
    if (out == NULL && cap != need) {
        cap = need;
        out = (unsigned char*)aic_rt_try_malloc(cap * value.elem);
    }
    if (out == NULL) {
        aic_rt_growth_failed(AIC_RT_GROWTH_FAILED_MEMORY);
        return 2;
    }
    AIC_RT_CHANGE_VEC(value, io_ptr, io_len, io_cap);
    aic_rt_vec_move_into(&value, out, cap, unique, ops);
    return 0;
}

void aic_rt_vec_shrink_to_fit(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t elem_size,
    const AicRtElemOps* ops
) {
    AicVecParts value;
    if (!aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value) ||
        value.len == value.cap) {
        return;
    }
    if (value.len == 0) {
        aic_rt_vec_set_empty(io_ptr, io_len, io_cap);
        aic_rt_vec_drop_buffer(value.base, value.elem, ops);
        return;
    }
    AIC_RT_CHANGE_VEC(value, io_ptr, io_len, io_cap);
    aic_rt_vec_move_to(&value, value.len, ops);
}

void aic_rt_vec_reverse(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t elem_size,
    const AicRtElemOps* ops
) {
    AicVecParts value;
    if (!aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value) || value.len <= 1) {
        return;
    }
    AIC_RT_CHANGE_VEC(value, io_ptr, io_len, io_cap);
    aic_rt_vec_take(&value, value.cap, ops);
    aic_rt_vec_forget_given(aic_rt_block_of(value.base));
    for (size_t lo = 0, hi = value.len - 1; lo < hi; ++lo, --hi) {
        aic_rt_swap(value.ptr + lo * value.elem, value.ptr + hi * value.elem, value.elem);
    }
}

void aic_rt_vec_slice(
    const unsigned char* ptr,
    int64_t len,
    int64_t cap,
    int64_t start,
    int64_t end,
    int64_t elem_size,
    unsigned char** out_ptr,
    int64_t* out_len,
    int64_t* out_cap,
    const AicRtElemOps* ops
) {
    aic_rt_vec_set_empty(out_ptr, out_len, out_cap);
    size_t len_n = 0;
    size_t cap_n = 0;
    size_t elem_n = 0;
    if (out_ptr == NULL ||
        out_len == NULL ||
        out_cap == NULL ||
        !aic_rt_vec_validate_parts(ptr, len, cap, &len_n, &cap_n) ||
        !aic_rt_vec_checked_non_negative_long(elem_size, &elem_n) ||
        elem_n == 0 ||
        len_n > SIZE_MAX / elem_n) {
        return;
    }
    int64_t from = start < 0 ? 0 : start;
    int64_t to = end < 0 ? 0 : end;
    if (from > len) {
        from = len;
    }
    if (to > len) {
        to = len;
    }
    if (to <= from) {
        return;
    }
    size_t count = (size_t)(to - from);
    *out_ptr = aic_rt_vec_copy_buffer(ptr + ((size_t)from * elem_n), count, count, elem_n, ops);
    *out_len = (int64_t)count;
    *out_cap = (int64_t)count;
}

/* `append` takes over the reference of `other` too. */
void aic_rt_vec_append(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t elem_size,
    const unsigned char* other_ptr,
    int64_t other_len,
    int64_t other_cap,
    const AicRtElemOps* ops
) {
    AicVecParts value;
    size_t other_len_n = 0;
    size_t other_cap_n = 0;
    if (!aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value)) {
        return;
    }
    if (!aic_rt_vec_validate_parts(other_ptr, other_len, other_cap, &other_len_n, &other_cap_n)) {
        other_len_n = 0;
    }
    unsigned char* other_base = aic_rt_vec_base(other_ptr, other_cap, value.elem);
    const AicRtOwnedBuffer other AIC_RT_ON_EXIT(aic_rt_owned_buffer_release) = {
        other_base, value.elem, ops
    };
    if (other_len_n > 0) {
        AIC_RT_CHANGE_VEC(value, io_ptr, io_len, io_cap);
        size_t need = value.len + other_len_n;
        /* `other` stays readable: its reference keeps the buffer from being
         * unique when `value` shares it, an in-place append only writes slots
         * that no value can read, and a copy leaves the old buffer alone. */
        aic_rt_vec_extend_owned(&value, need, ops);
        unsigned char* tail = value.ptr + (value.len * value.elem);
        if (aic_rt_own(other_base)) {
            /* The elements move; a zeroed slot holds nothing. */
            memmove(tail, other_ptr, other_len_n * value.elem);
            memset((unsigned char*)(uintptr_t)other_ptr, 0, other_len_n * value.elem);
        } else {
            aic_rt_count_copy(other_len_n * value.elem);
            aic_rt_vec_elems_copy(ops, tail, other_ptr, other_len_n, value.elem);
        }
        value.len = need;
    }
}

void aic_rt_vec_clear(
    unsigned char** io_ptr,
    int64_t* io_len,
    int64_t* io_cap,
    int64_t elem_size,
    const AicRtElemOps* ops
) {
    AicVecParts value;
    int has_value = aic_rt_vec_load(io_ptr, io_len, io_cap, elem_size, &value);
    aic_rt_vec_set_empty(io_ptr, io_len, io_cap);
    if (has_value) {
        aic_rt_vec_drop_buffer(value.base, value.elem, ops);
    }
}

static int aic_rt_env_truthy(const char* name) {
    if (name == NULL) {
        return 0;
    }
    char value[16];
    if (aic_rt_env_read(name, value, sizeof(value)) == 0) {
        return 0;
    }
    if (strcmp(value, "0") == 0 ||
        strcmp(value, "false") == 0 ||
        strcmp(value, "off") == 0 ||
        strcmp(value, "no") == 0) {
        return 0;
    }
    return 1;
}

static int aic_rt_env_parse_long(const char* name, int64_t* out_value) {
    if (name == NULL || out_value == NULL) {
        return 0;
    }
    char raw[128];
    size_t raw_len = aic_rt_env_read(name, raw, sizeof(raw));
    if (raw_len == 0 || raw_len >= sizeof(raw)) {
        return 0;
    }
    errno = 0;
    char* end_ptr = NULL;
    long long parsed = strtoll(raw, &end_ptr, 10);
    if (errno != 0 || end_ptr == raw || *end_ptr != '\0') {
        return 0;
    }
    if (parsed < (long long)INT64_MIN || parsed > (long long)INT64_MAX) {
        return 0;
    }
    *out_value = (int64_t)parsed;
    return 1;
}

static int64_t aic_rt_env_parse_bounded_long(
    const char* name,
    int64_t fallback,
    int64_t min_value,
    int64_t max_value
) {
    if (min_value <= 0 || max_value < min_value) {
        return fallback;
    }
    int64_t parsed = 0;
    if (!aic_rt_env_parse_long(name, &parsed)) {
        return fallback;
    }
    if (parsed < min_value || parsed > max_value) {
        return fallback;
    }
    return parsed;
}

int64_t aic_rt_time_now_ms(void) {
    if (!aic_rt_sandbox_allow_time()) {
        (void)aic_rt_sandbox_violation("time", "now_ms", 5);
        return 0;
    }
    int64_t test_time_ms = 0;
    if (aic_rt_env_parse_long("AIC_TEST_TIME_MS", &test_time_ms)) {
        return test_time_ms;
    }
    if (aic_rt_env_truthy("AIC_TEST_MODE")) {
        return (int64_t)1767225600000LL;
    }
#ifdef _WIN32
    FILETIME ft;
    ULARGE_INTEGER ticks;
    GetSystemTimeAsFileTime(&ft);
    ticks.LowPart = ft.dwLowDateTime;
    ticks.HighPart = ft.dwHighDateTime;
    unsigned long long millis_since_windows_epoch = ticks.QuadPart / 10000ULL;
    const unsigned long long unix_epoch_offset_ms = 11644473600000ULL;
    if (millis_since_windows_epoch < unix_epoch_offset_ms) {
        return 0;
    }
    return (int64_t)(millis_since_windows_epoch - unix_epoch_offset_ms);
#else
    struct timeval tv;
    if (gettimeofday(&tv, NULL) != 0) {
        return 0;
    }
    return (int64_t)(tv.tv_sec * 1000L + tv.tv_usec / 1000L);
#endif
}

/* The clock for timeouts inside the runtime. A sandbox does not stop it. */
static int64_t aic_rt_clock_monotonic_ms(void) {
#ifdef _WIN32
    return (int64_t)GetTickCount64();
#else
#ifdef CLOCK_MONOTONIC
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) == 0) {
        return (int64_t)(ts.tv_sec * 1000L + ts.tv_nsec / 1000000L);
    }
#endif
    return aic_rt_time_now_ms();
#endif
}

int64_t aic_rt_time_monotonic_ms(void) {
    if (!aic_rt_sandbox_allow_time()) {
        (void)aic_rt_sandbox_violation("time", "monotonic_ms", 5);
        return 0;
    }
    return aic_rt_clock_monotonic_ms();
}

void aic_rt_time_sleep_ms(int64_t ms) {
    AIC_RT_SANDBOX_BLOCK_TIME_VOID("sleep_ms");
    if (ms <= 0) {
        return;
    }
#ifdef _WIN32
    if (ms > 0x7fffffffL) {
        ms = 0x7fffffffL;
    }
    Sleep((DWORD)ms);
#else
    struct timespec req;
    req.tv_sec = (time_t)(ms / 1000);
    req.tv_nsec = (int64_t)((ms % 1000) * 1000000L);
    while (nanosleep(&req, &req) != 0) {
        if (errno != EINTR) {
            break;
        }
    }
#endif
}

#if defined(__linux__) || defined(__APPLE__)
static void aic_rt_signal_noop_handler(int signo) {
    (void)signo;
}

static int64_t aic_rt_signal_validate(int64_t signal_code, int* out_signo) {
    if (out_signo == NULL) {
        return 4;
    }
    switch (signal_code) {
        case SIGHUP:
            *out_signo = SIGHUP;
            return 0;
        case SIGINT:
            *out_signo = SIGINT;
            return 0;
        case SIGTERM:
            *out_signo = SIGTERM;
            return 0;
        default:
            return 2;
    }
}
#endif

int64_t aic_rt_signal_register(int64_t signal_code) {
    AIC_RT_SANDBOX_BLOCK_PROC("signal_register", 3);
#ifdef _WIN32
    (void)signal_code;
    return 1;
#elif defined(__linux__) || defined(__APPLE__)
    int signo = 0;
    int64_t validation_rc = aic_rt_signal_validate(signal_code, &signo);
    if (validation_rc != 0) {
        return validation_rc;
    }

    struct sigaction action;
    memset(&action, 0, sizeof(action));
    if (sigemptyset(&action.sa_mask) != 0) {
        return 4;
    }
    action.sa_handler = aic_rt_signal_noop_handler;
    action.sa_flags = 0;
    if (sigaction(signo, &action, NULL) != 0) {
        if (errno == EPERM) {
            return 3;
        }
        return 4;
    }

    if (pthread_mutex_lock(&aic_rt_signal_lock) != 0) {
        return 4;
    }
    if (!aic_rt_signal_mask_initialized) {
        if (sigemptyset(&aic_rt_signal_mask) != 0) {
            (void)pthread_mutex_unlock(&aic_rt_signal_lock);
            return 4;
        }
        aic_rt_signal_mask_initialized = 1;
    }
    if (sigaddset(&aic_rt_signal_mask, signo) != 0) {
        (void)pthread_mutex_unlock(&aic_rt_signal_lock);
        return 4;
    }
    sigset_t thread_mask = aic_rt_signal_mask;
    aic_rt_signal_registered = 1;
    if (pthread_mutex_unlock(&aic_rt_signal_lock) != 0) {
        return 4;
    }
    if (pthread_sigmask(SIG_BLOCK, &thread_mask, NULL) != 0) {
        return 4;
    }
    return 0;
#else
    (void)signal_code;
    return 1;
#endif
}

int64_t aic_rt_signal_wait(int64_t* out_signal_code) {
    AIC_RT_SANDBOX_BLOCK_PROC("signal_wait", 3);
    if (out_signal_code != NULL) {
        *out_signal_code = 0;
    }
#ifdef _WIN32
    return 1;
#elif defined(__linux__) || defined(__APPLE__)
    sigset_t wait_set;
    if (pthread_mutex_lock(&aic_rt_signal_lock) != 0) {
        return 4;
    }
    if (!aic_rt_signal_registered || !aic_rt_signal_mask_initialized) {
        (void)pthread_mutex_unlock(&aic_rt_signal_lock);
        return 2;
    }
    wait_set = aic_rt_signal_mask;
    if (pthread_mutex_unlock(&aic_rt_signal_lock) != 0) {
        return 4;
    }

    int signo = 0;
    int wait_rc = sigwait(&wait_set, &signo);
    if (wait_rc != 0) {
        return 4;
    }
    if (out_signal_code != NULL) {
        *out_signal_code = (int64_t)signo;
    }
    return 0;
#else
    return 1;
#endif
}

static int aic_rt_time_parse_digits(
    const char* text,
    size_t len,
    size_t* pos,
    size_t count,
    int64_t* out_value
) {
    if (text == NULL || pos == NULL || out_value == NULL) {
        return 0;
    }
    if (*pos + count > len) {
        return 0;
    }
    int64_t value = 0;
    for (size_t idx = 0; idx < count; idx++) {
        char ch = text[*pos + idx];
        if (ch < '0' || ch > '9') {
            return 0;
        }
        value = (value * 10L) + (int64_t)(ch - '0');
    }
    *pos += count;
    *out_value = value;
    return 1;
}

static int aic_rt_time_expect_char(const char* text, size_t len, size_t* pos, char expected) {
    if (text == NULL || pos == NULL) {
        return 0;
    }
    if (*pos >= len || text[*pos] != expected) {
        return 0;
    }
    *pos += 1;
    return 1;
}

static int aic_rt_time_is_leap_year(int64_t year) {
    if (year % 4 != 0) {
        return 0;
    }
    if (year % 100 != 0) {
        return 1;
    }
    return (year % 400) == 0;
}

static int64_t aic_rt_time_days_in_month(int64_t year, int64_t month) {
    switch (month) {
        case 1:
        case 3:
        case 5:
        case 7:
        case 8:
        case 10:
        case 12:
            return 31;
        case 4:
        case 6:
        case 9:
        case 11:
            return 30;
        case 2:
            return aic_rt_time_is_leap_year(year) ? 29 : 28;
        default:
            return 0;
    }
}

static int64_t aic_rt_time_validate_date(int64_t year, int64_t month, int64_t day) {
    if (year < 0 || year > 9999) {
        return 2;  // InvalidDate
    }
    int64_t dim = aic_rt_time_days_in_month(year, month);
    if (dim <= 0) {
        return 2;  // InvalidDate
    }
    if (day < 1 || day > dim) {
        return 2;  // InvalidDate
    }
    return 0;
}

static int64_t aic_rt_time_validate_clock(int64_t hour, int64_t minute, int64_t second, int64_t millisecond) {
    if (hour < 0 || hour > 23) {
        return 3;  // InvalidTime
    }
    if (minute < 0 || minute > 59) {
        return 3;  // InvalidTime
    }
    if (second < 0 || second > 59) {
        return 3;  // InvalidTime
    }
    if (millisecond < 0 || millisecond > 999) {
        return 3;  // InvalidTime
    }
    return 0;
}

static int64_t aic_rt_time_validate_offset(int64_t offset_minutes) {
    int64_t abs_offset = offset_minutes < 0 ? -offset_minutes : offset_minutes;
    if (abs_offset > 14 * 60) {
        return 4;  // InvalidOffset
    }
    if ((abs_offset % 60) > 59) {
        return 4;  // InvalidOffset
    }
    return 0;
}

static int64_t aic_rt_time_parse_datetime(
    const char* text_ptr,
    int64_t text_len,
    int require_t_separator,
    int require_seconds,
    int require_timezone,
    int allow_date_only,
    int allow_compact_offset,
    int64_t* out_year,
    int64_t* out_month,
    int64_t* out_day,
    int64_t* out_hour,
    int64_t* out_minute,
    int64_t* out_second,
    int64_t* out_millisecond,
    int64_t* out_offset_minutes
) {
    if (out_year == NULL || out_month == NULL || out_day == NULL || out_hour == NULL ||
        out_minute == NULL || out_second == NULL || out_millisecond == NULL ||
        out_offset_minutes == NULL) {
        return 5;  // InvalidInput
    }
    *out_year = 0;
    *out_month = 0;
    *out_day = 0;
    *out_hour = 0;
    *out_minute = 0;
    *out_second = 0;
    *out_millisecond = 0;
    *out_offset_minutes = 0;

    if (text_ptr == NULL || text_len <= 0) {
        return 5;  // InvalidInput
    }

    size_t len = (size_t)text_len;
    size_t pos = 0;
    int64_t year = 0;
    int64_t month = 0;
    int64_t day = 0;
    int64_t hour = 0;
    int64_t minute = 0;
    int64_t second = 0;
    int64_t millisecond = 0;
    int64_t offset_minutes = 0;

    if (!aic_rt_time_parse_digits(text_ptr, len, &pos, 4, &year)) {
        return 1;  // InvalidFormat
    }
    if (!aic_rt_time_expect_char(text_ptr, len, &pos, '-')) {
        return 1;  // InvalidFormat
    }
    if (!aic_rt_time_parse_digits(text_ptr, len, &pos, 2, &month)) {
        return 1;  // InvalidFormat
    }
    if (!aic_rt_time_expect_char(text_ptr, len, &pos, '-')) {
        return 1;  // InvalidFormat
    }
    if (!aic_rt_time_parse_digits(text_ptr, len, &pos, 2, &day)) {
        return 1;  // InvalidFormat
    }

    int64_t date_rc = aic_rt_time_validate_date(year, month, day);
    if (date_rc != 0) {
        return date_rc;
    }

    if (pos == len) {
        if (!allow_date_only) {
            return 1;  // InvalidFormat
        }
        *out_year = year;
        *out_month = month;
        *out_day = day;
        *out_hour = 0;
        *out_minute = 0;
        *out_second = 0;
        *out_millisecond = 0;
        *out_offset_minutes = 0;
        return 0;
    }

    char separator = text_ptr[pos];
    if (separator != 'T') {
        if (require_t_separator || separator != ' ') {
            return 1;  // InvalidFormat
        }
    }
    pos += 1;

    if (!aic_rt_time_parse_digits(text_ptr, len, &pos, 2, &hour)) {
        return 1;  // InvalidFormat
    }
    if (!aic_rt_time_expect_char(text_ptr, len, &pos, ':')) {
        return 1;  // InvalidFormat
    }
    if (!aic_rt_time_parse_digits(text_ptr, len, &pos, 2, &minute)) {
        return 1;  // InvalidFormat
    }

    int has_seconds = 0;
    if (pos < len && text_ptr[pos] == ':') {
        pos += 1;
        if (!aic_rt_time_parse_digits(text_ptr, len, &pos, 2, &second)) {
            return 1;  // InvalidFormat
        }
        has_seconds = 1;
    } else if (require_seconds) {
        return 1;  // InvalidFormat
    }

    if (pos < len && text_ptr[pos] == '.') {
        if (!has_seconds) {
            return 1;  // InvalidFormat
        }
        pos += 1;
        int64_t fraction = 0;
        size_t digits = 0;
        while (pos < len && text_ptr[pos] >= '0' && text_ptr[pos] <= '9') {
            if (digits >= 3) {
                return 1;  // InvalidFormat
            }
            fraction = (fraction * 10L) + (int64_t)(text_ptr[pos] - '0');
            digits += 1;
            pos += 1;
        }
        if (digits == 0) {
            return 1;  // InvalidFormat
        }
        if (digits == 1) {
            millisecond = fraction * 100L;
        } else if (digits == 2) {
            millisecond = fraction * 10L;
        } else {
            millisecond = fraction;
        }
    }

    int64_t time_rc = aic_rt_time_validate_clock(hour, minute, second, millisecond);
    if (time_rc != 0) {
        return time_rc;
    }

    if (pos == len) {
        if (require_timezone) {
            return 1;  // InvalidFormat
        }
        *out_year = year;
        *out_month = month;
        *out_day = day;
        *out_hour = hour;
        *out_minute = minute;
        *out_second = second;
        *out_millisecond = millisecond;
        *out_offset_minutes = 0;
        return 0;
    }

    char tz_marker = text_ptr[pos];
    if (tz_marker == 'Z') {
        offset_minutes = 0;
        pos += 1;
    } else if (tz_marker == '+' || tz_marker == '-') {
        int64_t tz_hour = 0;
        int64_t tz_minute = 0;
        int sign = tz_marker == '-' ? -1 : 1;
        pos += 1;
        if (!aic_rt_time_parse_digits(text_ptr, len, &pos, 2, &tz_hour)) {
            return 1;  // InvalidFormat
        }
        if (pos < len && text_ptr[pos] == ':') {
            pos += 1;
            if (!aic_rt_time_parse_digits(text_ptr, len, &pos, 2, &tz_minute)) {
                return 1;  // InvalidFormat
            }
        } else if (allow_compact_offset) {
            if (pos + 2 <= len) {
                if (!aic_rt_time_parse_digits(text_ptr, len, &pos, 2, &tz_minute)) {
                    return 1;  // InvalidFormat
                }
            } else if (pos == len) {
                tz_minute = 0;
            } else {
                return 1;  // InvalidFormat
            }
        } else {
            return 1;  // InvalidFormat
        }
        if (tz_minute > 59) {
            return 4;  // InvalidOffset
        }
        offset_minutes = sign * (tz_hour * 60L + tz_minute);
        int64_t offset_rc = aic_rt_time_validate_offset(offset_minutes);
        if (offset_rc != 0) {
            return offset_rc;
        }
    } else {
        return 1;  // InvalidFormat
    }

    if (pos != len) {
        return 1;  // InvalidFormat
    }

    *out_year = year;
    *out_month = month;
    *out_day = day;
    *out_hour = hour;
    *out_minute = minute;
    *out_second = second;
    *out_millisecond = millisecond;
    *out_offset_minutes = offset_minutes;
    return 0;
}

int64_t aic_rt_time_parse_rfc3339(
    const char* text_ptr,
    int64_t text_len,
    int64_t text_cap,
    int64_t* out_year,
    int64_t* out_month,
    int64_t* out_day,
    int64_t* out_hour,
    int64_t* out_minute,
    int64_t* out_second,
    int64_t* out_millisecond,
    int64_t* out_offset_minutes
) {
    (void)text_cap;
    AIC_RT_SANDBOX_BLOCK_TIME("parse_rfc3339", 5);
    return aic_rt_time_parse_datetime(
        text_ptr,
        text_len,
        1,
        1,
        1,
        0,
        0,
        out_year,
        out_month,
        out_day,
        out_hour,
        out_minute,
        out_second,
        out_millisecond,
        out_offset_minutes
    );
}

int64_t aic_rt_time_parse_iso8601(
    const char* text_ptr,
    int64_t text_len,
    int64_t text_cap,
    int64_t* out_year,
    int64_t* out_month,
    int64_t* out_day,
    int64_t* out_hour,
    int64_t* out_minute,
    int64_t* out_second,
    int64_t* out_millisecond,
    int64_t* out_offset_minutes
) {
    (void)text_cap;
    AIC_RT_SANDBOX_BLOCK_TIME("parse_iso8601", 5);
    return aic_rt_time_parse_datetime(
        text_ptr,
        text_len,
        0,
        0,
        0,
        1,
        1,
        out_year,
        out_month,
        out_day,
        out_hour,
        out_minute,
        out_second,
        out_millisecond,
        out_offset_minutes
    );
}

int64_t aic_rt_time_format_rfc3339(
    int64_t year,
    int64_t month,
    int64_t day,
    int64_t hour,
    int64_t minute,
    int64_t second,
    int64_t millisecond,
    int64_t offset_minutes,
    char** out_ptr,
    int64_t* out_len
) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_TIME("format_rfc3339", 5);
    if (out_ptr == NULL || out_len == NULL) {
        return 5;  // InvalidInput
    }
    *out_ptr = NULL;
    *out_len = 0;

    int64_t date_rc = aic_rt_time_validate_date(year, month, day);
    if (date_rc != 0) {
        return date_rc;
    }
    int64_t time_rc = aic_rt_time_validate_clock(hour, minute, second, millisecond);
    if (time_rc != 0) {
        return time_rc;
    }
    int64_t offset_rc = aic_rt_time_validate_offset(offset_minutes);
    if (offset_rc != 0) {
        return offset_rc;
    }

    size_t text_len = offset_minutes == 0 ? 24 : 29;
    char* text = (char*)malloc(text_len + 1);

    int written = 0;
    if (offset_minutes == 0) {
        written = snprintf(
            text,
            text_len + 1,
            "%04" PRId64 "-%02" PRId64 "-%02" PRId64 "T%02" PRId64 ":%02" PRId64 ":%02" PRId64 ".%03" PRId64 "Z",
            year,
            month,
            day,
            hour,
            minute,
            second,
            millisecond
        );
    } else {
        int64_t abs_offset = offset_minutes < 0 ? -offset_minutes : offset_minutes;
        int64_t tz_hour = abs_offset / 60;
        int64_t tz_minute = abs_offset % 60;
        char sign = offset_minutes < 0 ? '-' : '+';
        written = snprintf(
            text,
            text_len + 1,
            "%04" PRId64 "-%02" PRId64 "-%02" PRId64 "T%02" PRId64 ":%02" PRId64 ":%02" PRId64 ".%03" PRId64 "%c%02" PRId64 ":%02" PRId64,
            year,
            month,
            day,
            hour,
            minute,
            second,
            millisecond,
            sign,
            tz_hour,
            tz_minute
        );
    }

    if (written < 0 || (size_t)written != text_len) {
        free(text);
        return 6;  // Internal
    }

    *out_ptr = text;
    *out_len = (int64_t)text_len;
    return 0;
}

int64_t aic_rt_time_format_iso8601(
    int64_t year,
    int64_t month,
    int64_t day,
    int64_t hour,
    int64_t minute,
    int64_t second,
    int64_t millisecond,
    int64_t offset_minutes,
    char** out_ptr,
    int64_t* out_len
) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_TIME("format_iso8601", 5);
    if (out_ptr == NULL || out_len == NULL) {
        return 5;  // InvalidInput
    }
    *out_ptr = NULL;
    *out_len = 0;

    int64_t date_rc = aic_rt_time_validate_date(year, month, day);
    if (date_rc != 0) {
        return date_rc;
    }
    int64_t time_rc = aic_rt_time_validate_clock(hour, minute, second, millisecond);
    if (time_rc != 0) {
        return time_rc;
    }
    int64_t offset_rc = aic_rt_time_validate_offset(offset_minutes);
    if (offset_rc != 0) {
        return offset_rc;
    }

    int64_t abs_offset = offset_minutes < 0 ? -offset_minutes : offset_minutes;
    int64_t tz_hour = abs_offset / 60;
    int64_t tz_minute = abs_offset % 60;
    char sign = offset_minutes < 0 ? '-' : '+';
    size_t text_len = 29;
    char* text = (char*)malloc(text_len + 1);

    int written = snprintf(
        text,
        text_len + 1,
        "%04" PRId64 "-%02" PRId64 "-%02" PRId64 "T%02" PRId64 ":%02" PRId64 ":%02" PRId64 ".%03" PRId64 "%c%02" PRId64 ":%02" PRId64,
        year,
        month,
        day,
        hour,
        minute,
        second,
        millisecond,
        sign,
        tz_hour,
        tz_minute
    );
    if (written < 0 || (size_t)written != text_len) {
        free(text);
        return 6;  // Internal
    }

    *out_ptr = text;
    *out_len = (int64_t)text_len;
    return 0;
}

#define AIC_RT_NUMERIC_DECIMAL_DIV_SCALE 18L

enum {
    AIC_RT_NUMERIC_PARSE_OK = 0,
    AIC_RT_NUMERIC_PARSE_INVALID_INPUT = 1,
    AIC_RT_NUMERIC_PARSE_EMPTY = 2,
    AIC_RT_NUMERIC_PARSE_NO_DIGITS = 3,
    AIC_RT_NUMERIC_PARSE_INVALID_CHAR = 4,
    AIC_RT_NUMERIC_PARSE_NEGATIVE = 5,
    AIC_RT_NUMERIC_PARSE_ALLOC = 6
};

enum {
    AIC_RT_NUMERIC_DECIMAL_OK = 0,
    AIC_RT_NUMERIC_DECIMAL_INVALID_INPUT = 1,
    AIC_RT_NUMERIC_DECIMAL_EMPTY = 2,
    AIC_RT_NUMERIC_DECIMAL_MALFORMED = 3,
    AIC_RT_NUMERIC_DECIMAL_ALLOC = 4
};

static void aic_rt_numeric_reset_string(char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
}

static int aic_rt_numeric_is_space(unsigned char ch) {
    return ch == ' ' || ch == '\t' || ch == '\n' || ch == '\r' || ch == '\f' || ch == '\v';
}

static int aic_rt_numeric_validate_slice(const char* ptr, int64_t len, size_t* out_len) {
    if (len < 0) {
        return 0;
    }
    size_t n = (size_t)len;
    if ((int64_t)n != len) {
        return 0;
    }
    if (n > 0 && ptr == NULL) {
        return 0;
    }
    if (out_len != NULL) {
        *out_len = n;
    }
    return 1;
}

static int aic_rt_numeric_trim_slice(
    const char* ptr,
    int64_t len,
    size_t* out_start,
    size_t* out_end
) {
    size_t n = 0;
    if (!aic_rt_numeric_validate_slice(ptr, len, &n)) {
        return 0;
    }
    size_t start = 0;
    while (start < n && aic_rt_numeric_is_space((unsigned char)ptr[start])) {
        start += 1;
    }
    size_t end = n;
    while (end > start && aic_rt_numeric_is_space((unsigned char)ptr[end - 1])) {
        end -= 1;
    }
    if (out_start != NULL) {
        *out_start = start;
    }
    if (out_end != NULL) {
        *out_end = end;
    }
    return 1;
}

static char* aic_rt_numeric_copy_bytes(const char* ptr, size_t len) {
    if (len > 0 && ptr == NULL) {
        return NULL;
    }
    char* out = (char*)malloc(len + 1);
    if (len > 0) {
        memcpy(out, ptr, len);
    }
    out[len] = '\0';
    return out;
}

static int64_t aic_rt_numeric_write_error(const char* message, char** out_err_ptr, int64_t* out_err_len) {
    size_t message_len = message == NULL ? 0 : strlen(message);
    char* out = aic_rt_numeric_copy_bytes(message == NULL ? "" : message, message_len);
    if (out == NULL) {
        aic_rt_numeric_reset_string(out_err_ptr, out_err_len);
        return 1;
    }
    if (out_err_ptr != NULL) {
        *out_err_ptr = out;
    } else {
        free(out);
    }
    if (out_err_len != NULL) {
        *out_err_len = (int64_t)message_len;
    }
    return 1;
}

static int aic_rt_numeric_emit_string(
    char* value,
    size_t value_len,
    char** out_ptr,
    int64_t* out_len
) {
    if (value == NULL || value_len > (size_t)INT64_MAX) {
        if (value != NULL) {
            free(value);
        }
        aic_rt_numeric_reset_string(out_ptr, out_len);
        return 0;
    }
    if (out_ptr != NULL) {
        *out_ptr = value;
    } else {
        free(value);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)value_len;
    }
    return 1;
}

static int aic_rt_numeric_is_zero_digits(const char* digits, size_t digits_len) {
    return digits != NULL && digits_len == 1 && digits[0] == '0';
}

static int aic_rt_numeric_cmp_digits(
    const char* lhs,
    size_t lhs_len,
    const char* rhs,
    size_t rhs_len
) {
    if (lhs_len < rhs_len) {
        return -1;
    }
    if (lhs_len > rhs_len) {
        return 1;
    }
    if (lhs_len == 0) {
        return 0;
    }
    int cmp = memcmp(lhs, rhs, lhs_len);
    if (cmp < 0) {
        return -1;
    }
    if (cmp > 0) {
        return 1;
    }
    return 0;
}

static char* aic_rt_numeric_add_digits(
    const char* lhs,
    size_t lhs_len,
    const char* rhs,
    size_t rhs_len,
    size_t* out_len
) {
    if (lhs == NULL || rhs == NULL) {
        return NULL;
    }
    size_t max_len = lhs_len > rhs_len ? lhs_len : rhs_len;
    if (max_len == SIZE_MAX) {
        return NULL;
    }
    char* out = (char*)malloc(max_len + 2);
    size_t write = max_len + 1;
    out[write] = '\0';
    size_t i = lhs_len;
    size_t j = rhs_len;
    unsigned carry = 0;
    while (write > 0) {
        unsigned left = 0;
        unsigned right = 0;
        if (i > 0) {
            i -= 1;
            left = (unsigned)(lhs[i] - '0');
        }
        if (j > 0) {
            j -= 1;
            right = (unsigned)(rhs[j] - '0');
        }
        unsigned sum = left + right + carry;
        out[write - 1] = (char)('0' + (sum % 10U));
        carry = sum / 10U;
        write -= 1;
    }
    size_t start = 0;
    size_t produced = max_len + 1;
    while (start + 1 < produced && out[start] == '0') {
        start += 1;
    }
    size_t len = produced - start;
    if (start > 0) {
        memmove(out, out + start, len);
        out[len] = '\0';
    }
    if (out_len != NULL) {
        *out_len = len;
    }
    return out;
}

static char* aic_rt_numeric_sub_digits(
    const char* lhs,
    size_t lhs_len,
    const char* rhs,
    size_t rhs_len,
    size_t* out_len
) {
    if (lhs == NULL || rhs == NULL || lhs_len == 0) {
        return NULL;
    }
    char* out = (char*)malloc(lhs_len + 1);
    out[lhs_len] = '\0';
    size_t i = lhs_len;
    size_t j = rhs_len;
    int borrow = 0;
    while (i > 0) {
        i -= 1;
        int left = (int)(lhs[i] - '0') - borrow;
        int right = 0;
        if (j > 0) {
            j -= 1;
            right = (int)(rhs[j] - '0');
        }
        if (left < right) {
            left += 10;
            borrow = 1;
        } else {
            borrow = 0;
        }
        out[i] = (char)('0' + (left - right));
    }
    size_t start = 0;
    while (start + 1 < lhs_len && out[start] == '0') {
        start += 1;
    }
    size_t len = lhs_len - start;
    if (start > 0) {
        memmove(out, out + start, len);
        out[len] = '\0';
    }
    if (out_len != NULL) {
        *out_len = len;
    }
    return out;
}

static char* aic_rt_numeric_mul_digits(
    const char* lhs,
    size_t lhs_len,
    const char* rhs,
    size_t rhs_len,
    size_t* out_len
) {
    if (lhs == NULL || rhs == NULL || lhs_len == 0 || rhs_len == 0) {
        return NULL;
    }
    if (aic_rt_numeric_is_zero_digits(lhs, lhs_len) || aic_rt_numeric_is_zero_digits(rhs, rhs_len)) {
        if (out_len != NULL) {
            *out_len = 1;
        }
        return aic_rt_numeric_copy_bytes("0", 1);
    }
    if (lhs_len > SIZE_MAX - rhs_len) {
        return NULL;
    }
    size_t total = lhs_len + rhs_len;
    int* accum = (int*)calloc(total, sizeof(int));
    for (size_t i = lhs_len; i > 0; --i) {
        unsigned left = (unsigned)(lhs[i - 1] - '0');
        for (size_t j = rhs_len; j > 0; --j) {
            unsigned right = (unsigned)(rhs[j - 1] - '0');
            size_t idx = i + j - 1;
            accum[idx] += (int)(left * right);
        }
    }
    for (size_t idx = total; idx > 1; --idx) {
        int carry = accum[idx - 1] / 10;
        accum[idx - 1] %= 10;
        accum[idx - 2] += carry;
    }
    size_t start = 0;
    while (start + 1 < total && accum[start] == 0) {
        start += 1;
    }
    size_t len = total - start;
    char* out = (char*)malloc(len + 1);
    for (size_t i = 0; i < len; ++i) {
        out[i] = (char)('0' + accum[start + i]);
    }
    out[len] = '\0';
    free(accum);
    if (out_len != NULL) {
        *out_len = len;
    }
    return out;
}

static char* aic_rt_numeric_divide_digits(
    const char* dividend,
    size_t dividend_len,
    const char* divisor,
    size_t divisor_len,
    size_t* out_len
) {
    if (dividend == NULL || divisor == NULL || divisor_len == 0) {
        return NULL;
    }
    if (aic_rt_numeric_is_zero_digits(divisor, divisor_len)) {
        return NULL;
    }
    if (aic_rt_numeric_cmp_digits(dividend, dividend_len, divisor, divisor_len) < 0) {
        if (out_len != NULL) {
            *out_len = 1;
        }
        return aic_rt_numeric_copy_bytes("0", 1);
    }

    char* quotient = (char*)malloc(dividend_len + 1);
    char* remainder = (char*)malloc(dividend_len + 2);

    size_t quotient_len = 0;
    size_t rem_len = 1;
    remainder[0] = '0';
    remainder[1] = '\0';

    for (size_t i = 0; i < dividend_len; ++i) {
        char next_digit = dividend[i];
        if (rem_len == 1 && remainder[0] == '0') {
            remainder[0] = next_digit;
            rem_len = 1;
        } else {
            remainder[rem_len] = next_digit;
            rem_len += 1;
        }
        remainder[rem_len] = '\0';
        while (rem_len > 1 && remainder[0] == '0') {
            memmove(remainder, remainder + 1, rem_len);
            rem_len -= 1;
            remainder[rem_len] = '\0';
        }

        int qdigit = 0;
        while (aic_rt_numeric_cmp_digits(remainder, rem_len, divisor, divisor_len) >= 0) {
            size_t next_len = 0;
            char* next = aic_rt_numeric_sub_digits(remainder, rem_len, divisor, divisor_len, &next_len);
            if (next == NULL) {
                free(quotient);
                free(remainder);
                return NULL;
            }
            memcpy(remainder, next, next_len);
            rem_len = next_len;
            remainder[rem_len] = '\0';
            free(next);
            qdigit += 1;
            if (qdigit > 9) {
                free(quotient);
                free(remainder);
                return NULL;
            }
        }
        quotient[quotient_len] = (char)('0' + qdigit);
        quotient_len += 1;
    }
    quotient[quotient_len] = '\0';

    size_t start = 0;
    while (start + 1 < quotient_len && quotient[start] == '0') {
        start += 1;
    }
    if (start > 0) {
        memmove(quotient, quotient + start, quotient_len - start + 1);
        quotient_len -= start;
    }
    free(remainder);
    if (out_len != NULL) {
        *out_len = quotient_len;
    }
    return quotient;
}

static char* aic_rt_numeric_append_zeros(
    const char* digits,
    size_t digits_len,
    size_t zeros,
    size_t* out_len
) {
    if (digits == NULL) {
        return NULL;
    }
    if (zeros == 0 || aic_rt_numeric_is_zero_digits(digits, digits_len)) {
        char* out = aic_rt_numeric_copy_bytes(digits, digits_len);
        if (out != NULL && out_len != NULL) {
            *out_len = digits_len;
        }
        return out;
    }
    if (digits_len > SIZE_MAX - zeros) {
        return NULL;
    }
    size_t total = digits_len + zeros;
    char* out = (char*)malloc(total + 1);
    memcpy(out, digits, digits_len);
    memset(out + digits_len, '0', zeros);
    out[total] = '\0';
    if (out_len != NULL) {
        *out_len = total;
    }
    return out;
}

static char* aic_rt_numeric_build_signed_text(
    int negative,
    const char* digits,
    size_t digits_len,
    size_t* out_len
) {
    if (digits == NULL || digits_len == 0) {
        return NULL;
    }
    int is_zero = aic_rt_numeric_is_zero_digits(digits, digits_len);
    size_t sign_len = (!is_zero && negative) ? 1 : 0;
    if (digits_len > SIZE_MAX - sign_len) {
        return NULL;
    }
    size_t total = sign_len + digits_len;
    char* out = (char*)malloc(total + 1);
    size_t write = 0;
    if (sign_len == 1) {
        out[write++] = '-';
    }
    memcpy(out + write, digits, digits_len);
    out[total] = '\0';
    if (out_len != NULL) {
        *out_len = total;
    }
    return out;
}

static int aic_rt_numeric_signed_add(
    int lhs_negative,
    const char* lhs_digits,
    size_t lhs_len,
    int rhs_negative,
    const char* rhs_digits,
    size_t rhs_len,
    int* out_negative,
    char** out_digits,
    size_t* out_digits_len
) {
    if (out_negative != NULL) {
        *out_negative = 0;
    }
    if (out_digits != NULL) {
        *out_digits = NULL;
    }
    if (out_digits_len != NULL) {
        *out_digits_len = 0;
    }

    char* digits = NULL;
    size_t digits_len = 0;
    int negative = 0;
    if (lhs_negative == rhs_negative) {
        digits = aic_rt_numeric_add_digits(lhs_digits, lhs_len, rhs_digits, rhs_len, &digits_len);
        negative = lhs_negative;
    } else {
        int cmp = aic_rt_numeric_cmp_digits(lhs_digits, lhs_len, rhs_digits, rhs_len);
        if (cmp == 0) {
            digits = aic_rt_numeric_copy_bytes("0", 1);
            digits_len = digits == NULL ? 0 : 1;
            negative = 0;
        } else if (cmp > 0) {
            digits = aic_rt_numeric_sub_digits(lhs_digits, lhs_len, rhs_digits, rhs_len, &digits_len);
            negative = lhs_negative;
        } else {
            digits = aic_rt_numeric_sub_digits(rhs_digits, rhs_len, lhs_digits, lhs_len, &digits_len);
            negative = rhs_negative;
        }
    }
    if (digits == NULL) {
        return 0;
    }
    if (aic_rt_numeric_is_zero_digits(digits, digits_len)) {
        negative = 0;
    }
    if (out_negative != NULL) {
        *out_negative = negative;
    }
    if (out_digits != NULL) {
        *out_digits = digits;
    } else {
        free(digits);
    }
    if (out_digits_len != NULL) {
        *out_digits_len = digits_len;
    }
    return 1;
}

static int aic_rt_numeric_parse_integer_digits(
    const char* text_ptr,
    int64_t text_len,
    int allow_negative,
    int* out_negative,
    char** out_digits,
    size_t* out_digits_len,
    int* out_error_code
) {
    if (out_negative != NULL) {
        *out_negative = 0;
    }
    if (out_digits != NULL) {
        *out_digits = NULL;
    }
    if (out_digits_len != NULL) {
        *out_digits_len = 0;
    }
    if (out_error_code != NULL) {
        *out_error_code = AIC_RT_NUMERIC_PARSE_OK;
    }

    size_t start = 0;
    size_t end = 0;
    if (!aic_rt_numeric_trim_slice(text_ptr, text_len, &start, &end)) {
        if (out_error_code != NULL) {
            *out_error_code = AIC_RT_NUMERIC_PARSE_INVALID_INPUT;
        }
        return 0;
    }
    if (start >= end) {
        if (out_error_code != NULL) {
            *out_error_code = AIC_RT_NUMERIC_PARSE_EMPTY;
        }
        return 0;
    }

    int negative = 0;
    char lead = text_ptr[start];
    if (lead == '+' || lead == '-') {
        negative = lead == '-';
        start += 1;
    }
    if (start >= end) {
        if (out_error_code != NULL) {
            *out_error_code = AIC_RT_NUMERIC_PARSE_NO_DIGITS;
        }
        return 0;
    }
    if (negative && !allow_negative) {
        if (out_error_code != NULL) {
            *out_error_code = AIC_RT_NUMERIC_PARSE_NEGATIVE;
        }
        return 0;
    }

    for (size_t i = start; i < end; ++i) {
        if (text_ptr[i] < '0' || text_ptr[i] > '9') {
            if (out_error_code != NULL) {
                *out_error_code = AIC_RT_NUMERIC_PARSE_INVALID_CHAR;
            }
            return 0;
        }
    }

    size_t non_zero = start;
    while (non_zero < end && text_ptr[non_zero] == '0') {
        non_zero += 1;
    }
    size_t digits_start = non_zero;
    size_t digits_len = end - digits_start;
    if (digits_len == 0) {
        digits_start = end - 1;
        digits_len = 1;
        negative = 0;
    }
    char* digits = aic_rt_numeric_copy_bytes(text_ptr + digits_start, digits_len);
    if (digits == NULL) {
        if (out_error_code != NULL) {
            *out_error_code = AIC_RT_NUMERIC_PARSE_ALLOC;
        }
        return 0;
    }
    if (out_negative != NULL) {
        *out_negative = negative;
    }
    if (out_digits != NULL) {
        *out_digits = digits;
    } else {
        free(digits);
    }
    if (out_digits_len != NULL) {
        *out_digits_len = digits_len;
    }
    return 1;
}

static const char* aic_rt_numeric_bigint_parse_error(int code) {
    switch (code) {
        case AIC_RT_NUMERIC_PARSE_INVALID_INPUT:
            return "invalid bigint: invalid input";
        case AIC_RT_NUMERIC_PARSE_EMPTY:
            return "invalid bigint: empty";
        case AIC_RT_NUMERIC_PARSE_NO_DIGITS:
            return "invalid bigint: no digits";
        case AIC_RT_NUMERIC_PARSE_INVALID_CHAR:
            return "invalid bigint: invalid character";
        case AIC_RT_NUMERIC_PARSE_ALLOC:
            return "invalid bigint: allocation failed";
        default:
            return "invalid bigint: parse failed";
    }
}

static const char* aic_rt_numeric_biguint_parse_error(int code) {
    switch (code) {
        case AIC_RT_NUMERIC_PARSE_INVALID_INPUT:
            return "invalid biguint: invalid input";
        case AIC_RT_NUMERIC_PARSE_EMPTY:
            return "invalid biguint: empty";
        case AIC_RT_NUMERIC_PARSE_NO_DIGITS:
            return "invalid biguint: no digits";
        case AIC_RT_NUMERIC_PARSE_INVALID_CHAR:
            return "invalid biguint: invalid character";
        case AIC_RT_NUMERIC_PARSE_NEGATIVE:
            return "invalid biguint: negative value";
        case AIC_RT_NUMERIC_PARSE_ALLOC:
            return "invalid biguint: allocation failed";
        default:
            return "invalid biguint: parse failed";
    }
}

static int64_t aic_rt_numeric_finish_bigint_result(
    int negative,
    char* digits,
    size_t digits_len,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    size_t text_len = 0;
    char* text = aic_rt_numeric_build_signed_text(negative, digits, digits_len, &text_len);
    free(digits);
    if (text == NULL || !aic_rt_numeric_emit_string(text, text_len, out_ptr, out_len)) {
        return aic_rt_numeric_write_error("invalid bigint: allocation failed", out_err_ptr, out_err_len);
    }
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);
    return 0;
}

static int64_t aic_rt_numeric_finish_biguint_result(
    char* digits,
    size_t digits_len,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    if (!aic_rt_numeric_emit_string(digits, digits_len, out_ptr, out_len)) {
        return aic_rt_numeric_write_error("invalid biguint: allocation failed", out_err_ptr, out_err_len);
    }
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);
    return 0;
}

int64_t aic_rt_numeric_bigint_parse(
    const char* text_ptr,
    int64_t text_len,
    int64_t text_cap,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    (void)text_cap;
    aic_rt_numeric_reset_string(out_ptr, out_len);
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);
    int negative = 0;
    char* digits = NULL;
    size_t digits_len = 0;
    int error_code = AIC_RT_NUMERIC_PARSE_OK;
    if (!aic_rt_numeric_parse_integer_digits(
            text_ptr,
            text_len,
            1,
            &negative,
            &digits,
            &digits_len,
            &error_code)) {
        return aic_rt_numeric_write_error(
            aic_rt_numeric_bigint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }
    return aic_rt_numeric_finish_bigint_result(
        negative,
        digits,
        digits_len,
        out_ptr,
        out_len,
        out_err_ptr,
        out_err_len);
}

int64_t aic_rt_numeric_bigint_add(
    const char* lhs_ptr,
    int64_t lhs_len,
    int64_t lhs_cap,
    const char* rhs_ptr,
    int64_t rhs_len,
    int64_t rhs_cap,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    (void)lhs_cap;
    (void)rhs_cap;
    aic_rt_numeric_reset_string(out_ptr, out_len);
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);

    int lhs_negative = 0;
    int rhs_negative = 0;
    char* lhs_digits = NULL;
    char* rhs_digits = NULL;
    size_t lhs_digits_len = 0;
    size_t rhs_digits_len = 0;
    int error_code = AIC_RT_NUMERIC_PARSE_OK;
    if (!aic_rt_numeric_parse_integer_digits(
            lhs_ptr,
            lhs_len,
            1,
            &lhs_negative,
            &lhs_digits,
            &lhs_digits_len,
            &error_code)) {
        return aic_rt_numeric_write_error(
            aic_rt_numeric_bigint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }
    if (!aic_rt_numeric_parse_integer_digits(
            rhs_ptr,
            rhs_len,
            1,
            &rhs_negative,
            &rhs_digits,
            &rhs_digits_len,
            &error_code)) {
        free(lhs_digits);
        return aic_rt_numeric_write_error(
            aic_rt_numeric_bigint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }

    int result_negative = 0;
    char* result_digits = NULL;
    size_t result_len = 0;
    int ok = aic_rt_numeric_signed_add(
        lhs_negative,
        lhs_digits,
        lhs_digits_len,
        rhs_negative,
        rhs_digits,
        rhs_digits_len,
        &result_negative,
        &result_digits,
        &result_len);
    free(lhs_digits);
    free(rhs_digits);
    if (!ok) {
        return aic_rt_numeric_write_error("invalid bigint: allocation failed", out_err_ptr, out_err_len);
    }
    return aic_rt_numeric_finish_bigint_result(
        result_negative,
        result_digits,
        result_len,
        out_ptr,
        out_len,
        out_err_ptr,
        out_err_len);
}

int64_t aic_rt_numeric_bigint_sub(
    const char* lhs_ptr,
    int64_t lhs_len,
    int64_t lhs_cap,
    const char* rhs_ptr,
    int64_t rhs_len,
    int64_t rhs_cap,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    (void)lhs_cap;
    (void)rhs_cap;
    aic_rt_numeric_reset_string(out_ptr, out_len);
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);

    int lhs_negative = 0;
    int rhs_negative = 0;
    char* lhs_digits = NULL;
    char* rhs_digits = NULL;
    size_t lhs_digits_len = 0;
    size_t rhs_digits_len = 0;
    int error_code = AIC_RT_NUMERIC_PARSE_OK;
    if (!aic_rt_numeric_parse_integer_digits(
            lhs_ptr,
            lhs_len,
            1,
            &lhs_negative,
            &lhs_digits,
            &lhs_digits_len,
            &error_code)) {
        return aic_rt_numeric_write_error(
            aic_rt_numeric_bigint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }
    if (!aic_rt_numeric_parse_integer_digits(
            rhs_ptr,
            rhs_len,
            1,
            &rhs_negative,
            &rhs_digits,
            &rhs_digits_len,
            &error_code)) {
        free(lhs_digits);
        return aic_rt_numeric_write_error(
            aic_rt_numeric_bigint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }

    if (!aic_rt_numeric_is_zero_digits(rhs_digits, rhs_digits_len)) {
        rhs_negative = rhs_negative ? 0 : 1;
    }
    int result_negative = 0;
    char* result_digits = NULL;
    size_t result_len = 0;
    int ok = aic_rt_numeric_signed_add(
        lhs_negative,
        lhs_digits,
        lhs_digits_len,
        rhs_negative,
        rhs_digits,
        rhs_digits_len,
        &result_negative,
        &result_digits,
        &result_len);
    free(lhs_digits);
    free(rhs_digits);
    if (!ok) {
        return aic_rt_numeric_write_error("invalid bigint: allocation failed", out_err_ptr, out_err_len);
    }
    return aic_rt_numeric_finish_bigint_result(
        result_negative,
        result_digits,
        result_len,
        out_ptr,
        out_len,
        out_err_ptr,
        out_err_len);
}

int64_t aic_rt_numeric_bigint_mul(
    const char* lhs_ptr,
    int64_t lhs_len,
    int64_t lhs_cap,
    const char* rhs_ptr,
    int64_t rhs_len,
    int64_t rhs_cap,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    (void)lhs_cap;
    (void)rhs_cap;
    aic_rt_numeric_reset_string(out_ptr, out_len);
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);

    int lhs_negative = 0;
    int rhs_negative = 0;
    char* lhs_digits = NULL;
    char* rhs_digits = NULL;
    size_t lhs_digits_len = 0;
    size_t rhs_digits_len = 0;
    int error_code = AIC_RT_NUMERIC_PARSE_OK;
    if (!aic_rt_numeric_parse_integer_digits(
            lhs_ptr,
            lhs_len,
            1,
            &lhs_negative,
            &lhs_digits,
            &lhs_digits_len,
            &error_code)) {
        return aic_rt_numeric_write_error(
            aic_rt_numeric_bigint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }
    if (!aic_rt_numeric_parse_integer_digits(
            rhs_ptr,
            rhs_len,
            1,
            &rhs_negative,
            &rhs_digits,
            &rhs_digits_len,
            &error_code)) {
        free(lhs_digits);
        return aic_rt_numeric_write_error(
            aic_rt_numeric_bigint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }
    size_t result_len = 0;
    char* result_digits = aic_rt_numeric_mul_digits(
        lhs_digits,
        lhs_digits_len,
        rhs_digits,
        rhs_digits_len,
        &result_len);
    int result_negative =
        (!aic_rt_numeric_is_zero_digits(result_digits, result_len) && lhs_negative != rhs_negative)
            ? 1
            : 0;
    free(lhs_digits);
    free(rhs_digits);
    if (result_digits == NULL) {
        return aic_rt_numeric_write_error("invalid bigint: allocation failed", out_err_ptr, out_err_len);
    }
    return aic_rt_numeric_finish_bigint_result(
        result_negative,
        result_digits,
        result_len,
        out_ptr,
        out_len,
        out_err_ptr,
        out_err_len);
}

int64_t aic_rt_numeric_bigint_div(
    const char* lhs_ptr,
    int64_t lhs_len,
    int64_t lhs_cap,
    const char* rhs_ptr,
    int64_t rhs_len,
    int64_t rhs_cap,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    (void)lhs_cap;
    (void)rhs_cap;
    aic_rt_numeric_reset_string(out_ptr, out_len);
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);

    int lhs_negative = 0;
    int rhs_negative = 0;
    char* lhs_digits = NULL;
    char* rhs_digits = NULL;
    size_t lhs_digits_len = 0;
    size_t rhs_digits_len = 0;
    int error_code = AIC_RT_NUMERIC_PARSE_OK;
    if (!aic_rt_numeric_parse_integer_digits(
            lhs_ptr,
            lhs_len,
            1,
            &lhs_negative,
            &lhs_digits,
            &lhs_digits_len,
            &error_code)) {
        return aic_rt_numeric_write_error(
            aic_rt_numeric_bigint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }
    if (!aic_rt_numeric_parse_integer_digits(
            rhs_ptr,
            rhs_len,
            1,
            &rhs_negative,
            &rhs_digits,
            &rhs_digits_len,
            &error_code)) {
        free(lhs_digits);
        return aic_rt_numeric_write_error(
            aic_rt_numeric_bigint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }
    if (aic_rt_numeric_is_zero_digits(rhs_digits, rhs_digits_len)) {
        free(lhs_digits);
        free(rhs_digits);
        return aic_rt_numeric_write_error("bigint division by zero", out_err_ptr, out_err_len);
    }
    size_t result_len = 0;
    char* result_digits =
        aic_rt_numeric_divide_digits(lhs_digits, lhs_digits_len, rhs_digits, rhs_digits_len, &result_len);
    int result_negative =
        (!aic_rt_numeric_is_zero_digits(result_digits, result_len) && lhs_negative != rhs_negative)
            ? 1
            : 0;
    free(lhs_digits);
    free(rhs_digits);
    if (result_digits == NULL) {
        return aic_rt_numeric_write_error("invalid bigint: allocation failed", out_err_ptr, out_err_len);
    }
    return aic_rt_numeric_finish_bigint_result(
        result_negative,
        result_digits,
        result_len,
        out_ptr,
        out_len,
        out_err_ptr,
        out_err_len);
}

int64_t aic_rt_numeric_biguint_parse(
    const char* text_ptr,
    int64_t text_len,
    int64_t text_cap,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    (void)text_cap;
    aic_rt_numeric_reset_string(out_ptr, out_len);
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);
    int negative = 0;
    char* digits = NULL;
    size_t digits_len = 0;
    int error_code = AIC_RT_NUMERIC_PARSE_OK;
    if (!aic_rt_numeric_parse_integer_digits(
            text_ptr,
            text_len,
            0,
            &negative,
            &digits,
            &digits_len,
            &error_code)) {
        return aic_rt_numeric_write_error(
            aic_rt_numeric_biguint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }
    (void)negative;
    return aic_rt_numeric_finish_biguint_result(
        digits,
        digits_len,
        out_ptr,
        out_len,
        out_err_ptr,
        out_err_len);
}

int64_t aic_rt_numeric_biguint_add(
    const char* lhs_ptr,
    int64_t lhs_len,
    int64_t lhs_cap,
    const char* rhs_ptr,
    int64_t rhs_len,
    int64_t rhs_cap,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    (void)lhs_cap;
    (void)rhs_cap;
    aic_rt_numeric_reset_string(out_ptr, out_len);
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);

    int lhs_negative = 0;
    int rhs_negative = 0;
    char* lhs_digits = NULL;
    char* rhs_digits = NULL;
    size_t lhs_digits_len = 0;
    size_t rhs_digits_len = 0;
    int error_code = AIC_RT_NUMERIC_PARSE_OK;
    if (!aic_rt_numeric_parse_integer_digits(
            lhs_ptr,
            lhs_len,
            0,
            &lhs_negative,
            &lhs_digits,
            &lhs_digits_len,
            &error_code)) {
        return aic_rt_numeric_write_error(
            aic_rt_numeric_biguint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }
    if (!aic_rt_numeric_parse_integer_digits(
            rhs_ptr,
            rhs_len,
            0,
            &rhs_negative,
            &rhs_digits,
            &rhs_digits_len,
            &error_code)) {
        free(lhs_digits);
        return aic_rt_numeric_write_error(
            aic_rt_numeric_biguint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }
    (void)lhs_negative;
    (void)rhs_negative;
    size_t result_len = 0;
    char* result_digits =
        aic_rt_numeric_add_digits(lhs_digits, lhs_digits_len, rhs_digits, rhs_digits_len, &result_len);
    free(lhs_digits);
    free(rhs_digits);
    if (result_digits == NULL) {
        return aic_rt_numeric_write_error("invalid biguint: allocation failed", out_err_ptr, out_err_len);
    }
    return aic_rt_numeric_finish_biguint_result(
        result_digits,
        result_len,
        out_ptr,
        out_len,
        out_err_ptr,
        out_err_len);
}

int64_t aic_rt_numeric_biguint_sub(
    const char* lhs_ptr,
    int64_t lhs_len,
    int64_t lhs_cap,
    const char* rhs_ptr,
    int64_t rhs_len,
    int64_t rhs_cap,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    (void)lhs_cap;
    (void)rhs_cap;
    aic_rt_numeric_reset_string(out_ptr, out_len);
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);

    int lhs_negative = 0;
    int rhs_negative = 0;
    char* lhs_digits = NULL;
    char* rhs_digits = NULL;
    size_t lhs_digits_len = 0;
    size_t rhs_digits_len = 0;
    int error_code = AIC_RT_NUMERIC_PARSE_OK;
    if (!aic_rt_numeric_parse_integer_digits(
            lhs_ptr,
            lhs_len,
            0,
            &lhs_negative,
            &lhs_digits,
            &lhs_digits_len,
            &error_code)) {
        return aic_rt_numeric_write_error(
            aic_rt_numeric_biguint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }
    if (!aic_rt_numeric_parse_integer_digits(
            rhs_ptr,
            rhs_len,
            0,
            &rhs_negative,
            &rhs_digits,
            &rhs_digits_len,
            &error_code)) {
        free(lhs_digits);
        return aic_rt_numeric_write_error(
            aic_rt_numeric_biguint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }
    (void)lhs_negative;
    (void)rhs_negative;
    if (aic_rt_numeric_cmp_digits(lhs_digits, lhs_digits_len, rhs_digits, rhs_digits_len) < 0) {
        free(lhs_digits);
        free(rhs_digits);
        return aic_rt_numeric_write_error("biguint subtraction underflow", out_err_ptr, out_err_len);
    }
    size_t result_len = 0;
    char* result_digits =
        aic_rt_numeric_sub_digits(lhs_digits, lhs_digits_len, rhs_digits, rhs_digits_len, &result_len);
    free(lhs_digits);
    free(rhs_digits);
    if (result_digits == NULL) {
        return aic_rt_numeric_write_error("invalid biguint: allocation failed", out_err_ptr, out_err_len);
    }
    return aic_rt_numeric_finish_biguint_result(
        result_digits,
        result_len,
        out_ptr,
        out_len,
        out_err_ptr,
        out_err_len);
}

int64_t aic_rt_numeric_biguint_mul(
    const char* lhs_ptr,
    int64_t lhs_len,
    int64_t lhs_cap,
    const char* rhs_ptr,
    int64_t rhs_len,
    int64_t rhs_cap,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    (void)lhs_cap;
    (void)rhs_cap;
    aic_rt_numeric_reset_string(out_ptr, out_len);
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);

    int lhs_negative = 0;
    int rhs_negative = 0;
    char* lhs_digits = NULL;
    char* rhs_digits = NULL;
    size_t lhs_digits_len = 0;
    size_t rhs_digits_len = 0;
    int error_code = AIC_RT_NUMERIC_PARSE_OK;
    if (!aic_rt_numeric_parse_integer_digits(
            lhs_ptr,
            lhs_len,
            0,
            &lhs_negative,
            &lhs_digits,
            &lhs_digits_len,
            &error_code)) {
        return aic_rt_numeric_write_error(
            aic_rt_numeric_biguint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }
    if (!aic_rt_numeric_parse_integer_digits(
            rhs_ptr,
            rhs_len,
            0,
            &rhs_negative,
            &rhs_digits,
            &rhs_digits_len,
            &error_code)) {
        free(lhs_digits);
        return aic_rt_numeric_write_error(
            aic_rt_numeric_biguint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }
    (void)lhs_negative;
    (void)rhs_negative;
    size_t result_len = 0;
    char* result_digits = aic_rt_numeric_mul_digits(
        lhs_digits,
        lhs_digits_len,
        rhs_digits,
        rhs_digits_len,
        &result_len);
    free(lhs_digits);
    free(rhs_digits);
    if (result_digits == NULL) {
        return aic_rt_numeric_write_error("invalid biguint: allocation failed", out_err_ptr, out_err_len);
    }
    return aic_rt_numeric_finish_biguint_result(
        result_digits,
        result_len,
        out_ptr,
        out_len,
        out_err_ptr,
        out_err_len);
}

int64_t aic_rt_numeric_biguint_div(
    const char* lhs_ptr,
    int64_t lhs_len,
    int64_t lhs_cap,
    const char* rhs_ptr,
    int64_t rhs_len,
    int64_t rhs_cap,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    (void)lhs_cap;
    (void)rhs_cap;
    aic_rt_numeric_reset_string(out_ptr, out_len);
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);

    int lhs_negative = 0;
    int rhs_negative = 0;
    char* lhs_digits = NULL;
    char* rhs_digits = NULL;
    size_t lhs_digits_len = 0;
    size_t rhs_digits_len = 0;
    int error_code = AIC_RT_NUMERIC_PARSE_OK;
    if (!aic_rt_numeric_parse_integer_digits(
            lhs_ptr,
            lhs_len,
            0,
            &lhs_negative,
            &lhs_digits,
            &lhs_digits_len,
            &error_code)) {
        return aic_rt_numeric_write_error(
            aic_rt_numeric_biguint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }
    if (!aic_rt_numeric_parse_integer_digits(
            rhs_ptr,
            rhs_len,
            0,
            &rhs_negative,
            &rhs_digits,
            &rhs_digits_len,
            &error_code)) {
        free(lhs_digits);
        return aic_rt_numeric_write_error(
            aic_rt_numeric_biguint_parse_error(error_code),
            out_err_ptr,
            out_err_len);
    }
    (void)lhs_negative;
    (void)rhs_negative;
    if (aic_rt_numeric_is_zero_digits(rhs_digits, rhs_digits_len)) {
        free(lhs_digits);
        free(rhs_digits);
        return aic_rt_numeric_write_error("biguint division by zero", out_err_ptr, out_err_len);
    }
    size_t result_len = 0;
    char* result_digits =
        aic_rt_numeric_divide_digits(lhs_digits, lhs_digits_len, rhs_digits, rhs_digits_len, &result_len);
    free(lhs_digits);
    free(rhs_digits);
    if (result_digits == NULL) {
        return aic_rt_numeric_write_error("invalid biguint: allocation failed", out_err_ptr, out_err_len);
    }
    return aic_rt_numeric_finish_biguint_result(
        result_digits,
        result_len,
        out_ptr,
        out_len,
        out_err_ptr,
        out_err_len);
}

static int aic_rt_numeric_parse_decimal_parts(
    const char* text_ptr,
    int64_t text_len,
    int* out_negative,
    char** out_digits,
    size_t* out_digits_len,
    int64_t* out_scale,
    int* out_error_code
) {
    if (out_negative != NULL) {
        *out_negative = 0;
    }
    if (out_digits != NULL) {
        *out_digits = NULL;
    }
    if (out_digits_len != NULL) {
        *out_digits_len = 0;
    }
    if (out_scale != NULL) {
        *out_scale = 0;
    }
    if (out_error_code != NULL) {
        *out_error_code = AIC_RT_NUMERIC_DECIMAL_OK;
    }

    size_t start = 0;
    size_t end = 0;
    if (!aic_rt_numeric_trim_slice(text_ptr, text_len, &start, &end)) {
        if (out_error_code != NULL) {
            *out_error_code = AIC_RT_NUMERIC_DECIMAL_INVALID_INPUT;
        }
        return 0;
    }
    if (start >= end) {
        if (out_error_code != NULL) {
            *out_error_code = AIC_RT_NUMERIC_DECIMAL_EMPTY;
        }
        return 0;
    }

    int negative = 0;
    if (text_ptr[start] == '+' || text_ptr[start] == '-') {
        negative = text_ptr[start] == '-';
        start += 1;
    }
    if (start >= end) {
        if (out_error_code != NULL) {
            *out_error_code = AIC_RT_NUMERIC_DECIMAL_MALFORMED;
        }
        return 0;
    }

    size_t raw_len = end - start;
    char* digits = (char*)malloc(raw_len + 1);

    size_t digits_len = 0;
    int64_t scale = 0;
    int seen_dot = 0;
    int seen_digit = 0;
    for (size_t i = start; i < end; ++i) {
        char ch = text_ptr[i];
        if (ch >= '0' && ch <= '9') {
            digits[digits_len] = ch;
            digits_len += 1;
            seen_digit = 1;
            if (seen_dot) {
                if (scale == INT64_MAX) {
                    free(digits);
                    if (out_error_code != NULL) {
                        *out_error_code = AIC_RT_NUMERIC_DECIMAL_MALFORMED;
                    }
                    return 0;
                }
                scale += 1;
            }
        } else if (ch == '.' && !seen_dot) {
            seen_dot = 1;
        } else {
            free(digits);
            if (out_error_code != NULL) {
                *out_error_code = AIC_RT_NUMERIC_DECIMAL_MALFORMED;
            }
            return 0;
        }
    }
    if (!seen_digit || digits_len == 0) {
        free(digits);
        if (out_error_code != NULL) {
            *out_error_code = AIC_RT_NUMERIC_DECIMAL_MALFORMED;
        }
        return 0;
    }
    digits[digits_len] = '\0';

    size_t leading = 0;
    while (leading + 1 < digits_len && digits[leading] == '0') {
        leading += 1;
    }
    if (leading > 0) {
        memmove(digits, digits + leading, digits_len - leading + 1);
        digits_len -= leading;
    }
    while (scale > 0 && digits_len > 1 && digits[digits_len - 1] == '0') {
        digits_len -= 1;
        digits[digits_len] = '\0';
        scale -= 1;
    }
    if (digits_len == 1 && digits[0] == '0') {
        negative = 0;
        scale = 0;
    }

    if (out_negative != NULL) {
        *out_negative = negative;
    }
    if (out_digits != NULL) {
        *out_digits = digits;
    } else {
        free(digits);
    }
    if (out_digits_len != NULL) {
        *out_digits_len = digits_len;
    }
    if (out_scale != NULL) {
        *out_scale = scale;
    }
    return 1;
}

static const char* aic_rt_numeric_decimal_error(int code) {
    switch (code) {
        case AIC_RT_NUMERIC_DECIMAL_INVALID_INPUT:
            return "invalid decimal: invalid input";
        case AIC_RT_NUMERIC_DECIMAL_EMPTY:
            return "invalid decimal: empty";
        case AIC_RT_NUMERIC_DECIMAL_MALFORMED:
            return "invalid decimal: malformed";
        case AIC_RT_NUMERIC_DECIMAL_ALLOC:
            return "invalid decimal: allocation failed";
        default:
            return "invalid decimal: parse failed";
    }
}

static void aic_rt_numeric_normalize_decimal_parts(
    int* io_negative,
    char* digits,
    size_t* io_digits_len,
    int64_t* io_scale
) {
    if (digits == NULL || io_digits_len == NULL || io_scale == NULL) {
        return;
    }
    size_t len = *io_digits_len;
    int64_t scale = *io_scale;

    size_t leading = 0;
    while (leading + 1 < len && digits[leading] == '0') {
        leading += 1;
    }
    if (leading > 0) {
        memmove(digits, digits + leading, len - leading + 1);
        len -= leading;
    }
    while (scale > 0 && len > 1 && digits[len - 1] == '0') {
        len -= 1;
        digits[len] = '\0';
        scale -= 1;
    }
    if (len == 1 && digits[0] == '0') {
        scale = 0;
        if (io_negative != NULL) {
            *io_negative = 0;
        }
    }
    *io_digits_len = len;
    *io_scale = scale;
}

static char* aic_rt_numeric_build_decimal_text(
    int negative,
    const char* digits,
    size_t digits_len,
    int64_t scale,
    size_t* out_len
) {
    if (digits == NULL || digits_len == 0 || scale < 0) {
        return NULL;
    }
    if (aic_rt_numeric_is_zero_digits(digits, digits_len)) {
        if (out_len != NULL) {
            *out_len = 1;
        }
        return aic_rt_numeric_copy_bytes("0", 1);
    }

    size_t scale_n = (size_t)scale;
    if ((int64_t)scale_n != scale) {
        return NULL;
    }
    size_t sign_len = negative ? 1 : 0;
    if (scale_n == 0) {
        return aic_rt_numeric_build_signed_text(negative, digits, digits_len, out_len);
    }

    size_t total = 0;
    if (scale_n >= digits_len) {
        size_t zero_prefix = scale_n - digits_len;
        if (digits_len > SIZE_MAX - zero_prefix) {
            return NULL;
        }
        size_t frac_len = zero_prefix + digits_len;
        if (frac_len > SIZE_MAX - 2 - sign_len) {
            return NULL;
        }
        total = sign_len + 2 + frac_len;
        char* out = (char*)malloc(total + 1);
        size_t write = 0;
        if (negative) {
            out[write++] = '-';
        }
        out[write++] = '0';
        out[write++] = '.';
        if (zero_prefix > 0) {
            memset(out + write, '0', zero_prefix);
            write += zero_prefix;
        }
        memcpy(out + write, digits, digits_len);
        out[total] = '\0';
        if (out_len != NULL) {
            *out_len = total;
        }
        return out;
    }

    size_t integer_len = digits_len - scale_n;
    if (integer_len > SIZE_MAX - scale_n - 1 - sign_len) {
        return NULL;
    }
    total = sign_len + integer_len + 1 + scale_n;
    char* out = (char*)malloc(total + 1);
    size_t write = 0;
    if (negative) {
        out[write++] = '-';
    }
    memcpy(out + write, digits, integer_len);
    write += integer_len;
    out[write++] = '.';
    memcpy(out + write, digits + integer_len, scale_n);
    out[total] = '\0';
    if (out_len != NULL) {
        *out_len = total;
    }
    return out;
}

static int64_t aic_rt_numeric_finish_decimal_result(
    int negative,
    char* digits,
    size_t digits_len,
    int64_t scale,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    size_t text_len = 0;
    char* text = aic_rt_numeric_build_decimal_text(negative, digits, digits_len, scale, &text_len);
    free(digits);
    if (text == NULL || !aic_rt_numeric_emit_string(text, text_len, out_ptr, out_len)) {
        return aic_rt_numeric_write_error("invalid decimal: allocation failed", out_err_ptr, out_err_len);
    }
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);
    return 0;
}

int64_t aic_rt_numeric_decimal_parse(
    const char* text_ptr,
    int64_t text_len,
    int64_t text_cap,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    (void)text_cap;
    aic_rt_numeric_reset_string(out_ptr, out_len);
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);

    int negative = 0;
    char* digits = NULL;
    size_t digits_len = 0;
    int64_t scale = 0;
    int error_code = AIC_RT_NUMERIC_DECIMAL_OK;
    if (!aic_rt_numeric_parse_decimal_parts(
            text_ptr,
            text_len,
            &negative,
            &digits,
            &digits_len,
            &scale,
            &error_code)) {
        return aic_rt_numeric_write_error(
            aic_rt_numeric_decimal_error(error_code),
            out_err_ptr,
            out_err_len);
    }
    return aic_rt_numeric_finish_decimal_result(
        negative,
        digits,
        digits_len,
        scale,
        out_ptr,
        out_len,
        out_err_ptr,
        out_err_len);
}

int64_t aic_rt_numeric_decimal_add(
    const char* lhs_ptr,
    int64_t lhs_len,
    int64_t lhs_cap,
    const char* rhs_ptr,
    int64_t rhs_len,
    int64_t rhs_cap,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    (void)lhs_cap;
    (void)rhs_cap;
    aic_rt_numeric_reset_string(out_ptr, out_len);
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);

    int lhs_negative = 0;
    int rhs_negative = 0;
    char* lhs_digits = NULL;
    char* rhs_digits = NULL;
    size_t lhs_digits_len = 0;
    size_t rhs_digits_len = 0;
    int64_t lhs_scale = 0;
    int64_t rhs_scale = 0;
    int error_code = AIC_RT_NUMERIC_DECIMAL_OK;
    if (!aic_rt_numeric_parse_decimal_parts(
            lhs_ptr,
            lhs_len,
            &lhs_negative,
            &lhs_digits,
            &lhs_digits_len,
            &lhs_scale,
            &error_code)) {
        return aic_rt_numeric_write_error(aic_rt_numeric_decimal_error(error_code), out_err_ptr, out_err_len);
    }
    if (!aic_rt_numeric_parse_decimal_parts(
            rhs_ptr,
            rhs_len,
            &rhs_negative,
            &rhs_digits,
            &rhs_digits_len,
            &rhs_scale,
            &error_code)) {
        free(lhs_digits);
        return aic_rt_numeric_write_error(aic_rt_numeric_decimal_error(error_code), out_err_ptr, out_err_len);
    }

    int64_t target_scale = lhs_scale > rhs_scale ? lhs_scale : rhs_scale;
    size_t lhs_scaled_len = 0;
    size_t rhs_scaled_len = 0;
    char* lhs_scaled = aic_rt_numeric_append_zeros(
        lhs_digits,
        lhs_digits_len,
        (size_t)(target_scale - lhs_scale),
        &lhs_scaled_len);
    char* rhs_scaled = aic_rt_numeric_append_zeros(
        rhs_digits,
        rhs_digits_len,
        (size_t)(target_scale - rhs_scale),
        &rhs_scaled_len);
    free(lhs_digits);
    free(rhs_digits);
    if (lhs_scaled == NULL || rhs_scaled == NULL) {
        free(lhs_scaled);
        free(rhs_scaled);
        return aic_rt_numeric_write_error("invalid decimal: allocation failed", out_err_ptr, out_err_len);
    }

    int result_negative = 0;
    char* result_digits = NULL;
    size_t result_len = 0;
    int ok = aic_rt_numeric_signed_add(
        lhs_negative,
        lhs_scaled,
        lhs_scaled_len,
        rhs_negative,
        rhs_scaled,
        rhs_scaled_len,
        &result_negative,
        &result_digits,
        &result_len);
    free(lhs_scaled);
    free(rhs_scaled);
    if (!ok) {
        return aic_rt_numeric_write_error("invalid decimal: allocation failed", out_err_ptr, out_err_len);
    }
    int64_t result_scale = target_scale;
    aic_rt_numeric_normalize_decimal_parts(&result_negative, result_digits, &result_len, &result_scale);
    return aic_rt_numeric_finish_decimal_result(
        result_negative,
        result_digits,
        result_len,
        result_scale,
        out_ptr,
        out_len,
        out_err_ptr,
        out_err_len);
}

int64_t aic_rt_numeric_decimal_sub(
    const char* lhs_ptr,
    int64_t lhs_len,
    int64_t lhs_cap,
    const char* rhs_ptr,
    int64_t rhs_len,
    int64_t rhs_cap,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    (void)lhs_cap;
    (void)rhs_cap;
    aic_rt_numeric_reset_string(out_ptr, out_len);
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);

    int lhs_negative = 0;
    int rhs_negative = 0;
    char* lhs_digits = NULL;
    char* rhs_digits = NULL;
    size_t lhs_digits_len = 0;
    size_t rhs_digits_len = 0;
    int64_t lhs_scale = 0;
    int64_t rhs_scale = 0;
    int error_code = AIC_RT_NUMERIC_DECIMAL_OK;
    if (!aic_rt_numeric_parse_decimal_parts(
            lhs_ptr,
            lhs_len,
            &lhs_negative,
            &lhs_digits,
            &lhs_digits_len,
            &lhs_scale,
            &error_code)) {
        return aic_rt_numeric_write_error(aic_rt_numeric_decimal_error(error_code), out_err_ptr, out_err_len);
    }
    if (!aic_rt_numeric_parse_decimal_parts(
            rhs_ptr,
            rhs_len,
            &rhs_negative,
            &rhs_digits,
            &rhs_digits_len,
            &rhs_scale,
            &error_code)) {
        free(lhs_digits);
        return aic_rt_numeric_write_error(aic_rt_numeric_decimal_error(error_code), out_err_ptr, out_err_len);
    }

    int64_t target_scale = lhs_scale > rhs_scale ? lhs_scale : rhs_scale;
    size_t lhs_scaled_len = 0;
    size_t rhs_scaled_len = 0;
    char* lhs_scaled = aic_rt_numeric_append_zeros(
        lhs_digits,
        lhs_digits_len,
        (size_t)(target_scale - lhs_scale),
        &lhs_scaled_len);
    char* rhs_scaled = aic_rt_numeric_append_zeros(
        rhs_digits,
        rhs_digits_len,
        (size_t)(target_scale - rhs_scale),
        &rhs_scaled_len);
    int rhs_effective_negative = rhs_negative;
    if (!aic_rt_numeric_is_zero_digits(rhs_scaled, rhs_scaled_len)) {
        rhs_effective_negative = rhs_effective_negative ? 0 : 1;
    }
    free(lhs_digits);
    free(rhs_digits);
    if (lhs_scaled == NULL || rhs_scaled == NULL) {
        free(lhs_scaled);
        free(rhs_scaled);
        return aic_rt_numeric_write_error("invalid decimal: allocation failed", out_err_ptr, out_err_len);
    }

    int result_negative = 0;
    char* result_digits = NULL;
    size_t result_len = 0;
    int ok = aic_rt_numeric_signed_add(
        lhs_negative,
        lhs_scaled,
        lhs_scaled_len,
        rhs_effective_negative,
        rhs_scaled,
        rhs_scaled_len,
        &result_negative,
        &result_digits,
        &result_len);
    free(lhs_scaled);
    free(rhs_scaled);
    if (!ok) {
        return aic_rt_numeric_write_error("invalid decimal: allocation failed", out_err_ptr, out_err_len);
    }
    int64_t result_scale = target_scale;
    aic_rt_numeric_normalize_decimal_parts(&result_negative, result_digits, &result_len, &result_scale);
    return aic_rt_numeric_finish_decimal_result(
        result_negative,
        result_digits,
        result_len,
        result_scale,
        out_ptr,
        out_len,
        out_err_ptr,
        out_err_len);
}

int64_t aic_rt_numeric_decimal_mul(
    const char* lhs_ptr,
    int64_t lhs_len,
    int64_t lhs_cap,
    const char* rhs_ptr,
    int64_t rhs_len,
    int64_t rhs_cap,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    (void)lhs_cap;
    (void)rhs_cap;
    aic_rt_numeric_reset_string(out_ptr, out_len);
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);

    int lhs_negative = 0;
    int rhs_negative = 0;
    char* lhs_digits = NULL;
    char* rhs_digits = NULL;
    size_t lhs_digits_len = 0;
    size_t rhs_digits_len = 0;
    int64_t lhs_scale = 0;
    int64_t rhs_scale = 0;
    int error_code = AIC_RT_NUMERIC_DECIMAL_OK;
    if (!aic_rt_numeric_parse_decimal_parts(
            lhs_ptr,
            lhs_len,
            &lhs_negative,
            &lhs_digits,
            &lhs_digits_len,
            &lhs_scale,
            &error_code)) {
        return aic_rt_numeric_write_error(aic_rt_numeric_decimal_error(error_code), out_err_ptr, out_err_len);
    }
    if (!aic_rt_numeric_parse_decimal_parts(
            rhs_ptr,
            rhs_len,
            &rhs_negative,
            &rhs_digits,
            &rhs_digits_len,
            &rhs_scale,
            &error_code)) {
        free(lhs_digits);
        return aic_rt_numeric_write_error(aic_rt_numeric_decimal_error(error_code), out_err_ptr, out_err_len);
    }
    if (lhs_scale > INT64_MAX - rhs_scale) {
        free(lhs_digits);
        free(rhs_digits);
        return aic_rt_numeric_write_error("invalid decimal: allocation failed", out_err_ptr, out_err_len);
    }
    int64_t result_scale = lhs_scale + rhs_scale;
    size_t result_len = 0;
    char* result_digits = aic_rt_numeric_mul_digits(
        lhs_digits,
        lhs_digits_len,
        rhs_digits,
        rhs_digits_len,
        &result_len);
    int result_negative =
        (!aic_rt_numeric_is_zero_digits(result_digits, result_len) && lhs_negative != rhs_negative)
            ? 1
            : 0;
    free(lhs_digits);
    free(rhs_digits);
    if (result_digits == NULL) {
        return aic_rt_numeric_write_error("invalid decimal: allocation failed", out_err_ptr, out_err_len);
    }
    aic_rt_numeric_normalize_decimal_parts(&result_negative, result_digits, &result_len, &result_scale);
    return aic_rt_numeric_finish_decimal_result(
        result_negative,
        result_digits,
        result_len,
        result_scale,
        out_ptr,
        out_len,
        out_err_ptr,
        out_err_len);
}

int64_t aic_rt_numeric_decimal_div(
    const char* lhs_ptr,
    int64_t lhs_len,
    int64_t lhs_cap,
    const char* rhs_ptr,
    int64_t rhs_len,
    int64_t rhs_cap,
    char** out_ptr,
    int64_t* out_len,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    (void)lhs_cap;
    (void)rhs_cap;
    aic_rt_numeric_reset_string(out_ptr, out_len);
    aic_rt_numeric_reset_string(out_err_ptr, out_err_len);

    int lhs_negative = 0;
    int rhs_negative = 0;
    char* lhs_digits = NULL;
    char* rhs_digits = NULL;
    size_t lhs_digits_len = 0;
    size_t rhs_digits_len = 0;
    int64_t lhs_scale = 0;
    int64_t rhs_scale = 0;
    int error_code = AIC_RT_NUMERIC_DECIMAL_OK;
    if (!aic_rt_numeric_parse_decimal_parts(
            lhs_ptr,
            lhs_len,
            &lhs_negative,
            &lhs_digits,
            &lhs_digits_len,
            &lhs_scale,
            &error_code)) {
        return aic_rt_numeric_write_error(aic_rt_numeric_decimal_error(error_code), out_err_ptr, out_err_len);
    }
    if (!aic_rt_numeric_parse_decimal_parts(
            rhs_ptr,
            rhs_len,
            &rhs_negative,
            &rhs_digits,
            &rhs_digits_len,
            &rhs_scale,
            &error_code)) {
        free(lhs_digits);
        return aic_rt_numeric_write_error(aic_rt_numeric_decimal_error(error_code), out_err_ptr, out_err_len);
    }
    if (aic_rt_numeric_is_zero_digits(rhs_digits, rhs_digits_len)) {
        free(lhs_digits);
        free(rhs_digits);
        return aic_rt_numeric_write_error("decimal division by zero", out_err_ptr, out_err_len);
    }
    if (rhs_scale > INT64_MAX - AIC_RT_NUMERIC_DECIMAL_DIV_SCALE) {
        free(lhs_digits);
        free(rhs_digits);
        return aic_rt_numeric_write_error("invalid decimal: allocation failed", out_err_ptr, out_err_len);
    }
    int64_t numerator_scale_shift = rhs_scale + AIC_RT_NUMERIC_DECIMAL_DIV_SCALE;
    size_t numerator_len = 0;
    size_t denominator_len = 0;
    char* numerator = aic_rt_numeric_append_zeros(
        lhs_digits,
        lhs_digits_len,
        (size_t)numerator_scale_shift,
        &numerator_len);
    char* denominator = aic_rt_numeric_append_zeros(
        rhs_digits,
        rhs_digits_len,
        (size_t)lhs_scale,
        &denominator_len);
    free(lhs_digits);
    free(rhs_digits);
    if (numerator == NULL || denominator == NULL) {
        free(numerator);
        free(denominator);
        return aic_rt_numeric_write_error("invalid decimal: allocation failed", out_err_ptr, out_err_len);
    }
    size_t result_len = 0;
    char* result_digits =
        aic_rt_numeric_divide_digits(numerator, numerator_len, denominator, denominator_len, &result_len);
    free(numerator);
    free(denominator);
    if (result_digits == NULL) {
        return aic_rt_numeric_write_error("invalid decimal: allocation failed", out_err_ptr, out_err_len);
    }
    int result_negative =
        (!aic_rt_numeric_is_zero_digits(result_digits, result_len) && lhs_negative != rhs_negative)
            ? 1
            : 0;
    int64_t result_scale = AIC_RT_NUMERIC_DECIMAL_DIV_SCALE;
    aic_rt_numeric_normalize_decimal_parts(&result_negative, result_digits, &result_len, &result_scale);
    return aic_rt_numeric_finish_decimal_result(
        result_negative,
        result_digits,
        result_len,
        result_scale,
        out_ptr,
        out_len,
        out_err_ptr,
        out_err_len);
}

/* The state of the generator that all threads share. A generated state is never
 * 0, so 0 stands for a generator without a seed. */
static _Atomic uint64_t aic_rt_rand_state = 0;

#define AIC_RT_RAND_DEFAULT_SEED UINT64_C(0x9e3779b97f4a7c15)

static uint64_t aic_rt_rand_first_seed(void) {
    int64_t forced_seed = 0;
    uint64_t seed = 0;
    if (aic_rt_env_parse_long("AIC_TEST_SEED", &forced_seed)) {
        seed = (uint64_t)forced_seed;
    } else if (!aic_rt_env_truthy("AIC_TEST_MODE")) {
        seed = (uint64_t)aic_rt_time_now_ms();
        seed ^= (uint64_t)aic_rt_time_monotonic_ms() << 1;
        seed ^= UINT64_C(0xa1c0de5eed);
    }
    return seed == 0 ? AIC_RT_RAND_DEFAULT_SEED : seed;
}

void aic_rt_rand_seed(int64_t seed) {
    atomic_store(&aic_rt_rand_state, seed == 0 ? AIC_RT_RAND_DEFAULT_SEED : (uint64_t)seed);
}

/* The next 64 bits of the shared generator. */
static uint64_t aic_rt_rand_bits(void) {
    uint64_t state = atomic_load(&aic_rt_rand_state);
    if (state == 0) {
        uint64_t seed = aic_rt_rand_first_seed();
        /* On failure `state` becomes the seed of the thread that was first. */
        if (atomic_compare_exchange_strong(&aic_rt_rand_state, &state, seed)) {
            state = seed;
        }
    }
    uint64_t next = 0;
    do {
        next = state;
        next ^= next >> 12;
        next ^= next << 25;
        next ^= next >> 27;
    } while (!atomic_compare_exchange_weak(&aic_rt_rand_state, &state, next));
    return next * UINT64_C(0x2545F4914F6CDD1D);
}

int64_t aic_rt_rand_next(void) {
    return (int64_t)(aic_rt_rand_bits() & INT64_MAX);
}

/* Each value is equally likely: a draw from the incomplete last block of `span` values is
 * repeated. 63 bits are enough for most ranges, and give the same values for a seed as before. */
int64_t aic_rt_rand_range(int64_t min_inclusive, int64_t max_exclusive) {
    if (max_exclusive <= min_inclusive) {
        return min_inclusive;
    }
    uint64_t span = (uint64_t)max_exclusive - (uint64_t)min_inclusive;
    uint64_t mask = span <= (uint64_t)INT64_MAX ? (uint64_t)INT64_MAX : UINT64_MAX;
    /* `mask + 1` is the number of draws, which is 0 for 2^64. */
    uint64_t incomplete = (mask % span + 1) % span;
    uint64_t value = 0;
    do {
        value = aic_rt_rand_bits() & mask;
    } while (value > mask - incomplete);
    return (int64_t)((uint64_t)min_inclusive + value % span);
}

// Error codes of the `std.rand` secure functions; they match `RandError`.
#define AIC_RT_RAND_ERR_INVALID_INPUT 1
#define AIC_RT_RAND_ERR_UNAVAILABLE 2
#define AIC_RT_RAND_ERR_INTERNAL 3

// Fills `out` with `len` bytes from the operating system's cryptographically
// secure generator: BCryptGenRandom on Windows, getrandom on Linux (with
// /dev/urandom when the kernel has no getrandom), getentropy on macOS,
// FreeBSD and OpenBSD, and /dev/urandom elsewhere. Returns 1 on success and 0
// when the source is unavailable or fails. It never falls back to the seeded
// PRNG, and AIC_TEST_SEED / AIC_TEST_MODE do not affect it.
static int aic_rt_os_random_fill(unsigned char* out, size_t len) {
    if (len == 0) {
        return 1;
    }
    if (out == NULL) {
        return 0;
    }
#ifdef _WIN32
    size_t off = 0;
    while (off < len) {
        size_t remaining = len - off;
        ULONG chunk = remaining > 0x40000000UL ? 0x40000000UL : (ULONG)remaining;
        if (!BCRYPT_SUCCESS(BCryptGenRandom(
                NULL, (PUCHAR)(out + off), chunk, BCRYPT_USE_SYSTEM_PREFERRED_RNG))) {
            return 0;
        }
        off += (size_t)chunk;
    }
    return 1;
#elif defined(__APPLE__) || defined(__FreeBSD__) || defined(__OpenBSD__)
    size_t off = 0;
    while (off < len) {
        size_t chunk = len - off > 256 ? 256 : len - off;
        if (getentropy(out + off, chunk) != 0) {
            return 0;
        }
        off += chunk;
    }
    return 1;
#else
#ifdef __linux__
    {
        size_t off = 0;
        int use_device = 0;
        while (off < len) {
            ssize_t n = getrandom(out + off, len - off, 0);
            if (n < 0) {
                if (errno == EINTR) {
                    continue;
                }
                if (errno == ENOSYS) {
                    use_device = 1;
                    break;
                }
                return 0;
            }
            off += (size_t)n;
        }
        if (!use_device) {
            return 1;
        }
    }
#endif
    int fd = open("/dev/urandom", O_RDONLY);
    if (fd < 0) {
        return 0;
    }
    size_t got = 0;
    while (got < len) {
        ssize_t n = read(fd, out + got, len - got);
        if (n < 0 && errno == EINTR) {
            continue;
        }
        if (n <= 0) {
            break;
        }
        got += (size_t)n;
    }
    close(fd);
    return got == len ? 1 : 0;
#endif
}

int64_t aic_rt_rand_secure_bytes(int64_t count, char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (out_ptr == NULL || out_len == NULL || count < 0) {
        return AIC_RT_RAND_ERR_INVALID_INPUT;
    }
    if ((uint64_t)count >= (uint64_t)SIZE_MAX) {
        return AIC_RT_RAND_ERR_INVALID_INPUT;
    }
    size_t n = (size_t)count;
    unsigned char* out = (unsigned char*)malloc(n + 1);
    if (!aic_rt_os_random_fill(out, n)) {
        free(out);
        return AIC_RT_RAND_ERR_UNAVAILABLE;
    }
    out[n] = '\0';
    *out_ptr = (char*)out;
    *out_len = count;
    return 0;
}

int64_t aic_rt_rand_secure_int(int64_t* out_value) {
    if (out_value == NULL) {
        return AIC_RT_RAND_ERR_INVALID_INPUT;
    }
    *out_value = 0;
    uint64_t raw = 0;
    if (!aic_rt_os_random_fill((unsigned char*)&raw, sizeof(raw))) {
        return AIC_RT_RAND_ERR_UNAVAILABLE;
    }
    *out_value = (int64_t)raw;
    return 0;
}

// Uniform over [min_inclusive, max_exclusive) without modulo bias: the first
// 2^64 % span draws are rejected, so a multiple of `span` values is left.
int64_t aic_rt_rand_secure_range(int64_t min_inclusive, int64_t max_exclusive, int64_t* out_value) {
    if (out_value == NULL) {
        return AIC_RT_RAND_ERR_INVALID_INPUT;
    }
    *out_value = 0;
    if (max_exclusive <= min_inclusive) {
        return AIC_RT_RAND_ERR_INVALID_INPUT;
    }
    uint64_t span = (uint64_t)max_exclusive - (uint64_t)min_inclusive;
    uint64_t threshold = (0 - span) % span;
    for (;;) {
        uint64_t raw = 0;
        if (!aic_rt_os_random_fill((unsigned char*)&raw, sizeof(raw))) {
            return AIC_RT_RAND_ERR_UNAVAILABLE;
        }
        if (raw >= threshold) {
            *out_value = (int64_t)((uint64_t)min_inclusive + raw % span);
            return 0;
        }
    }
}

static void aic_rt_crypto_set_empty(char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
}

static int aic_rt_crypto_write_bytes(
    const unsigned char* data,
    size_t len,
    char** out_ptr,
    int64_t* out_len
) {
    if (out_ptr == NULL || out_len == NULL) {
        return 0;
    }
    if (len > (size_t)INT64_MAX) {
        return 0;
    }
    char* out = (char*)malloc(len + 1);
    if (len > 0 && data != NULL) {
        memcpy(out, data, len);
    }
    out[len] = '\0';
    *out_ptr = out;
    *out_len = (int64_t)len;
    return 1;
}

static int aic_rt_crypto_write_hex(
    const unsigned char* data,
    size_t len,
    char** out_ptr,
    int64_t* out_len
) {
    static const char* hex = "0123456789abcdef";
    if (out_ptr == NULL || out_len == NULL) {
        return 0;
    }
    if (len > SIZE_MAX / 2) {
        return 0;
    }
    size_t out_n = len * 2;
    if (out_n > (size_t)INT64_MAX) {
        return 0;
    }
    char* out = (char*)malloc(out_n + 1);
    for (size_t i = 0; i < len; ++i) {
        unsigned char byte = data[i];
        out[i * 2] = hex[(byte >> 4) & 0x0F];
        out[i * 2 + 1] = hex[byte & 0x0F];
    }
    out[out_n] = '\0';
    *out_ptr = out;
    *out_len = (int64_t)out_n;
    return 1;
}

static int aic_rt_crypto_hex_value(char ch) {
    if (ch >= '0' && ch <= '9') {
        return ch - '0';
    }
    if (ch >= 'a' && ch <= 'f') {
        return ch - 'a' + 10;
    }
    if (ch >= 'A' && ch <= 'F') {
        return ch - 'A' + 10;
    }
    return -1;
}

/* MD5 (RFC 1321) and SHA-256 (FIPS 180-4), written from the text of the standards. */

/* Both hashes read the message in blocks of 64 bytes. The number of bytes that
 * wait for a full block is `total` modulo 64. */
#define AIC_RT_HASH_BLOCK_SIZE 64u
/* The last block ends with the length of the message in 8 bytes. */
#define AIC_RT_HASH_LENGTH_AT 56u

typedef struct {
    unsigned char waiting[AIC_RT_HASH_BLOCK_SIZE];
    uint64_t total;
} AicRtHashInput;

typedef struct {
    uint32_t state[4];
    AicRtHashInput input;
} AicRtMd5;

typedef struct {
    uint32_t state[8];
    AicRtHashInput input;
} AicRtSha256;

typedef void (*AicRtHashBlockFunction)(uint32_t* state, const unsigned char* block);

static void aic_rt_hash_input_add(
    AicRtHashInput* input,
    uint32_t* state,
    AicRtHashBlockFunction run_block,
    const unsigned char* data,
    size_t len
) {
    if (len == 0) {
        return;
    }
    size_t held = (size_t)(input->total % AIC_RT_HASH_BLOCK_SIZE);
    /* This may wrap: the standards use the length modulo 2^64 bits. */
    input->total += len;

    if (held > 0) {
        size_t room = AIC_RT_HASH_BLOCK_SIZE - held;
        size_t part = len < room ? len : room;
        memcpy(input->waiting + held, data, part);
        if (part < room) {
            return;
        }
        run_block(state, input->waiting);
        data += part;
        len -= part;
    }
    while (len >= AIC_RT_HASH_BLOCK_SIZE) {
        run_block(state, data);
        data += AIC_RT_HASH_BLOCK_SIZE;
        len -= AIC_RT_HASH_BLOCK_SIZE;
    }
    if (len > 0) {
        memcpy(input->waiting, data, len);
    }
}

/* Adds the byte 0x80, zeros, and the length of the message in bits. */
static void aic_rt_hash_input_pad(
    AicRtHashInput* input,
    uint32_t* state,
    AicRtHashBlockFunction run_block,
    int low_byte_first
) {
    uint64_t message_bits = input->total << 3;
    size_t held = (size_t)(input->total % AIC_RT_HASH_BLOCK_SIZE);

    input->waiting[held] = 0x80;
    held += 1;
    if (held > AIC_RT_HASH_LENGTH_AT) {
        /* No room for the length: it goes into one more block. */
        memset(input->waiting + held, 0, AIC_RT_HASH_BLOCK_SIZE - held);
        run_block(state, input->waiting);
        held = 0;
    }
    memset(input->waiting + held, 0, AIC_RT_HASH_LENGTH_AT - held);
    for (unsigned i = 0; i < 8; i++) {
        unsigned shift = low_byte_first ? 8 * i : 56 - 8 * i;
        input->waiting[AIC_RT_HASH_LENGTH_AT + i] = (unsigned char)((message_bits >> shift) & 0xff);
    }
    run_block(state, input->waiting);
}

/* Entry i is the integer part of 2^32 * abs(sin(i + 1)), with i + 1 in radians. */
static const uint32_t aic_rt_md5_sines[64] = {
    0xd76aa478u, 0xe8c7b756u, 0x242070dbu, 0xc1bdceeeu,
    0xf57c0fafu, 0x4787c62au, 0xa8304613u, 0xfd469501u,
    0x698098d8u, 0x8b44f7afu, 0xffff5bb1u, 0x895cd7beu,
    0x6b901122u, 0xfd987193u, 0xa679438eu, 0x49b40821u,
    0xf61e2562u, 0xc040b340u, 0x265e5a51u, 0xe9b6c7aau,
    0xd62f105du, 0x02441453u, 0xd8a1e681u, 0xe7d3fbc8u,
    0x21e1cde6u, 0xc33707d6u, 0xf4d50d87u, 0x455a14edu,
    0xa9e3e905u, 0xfcefa3f8u, 0x676f02d9u, 0x8d2a4c8au,
    0xfffa3942u, 0x8771f681u, 0x6d9d6122u, 0xfde5380cu,
    0xa4beea44u, 0x4bdecfa9u, 0xf6bb4b60u, 0xbebfbc70u,
    0x289b7ec6u, 0xeaa127fau, 0xd4ef3085u, 0x04881d05u,
    0xd9d4d039u, 0xe6db99e5u, 0x1fa27cf8u, 0xc4ac5665u,
    0xf4292244u, 0x432aff97u, 0xab9423a7u, 0xfc93a039u,
    0x655b59c3u, 0x8f0ccc92u, 0xffeff47du, 0x85845dd1u,
    0x6fa87e4fu, 0xfe2ce6e0u, 0xa3014314u, 0x4e0811a1u,
    0xf7537e82u, 0xbd3af235u, 0x2ad7d2bbu, 0xeb86d391u,
};

/* One step of RFC 1321: target = next + ((target + mixed + word + sine) <<< left). */
#define AIC_RT_MD5_STEP(target, next, mixed, word, sine, left) \
    do { \
        uint32_t sum = (target) + (mixed) + (word) + (sine); \
        (target) = (next) + ((sum << (left)) | (sum >> (32 - (left)))); \
    } while (0)

/* The functions F, G, H and I of RFC 1321. */
#define AIC_RT_MD5_MIX_1(x, y, z) (((x) & (y)) | (~(x) & (z)))
#define AIC_RT_MD5_MIX_2(x, y, z) (((x) & (z)) | ((y) & ~(z)))
#define AIC_RT_MD5_MIX_3(x, y, z) ((x) ^ (y) ^ (z))
#define AIC_RT_MD5_MIX_4(x, y, z) ((y) ^ ((x) | ~(z)))

static void aic_rt_md5_block(uint32_t state[4], const unsigned char block[64]) {
    uint32_t words[16];
    for (size_t i = 0; i < 16; i++) {
        const unsigned char* bytes = block + 4 * i;
        words[i] = (uint32_t)bytes[0] | ((uint32_t)bytes[1] << 8) | ((uint32_t)bytes[2] << 16)
            | ((uint32_t)bytes[3] << 24);
    }

    uint32_t a = state[0];
    uint32_t b = state[1];
    uint32_t c = state[2];
    uint32_t d = state[3];
    const uint32_t* sines = aic_rt_md5_sines;

    /* Each round has 16 steps. After four steps every variable is back in its
     * place, so a loop does four steps, and `i` is the first of them. */

    /* Step n uses word n. */
    for (size_t i = 0; i < 16; i += 4) {
        AIC_RT_MD5_STEP(a, b, AIC_RT_MD5_MIX_1(b, c, d), words[i], sines[i], 7);
        AIC_RT_MD5_STEP(d, a, AIC_RT_MD5_MIX_1(a, b, c), words[i + 1], sines[i + 1], 12);
        AIC_RT_MD5_STEP(c, d, AIC_RT_MD5_MIX_1(d, a, b), words[i + 2], sines[i + 2], 17);
        AIC_RT_MD5_STEP(b, c, AIC_RT_MD5_MIX_1(c, d, a), words[i + 3], sines[i + 3], 22);
    }

    /* Step n uses word 1 + 5n modulo 16. For n = i that is 1 + i, because 4i is a multiple of 16. */
    sines += 16;
    for (size_t i = 0; i < 16; i += 4) {
        AIC_RT_MD5_STEP(a, b, AIC_RT_MD5_MIX_2(b, c, d), words[i + 1], sines[i], 5);
        AIC_RT_MD5_STEP(d, a, AIC_RT_MD5_MIX_2(a, b, c), words[(i + 6) & 15], sines[i + 1], 9);
        AIC_RT_MD5_STEP(c, d, AIC_RT_MD5_MIX_2(d, a, b), words[(i + 11) & 15], sines[i + 2], 14);
        AIC_RT_MD5_STEP(b, c, AIC_RT_MD5_MIX_2(c, d, a), words[i], sines[i + 3], 20);
    }

    /* Step n uses word 5 + 3n modulo 16. For n = i that is 5 - i. */
    sines += 16;
    for (size_t i = 0; i < 16; i += 4) {
        AIC_RT_MD5_STEP(a, b, AIC_RT_MD5_MIX_3(b, c, d), words[(5 - i) & 15], sines[i], 4);
        AIC_RT_MD5_STEP(d, a, AIC_RT_MD5_MIX_3(a, b, c), words[(8 - i) & 15], sines[i + 1], 11);
        AIC_RT_MD5_STEP(c, d, AIC_RT_MD5_MIX_3(d, a, b), words[(11 - i) & 15], sines[i + 2], 16);
        AIC_RT_MD5_STEP(b, c, AIC_RT_MD5_MIX_3(c, d, a), words[14 - i], sines[i + 3], 23);
    }

    /* Step n uses word 7n modulo 16. For n = i that is -i. */
    sines += 16;
    for (size_t i = 0; i < 16; i += 4) {
        AIC_RT_MD5_STEP(a, b, AIC_RT_MD5_MIX_4(b, c, d), words[(16 - i) & 15], sines[i], 6);
        AIC_RT_MD5_STEP(d, a, AIC_RT_MD5_MIX_4(a, b, c), words[(7 - i) & 15], sines[i + 1], 10);
        AIC_RT_MD5_STEP(c, d, AIC_RT_MD5_MIX_4(d, a, b), words[14 - i], sines[i + 2], 15);
        AIC_RT_MD5_STEP(b, c, AIC_RT_MD5_MIX_4(c, d, a), words[(5 - i) & 15], sines[i + 3], 21);
    }

    state[0] += a;
    state[1] += b;
    state[2] += c;
    state[3] += d;
}

static void aic_rt_md5_start(AicRtMd5* hash) {
    memset(hash, 0, sizeof(*hash));
    hash->state[0] = 0x67452301u;
    hash->state[1] = 0xefcdab89u;
    hash->state[2] = 0x98badcfeu;
    hash->state[3] = 0x10325476u;
}

static void aic_rt_md5_add(AicRtMd5* hash, const unsigned char* data, size_t len) {
    aic_rt_hash_input_add(&hash->input, hash->state, aic_rt_md5_block, data, len);
}

/* After this, the hash can only be used again after a new start. */
static void aic_rt_md5_finish(AicRtMd5* hash, unsigned char digest[16]) {
    aic_rt_hash_input_pad(&hash->input, hash->state, aic_rt_md5_block, 1);
    for (size_t i = 0; i < 16; i++) {
        digest[i] = (unsigned char)((hash->state[i / 4] >> (8 * (i % 4))) & 0xff);
    }
}

/* The first 32 bits after the point of the cube roots of the first 64 primes. */
static const uint32_t aic_rt_sha256_round_constants[64] = {
    0x428a2f98u, 0x71374491u, 0xb5c0fbcfu, 0xe9b5dba5u,
    0x3956c25bu, 0x59f111f1u, 0x923f82a4u, 0xab1c5ed5u,
    0xd807aa98u, 0x12835b01u, 0x243185beu, 0x550c7dc3u,
    0x72be5d74u, 0x80deb1feu, 0x9bdc06a7u, 0xc19bf174u,
    0xe49b69c1u, 0xefbe4786u, 0x0fc19dc6u, 0x240ca1ccu,
    0x2de92c6fu, 0x4a7484aau, 0x5cb0a9dcu, 0x76f988dau,
    0x983e5152u, 0xa831c66du, 0xb00327c8u, 0xbf597fc7u,
    0xc6e00bf3u, 0xd5a79147u, 0x06ca6351u, 0x14292967u,
    0x27b70a85u, 0x2e1b2138u, 0x4d2c6dfcu, 0x53380d13u,
    0x650a7354u, 0x766a0abbu, 0x81c2c92eu, 0x92722c85u,
    0xa2bfe8a1u, 0xa81a664bu, 0xc24b8b70u, 0xc76c51a3u,
    0xd192e819u, 0xd6990624u, 0xf40e3585u, 0x106aa070u,
    0x19a4c116u, 0x1e376c08u, 0x2748774cu, 0x34b0bcb5u,
    0x391c0cb3u, 0x4ed8aa4au, 0x5b9cca4fu, 0x682e6ff3u,
    0x748f82eeu, 0x78a5636fu, 0x84c87814u, 0x8cc70208u,
    0x90befffau, 0xa4506cebu, 0xbef9a3f7u, 0xc67178f2u,
};

// One block of SHA-256. A Mac with an Apple processor uses its instructions for it, which
// are 4 times faster than the loop at -O2, and 8 times at -O0.
#if defined(__aarch64__) && defined(__ARM_FEATURE_SHA2) && !defined(AIC_RT_SHA256_PORTABLE)
typedef uint32_t AicRtU32x4 __attribute__((vector_size(16)));

// Each `asm` is one instruction. `arm_neon.h` has functions for them, but each build
// would read this large file.
static void aic_rt_sha256_block(uint32_t state[8], const unsigned char block[64]) {
    AicRtU32x4 abcd;
    AicRtU32x4 efgh;
    AicRtU32x4 m[4];
    memcpy(&abcd, state, 16);
    memcpy(&efgh, state + 4, 16);
    for (size_t i = 0; i < 4; ++i) {
        memcpy(&m[i], block + i * 16, 16);
        __asm__("rev32 %0.16b, %0.16b" : "+w"(m[i]));
    }

    AicRtU32x4 abcd_before = abcd;
    AicRtU32x4 efgh_before = efgh;
    for (size_t i = 0; i < 16; ++i) {
        AicRtU32x4 k;
        memcpy(&k, aic_rt_sha256_round_constants + i * 4, 16);
        AicRtU32x4 words = m[i % 4] + k;
        if (i < 12) {
            // The four words that come 16 words later take the place of these.
            __asm__("sha256su0 %0.4s, %1.4s" : "+w"(m[i % 4]) : "w"(m[(i + 1) % 4]));
            __asm__("sha256su1 %0.4s, %1.4s, %2.4s"
                    : "+w"(m[i % 4])
                    : "w"(m[(i + 2) % 4]), "w"(m[(i + 3) % 4]));
        }
        AicRtU32x4 abcd_of_round = abcd;
        __asm__("sha256h %q0, %q1, %2.4s" : "+w"(abcd) : "w"(efgh), "w"(words));
        __asm__("sha256h2 %q0, %q1, %2.4s" : "+w"(efgh) : "w"(abcd_of_round), "w"(words));
    }
    abcd += abcd_before;
    efgh += efgh_before;
    memcpy(state, &abcd, 16);
    memcpy(state + 4, &efgh, 16);
}
#else
/* The arguments of these macros are used more than once: give them plain variables.
 * They are macros because a build without optimization would call functions. */
#define AIC_RT_ROTATE_RIGHT(x, count) (((x) >> (count)) | ((x) << (32 - (count))))
#define AIC_RT_SHA256_BIG_SIGMA_A(x) \
    (AIC_RT_ROTATE_RIGHT(x, 2) ^ AIC_RT_ROTATE_RIGHT(x, 13) ^ AIC_RT_ROTATE_RIGHT(x, 22))
#define AIC_RT_SHA256_BIG_SIGMA_E(x) \
    (AIC_RT_ROTATE_RIGHT(x, 6) ^ AIC_RT_ROTATE_RIGHT(x, 11) ^ AIC_RT_ROTATE_RIGHT(x, 25))
#define AIC_RT_SHA256_SMALL_SIGMA_OLD(x) \
    (AIC_RT_ROTATE_RIGHT(x, 7) ^ AIC_RT_ROTATE_RIGHT(x, 18) ^ ((x) >> 3))
#define AIC_RT_SHA256_SMALL_SIGMA_NEW(x) \
    (AIC_RT_ROTATE_RIGHT(x, 17) ^ AIC_RT_ROTATE_RIGHT(x, 19) ^ ((x) >> 10))
#define AIC_RT_SHA256_CHOOSE(x, y, z) (((x) & (y)) ^ (~(x) & (z)))
#define AIC_RT_SHA256_MAJORITY(x, y, z) (((x) & (y)) ^ ((x) & (z)) ^ ((y) & (z)))

/* In FIPS 180-4, b, c and d are the values that a had one, two and three rounds
 * before, and f, g and h are the same for e. So a round makes only two new
 * values, from the last four of each kind. a1 and e1 are the newest. The new
 * values replace the oldest, a4 and e4. */
#define AIC_RT_SHA256_ROUND(a1, a2, a3, a4, e1, e2, e3, e4, constant, word) \
    do { \
        uint32_t sum = (e4) + AIC_RT_SHA256_BIG_SIGMA_E(e1) + AIC_RT_SHA256_CHOOSE(e1, e2, e3) \
            + (constant) + (word); \
        (e4) = (a4) + sum; \
        (a4) = sum + AIC_RT_SHA256_BIG_SIGMA_A(a1) + AIC_RT_SHA256_MAJORITY(a1, a2, a3); \
    } while (0)

static void aic_rt_sha256_block(uint32_t state[8], const unsigned char block[64]) {
    /* The last 16 words of the schedule: word t is at t modulo 16. */
    uint32_t schedule[16];
    for (size_t i = 0; i < 16; i++) {
        const unsigned char* bytes = block + 4 * i;
        schedule[i] = ((uint32_t)bytes[0] << 24) | ((uint32_t)bytes[1] << 16)
            | ((uint32_t)bytes[2] << 8) | (uint32_t)bytes[3];
    }

    uint32_t a = state[0];
    uint32_t b = state[1];
    uint32_t c = state[2];
    uint32_t d = state[3];
    uint32_t e = state[4];
    uint32_t f = state[5];
    uint32_t g = state[6];
    uint32_t h = state[7];

    const uint32_t* constants = aic_rt_sha256_round_constants;
    for (size_t pass = 0; pass < 4; pass++) {
        if (pass > 0) {
            /* Place i still has word t - 16. It becomes word t. */
            for (size_t i = 0; i < 16; i++) {
                uint32_t old_word = schedule[(i + 1) & 15];
                uint32_t new_word = schedule[(i + 14) & 15];
                schedule[i] += AIC_RT_SHA256_SMALL_SIGMA_OLD(old_word) + schedule[(i + 9) & 15]
                    + AIC_RT_SHA256_SMALL_SIGMA_NEW(new_word);
            }
        }
        /* After four rounds every variable is back in its place. */
        for (size_t i = 0; i < 16; i += 4) {
            AIC_RT_SHA256_ROUND(a, b, c, d, e, f, g, h, constants[i], schedule[i]);
            AIC_RT_SHA256_ROUND(d, a, b, c, h, e, f, g, constants[i + 1], schedule[i + 1]);
            AIC_RT_SHA256_ROUND(c, d, a, b, g, h, e, f, constants[i + 2], schedule[i + 2]);
            AIC_RT_SHA256_ROUND(b, c, d, a, f, g, h, e, constants[i + 3], schedule[i + 3]);
        }
        constants += 16;
    }

    state[0] += a;
    state[1] += b;
    state[2] += c;
    state[3] += d;
    state[4] += e;
    state[5] += f;
    state[6] += g;
    state[7] += h;
}
#endif

static void aic_rt_sha256_state_bytes(const uint32_t state[8], unsigned char out[32]) {
    for (size_t i = 0; i < 8; i++) {
        out[4 * i] = (unsigned char)(state[i] >> 24);
        out[4 * i + 1] = (unsigned char)((state[i] >> 16) & 0xff);
        out[4 * i + 2] = (unsigned char)((state[i] >> 8) & 0xff);
        out[4 * i + 3] = (unsigned char)(state[i] & 0xff);
    }
}

static void aic_rt_sha256_start(AicRtSha256* hash) {
    /* The first 32 bits after the point of the square roots of the first 8 primes. */
    static const uint32_t first_state[8] = {
        0x6a09e667u, 0xbb67ae85u, 0x3c6ef372u, 0xa54ff53au,
        0x510e527fu, 0x9b05688cu, 0x1f83d9abu, 0x5be0cd19u,
    };
    memset(hash, 0, sizeof(*hash));
    memcpy(hash->state, first_state, sizeof(first_state));
}

static void aic_rt_sha256_add(AicRtSha256* hash, const unsigned char* data, size_t len) {
    aic_rt_hash_input_add(&hash->input, hash->state, aic_rt_sha256_block, data, len);
}

/* After this, the hash can only be used again after a new start. */
static void aic_rt_sha256_finish(AicRtSha256* hash, unsigned char digest[32]) {
    aic_rt_hash_input_pad(&hash->input, hash->state, aic_rt_sha256_block, 0);
    aic_rt_sha256_state_bytes(hash->state, digest);
}

/* Overwrites memory that held a secret. The compiler cannot drop the stores, because it does not
 * know which function the pointer names. */
static void* (*const volatile aic_rt_erase_with)(void*, int, size_t) = memset;

static void aic_rt_erase(void* start, size_t len) {
    if (len > 0) {
        (void)aic_rt_erase_with(start, 0, len);
    }
}

/* A copy or a cipher leaves its last bytes in the vector registers. */
#if defined(__x86_64__)
__attribute__((noinline, target("avx512f"))) static void aic_rt_erase_registers_avx512(void) {
    __asm__ volatile(
        "vpxorq %%zmm16, %%zmm16, %%zmm16\n\tvpxorq %%zmm17, %%zmm17, %%zmm17\n\t"
        "vpxorq %%zmm18, %%zmm18, %%zmm18\n\tvpxorq %%zmm19, %%zmm19, %%zmm19\n\t"
        "vpxorq %%zmm20, %%zmm20, %%zmm20\n\tvpxorq %%zmm21, %%zmm21, %%zmm21\n\t"
        "vpxorq %%zmm22, %%zmm22, %%zmm22\n\tvpxorq %%zmm23, %%zmm23, %%zmm23\n\t"
        "vpxorq %%zmm24, %%zmm24, %%zmm24\n\tvpxorq %%zmm25, %%zmm25, %%zmm25\n\t"
        "vpxorq %%zmm26, %%zmm26, %%zmm26\n\tvpxorq %%zmm27, %%zmm27, %%zmm27\n\t"
        "vpxorq %%zmm28, %%zmm28, %%zmm28\n\tvpxorq %%zmm29, %%zmm29, %%zmm29\n\t"
        "vpxorq %%zmm30, %%zmm30, %%zmm30\n\tvpxorq %%zmm31, %%zmm31, %%zmm31"
        :
        :
        : "xmm16", "xmm17", "xmm18", "xmm19", "xmm20", "xmm21", "xmm22", "xmm23", "xmm24", "xmm25",
          "xmm26", "xmm27", "xmm28", "xmm29", "xmm30", "xmm31"
    );
}
#endif

static void aic_rt_erase_registers(void) {
#if defined(__x86_64__)
#define AIC_RT_XMM_0_TO_15                                                                       \
    "xmm0", "xmm1", "xmm2", "xmm3", "xmm4", "xmm5", "xmm6", "xmm7", "xmm8", "xmm9", "xmm10",     \
        "xmm11", "xmm12", "xmm13", "xmm14", "xmm15"
    if (__builtin_cpu_supports("avx")) {
        __asm__ volatile("vzeroall" : : : AIC_RT_XMM_0_TO_15);
    } else {
        __asm__ volatile(
            "pxor %%xmm0, %%xmm0\n\tpxor %%xmm1, %%xmm1\n\tpxor %%xmm2, %%xmm2\n\t"
            "pxor %%xmm3, %%xmm3\n\tpxor %%xmm4, %%xmm4\n\tpxor %%xmm5, %%xmm5\n\t"
            "pxor %%xmm6, %%xmm6\n\tpxor %%xmm7, %%xmm7\n\tpxor %%xmm8, %%xmm8\n\t"
            "pxor %%xmm9, %%xmm9\n\tpxor %%xmm10, %%xmm10\n\tpxor %%xmm11, %%xmm11\n\t"
            "pxor %%xmm12, %%xmm12\n\tpxor %%xmm13, %%xmm13\n\tpxor %%xmm14, %%xmm14\n\t"
            "pxor %%xmm15, %%xmm15"
            :
            :
            : AIC_RT_XMM_0_TO_15
        );
    }
#undef AIC_RT_XMM_0_TO_15
    if (__builtin_cpu_supports("avx512f")) {
        aic_rt_erase_registers_avx512();
    }
#elif defined(__aarch64__)
    /* A function gives back only the lower halves of v8 to v15. The compiler saves these halves
     * around this block, so the upper ones end as zeros. */
    __asm__ volatile(
        "movi v0.2d, #0\n\tmovi v1.2d, #0\n\tmovi v2.2d, #0\n\tmovi v3.2d, #0\n\t"
        "movi v4.2d, #0\n\tmovi v5.2d, #0\n\tmovi v6.2d, #0\n\tmovi v7.2d, #0\n\t"
        "movi v8.2d, #0\n\tmovi v9.2d, #0\n\tmovi v10.2d, #0\n\tmovi v11.2d, #0\n\t"
        "movi v12.2d, #0\n\tmovi v13.2d, #0\n\tmovi v14.2d, #0\n\tmovi v15.2d, #0\n\t"
        "movi v16.2d, #0\n\tmovi v17.2d, #0\n\tmovi v18.2d, #0\n\tmovi v19.2d, #0\n\t"
        "movi v20.2d, #0\n\tmovi v21.2d, #0\n\tmovi v22.2d, #0\n\tmovi v23.2d, #0\n\t"
        "movi v24.2d, #0\n\tmovi v25.2d, #0\n\tmovi v26.2d, #0\n\tmovi v27.2d, #0\n\t"
        "movi v28.2d, #0\n\tmovi v29.2d, #0\n\tmovi v30.2d, #0\n\tmovi v31.2d, #0"
        :
        :
        : "v0", "v1", "v2", "v3", "v4", "v5", "v6", "v7", "v8", "v9", "v10", "v11", "v12", "v13",
          "v14", "v15", "v16", "v17", "v18", "v19", "v20", "v21", "v22", "v23", "v24", "v25", "v26",
          "v27", "v28", "v29", "v30", "v31"
    );
#endif
}

/* Overwrites the `len` bytes of the stack below the caller. */
static __attribute__((noinline)) void aic_rt_erase_stack(size_t len) {
    char left[len];
    aic_rt_erase(left, len);
}

#define AIC_RT_ERASE_STACK_BYTES ((size_t)8 * 1024)

/*
 * Overwrites what the calls before this left of a secret: the words of a hash function on the
 * stack, or a copy in the registers. The registers come first, because they can get to the stack
 * later: on Linux, the first call of a library function runs the loader, which saves them there.
 * It did that before this call too, below the frames of that time. So `stack_bytes` has to reach
 * below the largest of these frames.
 */
static void aic_rt_erase_traces(size_t stack_bytes) {
    aic_rt_erase_registers();
    aic_rt_erase_stack(stack_bytes);
}

// The two hashes of an HMAC after the block of the key. This part is the same for each
// message with this key.
typedef struct {
    AicRtSha256 inner;
    AicRtSha256 outer;
} AicRtHmacSha256Key;

static void aic_rt_hmac_sha256_key(
    AicRtHmacSha256Key* out,
    const unsigned char* key,
    size_t key_len
) {
    unsigned char block[64] = {0};
    if (key_len > 64) {
        AicRtSha256 kctx;
        aic_rt_sha256_start(&kctx);
        aic_rt_sha256_add(&kctx, key, key_len);
        aic_rt_sha256_finish(&kctx, block);
        aic_rt_erase(&kctx, sizeof(kctx));
    } else if (key_len > 0) {
        memcpy(block, key, key_len);
    }

    for (size_t i = 0; i < 64; ++i) {
        block[i] ^= 0x36;
    }
    aic_rt_sha256_start(&out->inner);
    aic_rt_sha256_add(&out->inner, block, 64);
    for (size_t i = 0; i < 64; ++i) {
        block[i] ^= 0x36 ^ 0x5c;
    }
    aic_rt_sha256_start(&out->outer);
    aic_rt_sha256_add(&out->outer, block, 64);
    aic_rt_erase(block, sizeof(block));
}

static void aic_rt_hmac_sha256(
    const AicRtHmacSha256Key* key,
    const unsigned char* data,
    size_t data_len,
    unsigned char out[32]
) {
    unsigned char digest[32];
    AicRtSha256 ctx = key->inner;
    if (data_len > 0 && data != NULL) {
        aic_rt_sha256_add(&ctx, data, data_len);
    }
    aic_rt_sha256_finish(&ctx, digest);

    ctx = key->outer;
    aic_rt_sha256_add(&ctx, digest, 32);
    aic_rt_sha256_finish(&ctx, out);
    aic_rt_erase(digest, sizeof(digest));
    aic_rt_erase(&ctx, sizeof(ctx));
}

static void aic_rt_crypto_hmac_sha256_bytes(
    const unsigned char* key,
    size_t key_len,
    const unsigned char* data,
    size_t data_len,
    unsigned char out[32]
) {
    AicRtHmacSha256Key state;
    aic_rt_hmac_sha256_key(&state, key, key_len);
    aic_rt_hmac_sha256(&state, data, data_len, out);
    aic_rt_erase(&state, sizeof(state));
}

static int aic_rt_crypto_pbkdf2_sha256_bytes(
    const unsigned char* password,
    size_t password_len,
    const unsigned char* salt,
    size_t salt_len,
    uint64_t iterations,
    size_t dk_len,
    unsigned char* out
) {
    if (iterations == 0 || out == NULL) {
        return 0;
    }
    size_t blocks = (dk_len + 31) / 32;
    if (blocks > 0xFFFFFFFFULL) {
        return 0;
    }
    if (salt_len > SIZE_MAX - 4) {
        return 0;
    }

    unsigned char* salt_block = (unsigned char*)malloc(salt_len + 4);
    if (salt_len > 0 && salt != NULL) {
        memcpy(salt_block, salt, salt_len);
    }

    AicRtHmacSha256Key key;
    aic_rt_hmac_sha256_key(&key, password, password_len);

    // The last block of both hashes: a digest of 32 bytes, and the end of a message
    // with 96 bytes (768 bits), because the block of the key comes before it.
    unsigned char last[64] = {0};
    last[32] = 0x80;
    last[62] = 768 >> 8;
    last[63] = 768 & 0xFF;

    for (size_t block = 1; block <= blocks; ++block) {
        salt_block[salt_len] = (unsigned char)((block >> 24) & 0xFFU);
        salt_block[salt_len + 1] = (unsigned char)((block >> 16) & 0xFFU);
        salt_block[salt_len + 2] = (unsigned char)((block >> 8) & 0xFFU);
        salt_block[salt_len + 3] = (unsigned char)(block & 0xFFU);

        uint64_t t[4];
        aic_rt_hmac_sha256(&key, salt_block, salt_len + 4, last);
        memcpy(t, last, 32);

        // The same HMAC with two blocks for each round.
        for (uint64_t i = 1; i < iterations; ++i) {
            uint32_t state[8];
            memcpy(state, key.inner.state, 32);
            aic_rt_sha256_block(state, last);
            aic_rt_sha256_state_bytes(state, last);
            memcpy(state, key.outer.state, 32);
            aic_rt_sha256_block(state, last);
            aic_rt_sha256_state_bytes(state, last);

            uint64_t u[4];
            memcpy(u, last, 32);
            for (size_t j = 0; j < 4; ++j) {
                t[j] ^= u[j];
            }
        }

        size_t offset = (block - 1) * 32;
        size_t remain = dk_len - offset;
        size_t to_copy = remain < 32 ? remain : 32;
        memcpy(out + offset, t, to_copy);
    }

    free(salt_block);
    aic_rt_erase(&key, sizeof(key));
    aic_rt_erase(last, sizeof(last));
    return 1;
}

// `crypto.random_bytes` reads the operating system's generator only. It used to
// fall back to the seeded PRNG (always on Windows), which is not secure.
static int aic_rt_crypto_fill_random(unsigned char* out, size_t len) {
    return aic_rt_os_random_fill(out, len);
}

void aic_rt_crypto_md5(
    const char* data_ptr,
    int64_t data_len,
    int64_t data_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)data_cap;
    aic_rt_crypto_set_empty(out_ptr, out_len);
    if (out_ptr == NULL || out_len == NULL) {
        return;
    }
    if (data_len < 0 || (data_len > 0 && data_ptr == NULL)) {
        return;
    }
    AicRtMd5 ctx;
    unsigned char digest[16];
    aic_rt_md5_start(&ctx);
    if (data_len > 0) {
        aic_rt_md5_add(&ctx, (const unsigned char*)data_ptr, (size_t)data_len);
    }
    aic_rt_md5_finish(&ctx, digest);
    if (!aic_rt_crypto_write_hex(digest, sizeof(digest), out_ptr, out_len)) {
        aic_rt_crypto_set_empty(out_ptr, out_len);
    }
}

void aic_rt_crypto_sha256(
    const char* data_ptr,
    int64_t data_len,
    int64_t data_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)data_cap;
    aic_rt_crypto_set_empty(out_ptr, out_len);
    if (out_ptr == NULL || out_len == NULL) {
        return;
    }
    if (data_len < 0 || (data_len > 0 && data_ptr == NULL)) {
        return;
    }
    AicRtSha256 ctx;
    unsigned char digest[32];
    aic_rt_sha256_start(&ctx);
    if (data_len > 0) {
        aic_rt_sha256_add(&ctx, (const unsigned char*)data_ptr, (size_t)data_len);
    }
    aic_rt_sha256_finish(&ctx, digest);
    if (!aic_rt_crypto_write_hex(digest, sizeof(digest), out_ptr, out_len)) {
        aic_rt_crypto_set_empty(out_ptr, out_len);
    }
}

void aic_rt_crypto_sha256_raw(
    const char* data_ptr,
    int64_t data_len,
    int64_t data_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)data_cap;
    aic_rt_crypto_set_empty(out_ptr, out_len);
    if (out_ptr == NULL || out_len == NULL) {
        return;
    }
    if (data_len < 0 || (data_len > 0 && data_ptr == NULL)) {
        return;
    }
    AicRtSha256 ctx;
    unsigned char digest[32];
    aic_rt_sha256_start(&ctx);
    if (data_len > 0) {
        aic_rt_sha256_add(&ctx, (const unsigned char*)data_ptr, (size_t)data_len);
    }
    aic_rt_sha256_finish(&ctx, digest);
    if (!aic_rt_crypto_write_bytes(digest, sizeof(digest), out_ptr, out_len)) {
        aic_rt_crypto_set_empty(out_ptr, out_len);
    }
}

void aic_rt_crypto_hmac_sha256(
    const char* key_ptr,
    int64_t key_len,
    int64_t key_cap,
    const char* msg_ptr,
    int64_t msg_len,
    int64_t msg_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)key_cap;
    (void)msg_cap;
    aic_rt_crypto_set_empty(out_ptr, out_len);
    if (out_ptr == NULL || out_len == NULL) {
        return;
    }
    if (key_len < 0 || msg_len < 0) {
        return;
    }
    if ((key_len > 0 && key_ptr == NULL) || (msg_len > 0 && msg_ptr == NULL)) {
        return;
    }
    unsigned char digest[32];
    aic_rt_crypto_hmac_sha256_bytes(
        (const unsigned char*)key_ptr,
        (size_t)key_len,
        (const unsigned char*)msg_ptr,
        (size_t)msg_len,
        digest
    );
    if (!aic_rt_crypto_write_hex(digest, sizeof(digest), out_ptr, out_len)) {
        aic_rt_crypto_set_empty(out_ptr, out_len);
    }
}

void aic_rt_crypto_hmac_sha256_raw(
    const char* key_ptr,
    int64_t key_len,
    int64_t key_cap,
    const char* msg_ptr,
    int64_t msg_len,
    int64_t msg_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)key_cap;
    (void)msg_cap;
    aic_rt_crypto_set_empty(out_ptr, out_len);
    if (out_ptr == NULL || out_len == NULL) {
        return;
    }
    if (key_len < 0 || msg_len < 0) {
        return;
    }
    if ((key_len > 0 && key_ptr == NULL) || (msg_len > 0 && msg_ptr == NULL)) {
        return;
    }
    unsigned char digest[32];
    aic_rt_crypto_hmac_sha256_bytes(
        (const unsigned char*)key_ptr,
        (size_t)key_len,
        (const unsigned char*)msg_ptr,
        (size_t)msg_len,
        digest
    );
    if (!aic_rt_crypto_write_bytes(digest, sizeof(digest), out_ptr, out_len)) {
        aic_rt_crypto_set_empty(out_ptr, out_len);
    }
}

int64_t aic_rt_crypto_pbkdf2_sha256(
    const char* password_ptr,
    int64_t password_len,
    int64_t password_cap,
    const char* salt_ptr,
    int64_t salt_len,
    int64_t salt_cap,
    int64_t iterations,
    int64_t key_len,
    char** out_ptr,
    int64_t* out_len
) {
    (void)password_cap;
    (void)salt_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (out_ptr == NULL || out_len == NULL) {
        return 3;
    }
    if (password_len < 0 || salt_len < 0 || iterations <= 0 || key_len <= 0) {
        return 1;
    }
    if ((password_len > 0 && password_ptr == NULL) || (salt_len > 0 && salt_ptr == NULL)) {
        return 1;
    }
    if ((uint64_t)key_len > 0xFFFFFFFFULL * 32ULL) {
        return 1;
    }

    size_t out_n = (size_t)key_len;
    unsigned char* derived = (unsigned char*)malloc(out_n + 1);
    if (!aic_rt_crypto_pbkdf2_sha256_bytes(
            (const unsigned char*)password_ptr,
            (size_t)password_len,
            (const unsigned char*)salt_ptr,
            (size_t)salt_len,
            (uint64_t)iterations,
            out_n,
            derived
        )) {
        free(derived);
        return 3;
    }
    derived[out_n] = '\0';
    *out_ptr = (char*)derived;
    *out_len = (int64_t)out_n;
    return 0;
}

void aic_rt_crypto_hex_encode(
    const char* data_ptr,
    int64_t data_len,
    int64_t data_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)data_cap;
    aic_rt_crypto_set_empty(out_ptr, out_len);
    if (out_ptr == NULL || out_len == NULL) {
        return;
    }
    if (data_len < 0 || (data_len > 0 && data_ptr == NULL)) {
        return;
    }
    if (!aic_rt_crypto_write_hex((const unsigned char*)data_ptr, (size_t)data_len, out_ptr, out_len)) {
        aic_rt_crypto_set_empty(out_ptr, out_len);
    }
}

int64_t aic_rt_crypto_hex_decode(
    const char* text_ptr,
    int64_t text_len,
    int64_t text_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)text_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (out_ptr == NULL || out_len == NULL) {
        return 3;
    }
    if (text_len < 0 || (text_len > 0 && text_ptr == NULL)) {
        return 1;
    }
    if ((text_len % 2) != 0) {
        return 1;
    }
    size_t out_n = (size_t)text_len / 2;
    unsigned char* out = (unsigned char*)malloc(out_n + 1);
    for (size_t i = 0; i < out_n; ++i) {
        int hi = aic_rt_crypto_hex_value(text_ptr[i * 2]);
        int lo = aic_rt_crypto_hex_value(text_ptr[i * 2 + 1]);
        if (hi < 0 || lo < 0) {
            free(out);
            return 1;
        }
        out[i] = (unsigned char)((hi << 4) | lo);
    }
    out[out_n] = '\0';
    *out_ptr = (char*)out;
    *out_len = (int64_t)out_n;
    return 0;
}

// Base64 as in RFC 4648, section 4: the standard alphabet, with padding.
// 3 bytes are 24 bits, and 24 bits are 4 digits of 6 bits each.

/* A table has no zero byte at the end. On Linux clang puts constants with one into a section
   that all functions share, and the linker keeps that section whole. */
static const char aic_rt_base64_digits[64] =
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

// Set in each entry of the table below that belongs to a digit.
#define AIC_RT_BASE64_IS_DIGIT 64u

// For a digit: its value + 64. For each other byte, also for '=': 0.
static const unsigned char aic_rt_base64_value_of_digit[256] = {
    ['A'] = 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76,
    ['N'] = 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89,
    ['a'] = 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102,
    ['n'] = 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113, 114, 115,
    ['0'] = 116, 117, 118, 119, 120, 121, 122, 123, 124, 125,
    ['+'] = 126,
    ['/'] = 127,
};

// 3 bytes to 4 digits.
static void aic_rt_base64_encode_group(const unsigned char* data, char* text) {
    uint32_t group = ((uint32_t)data[0] << 16) | ((uint32_t)data[1] << 8) | (uint32_t)data[2];
    text[0] = aic_rt_base64_digits[group >> 18];
    text[1] = aic_rt_base64_digits[(group >> 12) & 63u];
    text[2] = aic_rt_base64_digits[(group >> 6) & 63u];
    text[3] = aic_rt_base64_digits[group & 63u];
}

// The last 1 or 2 bytes to 2 or 3 digits, filled up with '='.
static void aic_rt_base64_encode_short_group(
    const unsigned char* data,
    int64_t count,
    char* text
) {
    uint32_t group = (uint32_t)data[0] << 16;
    if (count == 2) {
        group |= (uint32_t)data[1] << 8;
    }
    text[0] = aic_rt_base64_digits[group >> 18];
    text[1] = aic_rt_base64_digits[(group >> 12) & 63u];
    text[2] = '=';
    if (count == 2) {
        text[2] = aic_rt_base64_digits[(group >> 6) & 63u];
    }
    text[3] = '=';
}

// 4 digits to 3 bytes. 0 when one of them is not a digit.
static int aic_rt_base64_decode_group(const unsigned char* text, unsigned char* data) {
    uint32_t first = aic_rt_base64_value_of_digit[text[0]];
    uint32_t second = aic_rt_base64_value_of_digit[text[1]];
    uint32_t third = aic_rt_base64_value_of_digit[text[2]];
    uint32_t fourth = aic_rt_base64_value_of_digit[text[3]];
    if ((first & second & third & fourth & AIC_RT_BASE64_IS_DIGIT) == 0) {
        return 0;
    }
    uint32_t group =
        ((first & 63u) << 18) | ((second & 63u) << 12) | ((third & 63u) << 6) | (fourth & 63u);
    data[0] = (unsigned char)(group >> 16);
    data[1] = (unsigned char)((group >> 8) & 255u);
    data[2] = (unsigned char)(group & 255u);
    return 1;
}

// The 2 or 3 digits before the padding to 1 or 2 bytes. 0 when one of them is not a
// digit. 2 digits have 4 unused bits, and 3 digits have 2. They may be set, and are
// ignored on purpose: "QR==" gives the same byte as "QQ==".
static int aic_rt_base64_decode_short_group(
    const unsigned char* text,
    int64_t digit_count,
    unsigned char* data
) {
    uint32_t group = 0;
    for (int64_t i = 0; i < digit_count; i++) {
        uint32_t value = aic_rt_base64_value_of_digit[text[i]];
        if (value == 0) {
            return 0;
        }
        group = (group << 6) | (value & 63u);
    }
    if (digit_count == 2) {
        data[0] = (unsigned char)(group >> 4);
    } else {
        data[0] = (unsigned char)(group >> 10);
        data[1] = (unsigned char)((group >> 2) & 255u);
    }
    return 1;
}

void aic_rt_crypto_base64_encode(
    const char* data_ptr,
    int64_t data_len,
    int64_t data_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)data_cap;
    aic_rt_crypto_set_empty(out_ptr, out_len);
    if (out_ptr == NULL || out_len == NULL) {
        return;
    }
    if (data_len < 0 || (data_len > 0 && data_ptr == NULL)) {
        return;
    }
    int64_t full_groups = data_len / 3;
    int64_t rest = data_len % 3;
    int64_t all_groups = full_groups + (rest > 0 ? 1 : 0);
    if (all_groups > INT64_MAX / 4) {
        return;
    }
    int64_t text_len = all_groups * 4;
    // The NUL needs one more byte. This matters where size_t has 32 bits.
    if ((uint64_t)text_len >= SIZE_MAX) {
        return;
    }

    const unsigned char* data = (const unsigned char*)data_ptr;
    char* text = (char*)malloc((size_t)text_len + 1);
    for (int64_t i = 0; i < full_groups; i++) {
        aic_rt_base64_encode_group(&data[i * 3], &text[i * 4]);
    }
    if (rest > 0) {
        aic_rt_base64_encode_short_group(&data[full_groups * 3], rest, &text[full_groups * 4]);
    }
    text[text_len] = '\0';
    *out_ptr = text;
    *out_len = text_len;
}

// Returns 0 on success, 1 for a wrong text, 3 for a missing out pointer.
int64_t aic_rt_crypto_base64_decode(
    const char* text_ptr,
    int64_t text_len,
    int64_t text_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)text_cap;
    aic_rt_crypto_set_empty(out_ptr, out_len);
    if (out_ptr == NULL || out_len == NULL) {
        return 3;
    }
    if (text_len < 0 || (text_len > 0 && text_ptr == NULL) || text_len % 4 != 0) {
        return 1;
    }

    // Only the last two characters can be padding. '=' at any other place is not a digit,
    // and the functions for the groups refuse it.
    const unsigned char* text = (const unsigned char*)text_ptr;
    int64_t padding = 0;
    if (text_len > 0 && text[text_len - 1] == '=') {
        padding = text[text_len - 2] == '=' ? 2 : 1;
    }
    int64_t full_groups = text_len / 4 - (padding > 0 ? 1 : 0);
    int64_t data_len = text_len / 4 * 3 - padding;

    unsigned char* data = (unsigned char*)malloc((size_t)data_len + 1);
    int valid = 1;
    for (int64_t i = 0; valid && i < full_groups; i++) {
        valid = aic_rt_base64_decode_group(&text[i * 4], &data[i * 3]);
    }
    if (valid && padding > 0) {
        valid = aic_rt_base64_decode_short_group(&text[full_groups * 4], 4 - padding, &data[full_groups * 3]);
    }
    if (!valid) {
        free(data);
        return 1;
    }
    data[data_len] = 0;
    *out_ptr = (char*)data;
    *out_len = data_len;
    return 0;
}

void aic_rt_crypto_random_bytes(int64_t count, char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (out_ptr == NULL || out_len == NULL) {
        return;
    }
    if (count <= 0) {
        aic_rt_crypto_set_empty(out_ptr, out_len);
        return;
    }
    size_t out_n = (size_t)count;
    if (out_n > (size_t)INT64_MAX) {
        aic_rt_crypto_set_empty(out_ptr, out_len);
        return;
    }
    unsigned char* out = (unsigned char*)malloc(out_n + 1);
    if (!aic_rt_crypto_fill_random(out, out_n)) {
        free(out);
        aic_rt_crypto_set_empty(out_ptr, out_len);
        return;
    }
    out[out_n] = '\0';
    *out_ptr = (char*)out;
    *out_len = (int64_t)out_n;
}

int64_t aic_rt_crypto_secure_eq(
    const char* a_ptr,
    int64_t a_len,
    int64_t a_cap,
    const char* b_ptr,
    int64_t b_len,
    int64_t b_cap
) {
    (void)a_cap;
    (void)b_cap;
    if (a_len < 0 || b_len < 0) {
        return 0;
    }
    if ((a_len > 0 && a_ptr == NULL) || (b_len > 0 && b_ptr == NULL)) {
        return 0;
    }
    size_t la = (size_t)a_len;
    size_t lb = (size_t)b_len;
    size_t max = la > lb ? la : lb;
    unsigned int diff = la != lb;
    for (size_t i = 0; i < max; ++i) {
        unsigned char av = i < la ? (unsigned char)a_ptr[i] : 0;
        unsigned char bv = i < lb ? (unsigned char)b_ptr[i] : 0;
        diff |= (unsigned int)(av ^ bv);
    }
    return diff == 0 ? 1 : 0;
}

/*
 * The values of `std.secret`. The bytes stay in one block, which nothing copies on the way to a
 * function of the runtime, and the block is erased before it goes back to the allocator. The
 * program has only the number of the slot.
 */
typedef struct {
    AicSlotHeader header;
    char* bytes;
    size_t len;
} AicSecretSlot;

static AicSlotTable aic_rt_secrets = AIC_RT_SLOT_TABLE_INIT(AicSecretSlot);

/* A block for the bytes of a secret, for aic_rt_secret_keep. */
static char* aic_rt_secret_alloc(size_t len) {
    return (char*)malloc(len + 1);
}

/* Erases and frees the first `len` bytes at `bytes`. */
static void aic_rt_secret_drop(char* bytes, size_t len) {
    if (bytes != NULL) {
        aic_rt_erase(bytes, len);
        free(bytes);
    }
}

/* A secret that owns `bytes` now. */
static int64_t aic_rt_secret_keep(char* bytes, size_t len) {
    AicSecretSlot* slot = (AicSecretSlot*)aic_rt_slot_take(&aic_rt_secrets, AIC_RT_SLOT_MAX);
    if (slot == NULL) {
        /* A secret without its bytes would be an empty key. */
        aic_rt_secret_drop(bytes, len);
        aic_rt_out_of_memory(1, sizeof(AicSecretSlot));
    }
    slot->bytes = bytes;
    slot->len = len;
    return aic_rt_slot_open(slot);
}

/* Leaves a secret. The last thread that leaves a closed one erases it. */
static void aic_rt_secret_leave(AicSecretSlot* slot) {
    if (slot == NULL || !aic_rt_slot_leave(slot)) {
        return;
    }
    aic_rt_secret_drop(slot->bytes, slot->len);
    slot->bytes = NULL;
    slot->len = 0;
    aic_rt_slot_put(&aic_rt_secrets, slot);
}

static void aic_rt_secret_exit(AicSecretSlot** slot) {
    aic_rt_secret_leave(*slot);
    *slot = NULL;
}

/* The secret with this number until the end of the block, or NULL. */
#define AIC_RT_USE_SECRET(name, handle)                                                          \
    AicSecretSlot* name AIC_RT_ON_EXIT(aic_rt_secret_exit) =                                     \
        (AicSecretSlot*)aic_rt_slot_enter(&aic_rt_secrets, handle)

int64_t aic_rt_secret_close(int64_t handle) {
    aic_rt_secret_leave((AicSecretSlot*)aic_rt_slot_close(&aic_rt_secrets, handle));
    return 0;
}

int64_t aic_rt_secret_new(
    const char* data_ptr,
    int64_t data_len,
    int64_t data_cap,
    int64_t* out_handle
) {
    (void)data_cap;
    size_t len = data_ptr != NULL && data_len > 0 ? (size_t)data_len : 0;
    char* bytes = aic_rt_secret_alloc(len);
    if (len > 0) {
        memcpy(bytes, data_ptr, len);
    }
    *out_handle = aic_rt_secret_keep(bytes, len);
    aic_rt_erase_traces(AIC_RT_ERASE_STACK_BYTES);
    return 0;
}

int64_t aic_rt_secret_len(int64_t handle, int64_t* out_len) {
    AIC_RT_USE_SECRET(slot, handle);
    *out_len = slot == NULL ? 0 : (int64_t)slot->len;
    return 0;
}

/* The byte at `index`, or -1. */
int64_t aic_rt_secret_byte(int64_t handle, int64_t index, int64_t* out_byte) {
    AIC_RT_USE_SECRET(slot, handle);
    int is_inside = slot != NULL && index >= 0 && (uint64_t)index < slot->len;
    *out_byte = is_inside ? (int64_t)(unsigned char)slot->bytes[index] : -1;
    return 0;
}

/* A new secret with the bytes from `start` to `end`, or 0 when they are not all there. */
int64_t aic_rt_secret_part(int64_t handle, int64_t start, int64_t end, int64_t* out_handle) {
    *out_handle = 0;
    AIC_RT_USE_SECRET(slot, handle);
    if (slot == NULL || start < 0 || end < start || (uint64_t)end > slot->len) {
        return 0;
    }
    return aic_rt_secret_new(slot->bytes + start, end - start, end - start, out_handle);
}

/* A normal copy of the bytes, which nothing erases. */
int64_t aic_rt_secret_expose(int64_t handle, char** out_ptr, int64_t* out_len) {
    AIC_RT_USE_SECRET(slot, handle);
    size_t len = slot == NULL ? 0 : slot->len;
    char* text = (char*)malloc(len + 1);
    if (len > 0) {
        memcpy(text, slot->bytes, len);
    }
    text[len] = '\0';
    *out_ptr = text;
    *out_len = (int64_t)len;
    return 0;
}

int64_t aic_rt_secret_equals(int64_t handle, int64_t other, int64_t* out_equal) {
    AIC_RT_USE_SECRET(left, handle);
    AIC_RT_USE_SECRET(right, other);
    *out_equal = left != NULL && right != NULL &&
        aic_rt_crypto_secure_eq(
            left->bytes, (int64_t)left->len, 0, right->bytes, (int64_t)right->len, 0
        );
    aic_rt_erase_traces(AIC_RT_ERASE_STACK_BYTES);
    return 0;
}

int64_t aic_rt_secret_hmac_sha256(
    int64_t handle,
    const char* message_ptr,
    int64_t message_len,
    int64_t message_cap,
    char** out_ptr,
    int64_t* out_len
) {
    AIC_RT_USE_SECRET(key, handle);
    aic_rt_crypto_hmac_sha256_raw(
        key == NULL ? "" : key->bytes,
        key == NULL ? 0 : (int64_t)key->len,
        0,
        message_ptr,
        message_len,
        message_cap,
        out_ptr,
        out_len
    );
    aic_rt_erase_traces(AIC_RT_ERASE_STACK_BYTES);
    return 0;
}

int64_t aic_rt_secret_pbkdf2_sha256(
    int64_t handle,
    const char* salt_ptr,
    int64_t salt_len,
    int64_t salt_cap,
    int64_t iterations,
    int64_t key_length,
    char** out_ptr,
    int64_t* out_len
) {
    AIC_RT_USE_SECRET(password, handle);
    int64_t status = aic_rt_crypto_pbkdf2_sha256(
        password == NULL ? "" : password->bytes,
        password == NULL ? 0 : (int64_t)password->len,
        0,
        salt_ptr,
        salt_len,
        salt_cap,
        iterations,
        key_length,
        out_ptr,
        out_len
    );
    aic_rt_erase_traces(AIC_RT_ERASE_STACK_BYTES);
    return status;
}

static int64_t aic_rt_fs_map_errno(int err) {
    switch (err) {
        case ENOENT:
            return 1;  // NotFound
        case EACCES:
        case EPERM:
            return 2;  // PermissionDenied
        case EEXIST:
            return 3;  // AlreadyExists
        case EINVAL:
        #ifdef ENAMETOOLONG
        case ENAMETOOLONG:
        #endif
            return 4;  // InvalidInput
        default:
            return 5;  // Io
    }
}

#ifdef _WIN32
static int64_t aic_rt_fs_map_win_error(DWORD err) {
    switch (err) {
        case ERROR_FILE_NOT_FOUND:
        case ERROR_PATH_NOT_FOUND:
            return 1;
        case ERROR_ACCESS_DENIED:
            return 2;
        case ERROR_ALREADY_EXISTS:
        case ERROR_FILE_EXISTS:
            return 3;
        case ERROR_INVALID_NAME:
        case ERROR_INVALID_PARAMETER:
            return 4;
        default:
            return 5;
    }
}
#endif

static char* aic_rt_fs_copy_slice(const char* ptr, int64_t len) {
    if (ptr == NULL || len < 0) {
        return NULL;
    }
    size_t n = (size_t)len;
    char* out = (char*)malloc(n + 1);
    if (n > 0) {
        memcpy(out, ptr, n);
    }
    out[n] = '\0';
    return out;
}

/* A path, a command or another name for the system as a C string. NULL for one with a zero
 * byte: the system would stop there and use another file. */
static char* aic_rt_fs_copy_name(const char* ptr, int64_t len) {
    if (ptr != NULL && len > 0 && memchr(ptr, '\0', (size_t)len) != NULL) {
        return NULL;
    }
    return aic_rt_fs_copy_slice(ptr, len);
}

static int aic_rt_fs_invalid_input_path(const char* path) {
    return path == NULL || path[0] == '\0';
}

/* A directory of `scratch_dir`. It goes away with its handle. */
typedef struct {
    int parent; /* the open directory around it */
    char* name; /* in `parent` */
} AicScratchDir;

/*
 * Writes to an open file.
 *
 * Texts for a regular file wait in a buffer of the slot. `aic_rt_fs_file_send` gives them to
 * the system: when the next text does not fit, for `file_flush`, when the file closes, at the
 * end of the program and in `aic_rt_stop`. A text is never cut to fill the buffer, so two
 * programs that append to one file do not mix up their lines.
 *
 * Pipes, terminals and devices get each text at once, because another program can wait for it.
 *
 * What the system refuses stays in the buffer, and the next write, flush or close tries again
 * from the first byte that is missing. Until that works, no new text is accepted.
 *
 * A handle of `open_with` can read and write (#756). It has one position, which belongs to the
 * reads: that of the descriptor, with the bytes that `file` has read ahead. Its writes go to the
 * end with `pwrite`, which does not move the position. So the buffer and the bytes read ahead can
 * hide something from each other, and the rules are: `aic_rt_fs_before_read` comes before each
 * read, and each function that uses the file without the buffer sends the buffer first. Who
 * changes the file sets `is_stale`, so that the next read forgets what `file` has read ahead.
 *
 * A stack overflow can stop a thread inside of these functions, and `aic_rt_stop` then sends
 * the buffer on the same thread, which gets the lock a second time. So the slot is right at
 * each call of another function, the only place for an overflow: `used` counts a text after
 * all of its bytes are there, `sent` counts what each `write` took, and `used` is 0 before
 * `sent` is. The fences for signals keep this order. A slot that is closing is left out, and
 * `aic_rt_fs_file_close` sends its buffer while it is still open.
 *
 * The lock of `file` protects the buffer. The stream itself is used only for reading, and on
 * Windows, where every text is written at once.
 */
#define AIC_RT_FS_BUFFER_BYTES ((size_t)8192)

typedef enum {
    AIC_RT_FS_WAY_UNKNOWN, /* nothing was written yet */
    AIC_RT_FS_WAY_AT_ONCE,
    AIC_RT_FS_WAY_BUFFER,
} AicFsWriteWay;

typedef struct {
    AicSlotHeader header;
    FILE* file;             /* locked by the C library, see aic_rt_fs_file_leave */
    int in_scratch;         /* a scratch directory, or something below one */
    AicScratchDir* scratch; /* the handle that owns the scratch directory, or NULL */
    AicFsWriteWay way;
    _Atomic(char*) buffer; /* AIC_RT_FS_BUFFER_BYTES, or NULL */
    size_t used;           /* bytes of `buffer` with text */
    size_t sent;           /* how many of them the system has */
    int has_failed;        /* the system refused the rest the last time */
    int lost;              /* the `errno` of a failed `file_sync`, see part02.c, or 0 */
    int adds_at_end;       /* the handle can read too, so a write must not move the position */
    int is_stale;          /* the file is not what `file` has read ahead any more */
} AicFsFileSlot;
static AicSlotTable aic_rt_fs_files = AIC_RT_SLOT_TABLE_INIT(AicFsFileSlot);
static int64_t aic_rt_fs_file_table_limit = AIC_RT_SLOT_MAX;
static pthread_once_t aic_rt_fs_limits_once = PTHREAD_ONCE_INIT;

static void aic_rt_fs_limits_init(void) {
    aic_rt_fs_file_table_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_FS_FILES",
        AIC_RT_SLOT_MAX,
        1,
        AIC_RT_SLOT_MAX
    );
}

static void aic_rt_fs_limits_ensure(void) {
    (void)pthread_once(&aic_rt_fs_limits_once, aic_rt_fs_limits_init);
}

/* Several threads can use one file through its id. The C library locks a FILE
 * for each call, and a call that needs more than one step locks it itself. */
static AicFsFileSlot* aic_rt_fs_file_enter(int64_t handle) {
    return (AicFsFileSlot*)aic_rt_slot_enter(&aic_rt_fs_files, handle);
}

#ifdef _WIN32
static int aic_rt_fs_file_send(AicFsFileSlot* slot) {
    (void)slot;
    return 0;
}
#else
#define AIC_RT_FS_CALL_BYTES ((size_t)1 << 30) /* macOS refuses more than 2 GiB in one call */

/* Gives `len` bytes to the system and adds what it took to `*sent`. Returns 0 or the `errno`. */
static int aic_rt_fs_write_out(
    AicFsFileSlot* slot,
    const char* bytes,
    size_t len,
    size_t* sent
) {
    int fd = fileno(slot->file);
    while (*sent < len) {
        size_t rest = len - *sent;
        size_t count = rest < AIC_RT_FS_CALL_BYTES ? rest : AIC_RT_FS_CALL_BYTES;
        ssize_t written = -1;
        if (slot->adds_at_end) {
            struct stat info;
            if (fstat(fd, &info) == 0) {
                written = pwrite(fd, bytes + *sent, count, info.st_size);
            }
        } else {
            written = write(fd, bytes + *sent, count);
        }
        if (written < 0 && errno == EINTR) {
            continue;
        }
        if (written <= 0) {
            return written < 0 ? errno : EIO;
        }
        *sent += (size_t)written;
        atomic_signal_fence(memory_order_seq_cst);
    }
    return 0;
}

/* Gives the buffer to the system. Returns 0 or the `errno`. The caller has the lock of the
 * file, or is the last one that uses the slot. */
static int aic_rt_fs_file_send(AicFsFileSlot* slot) {
    if (slot->used == 0) {
        return 0;
    }
    char* buffer = atomic_load_explicit(&slot->buffer, memory_order_relaxed);
    int err = aic_rt_fs_write_out(slot, buffer, slot->used, &slot->sent);
    slot->has_failed = err != 0;
    if (err == 0) {
        slot->used = 0;
        atomic_signal_fence(memory_order_seq_cst);
        slot->sent = 0;
    }
    return err;
}
#endif

/* Comes before each read of `file`, so that the read sees all earlier writes. Returns 0 or the
 * `errno`. The caller has the lock of the file. */
static int aic_rt_fs_before_read(AicFsFileSlot* slot) {
    int err = aic_rt_fs_file_send(slot);
#ifndef _WIN32
    off_t position = err == 0 && slot->is_stale ? ftello(slot->file) : -1;
    /* A pipe has no position, and what was read ahead is gone from it. */
    if (position >= 0) {
#ifdef __APPLE__
        (void)fpurge(slot->file);
#else
        (void)fflush(slot->file);
#endif
        err = fseeko(slot->file, position, SEEK_SET) == 0 ? 0 : errno;
        slot->is_stale = err != 0;
    }
#endif
    return err;
}

/* See `Dir` and `ReadDir` in `part03.c`. */
static void aic_rt_scratch_remove(AicScratchDir* scratch, int dir);

/* The last thread that leaves a closed file writes the rest and closes it. Returns the
 * `errno` of what failed, or 0. */
static int aic_rt_fs_file_leave(AicFsFileSlot* slot) {
    if (!aic_rt_slot_leave(slot)) {
        return 0;
    }
    FILE* file = slot->file;
    AicScratchDir* scratch = slot->scratch;
    int err = aic_rt_fs_file_send(slot);
    if (err == 0) {
        err = slot->lost;
    }
    aic_rt_sys_free(atomic_load_explicit(&slot->buffer, memory_order_relaxed));
    slot->file = NULL;
    slot->scratch = NULL;
    aic_rt_slot_put(&aic_rt_fs_files, slot);
    if (scratch != NULL) {
        aic_rt_scratch_remove(scratch, fileno(file));
    }
    if (fclose(file) != 0 && err == 0) {
        err = errno;
    }
    return err;
}

/* Whether the sandbox or a test refuses `operation` on an open file. A test can use what is
 * in a scratch directory. Returns 0 or the error code. */
static int64_t aic_rt_fs_file_refused(int64_t handle, const char* operation) {
    int allowed = aic_rt_sandbox_allow_fs();
    if (allowed && aic_rt_mock_no_real_io()) {
        AicFsFileSlot* slot = aic_rt_fs_file_enter(handle);
        allowed = slot != NULL && slot->in_scratch;
        if (slot != NULL) {
            (void)aic_rt_fs_file_leave(slot);
        }
    }
    return allowed ? 0 : aic_rt_sandbox_violation("fs", operation, 2);
}

/* Gives `file` a handle, and `scratch` with it. Both are gone when this fails. */
static int64_t aic_rt_fs_store_file(
    FILE* file,
    int in_scratch,
    AicScratchDir* scratch,
    int64_t* out_handle
) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    if (file == NULL) {
        return 5;
    }
    aic_rt_fs_limits_ensure();
    AicFsFileSlot* slot =
        (AicFsFileSlot*)aic_rt_slot_take(&aic_rt_fs_files, aic_rt_fs_file_table_limit);
    if (slot == NULL) {
        if (scratch != NULL) {
            aic_rt_scratch_remove(scratch, fileno(file));
        }
        fclose(file);
        return 5;
    }
    slot->file = file;
    slot->in_scratch = in_scratch;
    slot->scratch = scratch;
    slot->way = AIC_RT_FS_WAY_UNKNOWN;
    atomic_store_explicit(&slot->buffer, NULL, memory_order_relaxed);
    slot->used = 0;
    slot->sent = 0;
    slot->has_failed = 0;
    slot->lost = 0;
    slot->adds_at_end = 0;
    slot->is_stale = 0;
    int64_t handle = aic_rt_slot_open(slot);
    if (out_handle != NULL) {
        *out_handle = handle;
    }
    return 0;
}

static int64_t aic_rt_fs_store_file_handle(FILE* file, int64_t* out_handle) {
    return aic_rt_fs_store_file(file, 0, NULL, out_handle);
}

static int aic_rt_fs_is_sep(char ch) {
    return ch == '/' || ch == '\\';
}

#ifdef _WIN32
static int aic_rt_fs_is_drive_letter(char ch) {
    return (ch >= 'A' && ch <= 'Z') || (ch >= 'a' && ch <= 'z');
}
#endif

static int64_t aic_rt_fs_mkdir_allow_existing(const char* path) {
#ifdef _WIN32
    if (_mkdir(path) == 0) {
        return 0;
    }
#else
    if (mkdir(path, 0777) == 0) {
        return 0;
    }
#endif
    int err = errno;
    if (err == EEXIST) {
        struct stat info;
        if (stat(path, &info) == 0) {
#ifdef _WIN32
            if ((info.st_mode & _S_IFDIR) != 0) {
                return 0;
            }
#else
            if (S_ISDIR(info.st_mode)) {
                return 0;
            }
#endif
        }
        return 3;
    }
    return aic_rt_fs_map_errno(err);
}

static void aic_rt_fs_free_string_items(AicString* items, size_t count) {
    if (items == NULL) {
        return;
    }
    for (size_t i = 0; i < count; ++i) {
        free((void*)items[i].ptr);
    }
    free(items);
}

static void aic_rt_fs_write_string_items(char** out_ptr, int64_t* out_count, AicString* items, size_t count) {
    if (out_count != NULL) {
        if (count > (size_t)INT64_MAX) {
            *out_count = 0;
        } else {
            *out_count = (int64_t)count;
        }
    }
    if (out_ptr != NULL) {
        *out_ptr = (char*)items;
    } else {
        aic_rt_fs_free_string_items(items, count);
    }
}

static int64_t aic_rt_fs_push_string_item(
    AicString** items,
    size_t* len,
    size_t* cap,
    const char* text
) {
    if (items == NULL || len == NULL || cap == NULL || text == NULL) {
        return 4;
    }
    if (*len >= *cap) {
        size_t next_cap = *cap == 0 ? 8 : *cap;
        while (next_cap <= *len) {
            if (next_cap > SIZE_MAX / 2) {
                return 5;
            }
            next_cap *= 2;
        }
        if (next_cap > SIZE_MAX / sizeof(AicString)) {
            return 5;
        }
        AicString* grown = (AicString*)realloc(*items, next_cap * sizeof(AicString));
        for (size_t i = *cap; i < next_cap; ++i) {
            grown[i].ptr = NULL;
            grown[i].len = 0;
            grown[i].cap = 0;
        }
        *items = grown;
        *cap = next_cap;
    }

    size_t text_len = strlen(text);
    if (text_len > (size_t)INT64_MAX) {
        return 5;
    }
    char* text_copy = aic_rt_fs_copy_slice(text, (int64_t)text_len);
    (*items)[*len].ptr = text_copy;
    (*items)[*len].len = (int64_t)text_len;
    (*items)[*len].cap = (int64_t)text_len;
    *len += 1;
    return 0;
}

int64_t aic_rt_fs_exists(const char* path_ptr, int64_t path_len, int64_t path_cap) {
    (void)path_cap;
    /* As AIC_RT_SANDBOX_BLOCK_FS, but the result is no error code. */
    if (aic_rt_mock_no_real_io() || !aic_rt_sandbox_allow_fs()) {
        (void)aic_rt_sandbox_violation("fs", "exists", 2);
        return 0;
    }
    char* path = aic_rt_fs_copy_name(path_ptr, path_len);
    if (path == NULL) {
        return 0;
    }
    if (aic_rt_fs_invalid_input_path(path)) {
        free(path);
        return 0;
    }
    struct stat info;
    int ok = stat(path, &info) == 0;
    free(path);
    return ok ? 1 : 0;
}

static void aic_rt_write_text_out(char** out_ptr, int64_t* out_len, char* owned, size_t len);

/* Reads from the position of `f` to the end. The size of the file is only a hint: a pipe and
 * most files in /proc have none, and a file can grow. Returns 0 or an `errno` value. */
static int aic_rt_file_read_rest(FILE* f, char** out_ptr, size_t* out_len) {
    struct stat info;
    size_t capacity = 4096;
    if (fstat(fileno(f), &info) == 0) {
        /* A directory can be opened, and reading it fails only on some systems. */
        if (S_ISDIR(info.st_mode)) {
            return EISDIR;
        }
        if (S_ISREG(info.st_mode) && info.st_size > 0) {
            /* One byte more, so the first read sees the end. */
            capacity = (size_t)info.st_size + 1;
        }
    }
    char* buffer = (char*)malloc(capacity + 1);
    size_t len = 0;
    for (;;) {
        len += fread(buffer + len, 1, capacity - len, f);
        if (ferror(f)) {
            int err = errno;
            free(buffer);
            return err == 0 ? EIO : err;
        }
        if (len < capacity) {
            break;
        }
        if (capacity > (size_t)INT64_MAX / 2 - 1) {
            free(buffer);
            return EFBIG;
        }
        capacity *= 2;
        buffer = (char*)realloc(buffer, capacity + 1);
    }
    buffer[len] = '\0';
    *out_ptr = buffer;
    *out_len = len;
    return 0;
}

/* Reads the rest of `f` and closes it. */
static int64_t aic_rt_fs_read_all(FILE* f, char** out_ptr, int64_t* out_len) {
    char* text = NULL;
    size_t len = 0;
    int err = aic_rt_file_read_rest(f, &text, &len);
    fclose(f);
    if (err != 0) {
        return aic_rt_fs_map_errno(err);
    }
    aic_rt_write_text_out(out_ptr, out_len, text, len);
    return 0;
}

int64_t aic_rt_fs_read_text(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)path_cap;
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_FS("read_text", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    char* path = aic_rt_fs_copy_name(path_ptr, path_len);
    if (path == NULL) {
        return 4;
    }
    if (aic_rt_fs_invalid_input_path(path)) {
        free(path);
        return 4;
    }

    FILE* f = fopen(path, "rb");
    free(path);
    if (f == NULL) {
        return aic_rt_fs_map_errno(errno);
    }

    return aic_rt_fs_read_all(f, out_ptr, out_len);
}

/* Writes the text to `f` and closes it. */
static int64_t aic_rt_fs_write_all(FILE* f, const char* content_ptr, int64_t content_len) {
    size_t target = (size_t)content_len;
    if (target > 0) {
        size_t written = fwrite(content_ptr, 1, target, f);
        if (written != target) {
            int err = errno;
            fclose(f);
            return aic_rt_fs_map_errno(err);
        }
    }

    if (fclose(f) != 0) {
        return aic_rt_fs_map_errno(errno);
    }
    return 0;
}

int64_t aic_rt_fs_write_text(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    const char* content_ptr,
    int64_t content_len,
    int64_t content_cap
) {
    (void)path_cap;
    (void)content_cap;
    AIC_RT_SANDBOX_BLOCK_FS("write_text", 2);
    if (content_len < 0 || (content_len > 0 && content_ptr == NULL)) {
        return 4;
    }
    char* path = aic_rt_fs_copy_name(path_ptr, path_len);
    if (path == NULL) {
        return 4;
    }
    if (aic_rt_fs_invalid_input_path(path)) {
        free(path);
        return 4;
    }

    FILE* f = fopen(path, "wb");
    free(path);
    if (f == NULL) {
        return aic_rt_fs_map_errno(errno);
    }

    return aic_rt_fs_write_all(f, content_ptr, content_len);
}

int64_t aic_rt_fs_append_text(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    const char* content_ptr,
    int64_t content_len,
    int64_t content_cap
) {
    (void)path_cap;
    (void)content_cap;
    AIC_RT_SANDBOX_BLOCK_FS("append_text", 2);
    if (content_len < 0 || (content_len > 0 && content_ptr == NULL)) {
        return 4;
    }
    char* path = aic_rt_fs_copy_name(path_ptr, path_len);
    if (path == NULL) {
        return 4;
    }
    if (aic_rt_fs_invalid_input_path(path)) {
        free(path);
        return 4;
    }

    FILE* f = fopen(path, "ab");
    free(path);
    if (f == NULL) {
        return aic_rt_fs_map_errno(errno);
    }

    return aic_rt_fs_write_all(f, content_ptr, content_len);
}

/* Whether both are one file on the disk, also through a link or another path. */
static int aic_rt_fs_is_same_file(FILE* a, FILE* b) {
#ifdef _WIN32
    BY_HANDLE_FILE_INFORMATION x;
    BY_HANDLE_FILE_INFORMATION y;
    return GetFileInformationByHandle((HANDLE)_get_osfhandle(_fileno(a)), &x) &&
        GetFileInformationByHandle((HANDLE)_get_osfhandle(_fileno(b)), &y) &&
        x.dwVolumeSerialNumber == y.dwVolumeSerialNumber &&
        x.nFileIndexHigh == y.nFileIndexHigh && x.nFileIndexLow == y.nFileIndexLow;
#else
    struct stat x;
    struct stat y;
    return fstat(fileno(a), &x) == 0 && fstat(fileno(b), &y) == 0 && S_ISREG(x.st_mode) &&
        x.st_dev == y.st_dev && x.st_ino == y.st_ino;
#endif
}

/* Cuts `out` to 0 bytes and writes the content of `in` to it. */
static int64_t aic_rt_fs_copy_content(FILE* in, FILE* out) {
#ifdef _WIN32
    int cut = _chsize_s(_fileno(out), 0) == 0;
#else
    /* A device or a pipe has no length to cut. */
    struct stat info;
    int cut = fstat(fileno(out), &info) == 0 &&
        (!S_ISREG(info.st_mode) || ftruncate(fileno(out), 0) == 0);
#endif
    if (!cut) {
        return aic_rt_fs_map_errno(errno);
    }
    unsigned char buf[4096];
    size_t n;
    while ((n = fread(buf, 1, sizeof(buf), in)) > 0) {
        if (fwrite(buf, 1, n, out) != n) {
            return aic_rt_fs_map_errno(errno);
        }
    }
    return ferror(in) ? aic_rt_fs_map_errno(errno) : 0;
}

int64_t aic_rt_fs_copy(
    const char* from_ptr,
    int64_t from_len,
    int64_t from_cap,
    const char* to_ptr,
    int64_t to_len,
    int64_t to_cap
) {
    (void)from_cap;
    (void)to_cap;
    AIC_RT_SANDBOX_BLOCK_FS("copy", 2);
    char* from_path = aic_rt_fs_copy_name(from_ptr, from_len);
    char* to_path = aic_rt_fs_copy_name(to_ptr, to_len);
    if (from_path == NULL || to_path == NULL) {
        free(from_path);
        free(to_path);
        return 4;
    }
    if (aic_rt_fs_invalid_input_path(from_path) || aic_rt_fs_invalid_input_path(to_path)) {
        free(from_path);
        free(to_path);
        return 4;
    }

    int64_t result = 0;
    FILE* in = fopen(from_path, "rb");
    FILE* out = NULL;
    struct stat info;
    if (in == NULL) {
        result = aic_rt_fs_map_errno(errno);
    } else if (fstat(fileno(in), &info) == 0 && S_ISDIR(info.st_mode)) {
        /* A directory can be opened. Reading it fails later, when the target is empty. */
        result = 5;
    } else {
        /* "ab" does not cut the target to 0 bytes, which can be the source too. */
        out = fopen(to_path, "ab");
        if (out == NULL) {
            result = aic_rt_fs_map_errno(errno);
        } else if (aic_rt_fs_is_same_file(in, out)) {
            result = 4;
        } else {
            result = aic_rt_fs_copy_content(in, out);
        }
    }
    free(from_path);
    free(to_path);
    if (in != NULL) {
        fclose(in);
    }
    /* The last bytes are written here, so this can fail too. */
    if (out != NULL && fclose(out) != 0 && result == 0) {
        result = aic_rt_fs_map_errno(errno);
    }
    return result;
}

int64_t aic_rt_fs_move(
    const char* from_ptr,
    int64_t from_len,
    int64_t from_cap,
    const char* to_ptr,
    int64_t to_len,
    int64_t to_cap
) {
    (void)from_cap;
    (void)to_cap;
    AIC_RT_SANDBOX_BLOCK_FS("move", 2);
    char* from_path = aic_rt_fs_copy_name(from_ptr, from_len);
    char* to_path = aic_rt_fs_copy_name(to_ptr, to_len);
    if (from_path == NULL || to_path == NULL) {
        free(from_path);
        free(to_path);
        return 4;
    }
    if (aic_rt_fs_invalid_input_path(from_path) || aic_rt_fs_invalid_input_path(to_path)) {
        free(from_path);
        free(to_path);
        return 4;
    }
    int rc = rename(from_path, to_path);
    int err = errno;
    free(from_path);
    free(to_path);
    if (rc != 0) {
        return aic_rt_fs_map_errno(err);
    }
    return 0;
}

int64_t aic_rt_fs_delete(const char* path_ptr, int64_t path_len, int64_t path_cap) {
    (void)path_cap;
    AIC_RT_SANDBOX_BLOCK_FS("delete", 2);
    char* path = aic_rt_fs_copy_name(path_ptr, path_len);
    if (path == NULL) {
        return 4;
    }
    if (aic_rt_fs_invalid_input_path(path)) {
        free(path);
        return 4;
    }
    int rc = remove(path);
    int err = errno;
    free(path);
    if (rc != 0) {
        return aic_rt_fs_map_errno(err);
    }
    return 0;
