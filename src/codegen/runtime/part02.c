}

int64_t aic_rt_fs_metadata(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    int64_t* out_is_file,
    int64_t* out_is_dir,
    int64_t* out_size
) {
    (void)path_cap;
    AIC_RT_SANDBOX_BLOCK_FS("metadata", 2);
    if (out_is_file != NULL) {
        *out_is_file = 0;
    }
    if (out_is_dir != NULL) {
        *out_is_dir = 0;
    }
    if (out_size != NULL) {
        *out_size = 0;
    }
    char* path = aic_rt_fs_copy_name(path_ptr, path_len);
    if (path == NULL) {
        return 4;
    }
    if (aic_rt_fs_invalid_input_path(path)) {
        free(path);
        return 4;
    }
    struct stat info;
    if (stat(path, &info) != 0) {
        int err = errno;
        free(path);
        return aic_rt_fs_map_errno(err);
    }
    free(path);

    if (out_is_file != NULL) {
        *out_is_file = S_ISREG(info.st_mode) ? 1 : 0;
    }
    if (out_is_dir != NULL) {
        *out_is_dir = S_ISDIR(info.st_mode) ? 1 : 0;
    }
    if (out_size != NULL) {
        *out_size = (int64_t)info.st_size;
    }
    return 0;
}

int64_t aic_rt_fs_temp_file(
    const char* prefix_ptr,
    int64_t prefix_len,
    int64_t prefix_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)prefix_cap;
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_FS("temp_file", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (prefix_len < 0) {
        return 4;
    }

    char* prefix = aic_rt_fs_copy_name(prefix_ptr, prefix_len);
    if (prefix == NULL && prefix_len > 0) {
        return 4;
    }
    const char* effective_prefix = (prefix != NULL && prefix[0] != '\0') ? prefix : "aic_";

#ifdef _WIN32
    char temp_dir[MAX_PATH + 1];
    DWORD dir_len = GetTempPathA((DWORD)MAX_PATH, temp_dir);
    if (dir_len == 0 || dir_len > MAX_PATH) {
        free(prefix);
        return 5;
    }
    char filename[MAX_PATH + 1];
    UINT rc = GetTempFileNameA(temp_dir, effective_prefix, 0, filename);
    free(prefix);
    if (rc == 0) {
        return aic_rt_fs_map_win_error(GetLastError());
    }
    size_t out_n = strlen(filename);
    char* owned = (char*)malloc(out_n + 1);
    memcpy(owned, filename, out_n + 1);
    if (out_ptr != NULL) {
        *out_ptr = owned;
    }
    if (out_len != NULL) {
        *out_len = (int64_t)out_n;
    }
    return 0;
#else
    char* tmp = aic_rt_env_copy_or("TMPDIR", "/tmp");
    size_t needed = strlen(tmp) + 1 + strlen(effective_prefix) + 6 + 1;
    char* tmpl = (char*)malloc(needed);
    snprintf(tmpl, needed, "%s/%sXXXXXX", tmp, effective_prefix);
    aic_rt_sys_free(tmp);
    int fd = mkstemp(tmpl);
    free(prefix);
    if (fd < 0) {
        int err = errno;
        free(tmpl);
        return aic_rt_fs_map_errno(err);
    }
    close(fd);
    if (out_ptr != NULL) {
        *out_ptr = tmpl;
    }
    if (out_len != NULL) {
        *out_len = (int64_t)strlen(tmpl);
    }
    return 0;
#endif
}

int64_t aic_rt_fs_temp_dir(
    const char* prefix_ptr,
    int64_t prefix_len,
    int64_t prefix_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)prefix_cap;
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_FS("temp_dir", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (prefix_len < 0) {
        return 4;
    }

    char* prefix = aic_rt_fs_copy_name(prefix_ptr, prefix_len);
    if (prefix == NULL && prefix_len > 0) {
        return 4;
    }
    const char* effective_prefix = (prefix != NULL && prefix[0] != '\0') ? prefix : "aic_";

#ifdef _WIN32
    char temp_dir[MAX_PATH + 1];
    DWORD dir_len = GetTempPathA((DWORD)MAX_PATH, temp_dir);
    if (dir_len == 0 || dir_len > MAX_PATH) {
        free(prefix);
        return 5;
    }

    char candidate[MAX_PATH + 1];
    snprintf(candidate, sizeof(candidate), "%s%s%" PRIu64, temp_dir, effective_prefix, (uint64_t)GetTickCount());
    if (_mkdir(candidate) != 0) {
        int64_t mapped = aic_rt_fs_map_errno(errno);
        free(prefix);
        return mapped;
    }
    free(prefix);

    size_t out_n = strlen(candidate);
    char* owned = (char*)malloc(out_n + 1);
    memcpy(owned, candidate, out_n + 1);
    if (out_ptr != NULL) {
        *out_ptr = owned;
    }
    if (out_len != NULL) {
        *out_len = (int64_t)out_n;
    }
    return 0;
#else
    char* tmp = aic_rt_env_copy_or("TMPDIR", "/tmp");
    size_t needed = strlen(tmp) + 1 + strlen(effective_prefix) + 6 + 1;
    char* tmpl = (char*)malloc(needed);
    snprintf(tmpl, needed, "%s/%sXXXXXX", tmp, effective_prefix);
    aic_rt_sys_free(tmp);
    free(prefix);
    char* out = mkdtemp(tmpl);
    if (out == NULL) {
        int err = errno;
        free(tmpl);
        return aic_rt_fs_map_errno(err);
    }
    if (out_ptr != NULL) {
        *out_ptr = tmpl;
    }
    if (out_len != NULL) {
        *out_len = (int64_t)strlen(tmpl);
    }
    return 0;
#endif
}

int64_t aic_rt_fs_read_bytes(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)path_cap;
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_FS("read_bytes", 2);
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

/* Reads a file of at most `max_bytes` into a secret, without a buffer of the C library. */
int64_t aic_rt_fs_read_secret(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    int64_t max_bytes,
    int64_t* out_handle
) {
    (void)path_cap;
    *out_handle = 0;
    AIC_RT_SANDBOX_BLOCK_FS("read_bytes", 2);
    char* path = aic_rt_fs_copy_name(path_ptr, path_len);
    if (path == NULL || max_bytes < 0 || aic_rt_fs_invalid_input_path(path)) {
        free(path);
        return 4;
    }
#ifdef _WIN32
    int fd = _open(path, _O_RDONLY | _O_BINARY);
#else
    int fd = open(path, O_RDONLY | O_CLOEXEC);
#endif
    int err = errno;
    free(path);
    if (fd < 0) {
        return aic_rt_fs_map_errno(err);
    }
    size_t cap = 256;
    size_t len = 0;
    char* bytes = aic_rt_secret_alloc(cap);
    err = 0;
    for (;;) {
        if (len == cap) {
            /* `realloc` would leave the old bytes behind. */
            char* larger = aic_rt_secret_alloc(cap * 2);
            memcpy(larger, bytes, len);
            aic_rt_secret_drop(bytes, len);
            bytes = larger;
            cap *= 2;
        }
#ifdef _WIN32
        int n = _read(fd, bytes + len, (unsigned)(cap - len < 65536 ? cap - len : 65536));
#else
        ssize_t n = read(fd, bytes + len, cap - len);
#endif
        if (n < 0 && errno == EINTR) {
            continue;
        }
        if (n < 0) {
            err = errno;
        }
        if (n <= 0) {
            break;
        }
        len += (size_t)n;
        if (len > (uint64_t)max_bytes) {
            err = EINVAL;
            break;
        }
    }
#ifdef _WIN32
    (void)_close(fd);
#else
    (void)close(fd);
#endif
    if (err != 0) {
        aic_rt_secret_drop(bytes, len);
        return aic_rt_fs_map_errno(err);
    }
    *out_handle = aic_rt_secret_keep(bytes, len);
    return 0;
}

int64_t aic_rt_fs_write_bytes(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    const char* content_ptr,
    int64_t content_len,
    int64_t content_cap
) {
    (void)path_cap;
    (void)content_cap;
    AIC_RT_SANDBOX_BLOCK_FS("write_bytes", 2);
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

int64_t aic_rt_fs_append_bytes(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    const char* content_ptr,
    int64_t content_len,
    int64_t content_cap
) {
    (void)path_cap;
    (void)content_cap;
    AIC_RT_SANDBOX_BLOCK_FS("append_bytes", 2);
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

static int64_t aic_rt_fs_open_file_mode(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    const char* mode,
    int64_t* out_handle
) {
    (void)path_cap;
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    char* path = aic_rt_fs_copy_name(path_ptr, path_len);
    if (path == NULL) {
        return 4;
    }
    if (aic_rt_fs_invalid_input_path(path)) {
        free(path);
        return 4;
    }
    FILE* file = fopen(path, mode);
    int err = errno;
    free(path);
    if (file == NULL) {
        return aic_rt_fs_map_errno(err);
    }
    return aic_rt_fs_store_file_handle(file, out_handle);
}

int64_t aic_rt_fs_open_read(const char* path_ptr, int64_t path_len, int64_t path_cap, int64_t* out_handle) {
    AIC_RT_SANDBOX_BLOCK_FS("open_read", 2);
    return aic_rt_fs_open_file_mode(path_ptr, path_len, path_cap, "rb", out_handle);
}

int64_t aic_rt_fs_open_write(const char* path_ptr, int64_t path_len, int64_t path_cap, int64_t* out_handle) {
    AIC_RT_SANDBOX_BLOCK_FS("open_write", 2);
    return aic_rt_fs_open_file_mode(path_ptr, path_len, path_cap, "wb", out_handle);
}

int64_t aic_rt_fs_open_append(const char* path_ptr, int64_t path_len, int64_t path_cap, int64_t* out_handle) {
    AIC_RT_SANDBOX_BLOCK_FS("open_append", 2);
    return aic_rt_fs_open_file_mode(path_ptr, path_len, path_cap, "ab", out_handle);
}

/* The caller holds the lock of `file`. */
static int64_t aic_rt_fs_read_line_from(
    FILE* file,
    char** out_ptr,
    int64_t* out_len,
    int64_t* out_has_line
) {
    /* Short lines fit one small block, including the terminator. Read the first
     * byte before allocating so the final EOF needs no block. */
    size_t cap = 32;
    size_t len = 0;
    int ch = aic_rt_file_next(file);
    if (ch == EOF) {
        int err = errno;
        return ferror(file) ? aic_rt_fs_map_errno(err) : 0;
    }
    char* line = (char*)malloc(cap);
    for (; ch != EOF; ch = aic_rt_file_next(file)) {
        if (ch == '\n') {
            break;
        }
        if (ch == '\r') {
            int next = aic_rt_file_next(file);
            if (next != '\n' && next != EOF) {
                ungetc(next, file);
            }
            break;
        }
        if (len + 1 >= cap) {
            size_t next_cap = cap < 128 ? 128 : cap * 2;
            if (next_cap <= cap || next_cap > SIZE_MAX - 1) {
                free(line);
                return 5;
            }
            char* grown = (char*)realloc(line, next_cap);
            line = grown;
            cap = next_cap;
        }
        line[len++] = (char)ch;
    }

    if (ch == EOF && ferror(file)) {
        int err = errno;
        free(line);
        return aic_rt_fs_map_errno(err);
    }

    line[len] = '\0';
    if (out_ptr != NULL) {
        *out_ptr = line;
    } else {
        free(line);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)len;
    }
    if (out_has_line != NULL) {
        *out_has_line = 1;
    }
    return 0;
}

int64_t aic_rt_fs_file_read_line(int64_t handle, char** out_ptr, int64_t* out_len, int64_t* out_has_line) {
    AIC_RT_CLEAR_OUT(out_ptr);
    int64_t refused = aic_rt_fs_file_refused(handle, "file_read_line");
    if (refused != 0) {
        return refused;
    }
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (out_has_line != NULL) {
        *out_has_line = 0;
    }
    AicFsFileSlot* slot = aic_rt_fs_file_enter(handle);
    if (slot == NULL) {
        return 4;
    }
    /* One line belongs to one reader. */
    aic_rt_file_lock(slot->file);
    int err = aic_rt_fs_before_read(slot);
    int64_t result = err == 0
        ? aic_rt_fs_read_line_from(slot->file, out_ptr, out_len, out_has_line)
        : aic_rt_fs_map_errno(err);
    aic_rt_file_unlock(slot->file);
    (void)aic_rt_fs_file_leave(slot);
    return result;
}

enum { AIC_RT_IO_CHUNK_BYTES = 64 * 1024 };

/* The next bytes of an open file, or of the standard input when `file` is negative. The
 * bytes stay as they are, with their line ends. Returns 1 at the end of the input. */
static int64_t aic_rt_io_read_into(int64_t file, char* bytes, int64_t* out_len) {
    *out_len = 0;
    AicFsFileSlot* slot = NULL;
    FILE* stream = stdin;
    if (file >= 0) {
        if (aic_rt_fs_file_refused(file, "stream_copy") != 0) {
            return 3;
        }
        slot = aic_rt_fs_file_enter(file);
        if (slot == NULL) {
            return 2;
        }
        stream = slot->file;
    } else {
        int64_t mock_rc = aic_rt_mock_read_into(bytes, AIC_RT_IO_CHUNK_BYTES, out_len);
        if (mock_rc != 1) {
            return mock_rc;
        }
        if (aic_rt_mock_no_real_io()) {
            return 1;
        }
    }
    size_t len = 0;
    aic_rt_file_lock(stream);
    int failed = slot != NULL && aic_rt_fs_before_read(slot) != 0;
    if (slot != NULL) {
        len = failed ? 0 : fread(bytes, 1, AIC_RT_IO_CHUNK_BYTES, stream);
    } else {
        /* A person or a pipe can stop after a line, so a line does not wait for more. */
        int ch = EOF;
        while (len < AIC_RT_IO_CHUNK_BYTES && (ch = aic_rt_file_next(stream)) != EOF) {
            bytes[len++] = (char)ch;
            if (ch == '\n') {
                break;
            }
        }
    }
    if (len == 0 && ferror(stream)) {
        failed = 1;
        clearerr(stream);
    }
    aic_rt_file_unlock(stream);
    if (slot != NULL) {
        (void)aic_rt_fs_file_leave(slot);
    }
    if (len == 0) {
        return failed ? 3 : 1;
    }
    *out_len = (int64_t)len;
    return 0;
}

/* TCP writers still need an owned string. The caller can keep it across reads. */
int64_t aic_rt_io_read_chunk(int64_t file, char** out_ptr, int64_t* out_len) {
    char bytes[AIC_RT_IO_CHUNK_BYTES];
    *out_ptr = NULL;
    int64_t result = aic_rt_io_read_into(file, bytes, out_len);
    if (result == 0) {
        size_t len = (size_t)*out_len;
        char* owned = (char*)malloc(len + 1);
        memcpy(owned, bytes, len);
        owned[len] = '\0';
        *out_ptr = owned;
    }
    return result;
}

#ifndef _WIN32
/* Set when the program ends. Nobody writes a buffer after that, so no text waits any more. */
static atomic_int aic_rt_fs_is_ending;
static int aic_rt_fs_end_is_watched;
static pthread_once_t aic_rt_fs_end_once = PTHREAD_ONCE_INIT;

/* Writes what waits in the buffers at the normal end, `exit` and a panic of `main`. It does
 * not wait for a thread that writes to a pipe, because such a file has no buffer. */
static void aic_rt_fs_send_all(void) {
    atomic_store_explicit(&aic_rt_fs_is_ending, 1, memory_order_relaxed);
    /* Together with the fence in `aic_rt_fs_choose_way`: this thread sees the new buffer, or
     * the other thread sees that the program ends. */
    atomic_thread_fence(memory_order_seq_cst);
    int64_t len = aic_rt_slot_table_len(&aic_rt_fs_files);
    for (int64_t i = 0; i < len; ++i) {
        AicFsFileSlot* slot = aic_rt_fs_file_enter(aic_rt_slot_handle_at(&aic_rt_fs_files, i));
        if (slot == NULL) {
            continue;
        }
        if (atomic_load_explicit(&slot->buffer, memory_order_acquire) != NULL) {
            aic_rt_file_lock(slot->file);
            (void)aic_rt_fs_file_send(slot);
            aic_rt_file_unlock(slot->file);
        }
        (void)aic_rt_fs_file_leave(slot);
    }
}

/* The same for `aic_rt_stop`, also in a signal handler: a file that another thread uses at the
 * moment is left out, and nothing is closed. */
static void aic_rt_fs_send_before_stop(void) {
    int64_t len = aic_rt_slot_table_len(&aic_rt_fs_files);
    for (int64_t i = 0; i < len; ++i) {
        AicFsFileSlot* slot = aic_rt_fs_file_enter(aic_rt_slot_handle_at(&aic_rt_fs_files, i));
        if (slot != NULL && atomic_load_explicit(&slot->buffer, memory_order_acquire) != NULL &&
            ftrylockfile(slot->file) == 0) {
            (void)aic_rt_fs_file_send(slot);
            funlockfile(slot->file);
        }
    }
}

static void aic_rt_fs_watch_end(void) {
    aic_rt_fs_end_is_watched = atexit(aic_rt_fs_send_all) == 0;
    atomic_store_explicit(&aic_rt_before_stop, aic_rt_fs_send_before_stop, memory_order_release);
}

/* Decides at the first write whether texts for this file can wait. */
static void aic_rt_fs_choose_way(AicFsFileSlot* slot) {
    slot->way = AIC_RT_FS_WAY_AT_ONCE;
    int fd = fileno(slot->file);
    struct stat info;
    int flags = fcntl(fd, F_GETFL);
    if (flags < 0 || (flags & O_ACCMODE) == O_RDONLY || fstat(fd, &info) != 0 ||
        !S_ISREG(info.st_mode)) {
        return;
    }
    slot->adds_at_end = (flags & O_ACCMODE) == O_RDWR;
    (void)pthread_once(&aic_rt_fs_end_once, aic_rt_fs_watch_end);
    char* buffer =
        aic_rt_fs_end_is_watched ? (char*)aic_rt_sys_try_malloc(AIC_RT_FS_BUFFER_BYTES) : NULL;
    if (buffer != NULL) {
        slot->way = AIC_RT_FS_WAY_BUFFER;
        atomic_store_explicit(&slot->buffer, buffer, memory_order_release);
        atomic_thread_fence(memory_order_seq_cst);
    }
}

/* Takes a text over. Returns 0, or the `errno` when the text is not accepted. The caller has
 * the lock of the file. */
static int aic_rt_fs_file_put(AicFsFileSlot* slot, const char* text, size_t len) {
    if (slot->way == AIC_RT_FS_WAY_UNKNOWN) {
        aic_rt_fs_choose_way(slot);
    }
    slot->is_stale = slot->adds_at_end;
    if (slot->has_failed || len > AIC_RT_FS_BUFFER_BYTES - slot->used) {
        int err = aic_rt_fs_file_send(slot);
        if (err != 0) {
            return err;
        }
    }
    if (slot->way == AIC_RT_FS_WAY_AT_ONCE || len >= AIC_RT_FS_BUFFER_BYTES) {
        size_t sent = 0;
        return aic_rt_fs_write_out(slot, text, len, &sent);
    }
    char* buffer = atomic_load_explicit(&slot->buffer, memory_order_relaxed);
    memcpy(buffer + slot->used, text, len);
    atomic_signal_fence(memory_order_seq_cst);
    slot->used += len;
    if (atomic_load_explicit(&aic_rt_fs_is_ending, memory_order_relaxed)) {
        return aic_rt_fs_file_send(slot);
    }
    return 0;
}
#else
static int aic_rt_fs_file_put(AicFsFileSlot* slot, const char* text, size_t len) {
    if (fwrite(text, 1, len, slot->file) != len || fflush(slot->file) != 0) {
        return errno;
    }
    return 0;
}
#endif

int64_t aic_rt_fs_file_write_str(
    int64_t handle,
    const char* content_ptr,
    int64_t content_len,
    int64_t content_cap
) {
    (void)content_cap;
    int64_t refused = aic_rt_fs_file_refused(handle, "file_write_str");
    if (refused != 0) {
        return refused;
    }
    if (content_len < 0 || (content_len > 0 && content_ptr == NULL)) {
        return 4;
    }
    AicFsFileSlot* slot = aic_rt_fs_file_enter(handle);
    if (slot == NULL) {
        return 4;
    }
    int err = 0;
    if (content_len > 0) {
        aic_rt_file_lock(slot->file);
        err = aic_rt_fs_file_put(slot, content_ptr, (size_t)content_len);
        aic_rt_file_unlock(slot->file);
    }
    (void)aic_rt_fs_file_leave(slot);
    return err == 0 ? 0 : aic_rt_fs_map_errno(err);
}

/* Gives the texts that wait to the system, and leaves the file open. */
static int64_t aic_rt_fs_file_send_open(int64_t handle) {
    AicFsFileSlot* slot = aic_rt_fs_file_enter(handle);
    if (slot == NULL) {
        return 4;
    }
    aic_rt_file_lock(slot->file);
    int err = aic_rt_fs_file_send(slot);
    aic_rt_file_unlock(slot->file);
    (void)aic_rt_fs_file_leave(slot);
    return err == 0 ? 0 : aic_rt_fs_map_errno(err);
}

int64_t aic_rt_fs_file_flush(int64_t handle) {
    int64_t refused = aic_rt_fs_file_refused(handle, "file_flush");
    return refused != 0 ? refused : aic_rt_fs_file_send_open(handle);
}

/*
 * Bytes at a position, the length of a file, and its lock (#752, #756).
 *
 * `pread` and `pwrite` have a position of their own, so several threads can use one handle.
 */

/* Enters the file of `handle`. Returns 0 or the error code, and then there is no slot. */
static int64_t aic_rt_fs_file_begin(
    int64_t handle,
    const char* operation,
    AicFsFileSlot** out_slot
) {
    int64_t refused = aic_rt_fs_file_refused(handle, operation);
    if (refused != 0) {
        return refused;
    }
    *out_slot = aic_rt_fs_file_enter(handle);
    return *out_slot == NULL ? 4 : 0;
}

static int64_t aic_rt_fs_file_end(AicFsFileSlot* slot, int err) {
    (void)aic_rt_fs_file_leave(slot);
    return err == 0 ? 0 : aic_rt_fs_map_errno(err);
}

/* The next bytes at `*at`, or of the stream when `at` is NULL. Returns 0 or the `errno`. Fewer
 * bytes than `room` mean the end of the file or an error. */
static int aic_rt_fs_read_part(
    AicFsFileSlot* slot,
    const int64_t* at,
    char* bytes,
    size_t room,
    size_t* out_count
) {
    if (at == NULL) {
        *out_count = fread(bytes, 1, room, slot->file);
        int err = *out_count < room && ferror(slot->file) ? errno : 0;
        if (*out_count < room) {
            /* The file can get longer, so its end is no lasting state. */
            clearerr(slot->file);
        }
        return err;
    }
#ifdef _WIN32
    return ENOSYS;
#else
    size_t done = 0;
    while (done < room) {
        size_t rest = room - done;
        size_t count = rest < AIC_RT_FS_CALL_BYTES ? rest : AIC_RT_FS_CALL_BYTES;
        ssize_t got =
            pread(fileno(slot->file), bytes + done, count, (off_t)(*at + (int64_t)done));
        if (got < 0 && errno == EINTR) {
            continue;
        }
        if (got < 0) {
            return errno;
        }
        if (got == 0) {
            break;
        }
        done += (size_t)got;
    }
    *out_count = done;
    return 0;
#endif
}

/* Reads until there are `most` bytes or the file ends. The memory grows with the bytes, so a
 * large `most` costs nothing for a small file. */
static int aic_rt_fs_read_most(
    AicFsFileSlot* slot,
    const int64_t* offset,
    size_t most,
    char** out_ptr,
    int64_t* out_len
) {
    size_t cap = most < AIC_RT_IO_CHUNK_BYTES ? most : AIC_RT_IO_CHUNK_BYTES;
    size_t len = 0;
    char* bytes = (char*)malloc(cap + 1);
    int err = 0;
    while (len < most) {
        if (len == cap) {
            cap = cap > most / 2 ? most : cap * 2;
            bytes = (char*)realloc(bytes, cap + 1);
        }
        size_t room = cap - len;
        size_t count = 0;
        int64_t at = offset == NULL ? 0 : *offset + (int64_t)len;
        err = aic_rt_fs_read_part(slot, offset == NULL ? NULL : &at, bytes + len, room, &count);
        len += count;
        if (err != 0 || count < room) {
            break;
        }
    }
    /* The stream does not give these bytes a second time. The next read has the error. */
    if (err != 0 && (offset != NULL || len == 0)) {
        free(bytes);
        return err;
    }
    bytes[len] = '\0';
    *out_ptr = bytes;
    *out_len = (int64_t)len;
    return 0;
}

int64_t aic_rt_fs_file_read_bytes(
    int64_t handle, int64_t max_bytes, char** out_ptr, int64_t* out_len
) {
    AIC_RT_CLEAR_OUT(out_ptr);
    *out_len = 0;
    if (max_bytes < 0) {
        return 4;
    }
    AicFsFileSlot* slot = NULL;
    int64_t result = aic_rt_fs_file_begin(handle, "file_read_bytes", &slot);
    if (result != 0) {
        return result;
    }
    aic_rt_file_lock(slot->file);
    int err = aic_rt_fs_before_read(slot);
    if (err == 0) {
        err = aic_rt_fs_read_most(slot, NULL, (size_t)max_bytes, out_ptr, out_len);
    }
    aic_rt_file_unlock(slot->file);
    return aic_rt_fs_file_end(slot, err);
}

int64_t aic_rt_fs_file_read_at(
    int64_t handle, int64_t offset, int64_t max_bytes, char** out_ptr, int64_t* out_len
) {
    AIC_RT_CLEAR_OUT(out_ptr);
    *out_len = 0;
    if (offset < 0 || max_bytes < 0 || offset > INT64_MAX - max_bytes) {
        return 4;
    }
    AicFsFileSlot* slot = NULL;
    int64_t result = aic_rt_fs_file_begin(handle, "file_read_at", &slot);
    if (result != 0) {
        return result;
    }
    int err = 0;
    /* Without a buffer, no text waits, and the readers do not wait for each other. */
    if (atomic_load_explicit(&slot->buffer, memory_order_acquire) != NULL) {
        aic_rt_file_lock(slot->file);
        err = aic_rt_fs_file_send(slot);
        aic_rt_file_unlock(slot->file);
    }
    if (err == 0) {
        err = aic_rt_fs_read_most(slot, &offset, (size_t)max_bytes, out_ptr, out_len);
    }
    return aic_rt_fs_file_end(slot, err);
}

#ifndef _WIN32
/* After a change that did not go through the buffer. The next text goes to the end of the file,
 * and the next read looks at the file again. */
static void aic_rt_fs_after_change(AicFsFileSlot* slot, int flags) {
    slot->is_stale = 1;
    if ((flags & O_ACCMODE) == O_WRONLY) {
        (void)lseek(fileno(slot->file), 0, SEEK_END);
    }
}

static int aic_rt_fs_write_at(AicFsFileSlot* slot, const char* bytes, size_t len, int64_t offset) {
    int fd = fileno(slot->file);
    int flags = fcntl(fd, F_GETFL);
    /* Linux writes to the end of such a file, whatever the position is. */
    if (flags < 0 || (flags & O_APPEND) != 0) {
        return flags < 0 ? errno : EINVAL;
    }
    int err = aic_rt_fs_file_send(slot);
    size_t done = 0;
    while (err == 0 && done < len) {
        size_t rest = len - done;
        size_t count = rest < AIC_RT_FS_CALL_BYTES ? rest : AIC_RT_FS_CALL_BYTES;
        ssize_t written = pwrite(fd, bytes + done, count, (off_t)(offset + (int64_t)done));
        if (written > 0) {
            done += (size_t)written;
        } else if (written == 0 || errno != EINTR) {
            err = written == 0 ? EIO : errno;
        }
    }
    if (done > 0) {
        aic_rt_fs_after_change(slot, flags);
    }
    return err;
}
#endif

int64_t aic_rt_fs_file_write_at(
    int64_t handle,
    int64_t offset,
    const char* content_ptr,
    int64_t content_len,
    int64_t content_cap
) {
    (void)content_cap;
    if (offset < 0 || content_len < 0 || offset > INT64_MAX - content_len ||
        (content_len > 0 && content_ptr == NULL)) {
        return 4;
    }
    AicFsFileSlot* slot = NULL;
    int64_t result = aic_rt_fs_file_begin(handle, "file_write_at", &slot);
    if (result != 0) {
        return result;
    }
#ifdef _WIN32
    int err = ENOSYS;
#else
    aic_rt_file_lock(slot->file);
    int err = aic_rt_fs_write_at(slot, content_ptr, (size_t)content_len, offset);
    aic_rt_file_unlock(slot->file);
#endif
    return aic_rt_fs_file_end(slot, err);
}

int64_t aic_rt_fs_file_length(int64_t handle, int64_t* out_length) {
    *out_length = 0;
    AicFsFileSlot* slot = NULL;
    int64_t result = aic_rt_fs_file_begin(handle, "file_length", &slot);
    if (result != 0) {
        return result;
    }
#ifdef _WIN32
    int err = ENOSYS;
#else
    aic_rt_file_lock(slot->file);
    int err = aic_rt_fs_file_send(slot);
    struct stat info;
    if (err == 0 && fstat(fileno(slot->file), &info) != 0) {
        err = errno;
    }
    if (err == 0 && !S_ISREG(info.st_mode)) {
        err = EINVAL;
    }
    if (err == 0) {
        *out_length = (int64_t)info.st_size;
    }
    aic_rt_file_unlock(slot->file);
#endif
    return aic_rt_fs_file_end(slot, err);
}

int64_t aic_rt_fs_file_set_length(int64_t handle, int64_t length) {
    if (length < 0) {
        return 4;
    }
    AicFsFileSlot* slot = NULL;
    int64_t result = aic_rt_fs_file_begin(handle, "file_set_length", &slot);
    if (result != 0) {
        return result;
    }
#ifdef _WIN32
    int err = ENOSYS;
#else
    aic_rt_file_lock(slot->file);
    int err = aic_rt_fs_file_send(slot);
    while (err == 0 && ftruncate(fileno(slot->file), (off_t)length) != 0) {
        err = errno == EINTR ? 0 : errno;
    }
    if (err == 0) {
        aic_rt_fs_after_change(slot, fcntl(fileno(slot->file), F_GETFL));
    }
    aic_rt_file_unlock(slot->file);
#endif
    return aic_rt_fs_file_end(slot, err);
}

/* Takes the lock of an open file or directory. It belongs to the open file and not to the
 * process, so a second handle of the same program does not get it either. `*out_locked` is 0
 * when another handle has it and `wait` is 0. */
int64_t aic_rt_fs_file_lock(int64_t handle, int64_t wait, int64_t* out_locked) {
    *out_locked = 0;
    AicFsFileSlot* slot = NULL;
    int64_t result = aic_rt_fs_file_begin(handle, "file_lock", &slot);
    if (result != 0) {
        return result;
    }
#ifdef _WIN32
    (void)wait;
    int err = ENOSYS;
#else
    int err = 0;
    while (flock(fileno(slot->file), LOCK_EX | (wait != 0 ? 0 : LOCK_NB)) != 0) {
        err = errno;
        if (err != EINTR) {
            break;
        }
        err = 0;
    }
    if (err == 0) {
        *out_locked = 1;
        /* The owner before this one can have changed the file. */
        aic_rt_file_lock(slot->file);
        slot->is_stale = 1;
        aic_rt_file_unlock(slot->file);
    } else if (err == EWOULDBLOCK) {
        err = 0;
    }
#endif
    return aic_rt_fs_file_end(slot, err);
}

/* The texts that wait go to the system first, because the next owner of the lock reads them. */
int64_t aic_rt_fs_file_unlock(int64_t handle) {
    AicFsFileSlot* slot = NULL;
    int64_t result = aic_rt_fs_file_begin(handle, "file_unlock", &slot);
    if (result != 0) {
        return result;
    }
#ifdef _WIN32
    int err = ENOSYS;
#else
    aic_rt_file_lock(slot->file);
    int err = aic_rt_fs_file_send(slot);
    aic_rt_file_unlock(slot->file);
    if (err == 0 && flock(fileno(slot->file), LOCK_UN) != 0) {
        err = errno;
    }
#endif
    return aic_rt_fs_file_end(slot, err);
}

/*
 * Forcing data to disk.
 *
 * A system reports only once that it lost data. After an error of `fsync`, Linux takes the
 * pages for written, and the next call says that all is well. So the runtime remembers the
 * first error, and each later call for the same file returns it again: for a file in its
 * slot, and for a directory in a list, because each call opens the directory anew.
 *
 * The lock keeps a second thread from asking the system after the error and before the
 * runtime has remembered it. Several files share one lock, which costs time and nothing else.
 */
#define AIC_RT_FS_SYNC_LOCKS 8
static pthread_mutex_t aic_rt_fs_sync_locks[AIC_RT_FS_SYNC_LOCKS] = {
    PTHREAD_MUTEX_INITIALIZER, PTHREAD_MUTEX_INITIALIZER, PTHREAD_MUTEX_INITIALIZER,
    PTHREAD_MUTEX_INITIALIZER, PTHREAD_MUTEX_INITIALIZER, PTHREAD_MUTEX_INITIALIZER,
    PTHREAD_MUTEX_INITIALIZER, PTHREAD_MUTEX_INITIALIZER,
};

#ifdef _WIN32
static int aic_rt_fs_force(AicFsFileSlot* slot) {
    return fflush(slot->file) == 0 && _commit(_fileno(slot->file)) == 0 ? 0 : errno;
}
#else
/* These errors say that the file or its file system knows no such call. No data is lost. */
static int aic_rt_fs_cannot_force(int err) {
    return err == EINVAL || err == ENOTSUP || err == EOPNOTSUPP || err == ENOTTY ||
        err == ENOSYS || err == EROFS;
}

/* Waits until the drive has all that the system knows of this file or directory. Returns 0
 * or the `errno`. */
static int aic_rt_fs_force_fd(int fd) {
#ifdef F_FULLFSYNC
    /* `fsync` of macOS leaves data in the memory of the drive. */
    int full;
    do {
        full = fcntl(fd, F_FULLFSYNC);
    } while (full == -1 && errno == EINTR);
    if (full != -1) {
        return 0;
    }
    if (!aic_rt_fs_cannot_force(errno)) {
        return errno;
    }
#endif
    int result;
    do {
        result = fsync(fd);
    } while (result != 0 && errno == EINTR);
    return result == 0 ? 0 : errno;
}

static int aic_rt_fs_force(AicFsFileSlot* slot) {
    return aic_rt_fs_force_fd(fileno(slot->file));
}
#endif

/* Writes the texts that wait, and waits until the drive has them. The lock of the file is
 * free during the long wait, so other threads can write. */
int64_t aic_rt_fs_file_sync(int64_t handle) {
    int64_t refused = aic_rt_fs_file_refused(handle, "file_sync");
    if (refused != 0) {
        return refused;
    }
    AicFsFileSlot* slot = aic_rt_fs_file_enter(handle);
    if (slot == NULL) {
        return 4;
    }
    pthread_mutex_t* lock = &aic_rt_fs_sync_locks[slot->header.index % AIC_RT_FS_SYNC_LOCKS];
    (void)pthread_mutex_lock(lock);
    int err = slot->lost;
    if (err == 0) {
        aic_rt_file_lock(slot->file);
        err = aic_rt_fs_file_send(slot);
        aic_rt_file_unlock(slot->file);
        if (err == 0) {
            err = aic_rt_fs_force(slot);
#ifndef _WIN32
            slot->lost = aic_rt_fs_cannot_force(err) ? 0 : err;
#else
            slot->lost = err;
#endif
        }
    }
    (void)pthread_mutex_unlock(lock);
    (void)aic_rt_fs_file_leave(slot);
    return err == 0 ? 0 : aic_rt_fs_map_errno(err);
}

#ifndef _WIN32
/* A directory whose names could be lost. */
typedef struct AicFsLostDir {
    struct AicFsLostDir* next;
    dev_t device;
    ino_t number;
    int err;
} AicFsLostDir;

static _Atomic(AicFsLostDir*) aic_rt_fs_lost_dirs;

/* Forces the names in the open directory to disk and closes it. Returns 0 or the `errno`. */
static int aic_rt_fs_sync_dir_fd(int fd) {
    struct stat info;
    if (fstat(fd, &info) != 0) {
        int err = errno;
        close(fd);
        return err;
    }
    pthread_mutex_t* lock =
        &aic_rt_fs_sync_locks[(uint64_t)info.st_ino % AIC_RT_FS_SYNC_LOCKS];
    (void)pthread_mutex_lock(lock);
    int err = 0;
    const AicFsLostDir* known =
        atomic_load_explicit(&aic_rt_fs_lost_dirs, memory_order_acquire);
    for (; known != NULL && err == 0; known = known->next) {
        if (known->device == info.st_dev && known->number == info.st_ino) {
            err = known->err;
        }
    }
    if (err == 0) {
        err = aic_rt_fs_force_fd(fd);
        if (err != 0 && !aic_rt_fs_cannot_force(err)) {
            AicFsLostDir* lost = (AicFsLostDir*)aic_rt_sys_malloc(sizeof(AicFsLostDir));
            *lost = (AicFsLostDir){NULL, info.st_dev, info.st_ino, err};
            lost->next = atomic_load_explicit(&aic_rt_fs_lost_dirs, memory_order_relaxed);
            while (!atomic_compare_exchange_weak_explicit(
                &aic_rt_fs_lost_dirs,
                &lost->next,
                lost,
                memory_order_release,
                memory_order_relaxed
            )) {
            }
        }
    }
    (void)pthread_mutex_unlock(lock);
    close(fd);
    return err;
}
#endif

int64_t aic_rt_fs_sync_dir(const char* path_ptr, int64_t path_len, int64_t path_cap) {
    (void)path_cap;
    AIC_RT_SANDBOX_BLOCK_FS("sync_dir", 2);
    char* path = aic_rt_fs_copy_name(path_ptr, path_len);
    if (path == NULL) {
        return 4;
    }
    if (aic_rt_fs_invalid_input_path(path)) {
        free(path);
        return 4;
    }
#ifdef _WIN32
    /* Windows has no such call for a directory. */
    free(path);
    return 5;
#else
    int fd = open(path, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    int err = fd < 0 ? errno : 0;
    free(path);
    if (fd >= 0) {
        err = aic_rt_fs_sync_dir_fd(fd);
    }
    return err == 0 ? 0 : aic_rt_fs_map_errno(err);
#endif
}

/* File writes and flushes use the same FsError mapping as map_fs_err_to_io_code. */
static int64_t aic_rt_io_file_result(int64_t err) {
    if (err == 0 || err == 1) {
        return err;
    }
    return err == 4 ? 2 : 3;
}

/* A null pointer requests the final flush. Hold the lock through the check
 * and clear of the stream's error flag so another writer cannot consume it. */
static int64_t aic_rt_io_send_standard(int64_t output, const char* bytes, size_t len) {
    if (aic_rt_mock_no_real_io()) {
        return 0;
    }
    FILE* stream = output == -1 ? stdout : stderr;
    aic_rt_file_lock(stream);
    int failed = bytes == NULL ? fflush(stream) != 0 : fwrite(bytes, 1, len, stream) != len;
    if (failed || ferror(stream)) {
        failed = 1;
        clearerr(stream);
    }
    aic_rt_file_unlock(stream);
    return failed ? 3 : 0;
}

/* Unlike print_str, a stream write can report failure. The bytes are borrowed. */
int64_t aic_rt_io_write_standard(int64_t output, const char* bytes, int64_t len) {
    if (len < 0 || (len > 0 && bytes == NULL)) {
        return 2;
    }
    if (len == 0) {
        return 0;
    }
    if (output == -1) {
        aic_rt_mock_write_stdout(bytes, (size_t)len);
    } else {
        aic_rt_mock_write_stderr(bytes, (size_t)len);
    }
    return aic_rt_io_send_standard(output, bytes, (size_t)len);
}

/* Copy one chunk, so a task can still be cancelled between reads. Before any write the
 * reader lock and the file slot are released. The scratch buffer never escapes the call.
 * A count of zero is EOF and means the final flush succeeded. The TCP reader signals
 * EOF explicitly with -2 so its writer gets the same checked flush. */
int64_t aic_rt_io_copy_chunk(int64_t file, int64_t output, int64_t* out_count) {
    char bytes[AIC_RT_IO_CHUNK_BYTES];
    *out_count = 0;
    int64_t len = 0;
    int64_t result = file == -2 ? 1 : aic_rt_io_read_into(file, bytes, &len);
    if (result == 1) {
        if (output >= 0) {
            return aic_rt_io_file_result(aic_rt_fs_file_flush(output));
        }
        return aic_rt_io_send_standard(output, NULL, 0);
    }
    if (result == 0) {
        result = output >= 0
            ? aic_rt_io_file_result(aic_rt_fs_file_write_str(output, bytes, len, len))
            : aic_rt_io_write_standard(output, bytes, len);
        if (result == 0) {
            *out_count = len;
        }
    }
    return result;
}

int64_t aic_rt_fs_file_close(int64_t handle) {
    int64_t refused = aic_rt_fs_file_refused(handle, "file_close");
    if (refused != 0) {
        return refused;
    }
    /* While the handle is open, the end of the program waits for this. What the system refuses
     * stays in the slot, and the last thread that leaves it tries again and has the error. */
    (void)aic_rt_fs_file_send_open(handle);
    AicFsFileSlot* slot = (AicFsFileSlot*)aic_rt_slot_close(&aic_rt_fs_files, handle);
    if (slot == NULL) {
        return 4;
    }
    int err = aic_rt_fs_file_leave(slot);
    return err == 0 ? 0 : aic_rt_fs_map_errno(err);
}

int64_t aic_rt_fs_mkdir(const char* path_ptr, int64_t path_len, int64_t path_cap) {
    (void)path_cap;
    AIC_RT_SANDBOX_BLOCK_FS("mkdir", 2);
    char* path = aic_rt_fs_copy_name(path_ptr, path_len);
    if (path == NULL) {
        return 4;
    }
    if (aic_rt_fs_invalid_input_path(path)) {
        free(path);
        return 4;
    }
#ifdef _WIN32
    int rc = _mkdir(path);
#else
    int rc = mkdir(path, 0777);
#endif
    int err = errno;
    free(path);
    if (rc != 0) {
        return aic_rt_fs_map_errno(err);
    }
    return 0;
}

int64_t aic_rt_fs_mkdir_all(const char* path_ptr, int64_t path_len, int64_t path_cap) {
    (void)path_cap;
    AIC_RT_SANDBOX_BLOCK_FS("mkdir_all", 2);
    char* path = aic_rt_fs_copy_name(path_ptr, path_len);
    if (path == NULL) {
        return 4;
    }
    if (aic_rt_fs_invalid_input_path(path)) {
        free(path);
        return 4;
    }

    size_t n = strlen(path);
    while (n > 1 && aic_rt_fs_is_sep(path[n - 1])) {
        path[n - 1] = '\0';
        n -= 1;
    }

    size_t start = 0;
#ifdef _WIN32
    if (n >= 2 && aic_rt_fs_is_drive_letter(path[0]) && path[1] == ':') {
        start = 2;
    }
    if (n > start && aic_rt_fs_is_sep(path[start])) {
        start += 1;
    }
#else
    if (path[0] == '/') {
        start = 1;
    }
#endif
    if (n <= start) {
        free(path);
        return 0;
    }

    for (size_t i = start; i <= n; ++i) {
        if (i != n && !aic_rt_fs_is_sep(path[i])) {
            continue;
        }
        char saved = path[i];
        path[i] = '\0';
        if (path[0] != '\0') {
            int64_t rc = aic_rt_fs_mkdir_allow_existing(path);
            if (rc != 0) {
                free(path);
                return rc;
            }
        }
        path[i] = saved;
    }
    free(path);
    return 0;
}

int64_t aic_rt_fs_rmdir(const char* path_ptr, int64_t path_len, int64_t path_cap) {
    (void)path_cap;
    AIC_RT_SANDBOX_BLOCK_FS("rmdir", 2);
    char* path = aic_rt_fs_copy_name(path_ptr, path_len);
    if (path == NULL) {
        return 4;
    }
    if (aic_rt_fs_invalid_input_path(path)) {
        free(path);
        return 4;
    }
#ifdef _WIN32
    int rc = _rmdir(path);
#else
    int rc = rmdir(path);
#endif
    int err = errno;
    free(path);
    if (rc != 0) {
        return aic_rt_fs_map_errno(err);
    }
    return 0;
}

#ifndef _WIN32
/* The names in the open directory `dir`, which is closed then. */
static int64_t aic_rt_fs_list_entries(DIR* dir, char** out_ptr, int64_t* out_count) {
    AicString* items = NULL;
    size_t len = 0;
    size_t cap = 0;
    int64_t result = 0;
    while (result == 0) {
        errno = 0;
        struct dirent* entry = readdir(dir);
        if (entry == NULL) {
            result = errno == 0 ? 0 : aic_rt_fs_map_errno(errno);
            break;
        }
        const char* name = entry->d_name;
        if (strcmp(name, ".") != 0 && strcmp(name, "..") != 0) {
            result = aic_rt_fs_push_string_item(&items, &len, &cap, name);
        }
    }
    if (closedir(dir) != 0 && result == 0) {
        result = aic_rt_fs_map_errno(errno);
    }
    if (result != 0) {
        aic_rt_fs_free_string_items(items, len);
        return result;
    }
    aic_rt_fs_write_string_items(out_ptr, out_count, items, len);
    return 0;
}
#endif

int64_t aic_rt_fs_list_dir(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    char** out_ptr,
    int64_t* out_count
) {
    (void)path_cap;
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_FS("list_dir", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_count != NULL) {
        *out_count = 0;
    }
    char* path = aic_rt_fs_copy_name(path_ptr, path_len);
    if (path == NULL) {
        return 4;
    }
    if (aic_rt_fs_invalid_input_path(path)) {
        free(path);
        return 4;
    }

#ifdef _WIN32
    AicString* items = NULL;
    size_t len = 0;
    size_t cap = 0;
    size_t path_n = strlen(path);
    const char* suffix =
        (path_n > 0 && aic_rt_fs_is_sep(path[path_n - 1])) ? "*" : "\\*";
    size_t pattern_len = path_n + strlen(suffix) + 1;
    char* pattern = (char*)malloc(pattern_len);
    snprintf(pattern, pattern_len, "%s%s", path, suffix);

    WIN32_FIND_DATAA entry;
    HANDLE find = FindFirstFileA(pattern, &entry);
    free(pattern);
    if (find == INVALID_HANDLE_VALUE) {
        DWORD err = GetLastError();
        free(path);
        return aic_rt_fs_map_win_error(err);
    }
    do {
        const char* name = entry.cFileName;
        if (strcmp(name, ".") == 0 || strcmp(name, "..") == 0) {
            continue;
        }
        int64_t push_err = aic_rt_fs_push_string_item(&items, &len, &cap, name);
        if (push_err != 0) {
            FindClose(find);
            free(path);
            aic_rt_fs_free_string_items(items, len);
            return push_err;
        }
    } while (FindNextFileA(find, &entry) != 0);
    FindClose(find);
    free(path);
    aic_rt_fs_write_string_items(out_ptr, out_count, items, len);
    return 0;
#else
    DIR* dir = opendir(path);
    if (dir == NULL) {
        int err = errno;
        free(path);
        return aic_rt_fs_map_errno(err);
    }
    free(path);
    return aic_rt_fs_list_entries(dir, out_ptr, out_count);
#endif
}

/* Whether `path` is a directory and no link to one. */
static int aic_rt_fs_is_real_dir(const char* path) {
#ifdef _WIN32
    DWORD attributes = GetFileAttributesA(path);
    return attributes != INVALID_FILE_ATTRIBUTES &&
           (attributes & FILE_ATTRIBUTE_DIRECTORY) != 0 &&
           (attributes & FILE_ATTRIBUTE_REPARSE_POINT) == 0;
#else
    struct stat info;
    return lstat(path, &info) == 0 && S_ISDIR(info.st_mode);
#endif
}

/* `parent`, a `/` when it does not end with a separator, and `name`. */
static char* aic_rt_fs_join_path(const char* parent, const char* name) {
    size_t parent_len = strlen(parent);
    const char* separator =
        parent_len > 0 && aic_rt_fs_is_sep(parent[parent_len - 1]) ? "" : "/";
    size_t size = parent_len + strlen(separator) + strlen(name) + 1;
    char* path = (char*)malloc(size);
    snprintf(path, size, "%s%s%s", parent, separator, name);
    return path;
}

/* The names of all that is below a directory, relative to it. The list is also the list of
 * directories that the walk has still to read, so it needs no recursion and has one directory
 * open at a time. */
int64_t aic_rt_fs_walk_dir(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    char** out_ptr,
    int64_t* out_count
) {
    AIC_RT_CLEAR_OUT(out_ptr);
    if (out_count != NULL) {
        *out_count = 0;
    }
    AIC_RT_SANDBOX_BLOCK_FS("walk_dir", 2);
    char* found = NULL;
    int64_t found_count = 0;
    int64_t result = aic_rt_fs_list_dir(path_ptr, path_len, path_cap, &found, &found_count);
    if (result != 0) {
        return result;
    }
    char* root = aic_rt_fs_copy_name(path_ptr, path_len);
    AicString* items = (AicString*)found;
    size_t len = (size_t)found_count;
    size_t cap = len;
    for (size_t i = 0; i < len && result == 0; ++i) {
        char* path = aic_rt_fs_join_path(root, items[i].ptr);
        if (aic_rt_fs_is_real_dir(path)) {
            found = NULL;
            found_count = 0;
            result = aic_rt_fs_list_dir(path, (int64_t)strlen(path), 0, &found, &found_count);
            AicString* below = (AicString*)found;
            for (int64_t k = 0; k < found_count && result == 0; ++k) {
                char* name = aic_rt_fs_join_path(items[i].ptr, below[k].ptr);
                result = aic_rt_fs_push_string_item(&items, &len, &cap, name);
                free(name);
            }
            aic_rt_fs_free_string_items(below, (size_t)found_count);
            if (result == 1) {
                /* Somebody deleted the directory in the meantime. */
                result = 0;
            }
        }
        free(path);
    }
    free(root);
    if (result != 0) {
        aic_rt_fs_free_string_items(items, len);
        return result;
    }
    aic_rt_fs_write_string_items(out_ptr, out_count, items, len);
    return 0;
}

int64_t aic_rt_fs_create_symlink(
    const char* target_ptr,
    int64_t target_len,
    int64_t target_cap,
    const char* link_ptr,
    int64_t link_len,
    int64_t link_cap
) {
    (void)target_cap;
    (void)link_cap;
    AIC_RT_SANDBOX_BLOCK_FS("create_symlink", 2);
    char* target = aic_rt_fs_copy_name(target_ptr, target_len);
    char* link_path = aic_rt_fs_copy_name(link_ptr, link_len);
    if (target == NULL || link_path == NULL) {
        free(target);
        free(link_path);
        return 4;
    }
    if (aic_rt_fs_invalid_input_path(target) || aic_rt_fs_invalid_input_path(link_path)) {
        free(target);
        free(link_path);
        return 4;
    }
#ifdef _WIN32
    DWORD flags = 0;
    DWORD attrs = GetFileAttributesA(target);
    if (attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0) {
        flags |= SYMBOLIC_LINK_FLAG_DIRECTORY;
    }
#ifdef SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE
    flags |= SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE;
#endif
    if (CreateSymbolicLinkA(link_path, target, flags) == 0) {
        DWORD err = GetLastError();
        free(target);
        free(link_path);
        return aic_rt_fs_map_win_error(err);
    }
#else
    if (symlink(target, link_path) != 0) {
        int err = errno;
        free(target);
        free(link_path);
        return aic_rt_fs_map_errno(err);
    }
#endif
    free(target);
    free(link_path);
    return 0;
}

int64_t aic_rt_fs_read_symlink(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)path_cap;
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_FS("read_symlink", 2);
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
#ifdef _WIN32
    free(path);
    return 5;
#else
    size_t cap = 256;
    char* out = NULL;
    while (1) {
        if (cap > SIZE_MAX - 1) {
            free(path);
            free(out);
            return 5;
        }
        char* grown = (char*)realloc(out, cap + 1);
        out = grown;
        ssize_t n = readlink(path, out, cap);
        if (n < 0) {
            int err = errno;
            free(path);
            free(out);
            return aic_rt_fs_map_errno(err);
        }
        if ((size_t)n < cap) {
            out[n] = '\0';
            free(path);
            if (out_ptr != NULL) {
                *out_ptr = out;
            } else {
                free(out);
            }
            if (out_len != NULL) {
                *out_len = (int64_t)n;
            }
            return 0;
        }
        if (cap > SIZE_MAX / 2) {
            free(path);
            free(out);
            return 5;
        }
        cap *= 2;
    }
#endif
}

int64_t aic_rt_fs_set_readonly(const char* path_ptr, int64_t path_len, int64_t path_cap, int64_t readonly) {
    (void)path_cap;
    AIC_RT_SANDBOX_BLOCK_FS("set_readonly", 2);
    char* path = aic_rt_fs_copy_name(path_ptr, path_len);
    if (path == NULL) {
        return 4;
    }
    if (aic_rt_fs_invalid_input_path(path)) {
        free(path);
        return 4;
    }
#ifdef _WIN32
    int mode = readonly != 0 ? _S_IREAD : (_S_IREAD | _S_IWRITE);
    int rc = _chmod(path, mode);
#else
    struct stat info;
    if (stat(path, &info) != 0) {
        int err = errno;
        free(path);
        return aic_rt_fs_map_errno(err);
    }
    mode_t next_mode = info.st_mode;
    if (readonly != 0) {
        next_mode &= ~(S_IWUSR | S_IWGRP | S_IWOTH);
    } else {
        next_mode |= S_IWUSR;
    }
    int rc = chmod(path, next_mode);
#endif
    int err = errno;
    free(path);
    if (rc != 0) {
        return aic_rt_fs_map_errno(err);
    }
    return 0;
}

void aic_rt_env_set_args(int argc, char** argv) {
    if (argc < 0) {
        argc = 0;
    }
    aic_rt_argc = argc;
    aic_rt_argv = argv;
    (void)aic_rt_sandbox();
#ifdef _WIN32
    // Keep program output byte-identical across platforms: without this the CRT
    // translates "\n" to "\r\n" on stdout/stderr.
    (void)_setmode(_fileno(stdout), _O_BINARY);
    (void)_setmode(_fileno(stderr), _O_BINARY);
#endif
#ifdef AIC_RT_CHECK_LEAKS
    aic_rt_leak_register_atexit();
#endif
}

/* The program calls this first. */
void aic_rt_stack_ensure_min(int64_t min_bytes) {
    aic_rt_stack_overflow_watch();
#if defined(_WIN32)
    (void)min_bytes;
#else
    if (min_bytes <= 0) {
        return;
    }
    struct rlimit limit;
    if (getrlimit(RLIMIT_STACK, &limit) != 0) {
        return;
    }
    rlim_t desired = (rlim_t)min_bytes;
    if (limit.rlim_cur == RLIM_INFINITY || limit.rlim_cur >= desired) {
        return;
    }
    if (limit.rlim_max != RLIM_INFINITY && limit.rlim_max < desired) {
        desired = limit.rlim_max;
    }
    if (desired > limit.rlim_cur) {
        limit.rlim_cur = desired;
        (void)setrlimit(RLIMIT_STACK, &limit);
    }
#endif
}

static char* aic_rt_env_copy_bytes(const char* src, size_t len) {
    char* out = (char*)malloc(len + 1);
    if (len > 0 && src != NULL) {
        memcpy(out, src, len);
    }
    out[len] = '\0';
    return out;
}

static void aic_rt_env_write_string_out(char** out_ptr, int64_t* out_len, char* owned) {
    int64_t len = 0;
    if (owned != NULL) {
        len = (int64_t)strlen(owned);
    }
    if (out_len != NULL) {
        *out_len = len;
    }
    if (out_ptr != NULL) {
        *out_ptr = owned;
    } else {
        free(owned);
    }
}

static void aic_rt_env_free_arg_items(AicString* items, size_t count) {
    if (items == NULL) {
        return;
    }
    for (size_t i = 0; i < count; ++i) {
        free((void*)items[i].ptr);
    }
    free(items);
}

static void aic_rt_env_write_arg_items_out(
    char** out_ptr,
    int64_t* out_count,
    AicString* items,
    size_t count
) {
    if (count > (size_t)INT64_MAX) {
        if (out_count != NULL) {
            *out_count = 0;
        }
        if (out_ptr != NULL) {
            *out_ptr = NULL;
        }
        aic_rt_env_free_arg_items(items, count);
        return;
    }
    if (out_count != NULL) {
        *out_count = (int64_t)count;
    }
    if (out_ptr != NULL) {
        *out_ptr = (char*)items;
    } else {
        aic_rt_env_free_arg_items(items, count);
    }
}

void aic_rt_env_args(char** out_ptr, int64_t* out_count) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_count != NULL) {
        *out_count = 0;
    }
    if (aic_rt_argc <= 0 || aic_rt_argv == NULL) {
        return;
    }
    size_t count = (size_t)aic_rt_argc;
    AicString* items = (AicString*)calloc(count, sizeof(AicString));
    size_t out_index = 0;
    for (size_t i = 0; i < count; ++i) {
        const char* value = aic_rt_argv[i] == NULL ? "" : aic_rt_argv[i];
        size_t len = strlen(value);
        char* owned = aic_rt_env_copy_bytes(value, len);
        items[out_index].ptr = owned;
        items[out_index].len = (int64_t)len;
        items[out_index].cap = (int64_t)len;
        out_index += 1;
    }
    aic_rt_env_write_arg_items_out(out_ptr, out_count, items, out_index);
}

int64_t aic_rt_env_arg_count(void) {
    if (aic_rt_argc < 0) {
        return 0;
    }
    return (int64_t)aic_rt_argc;
}

int64_t aic_rt_env_arg_at(int64_t index, char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (index < 0 || index >= (int64_t)aic_rt_argc || aic_rt_argv == NULL) {
        return 0;
    }
    const char* value = aic_rt_argv[index] == NULL ? "" : aic_rt_argv[index];
    size_t len = strlen(value);
    char* owned = aic_rt_env_copy_bytes(value, len);
    aic_rt_env_write_string_out(out_ptr, out_len, owned);
    return 1;
}

void aic_rt_exit(int64_t code) {
    aic_rt_leak_report_disable();
    exit((int)code);
}

typedef struct {
    const char* key_ptr;
    size_t key_len;
    const char* value_ptr;
    size_t value_len;
} AicEnvPair;

static void aic_rt_env_free_entries(AicEnvEntry* entries, size_t count) {
    if (entries == NULL) {
        return;
    }
    for (size_t i = 0; i < count; ++i) {
        free((void*)entries[i].key.ptr);
        free((void*)entries[i].value.ptr);
    }
    free(entries);
}

static void aic_rt_env_write_entries_out(
    char** out_ptr,
    int64_t* out_count,
    AicEnvEntry* entries,
    size_t count
) {
    if (count > (size_t)INT64_MAX) {
        if (out_count != NULL) {
            *out_count = 0;
        }
        if (out_ptr != NULL) {
            *out_ptr = NULL;
        }
        aic_rt_env_free_entries(entries, count);
        return;
    }
    if (out_count != NULL) {
        *out_count = (int64_t)count;
    }
    if (out_ptr != NULL) {
        *out_ptr = (char*)entries;
    } else {
        aic_rt_env_free_entries(entries, count);
    }
}

static int aic_rt_env_split_pair(const char* entry, AicEnvPair* out_pair) {
    if (entry == NULL || out_pair == NULL) {
        return 0;
    }
    const char* eq = strchr(entry, '=');
    if (eq == NULL || eq == entry) {
        return 0;
    }
    out_pair->key_ptr = entry;
    out_pair->key_len = (size_t)(eq - entry);
    out_pair->value_ptr = eq + 1;
    out_pair->value_len = strlen(eq + 1);
    return 1;
}

#ifndef _WIN32
extern char** environ;

static void aic_rt_env_all_vars_locked(char** out_ptr, int64_t* out_count) {
    if (environ == NULL) {
        return;
    }
    size_t count = 0;
    for (char** cursor = environ; *cursor != NULL; ++cursor) {
        AicEnvPair pair;
        if (aic_rt_env_split_pair(*cursor, &pair)) {
            count += 1;
        }
    }
    AicEnvEntry* entries = count == 0 ? NULL : (AicEnvEntry*)calloc(count, sizeof(AicEnvEntry));
    size_t out_index = 0;
    for (char** cursor = environ; *cursor != NULL; ++cursor) {
        AicEnvPair pair;
        if (!aic_rt_env_split_pair(*cursor, &pair)) {
            continue;
        }
        char* key_owned = aic_rt_env_copy_bytes(pair.key_ptr, pair.key_len);
        char* value_owned = aic_rt_env_copy_bytes(pair.value_ptr, pair.value_len);
        entries[out_index].key.ptr = key_owned;
        entries[out_index].key.len = (int64_t)pair.key_len;
        entries[out_index].key.cap = (int64_t)pair.key_len;
        entries[out_index].value.ptr = value_owned;
        entries[out_index].value.len = (int64_t)pair.value_len;
        entries[out_index].value.cap = (int64_t)pair.value_len;
        out_index += 1;
    }
    aic_rt_env_write_entries_out(out_ptr, out_count, entries, out_index);
}
#endif

void aic_rt_env_all_vars(char** out_ptr, int64_t* out_count) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_count != NULL) {
        *out_count = 0;
    }

#ifdef _WIN32
    LPCH env_block = GetEnvironmentStringsA();
    if (env_block == NULL) {
        return;
    }
    size_t count = 0;
    for (LPCH cursor = env_block; *cursor != '\0'; cursor += strlen(cursor) + 1) {
        AicEnvPair pair;
        if (aic_rt_env_split_pair(cursor, &pair)) {
            count += 1;
        }
    }
    AicEnvEntry* entries = count == 0 ? NULL : (AicEnvEntry*)calloc(count, sizeof(AicEnvEntry));
    size_t out_index = 0;
    for (LPCH cursor = env_block; *cursor != '\0'; cursor += strlen(cursor) + 1) {
        AicEnvPair pair;
        if (!aic_rt_env_split_pair(cursor, &pair)) {
            continue;
        }
        char* key_owned = aic_rt_env_copy_bytes(pair.key_ptr, pair.key_len);
        char* value_owned = aic_rt_env_copy_bytes(pair.value_ptr, pair.value_len);
        entries[out_index].key.ptr = key_owned;
        entries[out_index].key.len = (int64_t)pair.key_len;
        entries[out_index].key.cap = (int64_t)pair.key_len;
        entries[out_index].value.ptr = value_owned;
        entries[out_index].value.len = (int64_t)pair.value_len;
        entries[out_index].value.cap = (int64_t)pair.value_len;
        out_index += 1;
    }
    FreeEnvironmentStringsA(env_block);
    aic_rt_env_write_entries_out(out_ptr, out_count, entries, out_index);
#else
    (void)pthread_mutex_lock(&aic_rt_env_lock);
    aic_rt_env_all_vars_locked(out_ptr, out_count);
    (void)pthread_mutex_unlock(&aic_rt_env_lock);
#endif
}

/* Returns 1 when the variable is not set or empty. */
static int64_t aic_rt_env_copy_out(const char* name, char** out_ptr, int64_t* out_len) {
    char* value = aic_rt_env_copy(name);
    if (value == NULL || value[0] == '\0') {
        aic_rt_sys_free(value);
        return 1;
    }
    char* owned = aic_rt_env_copy_bytes(value, strlen(value));
    aic_rt_sys_free(value);
    aic_rt_env_write_string_out(out_ptr, out_len, owned);
    return 0;
}

int64_t aic_rt_env_home_dir(char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
#ifdef _WIN32
    int64_t from_profile = aic_rt_env_copy_out("USERPROFILE", out_ptr, out_len);
    if (from_profile != 1) {
        return from_profile;
    }
    char* drive = aic_rt_env_copy("HOMEDRIVE");
    char* path = aic_rt_env_copy("HOMEPATH");
    if (drive == NULL || drive[0] == '\0' || path == NULL || path[0] == '\0') {
        aic_rt_sys_free(drive);
        aic_rt_sys_free(path);
        return 1;
    }
    size_t drive_len = strlen(drive);
    size_t path_len = strlen(path);
    char* owned = (char*)malloc(drive_len + path_len + 1);
    memcpy(owned, drive, drive_len);
    memcpy(owned + drive_len, path, path_len);
    owned[drive_len + path_len] = '\0';
    aic_rt_sys_free(drive);
    aic_rt_sys_free(path);
    aic_rt_env_write_string_out(out_ptr, out_len, owned);
    return 0;
#else
    return aic_rt_env_copy_out("HOME", out_ptr, out_len);
#endif
}

int64_t aic_rt_env_temp_dir(char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
#ifdef _WIN32
    char buffer[MAX_PATH + 1];
    DWORD n = GetTempPathA(MAX_PATH, buffer);
    if (n == 0 || n > MAX_PATH) {
        return 4;
    }
    char* owned = aic_rt_env_copy_bytes(buffer, strlen(buffer));
    aic_rt_env_write_string_out(out_ptr, out_len, owned);
    return 0;
#else
    char* tmp = aic_rt_env_copy_or("TMPDIR", "/tmp");
    char* owned = aic_rt_env_copy_bytes(tmp, strlen(tmp));
    aic_rt_sys_free(tmp);
    aic_rt_env_write_string_out(out_ptr, out_len, owned);
    return 0;
#endif
}

void aic_rt_env_os_name(char** out_ptr, int64_t* out_len) {
#ifdef _WIN32
    const char* value = "windows";
#elif defined(__APPLE__) && defined(__MACH__)
    const char* value = "macos";
#elif defined(__linux__)
    const char* value = "linux";
#else
    const char* value = "unknown";
#endif
    char* owned = aic_rt_env_copy_bytes(value, strlen(value));
    aic_rt_env_write_string_out(out_ptr, out_len, owned);
}

void aic_rt_env_arch(char** out_ptr, int64_t* out_len) {
#if defined(__x86_64__) || defined(_M_X64)
    const char* value = "x86_64";
#elif defined(__aarch64__) || defined(_M_ARM64)
    const char* value = "aarch64";
#elif defined(__i386__) || defined(_M_IX86)
    const char* value = "x86";
#elif defined(__arm__) || defined(_M_ARM)
    const char* value = "arm";
#elif defined(__riscv) && __riscv_xlen == 64
    const char* value = "riscv64";
#else
    const char* value = "unknown";
#endif
    char* owned = aic_rt_env_copy_bytes(value, strlen(value));
    aic_rt_env_write_string_out(out_ptr, out_len, owned);
}

static int64_t aic_rt_env_map_errno(int err) {
    switch (err) {
        case ENOENT:
            return 1;  // NotFound
        case EACCES:
        case EPERM:
            return 2;  // PermissionDenied
        case EINVAL:
        #ifdef ENAMETOOLONG
        case ENAMETOOLONG:
        #endif
            return 3;  // InvalidInput
        default:
            return 4;  // Io
    }
}

static int aic_rt_env_invalid_name(const char* key) {
    if (key == NULL || key[0] == '\0') {
        return 1;
    }
    for (const char* p = key; *p != '\0'; ++p) {
        if (*p == '=') {
            return 1;
        }
    }
    return 0;
}

int64_t aic_rt_env_get(
    const char* key_ptr,
    int64_t key_len,
    int64_t key_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)key_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }

    char* key = aic_rt_fs_copy_name(key_ptr, key_len);
    if (aic_rt_env_invalid_name(key)) {
        free(key);
        return 3;
    }
    char* value = aic_rt_env_copy(key);
    free(key);
    if (value == NULL) {
        return 1;
    }
    size_t n = strlen(value);
    char* owned = aic_rt_env_copy_bytes(value, n);
    aic_rt_sys_free(value);
    if (out_ptr != NULL) {
        *out_ptr = owned;
    } else {
        free(owned);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)n;
    }
    return 0;
}

int64_t aic_rt_env_set(
    const char* key_ptr,
    int64_t key_len,
    int64_t key_cap,
    const char* value_ptr,
    int64_t value_len,
    int64_t value_cap
) {
    (void)key_cap;
    (void)value_cap;
    if (value_len < 0 || (value_len > 0 && value_ptr == NULL)) {
        return 3;
    }
    char* key = aic_rt_fs_copy_name(key_ptr, key_len);
    char* value = aic_rt_fs_copy_name(value_ptr, value_len);
    if (aic_rt_env_invalid_name(key) || value == NULL) {
        free(key);
        free(value);
        return 3;
    }
    if (aic_rt_sandbox_keeps(key, strlen(key))) {
        free(key);
        free(value);
        return aic_rt_sandbox_violation("env", "set", 2);
    }
    (void)pthread_mutex_lock(&aic_rt_env_lock);
#ifdef _WIN32
    int failed = _putenv_s(key, value) != 0;
#else
    int failed = setenv(key, value, 1) != 0;
#endif
    int err = errno;
    (void)pthread_mutex_unlock(&aic_rt_env_lock);
    free(key);
    free(value);
    return failed ? aic_rt_env_map_errno(err) : 0;
}

int64_t aic_rt_env_remove(const char* key_ptr, int64_t key_len, int64_t key_cap) {
    (void)key_cap;
    char* key = aic_rt_fs_copy_name(key_ptr, key_len);
    if (aic_rt_env_invalid_name(key)) {
        free(key);
        return 3;
    }
    if (aic_rt_sandbox_keeps(key, strlen(key))) {
        free(key);
        return aic_rt_sandbox_violation("env", "remove", 2);
    }
    (void)pthread_mutex_lock(&aic_rt_env_lock);
#ifdef _WIN32
    int failed = _putenv_s(key, "") != 0;
#else
    int failed = unsetenv(key) != 0;
#endif
    int err = errno;
    (void)pthread_mutex_unlock(&aic_rt_env_lock);
    free(key);
    return failed ? aic_rt_env_map_errno(err) : 0;
}

/* Moves a variable into a secret: its value is erased in the memory of the environment, and the
 * variable is gone. */
int64_t aic_rt_env_take_secret(
    const char* key_ptr,
    int64_t key_len,
    int64_t key_cap,
    int64_t* out_handle
) {
    (void)key_cap;
    *out_handle = 0;
    char* key = aic_rt_fs_copy_name(key_ptr, key_len);
    if (aic_rt_env_invalid_name(key)) {
        free(key);
        return 3;
    }
    if (aic_rt_sandbox_keeps(key, strlen(key))) {
        free(key);
        return aic_rt_sandbox_violation("env", "remove", 2);
    }
    int64_t result = 1;
    (void)pthread_mutex_lock(&aic_rt_env_lock);
    char* value = getenv(key);
    if (value != NULL) {
        size_t len = strlen(value);
        result = aic_rt_secret_new(value, (int64_t)len, 0, out_handle);
        aic_rt_erase(value, len);
#ifdef _WIN32
        (void)_putenv_s(key, "");
#else
        (void)unsetenv(key);
#endif
    }
    (void)pthread_mutex_unlock(&aic_rt_env_lock);
    free(key);
    return result;
}

int64_t aic_rt_env_cwd(char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
#ifdef _WIN32
    char buffer[MAX_PATH + 1];
    DWORD n = GetCurrentDirectoryA(MAX_PATH, buffer);
    if (n == 0 || n > MAX_PATH) {
        return aic_rt_env_map_errno(errno);
    }
#else
    char buffer[PATH_MAX];
    if (getcwd(buffer, sizeof(buffer)) == NULL) {
        return aic_rt_env_map_errno(errno);
    }
#endif
    size_t len = strlen(buffer);
    char* owned = (char*)malloc(len + 1);
    memcpy(owned, buffer, len + 1);
    if (out_ptr != NULL) {
        *out_ptr = owned;
    } else {
        free(owned);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)len;
    }
    return 0;
}

int64_t aic_rt_env_set_cwd(const char* path_ptr, int64_t path_len, int64_t path_cap) {
    (void)path_cap;
    char* path = aic_rt_fs_copy_name(path_ptr, path_len);
    if (aic_rt_fs_invalid_input_path(path)) {
        free(path);
        return 3;
    }
#ifdef _WIN32
    int rc = _chdir(path);
#else
    int rc = chdir(path);
#endif
    int err = errno;
    free(path);
    if (rc != 0) {
        return aic_rt_env_map_errno(err);
    }
    return 0;
}

/* `memcpy` for parts of texts. Most of them are so short that a call needs longer than the
 * copy: two loads that can overlap cover each length up to 16. */
static AIC_RT_INLINE void aic_rt_copy_text(char* out, const char* src, size_t len) {
    if (len > 16) {
        memcpy(out, src, len);
        return;
    }
    /* `memcpy` with a constant size does not count. */
    aic_rt_count_copy(len);
    if (len >= 8) {
        char first[8];
        char last[8];
        memcpy(first, src, 8);
        memcpy(last, src + len - 8, 8);
        memcpy(out, first, 8);
        memcpy(out + len - 8, last, 8);
    } else if (len >= 4) {
        char first[4];
        char last[4];
        memcpy(first, src, 4);
        memcpy(last, src + len - 4, 4);
        memcpy(out, first, 4);
        memcpy(out + len - 4, last, 4);
    } else if (len > 0) {
        out[0] = src[0];
        out[len / 2] = src[len / 2];
        out[len - 1] = src[len - 1];
    }
}

/* Whether two texts of `len` bytes are equal, for texts that are short in the same way. */
static AIC_RT_INLINE int aic_rt_is_same_text(const char* a, const char* b, size_t len) {
    if (len > 16) {
        return memcmp(a, b, len) == 0;
    }
    if (len >= 8) {
        return memcmp(a, b, 8) == 0 && memcmp(a + len - 8, b + len - 8, 8) == 0;
    }
    if (len >= 4) {
        return memcmp(a, b, 4) == 0 && memcmp(a + len - 4, b + len - 4, 4) == 0;
    }
    return len == 0 || (a[0] == b[0] && a[len / 2] == b[len / 2] && a[len - 1] == b[len - 1]);
}

static char* aic_rt_copy_bytes(const char* src, size_t len) {
    char* out = (char*)malloc(len + 1);
    if (src != NULL) {
        aic_rt_copy_text(out, src, len);
    }
    out[len] = '\0';
    return out;
}

/* The start of a text, for an offset. An empty text can have no address, and C does not
 * allow `NULL + 0`. */
static const char* aic_rt_text_start(const char* ptr) {
    return ptr == NULL ? "" : ptr;
}

void aic_rt_panic(
    const char* ptr, int64_t len, int64_t cap, int64_t line, int64_t column, const char* file
);

static AIC_RT_COLD void aic_rt_string_runtime_panic(const char* api, const char* code, const char* detail) {
    const char* safe_api = api == NULL ? "unknown" : api;
    const char* safe_code = code == NULL ? "UNKNOWN" : code;
    const char* safe_detail = detail == NULL ? "unknown" : detail;
    char message[256];
    int written = snprintf(
        message,
        sizeof(message),
        "AIC_RT_STRING_ERROR|api=%s|code=%s|detail=%s",
        safe_api,
        safe_code,
        safe_detail
    );
    if (written < 0) {
        const char* fallback = "AIC_RT_STRING_ERROR|api=unknown|code=INTERNAL|detail=format_failed";
        int64_t fallback_len = (int64_t)strlen(fallback);
        aic_rt_panic(fallback, fallback_len, fallback_len, 0, 0, NULL);
    }
    size_t message_len = (size_t)written;
    if (message_len >= sizeof(message)) {
        message_len = sizeof(message) - 1;
    }
    aic_rt_panic(message, (int64_t)message_len, (int64_t)message_len, 0, 0, NULL);
}

static int aic_rt_path_is_sep(char ch) {
    return ch == '/' || ch == '\\';
}

static int aic_rt_path_is_abs_cstr(const char* path) {
    if (path == NULL || path[0] == '\0') {
        return 0;
    }
#ifdef _WIN32
    if (aic_rt_path_is_sep(path[0])) {
        return 1;
    }
    if (((path[0] >= 'A' && path[0] <= 'Z') || (path[0] >= 'a' && path[0] <= 'z')) &&
        path[1] == ':') {
        return 1;
    }
    return 0;
#else
    return path[0] == '/';
#endif
}

/* Hands over a text of `len` bytes, which can have a NUL byte in it. */
static void aic_rt_write_text_out(char** out_ptr, int64_t* out_len, char* owned, size_t len) {
    if (out_len != NULL) {
        *out_len = (int64_t)len;
    }
    if (out_ptr != NULL) {
        *out_ptr = owned;
    } else {
        free(owned);
    }
}

/* The same for a C string. */
static void aic_rt_write_string_out(char** out_ptr, int64_t* out_len, char* owned) {
    aic_rt_write_text_out(out_ptr, out_len, owned, owned == NULL ? 0 : strlen(owned));
}

static void aic_rt_write_empty_string_out(char** out_ptr, int64_t* out_len) {
    aic_rt_write_string_out(out_ptr, out_len, aic_rt_copy_bytes("", 0));
}

static int aic_rt_unicode_is_whitespace(uint32_t codepoint) {
    if (codepoint <= 0x20u) {
        return codepoint == 0x20u || (codepoint >= 0x09u && codepoint <= 0x0Du);
    }
    if (codepoint == 0x0085u || codepoint == 0x00A0u || codepoint == 0x1680u ||
        codepoint == 0x2028u || codepoint == 0x2029u || codepoint == 0x202Fu ||
        codepoint == 0x205Fu || codepoint == 0x3000u) {
        return 1;
    }
    return codepoint >= 0x2000u && codepoint <= 0x200Au;
}

/* `count` letters, each one or each second one, whose partner is `distance` away. */
typedef struct {
    uint32_t first;
    uint16_t count;
    uint16_t step;
    int32_t distance;
} AicRtCaseRun;

/* BEGIN: written by scripts/unicode-case-tables.py */
/* Unicode 17.0.0: 1505 letters. */
static const AicRtCaseRun aic_rt_upper_runs[] = {
    {0x61, 26, 1, -32}, {0xB5, 1, 1, 743}, {0xE0, 23, 1, -32}, {0xF8, 7, 1, -32}, {0xFF, 1, 1, 121},
    {0x101, 24, 2, -1}, {0x131, 1, 1, -232}, {0x133, 3, 2, -1}, {0x13A, 8, 2, -1},
    {0x14B, 23, 2, -1}, {0x17A, 3, 2, -1}, {0x17F, 1, 1, -300}, {0x180, 1, 1, 195},
    {0x183, 2, 2, -1}, {0x188, 1, 1, -1}, {0x18C, 1, 1, -1}, {0x192, 1, 1, -1}, {0x195, 1, 1, 97},
    {0x199, 1, 1, -1}, {0x19A, 1, 1, 163}, {0x19B, 1, 1, 42561}, {0x19E, 1, 1, 130},
    {0x1A1, 3, 2, -1}, {0x1A8, 1, 1, -1}, {0x1AD, 1, 1, -1}, {0x1B0, 1, 1, -1}, {0x1B4, 2, 2, -1},
    {0x1B9, 1, 1, -1}, {0x1BD, 1, 1, -1}, {0x1BF, 1, 1, 56}, {0x1C5, 1, 1, -1}, {0x1C6, 1, 1, -2},
    {0x1C8, 1, 1, -1}, {0x1C9, 1, 1, -2}, {0x1CB, 1, 1, -1}, {0x1CC, 1, 1, -2}, {0x1CE, 8, 2, -1},
    {0x1DD, 1, 1, -79}, {0x1DF, 9, 2, -1}, {0x1F2, 1, 1, -1}, {0x1F3, 1, 1, -2}, {0x1F5, 1, 1, -1},
    {0x1F9, 20, 2, -1}, {0x223, 9, 2, -1}, {0x23C, 1, 1, -1}, {0x23F, 2, 1, 10815},
    {0x242, 1, 1, -1}, {0x247, 5, 2, -1}, {0x250, 1, 1, 10783}, {0x251, 1, 1, 10780},
    {0x252, 1, 1, 10782}, {0x253, 1, 1, -210}, {0x254, 1, 1, -206}, {0x256, 2, 1, -205},
    {0x259, 1, 1, -202}, {0x25B, 1, 1, -203}, {0x25C, 1, 1, 42319}, {0x260, 1, 1, -205},
    {0x261, 1, 1, 42315}, {0x263, 1, 1, -207}, {0x264, 1, 1, 42343}, {0x265, 1, 1, 42280},
    {0x266, 1, 1, 42308}, {0x268, 1, 1, -209}, {0x269, 1, 1, -211}, {0x26A, 1, 1, 42308},
    {0x26B, 1, 1, 10743}, {0x26C, 1, 1, 42305}, {0x26F, 1, 1, -211}, {0x271, 1, 1, 10749},
    {0x272, 1, 1, -213}, {0x275, 1, 1, -214}, {0x27D, 1, 1, 10727}, {0x280, 1, 1, -218},
    {0x282, 1, 1, 42307}, {0x283, 1, 1, -218}, {0x287, 1, 1, 42282}, {0x288, 1, 1, -218},
    {0x289, 1, 1, -69}, {0x28A, 2, 1, -217}, {0x28C, 1, 1, -71}, {0x292, 1, 1, -219},
    {0x29D, 1, 1, 42261}, {0x29E, 1, 1, 42258}, {0x345, 1, 1, 84}, {0x371, 2, 2, -1},
    {0x377, 1, 1, -1}, {0x37B, 3, 1, 130}, {0x3AC, 1, 1, -38}, {0x3AD, 3, 1, -37},
    {0x3B1, 17, 1, -32}, {0x3C2, 1, 1, -31}, {0x3C3, 9, 1, -32}, {0x3CC, 1, 1, -64},
    {0x3CD, 2, 1, -63}, {0x3D0, 1, 1, -62}, {0x3D1, 1, 1, -57}, {0x3D5, 1, 1, -47},
    {0x3D6, 1, 1, -54}, {0x3D7, 1, 1, -8}, {0x3D9, 12, 2, -1}, {0x3F0, 1, 1, -86},
    {0x3F1, 1, 1, -80}, {0x3F2, 1, 1, 7}, {0x3F3, 1, 1, -116}, {0x3F5, 1, 1, -96},
    {0x3F8, 1, 1, -1}, {0x3FB, 1, 1, -1}, {0x430, 32, 1, -32}, {0x450, 16, 1, -80},
    {0x461, 17, 2, -1}, {0x48B, 27, 2, -1}, {0x4C2, 7, 2, -1}, {0x4CF, 1, 1, -15},
    {0x4D1, 48, 2, -1}, {0x561, 38, 1, -48}, {0x10D0, 43, 1, 3008}, {0x10FD, 3, 1, 3008},
    {0x13F8, 6, 1, -8}, {0x1C80, 1, 1, -6254}, {0x1C81, 1, 1, -6253}, {0x1C82, 1, 1, -6244},
    {0x1C83, 2, 1, -6242}, {0x1C85, 1, 1, -6243}, {0x1C86, 1, 1, -6236}, {0x1C87, 1, 1, -6181},
    {0x1C88, 1, 1, 35266}, {0x1C8A, 1, 1, -1}, {0x1D79, 1, 1, 35332}, {0x1D7D, 1, 1, 3814},
    {0x1D8E, 1, 1, 35384}, {0x1E01, 75, 2, -1}, {0x1E9B, 1, 1, -59}, {0x1EA1, 48, 2, -1},
    {0x1F00, 8, 1, 8}, {0x1F10, 6, 1, 8}, {0x1F20, 8, 1, 8}, {0x1F30, 8, 1, 8}, {0x1F40, 6, 1, 8},
    {0x1F51, 4, 2, 8}, {0x1F60, 8, 1, 8}, {0x1F70, 2, 1, 74}, {0x1F72, 4, 1, 86},
    {0x1F76, 2, 1, 100}, {0x1F78, 2, 1, 128}, {0x1F7A, 2, 1, 112}, {0x1F7C, 2, 1, 126},
    {0x1F80, 8, 1, 8}, {0x1F90, 8, 1, 8}, {0x1FA0, 8, 1, 8}, {0x1FB0, 2, 1, 8}, {0x1FB3, 1, 1, 9},
    {0x1FBE, 1, 1, -7205}, {0x1FC3, 1, 1, 9}, {0x1FD0, 2, 1, 8}, {0x1FE0, 2, 1, 8},
    {0x1FE5, 1, 1, 7}, {0x1FF3, 1, 1, 9}, {0x214E, 1, 1, -28}, {0x2170, 16, 1, -16},
    {0x2184, 1, 1, -1}, {0x24D0, 26, 1, -26}, {0x2C30, 48, 1, -48}, {0x2C61, 1, 1, -1},
    {0x2C65, 1, 1, -10795}, {0x2C66, 1, 1, -10792}, {0x2C68, 3, 2, -1}, {0x2C73, 1, 1, -1},
    {0x2C76, 1, 1, -1}, {0x2C81, 50, 2, -1}, {0x2CEC, 2, 2, -1}, {0x2CF3, 1, 1, -1},
    {0x2D00, 38, 1, -7264}, {0x2D27, 1, 1, -7264}, {0x2D2D, 1, 1, -7264}, {0xA641, 23, 2, -1},
    {0xA681, 14, 2, -1}, {0xA723, 7, 2, -1}, {0xA733, 31, 2, -1}, {0xA77A, 2, 2, -1},
    {0xA77F, 5, 2, -1}, {0xA78C, 1, 1, -1}, {0xA791, 2, 2, -1}, {0xA794, 1, 1, 48},
    {0xA797, 10, 2, -1}, {0xA7B5, 8, 2, -1}, {0xA7C8, 2, 2, -1}, {0xA7CD, 8, 2, -1},
    {0xA7F6, 1, 1, -1}, {0xAB53, 1, 1, -928}, {0xAB70, 80, 1, -38864}, {0xFF41, 26, 1, -32},
    {0x10428, 40, 1, -40}, {0x104D8, 36, 1, -40}, {0x10597, 11, 1, -39}, {0x105A3, 15, 1, -39},
    {0x105B3, 7, 1, -39}, {0x105BB, 2, 1, -39}, {0x10CC0, 51, 1, -64}, {0x10D70, 22, 1, -32},
    {0x118C0, 32, 1, -32}, {0x16E60, 32, 1, -32}, {0x16EBB, 25, 1, -27}, {0x1E922, 34, 1, -34},
};
/* Unicode 17.0.0: 1488 letters. */
static const AicRtCaseRun aic_rt_lower_runs[] = {
    {0x41, 26, 1, 32}, {0xC0, 23, 1, 32}, {0xD8, 7, 1, 32}, {0x100, 24, 2, 1}, {0x130, 1, 1, -199},
    {0x132, 3, 2, 1}, {0x139, 8, 2, 1}, {0x14A, 23, 2, 1}, {0x178, 1, 1, -121}, {0x179, 3, 2, 1},
    {0x181, 1, 1, 210}, {0x182, 2, 2, 1}, {0x186, 1, 1, 206}, {0x187, 1, 1, 1}, {0x189, 2, 1, 205},
    {0x18B, 1, 1, 1}, {0x18E, 1, 1, 79}, {0x18F, 1, 1, 202}, {0x190, 1, 1, 203}, {0x191, 1, 1, 1},
    {0x193, 1, 1, 205}, {0x194, 1, 1, 207}, {0x196, 1, 1, 211}, {0x197, 1, 1, 209},
    {0x198, 1, 1, 1}, {0x19C, 1, 1, 211}, {0x19D, 1, 1, 213}, {0x19F, 1, 1, 214}, {0x1A0, 3, 2, 1},
    {0x1A6, 1, 1, 218}, {0x1A7, 1, 1, 1}, {0x1A9, 1, 1, 218}, {0x1AC, 1, 1, 1}, {0x1AE, 1, 1, 218},
    {0x1AF, 1, 1, 1}, {0x1B1, 2, 1, 217}, {0x1B3, 2, 2, 1}, {0x1B7, 1, 1, 219}, {0x1B8, 1, 1, 1},
    {0x1BC, 1, 1, 1}, {0x1C4, 1, 1, 2}, {0x1C5, 1, 1, 1}, {0x1C7, 1, 1, 2}, {0x1C8, 1, 1, 1},
    {0x1CA, 1, 1, 2}, {0x1CB, 9, 2, 1}, {0x1DE, 9, 2, 1}, {0x1F1, 1, 1, 2}, {0x1F2, 2, 2, 1},
    {0x1F6, 1, 1, -97}, {0x1F7, 1, 1, -56}, {0x1F8, 20, 2, 1}, {0x220, 1, 1, -130},
    {0x222, 9, 2, 1}, {0x23A, 1, 1, 10795}, {0x23B, 1, 1, 1}, {0x23D, 1, 1, -163},
    {0x23E, 1, 1, 10792}, {0x241, 1, 1, 1}, {0x243, 1, 1, -195}, {0x244, 1, 1, 69},
    {0x245, 1, 1, 71}, {0x246, 5, 2, 1}, {0x370, 2, 2, 1}, {0x376, 1, 1, 1}, {0x37F, 1, 1, 116},
    {0x386, 1, 1, 38}, {0x388, 3, 1, 37}, {0x38C, 1, 1, 64}, {0x38E, 2, 1, 63}, {0x391, 17, 1, 32},
    {0x3A3, 9, 1, 32}, {0x3CF, 1, 1, 8}, {0x3D8, 12, 2, 1}, {0x3F4, 1, 1, -60}, {0x3F7, 1, 1, 1},
    {0x3F9, 1, 1, -7}, {0x3FA, 1, 1, 1}, {0x3FD, 3, 1, -130}, {0x400, 16, 1, 80},
    {0x410, 32, 1, 32}, {0x460, 17, 2, 1}, {0x48A, 27, 2, 1}, {0x4C0, 1, 1, 15}, {0x4C1, 7, 2, 1},
    {0x4D0, 48, 2, 1}, {0x531, 38, 1, 48}, {0x10A0, 38, 1, 7264}, {0x10C7, 1, 1, 7264},
    {0x10CD, 1, 1, 7264}, {0x13A0, 80, 1, 38864}, {0x13F0, 6, 1, 8}, {0x1C89, 1, 1, 1},
    {0x1C90, 43, 1, -3008}, {0x1CBD, 3, 1, -3008}, {0x1E00, 75, 2, 1}, {0x1E9E, 1, 1, -7615},
    {0x1EA0, 48, 2, 1}, {0x1F08, 8, 1, -8}, {0x1F18, 6, 1, -8}, {0x1F28, 8, 1, -8},
    {0x1F38, 8, 1, -8}, {0x1F48, 6, 1, -8}, {0x1F59, 4, 2, -8}, {0x1F68, 8, 1, -8},
    {0x1F88, 8, 1, -8}, {0x1F98, 8, 1, -8}, {0x1FA8, 8, 1, -8}, {0x1FB8, 2, 1, -8},
    {0x1FBA, 2, 1, -74}, {0x1FBC, 1, 1, -9}, {0x1FC8, 4, 1, -86}, {0x1FCC, 1, 1, -9},
    {0x1FD8, 2, 1, -8}, {0x1FDA, 2, 1, -100}, {0x1FE8, 2, 1, -8}, {0x1FEA, 2, 1, -112},
    {0x1FEC, 1, 1, -7}, {0x1FF8, 2, 1, -128}, {0x1FFA, 2, 1, -126}, {0x1FFC, 1, 1, -9},
    {0x2126, 1, 1, -7517}, {0x212A, 1, 1, -8383}, {0x212B, 1, 1, -8262}, {0x2132, 1, 1, 28},
    {0x2160, 16, 1, 16}, {0x2183, 1, 1, 1}, {0x24B6, 26, 1, 26}, {0x2C00, 48, 1, 48},
    {0x2C60, 1, 1, 1}, {0x2C62, 1, 1, -10743}, {0x2C63, 1, 1, -3814}, {0x2C64, 1, 1, -10727},
    {0x2C67, 3, 2, 1}, {0x2C6D, 1, 1, -10780}, {0x2C6E, 1, 1, -10749}, {0x2C6F, 1, 1, -10783},
    {0x2C70, 1, 1, -10782}, {0x2C72, 1, 1, 1}, {0x2C75, 1, 1, 1}, {0x2C7E, 2, 1, -10815},
    {0x2C80, 50, 2, 1}, {0x2CEB, 2, 2, 1}, {0x2CF2, 1, 1, 1}, {0xA640, 23, 2, 1},
    {0xA680, 14, 2, 1}, {0xA722, 7, 2, 1}, {0xA732, 31, 2, 1}, {0xA779, 2, 2, 1},
    {0xA77D, 1, 1, -35332}, {0xA77E, 5, 2, 1}, {0xA78B, 1, 1, 1}, {0xA78D, 1, 1, -42280},
    {0xA790, 2, 2, 1}, {0xA796, 10, 2, 1}, {0xA7AA, 1, 1, -42308}, {0xA7AB, 1, 1, -42319},
    {0xA7AC, 1, 1, -42315}, {0xA7AD, 1, 1, -42305}, {0xA7AE, 1, 1, -42308}, {0xA7B0, 1, 1, -42258},
    {0xA7B1, 1, 1, -42282}, {0xA7B2, 1, 1, -42261}, {0xA7B3, 1, 1, 928}, {0xA7B4, 8, 2, 1},
    {0xA7C4, 1, 1, -48}, {0xA7C5, 1, 1, -42307}, {0xA7C6, 1, 1, -35384}, {0xA7C7, 2, 2, 1},
    {0xA7CB, 1, 1, -42343}, {0xA7CC, 8, 2, 1}, {0xA7DC, 1, 1, -42561}, {0xA7F5, 1, 1, 1},
    {0xFF21, 26, 1, 32}, {0x10400, 40, 1, 40}, {0x104B0, 36, 1, 40}, {0x10570, 11, 1, 39},
    {0x1057C, 15, 1, 39}, {0x1058C, 7, 1, 39}, {0x10594, 2, 1, 39}, {0x10C80, 51, 1, 64},
    {0x10D50, 22, 1, 32}, {0x118A0, 32, 1, 32}, {0x16E40, 32, 1, 32}, {0x16EA0, 25, 1, 27},
    {0x1E900, 34, 1, 34},
};
/* END: written by scripts/unicode-case-tables.py */

/* `near` is the number of the run that the last letter had. The next letter of a text mostly has
 * the same one. */
static uint32_t aic_rt_unicode_other_case(
    const AicRtCaseRun* runs, size_t count, uint32_t codepoint, size_t* near
) {
    size_t at = *near;
    if (codepoint < runs[at].first || (at + 1 < count && codepoint >= runs[at + 1].first)) {
        /* The last run that begins at the letter or before it. */
        size_t low = 0;
        size_t high = count;
        while (low < high) {
            size_t middle = low + (high - low) / 2;
            if (runs[middle].first <= codepoint) {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        if (low == 0) {
            return codepoint;
        }
        at = low - 1;
        *near = at;
    }
    uint32_t offset = codepoint - runs[at].first;
    uint32_t place = runs[at].step == 1 ? offset : offset / 2;
    if (place >= runs[at].count || (runs[at].step == 2 && offset % 2 != 0)) {
        return codepoint;
    }
    return (uint32_t)((int64_t)codepoint + runs[at].distance);
}

static uint32_t aic_rt_unicode_simple_to_upper(uint32_t codepoint, size_t* near) {
    if (codepoint < 0x80u) {
        return codepoint - 0x61u < 26u ? codepoint - 0x20u : codepoint;
    }
    return aic_rt_unicode_other_case(aic_rt_upper_runs,
        sizeof(aic_rt_upper_runs) / sizeof(aic_rt_upper_runs[0]), codepoint, near);
}

static uint32_t aic_rt_unicode_simple_to_lower(uint32_t codepoint, size_t* near) {
    if (codepoint < 0x80u) {
        return codepoint - 0x41u < 26u ? codepoint + 0x20u : codepoint;
    }
    return aic_rt_unicode_other_case(aic_rt_lower_runs,
        sizeof(aic_rt_lower_runs) / sizeof(aic_rt_lower_runs[0]), codepoint, near);
}

static int aic_rt_string_slice_valid(const char* ptr, int64_t len) {
    return len >= 0 && (len == 0 || ptr != NULL);
}

static int aic_rt_string_slice_valid_cap(const char* ptr, int64_t len, int64_t cap) {
    return cap >= 0 && len <= cap && aic_rt_string_slice_valid(ptr, len);
}

/* The number of bytes of the first character, and 0 only at the end of the text. Each function
 * that cuts a text into characters does it with this one, so they all count the same. A `String`
 * can have bytes that are no UTF-8. Each byte that starts no valid character is a character of
 * its own, U+FFFD. So a width of 1 for a byte above 0x7F says that the text is no UTF-8. */
static size_t aic_rt_string_char_width(const unsigned char* bytes, size_t remaining) {
    if (bytes == NULL || remaining == 0) {
        return 0;
    }
    unsigned char b0 = bytes[0];
    if (b0 <= 0x7F) {
        return 1;
    }
    if (b0 >= 0xC2 && b0 <= 0xDF) {
        if (remaining < 2) {
            return 1;
        }
        return (bytes[1] >= 0x80 && bytes[1] <= 0xBF) ? 2 : 1;
    }
    if (b0 == 0xE0) {
        if (remaining < 3) {
            return 1;
        }
        if (bytes[1] < 0xA0 || bytes[1] > 0xBF || bytes[2] < 0x80 || bytes[2] > 0xBF) {
            return 1;
        }
        return 3;
    }
    if (b0 >= 0xE1 && b0 <= 0xEC) {
        if (remaining < 3) {
            return 1;
        }
        if (bytes[1] < 0x80 || bytes[1] > 0xBF || bytes[2] < 0x80 || bytes[2] > 0xBF) {
            return 1;
        }
        return 3;
    }
    if (b0 == 0xED) {
        if (remaining < 3) {
            return 1;
        }
        if (bytes[1] < 0x80 || bytes[1] > 0x9F || bytes[2] < 0x80 || bytes[2] > 0xBF) {
            return 1;
        }
        return 3;
    }
    if (b0 >= 0xEE && b0 <= 0xEF) {
        if (remaining < 3) {
            return 1;
        }
        if (bytes[1] < 0x80 || bytes[1] > 0xBF || bytes[2] < 0x80 || bytes[2] > 0xBF) {
            return 1;
        }
        return 3;
    }
    if (b0 == 0xF0) {
        if (remaining < 4) {
            return 1;
        }
        if (bytes[1] < 0x90 || bytes[1] > 0xBF ||
            bytes[2] < 0x80 || bytes[2] > 0xBF ||
            bytes[3] < 0x80 || bytes[3] > 0xBF) {
            return 1;
        }
        return 4;
    }
    if (b0 >= 0xF1 && b0 <= 0xF3) {
        if (remaining < 4) {
            return 1;
        }
        if (bytes[1] < 0x80 || bytes[1] > 0xBF ||
            bytes[2] < 0x80 || bytes[2] > 0xBF ||
            bytes[3] < 0x80 || bytes[3] > 0xBF) {
            return 1;
        }
        return 4;
    }
    if (b0 == 0xF4) {
        if (remaining < 4) {
            return 1;
        }
        if (bytes[1] < 0x80 || bytes[1] > 0x8F ||
            bytes[2] < 0x80 || bytes[2] > 0xBF ||
            bytes[3] < 0x80 || bytes[3] > 0xBF) {
            return 1;
        }
        return 4;
    }
    return 1;
}

/* The number of ASCII bytes at the start of a text. */
static size_t aic_rt_string_ascii_prefix(const char* ptr, size_t len) {
    size_t at = 0;
    while (len - at >= sizeof(uint64_t)) {
        uint64_t eight;
        memcpy(&eight, ptr + at, sizeof(eight));
        if ((eight & UINT64_C(0x8080808080808080)) != 0) {
            break;
        }
        at += sizeof(eight);
    }
    while (at < len && (unsigned char)ptr[at] <= 0x7F) {
        at += 1;
    }
    return at;
}

static int aic_rt_string_utf8_is_valid(const char* ptr, size_t len) {
    size_t cursor = aic_rt_string_ascii_prefix(ptr, len);
    while (cursor < len) {
        /* Here is a byte above 0x7F. */
        size_t width = aic_rt_string_char_width((const unsigned char*)(ptr + cursor), len - cursor);
        if (width == 1) {
            return 0;
        }
        cursor += width;
        if (cursor < len && (unsigned char)ptr[cursor] <= 0x7F) {
            cursor += aic_rt_string_ascii_prefix(ptr + cursor, len - cursor);
        }
    }
    return 1;
}

/* What stands for a byte that belongs to no character of UTF-8. */
#define AIC_RT_REPLACEMENT 0xFFFDu
#define AIC_RT_REPLACEMENT_UTF8 "\xEF\xBF\xBD"

/* The first character and its number of bytes, as `aic_rt_string_char_width` gives it. */
static size_t aic_rt_char_decode_utf8(const unsigned char* bytes, size_t remaining, uint32_t* out_codepoint) {
    size_t width = aic_rt_string_char_width(bytes, remaining);
    uint32_t codepoint = AIC_RT_REPLACEMENT;
    if (width == 0 || (width == 1 && bytes[0] > 0x7F)) {
        /* No character, or a byte that belongs to none. */
    } else if (width == 1) {
        codepoint = bytes[0];
    } else if (width == 2) {
        codepoint = ((uint32_t)(bytes[0] & 0x1Fu) << 6) |
                    (uint32_t)(bytes[1] & 0x3Fu);
    } else if (width == 3) {
        codepoint = ((uint32_t)(bytes[0] & 0x0Fu) << 12) |
                    ((uint32_t)(bytes[1] & 0x3Fu) << 6) |
                    (uint32_t)(bytes[2] & 0x3Fu);
    } else {
        codepoint = ((uint32_t)(bytes[0] & 0x07u) << 18) |
                    ((uint32_t)(bytes[1] & 0x3Fu) << 12) |
                    ((uint32_t)(bytes[2] & 0x3Fu) << 6) |
                    (uint32_t)(bytes[3] & 0x3Fu);
    }
    *out_codepoint = codepoint;
    return width;
}

static size_t aic_rt_char_encode_utf8(uint32_t codepoint, unsigned char out[4]) {
    if (out == NULL) {
        return 0;
    }
    if (codepoint <= 0x7Fu) {
        out[0] = (unsigned char)codepoint;
        return 1;
    }
    if (codepoint <= 0x7FFu) {
        out[0] = (unsigned char)(0xC0u | (codepoint >> 6));
        out[1] = (unsigned char)(0x80u | (codepoint & 0x3Fu));
        return 2;
    }
    if (codepoint >= 0xD800u && codepoint <= 0xDFFFu) {
        return 0;
    }
    if (codepoint <= 0xFFFFu) {
        out[0] = (unsigned char)(0xE0u | (codepoint >> 12));
        out[1] = (unsigned char)(0x80u | ((codepoint >> 6) & 0x3Fu));
        out[2] = (unsigned char)(0x80u | (codepoint & 0x3Fu));
        return 3;
    }
    if (codepoint <= 0x10FFFFu) {
        out[0] = (unsigned char)(0xF0u | (codepoint >> 18));
        out[1] = (unsigned char)(0x80u | ((codepoint >> 12) & 0x3Fu));
        out[2] = (unsigned char)(0x80u | ((codepoint >> 6) & 0x3Fu));
        out[3] = (unsigned char)(0x80u | (codepoint & 0x3Fu));
        return 4;
    }
    return 0;
}

/* Start and period of the greatest suffix, for either order of the bytes.
 * Equal runs can skip a whole period of the current suffix. */
static size_t aic_rt_string_maximal_suffix(
    const unsigned char* needle,
    size_t len,
    int reverse,
    size_t* out_period
) {
    size_t left = 0, right = 1, offset = 0, period = 1;
    while (offset < len - right) {
        unsigned char a = needle[left + offset];
        unsigned char b = needle[right + offset];
        if (a == b) {
            if (++offset == period) {
                right += period;
                offset = 0;
            }
        } else if (reverse ? a < b : a > b) {
            right += offset + 1;
            offset = 0;
            period = right - left;
        } else {
            left = right;
            right += 1;
            offset = 0;
            period = 1;
        }
    }
    *out_period = period;
    return left;
}

/* Two-Way search over the remaining starts [begin, end). The larger of
 * the two suffix positions is a critical cut. First compare its right part.
 * If k bytes there matched before a mismatch, skip k + 1 starts. Otherwise
 * shift by the period and remember the overlap, even after a full match.
 * For a last search keep the latest match in this interval. */
static int64_t aic_rt_string_find_bounded(
    const char* haystack,
    const char* needle,
    size_t len,
    size_t begin,
    size_t end,
    int last
) {
    const unsigned char* bytes = (const unsigned char*)needle;
    size_t period, other_period;
    size_t cut = aic_rt_string_maximal_suffix(bytes, len, 0, &period);
    size_t other = aic_rt_string_maximal_suffix(bytes, len, 1, &other_period);
    if (other > cut) {
        cut = other;
        period = other_period;
    }
    size_t overlap = 0;
    if (period <= len - cut && memcmp(needle, needle + period, cut) == 0) {
        overlap = len - period;
    } else {
        /* The period of the right part does not extend to the whole
         * needle. The critical cut gives this lower bound on a shift. */
        period = cut > len - cut ? cut : len - cut + 1;
    }

    int64_t found = -1;
    size_t known = 0;
    while (begin < end) {
        size_t at = cut > known ? cut : known;
        while (at < len && needle[at] == haystack[begin + at]) {
            at += 1;
        }
        if (at < len) {
            begin += at - cut + 1;
            known = 0;
            continue;
        }
        at = cut;
        while (at > known && needle[at - 1] == haystack[begin + at - 1]) {
            at -= 1;
        }
        if (at <= known) {
            found = (int64_t)begin;
            if (!last) {
                return found;
            }
        }
        begin += period;
        known = overlap;
    }
    return found;
}

/* Keep the short loops below. For longer needles check both end bytes
 * and charge a full needle for each failed memcmp. After at most one input
 * length of such comparisons, finish with a bounded search. */
enum { AIC_RT_STRING_LONG_NEEDLE = 32 };

static int64_t aic_rt_string_find_first_raw(
    const char* haystack,
    size_t haystack_len,
    const char* needle,
    size_t needle_len,
    size_t start
) {
    if (needle_len == 0) {
        return start <= haystack_len ? (int64_t)start : -1;
    }
    if (haystack_len < needle_len || start > haystack_len - needle_len) {
        return -1;
    }
    const char* at = haystack + start;
    const char* end = haystack + (haystack_len - needle_len) + 1;
    if (needle_len >= AIC_RT_STRING_LONG_NEEDLE) {
        size_t budget = haystack_len - start;
        size_t tail = needle_len - 1;
        while (at < end) {
            if (*at != needle[0]) {
                at = memchr(at, needle[0], (size_t)(end - at));
                if (at == NULL) {
                    return -1;
                }
            }
            if (at[tail] != needle[tail]) {
                const char* hit = memchr(at + tail, needle[tail], (size_t)(end - at));
                if (hit == NULL) {
                    return -1;
                }
                at = hit - tail;
                continue;
            }
            if (memcmp(at + 1, needle + 1, needle_len - 2) == 0) {
                return (int64_t)(at - haystack);
            }
            ++at;
            budget -= needle_len;
            if (budget < needle_len && at < end) {
                return aic_rt_string_find_bounded(
                    haystack, needle, needle_len,
                    (size_t)(at - haystack), (size_t)(end - haystack), 0);
            }
        }
        return -1;
    }
    while (at < end) {
        if (*at != needle[0]) {
            at = memchr(at, needle[0], (size_t)(end - at));
            if (at == NULL) {
                return -1;
            }
        }
        if (needle_len == 1 || memcmp(at + 1, needle + 1, needle_len - 1) == 0) {
            return (int64_t)(at - haystack);
        }
        at += 1;
    }
    return -1;
}

static int64_t aic_rt_string_find_last_raw(
    const char* haystack,
    size_t haystack_len,
    const char* needle,
    size_t needle_len
) {
    if (needle_len == 0) {
        return (int64_t)haystack_len;
    }
    if (haystack_len < needle_len) {
        return -1;
    }
    if (needle_len >= AIC_RT_STRING_LONG_NEEDLE) {
        size_t budget = haystack_len;
        size_t tail = needle_len - 1;
        size_t end = haystack_len - tail;
        /* Try the last few starts directly. Then skip whole blocks when
         * none of their possible last bytes agrees with the needle. */
        size_t begin = end > 16 ? end - 16 : 0;
        while (end > 0) {
            while (end > begin) {
                size_t idx = --end;
                if (haystack[idx + tail] != needle[tail] || haystack[idx] != needle[0]) {
                    continue;
                }
                if (memcmp(haystack + idx + 1, needle + 1, needle_len - 2) == 0) {
                    return (int64_t)idx;
                }
                budget -= needle_len;
                if (budget < needle_len && idx > 0) {
                    return aic_rt_string_find_bounded(haystack, needle, needle_len, 0, idx, 1);
                }
            }
            if (end == 0) {
                break;
            }
            begin = end > 64 ? end - 64 : 0;
            if (memchr(haystack + begin + tail, needle[tail], end - begin) == NULL) {
                end = begin;
            }
        }
        return -1;
    }
    for (size_t i = haystack_len - needle_len + 1; i > 0; --i) {
        size_t idx = i - 1;
        if (haystack[idx] == needle[0] && memcmp(haystack + idx, needle, needle_len) == 0) {
            return (int64_t)idx;
        }
    }
    return -1;
}

static void aic_rt_string_trim_bounds(
    const char* text,
    size_t text_len,
    size_t* out_start,
    size_t* out_end
) {
    size_t start = 0;
    size_t end = text_len;
    while (start < end) {
        uint32_t codepoint = 0;
        size_t width =
            aic_rt_char_decode_utf8((const unsigned char*)(text + start), end - start, &codepoint);
        if (!aic_rt_unicode_is_whitespace(codepoint)) {
            break;
        }
        start += width;
    }
    while (end > start) {
        /* The last character starts at most three bytes before the last byte. When it does not
         * end with the text, the last byte belongs to no character. */
        size_t scalar_start = end - 1;
        while (scalar_start > start && end - scalar_start < 4 &&
               (((unsigned char)text[scalar_start] & 0xC0u) == 0x80u)) {
            scalar_start -= 1;
        }
        uint32_t codepoint = 0;
        size_t width = aic_rt_char_decode_utf8(
            (const unsigned char*)(text + scalar_start),
            end - scalar_start,
            &codepoint
        );
        if (scalar_start + width != end || !aic_rt_unicode_is_whitespace(codepoint)) {
            break;
        }
        end = scalar_start;
    }
    if (out_start != NULL) {
        *out_start = start;
    }
    if (out_end != NULL) {
        *out_end = end;
    }
}

static void aic_rt_string_free_parts(AicString* items, size_t count) {
    if (items == NULL) {
        return;
    }
    for (size_t i = 0; i < count; ++i) {
        free((void*)items[i].ptr);
    }
    free(items);
}

static void aic_rt_string_write_vec_out(char** out_ptr, int64_t* out_count, AicString* items, size_t count) {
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
        aic_rt_string_free_parts(items, count);
    }
}

static int aic_rt_map_key_compare_raw(
    const char* a_ptr,
    int64_t a_len,
    const char* b_ptr,
    int64_t b_len
) {
    size_t a_n = a_len < 0 ? 0 : (size_t)a_len;
    size_t b_n = b_len < 0 ? 0 : (size_t)b_len;
    size_t min_n = a_n < b_n ? a_n : b_n;
    int cmp = 0;
    if (min_n > 0) {
        cmp = memcmp(a_ptr, b_ptr, min_n);
    }
    if (cmp != 0) {
        return cmp;
    }
    if (a_n < b_n) {
        return -1;
    }
    if (a_n > b_n) {
        return 1;
    }
    return 0;
}

/*
 * Maps.
 *
 * The entries are in one array, in the order in which their keys came, and have
 * the layout of `MapEntry[K, V]`. A second array has the hash of each entry, or
 * one of two marks. AIC_RT_MAP_REMOVED: the entry is gone. AIC_RT_MAP_TAKEN: its
 * key and value are outside of the map while the program changes the value, see
 * `aic_rt_map_take`. No key has a mark as its hash. A map with more than
 * AIC_RT_MAP_SMALL places also has an index: a table of entry numbers with open
 * addressing. It has the taken entries, but not the removed ones.
 *
 * A map owns its keys and values. Whatever leaves it, by a new value, `remove`
 * or `close`, is released after the slot is unlocked, because the release of a
 * closure can close another map.
 *
 * Two threads can use one map. A map that another thread may reach is therefore
 * `shared`: all blocks of its entries have a shared count, see "Values that leave
 * their thread" in part01.c. So values go in and out without a copy. The mark
 * never goes away. It is set by the only thread that has the map, before another
 * one gets it, so the blocks of a map without the mark can have the plain counts
 * of that thread. All maps that an entry of a shared map can reach are shared
 * too, so that no second lock is taken while an entry gets another owner.
 *
 * `hash`, `eq` and `cmp` come from the types and can be code of the program.
 * `eq` and `cmp` run under the lock.
 *
 * Maps with one storage. `read_lock` and `arc_get` give each map in their result a
 * handle of its own (`aic_rt_map_fork`), so a change of the result never reaches the
 * map in the lock or in the `Arc`. Both maps use one storage until one of them
 * changes, which makes a copy first (`aic_rt_map_own_storage`). So a reader needs the
 * same time for a map of any size.
 *
 * Nobody writes to a storage with several users: each map has a lock of its own, so no
 * lock keeps a reader of the other map out. All blocks in it have shared counts,
 * because only a shared map gets a fork. A fork copies the entries at once when they
 * hold maps, which need forks too, or drop flags, which a second owner can change.
 */
#define AIC_RT_MAP_SMALL 8u

#define AIC_RT_MAP_REMOVED 0u
#define AIC_RT_MAP_TAKEN 1u

/* Shifts a hash of 64 bits down to a place in the index. */
#define AIC_RT_MAP_SPREAD UINT64_C(0x9E3779B97F4A7C15)

/*
 * The hashes of keys. `hash()` of a program is the same in every process, so
 * somebody who chooses keys can find many with one hash, and each operation of
 * the map would look at all of them. So a map has hashes of its own, with a
 * secret seed for each process. They stay inside of maps: the order of a map
 * does not depend on them.
 *
 * The seed cannot be mixed into the finished hash of a text, because texts with
 * the same hash would stay together. `aic_rt_map_text_hash` is SipHash-1-3 with
 * the seed as its key. Generated code (`push_map_hash`) mixes the seed into the
 * other keys, before and after it reads the value.
 *
 * An `impl Hash` of the program returns a hash without the seed.
 */
uint64_t aic_rt_map_seeds[2];

static pthread_once_t aic_rt_map_seeds_once = PTHREAD_ONCE_INIT;

static void aic_rt_map_seeds_init(void) {
    if (aic_rt_os_random_fill((unsigned char*)aic_rt_map_seeds, sizeof(aic_rt_map_seeds))) {
        return;
    }
    /* Without a random source: the time and an address, which is random too on
     * most systems. */
    struct timespec now = {0, 0};
    (void)clock_gettime(CLOCK_REALTIME, &now);
    aic_rt_map_seeds[0] = ((uint64_t)now.tv_nsec << 32) ^ (uint64_t)now.tv_sec;
    aic_rt_map_seeds[1] = (uint64_t)(uintptr_t)&now * AIC_RT_MAP_SPREAD;
}

#define AIC_RT_ROTATE(x, by) (((x) << (by)) | ((x) >> (64 - (by))))

#define AIC_RT_SIP_ROUND(a, b, c, d) \
    do { \
        (a) += (b); \
        (c) += (d); \
        (b) = AIC_RT_ROTATE(b, 13) ^ (a); \
        (d) = AIC_RT_ROTATE(d, 16) ^ (c); \
        (a) = AIC_RT_ROTATE(a, 32) + (d); \
        (c) += (b); \
        (b) = AIC_RT_ROTATE(b, 17) ^ (c); \
        (d) = AIC_RT_ROTATE(d, 21) ^ (a); \
        (c) = AIC_RT_ROTATE(c, 32); \
    } while (0)

int64_t aic_rt_map_text_hash(const char* ptr, int64_t len) {
    size_t n = ptr != NULL && len > 0 ? (size_t)len : 0;
    uint64_t a = aic_rt_map_seeds[0] ^ UINT64_C(0x736F6D6570736575);
    uint64_t b = aic_rt_map_seeds[1] ^ UINT64_C(0x646F72616E646F6D);
    uint64_t c = aic_rt_map_seeds[0] ^ UINT64_C(0x6C7967656E657261);
    uint64_t d = aic_rt_map_seeds[1] ^ UINT64_C(0x7465646279746573);
    uint64_t word;
    size_t i = 0;
    for (; n - i >= 8; i += 8) {
        memcpy(&word, ptr + i, 8);
        d ^= word;
        AIC_RT_SIP_ROUND(a, b, c, d);
        a ^= word;
    }
    word = (uint64_t)n << 56;
    for (size_t k = 0; i + k < n; ++k) {
        word |= (uint64_t)(unsigned char)ptr[i + k] << (8 * k);
    }
    d ^= word;
    AIC_RT_SIP_ROUND(a, b, c, d);
    a ^= word;
    c ^= 0xFF;
    AIC_RT_SIP_ROUND(a, b, c, d);
    AIC_RT_SIP_ROUND(a, b, c, d);
    AIC_RT_SIP_ROUND(a, b, c, d);
    return (int64_t)(a ^ b ^ c ^ d);
}

static void aic_rt_map_leave(AicMapSlot** slot) {
    if (*slot != NULL) {
        aic_rt_slot_unlock(*slot);
        *slot = NULL;
    }
}

/* Declares `slot` as the locked map of `handle` until the end of the scope. It
 * is NULL when the handle is closed. The scope must not use the map through its
 * handle again, and must not wait for anything. */
#define AIC_RT_USE_MAP(slot, handle) \
    AicMapSlot* slot AIC_RT_ON_EXIT(aic_rt_map_leave) = \
        (AicMapSlot*)aic_rt_slot_lock(&aic_rt_maps, handle)

/* A handle that the program made from a number can name a map of other types. */
static AIC_RT_INLINE int aic_rt_map_has_type(const AicMapSlot* slot, const AicRtMapType* type) {
    return slot->type == type || slot->type->id == type->id;
}

static AIC_RT_INLINE unsigned char* aic_rt_map_key_at(const AicMapSlot* slot, size_t i) {
    return slot->entries + i * (size_t)slot->type->entry_size;
}

static AIC_RT_INLINE unsigned char* aic_rt_map_value_at(const AicMapSlot* slot, size_t i) {
    return aic_rt_map_key_at(slot, i) + slot->type->value_offset;
}

/* Most keys and values have the size of a number or of a `String`. For them, the
 * compiler writes the copy in place of a call. */
static AIC_RT_INLINE void aic_rt_map_copy(void* out, const void* in, int64_t size) {
    if (size == 8) {
        memcpy(out, in, 8);
    } else if (size == (int64_t)sizeof(AicString)) {
        memcpy(out, in, sizeof(AicString));
    } else {
        aic_rt_copy_value(out, in, (size_t)size);
    }
}

/* Several threads can read the value in the slot from now on. */
static void aic_rt_map_elem_expose(const AicRtElemOps* ops, void* elem) {
    if (ops != NULL && ops->hand_over != NULL) {
        ops->hand_over(elem, AIC_RT_SHARE);
    }
}

/* Writes a second owner of `elem` to `out`. For a shared map it also owns the
 * handles, because another thread can remove the entry at any time. */
static AIC_RT_INLINE void aic_rt_map_elem_copy(
    const AicRtElemOps* ops,
    void* out,
    void* elem,
    int64_t size,
    int shared
) {
    if (ops != NULL && shared) {
        ops->share(out, elem);
        return;
    }
    aic_rt_map_copy(out, elem, size);
    if (ops != NULL) {
        ops->retain(out);
    }
}

static int aic_rt_map_is_shared(int64_t handle) {
    AicMapSlot* slot = (AicMapSlot*)aic_rt_slot_header(&aic_rt_maps, handle);
    return slot != NULL && atomic_load_explicit(&slot->shared, memory_order_relaxed) != 0;
}

static AIC_RT_INLINE uint64_t aic_rt_map_hash_mark(int64_t hash) {
    return (uint64_t)hash <= AIC_RT_MAP_TAKEN ? AIC_RT_MAP_TAKEN + 1 : (uint64_t)hash;
}

/* Whether place `i` has a key and a value. */
static AIC_RT_INLINE int aic_rt_map_has_entry(const AicMapSlot* slot, size_t i) {
    return slot->hashes[i] > AIC_RT_MAP_TAKEN;
}

static AIC_RT_INLINE size_t aic_rt_map_home(const AicMapSlot* slot, uint64_t hash) {
    return (size_t)((hash * AIC_RT_MAP_SPREAD) >> slot->index_shift);
}

static AIC_RT_INLINE int aic_rt_map_keys_are_equal(
    const AicRtMapType* type,
    const void* left,
    const void* right
) {
    if (type->key_kind == AIC_RT_MAP_KEY_INT || type->key_kind == AIC_RT_MAP_KEY_UINT) {
        return *(const int64_t*)left == *(const int64_t*)right;
    }
    if (type->key_kind == AIC_RT_MAP_KEY_TEXT) {
        const AicString* a = (const AicString*)left;
        const AicString* b = (const AicString*)right;
        return a->len == b->len && (a->len <= 0 || aic_rt_is_same_text(a->ptr, b->ptr, (size_t)a->len));
    }
    return type->eq(left, right) != 0;
}

static int aic_rt_map_compare_keys(const AicRtMapType* type, const void* left, const void* right) {
    if (type->key_kind == AIC_RT_MAP_KEY_INT) {
        int64_t a = *(const int64_t*)left;
        int64_t b = *(const int64_t*)right;
        return (a > b) - (a < b);
    }
    if (type->key_kind == AIC_RT_MAP_KEY_UINT) {
        uint64_t a = *(const uint64_t*)left;
        uint64_t b = *(const uint64_t*)right;
        return (a > b) - (a < b);
    }
    if (type->key_kind == AIC_RT_MAP_KEY_TEXT) {
        const AicString* a = (const AicString*)left;
        const AicString* b = (const AicString*)right;
        return aic_rt_map_key_compare_raw(a->ptr, a->len, b->ptr, b->len);
    }
    int64_t order = type->cmp(left, right);
    return (order > 0) - (order < 0);
}

/* Zero means empty. Entry numbers run from 1 through cap, including
 * places left by removals. Rebuilding a table can change its width. */
static AIC_RT_INLINE size_t aic_rt_map_index_width(size_t cap) {
    return cap <= UINT16_MAX ? sizeof(uint16_t) : sizeof(uint32_t);
}

/* Read the width once per probe loop. The map stays locked throughout. */
typedef struct {
    void* cells;
    int narrow;
} AicMapIndex;

static AIC_RT_INLINE AicMapIndex aic_rt_map_index(const AicMapSlot* slot) {
    return (AicMapIndex){slot->index, aic_rt_map_index_width(slot->cap) == sizeof(uint16_t)};
}

static AIC_RT_INLINE uint32_t aic_rt_map_index_get(AicMapIndex index, size_t at) {
    if (index.narrow) {
        return ((const uint16_t*)index.cells)[at];
    }
    return ((const uint32_t*)index.cells)[at];
}

static AIC_RT_INLINE void aic_rt_map_index_set(AicMapIndex index, size_t at, uint32_t number) {
    if (index.narrow) {
        ((uint16_t*)index.cells)[at] = (uint16_t)number;
    } else {
        ((uint32_t*)index.cells)[at] = number;
    }
}

/* The number of the entry with this key, or -1. */
static AIC_RT_INLINE int64_t aic_rt_map_find(
    const AicMapSlot* slot,
    uint64_t hash,
    const void* key
) {
    const AicRtMapType* type = slot->type;
    if (slot->index == NULL) {
        for (size_t i = 0; i < slot->used; ++i) {
            if (slot->hashes[i] == hash &&
                aic_rt_map_keys_are_equal(type, aic_rt_map_key_at(slot, i), key)) {
                return (int64_t)i;
            }
        }
        return -1;
    }
    AicMapIndex index = aic_rt_map_index(slot);
    for (size_t at = aic_rt_map_home(slot, hash);; at = (at + 1) & slot->index_mask) {
        uint32_t number = aic_rt_map_index_get(index, at);
        if (number == 0) {
            return -1;
        }
        size_t i = (size_t)number - 1;
        if (slot->hashes[i] == hash &&
            aic_rt_map_keys_are_equal(type, aic_rt_map_key_at(slot, i), key)) {
            return (int64_t)i;
        }
    }
}

static AIC_RT_INLINE void aic_rt_map_index_add(AicMapSlot* slot, size_t i) {
    AicMapIndex index = aic_rt_map_index(slot);
    size_t at = aic_rt_map_home(slot, slot->hashes[i]);
    while (aic_rt_map_index_get(index, at) != 0) {
        at = (at + 1) & slot->index_mask;
    }
    aic_rt_map_index_set(index, at, (uint32_t)i + 1);
}

/* Takes entry `i` out of the index and closes the gap: a later number moves up
 * when the gap is on the way from its home. The number of a taken entry has no
 * home here. It can move or stay, because its place is not used again after this. */
static void aic_rt_map_index_remove(AicMapSlot* slot, size_t i) {
    size_t mask = slot->index_mask;
    AicMapIndex index = aic_rt_map_index(slot);
    size_t gap = aic_rt_map_home(slot, slot->hashes[i]);
    while (aic_rt_map_index_get(index, gap) != (uint32_t)i + 1) {
        gap = (gap + 1) & mask;
    }
    for (size_t at = (gap + 1) & mask;; at = (at + 1) & mask) {
        uint32_t number = aic_rt_map_index_get(index, at);
        if (number == 0) {
            break;
        }
        size_t home = aic_rt_map_home(slot, slot->hashes[number - 1]);
        if (((at - home) & mask) >= ((at - gap) & mask)) {
            aic_rt_map_index_set(index, gap, number);
            gap = at;
        }
    }
    aic_rt_map_index_set(index, gap, 0);
}

/* The places of the parts in the storage of a map. The entries come first: the block
 * has the alignment that they need. */
typedef struct {
    size_t hashes_at;
    size_t index_at;
    size_t index_len;
    size_t index_bytes;
} AicMapLayout;

static AicMapLayout aic_rt_map_layout(size_t cap, size_t entry_size) {
    AicMapLayout layout;
    layout.hashes_at = (cap * entry_size + 7) & ~(size_t)7;
    layout.index_at = layout.hashes_at + cap * sizeof(uint64_t);
    layout.index_len = cap > AIC_RT_MAP_SMALL ? cap * 2 : 0;
    layout.index_bytes = layout.index_len * aic_rt_map_index_width(cap);
    return layout;
}

/* Gives `to` a storage with second owners of the entries of `from`, which can be the
 * same map. Every entry keeps its number. This runs no code of the program. */
static void aic_rt_map_copy_storage(AicMapSlot* to, const AicMapSlot* from) {
    const AicRtMapType* type = from->type;
    size_t entry_size = (size_t)type->entry_size;
    AicMapLayout layout = aic_rt_map_layout(from->cap, entry_size);
    unsigned char* storage = (unsigned char*)malloc(layout.index_at + layout.index_bytes);
    uint64_t* hashes = (uint64_t*)(void*)(storage + layout.hashes_at);
    if (from->used > 0) {
        aic_rt_copy_value(storage, from->entries, from->used * entry_size);
        aic_rt_copy_value(hashes, from->hashes, from->used * sizeof(uint64_t));
    }
    for (size_t i = 0; (type->key_ops != NULL || type->value_ops != NULL) && i < from->used; ++i) {
        if (!aic_rt_map_has_entry(from, i)) {
            continue;
        }
        unsigned char* entry = storage + i * entry_size;
        if (type->key_ops != NULL) {
            type->key_ops->share(entry, aic_rt_map_key_at(from, i));
        }
        if (type->value_ops != NULL) {
            type->value_ops->share(entry + type->value_offset, aic_rt_map_value_at(from, i));
        }
    }
    void* index = NULL;
    if (layout.index_len > 0) {
        index = storage + layout.index_at;
        aic_rt_copy_value(index, from->index, layout.index_bytes);
    }
    to->entries = storage;
    to->hashes = hashes;
    to->index = index;
    to->index_mask = from->index_mask;
    to->index_shift = from->index_shift;
    to->len = from->len;
    to->used = from->used;
    to->cap = from->cap;
    to->users = NULL;
}

/* Moves the entries to new storage without the removed ones. At least a quarter
 * of it is free, so a map that gets and loses entries does this rarely. No other map
 * uses the old storage. */
static AIC_RT_NOINLINE void aic_rt_map_rebuild(AicMapSlot* slot) {
    size_t entry_size = (size_t)slot->type->entry_size;
    size_t cap = AIC_RT_MAP_SMALL;
    while (cap - cap / 4 <= slot->len) {
        /* Keep room for twice the capacity in the index, even with 32-bit size_t. */
        if (cap > (size_t)UINT32_MAX / 4) {
            aic_rt_out_of_memory(cap * 2, entry_size);
        }
        cap *= 2;
    }
    size_t limit = (SIZE_MAX / 2) / cap;
    size_t overhead = sizeof(uint64_t) + 2 * sizeof(uint32_t);
    if (limit < overhead || entry_size > limit - overhead) {
        aic_rt_out_of_memory(cap, entry_size);
    }
    AicMapLayout layout = aic_rt_map_layout(cap, entry_size);
    unsigned char* storage = (unsigned char*)malloc(layout.index_at + layout.index_bytes);
    AicMapSlot next;
    memset(&next, 0, sizeof(next));
    next.type = slot->type;
    next.entries = storage;
    next.hashes = (uint64_t*)(void*)(storage + layout.hashes_at);
    next.cap = cap;
    if (layout.index_len > 0) {
        next.index = storage + layout.index_at;
        next.index_mask = layout.index_len - 1;
        next.index_shift = 64;
        for (size_t len = layout.index_len; len > 1; len /= 2) {
            next.index_shift -= 1;
        }
        memset(next.index, 0, layout.index_bytes);
    }
    if (slot->len == slot->used && slot->len > 0) {
        aic_rt_copy_value(storage, slot->entries, slot->len * entry_size);
        aic_rt_copy_value(next.hashes, slot->hashes, slot->len * sizeof(uint64_t));
        next.used = slot->len;
    } else {
        for (size_t i = 0; i < slot->used; ++i) {
            if (aic_rt_map_has_entry(slot, i)) {
                aic_rt_copy_value(
                    storage + next.used * entry_size, aic_rt_map_key_at(slot, i), entry_size
                );
                next.hashes[next.used] = slot->hashes[i];
                next.used += 1;
            }
        }
    }
    if (next.index != NULL) {
        for (size_t i = 0; i < next.used; ++i) {
            aic_rt_map_index_add(&next, i);
        }
    }
    if (slot->entries != NULL) {
        aic_rt_count_as_reallocate(layout.index_at + layout.index_bytes, 0);
    }
    free(slot->entries);
    slot->entries = next.entries;
    slot->hashes = next.hashes;
    slot->index = next.index;
    slot->index_mask = next.index_mask;
    slot->index_shift = next.index_shift;
    slot->cap = next.cap;
    slot->used = next.used;
}

int64_t aic_rt_map_new(const AicRtMapType* type, int64_t* out_handle) {
    *out_handle = 0;
    /* A thread has a key hashed only after it made a map or got one. */
    (void)pthread_once(&aic_rt_map_seeds_once, aic_rt_map_seeds_init);
    AicMapSlot* slot = (AicMapSlot*)aic_rt_slot_take_spare(&aic_rt_maps, &aic_rt_map_spares);
    if (slot == NULL) {
        return 1;
    }
    /* A free slot has no entries: `aic_rt_map_close` took them out. */
    slot->type = type;
    slot->last_read = SIZE_MAX;
    atomic_store_explicit(&slot->shared, 0, memory_order_relaxed);
    *out_handle = aic_rt_slot_open(slot);
    return 0;
}

/* Moves the entries out of the map, which is empty then. */
static AicMapSlot aic_rt_map_take_all(AicMapSlot* slot) {
    AicMapSlot taken;
    memset(&taken, 0, sizeof(taken));
    if (slot->entries != NULL) {
        taken.type = slot->type;
        taken.entries = slot->entries;
        taken.hashes = slot->hashes;
        taken.used = slot->used;
        taken.users = slot->users;
        slot->changes += 1;
        slot->users = NULL;
        slot->entries = NULL;
        slot->hashes = NULL;
        slot->index = NULL;
        slot->len = 0;
        slot->used = 0;
        slot->cap = 0;
    }
    return taken;
}

/* Entries that no map has any more, from entry `next` on. */
typedef struct {
    const AicMapSlot* taken;
    size_t next;
} AicMapEntriesLeft;

/* A panic in a `drop` method ends this. The caller runs it again on its way out. */
static void aic_rt_map_entries_left_release(AicMapEntriesLeft* left) {
    const AicMapSlot* taken = left->taken;
    const AicRtMapType* type = taken->type;
    while (left->next < taken->used) {
        size_t i = left->next;
        left->next += 1;
        if (aic_rt_map_has_entry(taken, i)) {
            AIC_RT_OWN_ELEM(value, type->value_ops, aic_rt_map_value_at(taken, i));
            AIC_RT_OWN_ELEM(key, type->key_ops, aic_rt_map_key_at(taken, i));
        }
    }
}

static void aic_rt_map_entries_free(unsigned char** entries) {
    free(*entries);
}

static void aic_rt_map_storage_user_added(AicMapSlot* slot) {
    (void)atomic_fetch_add_explicit(slot->users, 1, memory_order_relaxed);
}

static int aic_rt_map_storage_user_is_last(const AicMapSlot* taken) {
    return atomic_fetch_sub_explicit(taken->users, 1, memory_order_acq_rel) == 1;
}

static void aic_rt_map_release_all(const AicMapSlot* taken) {
    if (taken->entries == NULL) {
        return;
    }
    if (taken->users != NULL) {
        if (!aic_rt_map_storage_user_is_last(taken)) {
            return;
        }
        free(taken->users);
    }
    unsigned char* entries AIC_RT_ON_EXIT(aic_rt_map_entries_free) = taken->entries;
    if (taken->type->key_ops != NULL || taken->type->value_ops != NULL) {
        AicMapEntriesLeft left AIC_RT_ON_EXIT(aic_rt_map_entries_left_release) = {taken, 0};
        aic_rt_map_entries_left_release(&left);
    }
}

static AIC_RT_NOINLINE void aic_rt_map_leave_storage(AicMapSlot* slot) {
    /* Only a map with this storage can add a user, and this one is locked. */
    if (atomic_load_explicit(slot->users, memory_order_acquire) == 1) {
        free(slot->users);
        slot->users = NULL;
        return;
    }
    AicMapSlot old;
    memset(&old, 0, sizeof(old));
    old.type = slot->type;
    old.entries = slot->entries;
    old.hashes = slot->hashes;
    old.used = slot->used;
    old.users = slot->users;
    aic_rt_map_copy_storage(slot, slot);
    /* The other maps can be gone by now. Each entry has an owner in the copy, so this
     * closes nothing and runs no code of the program. */
    aic_rt_map_release_all(&old);
}

/* Must come before each change of the entries. The numbers of the entries stay. */
static AIC_RT_INLINE void aic_rt_map_own_storage(AicMapSlot* slot) {
    if (slot->users != NULL) {
        aic_rt_map_leave_storage(slot);
    }
}

int64_t aic_rt_map_close(int64_t handle) {
    AicMapSlot* slot = (AicMapSlot*)aic_rt_slot_lock(&aic_rt_maps, handle);
    if (slot == NULL) {
        return 0;
    }
    AicMapSlot taken = aic_rt_map_take_all(slot);
    aic_rt_slot_close_locked(&aic_rt_maps, &aic_rt_map_spares, slot, handle);
    aic_rt_map_release_all(&taken);
    return 0;
}

void aic_rt_map_clear(int64_t handle) {
    AicMapSlot* slot = (AicMapSlot*)aic_rt_slot_lock(&aic_rt_maps, handle);
    if (slot == NULL) {
        return;
    }
    AicMapSlot taken = aic_rt_map_take_all(slot);
    aic_rt_slot_unlock(slot);
    aic_rt_map_release_all(&taken);
}

/* The maps that `aic_rt_map_expose` found inside of the map it works on. */
static _Thread_local struct {
    int is_running;
    int64_t* handles;
    size_t len;
    size_t cap;
} aic_rt_exposed_maps;

static void aic_rt_map_expose_entries(int64_t handle) {
    AIC_RT_USE_MAP(slot, handle);
    if (slot == NULL || atomic_load_explicit(&slot->shared, memory_order_relaxed)) {
        return;
    }
    /* First, because an entry can lead back to this map. */
    atomic_store_explicit(&slot->shared, 1, memory_order_relaxed);
    const AicRtMapType* type = slot->type;
    if (type->key_ops == NULL && type->value_ops == NULL) {
        return;
    }
    for (size_t i = 0; i < slot->used; ++i) {
        if (aic_rt_map_has_entry(slot, i)) {
            aic_rt_map_elem_expose(type->key_ops, aic_rt_map_key_at(slot, i));
            aic_rt_map_elem_expose(type->value_ops, aic_rt_map_value_at(slot, i));
        }
    }
}

static void aic_rt_map_expose_later(int64_t handle) {
    if (aic_rt_exposed_maps.len == aic_rt_exposed_maps.cap) {
        size_t next_cap = aic_rt_exposed_maps.cap == 0 ? 16 : aic_rt_exposed_maps.cap * 2;
        int64_t* grown = (int64_t*)aic_rt_sys_realloc(
            aic_rt_exposed_maps.handles,
            next_cap * sizeof(int64_t)
        );
        aic_rt_exposed_maps.handles = grown;
        aic_rt_exposed_maps.cap = next_cap;
    }
    aic_rt_exposed_maps.handles[aic_rt_exposed_maps.len++] = handle;
}

/* Another thread can get the map from now on. Generated code calls this before
 * the handle, or its number, can leave the thread.
 *
 * The walk through a value that leaves its thread comes here for each map in it.
 * A map inside of an entry waits until the outer one is done, so maps can hold
 * each other to any depth. Its handle stays open, because the entry owns it.
 *
 * This can run inside of a walk, also of one with AIC_RT_SEND. The entries are
 * then a part of that walk. AIC_RT_SHARE makes no copy, so it does not use the
 * table of copies, and no reference ends under the lock of the map. A step that
 * waits in the list of the walk runs after the map is unlocked. That is early
 * enough: no other thread has the map before the outermost walk is complete. */
void aic_rt_map_expose(int64_t handle) {
    if (aic_rt_map_is_shared(handle)) {
        return;
    }
    if (aic_rt_exposed_maps.is_running) {
        aic_rt_map_expose_later(handle);
        return;
    }
    aic_rt_exposed_maps.is_running = 1;
    aic_rt_map_expose_entries(handle);
    while (aic_rt_exposed_maps.len > 0) {
        aic_rt_map_expose_entries(aic_rt_exposed_maps.handles[--aic_rt_exposed_maps.len]);
    }
    aic_rt_sys_free(aic_rt_exposed_maps.handles);
    memset(&aic_rt_exposed_maps, 0, sizeof(aic_rt_exposed_maps));
}

static int aic_rt_map_elem_can_stay(const AicRtElemOps* ops) {
    return ops == NULL || ops->parts == 0;
}

/* Makes a new map with the entries of `slot`, for the thread that calls this. */
static int64_t aic_rt_map_new_fork(AicMapSlot* slot, AicMapSlot** out) {
    AicMapSlot* fork = (AicMapSlot*)aic_rt_slot_take_spare(&aic_rt_maps, &aic_rt_map_spares);
    if (fork == NULL) {
        aic_rt_out_of_memory(1, sizeof(AicMapSlot));
    }
    const AicRtMapType* type = slot->type;
    fork->type = type;
    fork->last_read = SIZE_MAX;
    atomic_store_explicit(&fork->shared, 0, memory_order_relaxed);
    *out = NULL;
    if (slot->entries == NULL) {
        return aic_rt_slot_open(fork);
    }
    if (!aic_rt_map_elem_can_stay(type->key_ops) || !aic_rt_map_elem_can_stay(type->value_ops)) {
        aic_rt_map_copy_storage(fork, slot);
        *out = fork;
        return aic_rt_slot_open(fork);
    }
    if (slot->users == NULL) {
        slot->users = (atomic_size_t*)malloc(sizeof(atomic_size_t));
        atomic_init(slot->users, 1);
    }
    aic_rt_map_storage_user_added(slot);
    fork->entries = slot->entries;
    fork->hashes = slot->hashes;
    fork->index = slot->index;
    fork->index_mask = slot->index_mask;
    fork->index_shift = slot->index_shift;
    fork->len = slot->len;
    fork->used = slot->used;
    fork->cap = slot->cap;
    fork->users = slot->users;
    return aic_rt_slot_open(fork);
}

/* A map of its own in place of the shared map `handle`, see "Maps with one storage".
 * Returns 0 when that map is closed. The caller keeps other threads away from the value
 * that has the map, so the maps in its entries stay as they are until the walk is
 * complete. */
static int64_t aic_rt_map_fork(int64_t handle) {
    int64_t result = 0;
    AicMapSlot* copied = NULL;
    {
        AIC_RT_USE_MAP(slot, handle);
        if (slot == NULL) {
            return 0;
        }
        result = aic_rt_map_new_fork(slot, &copied);
    }
    if (copied != NULL) {
        if (copied->used != copied->len) {
            /* The walk goes through all places. */
            aic_rt_map_rebuild(copied);
        }
        const AicRtMapType* type = copied->type;
        const AicRtElemOps* ops[2] = {type->key_ops, type->value_ops};
        for (int part = 0; part < 2; ++part) {
            if (ops[part] != NULL && (ops[part]->parts & AIC_RT_PART_MAP) != 0) {
                AicRtWalkWork work = {
                    copied->entries + (part == 0 ? 0 : type->value_offset),
                    (int64_t)copied->used,
                    (size_t)type->entry_size,
                    ops[part]->hand_over,
                    AIC_RT_FORK
                };
                aic_rt_walk(&work);
            }
        }
    }
    return result;
}

/* `slot` holds the handle of a map, see aic_rt_string_hand_over. */
void aic_rt_map_hand_over(void* slot, int64_t mode) {
    int64_t* place = (int64_t*)slot;
    int64_t handle = *place & ~AIC_RT_HANDLE_ALIAS;
    if (mode == AIC_RT_FORK) {
        int64_t fork = aic_rt_map_fork(handle);
        if (fork != 0) {
            *place = fork;
            /* The value was a second owner of the map, so this is not the last one. */
            (void)aic_rt_shared_owner_drop(handle, (AicRtOwnedFn)aic_rt_map_close);
        }
    } else if (mode != AIC_RT_OWN) {
        aic_rt_map_expose(handle);
    }
}

/* Moves the key and the value into a new entry. The map does not have the key. */
static AIC_RT_INLINE void aic_rt_map_add(
    AicMapSlot* slot,
    uint64_t hash,
    const void* key,
    const void* value
) {
    const AicRtMapType* type = slot->type;
    aic_rt_map_own_storage(slot);
    if (slot->used == slot->cap) {
        aic_rt_map_rebuild(slot);
    }
    size_t i = slot->used;
    unsigned char* entry = aic_rt_map_key_at(slot, i);
    aic_rt_map_copy(entry, key, type->key_size);
    aic_rt_map_copy(entry + type->value_offset, value, type->value_size);
    aic_rt_vec_elem_hold(type->key_ops, entry);
    aic_rt_vec_elem_hold(type->value_ops, entry + type->value_offset);
    slot->hashes[i] = hash;
    slot->used += 1;
    slot->len += 1;
    slot->changes += 1;
    if (slot->index != NULL) {
        aic_rt_map_index_add(slot, i);
    }
}

/* Returns 1 when the map took the key and the value, and 0 when the caller has
 * to release both: a known key stays, and `value` then holds the old value. */
static int aic_rt_map_put(
    const AicRtMapType* type,
    int64_t handle,
    uint64_t hash,
    void* key,
    void* value
) {
    AIC_RT_USE_MAP(slot, handle);
    if (slot == NULL || !aic_rt_map_has_type(slot, type)) {
        return 0;
    }
    /* A get followed by an insert often replaces the same value. Only remember
     * an index, never a pointer or the value. A removal, resize or intervening
     * write can leave any other key there. Check it under the ordinary lock.
     * The marked hash excludes deleted and temporarily taken entries. */
    size_t last = slot->last_read;
    int64_t found = type->key_kind == AIC_RT_MAP_KEY_TEXT && last < slot->used &&
            slot->hashes[last] == hash &&
            aic_rt_map_keys_are_equal(type, aic_rt_map_key_at(slot, last), key)
        ? (int64_t)last : aic_rt_map_find(slot, hash, key);
    if (found >= 0) {
        aic_rt_map_own_storage(slot);
        unsigned char* place = aic_rt_map_value_at(slot, (size_t)found);
        if (type->value_size == 8) {
            int64_t old = *(int64_t*)(void*)place;
            *(int64_t*)(void*)place = *(int64_t*)value;
            *(int64_t*)value = old;
        } else {
            aic_rt_swap(place, (unsigned char*)value, (size_t)type->value_size);
        }
        aic_rt_vec_elem_hold(type->value_ops, place);
        return 0;
    }
    aic_rt_map_add(slot, hash, key, value);
    return 1;
}

/* Takes over the key and the value in the two slots. */
void aic_rt_map_insert(
    const AicRtMapType* type,
    int64_t handle,
    int64_t hash,
    void* key,
    void* value
) {
    /* Only a thread that has the map alone sets the mark, so it cannot appear
     * between this look and the lock. */
    if ((type->key_ops != NULL || type->value_ops != NULL) && aic_rt_map_is_shared(handle)) {
        aic_rt_map_elem_expose(type->key_ops, key);
        aic_rt_map_elem_expose(type->value_ops, value);
    }
    AIC_RT_OWN_ELEM(owned_value, type->value_ops, value);
    AIC_RT_OWN_ELEM(owned_key, type->key_ops, key);
    if (aic_rt_map_put(type, handle, aic_rt_map_hash_mark(hash), key, value)) {
        owned_key.ops = NULL;
        owned_value.ops = NULL;
    }
}

static void aic_rt_map_no_value(const AicRtMapType* type, void* out_value) {
    if (type->value_size == 8) {
        memset(out_value, 0, 8);
    } else {
        memset(out_value, 0, (size_t)type->value_size);
    }
}

/* Returns 1 and writes the value, which the caller owns, or returns 0 and
 * writes zeros. */
int64_t aic_rt_map_get(
    const AicRtMapType* type,
    int64_t handle,
    int64_t hash,
    const void* key,
    void* out_value
) {
    AIC_RT_USE_MAP(slot, handle);
    int64_t found = -1;
    if (slot != NULL && aic_rt_map_has_type(slot, type)) {
        found = aic_rt_map_find(slot, aic_rt_map_hash_mark(hash), key);
        if (type->key_kind == AIC_RT_MAP_KEY_TEXT) {
            slot->last_read = (size_t)found;
        }
    }
    if (found < 0) {
        aic_rt_map_no_value(type, out_value);
        return 0;
    }
    aic_rt_map_elem_copy(
        type->value_ops,
        out_value,
        aic_rt_map_value_at(slot, (size_t)found),
        type->value_size,
        atomic_load_explicit(&slot->shared, memory_order_relaxed)
    );
    return 1;
}

/* As `aic_rt_map_get`, but the map stays the only owner of the value, and the result is 1.
 * When another thread can remove the entry, the caller gets an owner, and the result is 2. */
int64_t aic_rt_map_peek(
    const AicRtMapType* type,
    int64_t handle,
    int64_t hash,
    const void* key,
    void* out_value
) {
    AIC_RT_USE_MAP(slot, handle);
    int64_t found = -1;
    if (slot != NULL && aic_rt_map_has_type(slot, type)) {
        found = aic_rt_map_find(slot, aic_rt_map_hash_mark(hash), key);
        if (type->key_kind == AIC_RT_MAP_KEY_TEXT) {
            slot->last_read = (size_t)found;
        }
    }
    if (found < 0) {
        aic_rt_map_no_value(type, out_value);
        return 0;
    }
    void* value = aic_rt_map_value_at(slot, (size_t)found);
    if (atomic_load_explicit(&slot->shared, memory_order_relaxed) == 0) {
        aic_rt_map_copy(out_value, value, type->value_size);
        return 1;
    }
    aic_rt_map_elem_copy(type->value_ops, out_value, value, type->value_size, 1);
    return 2;
}

int64_t aic_rt_map_contains(
    const AicRtMapType* type,
    int64_t handle,
    int64_t hash,
    const void* key
) {
    AIC_RT_USE_MAP(slot, handle);
    return slot != NULL && aic_rt_map_has_type(slot, type) &&
        aic_rt_map_find(slot, aic_rt_map_hash_mark(hash), key) >= 0;
}

/*
 * `map.update` takes the value out of the map, calls the function of the program,
 * and puts the result into the same place. Between the two calls nobody else has
 * the value, so the program changes a list or a text without a copy.
 *
 * The entry has the mark AIC_RT_MAP_TAKEN then, and the index keeps its number.
 * So nothing else moves, and the second call does not search. When the function
 * panics, there is no second call: the key is not in the map any more, and the
 * next `aic_rt_map_rebuild` uses the place again.
 *
 * The function can reach the map in rare cases, for example through a
 * `ThreadLocal`. When it changed the entries, the second call is an `insert`.
 *
 * A shared map does not lose the entry, not even for a moment, because another
 * thread could look for it. There, `map.update` is a `get` and an `insert`.
 */
typedef struct {
    int64_t entry; /* the number of the entry, or one of the two below */
    int64_t changes; /* `changes` of the map */
} AicMapPlace;

/* The map does not have the key. */
#define AIC_RT_MAP_NEW_ENTRY (-1)
/* The place is not known: put the value into the map with `aic_rt_map_insert`. */
#define AIC_RT_MAP_NO_PLACE (-2)

/* Returns 1 when `out_value` has the value of the map. `out_key` has the key of the
 * map then, unless `place->entry` is AIC_RT_MAP_NO_PLACE. */
static int aic_rt_map_take_value(
    const AicRtMapType* type,
    int64_t handle,
    uint64_t hash,
    const void* key,
    void* out_key,
    void* out_value,
    AicMapPlace* place
) {
    *place = (AicMapPlace){AIC_RT_MAP_NO_PLACE, 0};
    AIC_RT_USE_MAP(slot, handle);
    if (slot == NULL || !aic_rt_map_has_type(slot, type)) {
        return 0;
    }
    int64_t found = aic_rt_map_find(slot, hash, key);
    if (atomic_load_explicit(&slot->shared, memory_order_relaxed)) {
        if (found >= 0) {
            unsigned char* value = aic_rt_map_value_at(slot, (size_t)found);
            aic_rt_map_elem_copy(type->value_ops, out_value, value, type->value_size, 1);
        }
        return found >= 0;
    }
    *place = (AicMapPlace){found, (int64_t)slot->changes};
    if (found < 0) {
        return 0;
    }
    aic_rt_map_own_storage(slot);
    const unsigned char* entry = aic_rt_map_key_at(slot, (size_t)found);
    aic_rt_map_copy(out_key, entry, type->key_size);
    aic_rt_map_copy(out_value, entry + type->value_offset, type->value_size);
    slot->hashes[found] = AIC_RT_MAP_TAKEN;
    slot->len -= 1;
    return 1;
}

/* The first half of `map.update`. It takes over `key` and `first`, and writes a key
 * and a value that the caller owns: the ones of the map, or `key` and `first`. */
void aic_rt_map_take(
    const AicRtMapType* type,
    int64_t handle,
    int64_t hash,
    void* key,
    void* first,
    void* out_key,
    void* out_value,
    AicMapPlace* place
) {
    AIC_RT_OWN_ELEM(result_value, NULL, out_value);
    AIC_RT_OWN_ELEM(result_key, NULL, out_key);
    {
        AIC_RT_OWN_ELEM(given_value, type->value_ops, first);
        AIC_RT_OWN_ELEM(given_key, type->key_ops, key);
        int found = aic_rt_map_take_value(
            type, handle, aic_rt_map_hash_mark(hash), key, out_key, out_value, place
        );
        if (!found) {
            aic_rt_map_copy(out_value, first, type->value_size);
            given_value.ops = NULL;
        }
        if (!found || place->entry == AIC_RT_MAP_NO_PLACE) {
            aic_rt_map_copy(out_key, key, type->key_size);
            given_key.ops = NULL;
        }
        /* A `drop` method of what nobody needs can panic here. Then the caller does not
         * get the results. */
        result_value.ops = type->value_ops;
        result_key.ops = type->key_ops;
    }
    result_key.ops = NULL;
    result_value.ops = NULL;
}

/* Returns 0 when `place` is not valid any more. */
static int aic_rt_map_put_at(
    int64_t handle,
    uint64_t hash,
    const void* key,
    const void* value,
    AicMapPlace place
) {
    if (place.entry == AIC_RT_MAP_NO_PLACE) {
        return 0;
    }
    AIC_RT_USE_MAP(slot, handle);
    if (slot == NULL || (int64_t)slot->changes != place.changes ||
        atomic_load_explicit(&slot->shared, memory_order_relaxed)) {
        return 0;
    }
    if (place.entry == AIC_RT_MAP_NEW_ENTRY) {
        aic_rt_map_add(slot, hash, key, value);
        return 1;
    }
    /* The entry still has the bytes of the key. Only their owner changes. No other map
     * uses the storage: aic_rt_map_take_value made it this map's own, and only a shared
     * map gets a fork. */
    const AicRtMapType* type = slot->type;
    unsigned char* entry_value = aic_rt_map_value_at(slot, (size_t)place.entry);
    aic_rt_map_copy(entry_value, value, type->value_size);
    aic_rt_vec_elem_hold(type->value_ops, entry_value);
    slot->hashes[place.entry] = hash;
    slot->len += 1;
    return 1;
}

/* The second half of `map.update`. It takes over the key and the value. `entry` and
 * `changes` are the place from `aic_rt_map_take`. */
void aic_rt_map_put_back(
    const AicRtMapType* type,
    int64_t handle,
    int64_t hash,
    void* key,
    void* value,
    int64_t entry,
    int64_t changes
) {
    AicMapPlace place = {entry, changes};
    if (!aic_rt_map_put_at(handle, aic_rt_map_hash_mark(hash), key, value, place)) {
        aic_rt_map_insert(type, handle, hash, key, value);
    }
}

/* Moves the entry with this key out of the map. */
static int aic_rt_map_take_entry(
    const AicRtMapType* type,
    int64_t handle,
    uint64_t hash,
    const void* key,
    void* out_entry
) {
    AIC_RT_USE_MAP(slot, handle);
    if (slot == NULL || !aic_rt_map_has_type(slot, type)) {
        return 0;
    }
    int64_t found = aic_rt_map_find(slot, hash, key);
    if (found < 0) {
        return 0;
    }
    aic_rt_map_own_storage(slot);
    size_t i = (size_t)found;
    aic_rt_copy_value(out_entry, aic_rt_map_key_at(slot, i), (size_t)type->entry_size);
    if (slot->index != NULL) {
        aic_rt_map_index_remove(slot, i);
    }
    slot->hashes[i] = AIC_RT_MAP_REMOVED;
    slot->len -= 1;
    slot->changes += 1;
    while (slot->used > 0 && slot->hashes[slot->used - 1] == AIC_RT_MAP_REMOVED) {
        slot->used -= 1;
    }
    return 1;
}

/* `scratch` has room for one entry. */
void aic_rt_map_remove(
    const AicRtMapType* type,
    int64_t handle,
    int64_t hash,
    const void* key,
    void* scratch
) {
    if (aic_rt_map_take_entry(type, handle, aic_rt_map_hash_mark(hash), key, scratch)) {
        AIC_RT_OWN_ELEM(value, type->value_ops, (unsigned char*)scratch + type->value_offset);
        AIC_RT_OWN_ELEM(removed_key, type->key_ops, scratch);
    }
}

int64_t aic_rt_map_size(int64_t handle, int64_t* out_size) {
    AIC_RT_USE_MAP(slot, handle);
    *out_size = slot == NULL ? 0 : (int64_t)slot->len;
    return slot == NULL;
}

static void aic_rt_map_merge(
    const AicMapSlot* slot,
    const uint32_t* from,
    uint32_t* to,
    size_t start,
    size_t middle,
    size_t end
) {
    size_t left = start;
    size_t right = middle;
    for (size_t at = start; at < end; ++at) {
        int takes_left = right >= end ||
            (left < middle &&
             aic_rt_map_compare_keys(
                 slot->type,
                 aic_rt_map_key_at(slot, from[left]),
                 aic_rt_map_key_at(slot, from[right])
             ) <= 0);
        to[at] = takes_left ? from[left++] : from[right++];
    }
}

static void aic_rt_map_order_free(uint32_t** order) {
    free(*order);
}

/* The numbers of the entries in the order of the map: ascending keys, or the
 * order in which the keys came when their type has no order. NULL for an empty
 * map. The caller frees the array. */
static uint32_t* aic_rt_map_sorted_order(const AicMapSlot* slot) {
    size_t len = slot->len;
    if (len == 0) {
        return NULL;
    }
    int has_order = slot->type->key_kind != AIC_RT_MAP_KEY_OTHER || slot->type->cmp != NULL;
    uint32_t* order = (uint32_t*)malloc((has_order ? 2 : 1) * len * sizeof(uint32_t));
    /* A comparison can panic. */
    uint32_t* unfinished AIC_RT_ON_EXIT(aic_rt_map_order_free) = order;
    size_t count = 0;
    int is_sorted = 1;
    for (size_t i = 0; i < slot->used; ++i) {
        if (!aic_rt_map_has_entry(slot, i)) {
            continue;
        }
        if (has_order && is_sorted && count > 0) {
            const void* previous = aic_rt_map_key_at(slot, order[count - 1]);
            const void* key = aic_rt_map_key_at(slot, i);
            is_sorted = aic_rt_map_compare_keys(slot->type, previous, key) <= 0;
        }
        order[count++] = (uint32_t)i;
    }
    if (is_sorted) {
        unfinished = NULL;
        return order;
    }
    uint32_t* from = order;
    uint32_t* to = order + len;
    for (size_t width = 1; width < len; width *= 2) {
        for (size_t start = 0; start < len; start += 2 * width) {
            size_t middle = len - start < width ? len : start + width;
            size_t end = len - middle < width ? len : middle + width;
            aic_rt_map_merge(slot, from, to, start, middle, end);
        }
        uint32_t* sorted = to;
        to = from;
        from = sorted;
    }
    if (from != order) {
        aic_rt_copy_value(order, from, len * sizeof(uint32_t));
    }
    unfinished = NULL;
    return order;
}

/* Writes a buffer for a `Vec` with the keys, the values or the entries. The
 * caller owns its elements. */
void aic_rt_map_items(
    const AicRtMapType* type,
    int64_t handle,
    int64_t part,
    unsigned char** out_ptr,
    int64_t* out_count
) {
    *out_ptr = NULL;
    *out_count = 0;
    AIC_RT_USE_MAP(slot, handle);
    if (slot == NULL || !aic_rt_map_has_type(slot, type) || slot->len == 0) {
        return;
    }
    size_t size = (size_t)(part == AIC_RT_MAP_KEYS ? type->key_size
        : part == AIC_RT_MAP_VALUES                ? type->value_size
                                                   : type->entry_size);
    uint32_t* order = aic_rt_map_sorted_order(slot);
    unsigned char* items = (unsigned char*)calloc(slot->len, size);
    int shared = atomic_load_explicit(&slot->shared, memory_order_relaxed);
    for (size_t at = 0; at < slot->len; ++at) {
        unsigned char* out = items + at * size;
        if (part != AIC_RT_MAP_VALUES) {
            void* key = aic_rt_map_key_at(slot, order[at]);
            aic_rt_map_elem_copy(type->key_ops, out, key, type->key_size, shared);
        }
        if (part != AIC_RT_MAP_KEYS) {
            void* value = aic_rt_map_value_at(slot, order[at]);
            unsigned char* place = out + (part == AIC_RT_MAP_VALUES ? 0 : type->value_offset);
            aic_rt_map_elem_copy(type->value_ops, place, value, type->value_size, shared);
            aic_rt_vec_elem_hold(type->value_ops, place);
        }
    }
    free(order);
    *out_ptr = items;
    *out_count = (int64_t)slot->len;
}

/* `Map[String, String]`. All programs share this type. */

static void aic_rt_map_text_retain(void* slot) {
    aic_rt_retain((void*)(uintptr_t)((AicString*)slot)->ptr);
}

static void aic_rt_map_text_release(void* slot) {
    aic_rt_release((void*)(uintptr_t)((AicString*)slot)->ptr, NULL);
}

static void aic_rt_map_text_share(void* dst, void* src) {
    *(AicString*)dst = *(const AicString*)src;
    aic_rt_map_text_retain(dst);
}

static const AicRtElemOps aic_rt_map_text_ops = {
    aic_rt_map_text_retain,
    aic_rt_map_text_release,
    aic_rt_map_text_share,
    aic_rt_string_hand_over,
    NULL,
    0,
    0,
};

const AicRtMapType aic_rt_map_strings = {
    0,
    AIC_RT_MAP_KEY_TEXT,
    sizeof(AicString),
    offsetof(AicMapEntryString, value_ptr),
    sizeof(AicString),
    sizeof(AicMapEntryString),
    &aic_rt_map_text_ops,
    &aic_rt_map_text_ops,
    NULL,
    NULL,
};

static void aic_rt_buffer_leave(AicBufferSlot** slot) {
    if (*slot != NULL) {
        aic_rt_slot_unlock(*slot);
        *slot = NULL;
    }
}

/* The same as AIC_RT_USE_MAP for a buffer. */
#define AIC_RT_USE_BUFFER(slot, handle) \
    AicBufferSlot* slot AIC_RT_ON_EXIT(aic_rt_buffer_leave) = \
        (AicBufferSlot*)aic_rt_slot_lock(&aic_rt_buffers, handle)

static int aic_rt_buffer_valid_slice(const char* ptr, int64_t len) {
    if (len < 0) {
        return 0;
    }
    if (len > 0 && ptr == NULL) {
        return 0;
    }
    return 1;
}

static int64_t aic_rt_buffer_read_span(
    AicBufferSlot* slot,
    size_t count,
    const unsigned char** out_data
) {
    if (out_data != NULL) {
        *out_data = NULL;
    }
    if (slot == NULL) {
        return 4;
    }
    if (count > SIZE_MAX - slot->pos) {
        return 1;
    }
    size_t end = slot->pos + count;
    if (end > slot->len) {
        return 1;
    }
    if (out_data != NULL) {
        *out_data = slot->data == NULL ? NULL : (slot->data + slot->pos);
    }
    slot->pos = end;
    return 0;
}

static int64_t aic_rt_buffer_write_span(
    AicBufferSlot* slot,
    size_t count,
    unsigned char** out_data
) {
    if (out_data != NULL) {
        *out_data = NULL;
    }
    if (slot == NULL) {
        return 4;
    }
    if (count > SIZE_MAX - slot->pos) {
        return 2;
    }
    size_t end = slot->pos + count;
    if (end > slot->cap) {
        if (!slot->growable) {
            return 2;
        }
        if (end > slot->max_cap) {
            return 2;
        }
        size_t next = slot->cap == 0 ? 1 : slot->cap;
        while (next < end) {
            if (next > slot->max_cap / 2) {
                next = slot->max_cap;
                break;
            }
            next *= 2;
        }
        if (next < end) {
            return 2;
        }
        unsigned char* grown = (unsigned char*)realloc(slot->data, next);
        if (next > slot->cap) {
            memset(grown + slot->cap, 0, next - slot->cap);
        }
        slot->data = grown;
        slot->cap = next;
    }
    if (count > 0 && slot->data == NULL) {
        return 2;
    }
    if (out_data != NULL) {
        *out_data = slot->data == NULL ? NULL : (slot->data + slot->pos);
    }
    slot->pos = end;
    if (slot->len < end) {
        slot->len = end;
    }
    return 0;
}

/* Opens a buffer that takes over `data`, or releases `data` and returns 4. */
static int64_t aic_rt_buffer_open(
    unsigned char* data,
    size_t len,
    size_t cap,
    size_t max_cap,
    int growable,
    int64_t* out_handle
) {
    AicBufferSlot* slot =
        (AicBufferSlot*)aic_rt_slot_take_spare(&aic_rt_buffers, &aic_rt_buffer_spares);
    if (slot == NULL) {
        free(data);
        return 4;
    }
    slot->data = data;
    slot->len = len;
    slot->cap = cap;
    slot->max_cap = max_cap;
    slot->pos = 0;
    slot->growable = growable;
    int64_t handle = aic_rt_slot_open(slot);
    if (out_handle != NULL) {
        *out_handle = handle;
    }
    return 0;
}

int64_t aic_rt_buffer_new(int64_t capacity, int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    if (capacity < 0) {
        return 4;
    }
    size_t cap = (size_t)capacity;
    unsigned char* data = NULL;
    if (cap > 0) {
        data = (unsigned char*)malloc(cap);
        memset(data, 0, cap);
    }

    return aic_rt_buffer_open(data, 0, cap, cap, 0, out_handle);
}

int64_t aic_rt_buffer_new_growable(int64_t initial_capacity, int64_t max_capacity, int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    if (initial_capacity < 0 || max_capacity < 0 || initial_capacity > max_capacity) {
        return 4;
    }
    size_t cap = (size_t)initial_capacity;
    size_t max_cap = (size_t)max_capacity;
    unsigned char* data = NULL;
    if (cap > 0) {
        /* The program chose the size, and it can handle the error. */
        data = (unsigned char*)aic_rt_try_malloc(cap);
        if (data == NULL) {
            return 4;
        }
        memset(data, 0, cap);
    }

    return aic_rt_buffer_open(data, 0, cap, max_cap, 1, out_handle);
}

int64_t aic_rt_buffer_from_bytes(
    const char* data_ptr,
    int64_t data_len,
    int64_t data_cap,
    int64_t* out_handle
) {
    (void)data_cap;
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    if (!aic_rt_buffer_valid_slice(data_ptr, data_len)) {
        return 4;
    }
    size_t len = (size_t)data_len;
    unsigned char* data = NULL;
    if (len > 0) {
        data = (unsigned char*)malloc(len);
        memcpy(data, data_ptr, len);
    }

    return aic_rt_buffer_open(data, len, len, len, 0, out_handle);
}

int64_t aic_rt_buffer_close(int64_t handle) {
    AicBufferSlot* slot = (AicBufferSlot*)aic_rt_slot_lock(&aic_rt_buffers, handle);
    if (slot != NULL) {
        free(slot->data);
        slot->data = NULL;
        aic_rt_slot_close_locked(&aic_rt_buffers, &aic_rt_buffer_spares, slot, handle);
    }
    return 0;
}

int64_t aic_rt_buffer_to_bytes(int64_t handle, char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    AIC_RT_USE_BUFFER(slot, handle);
    if (slot == NULL) {
        return 4;
    }
    char* out = aic_rt_copy_bytes((const char*)slot->data, slot->len);
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        if (slot->len > (size_t)INT64_MAX) {
            *out_len = 0;
            return 4;
        }
        *out_len = (int64_t)slot->len;
    }
    return 0;
}

int64_t aic_rt_buffer_position(int64_t handle, int64_t* out_pos) {
    if (out_pos != NULL) {
        *out_pos = 0;
    }
    AIC_RT_USE_BUFFER(slot, handle);
    if (slot == NULL) {
        return 4;
    }
    if (out_pos != NULL) {
        if (slot->pos > (size_t)INT64_MAX) {
            *out_pos = INT64_MAX;
        } else {
            *out_pos = (int64_t)slot->pos;
        }
    }
    return 0;
}

int64_t aic_rt_buffer_remaining(int64_t handle, int64_t* out_remaining) {
    if (out_remaining != NULL) {
        *out_remaining = 0;
    }
    AIC_RT_USE_BUFFER(slot, handle);
    if (slot == NULL) {
        return 4;
    }
    size_t remaining = slot->pos <= slot->len ? (slot->len - slot->pos) : 0;
    if (out_remaining != NULL) {
        if (remaining > (size_t)INT64_MAX) {
            *out_remaining = INT64_MAX;
        } else {
            *out_remaining = (int64_t)remaining;
        }
    }
    return 0;
}

int64_t aic_rt_buffer_seek(int64_t handle, int64_t position) {
    AIC_RT_USE_BUFFER(slot, handle);
    if (slot == NULL) {
        return 4;
    }
    if (position < 0) {
        return 4;
    }
    size_t pos = (size_t)position;
    if (pos > slot->len) {
        return 4;
    }
    slot->pos = pos;
    return 0;
}

int64_t aic_rt_buffer_reset(int64_t handle) {
    AIC_RT_USE_BUFFER(slot, handle);
    if (slot == NULL) {
        return 4;
    }
    slot->pos = 0;
    return 0;
}

int64_t aic_rt_buffer_read_u8(int64_t handle, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    AIC_RT_USE_BUFFER(slot, handle);
    const unsigned char* bytes = NULL;
    int64_t err = aic_rt_buffer_read_span(slot, 1, &bytes);
    if (err != 0) {
        return err;
    }
    if (out_value != NULL) {
        *out_value = (int64_t)bytes[0];
    }
    return 0;
}

int64_t aic_rt_buffer_read_i16_be(int64_t handle, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    AIC_RT_USE_BUFFER(slot, handle);
    const unsigned char* bytes = NULL;
    int64_t err = aic_rt_buffer_read_span(slot, 2, &bytes);
    if (err != 0) {
        return err;
    }
    uint16_t raw = ((uint16_t)bytes[0] << 8) | (uint16_t)bytes[1];
    if (out_value != NULL) {
        *out_value = (int64_t)(int16_t)raw;
    }
    return 0;
}

int64_t aic_rt_buffer_read_u16_be(int64_t handle, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    AIC_RT_USE_BUFFER(slot, handle);
    const unsigned char* bytes = NULL;
    int64_t err = aic_rt_buffer_read_span(slot, 2, &bytes);
    if (err != 0) {
        return err;
    }
    uint16_t raw = ((uint16_t)bytes[0] << 8) | (uint16_t)bytes[1];
    if (out_value != NULL) {
        *out_value = (int64_t)raw;
    }
    return 0;
}

int64_t aic_rt_buffer_read_i32_be(int64_t handle, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    AIC_RT_USE_BUFFER(slot, handle);
    const unsigned char* bytes = NULL;
    int64_t err = aic_rt_buffer_read_span(slot, 4, &bytes);
    if (err != 0) {
        return err;
    }
    uint32_t raw = ((uint32_t)bytes[0] << 24) |
        ((uint32_t)bytes[1] << 16) |
        ((uint32_t)bytes[2] << 8) |
        (uint32_t)bytes[3];
    if (out_value != NULL) {
        *out_value = (int64_t)(int32_t)raw;
    }
    return 0;
}

int64_t aic_rt_buffer_read_u32_be(int64_t handle, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    AIC_RT_USE_BUFFER(slot, handle);
    const unsigned char* bytes = NULL;
    int64_t err = aic_rt_buffer_read_span(slot, 4, &bytes);
    if (err != 0) {
        return err;
    }
    uint32_t raw = ((uint32_t)bytes[0] << 24) |
        ((uint32_t)bytes[1] << 16) |
        ((uint32_t)bytes[2] << 8) |
        (uint32_t)bytes[3];
    if (out_value != NULL) {
        *out_value = (int64_t)raw;
    }
    return 0;
}

int64_t aic_rt_buffer_read_i64_be(int64_t handle, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    AIC_RT_USE_BUFFER(slot, handle);
    const unsigned char* bytes = NULL;
    int64_t err = aic_rt_buffer_read_span(slot, 8, &bytes);
    if (err != 0) {
        return err;
    }
    uint64_t raw = ((uint64_t)bytes[0] << 56) |
        ((uint64_t)bytes[1] << 48) |
        ((uint64_t)bytes[2] << 40) |
        ((uint64_t)bytes[3] << 32) |
        ((uint64_t)bytes[4] << 24) |
        ((uint64_t)bytes[5] << 16) |
        ((uint64_t)bytes[6] << 8) |
        (uint64_t)bytes[7];
    if (out_value != NULL) {
        *out_value = (int64_t)(int64_t)raw;
    }
    return 0;
}

/* A `UInt64` has the bits of the `int64_t`, so every value fits. */
int64_t aic_rt_buffer_read_u64_be(int64_t handle, int64_t* out_value) {
    return aic_rt_buffer_read_i64_be(handle, out_value);
}

int64_t aic_rt_buffer_read_i16_le(int64_t handle, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    AIC_RT_USE_BUFFER(slot, handle);
    const unsigned char* bytes = NULL;
    int64_t err = aic_rt_buffer_read_span(slot, 2, &bytes);
    if (err != 0) {
        return err;
    }
    uint16_t raw = ((uint16_t)bytes[1] << 8) | (uint16_t)bytes[0];
    if (out_value != NULL) {
        *out_value = (int64_t)(int16_t)raw;
    }
    return 0;
}

int64_t aic_rt_buffer_read_u16_le(int64_t handle, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    AIC_RT_USE_BUFFER(slot, handle);
    const unsigned char* bytes = NULL;
    int64_t err = aic_rt_buffer_read_span(slot, 2, &bytes);
    if (err != 0) {
        return err;
    }
    uint16_t raw = ((uint16_t)bytes[1] << 8) | (uint16_t)bytes[0];
    if (out_value != NULL) {
        *out_value = (int64_t)raw;
    }
    return 0;
}

int64_t aic_rt_buffer_read_i32_le(int64_t handle, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    AIC_RT_USE_BUFFER(slot, handle);
    const unsigned char* bytes = NULL;
    int64_t err = aic_rt_buffer_read_span(slot, 4, &bytes);
    if (err != 0) {
        return err;
    }
    uint32_t raw = ((uint32_t)bytes[3] << 24) |
        ((uint32_t)bytes[2] << 16) |
        ((uint32_t)bytes[1] << 8) |
        (uint32_t)bytes[0];
    if (out_value != NULL) {
        *out_value = (int64_t)(int32_t)raw;
    }
    return 0;
}

int64_t aic_rt_buffer_read_u32_le(int64_t handle, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    AIC_RT_USE_BUFFER(slot, handle);
    const unsigned char* bytes = NULL;
    int64_t err = aic_rt_buffer_read_span(slot, 4, &bytes);
    if (err != 0) {
        return err;
    }
    uint32_t raw = ((uint32_t)bytes[3] << 24) |
        ((uint32_t)bytes[2] << 16) |
        ((uint32_t)bytes[1] << 8) |
        (uint32_t)bytes[0];
    if (out_value != NULL) {
        *out_value = (int64_t)raw;
    }
    return 0;
}

int64_t aic_rt_buffer_read_i64_le(int64_t handle, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    AIC_RT_USE_BUFFER(slot, handle);
    const unsigned char* bytes = NULL;
    int64_t err = aic_rt_buffer_read_span(slot, 8, &bytes);
    if (err != 0) {
        return err;
    }
    uint64_t raw = ((uint64_t)bytes[7] << 56) |
        ((uint64_t)bytes[6] << 48) |
        ((uint64_t)bytes[5] << 40) |
        ((uint64_t)bytes[4] << 32) |
        ((uint64_t)bytes[3] << 24) |
        ((uint64_t)bytes[2] << 16) |
        ((uint64_t)bytes[1] << 8) |
        (uint64_t)bytes[0];
    if (out_value != NULL) {
        *out_value = (int64_t)(int64_t)raw;
    }
    return 0;
}

int64_t aic_rt_buffer_read_u64_le(int64_t handle, int64_t* out_value) {
    return aic_rt_buffer_read_i64_le(handle, out_value);
}

int64_t aic_rt_buffer_read_bytes(int64_t handle, int64_t count, char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (count < 0) {
        return 4;
    }
    size_t needed = (size_t)count;
    AIC_RT_USE_BUFFER(slot, handle);
    const unsigned char* bytes = NULL;
    int64_t err = aic_rt_buffer_read_span(slot, needed, &bytes);
    if (err != 0) {
        return err;
    }
    char* out = aic_rt_copy_bytes((const char*)bytes, needed);
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        *out_len = count;
    }
    return 0;
}

int64_t aic_rt_buffer_read_cstring(int64_t handle, char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    AIC_RT_USE_BUFFER(slot, handle);
    if (slot == NULL) {
        return 4;
    }
    size_t cursor = slot->pos;
    while (cursor < slot->len && slot->data[cursor] != 0) {
        cursor += 1;
    }
    if (cursor >= slot->len) {
        return 1;
    }
    size_t text_len = cursor - slot->pos;
    const char* start = (const char*)(slot->data + slot->pos);
    if (!aic_rt_string_utf8_is_valid(start, text_len)) {
        return 3;
    }
    char* out = aic_rt_copy_bytes(start, text_len);
    slot->pos = cursor + 1;
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        if (text_len > (size_t)INT64_MAX) {
            *out_len = 0;
            return 4;
        }
        *out_len = (int64_t)text_len;
    }
    return 0;
}

int64_t aic_rt_buffer_read_length_prefixed(int64_t handle, char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    AIC_RT_USE_BUFFER(slot, handle);
    if (slot == NULL) {
        return 4;
    }
    if (slot->pos > SIZE_MAX - 4 || slot->pos + 4 > slot->len) {
        return 1;
    }
    const unsigned char* bytes = slot->data + slot->pos;
    uint32_t raw = ((uint32_t)bytes[0] << 24) |
        ((uint32_t)bytes[1] << 16) |
        ((uint32_t)bytes[2] << 8) |
        (uint32_t)bytes[3];
    int32_t signed_len = (int32_t)raw;
    if (signed_len < 0) {
        return 4;
    }
    size_t payload_len = (size_t)signed_len;
    if (slot->pos + 4 > SIZE_MAX - payload_len) {
        return 1;
    }
    size_t payload_start = slot->pos + 4;
    size_t payload_end = payload_start + payload_len;
    if (payload_end > slot->len) {
        return 1;
    }
    char* out = aic_rt_copy_bytes((const char*)(slot->data + payload_start), payload_len);
    slot->pos = payload_end;
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        if (payload_len > (size_t)INT64_MAX) {
            *out_len = 0;
            return 4;
        }
        *out_len = (int64_t)payload_len;
    }
    return 0;
}

int64_t aic_rt_buffer_write_u8(int64_t handle, int64_t value) {
    if (value < 0 || value > 255) {
        return 4;
    }
    AIC_RT_USE_BUFFER(slot, handle);
    unsigned char* out = NULL;
    int64_t err = aic_rt_buffer_write_span(slot, 1, &out);
    if (err != 0) {
        return err;
    }
    out[0] = (unsigned char)value;
    return 0;
}

int64_t aic_rt_buffer_write_i16_be(int64_t handle, int64_t value) {
    if (value < (int64_t)INT16_MIN || value > (int64_t)INT16_MAX) {
        return 4;
    }
    uint16_t raw = (uint16_t)(int16_t)value;
    unsigned char bytes[2];
    bytes[0] = (unsigned char)((raw >> 8) & 0xFFu);
    bytes[1] = (unsigned char)(raw & 0xFFu);
    AIC_RT_USE_BUFFER(slot, handle);
    unsigned char* out = NULL;
    int64_t err = aic_rt_buffer_write_span(slot, 2, &out);
    if (err != 0) {
        return err;
    }
    memcpy(out, bytes, 2);
    return 0;
}

static int64_t aic_rt_buffer_put_u16_be(AicBufferSlot* slot, int64_t value) {
    if (value < 0 || value > 65535) {
        return 4;
    }
    uint16_t raw = (uint16_t)value;
    unsigned char bytes[2];
    bytes[0] = (unsigned char)((raw >> 8) & 0xFFu);
    bytes[1] = (unsigned char)(raw & 0xFFu);
    unsigned char* out = NULL;
    int64_t err = aic_rt_buffer_write_span(slot, 2, &out);
    if (err != 0) {
        return err;
    }
    memcpy(out, bytes, 2);
    return 0;
}

int64_t aic_rt_buffer_write_u16_be(int64_t handle, int64_t value) {
    AIC_RT_USE_BUFFER(slot, handle);
    return aic_rt_buffer_put_u16_be(slot, value);
}

int64_t aic_rt_buffer_write_i32_be(int64_t handle, int64_t value) {
    if (value < (int64_t)INT32_MIN || value > (int64_t)INT32_MAX) {
        return 4;
    }
    uint32_t raw = (uint32_t)(int32_t)value;
    unsigned char bytes[4];
    bytes[0] = (unsigned char)((raw >> 24) & 0xFFu);
    bytes[1] = (unsigned char)((raw >> 16) & 0xFFu);
    bytes[2] = (unsigned char)((raw >> 8) & 0xFFu);
    bytes[3] = (unsigned char)(raw & 0xFFu);
    AIC_RT_USE_BUFFER(slot, handle);
    unsigned char* out = NULL;
    int64_t err = aic_rt_buffer_write_span(slot, 4, &out);
    if (err != 0) {
        return err;
    }
    memcpy(out, bytes, 4);
    return 0;
}

static int64_t aic_rt_buffer_put_u32_be(AicBufferSlot* slot, int64_t value) {
    if (value < 0 || (uint64_t)value > (uint64_t)UINT32_MAX) {
        return 4;
    }
    uint32_t raw = (uint32_t)value;
    unsigned char bytes[4];
    bytes[0] = (unsigned char)((raw >> 24) & 0xFFu);
    bytes[1] = (unsigned char)((raw >> 16) & 0xFFu);
    bytes[2] = (unsigned char)((raw >> 8) & 0xFFu);
    bytes[3] = (unsigned char)(raw & 0xFFu);
    unsigned char* out = NULL;
    int64_t err = aic_rt_buffer_write_span(slot, 4, &out);
    if (err != 0) {
        return err;
    }
    memcpy(out, bytes, 4);
    return 0;
}

int64_t aic_rt_buffer_write_u32_be(int64_t handle, int64_t value) {
    AIC_RT_USE_BUFFER(slot, handle);
    return aic_rt_buffer_put_u32_be(slot, value);
}

/* The bits of an `Int64` or a `UInt64`. */
static int64_t aic_rt_buffer_put_64_be(AicBufferSlot* slot, int64_t value) {
    uint64_t raw = (uint64_t)value;
    unsigned char bytes[8];
    bytes[0] = (unsigned char)((raw >> 56) & 0xFFu);
    bytes[1] = (unsigned char)((raw >> 48) & 0xFFu);
    bytes[2] = (unsigned char)((raw >> 40) & 0xFFu);
    bytes[3] = (unsigned char)((raw >> 32) & 0xFFu);
    bytes[4] = (unsigned char)((raw >> 24) & 0xFFu);
    bytes[5] = (unsigned char)((raw >> 16) & 0xFFu);
    bytes[6] = (unsigned char)((raw >> 8) & 0xFFu);
    bytes[7] = (unsigned char)(raw & 0xFFu);
    unsigned char* out = NULL;
    int64_t err = aic_rt_buffer_write_span(slot, 8, &out);
    if (err != 0) {
        return err;
    }
    memcpy(out, bytes, 8);
    return 0;
}

int64_t aic_rt_buffer_write_i64_be(int64_t handle, int64_t value) {
    AIC_RT_USE_BUFFER(slot, handle);
    return aic_rt_buffer_put_64_be(slot, value);
}

int64_t aic_rt_buffer_write_u64_be(int64_t handle, int64_t value) {
    AIC_RT_USE_BUFFER(slot, handle);
    return aic_rt_buffer_put_64_be(slot, value);
}

int64_t aic_rt_buffer_write_i16_le(int64_t handle, int64_t value) {
    if (value < (int64_t)INT16_MIN || value > (int64_t)INT16_MAX) {
        return 4;
    }
    uint16_t raw = (uint16_t)(int16_t)value;
    unsigned char bytes[2];
    bytes[0] = (unsigned char)(raw & 0xFFu);
    bytes[1] = (unsigned char)((raw >> 8) & 0xFFu);
    AIC_RT_USE_BUFFER(slot, handle);
    unsigned char* out = NULL;
    int64_t err = aic_rt_buffer_write_span(slot, 2, &out);
    if (err != 0) {
        return err;
    }
    memcpy(out, bytes, 2);
    return 0;
}

static int64_t aic_rt_buffer_put_u16_le(AicBufferSlot* slot, int64_t value) {
    if (value < 0 || value > 65535) {
        return 4;
    }
    uint16_t raw = (uint16_t)value;
    unsigned char bytes[2];
    bytes[0] = (unsigned char)(raw & 0xFFu);
    bytes[1] = (unsigned char)((raw >> 8) & 0xFFu);
    unsigned char* out = NULL;
    int64_t err = aic_rt_buffer_write_span(slot, 2, &out);
    if (err != 0) {
        return err;
    }
    memcpy(out, bytes, 2);
    return 0;
}

int64_t aic_rt_buffer_write_u16_le(int64_t handle, int64_t value) {
    AIC_RT_USE_BUFFER(slot, handle);
    return aic_rt_buffer_put_u16_le(slot, value);
}

int64_t aic_rt_buffer_write_i32_le(int64_t handle, int64_t value) {
    if (value < (int64_t)INT32_MIN || value > (int64_t)INT32_MAX) {
        return 4;
    }
    uint32_t raw = (uint32_t)(int32_t)value;
    unsigned char bytes[4];
    bytes[0] = (unsigned char)(raw & 0xFFu);
    bytes[1] = (unsigned char)((raw >> 8) & 0xFFu);
    bytes[2] = (unsigned char)((raw >> 16) & 0xFFu);
    bytes[3] = (unsigned char)((raw >> 24) & 0xFFu);
    AIC_RT_USE_BUFFER(slot, handle);
    unsigned char* out = NULL;
    int64_t err = aic_rt_buffer_write_span(slot, 4, &out);
    if (err != 0) {
        return err;
    }
    memcpy(out, bytes, 4);
    return 0;
}

static int64_t aic_rt_buffer_put_u32_le(AicBufferSlot* slot, int64_t value) {
    if (value < 0 || (uint64_t)value > (uint64_t)UINT32_MAX) {
        return 4;
    }
    uint32_t raw = (uint32_t)value;
    unsigned char bytes[4];
    bytes[0] = (unsigned char)(raw & 0xFFu);
    bytes[1] = (unsigned char)((raw >> 8) & 0xFFu);
    bytes[2] = (unsigned char)((raw >> 16) & 0xFFu);
    bytes[3] = (unsigned char)((raw >> 24) & 0xFFu);
    unsigned char* out = NULL;
    int64_t err = aic_rt_buffer_write_span(slot, 4, &out);
    if (err != 0) {
        return err;
    }
    memcpy(out, bytes, 4);
    return 0;
}

int64_t aic_rt_buffer_write_u32_le(int64_t handle, int64_t value) {
    AIC_RT_USE_BUFFER(slot, handle);
    return aic_rt_buffer_put_u32_le(slot, value);
}

static int64_t aic_rt_buffer_put_64_le(AicBufferSlot* slot, int64_t value) {
    uint64_t raw = (uint64_t)value;
    unsigned char bytes[8];
    bytes[0] = (unsigned char)(raw & 0xFFu);
    bytes[1] = (unsigned char)((raw >> 8) & 0xFFu);
    bytes[2] = (unsigned char)((raw >> 16) & 0xFFu);
    bytes[3] = (unsigned char)((raw >> 24) & 0xFFu);
    bytes[4] = (unsigned char)((raw >> 32) & 0xFFu);
    bytes[5] = (unsigned char)((raw >> 40) & 0xFFu);
    bytes[6] = (unsigned char)((raw >> 48) & 0xFFu);
    bytes[7] = (unsigned char)((raw >> 56) & 0xFFu);
    unsigned char* out = NULL;
    int64_t err = aic_rt_buffer_write_span(slot, 8, &out);
    if (err != 0) {
        return err;
    }
    memcpy(out, bytes, 8);
    return 0;
}

int64_t aic_rt_buffer_write_i64_le(int64_t handle, int64_t value) {
    AIC_RT_USE_BUFFER(slot, handle);
    return aic_rt_buffer_put_64_le(slot, value);
}

int64_t aic_rt_buffer_write_u64_le(int64_t handle, int64_t value) {
    AIC_RT_USE_BUFFER(slot, handle);
    return aic_rt_buffer_put_64_le(slot, value);
}

int64_t aic_rt_buffer_write_bytes(int64_t handle, const char* data_ptr, int64_t data_len, int64_t data_cap) {
    (void)data_cap;
    if (!aic_rt_buffer_valid_slice(data_ptr, data_len)) {
        return 4;
    }
    size_t len = (size_t)data_len;
    AIC_RT_USE_BUFFER(slot, handle);
    unsigned char* out = NULL;
    int64_t err = aic_rt_buffer_write_span(slot, len, &out);
    if (err != 0) {
        return err;
    }
    if (len > 0) {
        memcpy(out, data_ptr, len);
    }
    return 0;
}

int64_t aic_rt_buffer_write_cstring(int64_t handle, const char* s_ptr, int64_t s_len, int64_t s_cap) {
    (void)s_cap;
    if (!aic_rt_buffer_valid_slice(s_ptr, s_len)) {
        return 4;
    }
    size_t text_len = (size_t)s_len;
    if (text_len == SIZE_MAX) {
        return 2;
    }
    size_t total = text_len + 1;
    AIC_RT_USE_BUFFER(slot, handle);
    unsigned char* out = NULL;
    int64_t err = aic_rt_buffer_write_span(slot, total, &out);
    if (err != 0) {
        return err;
    }
    if (text_len > 0) {
        memcpy(out, s_ptr, text_len);
    }
    out[text_len] = 0;
    return 0;
}

int64_t aic_rt_buffer_write_string_prefixed(int64_t handle, const char* s_ptr, int64_t s_len, int64_t s_cap) {
    (void)s_cap;
    if (!aic_rt_buffer_valid_slice(s_ptr, s_len)) {
        return 4;
    }
    if (s_len < 0 || s_len > (int64_t)INT32_MAX) {
        return 4;
    }
    size_t text_len = (size_t)s_len;
    if (text_len > SIZE_MAX - 4) {
        return 2;
    }
    size_t total = text_len + 4;
    AIC_RT_USE_BUFFER(slot, handle);
    unsigned char* out = NULL;
    int64_t err = aic_rt_buffer_write_span(slot, total, &out);
    if (err != 0) {
        return err;
    }
    uint32_t raw = (uint32_t)(int32_t)s_len;
    out[0] = (unsigned char)((raw >> 24) & 0xFFu);
    out[1] = (unsigned char)((raw >> 16) & 0xFFu);
    out[2] = (unsigned char)((raw >> 8) & 0xFFu);
    out[3] = (unsigned char)(raw & 0xFFu);
    if (text_len > 0) {
        memcpy(out + 4, s_ptr, text_len);
    }
    return 0;
}

int64_t aic_rt_buffer_patch_u16_be(int64_t handle, int64_t offset, int64_t value) {
    AIC_RT_USE_BUFFER(slot, handle);
    if (slot == NULL || offset < 0) {
        return 4;
    }
    size_t target = (size_t)offset;
    if (target > slot->len) {
        return 4;
    }
    size_t saved_pos = slot->pos;
    slot->pos = target;
    int64_t err = aic_rt_buffer_put_u16_be(slot, value);
    slot->pos = saved_pos;
    return err;
}

int64_t aic_rt_buffer_patch_u32_be(int64_t handle, int64_t offset, int64_t value) {
    AIC_RT_USE_BUFFER(slot, handle);
    if (slot == NULL || offset < 0) {
        return 4;
    }
    size_t target = (size_t)offset;
    if (target > slot->len) {
        return 4;
    }
    size_t saved_pos = slot->pos;
    slot->pos = target;
    int64_t err = aic_rt_buffer_put_u32_be(slot, value);
    slot->pos = saved_pos;
    return err;
}

int64_t aic_rt_buffer_patch_u64_be(int64_t handle, int64_t offset, int64_t value) {
    AIC_RT_USE_BUFFER(slot, handle);
    if (slot == NULL || offset < 0) {
        return 4;
    }
    size_t target = (size_t)offset;
    if (target > slot->len) {
        return 4;
    }
    size_t saved_pos = slot->pos;
    slot->pos = target;
    int64_t err = aic_rt_buffer_put_64_be(slot, value);
    slot->pos = saved_pos;
    return err;
}

int64_t aic_rt_buffer_patch_u16_le(int64_t handle, int64_t offset, int64_t value) {
    AIC_RT_USE_BUFFER(slot, handle);
    if (slot == NULL || offset < 0) {
        return 4;
    }
    size_t target = (size_t)offset;
    if (target > slot->len) {
        return 4;
    }
    size_t saved_pos = slot->pos;
    slot->pos = target;
    int64_t err = aic_rt_buffer_put_u16_le(slot, value);
    slot->pos = saved_pos;
    return err;
}

int64_t aic_rt_buffer_patch_u32_le(int64_t handle, int64_t offset, int64_t value) {
    AIC_RT_USE_BUFFER(slot, handle);
    if (slot == NULL || offset < 0) {
        return 4;
    }
    size_t target = (size_t)offset;
    if (target > slot->len) {
        return 4;
    }
    size_t saved_pos = slot->pos;
    slot->pos = target;
    int64_t err = aic_rt_buffer_put_u32_le(slot, value);
    slot->pos = saved_pos;
    return err;
}

int64_t aic_rt_buffer_patch_u64_le(int64_t handle, int64_t offset, int64_t value) {
    AIC_RT_USE_BUFFER(slot, handle);
    if (slot == NULL || offset < 0) {
        return 4;
    }
    size_t target = (size_t)offset;
    if (target > slot->len) {
        return 4;
    }
    size_t saved_pos = slot->pos;
    slot->pos = target;
    int64_t err = aic_rt_buffer_put_64_le(slot, value);
    slot->pos = saved_pos;
    return err;
}

static int64_t aic_rt_math_float_to_int(double value) {
    if (isnan(value)) {
        return 0;
    }
    if (value >= (double)INT64_MAX) {
        return INT64_MAX;
    }
    if (value <= (double)INT64_MIN) {
        return INT64_MIN;
    }
    return (int64_t)value;
}

int64_t aic_rt_math_abs(int64_t x) {
    if (x == INT64_MIN) {
        return INT64_MIN;
    }
    return x < 0 ? -x : x;
}

double aic_rt_math_abs_float(double x) {
    return fabs(x);
}

double aic_rt_math_pow(double base, double exp) {
    return pow(base, exp);
}

double aic_rt_math_sqrt(double x) {
    return sqrt(x);
}

int64_t aic_rt_math_floor(double x) {
    return aic_rt_math_float_to_int(floor(x));
}

int64_t aic_rt_math_ceil(double x) {
    return aic_rt_math_float_to_int(ceil(x));
}

int64_t aic_rt_math_round(double x) {
    return aic_rt_math_float_to_int(round(x));
}

double aic_rt_math_log(double x) {
    return log(x);
}

double aic_rt_math_sin(double x) {
    return sin(x);
}

double aic_rt_math_cos(double x) {
    return cos(x);
}

double aic_rt_math_tan(double x) {
    return tan(x);
}

double aic_rt_math_asin(double x) {
    return asin(x);
}

double aic_rt_math_acos(double x) {
    return acos(x);
}

double aic_rt_math_atan(double x) {
    return atan(x);
}

double aic_rt_math_sinh(double x) {
    return sinh(x);
}

double aic_rt_math_cosh(double x) {
    return cosh(x);
}

double aic_rt_math_tanh(double x) {
    return tanh(x);
}

double aic_rt_math_asinh(double x) {
    return asinh(x);
}

double aic_rt_math_acosh(double x) {
    return acosh(x);
}

double aic_rt_math_atanh(double x) {
    return atanh(x);
}

double aic_rt_math_expm1(double x) {
    return expm1(x);
}

double aic_rt_math_log1p(double x) {
    return log1p(x);
}

double aic_rt_math_exp(double x) {
    return exp(x);
}

double aic_rt_math_log10(double x) {
    return log10(x);
}

double aic_rt_math_log2(double x) {
    return log2(x);
}

double aic_rt_math_cbrt(double x) {
    return cbrt(x);
}

double aic_rt_math_trunc(double x) {
    return trunc(x);
}

double aic_rt_math_floor_float(double x) {
    return floor(x);
}

double aic_rt_math_ceil_float(double x) {
    return ceil(x);
}

double aic_rt_math_round_float(double x) {
    return round(x);
}

double aic_rt_math_atan2(double y, double x) {
    return atan2(y, x);
}

double aic_rt_math_hypot(double x, double y) {
    return hypot(x, y);
}

double aic_rt_math_rem(double x, double y) {
    return fmod(x, y);
}

#if defined(__linux__) && defined(__SIZEOF_INT128__)
/* On some processors LLVM calls this function for a checked `Int128` product. It is in the
 * library of LLVM, and not in that of GCC, which Linux systems link. Unsigned products need
 * no function. No LLVM IR names it, so `used` brings it into a release build, which takes
 * only a part of the runtime. The linker removes it when nothing calls it. */
__attribute__((weak, used)) __int128 __muloti4(__int128 a, __int128 b, int* overflow) {
    unsigned __int128 left = a < 0 ? -(unsigned __int128)a : (unsigned __int128)a;
    unsigned __int128 right = b < 0 ? -(unsigned __int128)b : (unsigned __int128)b;
    unsigned __int128 product = 0;
    int too_large = __builtin_mul_overflow(left, right, &product);
    int negative = (a < 0) != (b < 0);
    unsigned __int128 limit = ((unsigned __int128)1 << 127) - (negative ? 0 : 1);
    *overflow = too_large || product > limit;
    return (__int128)(negative ? -product : product);
}
#endif

int64_t aic_rt_string_is_valid_utf8(const char* data_ptr, int64_t data_len, int64_t data_cap) {
    if (!aic_rt_string_slice_valid_cap(data_ptr, data_len, data_cap)) {
        return 0;
    }
    return aic_rt_string_utf8_is_valid(data_ptr, (size_t)data_len) ? 1 : 0;
}

int64_t aic_rt_string_is_ascii(const char* data_ptr, int64_t data_len, int64_t data_cap) {
    if (!aic_rt_string_slice_valid_cap(data_ptr, data_len, data_cap)) {
        return 0;
    }
    size_t n = (size_t)data_len;
    return aic_rt_string_ascii_prefix(data_ptr, n) == n ? 1 : 0;
}

void aic_rt_string_bytes_to_string_lossy(
    const char* data_ptr,
    int64_t data_len,
    int64_t data_cap,
    char** out_ptr,
    int64_t* out_len
) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (!aic_rt_string_slice_valid_cap(data_ptr, data_len, data_cap)) {
        aic_rt_string_runtime_panic("bytes_to_string_lossy", "INVALID_INPUT", "invalid-byte-slice");
        return;
    }

    size_t n = (size_t)data_len;
    if (n == 0) {
        aic_rt_write_empty_string_out(out_ptr, out_len);
        return;
    }
    if (aic_rt_string_utf8_is_valid(data_ptr, n)) {
        aic_rt_write_text_out(out_ptr, out_len, aic_rt_copy_bytes(data_ptr, n), n);
        return;
    }
    if (n > (SIZE_MAX - 1) / 3) {
        aic_rt_string_runtime_panic("bytes_to_string_lossy", "OVERFLOW", "replacement-buffer-overflow");
        return;
    }

    size_t cap = n * 3;
    char* out = (char*)malloc(cap + 1);

    size_t in_pos = 0;
    size_t out_pos = 0;
    while (in_pos < n) {
        const char* bytes = data_ptr + in_pos;
        size_t width = aic_rt_string_char_width((const unsigned char*)bytes, n - in_pos);
        in_pos += width;
        if (width == 1 && (unsigned char)bytes[0] > 0x7F) {
            bytes = AIC_RT_REPLACEMENT_UTF8;
            width = 3;
        }
        memcpy(out + out_pos, bytes, width);
        out_pos += width;
    }
    out[out_pos] = '\0';
    aic_rt_write_text_out(out_ptr, out_len, out, out_pos);
}

int64_t aic_rt_string_contains(
    const char* haystack_ptr,
    int64_t haystack_len,
    int64_t haystack_cap,
    const char* needle_ptr,
    int64_t needle_len,
    int64_t needle_cap
) {
    if (!aic_rt_string_slice_valid_cap(haystack_ptr, haystack_len, haystack_cap) ||
        !aic_rt_string_slice_valid_cap(needle_ptr, needle_len, needle_cap)) {
        return 0;
    }
    size_t h_n = (size_t)haystack_len;
    size_t n_n = (size_t)needle_len;
    return aic_rt_string_find_first_raw(haystack_ptr, h_n, needle_ptr, n_n, 0) >= 0 ? 1 : 0;
}

int64_t aic_rt_string_starts_with(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    const char* prefix_ptr,
    int64_t prefix_len,
    int64_t prefix_cap
) {
    if (!aic_rt_string_slice_valid_cap(s_ptr, s_len, s_cap) ||
        !aic_rt_string_slice_valid_cap(prefix_ptr, prefix_len, prefix_cap)) {
        return 0;
    }
    if (prefix_len > s_len) {
        return 0;
    }
    if (prefix_len == 0) {
        return 1;
    }
    return memcmp(s_ptr, prefix_ptr, (size_t)prefix_len) == 0 ? 1 : 0;
}

int64_t aic_rt_string_ends_with(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    const char* suffix_ptr,
    int64_t suffix_len,
    int64_t suffix_cap
) {
    if (!aic_rt_string_slice_valid_cap(s_ptr, s_len, s_cap) ||
        !aic_rt_string_slice_valid_cap(suffix_ptr, suffix_len, suffix_cap)) {
        return 0;
    }
    if (suffix_len > s_len) {
        return 0;
    }
    if (suffix_len == 0) {
        return 1;
    }
    size_t start = (size_t)(s_len - suffix_len);
    return memcmp(s_ptr + start, suffix_ptr, (size_t)suffix_len) == 0 ? 1 : 0;
}

int64_t aic_rt_string_index_of(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
