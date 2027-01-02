int64_t aic_rt_conc_rwlock_int(int64_t initial, int64_t* out_handle) {
    return aic_rt_conc_lock_new(&aic_rt_conc_rwlocks, AIC_RT_SLOT_MAX, initial, out_handle);
}

int64_t aic_rt_conc_rwlock_read(int64_t handle, int64_t timeout_ms, int64_t* out_value) {
    return aic_rt_conc_lock_wait(&aic_rt_conc_rwlocks, handle, timeout_ms, 0, out_value);
}

int64_t aic_rt_conc_rwlock_write_lock(int64_t handle, int64_t timeout_ms, int64_t* out_value) {
    return aic_rt_conc_lock_wait(&aic_rt_conc_rwlocks, handle, timeout_ms, 1, out_value);
}

int64_t aic_rt_conc_rwlock_write_unlock(int64_t handle, int64_t value) {
    return aic_rt_conc_lock_give_back(&aic_rt_conc_rwlocks, handle, value);
}

int64_t aic_rt_conc_rwlock_close(int64_t handle) {
    return aic_rt_conc_lock_close(&aic_rt_conc_rwlocks, handle);
}

void aic_rt_conc_rwlock_retain(int64_t handle) {
    aic_rt_owner_added(&aic_rt_conc_rwlocks, handle);
}

int64_t aic_rt_conc_rwlock_end(int64_t handle) {
    return aic_rt_conc_lock_owner_ends(&aic_rt_conc_rwlocks, handle);
}

/* std makes a `Mutex[T]` or an `RwLock[T]` out of the lock that `handle` owns. From
 * now on its owners are counted, and there is one. */
void aic_rt_handle_detach(int64_t handle, AicRtCloseFn close_fn) {
    int64_t status = 0;
    AicSlotTable* table =
        close_fn == aic_rt_conc_rwlock_close ? &aic_rt_conc_rwlocks : &aic_rt_conc_mutexes;
    AicConcLockSlot* slot = aic_rt_conc_lock_enter(table, handle, &status);
    if (slot != NULL) {
        atomic_store(&slot->owned_slot.owners, 1);
        slot->counted = 1;
        aic_rt_conc_lock_leave(table, slot);
    }
}

/* A `MutexGuard` goes away: the lock gets the value at `value` back. `flag` is the
 * drop flag of the guard. It is negative when the value or a part of it moved out and
 * did not come back. Such a guard has no complete value to give back, and closes the
 * lock: no other thread waits for ever, and none gets a value that is not there. The same happens when the table of values has no room. */
void aic_rt_conc_guard_end(
    int64_t handle,
    int64_t is_rwlock,
    int64_t flag,
    void* value,
    int64_t size,
    const AicRtBoxOps* ops
) {
    AicSlotTable* table = is_rwlock ? &aic_rt_conc_rwlocks : &aic_rt_conc_mutexes;
    int is_incomplete = flag < 0;
    if (is_incomplete || (flag != AIC_RT_DROP_FLAG_SET && !aic_rt_drop_flag_ends(flag))) {
        if (is_incomplete) {
            (void)aic_rt_conc_lock_close(table, handle);
        }
        /* This can run a `drop` method, so it comes last. */
        if (ops != NULL && ops->release != NULL) {
            ops->release(value);
        }
        return;
    }
    int64_t payload_id = 0;
    if (aic_rt_conc_payload_store_as(value, size, ops, AIC_RT_LOCK, &payload_id) != 0) {
        (void)aic_rt_conc_lock_close(table, handle);
    } else if (aic_rt_conc_lock_give_back(table, handle, payload_id) != 0) {
        /* The lock is gone or closed. */
        (void)aic_rt_conc_payload_drop(payload_id, NULL);
    }
}

/* Text in the tables is a value of type String. */
static void aic_rt_conc_string_release(void* contents) {
    aic_rt_release((void*)(uintptr_t)((AicString*)contents)->ptr, NULL);
}

static void aic_rt_conc_string_share(void* dst, void* src) {
    *(AicString*)dst = *(const AicString*)src;
    aic_rt_retain((void*)(uintptr_t)((AicString*)dst)->ptr);
}

static const AicRtBoxOps aic_rt_conc_string_ops = {
    aic_rt_conc_string_release,
    aic_rt_conc_string_share,
    aic_rt_string_hand_over,
    (int64_t)sizeof(AicString),
    0,
    0
};

/* A copy of the text as a value. Returns 0 or an error status. */
static int64_t aic_rt_conc_string_value(const char* ptr, int64_t len, AicString* out) {
    if (ptr == NULL || len < 0 || (uint64_t)len > SIZE_MAX - 1UL) {
        return 4;
    }
    out->ptr = aic_rt_string_clone(ptr, len);
    out->len = len;
    out->cap = len;
    return 0;
}

/* Takes the value out of the table. Returns 0 when there was none. */
static int aic_rt_conc_payload_remove(int64_t payload_id, AicConcValue* out) {
    int64_t handle = aic_rt_handle_of_id(payload_id);
    AicConcPayloadSlot* slot =
        (AicConcPayloadSlot*)aic_rt_slot_lock(&aic_rt_conc_payloads, handle);
    if (slot == NULL) {
        return 0;
    }
    *out = slot->value;
    aic_rt_slot_close_locked(&aic_rt_conc_payloads, &aic_rt_conc_payload_spares, slot, handle);
    return 1;
}

/* Moves the value to `out`, which has room for `size` bytes. */
int64_t aic_rt_conc_payload_take_value(int64_t payload_id, void* out, int64_t size) {
    AicConcValue value;
    if (!aic_rt_conc_payload_remove(payload_id, &value)) {
        return 1;
    }
    return aic_rt_conc_value_move(&value, out, size);
}

int64_t aic_rt_conc_payload_drop(int64_t payload_id, int64_t* out_dropped) {
    if (out_dropped != NULL) {
        *out_dropped = 0;
    }
    if (aic_rt_handle_of_id(payload_id) == 0) {
        return 1;
    }
    AicConcValue dropped;
    if (!aic_rt_conc_payload_remove(payload_id, &dropped)) {
        /* It was taken or dropped before. */
        return 0;
    }
    if (out_dropped != NULL) {
        *out_dropped = 1;
    }
    aic_rt_conc_value_release(&dropped);
    return 0;
}

static AicConcArcSlot* aic_rt_conc_arc_lock(int64_t id) {
    return (AicConcArcSlot*)aic_rt_slot_lock(&aic_rt_conc_arcs, aic_rt_handle_of_id(id));
}

/* Takes over the value at `value`, whatever the result is. All threads can read
 * its blocks from now on. */
int64_t aic_rt_conc_arc_new_value(
    void* value,
    int64_t size,
    const AicRtBoxOps* ops,
    int64_t* out_handle
) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    if (size < 0 || (size > 0 && value == NULL)) {
        return 4;
    }
    aic_rt_conc_limits_ensure();
    AicConcValue stored;
    aic_rt_conc_value_take(&stored, value, size, ops, AIC_RT_SHARE);
    AicConcArcSlot* slot =
        (AicConcArcSlot*)aic_rt_slot_take(&aic_rt_conc_arcs, aic_rt_conc_arc_limit);
    if (slot == NULL) {
        aic_rt_conc_value_release(&stored);
        return 7;
    }
    slot->ref_count = 1;
    slot->value = stored;
    int64_t handle = aic_rt_id_of_handle(aic_rt_slot_open(slot));
    if (out_handle != NULL) {
        *out_handle = handle;
    }
    return 0;
}

int64_t aic_rt_conc_arc_new(
    const char* payload_ptr,
    int64_t payload_len,
    int64_t payload_cap,
    int64_t* out_handle
) {
    (void)payload_cap;
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    AicString text;
    int64_t rc = aic_rt_conc_string_value(payload_ptr, payload_len, &text);
    if (rc != 0) {
        return rc;
    }
    return aic_rt_conc_arc_new_value(
        &text,
        (int64_t)sizeof(text),
        &aic_rt_conc_string_ops,
        out_handle
    );
}

int64_t aic_rt_conc_arc_clone(int64_t handle, int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    AicConcArcSlot* slot = aic_rt_conc_arc_lock(handle);
    if (slot == NULL) {
        return 1;
    }
    slot->ref_count += 1;
    aic_rt_count(AIC_RT_OP_RETAIN_OWNER, 1);
    aic_rt_slot_unlock(slot);
    if (out_handle != NULL) {
        *out_handle = handle;
    }
    return 0;
}

/* Writes a second owner of the value to `out`, which has room for `size` bytes. */
int64_t aic_rt_conc_arc_get_value(int64_t handle, void* out, int64_t size) {
    AicConcArcSlot* slot = aic_rt_conc_arc_lock(handle);
    if (slot == NULL) {
        return 1;
    }
    int64_t rc = slot->value.size == size ? 0 : 4;
    if (rc == 0) {
        aic_rt_conc_value_share(&slot->value, out);
    }
    aic_rt_slot_unlock(slot);
    return rc;
}

int64_t aic_rt_conc_arc_get(int64_t handle, char** out_ptr, int64_t* out_len) {
    if (out_ptr == NULL || out_len == NULL) {
        return 4;
    }
    AicString text = {NULL, 0, 0};
    int64_t rc = aic_rt_conc_arc_get_value(handle, &text, (int64_t)sizeof(text));
    *out_ptr = (char*)(uintptr_t)text.ptr;
    *out_len = text.len;
    return rc;
}

int64_t aic_rt_conc_arc_strong_count(int64_t handle, int64_t* out_count) {
    if (out_count != NULL) {
        *out_count = 0;
    }
    AicConcArcSlot* slot = aic_rt_conc_arc_lock(handle);
    if (slot == NULL) {
        return 1;
    }
    int64_t count = slot->ref_count;
    aic_rt_slot_unlock(slot);
    if (out_count != NULL) {
        *out_count = count;
    }
    return 0;
}

int64_t aic_rt_conc_arc_release(int64_t handle) {
    AicConcArcSlot* slot = aic_rt_conc_arc_lock(handle);
    if (slot == NULL) {
        return 1;
    }
    slot->ref_count -= 1;
    if (slot->ref_count > 0) {
        aic_rt_slot_unlock(slot);
        return 0;
    }
    AicConcValue value = slot->value;
    aic_rt_slot_close_locked(&aic_rt_conc_arcs, NULL, slot, aic_rt_handle_of_id(handle));
    /* The value may hold other handles, so no lock is held here. */
    aic_rt_conc_value_release(&value);
    return 0;
}

int64_t aic_rt_conc_atomic_int_new(int64_t initial, int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    AicConcAtomicIntSlot* slot = (AicConcAtomicIntSlot*)aic_rt_slot_take(
        &aic_rt_conc_atomic_ints,
        AIC_RT_SLOT_MAX
    );
    if (slot == NULL) {
        return 7;
    }
    atomic_store(&slot->owned_slot.owners, 1);
    atomic_store_explicit(&slot->value, initial, memory_order_seq_cst);
    int64_t handle = aic_rt_slot_open(slot);
    if (out_handle != NULL) {
        *out_handle = handle;
    }
    return 0;
}

int64_t aic_rt_conc_atomic_int_load(int64_t handle, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    AIC_RT_USE_ATOMIC_INT(slot, handle);
    if (slot == NULL) {
        return 1;
    }
    if (out_value != NULL) {
        *out_value = atomic_load_explicit(&slot->value, memory_order_seq_cst);
    }
    return 0;
}

int64_t aic_rt_conc_atomic_int_store(int64_t handle, int64_t value) {
    AIC_RT_USE_ATOMIC_INT(slot, handle);
    if (slot == NULL) {
        return 1;
    }
    atomic_store_explicit(&slot->value, value, memory_order_seq_cst);
    return 0;
}

int64_t aic_rt_conc_atomic_int_add(int64_t handle, int64_t delta, int64_t* out_old) {
    if (out_old != NULL) {
        *out_old = 0;
    }
    AIC_RT_USE_ATOMIC_INT(slot, handle);
    if (slot == NULL) {
        return 1;
    }
    int64_t old = atomic_fetch_add_explicit(&slot->value, delta, memory_order_seq_cst);
    if (out_old != NULL) {
        *out_old = old;
    }
    return 0;
}

int64_t aic_rt_conc_atomic_int_sub(int64_t handle, int64_t delta, int64_t* out_old) {
    if (out_old != NULL) {
        *out_old = 0;
    }
    AIC_RT_USE_ATOMIC_INT(slot, handle);
    if (slot == NULL) {
        return 1;
    }
    int64_t old = atomic_fetch_sub_explicit(&slot->value, delta, memory_order_seq_cst);
    if (out_old != NULL) {
        *out_old = old;
    }
    return 0;
}

int64_t aic_rt_conc_atomic_int_cas(int64_t handle, int64_t expected, int64_t desired, int64_t* out_swapped) {
    if (out_swapped != NULL) {
        *out_swapped = 0;
    }
    AIC_RT_USE_ATOMIC_INT(slot, handle);
    if (slot == NULL) {
        return 1;
    }
    int64_t expected_local = expected;
    int swapped = atomic_compare_exchange_strong_explicit(
        &slot->value,
        &expected_local,
        desired,
        memory_order_seq_cst,
        memory_order_seq_cst
    );
    if (out_swapped != NULL) {
        *out_swapped = swapped ? 1 : 0;
    }
    return 0;
}

void aic_rt_conc_atomic_int_retain(int64_t handle) {
    aic_rt_owner_added(&aic_rt_conc_atomic_ints, handle);
}

int64_t aic_rt_conc_atomic_int_end(int64_t handle) {
    if (aic_rt_owner_is_last(&aic_rt_conc_atomic_ints, handle)) {
        AIC_RT_USE_ATOMIC_INT(slot, handle);
        return slot != NULL && aic_rt_slot_end(slot) ? 0 : 1;
    }
    return 0;
}

int64_t aic_rt_conc_atomic_bool_new(int64_t initial, int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    int normalized = initial != 0 ? 1 : 0;
    AicConcAtomicBoolSlot* slot = (AicConcAtomicBoolSlot*)aic_rt_slot_take(
        &aic_rt_conc_atomic_bools,
        AIC_RT_SLOT_MAX
    );
    if (slot == NULL) {
        return 7;
    }
    atomic_store(&slot->owned_slot.owners, 1);
    atomic_store_explicit(&slot->value, normalized, memory_order_seq_cst);
    int64_t handle = aic_rt_slot_open(slot);
    if (out_handle != NULL) {
        *out_handle = handle;
    }
    return 0;
}

int64_t aic_rt_conc_atomic_bool_load(int64_t handle, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    AIC_RT_USE_ATOMIC_BOOL(slot, handle);
    if (slot == NULL) {
        return 1;
    }
    if (out_value != NULL) {
        *out_value = atomic_load_explicit(&slot->value, memory_order_seq_cst) != 0 ? 1 : 0;
    }
    return 0;
}

int64_t aic_rt_conc_atomic_bool_store(int64_t handle, int64_t value) {
    AIC_RT_USE_ATOMIC_BOOL(slot, handle);
    if (slot == NULL) {
        return 1;
    }
    atomic_store_explicit(&slot->value, value != 0 ? 1 : 0, memory_order_seq_cst);
    return 0;
}

int64_t aic_rt_conc_atomic_bool_swap(int64_t handle, int64_t desired, int64_t* out_old) {
    if (out_old != NULL) {
        *out_old = 0;
    }
    AIC_RT_USE_ATOMIC_BOOL(slot, handle);
    if (slot == NULL) {
        return 1;
    }
    int old = atomic_exchange_explicit(
        &slot->value,
        desired != 0 ? 1 : 0,
        memory_order_seq_cst
    );
    if (out_old != NULL) {
        *out_old = old != 0 ? 1 : 0;
    }
    return 0;
}

void aic_rt_conc_atomic_bool_retain(int64_t handle) {
    aic_rt_owner_added(&aic_rt_conc_atomic_bools, handle);
}

int64_t aic_rt_conc_atomic_bool_end(int64_t handle) {
    if (aic_rt_owner_is_last(&aic_rt_conc_atomic_bools, handle)) {
        AIC_RT_USE_ATOMIC_BOOL(slot, handle);
        return slot != NULL && aic_rt_slot_end(slot) ? 0 : 1;
    }
    return 0;
}

/* `entry_env` is a box with the initializer; the slot owns it. */
int64_t aic_rt_conc_tl_new(int64_t entry_fn, int64_t entry_env, int64_t value_size, int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    if (entry_fn == 0 || value_size < 0) {
        aic_rt_box_release((void*)(intptr_t)entry_env);
        return 4;
    }

    AicConcThreadLocalSlot* slot =
        (AicConcThreadLocalSlot*)aic_rt_slot_take(&aic_rt_conc_tls, AIC_RT_SLOT_MAX);
    if (slot == NULL) {
        aic_rt_box_release((void*)(intptr_t)entry_env);
        return 7;
    }
    atomic_store(&slot->owned_slot.owners, 1);
    slot->value_size = value_size;
    slot->init_fn = (AicConcEntryFn)(intptr_t)entry_fn;
    slot->init_env = (void*)(intptr_t)entry_env;
    int64_t handle = aic_rt_slot_open(slot);
    if (out_handle != NULL) {
        *out_handle = handle;
    }
    return 0;
}

#ifdef AIC_RT_CHECK_LEAKS
/* How long the leak report waits for the end of tasks that nobody joined. They end
 * with the program, but what they still use is not a leak. */
#define AIC_RT_LEAK_TASK_WAIT_MS 5000

/* Releases what the runtime keeps for the whole run of the program, before the
 * leak report. */
static void aic_rt_release_process_values(void) {
#ifndef _WIN32
    aic_rt_proc_forget_left();
#endif
    aic_rt_conc_thread_values_end();
    for (int64_t waited = 0;
         atomic_load(&aic_rt_conc_thread_count) > 0 && waited < AIC_RT_LEAK_TASK_WAIT_MS;
         ++waited) {
        aic_rt_time_sleep_ms(1);
    }
}
#endif

/* A thread-local without a value in this thread: runs the initializer. */
static int64_t aic_rt_conc_tl_init(int64_t handle) {
    AIC_RT_USE_TL(slot, handle);
    if (slot == NULL) {
        return 1;
    }
    void* block = (void*)(intptr_t)slot->init_fn(slot->init_env);
    return aic_rt_conc_tl_put(handle, block);
}

/* The caller gets a snapshot. A missing local breaks the contract of tl_get. */
int64_t aic_rt_conc_tl_get(int64_t handle, void* out, int64_t size) {
    AicConcThreadLocalValue* value = NULL;
    if (aic_rt_slot_get(&aic_rt_conc_tls, handle) != NULL) {
        value = aic_rt_conc_tl_find(handle);
        if (value == NULL && aic_rt_conc_tl_init(handle) == 0) {
            value = aic_rt_conc_tl_find(handle);
        }
    }
    if (value == NULL) {
        static const char message[] = "tl_get: the thread-local does not exist";
        int64_t len = (int64_t)sizeof(message) - 1;
        aic_rt_panic(message, len, len, 0, 0, NULL);
    }
    if (size != 0) {
        void* block = value->block;
        const AicRtBoxOps* ops = block == NULL ? NULL : aic_rt_block_of(block)->meta.ops;
        if (ops == NULL || ops->size != size || out == NULL) {
            return 4;
        }
        aic_rt_conc_snapshot(out, block, size, ops);
    }
    return 0;
}

/* Takes ownership of the box `block`. */
int64_t aic_rt_conc_tl_set(int64_t handle, void* block, int64_t value_size) {
    AIC_RT_USE_TL(slot, handle);
    if (slot == NULL || value_size != slot->value_size) {
        aic_rt_box_release(block);
        return slot == NULL ? 1 : 4;
    }
    return aic_rt_conc_tl_put(handle, block);
}

void aic_rt_conc_tl_retain(int64_t handle) {
    aic_rt_owner_added(&aic_rt_conc_tls, handle);
}

/* The last owner releases the value of its own thread. The other threads do that
 * themselves, see AicConcThreadLocals. */
int64_t aic_rt_conc_tl_end(int64_t handle) {
    if (!aic_rt_owner_is_last(&aic_rt_conc_tls, handle)) {
        return 0;
    }
    AIC_RT_USE_TL(slot, handle);
    AicConcThreadLocalValue* value = aic_rt_conc_tl_find(handle);
    void* block = value == NULL ? NULL : value->block;
    if (value != NULL) {
        *value = (AicConcThreadLocalValue){0, NULL};
    }
    int status = slot != NULL && aic_rt_slot_end(slot) ? 0 : 1;
    aic_rt_box_release(block);
    return status;
}
#endif

#if defined(_WIN32) && !defined(AIC_RT_WINDOWS_SHARED_RUNTIME)
#error "AIC runtime Windows support requires AIC_RT_WINDOWS_SHARED_RUNTIME before part04 net runtime"
#else
static int aic_rt_net_socket_ensure_initialized(void);
static int aic_rt_net_last_socket_error(void);
static int aic_rt_net_get_nonblocking_state(aic_rt_socket_t fd, int* out_state);
static int aic_rt_net_set_nonblocking_state(aic_rt_socket_t fd, int enabled);

static int64_t aic_rt_net_map_errno(int err) {
    switch (err) {
        case ENOENT:
            return 1;  // NotFound
        case EACCES:
        case EPERM:
            return 2;  // PermissionDenied
#ifdef _WIN32
        case WSAEACCES:
            return 2;  // PermissionDenied
        case WSAECONNREFUSED:
            return 3;  // Refused
        case WSAETIMEDOUT:
        case WSAEWOULDBLOCK:
        case WSAEINPROGRESS:
            return 4;  // Timeout
        case WSAEADDRINUSE:
            return 5;  // AddressInUse
        case WSAECONNRESET:
        case WSAESHUTDOWN:
        case WSAENOTCONN:
            return 8;  // ConnectionClosed
        case WSAEINVAL:
        case WSAEAFNOSUPPORT:
        case WSAENOTSOCK:
        case WSAEDESTADDRREQ:
        case WSAEPROTOTYPE:
            return 6;  // InvalidInput
#endif
#ifdef ECONNREFUSED
        case ECONNREFUSED:
            return 3;  // Refused
#endif
#ifdef ETIMEDOUT
        case ETIMEDOUT:
            return 4;  // Timeout
#endif
#ifdef EAGAIN
        case EAGAIN:
            return 4;  // Timeout
#endif
#ifdef EWOULDBLOCK
#if !defined(EAGAIN) || EWOULDBLOCK != EAGAIN
        case EWOULDBLOCK:
            return 4;  // Timeout
#endif
#endif
#ifdef EADDRINUSE
        case EADDRINUSE:
            return 5;  // AddressInUse
#endif
#ifdef ECONNRESET
        case ECONNRESET:
            return 8;  // ConnectionClosed
#endif
#ifdef EPIPE
        case EPIPE:
            return 8;  // ConnectionClosed
#endif
#ifdef ENOTCONN
        case ENOTCONN:
            return 8;  // ConnectionClosed
#endif
        case EINVAL:
#ifdef ENAMETOOLONG
        case ENAMETOOLONG:
#endif
#ifdef EAFNOSUPPORT
        case EAFNOSUPPORT:
#endif
#ifdef ENOTSOCK
        case ENOTSOCK:
#endif
#ifdef EDESTADDRREQ
        case EDESTADDRREQ:
#endif
#ifdef EPROTOTYPE
        case EPROTOTYPE:
#endif
            return 6;  // InvalidInput
        default:
            return 7;  // Io
    }
}

static int64_t aic_rt_net_map_gai_error(int err) {
    switch (err) {
#ifdef EAI_NONAME
        case EAI_NONAME:
            return 1;  // NotFound
#endif
#if defined(EAI_NODATA) && (!defined(EAI_NONAME) || EAI_NODATA != EAI_NONAME)
        // Windows defines EAI_NODATA as an alias of EAI_NONAME.
        case EAI_NODATA:
            return 1;  // NotFound
#endif
#ifdef EAI_AGAIN
        case EAI_AGAIN:
            return 4;  // Timeout
#endif
#ifdef EAI_BADFLAGS
        case EAI_BADFLAGS:
            return 6;  // InvalidInput
#endif
#ifdef EAI_FAMILY
        case EAI_FAMILY:
            return 6;  // InvalidInput
#endif
#ifdef EAI_SOCKTYPE
        case EAI_SOCKTYPE:
            return 6;  // InvalidInput
#endif
#ifdef EAI_SERVICE
        case EAI_SERVICE:
            return 6;  // InvalidInput
#endif
#ifdef EAI_SYSTEM
        case EAI_SYSTEM:
#ifdef _WIN32
            return aic_rt_net_map_errno(WSAGetLastError());
#else
            return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
#endif
#endif
        default:
            return 7;  // Io
    }
}

/*
 * Bytes that went back into a stream: the data of a receive that nobody waited for, or
 * the part of a record that is not complete. The next read gets them first. Every byte
 * has a position in the stream, so the bytes of several reads can go back in any order.
 * The owner of the store guards it with a mutex; only `len` can be read without that.
 */
typedef struct AicKeptChunk {
    struct AicKeptChunk* next;
    int64_t pos;
    size_t start; /* the first byte that nobody took again */
    size_t len;
    char bytes[];
} AicKeptChunk;

typedef struct {
    AicKeptChunk* first; /* in the order of the positions */
    AicKeptChunk* last;
    int64_t next_pos;    /* the position of the next byte from the peer */
    atomic_size_t len;
} AicKeptBytes;

static void aic_rt_kept_init(AicKeptBytes* kept) {
    kept->first = NULL;
    kept->last = NULL;
    kept->next_pos = 0;
    atomic_store(&kept->len, 0);
}

/* The bytes can be a part of a secret, see aic_rt_net_tcp_recv_secret. */
static void aic_rt_kept_free(AicKeptChunk* chunk) {
    aic_rt_erase(chunk->bytes + chunk->start, chunk->len);
    free(chunk);
}

static void aic_rt_kept_clear(AicKeptBytes* kept) {
    while (kept->first != NULL) {
        AicKeptChunk* chunk = kept->first;
        kept->first = chunk->next;
        aic_rt_kept_free(chunk);
    }
    kept->last = NULL;
}

static void aic_rt_kept_put(AicKeptBytes* kept, int64_t pos, const char* bytes, size_t len) {
    if (len == 0) {
        return;
    }
    AicKeptChunk* chunk = (AicKeptChunk*)malloc(sizeof(AicKeptChunk) + len);
    chunk->pos = pos;
    chunk->start = 0;
    chunk->len = len;
    memcpy(chunk->bytes, bytes, len);
    AicKeptChunk** place = &kept->first;
    if (kept->last != NULL && kept->last->pos < pos) {
        place = &kept->last->next; /* the usual case */
    }
    while (*place != NULL && (*place)->pos < pos) {
        place = &(*place)->next;
    }
    chunk->next = *place;
    *place = chunk;
    if (chunk->next == NULL) {
        kept->last = chunk;
    }
    (void)atomic_fetch_add(&kept->len, len);
}

/* Takes the first bytes, at most `cap` and only such that follow each other in the
 * stream. Returns their number, and the position of the first one. */
static size_t aic_rt_kept_take(AicKeptBytes* kept, char* buffer, size_t cap, int64_t* out_pos) {
    size_t taken = 0;
    while (kept->first != NULL && taken < cap) {
        AicKeptChunk* chunk = kept->first;
        if (taken == 0) {
            *out_pos = chunk->pos;
        } else if (chunk->pos != *out_pos + (int64_t)taken) {
            break;
        }
        size_t n = chunk->len < cap - taken ? chunk->len : cap - taken;
        memcpy(buffer + taken, chunk->bytes + chunk->start, n);
        /* A shorter retry can take a secret and leave the rest of this chunk alive. */
        aic_rt_erase(chunk->bytes + chunk->start, n);
        taken += n;
        chunk->pos += (int64_t)n;
        chunk->start += n;
        chunk->len -= n;
        if (chunk->len == 0) {
            kept->first = chunk->next;
            if (kept->first == NULL) {
                kept->last = NULL;
            }
            aic_rt_kept_free(chunk);
        }
    }
    (void)atomic_fetch_sub(&kept->len, taken);
    return taken;
}

/* Copies the first `len` bytes. There are so many. */
static void aic_rt_kept_peek(const AicKeptBytes* kept, char* out, size_t len) {
    for (const AicKeptChunk* chunk = kept->first; len > 0; chunk = chunk->next) {
        size_t n = chunk->len < len ? chunk->len : len;
        memcpy(out, chunk->bytes + chunk->start, n);
        out += n;
        len -= n;
    }
}

#define AIC_RT_EXACT_READ_MAX 16384

/* An exact read whose time is over still takes what came before that, and no more: a peer that
 * sends without a pause cannot keep the read going. */
typedef struct {
    int is_late;
    int64_t left; /* how many bytes of the time before are still to come */
} AicExactLate;

/* Notes that `count` bytes came after the time was over. `there` is what the system holds for
 * the stream now. Returns 1 when the read has to stop. */
static int aic_rt_exact_is_late(AicExactLate* late, int64_t count, int64_t there) {
    if (!late->is_late) {
        late->is_late = 1;
        late->left = there;
    } else {
        late->left -= count;
    }
    return late->left < 0;
}

/* Takes the `count` bytes of an exact read when all of them are in the store. Returns 0, or how
 * many bytes are missing. Those that came stay in the stream until then, so a read that
 * fails loses nothing. */
static uint64_t aic_rt_kept_take_exact(
    AicKeptBytes* kept,
    uint64_t count,
    char** out_text,
    int64_t* out_len
) {
    uint64_t have = atomic_load(&kept->len);
    if (have < count) {
        return count - have;
    }
    char* text = (char*)malloc((size_t)count + 1);
    int64_t pos = 0;
    /* Another reader can have bytes from the middle, so this can need more than one step. */
    for (size_t taken = 0; taken < count;) {
        taken += aic_rt_kept_take(kept, text + taken, (size_t)count - taken, &pos);
    }
    text[count] = '\0';
    *out_text = text;
    *out_len = (int64_t)count;
    return 0;
}

/* How long a thread can miss the news of its socket while it waits inside of a read, or without
 * aic_rt_net_group_enter. */
#define AIC_RT_NET_CLOSE_CHECK_MS 50

/*
 * What the threads that wait for a socket cannot see in `poll`: that bytes went back into the
 * stream, that another reader left bytes in the SSL object, and on some systems that a listener
 * or a UDP socket was closed. See aic_rt_net_wait_news.
 */
typedef struct {
    atomic_uint changes; /* counts all of this */
    atomic_int waiting;  /* threads that wait for the socket */
} AicNetNews;

#define AIC_RT_NET_KIND_TCP_LISTENER 1
#define AIC_RT_NET_KIND_TCP_STREAM 2
#define AIC_RT_NET_KIND_UDP 3

/* The operations that wait for one socket. A socket slot and a TLS slot have one each. */
typedef struct AicAsyncOp AicAsyncOp;

typedef struct {
    AicAsyncOp* first;
    AicAsyncOp* last;
} AicAsyncQueue;

typedef struct AicAsyncSocket {
    /* These do not change while the handle is open. */
    void* slot; /* the AicNetSlot or the AicTlsSlot around this */
    int64_t handle;
    aic_rt_socket_t fd;
    int is_tls;
    atomic_int count;       /* the operations in `queues`; only the loop changes it */
    atomic_int was_watched; /* the poller of a loop knew the socket */
    /* The mutex of the loop guards the rest. The first queue has the receives and accepts, the
     * second one the sends, each in the order of their start. */
    AicAsyncQueue queues[2];
    int watched; /* what the poller reports, when `poller_use` is that of the loop */
    uint64_t poller_use;
    struct AicAsyncSocket* previous; /* in `sockets` of the loop */
    struct AicAsyncSocket* next;
} AicAsyncSocket;

static void aic_rt_async_socket_init(
    AicAsyncSocket* socket,
    void* slot,
    aic_rt_socket_t fd,
    int is_tls
) {
    socket->slot = slot;
    socket->fd = fd;
    socket->is_tls = is_tls;
    atomic_store(&socket->count, 0);
    atomic_store(&socket->was_watched, 0);
    memset(socket->queues, 0, sizeof(socket->queues));
    socket->watched = 0;
    socket->poller_use = 0;
}

/* Both take the mutex of a loop, so the caller holds no lock of a socket or of a stream. */
static void aic_rt_async_look(AicAsyncSocket* socket);
static void aic_rt_async_close(AicAsyncSocket* socket);

#ifndef _WIN32
/* The file of a listener for a Unix domain socket, see aic_rt_net_unix_listen. */
typedef struct {
    char* path; /* absolute, or NULL when the socket has no file */
    dev_t device;
    ino_t number;
    char* lock_path;
    int lock;
} AicUnixFile;
#endif

typedef struct {
    AicSlotHeader header;
    aic_rt_socket_t fd;
    int kind;
#ifndef _WIN32
    AicUnixFile file; /* only the thread that ended the handle uses it */
#endif
    /* Calls that need the socket in non-blocking mode; see
     * aic_rt_net_nonblocking_begin. Guarded by aic_rt_net_nonblocking_mutex. */
    int nonblocking_users;
    int nonblocking_before;
    /* `read_mutex` guards the reads of a TCP stream and `kept`. No thread holds it
     * while it waits for the peer. A thread that waits inside of its read sets `reading`:
     * until it is back, nobody knows the position of the next byte, so nobody else reads. */
    pthread_mutex_t read_mutex;
    int reading;
    _Atomic int read_limit; /* see aic_rt_net_read_can_wait */
    AicKeptBytes kept;
    AicNetNews news;
    AicAsyncSocket async;
} AicNetSlot;

static AicSlotTable aic_rt_net_sockets = AIC_RT_SLOT_TABLE_INIT(AicNetSlot);
static int64_t aic_rt_net_table_limit = AIC_RT_SLOT_MAX;
static pthread_mutex_t aic_rt_net_nonblocking_mutex = PTHREAD_MUTEX_INITIALIZER;
static pthread_once_t aic_rt_net_limits_once = PTHREAD_ONCE_INIT;

static void aic_rt_net_limits_init(void) {
    aic_rt_net_table_limit = aic_rt_env_parse_bounded_long(
        "LIYANA_RT_LIMIT_NET_HANDLES",
        AIC_RT_SLOT_MAX,
        1,
        AIC_RT_SLOT_MAX
    );
}

static void aic_rt_net_limits_ensure(void) {
    (void)pthread_once(&aic_rt_net_limits_once, aic_rt_net_limits_init);
}

#ifdef _WIN32
static INIT_ONCE aic_rt_net_winsock_once = INIT_ONCE_STATIC_INIT;
static int aic_rt_net_winsock_ready = 0;

static BOOL CALLBACK aic_rt_net_winsock_once_callback(
    PINIT_ONCE init_once,
    PVOID parameter,
    PVOID* context
) {
    (void)init_once;
    (void)parameter;
    (void)context;
    WSADATA data;
    aic_rt_net_winsock_ready = (WSAStartup(MAKEWORD(2, 2), &data) == 0) ? 1 : 0;
    return TRUE;
}

static int aic_rt_net_socket_ensure_initialized(void) {
    if (!InitOnceExecuteOnce(
            &aic_rt_net_winsock_once,
            aic_rt_net_winsock_once_callback,
            NULL,
            NULL
        )) {
        return 0;
    }
    return aic_rt_net_winsock_ready;
}

static int aic_rt_net_last_socket_error(void) {
    return WSAGetLastError();
}

static int aic_rt_net_get_nonblocking_state(aic_rt_socket_t fd, int* out_state) {
    (void)fd;
    if (out_state == NULL) {
        return EINVAL;
    }
    *out_state = 0;
    return 0;
}

static int aic_rt_net_set_nonblocking_state(aic_rt_socket_t fd, int enabled) {
    u_long mode = enabled ? 1UL : 0UL;
    if (ioctlsocket(fd, FIONBIO, &mode) != 0) {
        return aic_rt_net_last_socket_error();
    }
    return 0;
}
#else
static int aic_rt_net_socket_ensure_initialized(void) {
    return 1;
}

static int aic_rt_net_last_socket_error(void) {
    return errno;
}

static int aic_rt_net_get_nonblocking_state(aic_rt_socket_t fd, int* out_state) {
    if (out_state == NULL) {
        return EINVAL;
    }
    int flags = fcntl(fd, F_GETFL, 0);
    if (flags < 0) {
        return errno;
    }
    *out_state = (flags & O_NONBLOCK) != 0 ? 1 : 0;
    return 0;
}

static int aic_rt_net_set_nonblocking_state(aic_rt_socket_t fd, int enabled) {
    int flags = fcntl(fd, F_GETFL, 0);
    if (flags < 0) {
        return errno;
    }
    int next = enabled ? (flags | O_NONBLOCK) : (flags & ~O_NONBLOCK);
    if (fcntl(fd, F_SETFL, next) != 0) {
        return errno;
    }
    return 0;
}
#endif

static int64_t aic_rt_net_close_fd(aic_rt_socket_t fd) {
#ifdef _WIN32
    if (closesocket(fd) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
#else
    if (close(fd) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
#endif
    return 0;
}

/* Leaves a socket. The last thread that leaves a closed socket closes the file
 * descriptor, so its number is never reused under a thread that waits on it.
 * Returns the result of that close, or 0. */
static int64_t aic_rt_net_socket_leave(AicNetSlot* slot) {
    if (slot == NULL || !aic_rt_slot_leave(slot)) {
        return 0;
    }
    aic_rt_socket_t fd = slot->fd;
    slot->fd = AIC_RT_INVALID_SOCKET;
    aic_rt_kept_clear(&slot->kept);
    pthread_mutex_destroy(&slot->read_mutex);
    aic_rt_slot_put(&aic_rt_net_sockets, slot);
    return fd == AIC_RT_INVALID_SOCKET ? 0 : aic_rt_net_close_fd(fd);
}

static void aic_rt_net_socket_exit(AicNetSlot** slot) {
    (void)aic_rt_net_socket_leave(*slot);
    *slot = NULL;
}

/* The network error code for a handle that the program closed, 8 (ConnectionClosed), or for one
 * of another kind and a number that is no handle, 6 (InvalidInput). `slot` is NULL when the
 * handle is not open. */
static int64_t aic_rt_net_handle_error(const AicNetSlot* slot, int64_t handle) {
    return slot == NULL && aic_rt_slot_was_used(&aic_rt_net_sockets, handle) ? 8 : 6;
}

/* Declares `slot` as the entered socket of `handle` until the end of the scope,
 * or NULL when it is closed. */
#define AIC_RT_USE_SOCKET(slot, handle) \
    AicNetSlot* slot AIC_RT_ON_EXIT(aic_rt_net_socket_exit) = \
        (AicNetSlot*)aic_rt_slot_enter(&aic_rt_net_sockets, handle)

/* The network error code of a call on the socket that failed. When another thread closes
 * the handle, the reason of the system can be any: on Linux, `accept` reports EINVAL for
 * a listener that was shut down during the wait. */
static int64_t aic_rt_net_call_error(AicNetSlot* slot, int err) {
    return aic_rt_slot_is_closing(slot) ? 8 : aic_rt_net_map_errno(err);
}

/* Threads that wait for a socket also wait for the pipe of a group, so that another thread can
 * wake them. All sockets of the process share these few pipes: a wake-up is rare, and it is
 * no problem that it reaches threads with other sockets. They look and wait again. */
#define AIC_RT_NET_WAIT_GROUPS 16

typedef struct {
    pthread_mutex_t mutex; /* guards the other fields */
    int is_open;
    int read_end;
    int write_end;
    int sleeping; /* threads that watch `read_end` */
    int is_woken; /* `read_end` has a byte, until the last of these threads has left */
} AicNetWaitGroup;

static AicNetWaitGroup aic_rt_net_wait_groups[AIC_RT_NET_WAIT_GROUPS];
static pthread_once_t aic_rt_net_wait_groups_once = PTHREAD_ONCE_INIT;

static void aic_rt_net_wait_groups_init(void) {
    for (int i = 0; i < AIC_RT_NET_WAIT_GROUPS; ++i) {
        (void)pthread_mutex_init(&aic_rt_net_wait_groups[i].mutex, NULL);
    }
}

static AicNetWaitGroup* aic_rt_net_wait_group(const AicNetNews* news) {
    (void)pthread_once(&aic_rt_net_wait_groups_once, aic_rt_net_wait_groups_init);
    return &aic_rt_net_wait_groups[((uintptr_t)news >> 6) % AIC_RT_NET_WAIT_GROUPS];
}

/* Joins a group. Returns the descriptor to watch, or -1 when there is none: Windows cannot
 * wait for a pipe, and a process can have no descriptor left. `*out_slice_ms` is then how long
 * the thread may sleep before it looks again. */
static int aic_rt_net_group_enter(AicNetWaitGroup* group, int64_t* out_slice_ms) {
    int watched = -1;
    *out_slice_ms = AIC_RT_NET_CLOSE_CHECK_MS;
#ifndef _WIN32
    pthread_mutex_lock(&group->mutex);
    if (!group->is_open) {
        int ends[2] = {-1, -1};
        if (aic_rt_proc_pipe_pair(ends) == 0) {
            group->read_end = ends[0];
            group->write_end = ends[1];
            group->is_open = 1;
        } else {
            aic_rt_proc_drop_fd(&ends[0]);
            aic_rt_proc_drop_fd(&ends[1]);
        }
    }
    if (group->is_woken) {
        /* The threads from before the wake-up are about to leave. */
        *out_slice_ms = 1;
    } else if (group->is_open) {
        group->sleeping += 1;
        watched = group->read_end;
    }
    pthread_mutex_unlock(&group->mutex);
#else
    (void)group;
#endif
    return watched;
}

static void aic_rt_net_group_leave(AicNetWaitGroup* group, int watched) {
#ifndef _WIN32
    if (watched < 0) {
        return;
    }
    pthread_mutex_lock(&group->mutex);
    group->sleeping -= 1;
    if (group->sleeping == 0 && group->is_woken) {
        char byte = 0;
        while (read(group->read_end, &byte, 1) < 0 && errno == EINTR) {
        }
        group->is_woken = 0;
    }
    pthread_mutex_unlock(&group->mutex);
#else
    (void)group;
    (void)watched;
#endif
}

static void aic_rt_net_group_wake(AicNetWaitGroup* group) {
#ifndef _WIN32
    pthread_mutex_lock(&group->mutex);
    if (group->sleeping > 0 && !group->is_woken) {
        char byte = 1;
        ssize_t written = 0;
        do {
            written = write(group->write_end, &byte, 1);
        } while (written < 0 && errno == EINTR);
        group->is_woken = written == 1;
    }
    pthread_mutex_unlock(&group->mutex);
#else
    (void)group;
#endif
}

/* Comes after each change that `poll` does not see. A thread first counts itself in `waiting`
 * and then reads `changes`, and this function does it the other way round. So at least one of
 * the two sees the other. */
static void aic_rt_net_tell(AicNetNews* news) {
    (void)atomic_fetch_add(&news->changes, 1);
    if (atomic_load(&news->waiting) > 0) {
        aic_rt_net_group_wake(aic_rt_net_wait_group(news));
    }
}

/* Gives bytes back to the stream. `pos` is the position of the first one, from
 * aic_rt_net_read_now. Returns 0 or a network error code. */
static int64_t aic_rt_net_keep(int64_t handle, int64_t pos, const char* bytes, size_t len) {
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL) {
        return len == 0 ? 0 : 8;
    }
    pthread_mutex_lock(&slot->read_mutex);
    aic_rt_kept_put(&slot->kept, pos, bytes, len);
    pthread_mutex_unlock(&slot->read_mutex);
    aic_rt_net_tell(&slot->news);
    aic_rt_async_look(&slot->async);
    return 0;
}

/* A thread that writes to a closed connection gets an error, not a signal.
 * Systems without this option need a flag for each call, MSG_NOSIGNAL, and
 * AIC_RT_TLS_NO_SIGPIPE. */
static void aic_rt_net_no_sigpipe(aic_rt_socket_t fd) {
#ifdef SO_NOSIGPIPE
    int on = 1;
    (void)setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof(on));
#else
    (void)fd;
#endif
}

static int64_t aic_rt_net_alloc_handle(aic_rt_socket_t fd, int kind, int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    aic_rt_net_limits_ensure();
    AicNetSlot* slot =
        (AicNetSlot*)aic_rt_slot_take(&aic_rt_net_sockets, aic_rt_net_table_limit);
    if (slot != NULL && pthread_mutex_init(&slot->read_mutex, NULL) != 0) {
        aic_rt_slot_put(&aic_rt_net_sockets, slot);
        slot = NULL;
    }
    if (slot == NULL) {
        aic_rt_net_close_fd(fd);
        return 7;
    }
    aic_rt_net_no_sigpipe(fd);
    slot->fd = fd;
    slot->kind = kind;
#ifndef _WIN32
    slot->file.path = NULL;
#endif
    slot->reading = 0;
    atomic_store(&slot->read_limit, 0);
    slot->nonblocking_users = 0;
    slot->nonblocking_before = 0;
    aic_rt_kept_init(&slot->kept);
    atomic_store(&slot->news.changes, 0);
    atomic_store(&slot->news.waiting, 0);
    aic_rt_async_socket_init(&slot->async, slot, fd, 0);
    int64_t handle = aic_rt_slot_open(slot);
    slot->async.handle = handle; /* nobody else has it yet */
    if (out_handle != NULL) {
        *out_handle = handle;
    }
    return 0;
}

/* Wakes the threads that wait in a call on `fd`, whose handle is closed. The end of a
 * connection reaches each of them. For a listener or a UDP socket this depends on the system,
 * so they get the news too. */
static void aic_rt_net_wake_users(aic_rt_socket_t fd, int is_connection, AicNetNews* news) {
#ifdef SHUT_RDWR
    int rc = shutdown(fd, SHUT_RDWR);
#else
    int rc = shutdown(fd, SD_BOTH);
#endif
    if (rc != 0 || !is_connection) {
        aic_rt_net_tell(news);
    }
}

#ifndef _WIN32
static void aic_rt_net_unix_unlock(char* lock_path, int lock) {
    (void)unlink(lock_path);
    close(lock);
    free(lock_path);
}

/* Removes the files of a listener. Another program can have put a file of its own there. */
static void aic_rt_net_unix_end(AicNetSlot* slot) {
    /* Another thread can read the path, see aic_rt_net_tcp_local_addr. */
    pthread_mutex_lock(&slot->read_mutex);
    AicUnixFile file = slot->file;
    slot->file.path = NULL;
    pthread_mutex_unlock(&slot->read_mutex);
    if (file.path == NULL) {
        return;
    }
    struct stat now;
    if (lstat(file.path, &now) == 0 && now.st_dev == file.device && now.st_ino == file.number) {
        (void)unlink(file.path);
    }
    aic_rt_net_unix_unlock(file.lock_path, file.lock);
    free(file.path);
}
#endif

static int64_t aic_rt_net_socket_close(int64_t handle, int kind_a, int kind_b) {
    AicNetSlot* slot = (AicNetSlot*)aic_rt_slot_enter(&aic_rt_net_sockets, handle);
    if (slot == NULL || (slot->kind != kind_a && slot->kind != kind_b)) {
        int64_t err = aic_rt_net_handle_error(slot, handle);
        (void)aic_rt_net_socket_leave(slot);
        return err;
    }
    if (!aic_rt_slot_end(slot)) {
        (void)aic_rt_net_socket_leave(slot);
        return 8;
    }
#ifndef _WIN32
    aic_rt_net_unix_end(slot);
#endif
    if (aic_rt_slot_is_shared(slot)) {
        aic_rt_net_wake_users(slot->fd, slot->kind == AIC_RT_NET_KIND_TCP_STREAM, &slot->news);
    }
    aic_rt_async_close(&slot->async);
    return aic_rt_net_socket_leave(slot);
}

/* Closes the handle but keeps the file descriptor, which now belongs to the
 * caller. The caller has entered the slot. Waits until no other thread works
 * with the socket. Returns 0 when another thread closed the handle first. */
static int aic_rt_net_socket_give_away(AicNetSlot* slot) {
    if (!aic_rt_slot_end(slot)) {
        return 0;
    }
    aic_rt_net_tell(&slot->news);
    aic_rt_async_close(&slot->async);
    aic_rt_slot_wait_alone(slot);
    slot->fd = AIC_RT_INVALID_SOCKET;
    return 1;
}

/* Switches the socket to non-blocking mode until the matching `_end`. Several
 * calls can overlap; the last one restores the mode that the first one found.
 * The caller has entered the slot. Returns 0 or a network error code. */
static int64_t aic_rt_net_nonblocking_begin(AicNetSlot* slot) {
    int lock_rc = pthread_mutex_lock(&aic_rt_net_nonblocking_mutex);
    if (lock_rc != 0) {
        return aic_rt_net_map_errno(lock_rc);
    }
    int rc = 0;
    if (slot->nonblocking_users == 0) {
        rc = aic_rt_net_get_nonblocking_state(slot->fd, &slot->nonblocking_before);
        if (rc == 0 && slot->nonblocking_before == 0) {
            rc = aic_rt_net_set_nonblocking_state(slot->fd, 1);
        }
    }
    if (rc == 0) {
        slot->nonblocking_users += 1;
    }
    pthread_mutex_unlock(&aic_rt_net_nonblocking_mutex);
    return rc == 0 ? 0 : aic_rt_net_map_errno(rc);
}

static void aic_rt_net_nonblocking_end(AicNetSlot* slot) {
    if (pthread_mutex_lock(&aic_rt_net_nonblocking_mutex) != 0) {
        return;
    }
    slot->nonblocking_users -= 1;
    if (slot->nonblocking_users == 0) {
        (void)aic_rt_net_set_nonblocking_state(slot->fd, slot->nonblocking_before);
    }
    pthread_mutex_unlock(&aic_rt_net_nonblocking_mutex);
}

static int aic_rt_net_is_would_block(int err) {
#ifdef _WIN32
    if (err == WSAEWOULDBLOCK) {
        return 1;
    }
#endif
#ifdef EAGAIN
    if (err == EAGAIN) {
        return 1;
    }
#endif
#ifdef EWOULDBLOCK
#if !defined(EAGAIN) || EWOULDBLOCK != EAGAIN
    if (err == EWOULDBLOCK) {
        return 1;
    }
#endif
#endif
    return 0;
}

/* The time `timeout_ms` from now, for aic_rt_net_time_left. */
static int64_t aic_rt_net_deadline(int64_t timeout_ms) {
    int64_t now_ms = aic_rt_clock_monotonic_ms();
    return timeout_ms > INT64_MAX - now_ms ? INT64_MAX : now_ms + timeout_ms;
}

/* How many bytes one read can give at most. The system holds less for a socket, and a UDP
 * packet or a TLS record is smaller, so a program never sees this limit. */
#define AIC_RT_NET_READ_MAX (16 * 1024 * 1024)

/* The buffer of a read with the limit `max_bytes`. A program can give a very large limit when
 * it wants all that is there, so the limit is not the size to allocate. */
static size_t aic_rt_net_read_size(int64_t max_bytes) {
    return (size_t)(max_bytes < AIC_RT_NET_READ_MAX ? max_bytes : AIC_RT_NET_READ_MAX);
}

static int64_t aic_rt_net_time_left(int64_t deadline_ms) {
    int64_t now_ms = aic_rt_clock_monotonic_ms();
    return now_ms >= deadline_ms ? 0 : deadline_ms - now_ms;
}

/* One wait for `fd`, and for the descriptor of a group when `watched` is one. Returns 0 when
 * `fd` is ready, 4 when nothing happened in time, AIC_RT_NET_NEWS when the thread has to look
 * again, or a network error code. */
#define AIC_RT_NET_NEWS (-1)
static int64_t aic_rt_net_wait_fd(
    aic_rt_socket_t fd,
    int want_read,
    int watched,
    int64_t timeout_ms
) {
    if (!aic_rt_net_socket_ensure_initialized()) {
        return 7;
    }
#ifdef _WIN32
    (void)watched;
    fd_set wanted;
    FD_ZERO(&wanted);
    FD_SET(fd, &wanted);
    struct timeval tv;
    tv.tv_sec = (time_t)(timeout_ms / 1000);
    tv.tv_usec = (suseconds_t)((timeout_ms % 1000) * 1000);
    int rc = select(0, want_read ? &wanted : NULL, want_read ? NULL : &wanted, NULL, &tv);
    int is_ready = rc > 0;
#else
    /* Not `select`: a program can have more than FD_SETSIZE descriptors. `poll` leaves out a
     * descriptor below 0. */
    struct pollfd pollers[2] = {{fd, want_read ? POLLIN : POLLOUT, 0}, {watched, POLLIN, 0}};
    nfds_t count = watched < 0 ? 1 : 2;
    int rc = poll(pollers, count, timeout_ms > INT_MAX ? INT_MAX : (int)timeout_ms);
    if (rc > 0 && (pollers[0].revents & POLLNVAL) != 0) {
        return aic_rt_net_map_errno(EBADF);
    }
    int is_ready = rc > 0 && pollers[0].revents != 0;
    if (rc < 0 && errno == EINTR) {
        return AIC_RT_NET_NEWS;
    }
#endif
    if (rc < 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    return is_ready ? 0 : rc == 0 ? 4 : AIC_RT_NET_NEWS;
}

/* Waits for `fd`, which belongs to the entered slot `slot` of any table. The thread sleeps
 * until the socket is ready (0), the time is over (4), or another thread closed the handle (8).
 * With `seen`, it also ends with AIC_RT_NET_NEWS when `news->changes` is not `*seen` any more:
 * the caller reads that number before it looks for what it waits for. */
static int64_t aic_rt_net_wait_news(
    void* slot,
    AicNetNews* news,
    const unsigned* seen,
    aic_rt_socket_t fd,
    int want_read,
    int64_t timeout_ms
) {
    if (timeout_ms < 0) {
        return 6;
    }
    AicNetWaitGroup* group = aic_rt_net_wait_group(news);
    int64_t deadline_ms = aic_rt_net_deadline(timeout_ms);
    int64_t result = AIC_RT_NET_NEWS;
    (void)atomic_fetch_add(&news->waiting, 1);
    while (result == AIC_RT_NET_NEWS) {
        int64_t left = aic_rt_net_time_left(deadline_ms);
        int64_t slice = 0;
        int watched = aic_rt_net_group_enter(group, &slice);
        /* In this order: the number tells whether the handle is closed too. */
        unsigned changes = atomic_load(&news->changes);
        int has_news = seen != NULL && changes != *seen;
        if (aic_rt_slot_is_closing(slot)) {
            result = 8;
        } else if (!has_news) {
            int64_t limit = watched < 0 && slice < left ? slice : left;
            result = aic_rt_net_wait_fd(fd, want_read, watched, limit);
            if (result == 4 && limit < left) {
                result = AIC_RT_NET_NEWS;
            }
        }
        aic_rt_net_group_leave(group, watched);
        if (has_news) {
            break;
        }
    }
    (void)atomic_fetch_sub(&news->waiting, 1);
    return result;
}

static int64_t aic_rt_net_wait_open(AicNetSlot* slot, int want_read, int64_t timeout_ms) {
    return aic_rt_net_wait_news(slot, &slot->news, NULL, slot->fd, want_read, timeout_ms);
}

/* Another thread can take the data between the wait and the read. The read must
 * not block then. Windows has no such flag: there a read blocks until more data
 * arrives or the socket is closed. */
#ifdef MSG_DONTWAIT
#define AIC_RT_NET_RECV_FLAGS MSG_DONTWAIT
#else
#define AIC_RT_NET_RECV_FLAGS 0
#endif

/* Reads the next bytes from the peer. Returns their number, 0 at the end of the stream, or
 * -1 with the reason in `*out_error`. The caller holds `read_mutex`. */
static ssize_t aic_rt_net_read_new(AicNetSlot* slot, char* buffer, size_t cap, int* out_error) {
    if (slot->reading) {
        *out_error = EAGAIN;
        return -1;
    }
    ssize_t n = recv(slot->fd, buffer, cap, AIC_RT_NET_RECV_FLAGS);
    if (n > 0) {
        slot->kept.next_pos += (int64_t)n;
    } else if (n < 0) {
        *out_error = aic_rt_net_last_socket_error();
    }
    return n;
}

/* Reads the next bytes of a TCP stream, first those that went back into it. Returns
 * their number, 0 at the end of the stream, or -1 with the reason in `*out_error`.
 * `*out_pos` is the position of the first byte. The caller has entered the slot and
 * waited for the data. */
static ssize_t aic_rt_net_read_now(
    AicNetSlot* slot,
    char* buffer,
    size_t cap,
    int64_t* out_pos,
    int* out_error
) {
    *out_error = 0;
    pthread_mutex_lock(&slot->read_mutex);
    ssize_t n = (ssize_t)aic_rt_kept_take(&slot->kept, buffer, cap, out_pos);
    if (n == 0) {
        *out_pos = slot->kept.next_pos;
        n = aic_rt_net_read_new(slot, buffer, cap, out_error);
    }
    pthread_mutex_unlock(&slot->read_mutex);
    return n;
}

/* Whether a read of the socket can wait for the data itself, which saves the call of
 * aic_rt_net_wait_open before it. The system ends such a read after
 * AIC_RT_NET_CLOSE_CHECK_MS, and that is not exact, so the call must have more time `left`. */
static int aic_rt_net_read_can_wait(AicNetSlot* slot, int64_t left) {
#ifdef MSG_DONTWAIT
    if (left < 2 * AIC_RT_NET_CLOSE_CHECK_MS) {
        return 0;
    }
    int limit = atomic_load(&slot->read_limit);
    if (limit == 0) {
        struct timeval time = {0, AIC_RT_NET_CLOSE_CHECK_MS * 1000};
        int rc = setsockopt(slot->fd, SOL_SOCKET, SO_RCVTIMEO, &time, sizeof(time));
        limit = rc == 0 ? 1 : -1;
        atomic_store(&slot->read_limit, limit);
    }
    return limit > 0;
#else
    (void)slot;
    (void)left;
    return 0;
#endif
}

/* Reads the next bytes of a TCP stream like aic_rt_net_read_now, and waits for them for a
 * short time. The error is EAGAIN when none came, or when the read cannot wait: the caller
 * then waits with aic_rt_net_wait_news. With `keeps`, the bytes stay in the stream, and not in
 * `buffer`: they can be a part of a secret. */
static ssize_t aic_rt_net_read_waiting(
    AicNetSlot* slot,
    char* buffer,
    size_t cap,
    int64_t left,
    int keeps,
    int64_t* out_pos,
    int* out_error
) {
    *out_error = EAGAIN;
    if (!aic_rt_net_read_can_wait(slot, left)) {
        return -1;
    }
    pthread_mutex_lock(&slot->read_mutex);
    int is_free = !slot->reading && atomic_load(&slot->kept.len) == 0;
    int64_t pos = slot->kept.next_pos;
    slot->reading |= is_free;
    pthread_mutex_unlock(&slot->read_mutex);
    if (!is_free) {
        return -1;
    }
    /* The socket is in non-blocking mode while another thread sends. Then this does not wait. */
    ssize_t n = recv(slot->fd, buffer, cap, 0);
    int err = n < 0 ? aic_rt_net_last_socket_error() : 0;
    *out_error = err == EINTR ? EAGAIN : err;
    pthread_mutex_lock(&slot->read_mutex);
    slot->reading = 0;
    size_t len = n > 0 ? (size_t)n : 0;
    slot->kept.next_pos += (int64_t)len;
    if (keeps) {
        aic_rt_kept_put(&slot->kept, pos, buffer, len);
        aic_rt_erase(buffer, len);
        aic_rt_net_tell(&slot->news);
    } else if (atomic_load(&slot->kept.len) > 0) {
        /* Bytes from before these went back into the stream during the wait. */
        aic_rt_kept_put(&slot->kept, pos, buffer, len);
        n = (ssize_t)aic_rt_kept_take(&slot->kept, buffer, cap, &pos);
        aic_rt_net_tell(&slot->news);
    }
    pthread_mutex_unlock(&slot->read_mutex);
    if (atomic_load(&slot->kept.len) > 0) {
        aic_rt_async_look(&slot->async);
    }
    *out_pos = pos;
    return n;
}

static int64_t aic_rt_net_split_host_port(const char* addr, char** out_host, char** out_port) {
    if (out_host != NULL) {
        *out_host = NULL;
    }
    if (out_port != NULL) {
        *out_port = NULL;
    }
    if (addr == NULL || addr[0] == '\0' || out_host == NULL || out_port == NULL) {
        return 6;
    }

    const char* host_ptr = addr;
    size_t host_len = 0;
    const char* port_ptr = NULL;
    if (addr[0] == '[') {
        const char* close = strchr(addr, ']');
        if (close == NULL || close[1] != ':') {
            return 6;
        }
        host_ptr = addr + 1;
        host_len = (size_t)(close - host_ptr);
        port_ptr = close + 2;
    } else {
        const char* first_colon = strchr(addr, ':');
        const char* last_colon = strrchr(addr, ':');
        if (last_colon == NULL) {
            return 6;
        }
        if (first_colon != last_colon) {
            return 6;
        }
        host_ptr = addr;
        host_len = (size_t)(last_colon - addr);
        port_ptr = last_colon + 1;
    }

    if (port_ptr == NULL || port_ptr[0] == '\0') {
        return 6;
    }

    char* host = aic_rt_copy_bytes(host_ptr, host_len);
    char* port = aic_rt_copy_bytes(port_ptr, strlen(port_ptr));
    *out_host = host;
    *out_port = port;
    return 0;
}

static int64_t aic_rt_net_resolve(
    const char* host,
    const char* port,
    int socktype,
    int flags,
    int allow_wildcard,
    struct addrinfo** out
) {
    if (out == NULL) {
        return 6;
    }
    *out = NULL;
    if (!aic_rt_net_socket_ensure_initialized()) {
        return 7;
    }
    if (port == NULL || port[0] == '\0') {
        return 6;
    }
    if (!allow_wildcard && (host == NULL || host[0] == '\0')) {
        return 6;
    }
    struct addrinfo hints;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = socktype;
    hints.ai_flags = flags;
    const char* host_arg = (host != NULL && host[0] != '\0') ? host : NULL;
    int rc = getaddrinfo(host_arg, port, &hints, out);
    if (rc != 0) {
        return aic_rt_net_map_gai_error(rc);
    }
    if (*out == NULL) {
        return 1;
    }
    return 0;
}

static char* aic_rt_net_format_sockaddr(const struct sockaddr* addr, socklen_t addr_len) {
    if (addr == NULL) {
        return NULL;
    }
    if (!aic_rt_net_socket_ensure_initialized()) {
        return NULL;
    }
#ifndef _WIN32
    if (addr->sa_family == AF_UNIX) {
        /* The path. The end that connected has none. */
        const struct sockaddr_un* file = (const struct sockaddr_un*)addr;
        size_t start = offsetof(struct sockaddr_un, sun_path);
        size_t room = addr_len > start ? addr_len - start : 0;
        room = room > sizeof(file->sun_path) ? sizeof(file->sun_path) : room;
        return aic_rt_copy_bytes(file->sun_path, strnlen(file->sun_path, room));
    }
#endif
    char host[NI_MAXHOST];
    char serv[NI_MAXSERV];
    int rc = getnameinfo(
        addr,
        addr_len,
        host,
        sizeof(host),
        serv,
        sizeof(serv),
        NI_NUMERICHOST | NI_NUMERICSERV
    );
    if (rc != 0) {
        return NULL;
    }
    size_t host_n = strlen(host);
    size_t serv_n = strlen(serv);
    int need_brackets = strchr(host, ':') != NULL;
    size_t out_n = host_n + serv_n + (need_brackets ? 3 : 1);
    char* out = (char*)malloc(out_n + 1);
    if (need_brackets) {
        snprintf(out, out_n + 1, "[%s]:%s", host, serv);
    } else {
        snprintf(out, out_n + 1, "%s:%s", host, serv);
    }
    return out;
}

int64_t aic_rt_net_tcp_accept(int64_t listener, int64_t timeout_ms, int64_t* out_handle);
int64_t aic_rt_net_tcp_send(
    int64_t handle,
    const char* payload_ptr,
    int64_t payload_len,
    int64_t payload_cap,
    int64_t* out_sent
);
int64_t aic_rt_net_tcp_send_timeout(
    int64_t handle,
    const char* payload_ptr,
    int64_t payload_len,
    int64_t payload_cap,
    int64_t timeout_ms,
    int64_t* out_sent
);
int64_t aic_rt_net_tcp_recv(
    int64_t handle,
    int64_t max_bytes,
    int64_t timeout_ms,
    char** out_ptr,
    int64_t* out_len
);
int64_t aic_rt_tls_send_timeout(
    int64_t tls_handle,
    const char* payload_ptr,
    int64_t payload_len,
    int64_t payload_cap,
    int64_t timeout_ms,
    int64_t* out_sent
);
int64_t aic_rt_tls_recv(
    int64_t tls_handle,
    int64_t max_bytes,
    int64_t timeout_ms,
    char** out_ptr,
    int64_t* out_len
);

#define AIC_RT_NET_ASYNC_WORKER_CAP 32
/* What a program without a setting gets, see aic_rt_net_async_pressure. */
#define AIC_RT_NET_ASYNC_QUEUE_DEFAULT 64
#define AIC_RT_ASYNC_OP_SEND 1
#define AIC_RT_ASYNC_OP_RECV 2
#define AIC_RT_ASYNC_OP_ACCEPT 3
/* The events of a socket. An error is one for everybody. */
#define AIC_RT_ASYNC_READ 1
#define AIC_RT_ASYNC_WRITE 2
#define AIC_RT_ASYNC_ERROR 4
#define AIC_RT_ASYNC_ALL (AIC_RT_ASYNC_READ | AIC_RT_ASYNC_WRITE | AIC_RT_ASYNC_ERROR)
/* A send over TLS waits until another thread has sent its message. */
#define AIC_RT_ASYNC_TURN 8

/*
 * An `AsyncIntOp` or `AsyncStringOp` can stand for an operation of `std.net` or of
 * `std.tls`. The mark in the number says that it is one of `std.tls`, so the use
 * counters of the two tables leave this bit free.
 */
#define AIC_RT_TLS_OP_MARK (INT64_C(1) << 61)
#define AIC_RT_ASYNC_OP_TABLE_INIT(type) \
    {.slot_size = sizeof(type), .use_mask = AIC_RT_HANDLE_USE_MASK >> 1}

/* The error codes that differ between `std.net` and `std.tls`. Both have 7 for an error of the
 * system and 9 for a cancelled operation. */
typedef struct {
    int64_t closed;
    int64_t timeout;
    int64_t not_found;
    int64_t invalid;
} AicAsyncCodes;

static const AicAsyncCodes aic_rt_async_codes[2] = {
    {.closed = 8, .timeout = 4, .not_found = 1, .invalid = 6},
    {.closed = 6, .timeout = 8, .not_found = 5, .invalid = 5},
};

typedef struct AicAsyncSet AicAsyncSet;

/* An operation in a set, see aic_rt_async_set_add. */
typedef struct AicAsyncNote {
    struct AicAsyncNote* next;   /* in `notes` of the operation, or in `over` of the set */
    struct AicAsyncNote* before; /* in `waiting` of the set */
    struct AicAsyncNote* after;
    AicAsyncSet* set;
    int64_t op_id; /* the note counts as one owner of the operation */
    int64_t key;
} AicAsyncNote;

/* Operations of which a thread waits for the next one that is over. `mutex` guards the lists.
 * Take it after the mutex of an operation. */
struct AicAsyncSet {
    AicSlotHeader header;
    pthread_mutex_t mutex;
    pthread_cond_t cond;
    AicAsyncNote* waiting;
    AicAsyncNote* over; /* in the order in which the operations ended */
    AicAsyncNote* over_last;
};

/* An operation of `std.net` or `std.tls` that goes on while the program does something else.
 * The owners are the values of the program; without them the operation is abandoned, and only a
 * caller that waits at that moment can still get the result. A thread that uses the operation
 * has entered its slot, and its loop enters it until the operation is over. */
struct AicAsyncOp {
    AicOwnedSlot owned_slot;
    /* These do not change. */
    int is_tls;
    int kind;
    int64_t handle; /* of the socket or the TLS stream */
    int64_t max_bytes;
    char* payload_ptr;
    int64_t payload_len;
    /* `mutex` guards the fields up to `watches`. Before `done`, the loop writes the result. */
    pthread_mutex_t mutex;
    pthread_cond_t cond;
    int done;
    int claimed; /* one caller waits for the result, or took it */
    int gives_up; /* that caller waits without a limit, and only as long as there is an owner */
    int abandoned;
    int64_t err_code;
    int64_t out_int; /* for a receive, the position of the text in the stream */
    char* out_string_ptr;
    int64_t out_string_len;
    AicAsyncNote* notes;
    struct AicAsyncWatch* watches; /* borrowed by the vectors in wait_many */
    /* The mutex of the loop guards the rest. */
    AicAsyncSocket* socket; /* its slot is entered; NULL when the operation is over */
    AicAsyncOp* previous;
    AicAsyncOp* next;
    int events;   /* what the operation waits for, or 0 before its first try */
    int has_mode; /* the socket is in non-blocking mode for this operation */
    int has_turn; /* a send over TLS that has `writing` of the stream */
    int64_t sent;
    int64_t deadline_ms; /* INT64_MAX without a limit */
    size_t deadline_index;
};

/*
 * A loop is a thread that waits for all sockets with operations at the same time. A socket
 * belongs to one loop, so its operations keep their order.
 *
 * `mutex` guards the loop and the operations of its sockets. Each thread that starts, cancels
 * or closes something takes it and does the work itself, also the first try to read or write.
 * The thread of the loop is only there for sockets that get ready and for limits of time. It
 * does not hold the mutex while it sleeps. No call under this mutex waits for a peer.
 *
 * Take it before the mutex of an operation, of a TLS stream, or of the reads of a socket.
 */
typedef struct {
    pthread_mutex_t mutex;
    pthread_cond_t changed; /* an operation is over, or the thread has ended */
    pthread_t thread;
    int is_running;
    int has_to_stop;
    int poller;        /* epoll or kqueue, or -1 */
    int needs_poll;    /* the system refused a socket: use `poll` until nothing waits */
    uint64_t poller_use; /* another number for each poller */
    int wake_ends[2];  /* a pipe that wakes the thread, or -1 */
    int is_woken;      /* the pipe has a byte */
    int64_t sleeps_until; /* 0 while the thread works */
    AicAsyncSocket* sockets; /* those with operations */
    int64_t net_ops;
    int64_t tls_ops;
    AicAsyncOp** deadlines; /* a heap: the first one ends first */
    size_t deadline_count;
    size_t deadline_cap;
} AicAsyncLoop;

typedef struct {
    uint64_t data; /* from aic_rt_async_event_data */
    int ready;
} AicAsyncEvent;

/* How many events a thread takes at a time from epoll or kqueue. */
#define AIC_RT_ASYNC_EVENT_CAP 256
/* The longest sleep of a thread that nobody can wake, and of any other thread: a system can
 * refuse a longer time. */
#define AIC_RT_ASYNC_SLICE_MS 25
#define AIC_RT_ASYNC_DAY_MS 86400000

static AicSlotTable aic_rt_net_async_ops = AIC_RT_ASYNC_OP_TABLE_INIT(AicAsyncOp);
static AicSlotTable aic_rt_tls_async_ops = AIC_RT_ASYNC_OP_TABLE_INIT(AicAsyncOp);
static AicSlotTable aic_rt_async_sets = AIC_RT_SLOT_TABLE_INIT(AicAsyncSet);
static AicAsyncLoop aic_rt_async_loops[AIC_RT_NET_ASYNC_WORKER_CAP];
static atomic_int aic_rt_net_async_drains = 0;
static int64_t aic_rt_net_async_op_limit = AIC_RT_SLOT_MAX;
static int64_t aic_rt_net_async_queue_limit = AIC_RT_NET_ASYNC_QUEUE_DEFAULT;
static int64_t aic_rt_tls_async_op_limit = AIC_RT_SLOT_MAX;
static int64_t aic_rt_net_async_worker_limit = 1;
static pthread_once_t aic_rt_net_async_limits_once = PTHREAD_ONCE_INIT;

static void aic_rt_net_async_limits_init(void) {
    aic_rt_net_limits_ensure();
    aic_rt_net_async_op_limit = aic_rt_env_parse_bounded_long(
        "LIYANA_RT_LIMIT_NET_ASYNC_OPS",
        AIC_RT_SLOT_MAX,
        1,
        AIC_RT_SLOT_MAX
    );
    aic_rt_net_async_queue_limit = aic_rt_env_parse_bounded_long(
        "LIYANA_RT_LIMIT_NET_ASYNC_QUEUE",
        AIC_RT_NET_ASYNC_QUEUE_DEFAULT,
        1,
        AIC_RT_SLOT_MAX
    );
    aic_rt_tls_async_op_limit = aic_rt_env_parse_bounded_long(
        "LIYANA_RT_LIMIT_TLS_ASYNC_OPS",
        AIC_RT_SLOT_MAX,
        1,
        AIC_RT_SLOT_MAX
    );
    aic_rt_net_async_worker_limit = aic_rt_env_parse_bounded_long(
        "LIYANA_RT_LIMIT_NET_ASYNC_WORKERS",
        1,
        1,
        AIC_RT_NET_ASYNC_WORKER_CAP
    );
    for (int64_t i = 0; i < aic_rt_net_async_worker_limit; ++i) {
        AicAsyncLoop* loop = &aic_rt_async_loops[i];
        (void)pthread_mutex_init(&loop->mutex, NULL);
        (void)pthread_cond_init(&loop->changed, NULL);
        loop->poller = -1;
        loop->wake_ends[0] = -1;
        loop->wake_ends[1] = -1;
    }
}

static void aic_rt_net_async_limits_ensure(void) {
    (void)pthread_once(&aic_rt_net_async_limits_once, aic_rt_net_async_limits_init);
}

static AicAsyncLoop* aic_rt_async_loop_of(int64_t handle) {
    aic_rt_net_async_limits_ensure();
    return &aic_rt_async_loops[(uint32_t)handle % (uint32_t)aic_rt_net_async_worker_limit];
}

static void aic_rt_async_op_leave(AicAsyncOp** op_ptr) {
    AicAsyncOp* op = *op_ptr;
    *op_ptr = NULL;
    if (op == NULL || !aic_rt_slot_leave(op)) {
        return;
    }
    free(op->payload_ptr);
    op->payload_ptr = NULL;
    free(op->out_string_ptr);
    op->out_string_ptr = NULL;
    pthread_cond_destroy(&op->cond);
    pthread_mutex_destroy(&op->mutex);
    aic_rt_slot_put(op->is_tls ? &aic_rt_tls_async_ops : &aic_rt_net_async_ops, op);
}

/* `id` is the number that the program has. */
static AicAsyncOp* aic_rt_async_op_enter(int64_t id) {
    return (AicAsyncOp*)(id > AIC_RT_TLS_OP_MARK
                             ? aic_rt_slot_enter(&aic_rt_tls_async_ops, id - AIC_RT_TLS_OP_MARK)
                             : aic_rt_slot_enter(&aic_rt_net_async_ops, id));
}

#define AIC_RT_USE_ASYNC_OP(op, id) \
    AicAsyncOp* op AIC_RT_ON_EXIT(aic_rt_async_op_leave) = aic_rt_async_op_enter(id)

static int aic_rt_net_async_make_deadline(int64_t timeout_ms, struct timespec* out_deadline) {
    if (timeout_ms < 0 || out_deadline == NULL) {
        return EINVAL;
    }
    if (clock_gettime(CLOCK_REALTIME, out_deadline) != 0) {
        return EINVAL;
    }
    out_deadline->tv_sec += (time_t)(timeout_ms / 1000);
    out_deadline->tv_nsec += (int64_t)((timeout_ms % 1000) * 1000000L);
    if (out_deadline->tv_nsec >= 1000000000L) {
        out_deadline->tv_sec += out_deadline->tv_nsec / 1000000000L;
        out_deadline->tv_nsec = out_deadline->tv_nsec % 1000000000L;
    }
    return 0;
}

/* ---- The poller: epoll, kqueue, or `poll` and `select` ---- */

#if defined(__APPLE__) || defined(__FreeBSD__) || defined(__OpenBSD__) || defined(__NetBSD__)
#define AIC_RT_ASYNC_KQUEUE 1
#endif

/* The system gives this number back with each event. It has the use counter of the slot, so an
 * event for a socket that is closed by now reaches nobody. 0 is the pipe of the loop. */
static uint64_t aic_rt_async_event_data(const AicAsyncSocket* socket) {
    return (uint64_t)socket->handle << 1 | (uint64_t)socket->is_tls;
}

static int aic_rt_async_poller_open(void) {
#if defined(__linux__)
    return epoll_create1(EPOLL_CLOEXEC);
#elif defined(AIC_RT_ASYNC_KQUEUE)
    return kqueue();
#else
    return -1;
#endif
}

/* Changes the events that the poller reports for `fd`. Returns 0 when the system refuses it. */
static int aic_rt_async_poller_change(
    int poller,
    aic_rt_socket_t fd,
    uint64_t data,
    int before,
    int after
) {
#if defined(__linux__)
    struct epoll_event event;
    memset(&event, 0, sizeof(event));
    event.events = ((after & AIC_RT_ASYNC_READ) != 0 ? EPOLLIN : 0) |
                   ((after & AIC_RT_ASYNC_WRITE) != 0 ? EPOLLOUT : 0);
    event.data.u64 = data;
    if (after == 0) {
        return before == 0 || epoll_ctl(poller, EPOLL_CTL_DEL, fd, &event) == 0 || errno == ENOENT;
    }
    return epoll_ctl(poller, before == 0 ? EPOLL_CTL_ADD : EPOLL_CTL_MOD, fd, &event) == 0;
#elif defined(AIC_RT_ASYNC_KQUEUE)
    static const int events[2] = {AIC_RT_ASYNC_READ, AIC_RT_ASYNC_WRITE};
    static const int filters[2] = {EVFILT_READ, EVFILT_WRITE};
    for (int i = 0; i < 2; ++i) {
        if (((before ^ after) & events[i]) == 0) {
            continue;
        }
        int is_new = (after & events[i]) != 0;
        struct kevent change;
        EV_SET(&change, fd, filters[i], is_new ? EV_ADD : EV_DELETE, 0, 0, (void*)(uintptr_t)data);
        if (kevent(poller, &change, 1, NULL, 0, NULL) != 0 && (is_new || errno != ENOENT)) {
            return 0;
        }
    }
    return 1;
#else
    (void)poller;
    (void)fd;
    (void)data;
    (void)before;
    (void)after;
    return 0;
#endif
}

/* Sleeps until something happens, at most `timeout_ms` (below 0: no limit). Returns the number
 * of events, or -1 when the poller does not work. */
static int aic_rt_async_poller_wait(int poller, int64_t timeout_ms, AicAsyncEvent* events) {
    int count = 0;
#if defined(__linux__)
    struct epoll_event found[AIC_RT_ASYNC_EVENT_CAP];
    int len = epoll_wait(poller, found, AIC_RT_ASYNC_EVENT_CAP, (int)timeout_ms);
    if (len < 0) {
        return errno == EINTR ? 0 : -1;
    }
    for (int i = 0; i < len; ++i) {
        uint32_t all = found[i].events;
        events[count].data = found[i].data.u64;
        events[count].ready = ((all & (EPOLLIN | EPOLLPRI)) != 0 ? AIC_RT_ASYNC_READ : 0) |
                              ((all & EPOLLOUT) != 0 ? AIC_RT_ASYNC_WRITE : 0) |
                              ((all & (EPOLLERR | EPOLLHUP)) != 0 ? AIC_RT_ASYNC_ERROR : 0);
        count += 1;
    }
#elif defined(AIC_RT_ASYNC_KQUEUE)
    struct kevent found[AIC_RT_ASYNC_EVENT_CAP];
    struct timespec limit = {(time_t)(timeout_ms / 1000), (long)(timeout_ms % 1000) * 1000000L};
    int len = kevent(
        poller, NULL, 0, found, AIC_RT_ASYNC_EVENT_CAP, timeout_ms < 0 ? NULL : &limit
    );
    if (len < 0) {
        return errno == EINTR ? 0 : -1;
    }
    for (int i = 0; i < len; ++i) {
        events[count].data = (uint64_t)(uintptr_t)found[i].udata;
        events[count].ready =
            found[i].filter == EVFILT_WRITE ? AIC_RT_ASYNC_WRITE : AIC_RT_ASYNC_READ;
        count += 1;
    }
#else
    (void)poller;
    (void)timeout_ms;
    (void)events;
#endif
    return count;
}

/* ---- The operations of a loop. The caller of each function holds the mutex of the loop. ---- */

static void aic_rt_async_wake(AicAsyncLoop* loop) {
#ifndef _WIN32
    if (loop->sleeps_until == 0 || loop->is_woken || loop->wake_ends[1] < 0) {
        return;
    }
    char byte = 1;
    ssize_t written = 0;
    do {
        written = write(loop->wake_ends[1], &byte, 1);
    } while (written < 0 && errno == EINTR);
    loop->is_woken = written == 1;
#else
    (void)loop;
#endif
}

static void aic_rt_async_deadline_place(AicAsyncLoop* loop, AicAsyncOp* op, size_t index) {
    loop->deadlines[index] = op;
    op->deadline_index = index;
}

/* Moves `op` from the free place `index` to where it belongs. */
static void aic_rt_async_deadline_move(AicAsyncLoop* loop, AicAsyncOp* op, size_t index) {
    while (index > 0) {
        size_t parent = (index - 1) / 2;
        if (loop->deadlines[parent]->deadline_ms <= op->deadline_ms) {
            break;
        }
        aic_rt_async_deadline_place(loop, loop->deadlines[parent], index);
        index = parent;
    }
    for (;;) {
        size_t child = 2 * index + 1;
        if (child + 1 < loop->deadline_count &&
            loop->deadlines[child + 1]->deadline_ms < loop->deadlines[child]->deadline_ms) {
            child += 1;
        }
        if (child >= loop->deadline_count ||
            loop->deadlines[child]->deadline_ms >= op->deadline_ms) {
            break;
        }
        aic_rt_async_deadline_place(loop, loop->deadlines[child], index);
        index = child;
    }
    aic_rt_async_deadline_place(loop, op, index);
}

static void aic_rt_async_deadline_add(AicAsyncLoop* loop, AicAsyncOp* op) {
    if (op->deadline_ms == INT64_MAX) {
        return;
    }
    if (loop->deadline_count == loop->deadline_cap) {
        loop->deadline_cap = loop->deadline_cap == 0 ? 64 : 2 * loop->deadline_cap;
        loop->deadlines = (AicAsyncOp**)aic_rt_sys_realloc(
            loop->deadlines, loop->deadline_cap * sizeof(loop->deadlines[0])
        );
    }
    loop->deadline_count += 1;
    aic_rt_async_deadline_move(loop, op, loop->deadline_count - 1);
}

static void aic_rt_async_deadline_remove(AicAsyncLoop* loop, AicAsyncOp* op) {
    if (op->deadline_ms == INT64_MAX) {
        return;
    }
    loop->deadline_count -= 1;
    AicAsyncOp* last = loop->deadlines[loop->deadline_count];
    if (last != op) {
        aic_rt_async_deadline_move(loop, last, op->deadline_index);
    }
}

static AicAsyncQueue* aic_rt_async_queue_of(AicAsyncSocket* socket, const AicAsyncOp* op) {
    return &socket->queues[op->kind == AIC_RT_ASYNC_OP_SEND];
}

static void aic_rt_async_link(AicAsyncLoop* loop, AicAsyncSocket* socket, AicAsyncOp* op) {
    AicAsyncQueue* queue = aic_rt_async_queue_of(socket, op);
    op->socket = socket;
    op->previous = queue->last;
    op->next = NULL;
    *(queue->last == NULL ? &queue->first : &queue->last->next) = op;
    queue->last = op;
    if (atomic_fetch_add(&socket->count, 1) == 0) {
        socket->previous = NULL;
        socket->next = loop->sockets;
        if (loop->sockets != NULL) {
            loop->sockets->previous = socket;
        }
        loop->sockets = socket;
    }
    *(op->is_tls ? &loop->tls_ops : &loop->net_ops) += 1;
    aic_rt_async_deadline_add(loop, op);
}

static void aic_rt_async_unlink(AicAsyncLoop* loop, AicAsyncOp* op) {
    AicAsyncSocket* socket = op->socket;
    AicAsyncQueue* queue = aic_rt_async_queue_of(socket, op);
    *(op->previous == NULL ? &queue->first : &op->previous->next) = op->next;
    *(op->next == NULL ? &queue->last : &op->next->previous) = op->previous;
    if (atomic_fetch_sub(&socket->count, 1) == 1) {
        *(socket->previous == NULL ? &loop->sockets : &socket->previous->next) = socket->next;
        if (socket->next != NULL) {
            socket->next->previous = socket->previous;
        }
    }
    *(op->is_tls ? &loop->tls_ops : &loop->net_ops) -= 1;
    aic_rt_async_deadline_remove(loop, op);
    op->socket = NULL;
}

static AicAsyncSocket* aic_rt_tls_async_enter(int64_t handle);
static void aic_rt_tls_async_leave(AicAsyncSocket* socket);
static void aic_rt_tls_async_turn_ends(AicAsyncSocket* socket);
static int aic_rt_tls_async_step(AicAsyncOp* op);
static void aic_rt_tls_async_keep(int64_t handle, int64_t pos, const char* bytes, size_t len);
static int64_t aic_rt_tls_handle_error(int64_t handle);

static AicAsyncSocket* aic_rt_async_socket_enter(int is_tls, int64_t handle) {
    if (is_tls) {
        return aic_rt_tls_async_enter(handle);
    }
    AicNetSlot* slot = (AicNetSlot*)aic_rt_slot_enter(&aic_rt_net_sockets, handle);
    return slot == NULL ? NULL : &slot->async;
}

static void aic_rt_async_socket_leave(AicAsyncSocket** socket_ptr) {
    AicAsyncSocket* socket = *socket_ptr;
    *socket_ptr = NULL;
    if (socket != NULL && socket->is_tls) {
        aic_rt_tls_async_leave(socket);
    } else if (socket != NULL) {
        (void)aic_rt_net_socket_leave((AicNetSlot*)socket->slot);
    }
}

#define AIC_RT_USE_ASYNC_SOCKET(socket, is_tls, handle) \
    AicAsyncSocket* socket AIC_RT_ON_EXIT(aic_rt_async_socket_leave) = \
        aic_rt_async_socket_enter(is_tls, handle)

static void aic_rt_async_set_notify(AicAsyncNote* note);
static void aic_rt_async_watches_ready(AicAsyncOp* op);

/* Gives the result to the program. Without an owner and without a caller that waits, the
 * operation ends here. Then it was a send, or it has no result, see aic_rt_async_abandon. */
static void aic_rt_async_publish(AicAsyncOp* op) {
    pthread_mutex_lock(&op->mutex);
    op->done = 1;
    aic_rt_async_watches_ready(op);
    while (op->notes != NULL) {
        AicAsyncNote* note = op->notes;
        op->notes = note->next;
        aic_rt_async_set_notify(note);
    }
    pthread_cond_broadcast(&op->cond);
    if (op->abandoned && !op->claimed) {
        op->claimed = 1;
        (void)aic_rt_slot_end(op);
    }
    pthread_mutex_unlock(&op->mutex);
}

/* The operation is over, and its result is in it. A caller that takes the result waits until
 * this thread has left the operation, and then the socket is free too. */
static void aic_rt_async_finish(AicAsyncLoop* loop, AicAsyncOp* op) {
    AicAsyncSocket* socket = op->socket;
    aic_rt_async_unlink(loop, op);
    if (op->has_turn) {
        op->has_turn = 0;
        aic_rt_tls_async_turn_ends(socket);
    }
    if (op->has_mode) {
        op->has_mode = 0;
        aic_rt_net_nonblocking_end((AicNetSlot*)socket->slot);
    }
    aic_rt_async_publish(op);
    aic_rt_async_socket_leave(&socket);
    aic_rt_async_op_leave(&op);
    (void)pthread_cond_broadcast(&loop->changed);
}

/* Runs an operation of `std.net` as far as it goes. No call waits here. Returns 1 when the
 * operation is over. */
static int aic_rt_net_async_step(AicAsyncOp* op) {
    AicNetSlot* slot = (AicNetSlot*)op->socket->slot;
    int err = 0;
    if (op->kind == AIC_RT_ASYNC_OP_ACCEPT) {
        op->events = AIC_RT_ASYNC_READ;
        struct sockaddr_storage peer;
        socklen_t peer_len = (socklen_t)sizeof(peer);
        aic_rt_socket_t client_fd = accept(slot->fd, (struct sockaddr*)&peer, &peer_len);
        if (client_fd != AIC_RT_INVALID_SOCKET) {
            /* The new socket can inherit the non-blocking mode of the listener. */
            (void)aic_rt_net_set_nonblocking_state(client_fd, 0);
            op->err_code =
                aic_rt_net_alloc_handle(client_fd, AIC_RT_NET_KIND_TCP_STREAM, &op->out_int);
            return 1;
        }
        err = aic_rt_net_last_socket_error();
    } else if (op->kind == AIC_RT_ASYNC_OP_SEND) {
        op->events = AIC_RT_ASYNC_WRITE;
        int flags = 0;
#ifdef MSG_NOSIGNAL
        flags |= MSG_NOSIGNAL;
#endif
#ifdef MSG_DONTWAIT
        flags |= MSG_DONTWAIT;
#endif
        size_t left = (size_t)(op->payload_len - op->sent);
        ssize_t count = left == 0 ? 0 : send(slot->fd, op->payload_ptr + op->sent, left, flags);
        if (count >= 0) {
            op->sent += (int64_t)count;
            op->out_int = op->sent;
            return op->sent >= op->payload_len;
        }
        err = aic_rt_net_last_socket_error();
    } else {
        op->events = AIC_RT_ASYNC_READ;
        size_t cap = aic_rt_net_read_size(op->max_bytes);
        if (cap == 0) {
            /* A read of 0 bytes looks like the end of the stream. */
            op->out_string_ptr = aic_rt_copy_bytes("", 0);
            return 1;
        }
        char* buffer = (char*)malloc(cap + 1);
        ssize_t count = aic_rt_net_read_now(slot, buffer, cap, &op->out_int, &err);
        if (count > 0) {
            buffer[(size_t)count] = '\0';
            op->out_string_ptr = buffer;
            op->out_string_len = (int64_t)count;
            return 1;
        }
        free(buffer);
        if (count == 0) {
            op->err_code = 8;
            return 1;
        }
    }
    if (err == EINTR || aic_rt_net_is_would_block(err)) {
        return 0;
    }
    op->err_code = aic_rt_net_call_error(slot, err);
    return 1;
}

/* Makes the poller report the events `wanted`. It keeps the others, because the next operation
 * often waits for the same event, until one of them comes and nobody wants it (`is_useless`). */
static void aic_rt_async_watch(
    AicAsyncLoop* loop,
    AicAsyncSocket* socket,
    int is_useless,
    int wanted
) {
    int watched = socket->poller_use == loop->poller_use ? socket->watched : 0;
    is_useless = is_useless && (watched & ~wanted) != 0;
    if (!is_useless && (wanted & ~watched) == 0) {
        return;
    }
    if (loop->poller >= 0 && !loop->needs_poll) {
        int after = is_useless ? wanted : watched | wanted;
        if (aic_rt_async_poller_change(
                loop->poller, socket->fd, aic_rt_async_event_data(socket), watched, after
            )) {
            socket->watched = after;
            socket->poller_use = loop->poller_use;
            atomic_store(&socket->was_watched, 1);
            return;
        }
        loop->needs_poll = 1;
    }
    aic_rt_async_wake(loop);
}

/* Lets the operations of a socket go on, in the order of their start. `ready` says what
 * happened at the socket. An operation that was not tried yet gets its try in each case. The
 * caller has entered the slot of the socket itself. */
static void aic_rt_async_run(AicAsyncLoop* loop, AicAsyncSocket* socket, int ready) {
    int wanted_before = 0;
    int wanted = 0;
    for (int i = 0; i < 2; ++i) {
        AicAsyncOp* op = socket->queues[i].first;
        wanted_before |= op == NULL ? 0 : op->events;
        while ((op = socket->queues[i].first) != NULL) {
            if (aic_rt_slot_is_closing(socket->slot)) {
                op->err_code = aic_rt_async_codes[op->is_tls].closed;
            } else if (op->events != 0 &&
                       (ready & (op->events | AIC_RT_ASYNC_ERROR)) == 0) {
                break;
            } else if (!(op->is_tls ? aic_rt_tls_async_step(op) : aic_rt_net_async_step(op))) {
                break;
            }
            aic_rt_async_finish(loop, op);
        }
        wanted |= op == NULL ? 0 : op->events & AIC_RT_ASYNC_ALL;
    }
    aic_rt_async_watch(loop, socket, ready != 0 && (ready & wanted_before) == 0, wanted);
}

/* Ends an operation without a result. */
static void aic_rt_async_stop(AicAsyncLoop* loop, AicAsyncOp* op, int64_t err) {
    AicAsyncSocket* socket = op->socket;
    AicAsyncQueue* queue = aic_rt_async_queue_of(socket, op);
    int was_first = queue->first == op;
    aic_rt_slot_enter_again(socket->slot);
    op->err_code = err;
    aic_rt_async_finish(loop, op);
    if (was_first && queue->first != NULL) {
        aic_rt_async_run(loop, socket, AIC_RT_ASYNC_ALL);
    }
    aic_rt_async_socket_leave(&socket);
}

static void aic_rt_async_poller_stop(AicAsyncLoop* loop) {
    if (loop->poller >= 0) {
        (void)aic_rt_net_close_fd((aic_rt_socket_t)loop->poller);
        loop->poller = -1;
    }
    loop->poller_use += 1;
}

/* Without a poller, the loop waits with `poll` or `select`. */
static void aic_rt_async_poller_start(AicAsyncLoop* loop) {
    aic_rt_async_poller_stop(loop);
    loop->needs_poll = 0;
#ifndef _WIN32
    loop->poller = aic_rt_async_poller_open();
    if (loop->poller >= 0 && loop->wake_ends[0] >= 0 &&
        !aic_rt_async_poller_change(
            loop->poller, loop->wake_ends[0], 0, 0, AIC_RT_ASYNC_READ
        )) {
        aic_rt_async_poller_stop(loop);
    }
#endif
}

/* ---- The thread of a loop ---- */

/* The same as aic_rt_async_poller_wait, with `poll` or `select`. The caller holds the mutex,
 * and this function gives it up while it waits. A socket that closes meanwhile has no
 * operations any more, so its event reaches nobody. */
static int aic_rt_async_poll_wait(
    AicAsyncLoop* loop,
    int64_t timeout_ms,
    AicAsyncEvent** events_ptr,
    size_t* cap_ptr
) {
    size_t len = 1;
    for (AicAsyncSocket* socket = loop->sockets; socket != NULL; socket = socket->next) {
        len += 1;
    }
    if (len > *cap_ptr) {
        *cap_ptr = 2 * len;
        *events_ptr =
            (AicAsyncEvent*)aic_rt_sys_realloc(*events_ptr, *cap_ptr * sizeof(AicAsyncEvent));
    }
    AicAsyncEvent* events = *events_ptr;
#ifdef _WIN32
    fd_set wanted[3];
    for (int i = 0; i < 3; ++i) {
        FD_ZERO(&wanted[i]);
    }
    aic_rt_socket_t* sockets = (aic_rt_socket_t*)aic_rt_sys_malloc(len * sizeof(aic_rt_socket_t));
#else
    struct pollfd* pollers = (struct pollfd*)aic_rt_sys_calloc(len, sizeof(struct pollfd));
#endif
    size_t used = 0;
#ifndef _WIN32
    pollers[used].fd = loop->wake_ends[0];
    pollers[used].events = POLLIN;
    events[used].data = 0;
    used += 1;
#endif
    for (AicAsyncSocket* socket = loop->sockets; socket != NULL; socket = socket->next) {
        int all = 0;
        for (int i = 0; i < 2; ++i) {
            all |= socket->queues[i].first == NULL ? 0 : socket->queues[i].first->events;
        }
        all &= AIC_RT_ASYNC_ALL;
        events[used].data = aic_rt_async_event_data(socket);
#ifdef _WIN32
        /* `select` takes only so many sockets. The others get a try after each wait. */
        int fits = used < FD_SETSIZE;
        events[used].ready = fits ? 0 : AIC_RT_ASYNC_ALL;
        sockets[used] = socket->fd;
        if (fits) {
            if ((all & AIC_RT_ASYNC_READ) != 0) {
                FD_SET(socket->fd, &wanted[0]);
            }
            if ((all & AIC_RT_ASYNC_WRITE) != 0) {
                FD_SET(socket->fd, &wanted[1]);
            }
            FD_SET(socket->fd, &wanted[2]);
        }
#else
        /* `poll` reports errors also without another event. With nothing to wait for, that
         * would be again and again. */
        pollers[used].fd = all == 0 ? -1 : socket->fd;
        pollers[used].events = (short)(((all & AIC_RT_ASYNC_READ) != 0 ? POLLIN : 0) |
                                       ((all & AIC_RT_ASYNC_WRITE) != 0 ? POLLOUT : 0));
#endif
        used += 1;
    }
    pthread_mutex_unlock(&loop->mutex);
    int count = 0;
#ifdef _WIN32
    if (used == 0) {
        aic_rt_time_sleep_ms(timeout_ms);
    } else {
        struct timeval limit = {(long)(timeout_ms / 1000), (long)(timeout_ms % 1000) * 1000};
        if (select(0, &wanted[0], &wanted[1], &wanted[2], &limit) < 0) {
            for (int i = 0; i < 3; ++i) {
                FD_ZERO(&wanted[i]);
            }
        }
        for (size_t i = 0; i < used; ++i) {
            for (int kind = 0; i < FD_SETSIZE && kind < 3; ++kind) {
                events[i].ready |= FD_ISSET(sockets[i], &wanted[kind]) ? 1 << kind : 0;
            }
            if (events[i].ready != 0) {
                events[count++] = events[i];
            }
        }
    }
    aic_rt_sys_free(sockets);
#else
    int found = poll(pollers, (nfds_t)used, (int)timeout_ms);
    for (size_t i = 0; found > 0 && i < used; ++i) {
        short all = pollers[i].revents;
        if (all != 0) {
            events[count].data = events[i].data;
            events[count].ready = ((all & POLLIN) != 0 ? AIC_RT_ASYNC_READ : 0) |
                                  ((all & POLLOUT) != 0 ? AIC_RT_ASYNC_WRITE : 0) |
                                  ((all & ~(POLLIN | POLLOUT)) != 0 ? AIC_RT_ASYNC_ERROR : 0);
            count += 1;
        }
    }
    aic_rt_sys_free(pollers);
#endif
    pthread_mutex_lock(&loop->mutex);
    return count;
}

/* One sleep of the thread of a loop, and the work after it. */
static void aic_rt_async_turn(AicAsyncLoop* loop, AicAsyncEvent** events_ptr, size_t* cap_ptr) {
    int64_t until = loop->deadline_count > 0 ? loop->deadlines[0]->deadline_ms : INT64_MAX;
    int64_t timeout_ms = until == INT64_MAX ? -1 : aic_rt_net_time_left(until);
    timeout_ms = timeout_ms > AIC_RT_ASYNC_DAY_MS ? AIC_RT_ASYNC_DAY_MS : timeout_ms;
    if (loop->wake_ends[0] < 0 && (timeout_ms < 0 || timeout_ms > AIC_RT_ASYNC_SLICE_MS)) {
        timeout_ms = AIC_RT_ASYNC_SLICE_MS;
    }
    if (loop->poller >= 0 && loop->needs_poll) {
        aic_rt_async_poller_stop(loop);
    } else if (loop->poller < 0 && loop->sockets == NULL) {
        aic_rt_async_poller_start(loop);
    }
    int count = 0;
    loop->sleeps_until = until;
    if (loop->poller >= 0) {
        pthread_mutex_unlock(&loop->mutex);
        count = aic_rt_async_poller_wait(loop->poller, timeout_ms, *events_ptr);
        pthread_mutex_lock(&loop->mutex);
        loop->needs_poll |= count < 0;
    } else {
        count = aic_rt_async_poll_wait(loop, timeout_ms, events_ptr, cap_ptr);
    }
    loop->sleeps_until = 0;
    for (int i = 0; i < count; ++i) {
        AicAsyncEvent event = (*events_ptr)[i];
        if (event.data == 0) {
#ifndef _WIN32
            char byte = 0;
            while (read(loop->wake_ends[0], &byte, 1) < 0 && errno == EINTR) {
            }
#endif
            loop->is_woken = 0;
            continue;
        }
        /* This thread is in the slot only while it has the mutex. So a close, which takes the
         * mutex too, returns after the descriptor is closed. */
        AicAsyncSocket* socket =
            aic_rt_async_socket_enter((int)(event.data & 1), (int64_t)(event.data >> 1));
        if (socket != NULL) {
            aic_rt_async_run(loop, socket, event.ready);
            aic_rt_async_socket_leave(&socket);
        }
        /* The threads of the program want to start and to cancel operations too. */
        pthread_mutex_unlock(&loop->mutex);
        pthread_mutex_lock(&loop->mutex);
    }
    while (loop->deadline_count > 0 &&
           aic_rt_net_time_left(loop->deadlines[0]->deadline_ms) == 0) {
        AicAsyncOp* op = loop->deadlines[0];
        aic_rt_async_stop(loop, op, aic_rt_async_codes[op->is_tls].timeout);
    }
}

static void* aic_rt_async_loop_main(void* raw) {
    AicAsyncLoop* loop = (AicAsyncLoop*)raw;
    size_t cap = AIC_RT_ASYNC_EVENT_CAP;
    AicAsyncEvent* events = (AicAsyncEvent*)aic_rt_sys_malloc(cap * sizeof(AicAsyncEvent));
    pthread_mutex_lock(&loop->mutex);
    while (!loop->has_to_stop) {
        aic_rt_async_turn(loop, &events, &cap);
    }
    pthread_mutex_unlock(&loop->mutex);
    aic_rt_sys_free(events);
    return NULL;
}

/* What a loop has besides its thread. The caller holds the mutex. */
static void aic_rt_async_loop_release(AicAsyncLoop* loop) {
    aic_rt_async_poller_stop(loop);
#ifndef _WIN32
    aic_rt_proc_drop_fd(&loop->wake_ends[0]);
    aic_rt_proc_drop_fd(&loop->wake_ends[1]);
#endif
    loop->is_woken = 0;
    aic_rt_sys_free(loop->deadlines);
    loop->deadlines = NULL;
    loop->deadline_cap = 0;
}

/* Starts the thread when there is none. The caller holds the mutex. Returns 0 when the system
 * gives no thread. */
static int aic_rt_async_loop_start(AicAsyncLoop* loop) {
    while (loop->has_to_stop) {
        pthread_cond_wait(&loop->changed, &loop->mutex);
    }
    if (loop->is_running) {
        return 1;
    }
    if (!aic_rt_net_socket_ensure_initialized()) {
        return 0;
    }
#ifndef _WIN32
    if (aic_rt_proc_pipe_pair(loop->wake_ends) != 0) {
        aic_rt_proc_drop_fd(&loop->wake_ends[0]);
        aic_rt_proc_drop_fd(&loop->wake_ends[1]);
    }
#endif
    aic_rt_async_poller_start(loop);
    if (pthread_create(&loop->thread, NULL, aic_rt_async_loop_main, loop) != 0) {
        aic_rt_async_loop_release(loop);
        return 0;
    }
    loop->is_running = 1;
    return 1;
}

/* Ends the thread of a loop without operations. */
static void aic_rt_async_loop_stop(AicAsyncLoop* loop) {
    pthread_mutex_lock(&loop->mutex);
    while (loop->has_to_stop) {
        pthread_cond_wait(&loop->changed, &loop->mutex);
    }
    if (loop->is_running && loop->sockets == NULL) {
        loop->has_to_stop = 1;
        aic_rt_async_wake(loop);
        pthread_mutex_unlock(&loop->mutex);
        (void)pthread_join(loop->thread, NULL);
        pthread_mutex_lock(&loop->mutex);
        aic_rt_async_loop_release(loop);
        loop->is_running = 0;
        loop->has_to_stop = 0;
        pthread_cond_broadcast(&loop->changed);
    }
    pthread_mutex_unlock(&loop->mutex);
}

/* ---- What threads of the program call ---- */

/* Another thread changed something that the poller does not see, such as bytes that went back
 * into the stream. The caller has entered the slot of the socket. */
static void aic_rt_async_look(AicAsyncSocket* socket) {
    if (atomic_load(&socket->count) == 0) {
        return;
    }
    AicAsyncLoop* loop = aic_rt_async_loop_of(socket->handle);
    pthread_mutex_lock(&loop->mutex);
    aic_rt_async_run(loop, socket, AIC_RT_ASYNC_ALL);
    pthread_mutex_unlock(&loop->mutex);
}

/* The handle of the socket is closed. Ends the operations and takes the socket out of the
 * poller: the system does that itself only when no process has the descriptor any more. The
 * caller has entered the slot. */
static void aic_rt_async_close(AicAsyncSocket* socket) {
    if (!aic_rt_slot_is_shared(socket->slot) && atomic_load(&socket->was_watched) == 0) {
        return;
    }
    AicAsyncLoop* loop = aic_rt_async_loop_of(socket->handle);
    pthread_mutex_lock(&loop->mutex);
    aic_rt_async_run(loop, socket, AIC_RT_ASYNC_ALL);
    if (loop->poller >= 0 && socket->poller_use == loop->poller_use && socket->watched != 0) {
        (void)aic_rt_async_poller_change(
            loop->poller, socket->fd, aic_rt_async_event_data(socket), socket->watched, 0
        );
        socket->watched = 0;
    }
    pthread_mutex_unlock(&loop->mutex);
}

/* Prepares the socket for an operation. Returns 0 or the error of the operation. */
static int64_t aic_rt_async_check_socket(AicAsyncOp* op, AicAsyncSocket* socket) {
    if (op->is_tls) {
        return socket == NULL ? aic_rt_tls_handle_error(op->handle) : 0;
    }
    if (socket == NULL) {
        return aic_rt_net_handle_error(NULL, op->handle);
    }
    AicNetSlot* slot = (AicNetSlot*)socket->slot;
    int is_accept = op->kind == AIC_RT_ASYNC_OP_ACCEPT;
    if (slot->kind != (is_accept ? AIC_RT_NET_KIND_TCP_LISTENER : AIC_RT_NET_KIND_TCP_STREAM)) {
        return 6;
    }
    /* A call under the mutex of the loop must not wait. MSG_DONTWAIT is enough for `recv`, and
     * on Linux for `send`. macOS ignores it there. */
#if defined(__linux__)
    if (!is_accept) {
        return 0;
    }
#elif defined(MSG_DONTWAIT)
    if (op->kind == AIC_RT_ASYNC_OP_RECV) {
        return 0;
    }
#endif
    int64_t err = aic_rt_net_nonblocking_begin(slot);
    op->has_mode = err == 0;
    return err;
}

/* Starts an operation, and tries at once whether it can go on. Below 0, `timeout_ms` means that
 * there is no limit. `payload` belongs to the operation, or is released here on failure. An
 * error of the socket is the result of the operation. */
static int64_t aic_rt_async_submit(
    int is_tls,
    int kind,
    int64_t handle,
    int64_t max_bytes,
    int64_t timeout_ms,
    char* payload,
    int64_t payload_len,
    int64_t* out_op
) {
    AicAsyncLoop* loop = aic_rt_async_loop_of(handle);
    AicSlotTable* table = is_tls ? &aic_rt_tls_async_ops : &aic_rt_net_async_ops;
    int64_t limit = is_tls ? aic_rt_tls_async_op_limit : aic_rt_net_async_op_limit;
    int64_t err = 0;
    AicAsyncOp* op = NULL;
    pthread_mutex_lock(&loop->mutex);
    if (!is_tls && atomic_load(&aic_rt_net_async_drains) > 0) {
        err = 4;
    } else if (!aic_rt_async_loop_start(loop)) {
        err = 7;
    } else {
        op = (AicAsyncOp*)aic_rt_slot_take(table, limit);
        err = op != NULL ? 0 : is_tls ? 8 : 7;
    }
    if (op != NULL && pthread_mutex_init(&op->mutex, NULL) != 0) {
        aic_rt_slot_put(table, op);
        err = 7;
    } else if (op != NULL && pthread_cond_init(&op->cond, NULL) != 0) {
        pthread_mutex_destroy(&op->mutex);
        aic_rt_slot_put(table, op);
        err = 7;
    }
    if (err != 0) {
        pthread_mutex_unlock(&loop->mutex);
        free(payload);
        return err;
    }
    atomic_store(&op->owned_slot.owners, 1);
    op->is_tls = is_tls;
    op->kind = kind;
    op->handle = handle;
    op->max_bytes = max_bytes;
    op->payload_ptr = payload;
    op->payload_len = payload_len;
    op->done = 0;
    op->claimed = 0;
    op->gives_up = 0;
    op->abandoned = 0;
    op->err_code = 0;
    op->out_int = 0;
    op->out_string_ptr = NULL;
    op->out_string_len = 0;
    op->notes = NULL;
    op->watches = NULL;
    op->socket = NULL;
    op->events = 0;
    op->has_mode = 0;
    op->has_turn = 0;
    op->sent = 0;
    op->deadline_ms = timeout_ms < 0 ? INT64_MAX : aic_rt_net_deadline(timeout_ms);
    int64_t handle_of_op = aic_rt_slot_open(op);
    if (out_op != NULL) {
        *out_op = handle_of_op + (is_tls ? AIC_RT_TLS_OP_MARK : 0);
    }
    /* The loop leaves the operation when it is over. That can be before this returns. */
    aic_rt_slot_enter_again(op);
    AIC_RT_USE_ASYNC_SOCKET(socket, is_tls, handle);
    op->err_code = aic_rt_async_check_socket(op, socket);
    if (op->err_code != 0) {
        aic_rt_async_publish(op);
        aic_rt_async_op_leave(&op);
    } else {
        aic_rt_slot_enter_again(socket->slot);
        aic_rt_async_link(loop, socket, op);
        aic_rt_async_run(loop, socket, 0);
        if (loop->deadline_count > 0 && loop->deadlines[0]->deadline_ms < loop->sleeps_until) {
            aic_rt_async_wake(loop);
        }
    }
    pthread_mutex_unlock(&loop->mutex);
    return 0;
}

/* Puts what an operation got from the peer back into the stream, and closes a connection that
 * it accepted. Nothing changes the operation any more. */
static void aic_rt_async_give_back(const AicAsyncOp* op) {
    if (op->err_code != 0 || op->kind == AIC_RT_ASYNC_OP_SEND) {
        return;
    }
    if (op->kind == AIC_RT_ASYNC_OP_ACCEPT) {
        (void)aic_rt_net_socket_close(
            op->out_int, AIC_RT_NET_KIND_TCP_STREAM, AIC_RT_NET_KIND_TCP_STREAM
        );
        return;
    }
    size_t len = (size_t)op->out_string_len;
    if (op->is_tls) {
        aic_rt_tls_async_keep(op->handle, op->out_int, op->out_string_ptr, len);
    } else {
        (void)aic_rt_net_keep(op->handle, op->out_int, op->out_string_ptr, len);
    }
}

/* No value stands for the operation any more. A send goes on, and its place is free after it.
 * Any other operation ends now, and what it got goes back. While a caller waits for the
 * result, that caller calls this again when it gives up, with `has_waited`. The caller has
 * entered the slot. */
static void aic_rt_async_abandon(AicAsyncOp* op, int has_waited) {
    AicAsyncLoop* loop = aic_rt_async_loop_of(op->handle);
    pthread_mutex_lock(&loop->mutex);
    pthread_mutex_lock(&op->mutex);
    op->abandoned = 1;
    if (has_waited) {
        op->claimed = 0;
    } else if (op->claimed && op->gives_up) {
        pthread_cond_broadcast(&op->cond);
    }
    int is_free = !op->claimed;
    int is_done = op->done;
    if (is_free && is_done) {
        op->claimed = 1;
        (void)aic_rt_slot_end(op);
    }
    pthread_mutex_unlock(&op->mutex);
    if (is_free && !is_done && op->kind != AIC_RT_ASYNC_OP_SEND) {
        aic_rt_async_stop(loop, op, 9);
    }
    pthread_mutex_unlock(&loop->mutex);
    if (is_free && is_done) {
        aic_rt_async_give_back(op);
    }
}

/* A copy of an `AsyncIntOp` or `AsyncStringOp`. */
void aic_rt_async_op_retain(int64_t id) {
    AIC_RT_USE_ASYNC_OP(op, id);
    if (op != NULL) {
        aic_rt_count(AIC_RT_OP_RETAIN_OWNER, 1);
        (void)atomic_fetch_add_explicit(&op->owned_slot.owners, 1, memory_order_relaxed);
    }
}

/* An `AsyncIntOp` or `AsyncStringOp` goes away. */
int64_t aic_rt_async_op_end(int64_t id) {
    AIC_RT_USE_ASYNC_OP(op, id);
    if (op != NULL && atomic_fetch_sub(&op->owned_slot.owners, 1) == 1) {
        aic_rt_async_abandon(op, 0);
    }
    return 0;
}

/* The time limits of aic_rt_async_take besides a number of milliseconds. */
#define AIC_RT_ASYNC_NO_WAIT (-1)
#define AIC_RT_ASYNC_NO_LIMIT INT64_MAX

/* Takes the result of an operation and closes its handle. `want_text` says which result the
 * caller expects. With AIC_RT_ASYNC_NO_WAIT it returns -1 while there is no result. */
static int64_t aic_rt_async_take(
    int is_tls,
    int64_t id,
    int want_text,
    int64_t timeout_ms,
    int64_t* out_value,
    char** out_ptr,
    int64_t* out_len
) {
    const AicAsyncCodes* codes = &aic_rt_async_codes[is_tls];
    if (is_tls ? id < AIC_RT_TLS_OP_MARK
               : aic_rt_handle_index(id, aic_rt_net_async_op_limit) < 0) {
        return codes->invalid;
    }
    AIC_RT_USE_ASYNC_OP(op, id);
    if (op == NULL) {
        return codes->not_found;
    }
    pthread_mutex_lock(&op->mutex);
    int64_t err = 0;
    if ((op->kind == AIC_RT_ASYNC_OP_RECV) != want_text) {
        err = codes->invalid;
    } else if (op->claimed || op->abandoned) {
        err = codes->not_found;
    } else if (!op->done && timeout_ms == AIC_RT_ASYNC_NO_WAIT) {
        err = -1;
    }
    if (err != 0) {
        pthread_mutex_unlock(&op->mutex);
        return err;
    }
    op->claimed = 1;
    int wait_rc = 0;
    if (timeout_ms == AIC_RT_ASYNC_NO_LIMIT) {
        op->gives_up = 1;
        while (!op->done && !op->abandoned) {
            pthread_cond_wait(&op->cond, &op->mutex);
        }
        op->gives_up = 0;
        wait_rc = ETIMEDOUT;
    } else if (!op->done) {
        struct timespec deadline;
        wait_rc = aic_rt_net_async_make_deadline(timeout_ms, &deadline);
        while (wait_rc == 0 && !op->done) {
            wait_rc = pthread_cond_timedwait(&op->cond, &op->mutex, &deadline);
        }
    }
    if (!op->done) {
        int is_abandoned = op->abandoned;
        op->claimed = is_abandoned;
        pthread_mutex_unlock(&op->mutex);
        if (is_abandoned) {
            aic_rt_async_abandon(op, 1);
        }
        return wait_rc == ETIMEDOUT ? codes->timeout : 7;
    }
    err = op->err_code;
    if (err == 0 && out_value != NULL) {
        *out_value = op->out_int;
    }
    if (err == 0 && out_ptr != NULL) {
        *out_ptr = op->out_string_ptr;
        op->out_string_ptr = NULL;
    }
    if (err == 0 && out_len != NULL) {
        *out_len = op->out_string_len;
    }
    pthread_mutex_unlock(&op->mutex);
    /* The thread that finished the operation leaves the socket and then the operation. When this
     * call returns, both slots are free for the next call of this thread. */
    (void)aic_rt_slot_end(op);
    aic_rt_slot_wait_alone(op);
    return err;
}

static int64_t aic_rt_async_cancel(int is_tls, int64_t id, int64_t* out_cancelled) {
    AIC_RT_USE_ASYNC_OP(op, id);
    if (op == NULL) {
        return aic_rt_async_codes[is_tls].not_found;
    }
    AicAsyncLoop* loop = aic_rt_async_loop_of(op->handle);
    pthread_mutex_lock(&loop->mutex);
    if (op->socket != NULL) {
        aic_rt_async_stop(loop, op, 9);
        if (out_cancelled != NULL) {
            *out_cancelled = 1;
        }
    }
    pthread_mutex_unlock(&loop->mutex);
    return 0;
}

static int64_t aic_rt_async_active(int is_tls) {
    aic_rt_net_async_limits_ensure();
    int64_t active = 0;
    for (int64_t i = 0; i < aic_rt_net_async_worker_limit; ++i) {
        AicAsyncLoop* loop = &aic_rt_async_loops[i];
        pthread_mutex_lock(&loop->mutex);
        active += is_tls ? loop->tls_ops : loop->net_ops;
        pthread_mutex_unlock(&loop->mutex);
    }
    return active;
}

int64_t aic_rt_net_async_accept_submit(int64_t listener, int64_t timeout_ms, int64_t* out_op) {
    AIC_RT_SANDBOX_BLOCK_NET("async_accept_submit", 2);
    if (out_op != NULL) {
        *out_op = 0;
    }
    if (timeout_ms < 0) {
        return 6;
    }
    return aic_rt_async_submit(0, AIC_RT_ASYNC_OP_ACCEPT, listener, 0, timeout_ms, NULL, 0, out_op);
}

int64_t aic_rt_net_async_send_submit(
    int64_t handle,
    const char* payload_ptr,
    int64_t payload_len,
    int64_t payload_cap,
    int64_t* out_op
) {
    (void)payload_cap;
    AIC_RT_SANDBOX_BLOCK_NET("async_send_submit", 2);
    if (out_op != NULL) {
        *out_op = 0;
    }
    if (payload_len < 0 || (payload_len > 0 && payload_ptr == NULL)) {
        return 6;
    }
    char* payload = aic_rt_copy_bytes(payload_ptr, (size_t)payload_len);
    return aic_rt_async_submit(
        0, AIC_RT_ASYNC_OP_SEND, handle, 0, -1, payload, payload_len, out_op
    );
}

int64_t aic_rt_net_async_recv_submit(
    int64_t handle,
    int64_t max_bytes,
    int64_t timeout_ms,
    int64_t* out_op
) {
    AIC_RT_SANDBOX_BLOCK_NET("async_recv_submit", 2);
    if (out_op != NULL) {
        *out_op = 0;
    }
    if (max_bytes < 0 || timeout_ms < 0) {
        return 6;
    }
    return aic_rt_async_submit(
        0, AIC_RT_ASYNC_OP_RECV, handle, max_bytes, timeout_ms, NULL, 0, out_op
    );
}

int64_t aic_rt_net_async_wait_int(int64_t op_handle, int64_t timeout_ms, int64_t* out_value) {
    AIC_RT_SANDBOX_BLOCK_NET("async_wait_int", 2);
    if (out_value != NULL) {
        *out_value = 0;
    }
    if (timeout_ms < 0) {
        return 6;
    }
    return aic_rt_async_take(0, op_handle, 0, timeout_ms, out_value, NULL, NULL);
}

int64_t aic_rt_net_async_wait_string(
    int64_t op_handle,
    int64_t timeout_ms,
    char** out_ptr,
    int64_t* out_len
) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("async_wait_string", 2);
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (timeout_ms < 0) {
        return 6;
    }
    return aic_rt_async_take(0, op_handle, 1, timeout_ms, NULL, out_ptr, out_len);
}

int64_t aic_rt_net_async_cancel(int64_t op_handle, int64_t* out_cancelled) {
    AIC_RT_SANDBOX_BLOCK_NET("async_cancel", 2);
    if (out_cancelled != NULL) {
        *out_cancelled = 0;
    }
    if (aic_rt_handle_index(op_handle, aic_rt_slot_table_len(&aic_rt_net_async_ops)) < 0) {
        return 6;
    }
    return aic_rt_async_cancel(0, op_handle, out_cancelled);
}

/* Waits for the operations of `std.net` that run, and refuses new ones until then. Then it ends
 * the threads, except one that still has operations of `std.tls`. */
int64_t aic_rt_net_async_shutdown(void) {
    AIC_RT_SANDBOX_BLOCK_NET("async_shutdown", 2);
    aic_rt_net_async_limits_ensure();
    (void)atomic_fetch_add(&aic_rt_net_async_drains, 1);
    for (int64_t i = 0; i < aic_rt_net_async_worker_limit; ++i) {
        AicAsyncLoop* loop = &aic_rt_async_loops[i];
        pthread_mutex_lock(&loop->mutex);
        while (loop->net_ops > 0) {
            pthread_cond_wait(&loop->changed, &loop->mutex);
        }
        pthread_mutex_unlock(&loop->mutex);
        aic_rt_async_loop_stop(loop);
    }
    (void)atomic_fetch_sub(&aic_rt_net_async_drains, 1);
    return 0;
}

int64_t aic_rt_net_async_pressure(
    int64_t* out_active_ops,
    int64_t* out_queue_depth,
    int64_t* out_op_limit,
    int64_t* out_queue_limit
) {
    AIC_RT_SANDBOX_BLOCK_NET("async_pressure", 2);
    int64_t active_ops = aic_rt_async_active(0);
    if (out_active_ops != NULL) {
        *out_active_ops = active_ops;
    }
    if (out_queue_depth != NULL) {
        /* Each operation starts at once. */
        *out_queue_depth = 0;
    }
    if (out_op_limit != NULL) {
        *out_op_limit = aic_rt_net_async_op_limit;
    }
    if (out_queue_limit != NULL) {
        *out_queue_limit = aic_rt_net_async_queue_limit;
    }
    return 0;
}

/* ---- Sets of operations, for the next one that is over ---- */

/* The operation of `note` is over. The caller holds the mutex of the operation, and the note is
 * not in the list of the operation any more. */
static void aic_rt_async_set_notify(AicAsyncNote* note) {
    AicAsyncSet* set = note->set;
    pthread_mutex_lock(&set->mutex);
    *(note->before == NULL ? &set->waiting : &note->before->after) = note->after;
    if (note->after != NULL) {
        note->after->before = note->before;
    }
    note->next = NULL;
    *(set->over == NULL ? &set->over : &set->over_last->next) = note;
    set->over_last = note;
    pthread_cond_signal(&set->cond);
    pthread_mutex_unlock(&set->mutex);
}

/* Takes the first operation that is over out of the set, or returns NULL. The caller holds the
 * mutex of the set. */
static AicAsyncNote* aic_rt_async_set_pop(AicAsyncSet* set) {
    AicAsyncNote* note = set->over;
    if (note != NULL) {
        set->over = note->next;
    }
    return note;
}

/* Takes an operation out of the set that is not over. Does nothing when it ends meanwhile: then
 * it is in the other list. The set is closed, so nobody else removes notes. */
static void aic_rt_async_set_forget(AicAsyncNote* note, int64_t op_id) {
    AIC_RT_USE_ASYNC_OP(op, op_id);
    if (op == NULL) {
        return;
    }
    pthread_mutex_lock(&op->mutex);
    AicAsyncNote** place = &op->notes;
    while (*place != NULL && *place != note) {
        place = &(*place)->next;
    }
    int is_there = *place != NULL;
    if (is_there) {
        *place = note->next;
        aic_rt_async_set_notify(note);
    }
    pthread_mutex_unlock(&op->mutex);
}

static void aic_rt_async_set_leave(AicAsyncSet** set_ptr) {
    AicAsyncSet* set = *set_ptr;
    *set_ptr = NULL;
    if (set == NULL || !aic_rt_slot_leave(set)) {
        return;
    }
    for (;;) {
        pthread_mutex_lock(&set->mutex);
        AicAsyncNote* note = aic_rt_async_set_pop(set);
        AicAsyncNote* waiting = note == NULL ? set->waiting : NULL;
        int64_t op_id = waiting == NULL ? 0 : waiting->op_id;
        pthread_mutex_unlock(&set->mutex);
        if (note != NULL) {
            (void)aic_rt_async_op_end(note->op_id);
            free(note);
        } else if (waiting != NULL) {
            aic_rt_async_set_forget(waiting, op_id);
        } else {
            break;
        }
    }
    pthread_cond_destroy(&set->cond);
    pthread_mutex_destroy(&set->mutex);
    aic_rt_slot_put(&aic_rt_async_sets, set);
}

#define AIC_RT_USE_ASYNC_SET(set, handle) \
    AicAsyncSet* set AIC_RT_ON_EXIT(aic_rt_async_set_leave) = \
        (AicAsyncSet*)aic_rt_slot_enter(&aic_rt_async_sets, handle)

int64_t aic_rt_net_async_set_new(int64_t* out_set) {
    if (out_set != NULL) {
        *out_set = 0;
    }
    AicAsyncSet* set = (AicAsyncSet*)aic_rt_slot_take(&aic_rt_async_sets, AIC_RT_SLOT_MAX);
    if (set == NULL) {
        return 7;
    }
    if (pthread_mutex_init(&set->mutex, NULL) != 0) {
        aic_rt_slot_put(&aic_rt_async_sets, set);
        return 7;
    }
    if (pthread_cond_init(&set->cond, NULL) != 0) {
        pthread_mutex_destroy(&set->mutex);
        aic_rt_slot_put(&aic_rt_async_sets, set);
        return 7;
    }
    set->waiting = NULL;
    set->over = NULL;
    set->over_last = NULL;
    int64_t handle = aic_rt_slot_open(set);
    if (out_set != NULL) {
        *out_set = handle;
    }
    return 0;
}

/* Adds an operation. The set has an owner of it until aic_rt_net_async_set_next returns `key`,
 * once, after the operation is over. */
int64_t aic_rt_net_async_set_add(int64_t set_handle, int64_t op_id, int64_t key) {
    AIC_RT_USE_ASYNC_SET(set, set_handle);
    if (set == NULL) {
        return 6;
    }
    AIC_RT_USE_ASYNC_OP(op, op_id);
    if (op == NULL) {
        int is_invalid = op_id < AIC_RT_TLS_OP_MARK &&
            aic_rt_handle_index(op_id, aic_rt_net_async_op_limit) < 0;
        return is_invalid ? 6 : 1;
    }
    AicAsyncNote* note = (AicAsyncNote*)malloc(sizeof(AicAsyncNote));
    note->next = NULL;
    note->before = NULL;
    note->set = set;
    note->op_id = op_id;
    note->key = key;
    aic_rt_async_op_retain(op_id);
    pthread_mutex_lock(&op->mutex);
    pthread_mutex_lock(&set->mutex);
    note->after = set->waiting;
    if (set->waiting != NULL) {
        set->waiting->before = note;
    }
    set->waiting = note;
    pthread_mutex_unlock(&set->mutex);
    if (op->done) {
        aic_rt_async_set_notify(note);
    } else {
        note->next = op->notes;
        op->notes = note;
    }
    pthread_mutex_unlock(&op->mutex);
    return 0;
}

/* Waits until an operation of the set is over, and takes it out of the set. */
int64_t aic_rt_net_async_set_next(int64_t set_handle, int64_t timeout_ms, int64_t* out_key) {
    if (out_key != NULL) {
        *out_key = 0;
    }
    AIC_RT_USE_ASYNC_SET(set, set_handle);
    struct timespec deadline;
    if (set == NULL || timeout_ms < 0 ||
        aic_rt_net_async_make_deadline(timeout_ms, &deadline) != 0) {
        return 6;
    }
    pthread_mutex_lock(&set->mutex);
    AicAsyncNote* note = aic_rt_async_set_pop(set);
    int wait_rc = 0;
    while (note == NULL && set->waiting != NULL && wait_rc == 0) {
        wait_rc = pthread_cond_timedwait(&set->cond, &set->mutex, &deadline);
        note = aic_rt_async_set_pop(set);
    }
    int is_empty = note == NULL && set->waiting == NULL;
    pthread_mutex_unlock(&set->mutex);
    if (note == NULL) {
        return is_empty ? 1 : wait_rc == ETIMEDOUT ? 4 : 7;
    }
    if (out_key != NULL) {
        *out_key = note->key;
    }
    (void)aic_rt_async_op_end(note->op_id);
    free(note);
    return 0;
}

int64_t aic_rt_net_async_set_close(int64_t set_handle) {
    AicAsyncSet* set = (AicAsyncSet*)aic_rt_slot_close(&aic_rt_async_sets, set_handle);
    if (set == NULL) {
        return 1;
    }
    aic_rt_async_set_leave(&set);
    return 0;
}

/* wait_many borrows a vector of one-word handles. A buffer has one index,
 * including the slots before or after a shorter view. The buffer owns the
 * handles. A watch never adds an owner or keeps a slot entered between calls.
 *
 * The directory lock protects only lookup and membership. One owner changes
 * or frees the buffer, so no wait can be using it then. Shared readers take
 * 'fill' to install the changed watches once. They drop it before sleeping.
 * An operation can finish at any time. Take its mutex before 'mutex', never
 * the other way around. */
typedef struct AicAsyncIndex AicAsyncIndex;
typedef struct AicAsyncWatch {
    AicAsyncIndex* index; /* NULL while in 'changed' */
    int64_t id;
    struct AicAsyncWatch* next;
    struct AicAsyncWatch** previous; /* link in the operation, under its mutex */
} AicAsyncWatch;

typedef struct AicAsyncWait {
    AicAsyncIndex* index;
    size_t first, end; /* the caller's view */
    size_t selected;   /* end until the first notification in this view */
    struct AicAsyncWait* next;
} AicAsyncWait;

struct AicAsyncIndex {
    AicRtBlock* block;
    AicAsyncIndex* next;
    pthread_mutex_t fill;
    AicAsyncWatch* changed;
    AicAsyncWatch* slots;
    size_t width;
    pthread_mutex_t mutex;
    pthread_cond_t cond;
    AicAsyncWait* waiters;
    /* Binary tree. A nonzero leaf at width + i holds 1 + the selection
     * error (0 for a finished operation). A parent says either side is ready. */
    unsigned char* ready;
};

static void aic_rt_async_mark(AicAsyncIndex* index, size_t slot, unsigned char state) {
    size_t i = index->width + slot;
    index->ready[i] = state;
    while ((i >>= 1) != 0) {
        unsigned char present = index->ready[2 * i] || index->ready[2 * i + 1];
        if (index->ready[i] == present) {
            break;
        }
        index->ready[i] = present;
    }
}

/* Starting at the first leaf, walk up to the next occupied right sibling,
 * then down to its leftmost ready leaf. Nothing outside the view can win. */
static size_t aic_rt_async_lowest(AicAsyncIndex* index, size_t first, size_t end) {
    size_t i = index->width + first;
    while (!index->ready[i]) {
        while (i % 2 != 0) {
            i >>= 1;
        }
        if (i == 0) {
            return end;
        }
        ++i;
    }
    while (i < index->width) {
        i *= 2;
        i += !index->ready[i];
    }
    size_t slot = i - index->width;
    return slot < end ? slot : end;
}

/* Under the operation's mutex, before the slot can close or be reused. */
static void aic_rt_async_watches_ready(AicAsyncOp* op) {
    while (op->watches != NULL) {
        AicAsyncWatch* watch = op->watches;
        op->watches = watch->next;
        watch->previous = NULL;
        AicAsyncIndex* index = watch->index;
        size_t slot = (size_t)(watch - index->slots);
        pthread_mutex_lock(&index->mutex);
        aic_rt_async_mark(index, slot, 1);
        int wake = 0;
        for (AicAsyncWait* w = index->waiters; w != NULL; w = w->next) {
            if (w->selected == w->end && slot >= w->first && slot < w->end) {
                w->selected = slot;
                wake = 1;
            }
        }
        if (wake) {
            pthread_cond_broadcast(&index->cond);
        }
        pthread_mutex_unlock(&index->mutex);
    }
}

/* 'id' includes the generation. A missing slot already published its result
 * and removed the watch. The vector's last release still abandons the op. */
static void aic_rt_async_unwatch(AicAsyncWatch* watch) {
    if (watch->index == NULL || watch->id == 0) {
        return;
    }
    AIC_RT_USE_ASYNC_OP(op, watch->id);
    if (op != NULL) {
        pthread_mutex_lock(&op->mutex);
        if (watch->previous != NULL) {
            *watch->previous = watch->next;
            if (watch->next != NULL) {
                watch->next->previous = watch->previous;
            }
            watch->previous = NULL;
        }
        pthread_mutex_unlock(&op->mutex);
    }
}

static void aic_rt_async_index_watch(AicAsyncIndex* index, size_t slot, int64_t id) {
    AicAsyncWatch* watch = &index->slots[slot];
    watch->index = index;
    watch->id = id;
    AIC_RT_USE_ASYNC_OP(op, id);
    unsigned char state = 0;
    if (op == NULL) {
        /* Like set_add, report a missing handle only if nothing earlier is ready. */
        int invalid = id < AIC_RT_TLS_OP_MARK &&
            aic_rt_handle_index(id, aic_rt_net_async_op_limit) < 0;
        state = 1 + (invalid ? 6 : 1);
    } else {
        pthread_mutex_lock(&op->mutex);
        if (op->done) {
            state = 1;
        } else {
            watch->next = op->watches;
            watch->previous = &op->watches;
            if (watch->next != NULL) {
                watch->next->previous = &watch->next;
            }
            op->watches = watch;
        }
    }
    pthread_mutex_lock(&index->mutex);
    aic_rt_async_mark(index, slot, state);
    pthread_mutex_unlock(&index->mutex);
    if (op != NULL) {
        pthread_mutex_unlock(&op->mutex);
    }
}

static AicAsyncIndex* aic_rt_async_index_new(AicRtBlock* block, size_t count) {
    AicAsyncIndex* index = (AicAsyncIndex*)calloc(1, sizeof(*index));
    if (pthread_mutex_init(&index->fill, NULL) != 0) {
        free(index);
        return NULL;
    }
    if (pthread_mutex_init(&index->mutex, NULL) != 0) {
        pthread_mutex_destroy(&index->fill);
        free(index);
        return NULL;
    }
    if (pthread_cond_init(&index->cond, NULL) != 0) {
        pthread_mutex_destroy(&index->mutex);
        pthread_mutex_destroy(&index->fill);
        free(index);
        return NULL;
    }
    index->block = block;
    index->width = 1;
    while (index->width < count) {
        index->width *= 2;
    }
    index->ready = (unsigned char*)calloc(index->width, 2);
    index->slots = (AicAsyncWatch*)calloc(index->width, sizeof(AicAsyncWatch));
    for (size_t i = 0; i < count; ++i) {
        index->slots[i].next = index->changed;
        index->changed = &index->slots[i];
    }
    for (size_t i = count; i < index->width; ++i) {
        index->slots[i].index = index;
    }
    return index;
}

static void aic_rt_async_index_free(AicAsyncIndex* index) {
    for (size_t i = 0; i < index->width; ++i) {
        aic_rt_async_unwatch(&index->slots[i]);
    }
    pthread_cond_destroy(&index->cond);
    pthread_mutex_destroy(&index->mutex);
    pthread_mutex_destroy(&index->fill);
    free(index->slots);
    free(index->ready);
    free(index);
}

/* Only vectors used by wait_many occupy space here. Their header keeps the
 * same size, and buffers without WAIT never need the directory lock. */
#define AIC_RT_ASYNC_INDEX_BUCKETS 256
static pthread_mutex_t aic_rt_async_index_lock = PTHREAD_MUTEX_INITIALIZER;
static AicAsyncIndex* aic_rt_async_indices[AIC_RT_ASYNC_INDEX_BUCKETS];

static AicAsyncIndex** aic_rt_async_index_find(AicRtBlock* block) {
    size_t bucket = ((uintptr_t)block >> 4) % AIC_RT_ASYNC_INDEX_BUCKETS;
    AicAsyncIndex** place = &aic_rt_async_indices[bucket];
    while (*place != NULL && (*place)->block != block) {
        place = &(*place)->next;
    }
    return place;
}

/* Called on a write, before the new value is available. Unlink immediately
 * and fetch the replacement on the next wait. Repeated writes coalesce. */
static void aic_rt_async_index_change(AicRtBlock* block, int64_t first, int64_t end) {
    pthread_mutex_lock(&aic_rt_async_index_lock);
    AicAsyncIndex** place = aic_rt_async_index_find(block);
    AicAsyncIndex* index = *place;
    if (first < 0 || (size_t)end > index->width) {
        *place = index->next;
        block->meta.committed &= ~AIC_RT_VEC_WAIT;
        pthread_mutex_unlock(&aic_rt_async_index_lock);
        aic_rt_async_index_free(index);
        return;
    }
    pthread_mutex_unlock(&aic_rt_async_index_lock);
    for (int64_t i = first; i < end; ++i) {
        AicAsyncWatch* watch = &index->slots[i];
        if (watch->index != NULL) {
            aic_rt_async_unwatch(watch);
            watch->index = NULL;
            watch->next = index->changed;
            index->changed = watch;
        }
    }
}

#ifndef AIC_RT_NO_WAIT_MANY
static AicAsyncIndex* aic_rt_async_index_get(AicRtBlock* block, size_t count) {
    if (aic_rt_block_count(block) == AIC_RT_COUNT_STATIC) {
        return aic_rt_async_index_new(NULL, count);
    }
    pthread_mutex_lock(&aic_rt_async_index_lock);
    AicAsyncIndex** place = aic_rt_async_index_find(block);
    AicAsyncIndex* index = *place;
    if (index == NULL) {
        index = aic_rt_async_index_new(block, count);
        if (index != NULL) {
            *place = index;
            __atomic_fetch_or(&block->meta.committed, AIC_RT_VEC_WAIT, __ATOMIC_RELAXED);
        }
    }
    pthread_mutex_unlock(&aic_rt_async_index_lock);
    return index;
}

static void aic_rt_async_wait_end(void* arg) {
    AicAsyncWait* wait = (AicAsyncWait*)arg;
    AicAsyncIndex* index = wait->index;
    AicAsyncWait** place = &index->waiters;
    while (*place != wait) {
        place = &(*place)->next;
    }
    *place = wait->next;
    pthread_mutex_unlock(&index->mutex);
    if (index->block == NULL) {
        aic_rt_async_index_free(index);
    }
}

/* Return an index relative to this view. As in a ready set, a sleeping caller
 * gets the first completion. If several have already ended, use the lowest
 * index. Only the normal typed wait takes the result and closes the handle. */
int64_t aic_rt_net_async_first(
    const unsigned char* ptr, int64_t len, int64_t cap, int64_t timeout_ms, int64_t* out
) {
    if (out != NULL) {
        *out = 0;
    }
    if (len <= 0 || timeout_ms < 0 ||
        !aic_rt_vec_validate_parts(ptr, len, cap, NULL, NULL)) {
        return 6;
    }
    unsigned char* base = aic_rt_vec_base(ptr, cap, sizeof(int64_t));
    AicRtBlock* block = aic_rt_block_of(base);
    size_t first = (size_t)((uint64_t)cap >> AIC_RT_VEC_CAP_BITS);
    size_t end = first + (size_t)len;
    size_t count = (size_t)aic_rt_vec_committed(block);
    if (end > count || count > SIZE_MAX / sizeof(int64_t)) {
        return 6;
    }
    AicAsyncIndex* index = aic_rt_async_index_get(block, count);
    if (index == NULL) {
        return 7;
    }
    pthread_mutex_lock(&index->fill);
    while (index->changed != NULL) {
        AicAsyncWatch* watch = index->changed;
        index->changed = watch->next;
        size_t slot = (size_t)(watch - index->slots);
        if (slot < count) {
            int64_t id;
            memcpy(&id, base + slot * sizeof(id), sizeof(id));
            aic_rt_async_index_watch(index, slot, id);
        } else {
            /* A pop or swap_remove shortened the buffer. */
            watch->index = index;
            watch->id = 0;
            pthread_mutex_lock(&index->mutex);
            aic_rt_async_mark(index, slot, 0);
            pthread_mutex_unlock(&index->mutex);
        }
    }
    pthread_mutex_unlock(&index->fill);

    pthread_mutex_lock(&index->mutex);
    AicAsyncWait wait = {index, first, end, aic_rt_async_lowest(index, first, end), index->waiters};
    index->waiters = &wait;
    int64_t status = 0;
#ifndef _WIN32
    pthread_cleanup_push(aic_rt_async_wait_end, &wait);
#endif
    if (wait.selected == end && timeout_ms > 0) {
        struct timespec deadline;
        int rc = aic_rt_net_async_make_deadline(timeout_ms, &deadline);
        while (wait.selected == end && rc == 0) {
            rc = pthread_cond_timedwait(&index->cond, &index->mutex, &deadline);
        }
        if (rc != 0 && rc != ETIMEDOUT) {
            status = 7;
        }
    }
    if (wait.selected != end) {
        status = index->ready[index->width + wait.selected] - 1;
        if (status == 0 && out != NULL) {
            *out = (int64_t)(wait.selected - first);
        }
    } else if (status == 0) {
        status = 4;
    }
#ifdef _WIN32
    aic_rt_async_wait_end(&wait);
#else
    pthread_cleanup_pop(1);
#endif
    return status;
}
#endif

/* The system makes a longer queue as short as its own limit. */
#ifdef _WIN32
#define AIC_RT_NET_LISTEN_QUEUE SOMAXCONN
#else
#define AIC_RT_NET_LISTEN_QUEUE INT_MAX
#endif

int64_t aic_rt_net_tcp_listen(const char* addr_ptr, int64_t addr_len, int64_t addr_cap, int64_t* out_handle) {
    (void)addr_cap;
    AIC_RT_SANDBOX_BLOCK_NET("tcp_listen", 2);
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    char* addr = aic_rt_fs_copy_name(addr_ptr, addr_len);
    if (addr == NULL) {
        return 6;
    }

    char* host = NULL;
    char* port = NULL;
    int64_t split = aic_rt_net_split_host_port(addr, &host, &port);
    free(addr);
    if (split != 0) {
        free(host);
        free(port);
        return split;
    }

    struct addrinfo* infos = NULL;
    int64_t resolved = aic_rt_net_resolve(host, port, SOCK_STREAM, AI_PASSIVE, 1, &infos);
    free(host);
    free(port);
    if (resolved != 0) {
        return resolved;
    }

    int64_t result = 7;
    for (struct addrinfo* ai = infos; ai != NULL; ai = ai->ai_next) {
        aic_rt_socket_t fd = socket(ai->ai_family, ai->ai_socktype, ai->ai_protocol);
        if (fd == AIC_RT_INVALID_SOCKET) {
            result = aic_rt_net_map_errno(aic_rt_net_last_socket_error());
            continue;
        }
        int one = 1;
        setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof(one));
        if (bind(fd, ai->ai_addr, (socklen_t)ai->ai_addrlen) != 0) {
            result = aic_rt_net_map_errno(aic_rt_net_last_socket_error());
            aic_rt_net_close_fd(fd);
            continue;
        }
        if (listen(fd, AIC_RT_NET_LISTEN_QUEUE) != 0) {
            result = aic_rt_net_map_errno(aic_rt_net_last_socket_error());
            aic_rt_net_close_fd(fd);
            continue;
        }
        result = aic_rt_net_alloc_handle(fd, AIC_RT_NET_KIND_TCP_LISTENER, out_handle);
        if (result == 0) {
            break;
        }
    }
    freeaddrinfo(infos);
    return result;
}

int64_t aic_rt_net_tcp_local_addr(int64_t handle, char** out_ptr, int64_t* out_len) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("tcp_local_addr", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }

    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || (slot->kind != AIC_RT_NET_KIND_TCP_LISTENER && slot->kind != AIC_RT_NET_KIND_TCP_STREAM)) {
        return aic_rt_net_handle_error(slot, handle);
    }

    struct sockaddr_storage addr;
    socklen_t addr_len = (socklen_t)sizeof(addr);
    if (getsockname(slot->fd, (struct sockaddr*)&addr, &addr_len) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    char* text = NULL;
#ifndef _WIN32
    if (addr.ss_family == AF_UNIX && slot->kind == AIC_RT_NET_KIND_TCP_LISTENER) {
        /* The system has the path as the program wrote it, which can be a relative one. */
        pthread_mutex_lock(&slot->read_mutex);
        const char* path = slot->file.path;
        text = path == NULL ? NULL : aic_rt_copy_bytes(path, strlen(path));
        pthread_mutex_unlock(&slot->read_mutex);
        if (text == NULL) {
            return 8; /* another thread closes the listener */
        }
    }
#endif
    if (text == NULL) {
        text = aic_rt_net_format_sockaddr((struct sockaddr*)&addr, addr_len);
    }
    if (text == NULL) {
        return 7;
    }
    aic_rt_write_text_out(out_ptr, out_len, text, strlen(text));
    return 0;
}

int64_t aic_rt_net_tcp_accept(int64_t listener, int64_t timeout_ms, int64_t* out_handle) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_accept", 2);
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    AIC_RT_USE_SOCKET(slot, listener);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_LISTENER) {
        return aic_rt_net_handle_error(slot, listener);
    }
    /* Another thread can take the connection between the wait and the accept.
     * The call must not block then, or a close would never end it. */
    int64_t err = aic_rt_net_nonblocking_begin(slot);
    if (err != 0) {
        return err;
    }
    int64_t deadline_ms = aic_rt_net_deadline(timeout_ms);
    for (;;) {
        int64_t left = aic_rt_net_time_left(deadline_ms);
        err = aic_rt_net_wait_open(slot, 1, left);
        if (err != 0) {
            break;
        }
        struct sockaddr_storage peer;
        socklen_t peer_len = (socklen_t)sizeof(peer);
        aic_rt_socket_t client_fd = accept(slot->fd, (struct sockaddr*)&peer, &peer_len);
        if (client_fd != AIC_RT_INVALID_SOCKET) {
            /* The new socket can inherit the non-blocking mode of the listener. */
            (void)aic_rt_net_set_nonblocking_state(client_fd, 0);
            err = aic_rt_net_alloc_handle(client_fd, AIC_RT_NET_KIND_TCP_STREAM, out_handle);
            break;
        }
        int accept_err = aic_rt_net_last_socket_error();
        if (!aic_rt_net_is_would_block(accept_err) || left == 0) {
            err = aic_rt_net_call_error(slot, accept_err);
            break;
        }
    }
    aic_rt_net_nonblocking_end(slot);
    return err;
}

/* A host can have several addresses, and one of them can be silent, such as an IPv6 address in a
 * network without IPv6. So the next address gets its try after this time, while the other tries go
 * on (RFC 8305). */
#define AIC_RT_NET_NEXT_ADDRESS_MS 250

/* Starts a connection. After 0 the socket is writable when the connection is made or has failed. */
static int64_t aic_rt_net_connect_begin(const struct addrinfo* ai, aic_rt_socket_t* out_fd) {
    aic_rt_socket_t fd = socket(ai->ai_family, ai->ai_socktype, ai->ai_protocol);
    if (fd == AIC_RT_INVALID_SOCKET) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    if (aic_rt_net_set_nonblocking_state(fd, 1) == 0 &&
        connect(fd, ai->ai_addr, (socklen_t)ai->ai_addrlen) == 0) {
        *out_fd = fd;
        return 0;
    }
    int err = aic_rt_net_last_socket_error();
#ifdef _WIN32
    int in_progress = err == WSAEWOULDBLOCK || err == WSAEINPROGRESS;
#else
    int in_progress = err == EINPROGRESS;
#endif
    if (in_progress) {
        *out_fd = fd;
        return 0;
    }
    aic_rt_net_close_fd(fd);
    return aic_rt_net_map_errno(err);
}

/* The next address without a try, if possible of another family than `family`. */
static const struct addrinfo* aic_rt_net_next_address(
    const struct addrinfo* infos,
    unsigned char* tried,
    int family
) {
    const struct addrinfo* found = NULL;
    size_t found_at = 0;
    size_t at = 0;
    for (const struct addrinfo* ai = infos; ai != NULL; ai = ai->ai_next, ++at) {
        if (!tried[at] && (found == NULL || ai->ai_family != family)) {
            found = ai;
            found_at = at;
            if (ai->ai_family != family) {
                break;
            }
        }
    }
    if (found != NULL) {
        tried[found_at] = 1;
    }
    return found;
}

/* Connects to the first address that answers. The limit holds for all of them together. */
static int64_t aic_rt_net_connect_any(
    const struct addrinfo* infos,
    int64_t timeout_ms,
    aic_rt_socket_t* out_fd
) {
    size_t untried = 0;
    for (const struct addrinfo* ai = infos; ai != NULL; ai = ai->ai_next) {
        ++untried;
    }
    struct pollfd* tries = (struct pollfd*)calloc(untried + 1, sizeof(*tries));
    unsigned char* tried = (unsigned char*)calloc(untried + 1, 1);
    if (tries == NULL || tried == NULL) {
        free(tries);
        free(tried);
        return 7;
    }
    int64_t deadline_ms = aic_rt_net_deadline(timeout_ms);
    int64_t next_ms = 0;
    size_t count = 0;
    int family = AF_UNSPEC;
    int64_t result = 7;
    for (;;) {
        int64_t left = aic_rt_net_time_left(deadline_ms);
        int64_t until_next = aic_rt_net_time_left(next_ms);
        if (untried > 0 && (count == 0 || until_next == 0 || left == 0)) {
            const struct addrinfo* ai = aic_rt_net_next_address(infos, tried, family);
            --untried;
            family = ai->ai_family;
            aic_rt_socket_t fd = AIC_RT_INVALID_SOCKET;
            int64_t err = aic_rt_net_connect_begin(ai, &fd);
            if (err != 0) {
                result = err;
                continue;
            }
            tries[count].fd = fd;
            tries[count].events = POLLOUT;
            ++count;
            next_ms = aic_rt_net_deadline(AIC_RT_NET_NEXT_ADDRESS_MS);
            continue;
        }
        if (count == 0) {
            break;
        }
        int64_t wait_ms = untried > 0 && until_next < left ? until_next : left;
        int poll_ms = wait_ms > INT_MAX ? INT_MAX : (int)wait_ms;
#ifdef _WIN32
        int ready = WSAPoll(tries, (ULONG)count, poll_ms);
#else
        int ready = poll(tries, (nfds_t)count, poll_ms);
#endif
        if (ready < 0) {
            int err = aic_rt_net_last_socket_error();
            if (err == EINTR) {
                continue;
            }
            result = aic_rt_net_map_errno(err);
            break;
        }
        if (ready == 0) {
            if (left == 0) {
                result = 4;
                break;
            }
            continue;
        }
        for (size_t i = 0; i < count && result != 0;) {
            if (tries[i].revents == 0) {
                ++i;
                continue;
            }
            aic_rt_socket_t fd = tries[i].fd;
            tries[i] = tries[--count];
            int err = 0;
            socklen_t err_len = (socklen_t)sizeof(err);
            if (getsockopt(fd, SOL_SOCKET, SO_ERROR, (void*)&err, &err_len) != 0 ||
                (err == 0 && aic_rt_net_set_nonblocking_state(fd, 0) != 0)) {
                err = aic_rt_net_last_socket_error();
            }
            if (err == 0) {
                *out_fd = fd;
                result = 0;
            } else {
                result = aic_rt_net_map_errno(err);
                aic_rt_net_close_fd(fd);
                next_ms = 0;
            }
        }
        if (result == 0) {
            break;
        }
    }
    for (size_t i = 0; i < count; ++i) {
        aic_rt_net_close_fd(tries[i].fd);
    }
    free(tries);
    free(tried);
    return result;
}

int64_t aic_rt_net_tcp_connect(
    const char* addr_ptr,
    int64_t addr_len,
    int64_t addr_cap,
    int64_t timeout_ms,
    int64_t* out_handle
) {
    (void)addr_cap;
    AIC_RT_SANDBOX_BLOCK_NET("tcp_connect", 2);
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    if (timeout_ms < 0) {
        return 6;
    }
    char* addr = aic_rt_fs_copy_name(addr_ptr, addr_len);
    if (addr == NULL) {
        return 6;
    }
    char* host = NULL;
    char* port = NULL;
    int64_t split = aic_rt_net_split_host_port(addr, &host, &port);
    free(addr);
    if (split != 0) {
        free(host);
        free(port);
        return split;
    }

    struct addrinfo* infos = NULL;
    int64_t resolved = aic_rt_net_resolve(host, port, SOCK_STREAM, 0, 0, &infos);
    free(host);
    free(port);
    if (resolved != 0) {
        return resolved;
    }

    aic_rt_socket_t fd = AIC_RT_INVALID_SOCKET;
    int64_t result = aic_rt_net_connect_any(infos, timeout_ms, &fd);
    if (result == 0) {
        result = aic_rt_net_alloc_handle(fd, AIC_RT_NET_KIND_TCP_STREAM, out_handle);
    }
    freeaddrinfo(infos);
    return result;
}

/* ---- Unix domain sockets (#757) ----
 *
 * The handles are those of TCP, so all that works with a stream works with these. A listener has
 * two files: the socket at `path`, and `<path>.lock`, which it holds with `flock` while it is open.
 * A program that was killed leaves both behind, but not the lock. So whoever gets the lock knows
 * that the socket is left over, unless a program without this runtime listens there. */

#ifndef _WIN32
/* Returns 0, or 6 for a path that is empty or too long: `sun_path` has 104 bytes on macOS and 108
 * on Linux, with the zero at the end. */
static int64_t aic_rt_net_unix_address(const char* path, struct sockaddr_un* address) {
    memset(address, 0, sizeof(*address));
    address->sun_family = AF_UNIX;
    size_t len = strlen(path);
    if (len == 0 || len >= sizeof(address->sun_path)) {
        return 6;
    }
    memcpy(address->sun_path, path, len);
    return 0;
}

/* The program can change its directory while the listener is open. */
static char* aic_rt_net_unix_absolute(const char* path, const char* end) {
    char here[PATH_MAX];
    here[0] = '\0';
    if (path[0] != '/' && getcwd(here, sizeof(here)) == NULL) {
        return NULL;
    }
    size_t size = strlen(here) + strlen(path) + strlen(end) + 2;
    char* text = (char*)malloc(size);
    if (text != NULL) {
        snprintf(text, size, "%s%s%s%s", here, here[0] == '\0' ? "" : "/", path, end);
    }
    return text;
}

/* Returns 0, or 5 when another listener has the lock or when the file has something in it, because
 * then it is no lock of a listener. */
static int64_t aic_rt_net_unix_lock(const char* lock_path, int* out_lock) {
    for (;;) {
        int fd = open(lock_path, O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK, 0600);
        if (fd < 0) {
            return aic_rt_net_map_errno(errno);
        }
        struct stat mine;
        struct stat now;
        int64_t err = 0;
        if (flock(fd, LOCK_EX | LOCK_NB) != 0) {
            err = errno == EWOULDBLOCK ? 5 : aic_rt_net_map_errno(errno);
        } else if (fstat(fd, &mine) != 0) {
            err = 7;
        } else if (!S_ISREG(mine.st_mode) || mine.st_size != 0) {
            err = 5;
        } else if (lstat(lock_path, &now) == 0 && now.st_dev == mine.st_dev &&
                   now.st_ino == mine.st_ino) {
            *out_lock = fd;
            return 0;
        }
        close(fd);
        if (err != 0) {
            return err;
        }
        /* The last listener removed this file after the `open`. */
    }
}

/* Removes a socket that is left over. The caller has the lock. Returns 5 when there is something
 * else, or when a program listens. */
static int64_t aic_rt_net_unix_clear(const char* path, const struct sockaddr_un* address) {
    struct stat info;
    if (lstat(path, &info) != 0) {
        return errno == ENOENT ? 0 : aic_rt_net_map_errno(errno);
    }
    if (!S_ISSOCK(info.st_mode)) {
        return 5;
    }
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0 || aic_rt_net_set_nonblocking_state(fd, 1) != 0) {
        int64_t err = aic_rt_net_map_errno(errno);
        if (fd >= 0) {
            close(fd);
        }
        return err;
    }
    int is_left_over = connect(fd, (const struct sockaddr*)address, sizeof(*address)) != 0 &&
                       errno == ECONNREFUSED;
    close(fd);
    if (!is_left_over) {
        return 5;
    }
    return unlink(path) == 0 || errno == ENOENT ? 0 : aic_rt_net_map_errno(errno);
}

/* Nobody can connect before `listen`, so the permissions are right from the first moment. */
static int64_t aic_rt_net_unix_open(
    const char* path,
    const struct sockaddr_un* address,
    mode_t mode,
    AicUnixFile* file,
    int* out_fd
) {
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) {
        return aic_rt_net_map_errno(errno);
    }
    (void)fcntl(fd, F_SETFD, FD_CLOEXEC);
    if (bind(fd, (const struct sockaddr*)address, sizeof(*address)) != 0) {
        int64_t err = aic_rt_net_map_errno(errno);
        close(fd);
        return err;
    }
    struct stat info;
    if (lstat(path, &info) != 0 || chmod(path, mode) != 0 ||
        listen(fd, AIC_RT_NET_LISTEN_QUEUE) != 0) {
        int64_t err = aic_rt_net_map_errno(errno);
        (void)unlink(path);
        close(fd);
        return err;
    }
    file->device = info.st_dev;
    file->number = info.st_ino;
    *out_fd = fd;
    return 0;
}

static int64_t aic_rt_net_unix_listen_at(const char* path, mode_t mode, int64_t* out_handle) {
    struct sockaddr_un address;
    int64_t err = aic_rt_net_unix_address(path, &address);
    if (err != 0) {
        return err;
    }
    AicUnixFile file;
    memset(&file, 0, sizeof(file));
    file.path = aic_rt_net_unix_absolute(path, "");
    file.lock_path = aic_rt_net_unix_absolute(path, ".lock");
    if (file.path == NULL || file.lock_path == NULL) {
        err = 7;
    } else {
        err = aic_rt_net_unix_lock(file.lock_path, &file.lock);
    }
    if (err != 0) {
        free(file.path);
        free(file.lock_path);
        return err;
    }
    int fd = -1;
    err = aic_rt_net_unix_clear(path, &address);
    if (err == 0) {
        err = aic_rt_net_unix_open(path, &address, mode, &file, &fd);
    }
    int64_t handle = 0;
    if (err == 0) {
        err = aic_rt_net_alloc_handle(fd, AIC_RT_NET_KIND_TCP_LISTENER, &handle);
        if (err != 0) {
            (void)unlink(path);
        }
    }
    if (err != 0) {
        aic_rt_net_unix_unlock(file.lock_path, file.lock);
        free(file.path);
        return err;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    slot->file = file; /* nobody else has the handle yet */
    if (out_handle != NULL) {
        *out_handle = handle;
    }
    return 0;
}

static int64_t aic_rt_net_unix_connect_at(
    const char* path,
    int64_t timeout_ms,
    int64_t* out_handle
) {
    struct sockaddr_un address;
    int64_t err = aic_rt_net_unix_address(path, &address);
    if (err != 0) {
        return err;
    }
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) {
        return aic_rt_net_map_errno(errno);
    }
    (void)fcntl(fd, F_SETFD, FD_CLOEXEC);
    int64_t deadline_ms = aic_rt_net_deadline(timeout_ms);
    int failed = aic_rt_net_set_nonblocking_state(fd, 1);
    while (failed == 0 && connect(fd, (const struct sockaddr*)&address, sizeof(address)) != 0) {
        failed = errno;
        if (failed == EINTR) {
            failed = 0;
        } else if (failed == EISCONN) {
            failed = 0;
            break;
        } else if (failed == EAGAIN && aic_rt_net_time_left(deadline_ms) > 0) {
            /* On Linux, the queue of the listener is full, and nothing tells when it has room. */
            failed = 0;
            aic_rt_time_sleep_ms(2);
        }
    }
    if (failed == 0) {
        failed = aic_rt_net_set_nonblocking_state(fd, 0);
    }
    if (failed != 0) {
        close(fd);
        return aic_rt_net_map_errno(failed);
    }
    return aic_rt_net_alloc_handle(fd, AIC_RT_NET_KIND_TCP_STREAM, out_handle);
}
#endif

/* Without Unix domain sockets, as on Windows, these return 7. `mode` has the permissions of the
 * file. */
int64_t aic_rt_net_unix_listen(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    int64_t mode,
    int64_t* out_handle
) {
    (void)path_cap;
    AIC_RT_SANDBOX_BLOCK_NET("unix_listen", 2);
    AIC_RT_SANDBOX_BLOCK_FS("unix_listen", 2);
    if (out_handle != NULL) {
        *out_handle = 0;
    }
#ifdef _WIN32
    (void)path_ptr;
    (void)path_len;
    (void)mode;
    return 7;
#else
    char* path = aic_rt_fs_copy_name(path_ptr, path_len);
    if (path == NULL) {
        return 6;
    }
    int64_t err = aic_rt_net_unix_listen_at(path, (mode_t)(mode & 0777), out_handle);
    free(path);
    return err;
#endif
}

int64_t aic_rt_net_unix_connect(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    int64_t timeout_ms,
    int64_t* out_handle
) {
    (void)path_cap;
    AIC_RT_SANDBOX_BLOCK_NET("unix_connect", 2);
    AIC_RT_SANDBOX_BLOCK_FS("unix_connect", 2);
    if (out_handle != NULL) {
        *out_handle = 0;
    }
#ifdef _WIN32
    (void)path_ptr;
    (void)path_len;
    (void)timeout_ms;
    return 7;
#else
    if (timeout_ms < 0) {
        return 6;
    }
    char* path = aic_rt_fs_copy_name(path_ptr, path_len);
    if (path == NULL) {
        return 6;
    }
    int64_t err = aic_rt_net_unix_connect_at(path, timeout_ms, out_handle);
    free(path);
    return err;
#endif
}

/* The number of the user (`part` 0) or of the group (1) of the program at the other end. The
 * system took them when that program connected or, for a client, when the server listened. */
int64_t aic_rt_net_unix_peer(int64_t handle, int64_t part, int64_t* out_number) {
    AIC_RT_SANDBOX_BLOCK_NET("unix_peer", 2);
    if (out_number != NULL) {
        *out_number = 0;
    }
#ifdef _WIN32
    (void)handle;
    (void)part;
    return 7;
#else
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
    struct sockaddr_storage address;
    socklen_t address_len = (socklen_t)sizeof(address);
    if (getsockname(slot->fd, (struct sockaddr*)&address, &address_len) != 0) {
        return aic_rt_net_map_errno(errno);
    }
    if (address.ss_family != AF_UNIX) {
        return 6;
    }
    uid_t user = 0;
    gid_t group = 0;
#ifdef __linux__
    struct ucred peer;
    socklen_t peer_len = (socklen_t)sizeof(peer);
    int rc = getsockopt(slot->fd, SOL_SOCKET, SO_PEERCRED, &peer, &peer_len);
    if (rc == 0) {
        user = peer.uid;
        group = peer.gid;
    }
#else
    int rc = getpeereid(slot->fd, &user, &group);
#endif
    if (rc != 0) {
        return aic_rt_net_map_errno(errno);
    }
    if (out_number != NULL) {
        *out_number = part == 0 ? (int64_t)user : (int64_t)group;
    }
    return 0;
#endif
}

int64_t aic_rt_net_tcp_send(
    int64_t handle,
    const char* payload_ptr,
    int64_t payload_len,
    int64_t payload_cap,
    int64_t* out_sent
) {
    (void)payload_cap;
    AIC_RT_SANDBOX_BLOCK_NET("tcp_send", 2);
    if (out_sent != NULL) {
        *out_sent = 0;
    }
    if (payload_len < 0 || (payload_len > 0 && payload_ptr == NULL)) {
        return 6;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
    size_t remaining = (size_t)payload_len;
    const char* cursor = payload_ptr;
    size_t total = 0;
    while (remaining > 0) {
#ifdef MSG_NOSIGNAL
        int flags = MSG_NOSIGNAL;
#else
        int flags = 0;
#endif
        ssize_t n = send(slot->fd, cursor, remaining, flags);
        if (n < 0) {
            int err = aic_rt_net_last_socket_error();
            if (err == EINTR) {
                continue;
            }
            /* Another call can have the socket in non-blocking mode. */
            if (aic_rt_net_is_would_block(err)) {
                int64_t waited = aic_rt_net_wait_open(slot, 0, INT64_MAX);
                if (waited == 0) {
                    continue;
                }
                return waited;
            }
            return aic_rt_net_call_error(slot, err);
        }
        if (n == 0) {
            break;
        }
        cursor += (size_t)n;
        remaining -= (size_t)n;
        total += (size_t)n;
    }
    if (out_sent != NULL) {
        *out_sent = (int64_t)total;
    }
    return 0;
}

int64_t aic_rt_net_tcp_send_timeout(
    int64_t handle,
    const char* payload_ptr,
    int64_t payload_len,
    int64_t payload_cap,
    int64_t timeout_ms,
    int64_t* out_sent
) {
    (void)payload_cap;
    AIC_RT_SANDBOX_BLOCK_NET("tcp_send_timeout", 2);
    if (out_sent != NULL) {
        *out_sent = 0;
    }
    if (payload_len < 0 || timeout_ms < 0 || (payload_len > 0 && payload_ptr == NULL)) {
        return 6;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
    /* A socket that can take one byte is ready. In blocking mode `send` then waits until it
     * has taken all of them, and no time limit ends this. */
    int64_t result = aic_rt_net_nonblocking_begin(slot);
    if (result != 0) {
        return result;
    }
#ifdef MSG_NOSIGNAL
    int flags = MSG_NOSIGNAL;
#else
    int flags = 0;
#endif
    int64_t deadline_ms = aic_rt_net_deadline(timeout_ms);
    size_t len = (size_t)payload_len;
    size_t total = 0;
    int is_full = 0;
    while (total < len) {
        int64_t left = aic_rt_net_time_left(deadline_ms);
        /* The first part goes out without a wait: the system mostly has room for it. */
        result = left == 0 ? 4 : is_full ? aic_rt_net_wait_open(slot, 0, left) : 0;
        if (result != 0) {
            break;
        }
        ssize_t n = send(slot->fd, payload_ptr + total, len - total, flags);
        if (n > 0) {
            total += (size_t)n;
            is_full = 1;
            continue;
        }
        int err = n == 0 ? 0 : aic_rt_net_last_socket_error();
        if (n == 0 || (err != EINTR && !aic_rt_net_is_would_block(err))) {
            result = n == 0 ? 8 : aic_rt_net_call_error(slot, err);
            break;
        }
        is_full = 1;
    }
    aic_rt_net_nonblocking_end(slot);
    if (out_sent != NULL) {
        *out_sent = (int64_t)total;
    }
    return result;
}

int64_t aic_rt_net_tcp_recv(
    int64_t handle,
    int64_t max_bytes,
    int64_t timeout_ms,
    char** out_ptr,
    int64_t* out_len
) {
    AIC_RT_CLEAR_OUT(out_ptr);
    if (out_len != NULL) {
        *out_len = 0;
    }
    AIC_RT_SANDBOX_BLOCK_NET("tcp_recv", 2);
    if (max_bytes < 0 || timeout_ms < 0) {
        return 6;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
    if (max_bytes == 0) {
        /* A read of 0 bytes looks like the end of the stream. */
        *out_ptr = aic_rt_copy_bytes("", 0);
        return 0;
    }
    int64_t deadline_ms = aic_rt_net_deadline(timeout_ms);
    size_t cap = aic_rt_net_read_size(max_bytes);
    char* buffer = (char*)malloc(cap + 1);
    int64_t pos = 0;
    int err = 0;
    ssize_t n = aic_rt_net_read_waiting(slot, buffer, cap, timeout_ms, 0, &pos, &err);
    if (n < 0) {
        free(buffer);
        buffer = NULL;
        if (!aic_rt_net_is_would_block(err)) {
            return aic_rt_net_call_error(slot, err);
        }
    }
    while (n < 0) {
        int64_t left = aic_rt_net_time_left(deadline_ms);
        unsigned seen = atomic_load(&slot->news.changes);
        if (atomic_load(&slot->kept.len) == 0) {
            int64_t waited =
                aic_rt_net_wait_news(slot, &slot->news, &seen, slot->fd, 1, left);
            if (waited == AIC_RT_NET_NEWS) {
                continue;
            }
            if (waited != 0) {
                free(buffer);
                return waited;
            }
        }
        if (buffer == NULL) {
            buffer = (char*)malloc(cap + 1);
        }
        n = aic_rt_net_read_now(slot, buffer, cap, &pos, &err);
        if (n < 0 && (!aic_rt_net_is_would_block(err) || left == 0)) {
            free(buffer);
            return aic_rt_net_call_error(slot, err);
        }
    }
    if (n == 0) {
        free(buffer);
        return 8;
    }
    buffer[(size_t)n] = '\0';
    if (out_len != NULL) {
        *out_len = (int64_t)n;
    }
    if (out_ptr != NULL) {
        *out_ptr = buffer;
    } else {
        free(buffer);
    }
    return 0;
}

/* How many bytes the system holds for the reader of `fd`. */
static int64_t aic_rt_net_available(aic_rt_socket_t fd) {
#ifdef _WIN32
    u_long count = 0;
    return ioctlsocket(fd, FIONREAD, &count) == 0 ? (int64_t)count : 0;
#else
    int count = 0;
    return ioctl(fd, FIONREAD, &count) == 0 ? count : 0;
#endif
}

/* Reads `count` bytes, all or nothing. See aic_rt_kept_take_exact. */
int64_t aic_rt_net_tcp_recv_exact(
    int64_t handle,
    int64_t count,
    int64_t timeout_ms,
    char** out_ptr,
    int64_t* out_len
) {
    AIC_RT_CLEAR_OUT(out_ptr);
    *out_len = 0;
    AIC_RT_SANDBOX_BLOCK_NET("tcp_recv", 2);
    if (count < 0 || timeout_ms < 0) {
        return 6;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
    int64_t deadline_ms = aic_rt_net_deadline(timeout_ms);
    AicExactLate late = {0, 0};
    int is_ready = 0;
    int waits_in_read = 1;
    for (;;) {
        char bytes[AIC_RT_EXACT_READ_MAX];
        ssize_t n = 0;
        int err = 0;
        pthread_mutex_lock(&slot->read_mutex);
        uint64_t missing = aic_rt_kept_take_exact(&slot->kept, (uint64_t)count, out_ptr, out_len);
        if (missing > 0 && is_ready) {
            int64_t pos = slot->kept.next_pos;
            size_t cap = missing < sizeof(bytes) ? (size_t)missing : sizeof(bytes);
            n = aic_rt_net_read_new(slot, bytes, cap, &err);
            if (n > 0) {
                aic_rt_kept_put(&slot->kept, pos, bytes, (size_t)n);
                aic_rt_erase(bytes, (size_t)n);
                aic_rt_net_tell(&slot->news);
            }
        }
        unsigned seen = atomic_load(&slot->news.changes);
        pthread_mutex_unlock(&slot->read_mutex);
        if (missing == 0) {
            return 0;
        }
        if (n > 0) {
            aic_rt_async_look(&slot->async);
        }
        if (is_ready && n == 0) {
            return 8;
        }
        if (n < 0 && !aic_rt_net_is_would_block(err)) {
            return aic_rt_net_call_error(slot, err);
        }
        is_ready = 0;
        if (n > 0 && (uint64_t)n == missing) {
            continue;
        }
        int64_t left = aic_rt_net_time_left(deadline_ms);
        if (left == 0 && aic_rt_exact_is_late(&late, n, aic_rt_net_available(slot->fd))) {
            return 4;
        }
        if (waits_in_read) {
            size_t cap = missing < sizeof(bytes) ? (size_t)missing : sizeof(bytes);
            int64_t pos = 0;
            n = aic_rt_net_read_waiting(slot, bytes, cap, left, 1, &pos, &err);
            waits_in_read = n > 0;
            is_ready = n == 0;
            if (n >= 0) {
                continue;
            }
            if (!aic_rt_net_is_would_block(err)) {
                return aic_rt_net_call_error(slot, err);
            }
            left = aic_rt_net_time_left(deadline_ms);
        }
        int64_t waited = aic_rt_net_wait_news(slot, &slot->news, &seen, slot->fd, 1, left);
        if (waited != 0 && waited != AIC_RT_NET_NEWS) {
            return waited;
        }
        is_ready = waited == 0;
    }
}

/* The same for a secret. An exact read erases each buffer that the bytes go through. */
int64_t aic_rt_net_tcp_recv_secret(
    int64_t handle,
    int64_t count,
    int64_t timeout_ms,
    int64_t* out_handle
) {
    *out_handle = 0;
    char* bytes = NULL;
    int64_t len = 0;
    int64_t err = aic_rt_net_tcp_recv_exact(handle, count, timeout_ms, &bytes, &len);
    if (err == 0) {
        *out_handle = aic_rt_secret_keep(bytes, (size_t)len);
    }
    return err;
}

/* The network error code for `std.io`. A connection that ended is the end of the input there,
 * but a handle that the program closed is a wrong argument. */
int64_t aic_rt_io_tcp_error(int64_t handle, int64_t err) {
    if (err != 8) {
        return err;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    return slot == NULL ? 6 : 8;
}

int64_t aic_rt_net_tcp_close(int64_t handle) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_close", 2);
    return aic_rt_net_socket_close(
        handle,
        AIC_RT_NET_KIND_TCP_LISTENER,
        AIC_RT_NET_KIND_TCP_STREAM
    );
}

int64_t aic_rt_net_tcp_set_nodelay(int64_t handle, int64_t enabled) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_set_nodelay", 2);
    if (enabled != 0 && enabled != 1) {
        return 6;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
#ifdef TCP_NODELAY
    int flag = (enabled != 0) ? 1 : 0;
    if (setsockopt(slot->fd, IPPROTO_TCP, TCP_NODELAY, &flag, sizeof(flag)) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    return 0;
#else
    return 7;
#endif
}

int64_t aic_rt_net_tcp_get_nodelay(int64_t handle, int64_t* out_enabled) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_get_nodelay", 2);
    if (out_enabled != NULL) {
        *out_enabled = 0;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
#ifdef TCP_NODELAY
    int flag = 0;
    socklen_t flag_len = (socklen_t)sizeof(flag);
    if (getsockopt(slot->fd, IPPROTO_TCP, TCP_NODELAY, &flag, &flag_len) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    if (out_enabled != NULL) {
        *out_enabled = (flag != 0) ? 1 : 0;
    }
    return 0;
#else
    return 7;
#endif
}

int64_t aic_rt_net_tcp_set_keepalive(int64_t handle, int64_t enabled) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_set_keepalive", 2);
    if (enabled != 0 && enabled != 1) {
        return 6;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
#ifdef SO_KEEPALIVE
    int flag = (enabled != 0) ? 1 : 0;
    if (setsockopt(slot->fd, SOL_SOCKET, SO_KEEPALIVE, &flag, sizeof(flag)) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    return 0;
#else
    return 7;
#endif
}

int64_t aic_rt_net_tcp_get_keepalive(int64_t handle, int64_t* out_enabled) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_get_keepalive", 2);
    if (out_enabled != NULL) {
        *out_enabled = 0;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
#ifdef SO_KEEPALIVE
    int flag = 0;
    socklen_t flag_len = (socklen_t)sizeof(flag);
    if (getsockopt(slot->fd, SOL_SOCKET, SO_KEEPALIVE, &flag, &flag_len) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    if (out_enabled != NULL) {
        *out_enabled = (flag != 0) ? 1 : 0;
    }
    return 0;
#else
    return 7;
#endif
}

int64_t aic_rt_net_tcp_set_keepalive_idle_secs(int64_t handle, int64_t idle_secs) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_set_keepalive_idle_secs", 2);
    if (idle_secs <= 0) {
        return 6;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
#if defined(TCP_KEEPIDLE)
    int value = (int)idle_secs;
    if ((int64_t)value != idle_secs) {
        return 6;
    }
    if (setsockopt(slot->fd, IPPROTO_TCP, TCP_KEEPIDLE, &value, sizeof(value)) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    return 0;
#elif defined(TCP_KEEPALIVE)
    int value = (int)idle_secs;
    if ((int64_t)value != idle_secs) {
        return 6;
    }
    if (setsockopt(slot->fd, IPPROTO_TCP, TCP_KEEPALIVE, &value, sizeof(value)) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    return 0;
#else
    return 7;
#endif
}

int64_t aic_rt_net_tcp_get_keepalive_idle_secs(int64_t handle, int64_t* out_idle_secs) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_get_keepalive_idle_secs", 2);
    if (out_idle_secs != NULL) {
        *out_idle_secs = 0;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
#if defined(TCP_KEEPIDLE)
    int value = 0;
    socklen_t value_len = (socklen_t)sizeof(value);
    if (getsockopt(slot->fd, IPPROTO_TCP, TCP_KEEPIDLE, &value, &value_len) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    if (out_idle_secs != NULL) {
        *out_idle_secs = (int64_t)value;
    }
    return 0;
#elif defined(TCP_KEEPALIVE)
    int value = 0;
    socklen_t value_len = (socklen_t)sizeof(value);
    if (getsockopt(slot->fd, IPPROTO_TCP, TCP_KEEPALIVE, &value, &value_len) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    if (out_idle_secs != NULL) {
        *out_idle_secs = (int64_t)value;
    }
    return 0;
#else
    return 7;
#endif
}

int64_t aic_rt_net_tcp_set_keepalive_interval_secs(int64_t handle, int64_t interval_secs) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_set_keepalive_interval_secs", 2);
    if (interval_secs <= 0) {
        return 6;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
#ifdef TCP_KEEPINTVL
    int value = (int)interval_secs;
    if ((int64_t)value != interval_secs) {
        return 6;
    }
    if (setsockopt(slot->fd, IPPROTO_TCP, TCP_KEEPINTVL, &value, sizeof(value)) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    return 0;
#else
    return 7;
#endif
}

int64_t aic_rt_net_tcp_get_keepalive_interval_secs(int64_t handle, int64_t* out_interval_secs) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_get_keepalive_interval_secs", 2);
    if (out_interval_secs != NULL) {
        *out_interval_secs = 0;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
#ifdef TCP_KEEPINTVL
    int value = 0;
    socklen_t value_len = (socklen_t)sizeof(value);
    if (getsockopt(slot->fd, IPPROTO_TCP, TCP_KEEPINTVL, &value, &value_len) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    if (out_interval_secs != NULL) {
        *out_interval_secs = (int64_t)value;
    }
    return 0;
#else
    return 7;
#endif
}

int64_t aic_rt_net_tcp_set_keepalive_count(int64_t handle, int64_t probe_count) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_set_keepalive_count", 2);
    if (probe_count <= 0) {
        return 6;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
#ifdef TCP_KEEPCNT
    int value = (int)probe_count;
    if ((int64_t)value != probe_count) {
        return 6;
    }
    if (setsockopt(slot->fd, IPPROTO_TCP, TCP_KEEPCNT, &value, sizeof(value)) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    return 0;
#else
    return 7;
#endif
}

int64_t aic_rt_net_tcp_get_keepalive_count(int64_t handle, int64_t* out_probe_count) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_get_keepalive_count", 2);
    if (out_probe_count != NULL) {
        *out_probe_count = 0;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
#ifdef TCP_KEEPCNT
    int value = 0;
    socklen_t value_len = (socklen_t)sizeof(value);
    if (getsockopt(slot->fd, IPPROTO_TCP, TCP_KEEPCNT, &value, &value_len) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    if (out_probe_count != NULL) {
        *out_probe_count = (int64_t)value;
    }
    return 0;
#else
    return 7;
#endif
}

int64_t aic_rt_net_tcp_peer_addr(int64_t handle, char** out_ptr, int64_t* out_len) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("tcp_peer_addr", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }

    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }

    struct sockaddr_storage addr;
    socklen_t addr_len = (socklen_t)sizeof(addr);
    if (getpeername(slot->fd, (struct sockaddr*)&addr, &addr_len) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    char* text = aic_rt_net_format_sockaddr((struct sockaddr*)&addr, addr_len);
    if (text == NULL) {
        return 7;
    }
    aic_rt_write_text_out(out_ptr, out_len, text, strlen(text));
    return 0;
}

static int64_t aic_rt_net_tcp_shutdown_mode(int64_t handle, int how) {
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
    if (shutdown(slot->fd, how) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    return 0;
}

int64_t aic_rt_net_tcp_shutdown(int64_t handle) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_shutdown", 2);
#ifdef SHUT_RDWR
    return aic_rt_net_tcp_shutdown_mode(handle, SHUT_RDWR);
#else
    (void)handle;
    return 7;
#endif
}

int64_t aic_rt_net_tcp_shutdown_read(int64_t handle) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_shutdown_read", 2);
#ifdef SHUT_RD
    return aic_rt_net_tcp_shutdown_mode(handle, SHUT_RD);
#else
    (void)handle;
    return 7;
#endif
}

int64_t aic_rt_net_tcp_shutdown_write(int64_t handle) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_shutdown_write", 2);
#ifdef SHUT_WR
    return aic_rt_net_tcp_shutdown_mode(handle, SHUT_WR);
#else
    (void)handle;
    return 7;
#endif
}

int64_t aic_rt_net_tcp_set_send_buffer_size(int64_t handle, int64_t size_bytes) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_set_send_buffer_size", 2);
    if (size_bytes <= 0) {
        return 6;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
#ifdef SO_SNDBUF
    int size = (int)size_bytes;
    if ((int64_t)size != size_bytes) {
        return 6;
    }
    if (setsockopt(slot->fd, SOL_SOCKET, SO_SNDBUF, &size, sizeof(size)) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    return 0;
#else
    return 7;
#endif
}

int64_t aic_rt_net_tcp_get_send_buffer_size(int64_t handle, int64_t* out_size_bytes) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_get_send_buffer_size", 2);
    if (out_size_bytes != NULL) {
        *out_size_bytes = 0;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
#ifdef SO_SNDBUF
    int size = 0;
    socklen_t size_len = (socklen_t)sizeof(size);
    if (getsockopt(slot->fd, SOL_SOCKET, SO_SNDBUF, &size, &size_len) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    if (out_size_bytes != NULL) {
        *out_size_bytes = (int64_t)size;
    }
    return 0;
#else
    return 7;
#endif
}

int64_t aic_rt_net_tcp_set_recv_buffer_size(int64_t handle, int64_t size_bytes) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_set_recv_buffer_size", 2);
    if (size_bytes <= 0) {
        return 6;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
#ifdef SO_RCVBUF
    int size = (int)size_bytes;
    if ((int64_t)size != size_bytes) {
        return 6;
    }
    if (setsockopt(slot->fd, SOL_SOCKET, SO_RCVBUF, &size, sizeof(size)) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    return 0;
#else
    return 7;
#endif
}

int64_t aic_rt_net_tcp_get_recv_buffer_size(int64_t handle, int64_t* out_size_bytes) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_get_recv_buffer_size", 2);
    if (out_size_bytes != NULL) {
        *out_size_bytes = 0;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_net_handle_error(slot, handle);
    }
#ifdef SO_RCVBUF
    int size = 0;
    socklen_t size_len = (socklen_t)sizeof(size);
    if (getsockopt(slot->fd, SOL_SOCKET, SO_RCVBUF, &size, &size_len) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    if (out_size_bytes != NULL) {
        *out_size_bytes = (int64_t)size;
    }
    return 0;
#else
    return 7;
#endif
}

int64_t aic_rt_net_udp_bind(const char* addr_ptr, int64_t addr_len, int64_t addr_cap, int64_t* out_handle) {
    (void)addr_cap;
    AIC_RT_SANDBOX_BLOCK_NET("udp_bind", 2);
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    char* addr = aic_rt_fs_copy_name(addr_ptr, addr_len);
    if (addr == NULL) {
        return 6;
    }

    char* host = NULL;
    char* port = NULL;
    int64_t split = aic_rt_net_split_host_port(addr, &host, &port);
    free(addr);
    if (split != 0) {
        free(host);
        free(port);
        return split;
    }

    struct addrinfo* infos = NULL;
    int64_t resolved = aic_rt_net_resolve(host, port, SOCK_DGRAM, AI_PASSIVE, 1, &infos);
    free(host);
    free(port);
    if (resolved != 0) {
        return resolved;
    }

    int64_t result = 7;
    for (struct addrinfo* ai = infos; ai != NULL; ai = ai->ai_next) {
        aic_rt_socket_t fd = socket(ai->ai_family, ai->ai_socktype, ai->ai_protocol);
        if (fd == AIC_RT_INVALID_SOCKET) {
            result = aic_rt_net_map_errno(aic_rt_net_last_socket_error());
            continue;
        }
        if (bind(fd, ai->ai_addr, (socklen_t)ai->ai_addrlen) != 0) {
            result = aic_rt_net_map_errno(aic_rt_net_last_socket_error());
            aic_rt_net_close_fd(fd);
            continue;
        }
        result = aic_rt_net_alloc_handle(fd, AIC_RT_NET_KIND_UDP, out_handle);
        if (result == 0) {
            break;
        }
    }
    freeaddrinfo(infos);
    return result;
}

int64_t aic_rt_net_udp_local_addr(int64_t handle, char** out_ptr, int64_t* out_len) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("udp_local_addr", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_UDP) {
        return aic_rt_net_handle_error(slot, handle);
    }
    struct sockaddr_storage addr;
    socklen_t addr_len = (socklen_t)sizeof(addr);
    if (getsockname(slot->fd, (struct sockaddr*)&addr, &addr_len) != 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    char* text = aic_rt_net_format_sockaddr((struct sockaddr*)&addr, addr_len);
    if (text == NULL) {
        return 7;
    }
    aic_rt_write_text_out(out_ptr, out_len, text, strlen(text));
    return 0;
}

int64_t aic_rt_net_udp_send_to(
    int64_t handle,
    const char* addr_ptr,
    int64_t addr_len,
    int64_t addr_cap,
    const char* payload_ptr,
    int64_t payload_len,
    int64_t payload_cap,
    int64_t* out_sent
) {
    (void)addr_cap;
    (void)payload_cap;
    AIC_RT_SANDBOX_BLOCK_NET("udp_send_to", 2);
    if (out_sent != NULL) {
        *out_sent = 0;
    }
    if (payload_len < 0 || (payload_len > 0 && payload_ptr == NULL)) {
        return 6;
    }
    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_UDP) {
        return aic_rt_net_handle_error(slot, handle);
    }

    char* addr = aic_rt_fs_copy_name(addr_ptr, addr_len);
    if (addr == NULL) {
        return 6;
    }
    char* host = NULL;
    char* port = NULL;
    int64_t split = aic_rt_net_split_host_port(addr, &host, &port);
    free(addr);
    if (split != 0) {
        free(host);
        free(port);
        return split;
    }
    if (host[0] == '\0') {
        free(host);
        free(port);
        return 6;
    }

    struct addrinfo* infos = NULL;
    int64_t resolved = aic_rt_net_resolve(host, port, SOCK_DGRAM, 0, 0, &infos);
    free(host);
    free(port);
    if (resolved != 0) {
        return resolved;
    }

    int64_t result = 7;
    for (struct addrinfo* ai = infos; ai != NULL; ai = ai->ai_next) {
        ssize_t sent = sendto(
            slot->fd,
            payload_ptr,
            (size_t)payload_len,
            0,
            ai->ai_addr,
            (socklen_t)ai->ai_addrlen
        );
        if (sent >= 0) {
            if (out_sent != NULL) {
                *out_sent = (int64_t)sent;
            }
            result = 0;
            break;
        }
        result = aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    freeaddrinfo(infos);
    return result;
}

int64_t aic_rt_net_udp_recv_from(
    int64_t handle,
    int64_t max_bytes,
    int64_t timeout_ms,
    char** out_from_ptr,
    int64_t* out_from_len,
    char** out_payload_ptr,
    int64_t* out_payload_len
) {
    AIC_RT_CLEAR_OUT(out_from_ptr);
    AIC_RT_CLEAR_OUT(out_payload_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("udp_recv_from", 2);
    if (out_from_ptr != NULL) {
        *out_from_ptr = NULL;
    }
    if (out_from_len != NULL) {
        *out_from_len = 0;
    }
    if (out_payload_ptr != NULL) {
        *out_payload_ptr = NULL;
    }
    if (out_payload_len != NULL) {
        *out_payload_len = 0;
    }
    if (max_bytes < 0 || timeout_ms < 0) {
        return 6;
    }

    AIC_RT_USE_SOCKET(slot, handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_UDP) {
        return aic_rt_net_handle_error(slot, handle);
    }

    int64_t deadline_ms = aic_rt_net_deadline(timeout_ms);
    size_t cap = aic_rt_net_read_size(max_bytes);
    char* payload = NULL;
    struct sockaddr_storage from;
    socklen_t from_len = (socklen_t)sizeof(from);
    ssize_t got = -1;
    int waits_in_read = aic_rt_net_read_can_wait(slot, timeout_ms);
    while (got < 0) {
        int64_t left = aic_rt_net_time_left(deadline_ms);
        int64_t waited = waits_in_read ? 0 : aic_rt_net_wait_open(slot, 1, left);
        if (waited != 0) {
            free(payload);
            return waited;
        }
        if (payload == NULL) {
            payload = (char*)malloc(cap + 1);
        }
        from_len = (socklen_t)sizeof(from);
        got = recvfrom(
            slot->fd,
            payload,
            cap,
            waits_in_read ? 0 : AIC_RT_NET_RECV_FLAGS,
            (struct sockaddr*)&from,
            &from_len
        );
        waits_in_read = 0;
        int err = got < 0 ? aic_rt_net_last_socket_error() : 0;
        if (got < 0 && err != EINTR && (!aic_rt_net_is_would_block(err) || left == 0)) {
            free(payload);
            return aic_rt_net_call_error(slot, err);
        }
        /* On Linux, a read that waits when another thread closes the socket ends with 0 bytes
         * and without a sender. */
        if (got == 0 && aic_rt_slot_is_closing(slot)) {
            free(payload);
            return 8;
        }
    }
    payload[(size_t)got] = '\0';

    char* from_text = aic_rt_net_format_sockaddr((struct sockaddr*)&from, from_len);
    if (from_text == NULL) {
        free(payload);
        return 7;
    }

    aic_rt_write_text_out(out_from_ptr, out_from_len, from_text, strlen(from_text));

    if (out_payload_ptr != NULL) {
        *out_payload_ptr = payload;
    } else {
        free(payload);
    }
    if (out_payload_len != NULL) {
        *out_payload_len = (int64_t)got;
    }
    return 0;
}

int64_t aic_rt_net_udp_close(int64_t handle) {
    AIC_RT_SANDBOX_BLOCK_NET("udp_close", 2);
    return aic_rt_net_socket_close(handle, AIC_RT_NET_KIND_UDP, AIC_RT_NET_KIND_UDP);
}

static int aic_rt_net_contains_string_item(const AicString* items, size_t count, const char* value) {
    if (items == NULL || value == NULL) {
        return 0;
    }
    for (size_t i = 0; i < count; ++i) {
        if (items[i].ptr != NULL && strcmp(items[i].ptr, value) == 0) {
            return 1;
        }
    }
    return 0;
}

static int aic_rt_net_compare_string_items(const void* lhs, const void* rhs) {
    const AicString* left = (const AicString*)lhs;
    const AicString* right = (const AicString*)rhs;
    const char* left_text = (left != NULL && left->ptr != NULL) ? left->ptr : "";
    const char* right_text = (right != NULL && right->ptr != NULL) ? right->ptr : "";
    return strcmp(left_text, right_text);
}

static int64_t aic_rt_net_dns_collect_lookup_all(
    const char* host_ptr,
    int64_t host_len,
    AicString** out_items,
    size_t* out_count
) {
    if (out_items == NULL || out_count == NULL) {
        return 6;
    }
    *out_items = NULL;
    *out_count = 0;
    if (host_len < 0 || (host_len > 0 && host_ptr == NULL)) {
        return 6;
    }

    char* host = aic_rt_fs_copy_name(host_ptr, host_len);
    if (host == NULL || host[0] == '\0') {
        free(host);
        return 6;
    }

    struct addrinfo hints;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = SOCK_STREAM;
    struct addrinfo* infos = NULL;
    int rc = getaddrinfo(host, NULL, &hints, &infos);
    free(host);
    if (rc != 0) {
        return aic_rt_net_map_gai_error(rc);
    }

    AicString* items = NULL;
    size_t len = 0;
    size_t cap = 0;
    int last_name_rc = 0;
    for (struct addrinfo* ai = infos; ai != NULL; ai = ai->ai_next) {
        char numeric[NI_MAXHOST];
        int name_rc = getnameinfo(
            ai->ai_addr,
            (socklen_t)ai->ai_addrlen,
            numeric,
            sizeof(numeric),
            NULL,
            0,
            NI_NUMERICHOST
        );
        if (name_rc != 0) {
            last_name_rc = name_rc;
            continue;
        }
        if (aic_rt_net_contains_string_item(items, len, numeric)) {
            continue;
        }
        int64_t push_rc = aic_rt_fs_push_string_item(&items, &len, &cap, numeric);
        if (push_rc != 0) {
            freeaddrinfo(infos);
            aic_rt_fs_free_string_items(items, len);
            return push_rc == 4 ? 6 : 7;
        }
    }
    freeaddrinfo(infos);

    if (len == 0) {
        aic_rt_fs_free_string_items(items, len);
        if (last_name_rc != 0) {
            return aic_rt_net_map_gai_error(last_name_rc);
        }
        return 1;
    }

    qsort(items, len, sizeof(AicString), aic_rt_net_compare_string_items);
    *out_items = items;
    *out_count = len;
    return 0;
}

int64_t aic_rt_net_dns_lookup(
    const char* host_ptr,
    int64_t host_len,
    int64_t host_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)host_cap;
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("dns_lookup", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    AicString* items = NULL;
    size_t count = 0;
    int64_t collect_rc = aic_rt_net_dns_collect_lookup_all(host_ptr, host_len, &items, &count);
    if (collect_rc != 0) {
        return collect_rc;
    }
    char* first = aic_rt_copy_bytes(items[0].ptr, (size_t)items[0].len);
    int64_t first_len = items[0].len;
    aic_rt_fs_free_string_items(items, count);
    if (out_ptr != NULL) {
        *out_ptr = first;
    } else {
        free(first);
    }
    if (out_len != NULL) {
        *out_len = first_len;
    }
    return 0;
}

int64_t aic_rt_net_dns_lookup_all(
    const char* host_ptr,
    int64_t host_len,
    int64_t host_cap,
    char** out_ptr,
    int64_t* out_count
) {
    (void)host_cap;
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("dns_lookup_all", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_count != NULL) {
        *out_count = 0;
    }
    AicString* items = NULL;
    size_t count = 0;
    int64_t collect_rc = aic_rt_net_dns_collect_lookup_all(host_ptr, host_len, &items, &count);
    if (collect_rc != 0) {
        return collect_rc;
    }
    aic_rt_fs_write_string_items(out_ptr, out_count, items, count);
    return 0;
}

int64_t aic_rt_net_dns_reverse(
    const char* addr_ptr,
    int64_t addr_len,
    int64_t addr_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)addr_cap;
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("dns_reverse", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    char* addr = aic_rt_fs_copy_name(addr_ptr, addr_len);
    if (addr == NULL || addr[0] == '\0') {
        free(addr);
        return 6;
    }

    struct addrinfo hints;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = SOCK_STREAM;
    hints.ai_flags = AI_NUMERICHOST;
    struct addrinfo* infos = NULL;
    int rc = getaddrinfo(addr, NULL, &hints, &infos);
    free(addr);
    if (rc != 0) {
        return aic_rt_net_map_gai_error(rc);
    }
    if (infos == NULL) {
        return 1;
    }

    char name[NI_MAXHOST];
    int flags = 0;
#ifdef NI_NAMEREQD
    flags |= NI_NAMEREQD;
#endif
    int name_rc = getnameinfo(
        infos->ai_addr,
        (socklen_t)infos->ai_addrlen,
        name,
        sizeof(name),
        NULL,
        0,
        flags
    );
    if (name_rc != 0) {
        freeaddrinfo(infos);
        return aic_rt_net_map_gai_error(name_rc);
    }
    char* out = aic_rt_copy_bytes(name, strlen(name));
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)strlen(name);
    }
    freeaddrinfo(infos);
    return 0;
}

/* The socket of a stream is always in non-blocking mode. OpenSSL forbids two
 * calls at a time with one SSL object, so every call holds `mutex`. No thread
 * holds it while it waits for the peer. */
typedef struct {
    AicSlotHeader header;
#if AIC_RT_TLS_OPENSSL
    SSL* ssl;
    SSL_CTX* ctx;
#endif
    aic_rt_socket_t fd;
    pthread_mutex_t mutex;
    int writing; /* a thread sends a message; guarded by `mutex` */
    pthread_cond_t write_turn; /* `writing` ended, or somebody has to stop */
    int64_t write_error; /* what ended the writes, or 0; guarded by `mutex` */
    int write_waits;     /* OpenSSL holds a part of a message; guarded by `mutex` */
    AicKeptBytes kept;   /* guarded by `mutex` */
    AicNetNews news;
    AicAsyncSocket async;
} AicTlsSlot;

/* The settings of a server for many connections. `ctx` does not change after the start, and
 * each stream has an owner of it of its own. */
typedef struct {
    AicSlotHeader header;
#if AIC_RT_TLS_OPENSSL
    SSL_CTX* ctx;
#endif
    int64_t client_check; /* see aic_rt_tls_server_context */
} AicTlsServerSlot;

static AicSlotTable aic_rt_tls_streams = AIC_RT_SLOT_TABLE_INIT(AicTlsSlot);
static AicSlotTable aic_rt_tls_servers = AIC_RT_SLOT_TABLE_INIT(AicTlsServerSlot);
static int64_t aic_rt_tls_table_limit = AIC_RT_SLOT_MAX;
static pthread_once_t aic_rt_tls_limits_once = PTHREAD_ONCE_INIT;
#if AIC_RT_TLS_OPENSSL
static pthread_once_t aic_rt_tls_init_once = PTHREAD_ONCE_INIT;
static int aic_rt_tls_init_ok = 0;
static atomic_int aic_rt_tls_warned_insecure = 0;
#endif

static void aic_rt_tls_limits_init(void) {
    aic_rt_tls_table_limit = aic_rt_env_parse_bounded_long(
        "LIYANA_RT_LIMIT_TLS_HANDLES",
        AIC_RT_SLOT_MAX,
        1,
        AIC_RT_SLOT_MAX
    );
}

static void aic_rt_tls_limits_ensure(void) {
    (void)pthread_once(&aic_rt_tls_limits_once, aic_rt_tls_limits_init);
}

/* Reads what the peer has sent and nobody will read. When a socket closes with such bytes,
 * Linux resets the connection, and the peer loses the data that it has not read yet. A TLS
 * 1.3 server sends session tickets, so this would happen to each client that only writes. */
static void aic_rt_tls_discard_input(aic_rt_socket_t fd) {
    char bytes[4096];
    if (aic_rt_net_set_nonblocking_state(fd, 1) != 0) {
        return;
    }
    /* The limit is for a peer that sends without an end. */
    for (int round = 0; round < 256; ++round) {
        if (recv(fd, bytes, sizeof(bytes), 0) <= 0) {
            return;
        }
    }
}

/* Leaves a stream. The last thread that leaves a closed stream releases it.
 * Returns the result of closing the socket, or 0. */
static int64_t aic_rt_tls_stream_leave(AicTlsSlot* slot) {
    if (slot == NULL || !aic_rt_slot_leave(slot)) {
        return 0;
    }
#if AIC_RT_TLS_OPENSSL
    SSL_free(slot->ssl);
    SSL_CTX_free(slot->ctx);
    slot->ssl = NULL;
    slot->ctx = NULL;
#endif
    aic_rt_socket_t fd = slot->fd;
    slot->fd = AIC_RT_INVALID_SOCKET;
    aic_rt_kept_clear(&slot->kept);
    pthread_cond_destroy(&slot->write_turn);
    pthread_mutex_destroy(&slot->mutex);
    aic_rt_slot_put(&aic_rt_tls_streams, slot);
    aic_rt_tls_discard_input(fd);
    return aic_rt_net_close_fd(fd);
}

static void aic_rt_tls_stream_exit(AicTlsSlot** slot) {
    (void)aic_rt_tls_stream_leave(*slot);
    *slot = NULL;
}

/* The TLS error code for a handle without an open stream, see aic_rt_net_handle_error. */
static int64_t aic_rt_tls_handle_error(int64_t handle) {
    return aic_rt_slot_was_used(&aic_rt_tls_streams, handle) ? 6 : 5;
}

/* Declares `slot` as the entered stream of `handle` until the end of the scope,
 * or NULL when it is closed. */
#define AIC_RT_USE_TLS(slot, handle) \
    AicTlsSlot* slot AIC_RT_ON_EXIT(aic_rt_tls_stream_exit) = \
        (AicTlsSlot*)aic_rt_slot_enter(&aic_rt_tls_streams, handle)

#if AIC_RT_TLS_OPENSSL
/* Makes a stream from a finished handshake. The stream takes the socket over
 * from `net_slot`, which the caller has entered. On failure the caller still
 * owns `ssl`, `ctx` and the socket. */
static int64_t aic_rt_tls_adopt(
    SSL* ssl,
    SSL_CTX* ctx,
    AicNetSlot* net_slot,
    int64_t* out_tls_handle
) {
    aic_rt_tls_limits_ensure();
    AicTlsSlot* slot =
        (AicTlsSlot*)aic_rt_slot_take(&aic_rt_tls_streams, aic_rt_tls_table_limit);
    if (slot == NULL) {
        return 7;
    }
    if (pthread_mutex_init(&slot->mutex, NULL) != 0) {
        aic_rt_slot_put(&aic_rt_tls_streams, slot);
        return 7;
    }
    if (pthread_cond_init(&slot->write_turn, NULL) != 0) {
        pthread_mutex_destroy(&slot->mutex);
        aic_rt_slot_put(&aic_rt_tls_streams, slot);
        return 7;
    }
    aic_rt_socket_t fd = net_slot->fd;
    if (!aic_rt_net_socket_give_away(net_slot)) {
        /* Another thread closed the socket during the handshake. */
        pthread_cond_destroy(&slot->write_turn);
        pthread_mutex_destroy(&slot->mutex);
        aic_rt_slot_put(&aic_rt_tls_streams, slot);
        return 6;
    }
    (void)aic_rt_net_set_nonblocking_state(fd, 1);
    slot->ssl = ssl;
    slot->ctx = ctx;
    slot->fd = fd;
    slot->writing = 0;
    slot->write_error = 0;
    slot->write_waits = 0;
    aic_rt_kept_init(&slot->kept);
    atomic_store(&slot->news.changes, 0);
    atomic_store(&slot->news.waiting, 0);
    aic_rt_async_socket_init(&slot->async, slot, fd, 1);
    int64_t handle = aic_rt_slot_open(slot);
    slot->async.handle = handle; /* nobody else has it yet */
    if (out_tls_handle != NULL) {
        *out_tls_handle = handle;
    }
    return 0;
}
#endif

static int64_t aic_rt_tls_copy_optional_string(
    const char* ptr,
    int64_t len,
    int64_t has_value,
    char** out_value
) {
    if (out_value != NULL) {
        *out_value = NULL;
    }
    if (has_value == 0) {
        return 0;
    }
    if (len < 0 || (len > 0 && ptr == NULL)) {
        return 5;
    }
    char* copy = aic_rt_fs_copy_name(ptr, len);
    if (copy == NULL) {
        return 5;
    }
    if (out_value != NULL) {
        *out_value = copy;
    } else {
        free(copy);
    }
    return 0;
}

static int64_t aic_rt_tls_map_net_error(int64_t net_error) {
    if (net_error == 0) {
        return 0;
    }
    if (net_error == 4) {
        return 8;
    }
    if (net_error == 6) {
        return 5;
    }
    if (net_error == 8) {
        return 6;
    }
    if (net_error == 9) {
        return 9;
    }
    return 7;
}

#if AIC_RT_TLS_OPENSSL
/* OpenSSL writes to the socket itself. On a connection that the peer closed this
 * raises SIGPIPE, which ends the program. The socket prevents it on systems with
 * SO_NOSIGPIPE. On the others AIC_RT_TLS_NO_SIGPIPE keeps the signal from the
 * thread until the end of the scope, and drops it when a write raised it. */
#if defined(SO_NOSIGPIPE) || defined(_WIN32)
#define AIC_RT_TLS_NO_SIGPIPE() ((void)0)
#else
typedef struct {
    int is_held;
    sigset_t before;
} AicTlsSignalHold;

static AicTlsSignalHold aic_rt_tls_signal_hold(void) {
    AicTlsSignalHold hold;
    sigset_t broken_pipe;
    sigemptyset(&broken_pipe);
    sigaddset(&broken_pipe, SIGPIPE);
    /* The program can hold the signal back itself. Then nothing is to do. */
    hold.is_held = pthread_sigmask(SIG_BLOCK, &broken_pipe, &hold.before) == 0 &&
        sigismember(&hold.before, SIGPIPE) == 0;
    return hold;
}

static void aic_rt_tls_signal_drop(AicTlsSignalHold* hold) {
    if (!hold->is_held) {
        return;
    }
    int system_error = errno;
    sigset_t broken_pipe;
    sigemptyset(&broken_pipe);
    sigaddset(&broken_pipe, SIGPIPE);
#ifdef __linux__
    struct timespec no_time = {0, 0};
    while (sigtimedwait(&broken_pipe, NULL, &no_time) < 0 && errno == EINTR) {
    }
#else
    sigset_t pending;
    int number = 0;
    if (sigpending(&pending) == 0 && sigismember(&pending, SIGPIPE) == 1) {
        (void)sigwait(&broken_pipe, &number);
    }
#endif
    (void)pthread_sigmask(SIG_SETMASK, &hold->before, NULL);
    errno = system_error;
}

#define AIC_RT_TLS_NO_SIGPIPE() \
    AicTlsSignalHold signal_hold AIC_RT_ON_EXIT(aic_rt_tls_signal_drop) = \
        aic_rt_tls_signal_hold(); \
    (void)signal_hold
#endif

/* SSL_OP_CLEANSE_PLAINTEXT covers the record buffer, not scratch space on the stack.
 * Even a short read can process a whole record. Allow for that in addition to the
 * scratch space used for a hash. Keep this frame separate from the call to SSL_read. */
static __attribute__((noinline)) void aic_rt_tls_erase_stack(void) {
    char left[AIC_RT_EXACT_READ_MAX + 4096];
    aic_rt_erase(left, sizeof(left));
}

/* One SSL_read or SSL_write. Returns the result of the call. `*out_error` is 0
 * when the call has to be repeated after the socket is ready for reading or
 * writing (`*out_want_read`), and an error code when the stream failed. The
 * caller holds `mutex`. */
static int aic_rt_tls_io_locked(
    AicTlsSlot* slot,
    void* buffer,
    int len,
    int is_write,
    int* out_want_read,
    int64_t* out_error
) {
    *out_want_read = 1;
    *out_error = 7;
    if (is_write && slot->write_error != 0) {
        *out_error = slot->write_error;
        return -1;
    }
    AIC_RT_TLS_NO_SIGPIPE();
    /* SSL_get_error also reads the errors that other streams left in this thread. */
    ERR_clear_error();
    errno = 0;
    int rc = is_write ? SSL_write(slot->ssl, buffer, len) : SSL_read(slot->ssl, buffer, len);
    if (rc <= 0) {
        int system_error = errno;
        int ssl_error = SSL_get_error(slot->ssl, rc);
        if (ssl_error == SSL_ERROR_WANT_READ || ssl_error == SSL_ERROR_WANT_WRITE) {
            *out_want_read = ssl_error == SSL_ERROR_WANT_READ;
            *out_error = 0;
        } else if (ssl_error == SSL_ERROR_ZERO_RETURN) {
            *out_error = 6;
        } else if (ssl_error == SSL_ERROR_SYSCALL) {
            *out_error = system_error == 0
                ? 6
                : aic_rt_tls_map_net_error(aic_rt_net_map_errno(aic_rt_net_last_socket_error()));
        }
        if (*out_error != 0 && aic_rt_slot_is_closing(slot)) {
            /* The close of another thread already ended the stream with SSL_shutdown. */
            *out_error = 6;
        }
        if (is_write) {
            /* OpenSSL gives the reason only once. */
            slot->write_error = *out_error;
            slot->write_waits = *out_error == 0 && !*out_want_read;
        }
    } else if (is_write) {
        slot->write_waits = 0;
    } else {
        slot->kept.next_pos += rc;
        if (SSL_pending(slot->ssl) > 0) {
            /* The socket is empty, so another reader would wait for these bytes. */
            aic_rt_net_tell(&slot->news);
        }
    }
    if (!is_write) {
        /* Finish SSL_get_error first. A retry or a timeout can also leave scratch data. */
        aic_rt_tls_erase_stack();
    }
    return rc;
}

/* The same for a caller without the mutex. A read takes the bytes first that went back into
 * the stream, and `*out_pos` is the position of its first byte; for a write, `out_pos` is
 * NULL. */
static int aic_rt_tls_io(
    AicTlsSlot* slot,
    void* buffer,
    int len,
    int64_t* out_pos,
    int* out_want_read,
    int64_t* out_error
) {
    *out_want_read = 1;
    *out_error = 7;
    if (pthread_mutex_lock(&slot->mutex) != 0) {
        return -1;
    }
    int rc = 0;
    if (out_pos != NULL) {
        rc = (int)aic_rt_kept_take(&slot->kept, (char*)buffer, (size_t)len, out_pos);
    }
    if (rc == 0) {
        if (out_pos != NULL) {
            *out_pos = slot->kept.next_pos;
        }
        rc = aic_rt_tls_io_locked(slot, buffer, len, out_pos == NULL, out_want_read, out_error);
    }
    pthread_mutex_unlock(&slot->mutex);
    return rc;
}

/* Why the caller must stop to wait: an error code, or 0. */
static int64_t aic_rt_tls_stop_reason(AicTlsSlot* slot, int64_t deadline_ms) {
    if (aic_rt_slot_is_closing(slot)) {
        return 6;
    }
    return aic_rt_net_time_left(deadline_ms) == 0 ? 8 : 0;
}

/* Waits until it can make sense to try again. Returns 0 then, or why the caller must stop.
 * `seen` is the number in `slot->news.changes` from before the last try. */
static int64_t aic_rt_tls_wait_ready(
    AicTlsSlot* slot,
    unsigned seen,
    int want_read,
    int64_t deadline_ms
) {
    int64_t stop = aic_rt_tls_stop_reason(slot, deadline_ms);
    if (stop != 0) {
        return stop;
    }
    int64_t left = aic_rt_net_time_left(deadline_ms);
    int64_t waited = aic_rt_net_wait_news(slot, &slot->news, &seen, slot->fd, want_read, left);
    return waited == AIC_RT_NET_NEWS ? 0 : aic_rt_tls_map_net_error(waited);
}

/* OpenSSL must finish one message before the next one starts, so a second
 * sender waits for its turn. */
static int64_t aic_rt_tls_write_begin(AicTlsSlot* slot, int64_t deadline_ms) {
    if (pthread_mutex_lock(&slot->mutex) != 0) {
        return 7;
    }
    int64_t stop = 0;
    while (slot->writing) {
        stop = aic_rt_tls_stop_reason(slot, deadline_ms);
        if (stop != 0) {
            break;
        }
        /* An hour is no limit for the caller: the loop goes on after it. */
        int64_t left = aic_rt_net_time_left(deadline_ms);
        struct timespec until;
        if (aic_rt_net_async_make_deadline(left < 3600000 ? left : 3600000, &until) != 0) {
            stop = 7;
            break;
        }
        (void)pthread_cond_timedwait(&slot->write_turn, &slot->mutex, &until);
    }
    if (stop == 0) {
        slot->writing = 1;
    }
    pthread_mutex_unlock(&slot->mutex);
    return stop;
}

static void aic_rt_tls_write_end(AicTlsSlot* slot) {
    if (pthread_mutex_lock(&slot->mutex) == 0) {
        slot->writing = 0;
        if (slot->write_waits && slot->write_error == 0) {
            /* The sender gave up in the middle of a message. OpenSSL still has the rest and the
             * address of the buffer, so nothing can follow. */
            slot->write_error = 7;
        }
        pthread_cond_signal(&slot->write_turn);
        pthread_mutex_unlock(&slot->mutex);
    }
}
#endif

/* `timeout_ms` below 0 means no timeout. `*out_sent` is right after an error
 * too. */
static int64_t aic_rt_tls_send_all(
    int64_t tls_handle,
    const char* payload_ptr,
    int64_t payload_len,
    int64_t timeout_ms,
    int64_t* out_sent
) {
    *out_sent = 0;
    AIC_RT_USE_TLS(slot, tls_handle);
    if (slot == NULL) {
        return aic_rt_tls_handle_error(tls_handle);
    }
#if !AIC_RT_TLS_OPENSSL
    (void)payload_ptr;
    (void)payload_len;
    (void)timeout_ms;
    return 5;
#else
    int64_t deadline_ms = timeout_ms < 0 ? INT64_MAX : aic_rt_net_deadline(timeout_ms);
    int64_t err = aic_rt_tls_write_begin(slot, deadline_ms);
    if (err != 0) {
        return err;
    }
    while (err == 0 && *out_sent < payload_len) {
        int64_t remaining = payload_len - *out_sent;
        int want_read = 0;
        unsigned seen = atomic_load(&slot->news.changes);
        int rc = aic_rt_tls_io(
            slot,
            (void*)(payload_ptr + *out_sent),
            remaining > INT_MAX ? INT_MAX : (int)remaining,
            NULL,
            &want_read,
            &err
        );
        if (rc > 0) {
            *out_sent += rc;
            err = 0;
        } else if (err == 0) {
            err = aic_rt_tls_wait_ready(slot, seen, want_read, deadline_ms);
        }
    }
    aic_rt_tls_write_end(slot);
    aic_rt_async_look(&slot->async);
    return err;
#endif
}

static int64_t aic_rt_tls_recv_some(
    int64_t tls_handle,
    int64_t max_bytes,
    int64_t timeout_ms,
    char** out_ptr,
    int64_t* out_len,
    int64_t* out_pos
) {
    *out_ptr = NULL;
    *out_len = 0;
    *out_pos = 0;
    AIC_RT_USE_TLS(slot, tls_handle);
    if (slot == NULL) {
        return aic_rt_tls_handle_error(tls_handle);
    }
#if !AIC_RT_TLS_OPENSSL
    (void)max_bytes;
    (void)timeout_ms;
    return 5;
#else
    if (max_bytes == 0) {
        /* A read of 0 bytes looks like the end of the stream. */
        *out_ptr = aic_rt_copy_bytes("", 0);
        return 0;
    }
    int64_t deadline_ms = aic_rt_net_deadline(timeout_ms);
    size_t cap = aic_rt_net_read_size(max_bytes);
    char* buffer = (char*)malloc(cap + 1);
    for (;;) {
        /* Reads before it waits: another reader can have moved the data from the
         * socket into the SSL object. */
        unsigned seen = atomic_load(&slot->news.changes);
        int want_read = 1;
        int64_t err = 0;
        int rc = aic_rt_tls_io(slot, buffer, (int)cap, out_pos, &want_read, &err);
        if (rc > 0) {
            buffer[(size_t)rc] = '\0';
            *out_ptr = buffer;
            *out_len = rc;
            /* OpenSSL can have more bytes now, for an operation that waits. */
            aic_rt_async_look(&slot->async);
            return 0;
        }
        if (err == 0) {
            err = aic_rt_tls_wait_ready(slot, seen, want_read, deadline_ms);
        }
        if (err != 0) {
            free(buffer);
            return err;
        }
    }
#endif
}

/* ---- The operations of `std.tls`, see AicAsyncLoop ---- */

/* How much a send gives to OpenSSL at a time, so that other operations get their turn. */
#define AIC_RT_TLS_ASYNC_SEND_MAX (256 * 1024)

static AicAsyncSocket* aic_rt_tls_async_enter(int64_t handle) {
    AicTlsSlot* slot = (AicTlsSlot*)aic_rt_slot_enter(&aic_rt_tls_streams, handle);
    return slot == NULL ? NULL : &slot->async;
}

static void aic_rt_tls_async_leave(AicAsyncSocket* socket) {
    (void)aic_rt_tls_stream_leave((AicTlsSlot*)socket->slot);
}

/* Gives bytes back to the stream, like aic_rt_net_keep. */
static void aic_rt_tls_async_keep(int64_t handle, int64_t pos, const char* bytes, size_t len) {
    AIC_RT_USE_TLS(slot, handle);
    if (slot == NULL) {
        return;
    }
    pthread_mutex_lock(&slot->mutex);
    aic_rt_kept_put(&slot->kept, pos, bytes, len);
    pthread_mutex_unlock(&slot->mutex);
    aic_rt_net_tell(&slot->news);
    aic_rt_async_look(&slot->async);
}

#if AIC_RT_TLS_OPENSSL
static void aic_rt_tls_async_turn_ends(AicAsyncSocket* socket) {
    aic_rt_tls_write_end((AicTlsSlot*)socket->slot);
}

/* See aic_rt_net_async_step. */
static int aic_rt_tls_async_step(AicAsyncOp* op) {
    AicTlsSlot* slot = (AicTlsSlot*)op->socket->slot;
    int64_t err = 0;
    int want_read = 1;
    int rc = 0;
    if (op->kind == AIC_RT_ASYNC_OP_SEND) {
        int64_t left = op->payload_len - op->sent;
        int len = (int)(left < AIC_RT_TLS_ASYNC_SEND_MAX ? left : AIC_RT_TLS_ASYNC_SEND_MAX);
        pthread_mutex_lock(&slot->mutex);
        op->has_turn |= !slot->writing;
        slot->writing = 1;
        if (op->has_turn && len > 0) {
            char* next = op->payload_ptr + op->sent;
            rc = aic_rt_tls_io_locked(slot, next, len, 1, &want_read, &err);
        }
        pthread_mutex_unlock(&slot->mutex);
        if (!op->has_turn) {
            op->events = AIC_RT_ASYNC_TURN;
            return 0;
        }
        op->sent += rc > 0 ? rc : 0;
        op->out_int = op->sent;
        want_read = want_read && rc <= 0;
        if (op->sent >= op->payload_len) {
            return 1;
        }
    } else {
        size_t cap = aic_rt_net_read_size(op->max_bytes);
        if (cap == 0) {
            /* A read of 0 bytes looks like the end of the stream. */
            op->out_string_ptr = aic_rt_copy_bytes("", 0);
            return 1;
        }
        char* buffer = (char*)malloc(cap + 1);
        rc = aic_rt_tls_io(slot, buffer, (int)cap, &op->out_int, &want_read, &err);
        if (rc > 0) {
            buffer[(size_t)rc] = '\0';
            op->out_string_ptr = buffer;
            op->out_string_len = rc;
            return 1;
        }
        free(buffer);
    }
    op->err_code = rc > 0 ? 0 : err;
    op->events = want_read ? AIC_RT_ASYNC_READ : AIC_RT_ASYNC_WRITE;
    return op->err_code != 0;
}
#else
static void aic_rt_tls_async_turn_ends(AicAsyncSocket* socket) {
    (void)socket;
}

static int aic_rt_tls_async_step(AicAsyncOp* op) {
    op->err_code = 5;
    return 1;
}
#endif

int64_t aic_rt_tls_async_send_submit(
    int64_t tls_handle,
    const char* payload_ptr,
    int64_t payload_len,
    int64_t payload_cap,
    int64_t timeout_ms,
    int64_t* out_op
) {
    (void)payload_cap;
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_send_submit", 2);
    aic_rt_tls_limits_ensure();
    if (out_op != NULL) {
        *out_op = 0;
    }
    if (payload_len < 0 || timeout_ms < 0 || (payload_len > 0 && payload_ptr == NULL)) {
        return 5;
    }
    char* payload = aic_rt_copy_bytes(payload_ptr, (size_t)payload_len);
    return aic_rt_async_submit(
        1, AIC_RT_ASYNC_OP_SEND, tls_handle, 0, timeout_ms, payload, payload_len, out_op
    );
}

int64_t aic_rt_tls_async_recv_submit(
    int64_t tls_handle,
    int64_t max_bytes,
    int64_t timeout_ms,
    int64_t* out_op
) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_recv_submit", 2);
    aic_rt_tls_limits_ensure();
    if (out_op != NULL) {
        *out_op = 0;
    }
    if (max_bytes < 0 || timeout_ms < 0) {
        return 5;
    }
    return aic_rt_async_submit(
        1, AIC_RT_ASYNC_OP_RECV, tls_handle, max_bytes, timeout_ms, NULL, 0, out_op
    );
}

int64_t aic_rt_tls_async_wait_int(int64_t op_handle, int64_t timeout_ms, int64_t* out_value) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_wait_int", 2);
    if (out_value != NULL) {
        *out_value = 0;
    }
    if (timeout_ms < 0) {
        return 5;
    }
    return aic_rt_async_take(1, op_handle, 0, timeout_ms, out_value, NULL, NULL);
}

int64_t aic_rt_tls_async_wait_string(
    int64_t op_handle,
    int64_t timeout_ms,
    char** out_ptr,
    int64_t* out_len
) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_wait_string", 2);
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (timeout_ms < 0) {
        return 5;
    }
    return aic_rt_async_take(1, op_handle, 1, timeout_ms, NULL, out_ptr, out_len);
}

int64_t aic_rt_tls_async_cancel(int64_t op_handle, int64_t* out_cancelled) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_cancel", 2);
    if (out_cancelled != NULL) {
        *out_cancelled = 0;
    }
    if (op_handle < AIC_RT_TLS_OP_MARK) {
        return 5;
    }
    return aic_rt_async_cancel(1, op_handle, out_cancelled);
}

/* Cancels the operations of `std.tls` that run, and ends the threads without operations of
 * `std.net`. The next operation starts them again. */
int64_t aic_rt_tls_async_shutdown(void) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_shutdown", 2);
    aic_rt_net_async_limits_ensure();
    for (int64_t i = 0; i < aic_rt_slot_table_len(&aic_rt_tls_async_ops); ++i) {
        int64_t handle = aic_rt_slot_handle_at(&aic_rt_tls_async_ops, i);
        if (handle != 0) {
            (void)aic_rt_async_cancel(1, handle + AIC_RT_TLS_OP_MARK, NULL);
        }
    }
    for (int64_t i = 0; i < aic_rt_net_async_worker_limit; ++i) {
        aic_rt_async_loop_stop(&aic_rt_async_loops[i]);
    }
    return 0;
}

int64_t aic_rt_tls_async_pressure(
    int64_t* out_active_ops,
    int64_t* out_queue_depth,
    int64_t* out_op_limit,
    int64_t* out_queue_limit
) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_pressure", 2);
    int64_t active_ops = aic_rt_async_active(1);
    int64_t occupied_ops = 0;
    for (int64_t i = 0; i < aic_rt_slot_table_len(&aic_rt_tls_async_ops); ++i) {
        occupied_ops += aic_rt_slot_handle_at(&aic_rt_tls_async_ops, i) != 0;
    }
    if (out_active_ops != NULL) {
        *out_active_ops = active_ops;
    }
    if (out_queue_depth != NULL) {
        *out_queue_depth = occupied_ops;
    }
    if (out_op_limit != NULL) {
        *out_op_limit = aic_rt_tls_async_op_limit;
    }
    if (out_queue_limit != NULL) {
        *out_queue_limit = aic_rt_tls_async_op_limit;
    }
    return 0;
}

#if AIC_RT_TLS_OPENSSL
#if defined(__has_feature)
#if __has_feature(thread_sanitizer) && OPENSSL_VERSION_NUMBER >= 0x30000000L
#define AIC_RT_TLS_FILL_NAMES 1
#endif
#endif

#ifdef AIC_RT_TLS_FILL_NAMES
#define AIC_RT_TLS_IGNORE(type) \
    static void aic_rt_tls_ignore_##type(type* method, void* arg) { \
        (void)method; \
        (void)arg; \
    }
AIC_RT_TLS_IGNORE(EVP_MD)
AIC_RT_TLS_IGNORE(EVP_CIPHER)
AIC_RT_TLS_IGNORE(EVP_MAC)
AIC_RT_TLS_IGNORE(EVP_KDF)
AIC_RT_TLS_IGNORE(EVP_RAND)
AIC_RT_TLS_IGNORE(EVP_KEYMGMT)
AIC_RT_TLS_IGNORE(EVP_KEYEXCH)
AIC_RT_TLS_IGNORE(EVP_SIGNATURE)
AIC_RT_TLS_IGNORE(EVP_ASYM_CIPHER)
AIC_RT_TLS_IGNORE(EVP_KEM)
AIC_RT_TLS_IGNORE(OSSL_ENCODER)
AIC_RT_TLS_IGNORE(OSSL_DECODER)
AIC_RT_TLS_IGNORE(OSSL_STORE_LOADER)

/* OpenSSL has one table with the names of all algorithms, and adds the names of a kind when a
 * program uses this kind for the first time. Since 3.5, threads read the table without a lock,
 * and atomic steps make this safe. ThreadSanitizer does not see these steps, because OpenSSL is
 * built without it. It sees the `memcpy` and the `memcmp` of a name, and reports a data race.
 *
 * So a build with ThreadSanitizer adds all names here, before a second thread can use OpenSSL.
 * This hides no report about other data. */
static void aic_rt_tls_fill_names(void) {
#define AIC_RT_TLS_FILL(type) type##_do_all_provided(NULL, aic_rt_tls_ignore_##type, NULL)
    AIC_RT_TLS_FILL(EVP_MD);
    AIC_RT_TLS_FILL(EVP_CIPHER);
    AIC_RT_TLS_FILL(EVP_MAC);
    AIC_RT_TLS_FILL(EVP_KDF);
    AIC_RT_TLS_FILL(EVP_RAND);
    AIC_RT_TLS_FILL(EVP_KEYMGMT);
    AIC_RT_TLS_FILL(EVP_KEYEXCH);
    AIC_RT_TLS_FILL(EVP_SIGNATURE);
    AIC_RT_TLS_FILL(EVP_ASYM_CIPHER);
    AIC_RT_TLS_FILL(EVP_KEM);
    AIC_RT_TLS_FILL(OSSL_ENCODER);
    AIC_RT_TLS_FILL(OSSL_DECODER);
    AIC_RT_TLS_FILL(OSSL_STORE_LOADER);
}
#endif

static void aic_rt_tls_init(void) {
#if OPENSSL_VERSION_NUMBER >= 0x10100000L
    /* Until version 4, OpenSSL frees its global data in an `atexit` handler. A task can still
     * use a stream then: nobody waits for it at the end of `main`. The end of its thread also
     * needs this data. The memory goes back to the system with the process. */
#ifdef OPENSSL_INIT_NO_ATEXIT
    aic_rt_tls_init_ok = OPENSSL_init_ssl(OPENSSL_INIT_NO_ATEXIT, NULL) == 1;
#else
    aic_rt_tls_init_ok = OPENSSL_init_ssl(0, NULL) == 1;
#endif
#ifdef AIC_RT_TLS_FILL_NAMES
    aic_rt_tls_fill_names();
#endif
#else
    SSL_library_init();
    SSL_load_error_strings();
    OpenSSL_add_ssl_algorithms();
    aic_rt_tls_init_ok = 1;
#endif
}

static int aic_rt_tls_ensure_initialized(void) {
    (void)pthread_once(&aic_rt_tls_init_once, aic_rt_tls_init);
    return aic_rt_tls_init_ok;
}

static int64_t aic_rt_tls_map_verify_error(int64_t verify_error) {
    switch (verify_error) {
        case X509_V_OK:
            return 0;
#ifdef X509_V_ERR_CERT_HAS_EXPIRED
        case X509_V_ERR_CERT_HAS_EXPIRED:
            return 3;
#endif
#ifdef X509_V_ERR_HOSTNAME_MISMATCH
        case X509_V_ERR_HOSTNAME_MISMATCH:
            return 4;
#endif
#ifdef X509_V_ERR_IP_ADDRESS_MISMATCH
        case X509_V_ERR_IP_ADDRESS_MISMATCH:
            return 4;
#endif
        default:
            return 2;
    }
}

static int64_t aic_rt_tls_map_ssl_handshake_error(SSL* ssl, int ssl_error, int64_t verify_server) {
    if (ssl_error == SSL_ERROR_ZERO_RETURN) {
        return 6;
    }
    if (ssl_error == SSL_ERROR_SYSCALL) {
        if (errno != 0) {
            return 7;
        }
        return 6;
    }
    if (ssl_error == SSL_ERROR_SSL) {
#ifdef SSL_R_UNEXPECTED_EOF_WHILE_READING
        /* Since version 3, OpenSSL reports a peer that went away like this. */
        if (ERR_GET_REASON(ERR_peek_error()) == SSL_R_UNEXPECTED_EOF_WHILE_READING) {
            return 6;
        }
#endif
        if (verify_server != 0) {
            int64_t verify_error = (int64_t)SSL_get_verify_result(ssl);
            int64_t mapped = aic_rt_tls_map_verify_error(verify_error);
            if (mapped != 0) {
                return mapped;
            }
        }
        return 1;
    }
    return 1;
}

/* Runs the handshake on the socket of `net_slot`, which is in non-blocking mode. A peer that
 * sends nothing can hold it no longer than `deadline_ms`. */
static int64_t aic_rt_tls_handshake(
    SSL* ssl,
    AicNetSlot* net_slot,
    int is_server,
    int64_t verify_server,
    int64_t deadline_ms
) {
    for (;;) {
        ERR_clear_error();
        errno = 0;
        int rc = is_server ? SSL_accept(ssl) : SSL_connect(ssl);
        if (rc == 1) {
            return 0;
        }
        int ssl_error = SSL_get_error(ssl, rc);
        int want_read = ssl_error == SSL_ERROR_WANT_READ;
        if (!want_read && ssl_error != SSL_ERROR_WANT_WRITE) {
            return aic_rt_slot_is_closing(net_slot)
                ? 6
                : aic_rt_tls_map_ssl_handshake_error(ssl, ssl_error, verify_server);
        }
        int64_t left = aic_rt_net_time_left(deadline_ms);
        int64_t waited = aic_rt_net_wait_open(net_slot, want_read, left);
        if (waited != 0) {
            return aic_rt_tls_map_net_error(waited);
        }
    }
}
#endif

#if AIC_RT_TLS_OPENSSL
/* OpenSSL erases the text of a record in its own buffer as soon as a read has it. A connection
 * can get a password at any time, see aic_rt_tls_recv_secret. */
static void aic_rt_tls_erase_plaintext(SSL_CTX* ctx) {
#ifdef SSL_OP_CLEANSE_PLAINTEXT
    SSL_CTX_set_options(ctx, SSL_OP_CLEANSE_PLAINTEXT);
#else
    (void)ctx;
#endif
}

/* The functions below read PEM text and never a file: a program reads its files itself, with the
 * effect and the capability `fs`. */

/* Trusts the certificates in `pem`, and uses its revocation lists. 0 when there is none. */
static int aic_rt_tls_trust(SSL_CTX* ctx, const char* pem) {
    BIO* bio = BIO_new_mem_buf(pem, -1);
    if (bio == NULL) {
        return 0;
    }
    STACK_OF(X509_INFO)* items = PEM_X509_INFO_read_bio(bio, NULL, NULL, NULL);
    BIO_free(bio);
    if (items == NULL) {
        return 0;
    }
    X509_STORE* store = SSL_CTX_get_cert_store(ctx);
    int found = 0;
    int ok = 1;
    for (int i = 0; ok && i < sk_X509_INFO_num(items); ++i) {
        X509_INFO* item = sk_X509_INFO_value(items, i);
        if (item->x509 != NULL) {
            ok = X509_STORE_add_cert(store, item->x509) == 1;
            found = 1;
        }
        if (ok && item->crl != NULL) {
            ok = X509_STORE_add_crl(store, item->crl) == 1;
            found = 1;
        }
    }
    sk_X509_INFO_pop_free(items, X509_INFO_free);
    return ok && found;
}

/* Uses the first certificate in `pem` as the own one, and sends the others with it. */
static int aic_rt_tls_use_certificates(SSL_CTX* ctx, const char* pem) {
    BIO* bio = BIO_new_mem_buf(pem, -1);
    if (bio == NULL) {
        return 0;
    }
    X509* own = PEM_read_bio_X509_AUX(bio, NULL, NULL, NULL);
    int ok = own != NULL && SSL_CTX_use_certificate(ctx, own) == 1;
    X509_free(own);
    while (ok) {
        X509* next = PEM_read_bio_X509(bio, NULL, NULL, NULL);
        if (next == NULL) {
            unsigned long err = ERR_peek_last_error();
            ok = ERR_GET_LIB(err) == ERR_LIB_PEM && ERR_GET_REASON(err) == PEM_R_NO_START_LINE;
            break;
        }
        /* The context owns `next` after a success. */
        if (SSL_CTX_add_extra_chain_cert(ctx, next) != 1) {
            X509_free(next);
            ok = 0;
        }
    }
    BIO_free(bio);
    if (ok) {
        /* The end of the text is an error for OpenSSL, and must not count for the connection. */
        ERR_clear_error();
    }
    return ok;
}

static int aic_rt_tls_use_key(SSL_CTX* ctx, const char* pem) {
    BIO* bio = BIO_new_mem_buf(pem, -1);
    if (bio == NULL) {
        return 0;
    }
    EVP_PKEY* key = PEM_read_bio_PrivateKey(bio, NULL, NULL, NULL);
    BIO_free(bio);
    int ok = key != NULL && SSL_CTX_use_PrivateKey(ctx, key) == 1;
    EVP_PKEY_free(key);
    return ok;
}

/* Tells the server which `name` the client wants (SNI), and with `verify` accepts only a
 * certificate for it. For an IP address, the certificate has to name the address, and the
 * server gets no name (RFC 6066). Changes `name`. */
static int aic_rt_tls_set_server_name(SSL* ssl, char* name, int64_t verify) {
    X509_VERIFY_PARAM* param = SSL_get0_param(ssl);
    size_t len = strlen(name);
    if (len > 1 && name[len - 1] == '.') {
        /* `example.com.` is the full form of `example.com`, and no certificate has the dot. */
        name[len - 1] = '\0';
    }
    char* zone = strchr(name, ':') == NULL ? NULL : strchr(name, '%');
    if (zone != NULL) {
        /* The zone of an IPv6 address has a meaning on this computer only. */
        *zone = '\0';
    }
    unsigned char address[sizeof(struct in6_addr)];
    if (inet_pton(AF_INET, name, address) == 1 || inet_pton(AF_INET6, name, address) == 1) {
        return verify == 0 || X509_VERIFY_PARAM_set1_ip_asc(param, name) == 1;
    }
    if (SSL_set_tlsext_host_name(ssl, name) != 1) {
        return 0;
    }
    if (verify == 0) {
        return 1;
    }
    if (name[0] == '.') {
        /* No host has such a name. OpenSSL takes it for every host below the domain. */
        return 0;
    }
    /* Match the host against subjectAltName only (RFC 6125). OpenSSL 3.x
       falls back to the subject CN when the certificate has no DNS SAN;
       OpenSSL 4.1 does not. The flag gives one behavior on both. */
#ifdef X509_CHECK_FLAG_NEVER_CHECK_SUBJECT
    X509_VERIFY_PARAM_set_hostflags(param, X509_CHECK_FLAG_NEVER_CHECK_SUBJECT);
#endif
    return X509_VERIFY_PARAM_set1_host(param, name, 0) == 1;
}
#endif

static int64_t aic_rt_tls_connect_core(
    int64_t tcp_handle,
    int64_t verify_server,
    const char* ca_cert_ptr,
    int64_t ca_cert_len,
    int64_t ca_cert_cap,
    int64_t has_ca_cert,
    const char* client_cert_ptr,
    int64_t client_cert_len,
    int64_t client_cert_cap,
    int64_t has_client_cert,
    const char* client_key_ptr,
    int64_t client_key_len,
    int64_t client_key_cap,
    int64_t has_client_key,
    const char* server_name_ptr,
    int64_t server_name_len,
    int64_t server_name_cap,
    int64_t has_server_name,
    int64_t deadline_ms,
    int64_t* out_tls_handle
) {
    (void)deadline_ms;
    (void)ca_cert_cap;
    (void)client_cert_cap;
    (void)client_key_cap;
    (void)server_name_cap;
    if (out_tls_handle != NULL) {
        *out_tls_handle = 0;
    }
    if (!(verify_server == 0 || verify_server == 1)) {
        return 5;
    }
    if (!(has_ca_cert == 0 || has_ca_cert == 1) ||
        !(has_client_cert == 0 || has_client_cert == 1) ||
        !(has_client_key == 0 || has_client_key == 1) ||
        !(has_server_name == 0 || has_server_name == 1)) {
        return 5;
    }
    if ((has_client_cert == 1 && has_client_key == 0) ||
        (has_client_cert == 0 && has_client_key == 1)) {
        return 5;
    }
    if (verify_server == 1 && (has_server_name == 0 || server_name_len == 0)) {
        /* Without a name, the certificate of every other host would be good too. */
        return 10;
    }

    AIC_RT_USE_SOCKET(net_slot, tcp_handle);
    if (net_slot == NULL || net_slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_tls_map_net_error(aic_rt_net_handle_error(net_slot, tcp_handle));
    }
    if (atomic_load(&net_slot->kept.len) != 0) {
        /* The peer sent something else than TLS after its last request. */
        return 5;
    }
    aic_rt_socket_t fd = net_slot->fd;
    /* The handshake waits by itself. After a failure, the caller closes the socket. */
    int nonblocking_rc = aic_rt_net_set_nonblocking_state(fd, 1);
    if (nonblocking_rc != 0) {
        return aic_rt_tls_map_net_error(aic_rt_net_map_errno(nonblocking_rc));
    }

    char* ca_cert = NULL;
    char* client_cert = NULL;
    char* client_key = NULL;
    char* server_name = NULL;

    int64_t copy_ca = aic_rt_tls_copy_optional_string(ca_cert_ptr, ca_cert_len, has_ca_cert, &ca_cert);
    if (copy_ca != 0) {
        return copy_ca;
    }
    int64_t copy_client_cert = aic_rt_tls_copy_optional_string(
        client_cert_ptr,
        client_cert_len,
        has_client_cert,
        &client_cert
    );
    if (copy_client_cert != 0) {
        free(ca_cert);
        return copy_client_cert;
    }
    int64_t copy_client_key = aic_rt_tls_copy_optional_string(
        client_key_ptr,
        client_key_len,
        has_client_key,
        &client_key
    );
    if (copy_client_key != 0) {
        free(ca_cert);
        free(client_cert);
        return copy_client_key;
    }
    int64_t copy_server_name = aic_rt_tls_copy_optional_string(
        server_name_ptr,
        server_name_len,
        has_server_name,
        &server_name
    );
    if (copy_server_name != 0) {
        free(ca_cert);
        free(client_cert);
        free(client_key);
        return copy_server_name;
    }

    int64_t result = 5;
#if AIC_RT_TLS_OPENSSL
    AIC_RT_TLS_NO_SIGPIPE();
    if (!aic_rt_tls_ensure_initialized()) {
        result = 7;
        goto cleanup;
    }
    SSL_CTX* ctx = SSL_CTX_new(TLS_client_method());
    if (ctx == NULL) {
        result = 7;
        goto cleanup;
    }
    aic_rt_tls_erase_plaintext(ctx);
#ifdef TLS1_2_VERSION
    SSL_CTX_set_min_proto_version(ctx, TLS1_2_VERSION);
#endif
    if (verify_server != 0) {
        SSL_CTX_set_verify(ctx, SSL_VERIFY_PEER, NULL);
        if (has_ca_cert != 0) {
            if (ca_cert == NULL || ca_cert[0] == '\0') {
                SSL_CTX_free(ctx);
                result = 5;
                goto cleanup;
            }
            if (!aic_rt_tls_trust(ctx, ca_cert)) {
                SSL_CTX_free(ctx);
                result = 2;
                goto cleanup;
            }
        } else if (SSL_CTX_set_default_verify_paths(ctx) != 1) {
            SSL_CTX_free(ctx);
            result = 2;
            goto cleanup;
        }
    } else {
        SSL_CTX_set_verify(ctx, SSL_VERIFY_NONE, NULL);
        if (!atomic_exchange(&aic_rt_tls_warned_insecure, 1)) {
            fprintf(
                stderr,
                "[aic][tls-policy][unsafe] AIC_TLS_POLICY_UNSAFE verify_server=false disables certificate and hostname validation\n"
            );
        }
    }

    if (has_client_cert != 0) {
        if (client_cert == NULL || client_cert[0] == '\0' ||
            client_key == NULL || client_key[0] == '\0') {
            SSL_CTX_free(ctx);
            result = 5;
            goto cleanup;
        }
        if (!aic_rt_tls_use_certificates(ctx, client_cert)) {
            SSL_CTX_free(ctx);
            result = 5;
            goto cleanup;
        }
        if (!aic_rt_tls_use_key(ctx, client_key)) {
            SSL_CTX_free(ctx);
            result = 5;
            goto cleanup;
        }
        if (SSL_CTX_check_private_key(ctx) != 1) {
            SSL_CTX_free(ctx);
            result = 5;
            goto cleanup;
        }
    }

    SSL* ssl = SSL_new(ctx);
    if (ssl == NULL) {
        SSL_CTX_free(ctx);
        result = 7;
        goto cleanup;
    }
    if (SSL_set_fd(ssl, fd) != 1) {
        SSL_free(ssl);
        SSL_CTX_free(ctx);
        result = 5;
        goto cleanup;
    }
    if (has_server_name != 0) {
        if (server_name == NULL || server_name[0] == '\0') {
            SSL_free(ssl);
            SSL_CTX_free(ctx);
            result = 5;
            goto cleanup;
        }
        if (!aic_rt_tls_set_server_name(ssl, server_name, verify_server)) {
            SSL_free(ssl);
            SSL_CTX_free(ctx);
            result = 5;
            goto cleanup;
        }
    }

    result = aic_rt_tls_handshake(ssl, net_slot, 0, verify_server, deadline_ms);
    if (result != 0) {
        SSL_free(ssl);
        SSL_CTX_free(ctx);
        goto cleanup;
    }

    result = aic_rt_tls_adopt(ssl, ctx, net_slot, out_tls_handle);
    if (result != 0) {
        SSL_shutdown(ssl);
        SSL_free(ssl);
        SSL_CTX_free(ctx);
        goto cleanup;
    }
#else
    result = 5;
#endif

cleanup:
    free(ca_cert);
    free(client_cert);
    free(client_key);
    free(server_name);
    return result;
}

#if AIC_RT_TLS_OPENSSL
#define AIC_RT_TLS_NO_CLIENT_CHECK 0
#define AIC_RT_TLS_REQUIRED_CLIENT_CHECK 1
#define AIC_RT_TLS_OPTIONAL_CLIENT_CHECK 2

/* The context of a server with its own certificate and key. `ca_cert` has the issuers of the
 * certificates of clients. Returns 0 or the code of a TlsError. */
static int64_t aic_rt_tls_server_context(
    const char* cert,
    const char* key,
    const char* ca_cert,
    int64_t client_check,
    SSL_CTX** out_ctx
) {
    if (cert == NULL || cert[0] == '\0' || key == NULL || key[0] == '\0') {
        return 5;
    }
    if (client_check != AIC_RT_TLS_NO_CLIENT_CHECK && (ca_cert == NULL || ca_cert[0] == '\0')) {
        return 5;
    }
    if (!aic_rt_tls_ensure_initialized()) {
        return 7;
    }
    SSL_CTX* ctx = SSL_CTX_new(TLS_server_method());
    if (ctx == NULL) {
        return 7;
    }
    aic_rt_tls_erase_plaintext(ctx);
#ifdef TLS1_2_VERSION
    SSL_CTX_set_min_proto_version(ctx, TLS1_2_VERSION);
#endif
    int64_t result = 0;
    if (!aic_rt_tls_use_certificates(ctx, cert) || !aic_rt_tls_use_key(ctx, key) ||
        SSL_CTX_check_private_key(ctx) != 1) {
        result = 5;
    } else if (client_check == AIC_RT_TLS_NO_CLIENT_CHECK) {
        SSL_CTX_set_verify(ctx, SSL_VERIFY_NONE, NULL);
    } else if (!aic_rt_tls_trust(ctx, ca_cert)) {
        result = 2;
    } else {
        /* Without the second flag, a client that has no certificate comes in too. A wrong
         * certificate ends the handshake with both. */
        int required = client_check == AIC_RT_TLS_REQUIRED_CLIENT_CHECK;
        SSL_CTX_set_verify(
            ctx, SSL_VERIFY_PEER | (required ? SSL_VERIFY_FAIL_IF_NO_PEER_CERT : 0), NULL);
    }
    if (result != 0) {
        SSL_CTX_free(ctx);
        return result;
    }
    *out_ctx = ctx;
    return 0;
}

/* Makes the handshake as a server on the entered socket. Takes `ctx` over. After a failure, the
 * caller closes the socket. */
static int64_t aic_rt_tls_accept_with(
    SSL_CTX* ctx,
    AicNetSlot* net_slot,
    int64_t client_check,
    int64_t deadline_ms,
    int64_t* out_tls_handle
) {
    int64_t result = 7;
    SSL* ssl = SSL_new(ctx);
    if (ssl != NULL) {
        result = SSL_set_fd(ssl, net_slot->fd) == 1
            ? aic_rt_tls_handshake(ssl, net_slot, 1, client_check, deadline_ms)
            : 5;
        if (result == 0) {
            result = aic_rt_tls_adopt(ssl, ctx, net_slot, out_tls_handle);
            if (result == 0) {
                return 0;
            }
            SSL_shutdown(ssl);
        }
        SSL_free(ssl);
    }
    SSL_CTX_free(ctx);
    return result;
}
#endif

/* The entered socket of a new connection waits by itself in the handshake. Returns 0 or the
 * code of a TlsError. */
static int64_t aic_rt_tls_accept_ready(AicNetSlot* net_slot, int64_t tcp_handle) {
    if (net_slot == NULL || net_slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return aic_rt_tls_map_net_error(aic_rt_net_handle_error(net_slot, tcp_handle));
    }
    int nonblocking_rc = aic_rt_net_set_nonblocking_state(net_slot->fd, 1);
    return nonblocking_rc == 0 ? 0 : aic_rt_tls_map_net_error(aic_rt_net_map_errno(nonblocking_rc));
}

static int64_t aic_rt_tls_accept_core(
    int64_t tcp_handle,
    int64_t verify_server,
    const char* ca_cert_ptr,
    int64_t ca_cert_len,
    int64_t ca_cert_cap,
    int64_t has_ca_cert,
    const char* client_cert_ptr,
    int64_t client_cert_len,
    int64_t client_cert_cap,
    int64_t has_client_cert,
    const char* client_key_ptr,
    int64_t client_key_len,
    int64_t client_key_cap,
    int64_t has_client_key,
    int64_t deadline_ms,
    int64_t* out_tls_handle
) {
    (void)deadline_ms;
    (void)ca_cert_cap;
    (void)client_cert_cap;
    (void)client_key_cap;
    if (out_tls_handle != NULL) {
        *out_tls_handle = 0;
    }
    if (!(verify_server == 0 || verify_server == 1)) {
        return 5;
    }
    if (!(has_ca_cert == 0 || has_ca_cert == 1) ||
        !(has_client_cert == 0 || has_client_cert == 1) ||
        !(has_client_key == 0 || has_client_key == 1)) {
        return 5;
    }
    if (has_client_cert == 0 || has_client_key == 0) {
        return 5;
    }

    AIC_RT_USE_SOCKET(net_slot, tcp_handle);
    int64_t ready = aic_rt_tls_accept_ready(net_slot, tcp_handle);
    if (ready != 0) {
        return ready;
    }

    char* ca_cert = NULL;
    char* client_cert = NULL;
    char* client_key = NULL;
    int64_t result =
        aic_rt_tls_copy_optional_string(ca_cert_ptr, ca_cert_len, has_ca_cert, &ca_cert);
    if (result == 0) {
        result = aic_rt_tls_copy_optional_string(
            client_cert_ptr, client_cert_len, has_client_cert, &client_cert);
    }
    if (result == 0) {
        result = aic_rt_tls_copy_optional_string(
            client_key_ptr, client_key_len, has_client_key, &client_key);
    }
#if AIC_RT_TLS_OPENSSL
    AIC_RT_TLS_NO_SIGPIPE();
    SSL_CTX* ctx = NULL;
    if (result == 0) {
        result = aic_rt_tls_server_context(client_cert, client_key, ca_cert, verify_server, &ctx);
    }
    if (result == 0) {
        result = aic_rt_tls_accept_with(ctx, net_slot, verify_server, deadline_ms, out_tls_handle);
    }
#else
    result = 5;
#endif
    free(ca_cert);
    free(client_cert);
    free(client_key);
    return result;
}

/* Leaves a server. The last thread that leaves a closed one releases it. */
static void aic_rt_tls_server_leave(AicTlsServerSlot* slot) {
    if (slot == NULL || !aic_rt_slot_leave(slot)) {
        return;
    }
#if AIC_RT_TLS_OPENSSL
    SSL_CTX_free(slot->ctx);
    slot->ctx = NULL;
#endif
    aic_rt_slot_put(&aic_rt_tls_servers, slot);
}

static void aic_rt_tls_server_exit(AicTlsServerSlot** slot) {
    aic_rt_tls_server_leave(*slot);
    *slot = NULL;
}

int64_t aic_rt_tls_server_close(int64_t handle) {
    AicTlsServerSlot* slot = (AicTlsServerSlot*)aic_rt_slot_close(&aic_rt_tls_servers, handle);
    if (slot == NULL) {
        return aic_rt_slot_was_used(&aic_rt_tls_servers, handle) ? 6 : 5;
    }
    aic_rt_tls_server_leave(slot);
    return 0;
}

#if AIC_RT_TLS_OPENSSL
/* A ticket holds the certificate of its client, and OpenSSL would trust it as long as the ticket
 * is valid. So this checks the certificate again. When it is wrong by now, the client makes a
 * full handshake, which checks all that it sends. */
static SSL_TICKET_RETURN aic_rt_tls_ticket_opened(
    SSL* ssl,
    SSL_SESSION* session,
    const unsigned char* key_name,
    size_t key_name_len,
    SSL_TICKET_STATUS status,
    void* arg
) {
    (void)key_name;
    (void)key_name_len;
    (void)arg;
    if (session == NULL || (status != SSL_TICKET_SUCCESS && status != SSL_TICKET_SUCCESS_RENEW)) {
        return SSL_TICKET_RETURN_IGNORE_RENEW;
    }
    X509* peer = SSL_SESSION_get0_peer(session);
    if (peer != NULL) {
        X509_STORE_CTX* check = X509_STORE_CTX_new();
        X509_STORE* trusted = SSL_CTX_get_cert_store(SSL_get_SSL_CTX(ssl));
        int is_good = check != NULL && X509_STORE_CTX_init(check, trusted, peer, NULL) == 1 &&
            X509_STORE_CTX_set_default(check, "ssl_client") == 1 && X509_verify_cert(check) == 1;
        X509_STORE_CTX_free(check);
        ERR_clear_error();
        if (!is_good) {
            return SSL_TICKET_RETURN_IGNORE_RENEW;
        }
    }
    return status == SSL_TICKET_SUCCESS ? SSL_TICKET_RETURN_USE : SSL_TICKET_RETURN_USE_RENEW;
}

/* The sessions of clients. The keys of the tickets belong to `ctx`, so no other server takes
 * them. The server keeps nothing itself. */
static void aic_rt_tls_server_sessions(SSL_CTX* ctx, int64_t session_seconds) {
    static const unsigned char name[] = "aicore";
    SSL_CTX_set_session_id_context(ctx, name, sizeof(name) - 1);
    SSL_CTX_set_session_cache_mode(ctx, SSL_SESS_CACHE_OFF);
    if (session_seconds == 0) {
        SSL_CTX_set_options(ctx, SSL_OP_NO_TICKET);
        SSL_CTX_set_num_tickets(ctx, 0);
        return;
    }
    SSL_CTX_set_timeout(ctx, (long)session_seconds);
    SSL_CTX_set_session_ticket_cb(ctx, NULL, aic_rt_tls_ticket_opened, NULL);
}
#endif

/* RFC 8446 forbids a ticket that is valid for more than seven days. */
#define AIC_RT_TLS_SESSION_SECONDS_MAX 604800

int64_t aic_rt_tls_server_new(
    const char* cert_ptr,
    int64_t cert_len,
    int64_t cert_cap,
    const char* key_ptr,
    int64_t key_len,
    int64_t key_cap,
    int64_t client_check,
    const char* ca_cert_ptr,
    int64_t ca_cert_len,
    int64_t ca_cert_cap,
    int64_t session_seconds,
    int64_t* out_handle
) {
    (void)cert_cap;
    (void)key_cap;
    (void)ca_cert_cap;
    *out_handle = 0;
    if (client_check < 0 || client_check > 2 || session_seconds < 0 ||
        session_seconds > AIC_RT_TLS_SESSION_SECONDS_MAX) {
        return 5;
    }
#if !AIC_RT_TLS_OPENSSL
    (void)cert_ptr;
    (void)cert_len;
    (void)key_ptr;
    (void)key_len;
    (void)ca_cert_ptr;
    (void)ca_cert_len;
    return 5;
#else
    char* cert = NULL;
    char* key = NULL;
    char* ca_cert = NULL;
    SSL_CTX* ctx = NULL;
    int64_t result = aic_rt_tls_copy_optional_string(cert_ptr, cert_len, 1, &cert);
    if (result == 0) {
        result = aic_rt_tls_copy_optional_string(key_ptr, key_len, 1, &key);
    }
    if (result == 0) {
        result = aic_rt_tls_copy_optional_string(ca_cert_ptr, ca_cert_len, 1, &ca_cert);
    }
    if (result == 0) {
        result = aic_rt_tls_server_context(cert, key, ca_cert, client_check, &ctx);
    }
    free(cert);
    free(key);
    free(ca_cert);
    if (result != 0) {
        return result;
    }
    aic_rt_tls_server_sessions(ctx, session_seconds);
    aic_rt_tls_limits_ensure();
    AicTlsServerSlot* slot =
        (AicTlsServerSlot*)aic_rt_slot_take(&aic_rt_tls_servers, aic_rt_tls_table_limit);
    if (slot == NULL) {
        SSL_CTX_free(ctx);
        return 7;
    }
    slot->ctx = ctx;
    slot->client_check = client_check;
    *out_handle = aic_rt_slot_open(slot);
    return 0;
#endif
}

/* Makes the handshake as a server on a connection that aic_rt_net_tcp_accept returned. Several
 * threads can use one server. The new stream takes the connection over, and an error closes it. */
int64_t aic_rt_tls_server_accept(
    int64_t handle,
    int64_t tcp_handle,
    int64_t timeout_ms,
    int64_t* out_tls_handle
) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_server_accept", 2);
    *out_tls_handle = 0;
    int64_t result = 5;
    AicTlsServerSlot* slot AIC_RT_ON_EXIT(aic_rt_tls_server_exit) =
        (AicTlsServerSlot*)aic_rt_slot_enter(&aic_rt_tls_servers, handle);
    if (slot == NULL) {
        result = aic_rt_slot_was_used(&aic_rt_tls_servers, handle) ? 6 : 5;
    } else if (timeout_ms >= 0) {
        AIC_RT_USE_SOCKET(net_slot, tcp_handle);
        result = aic_rt_tls_accept_ready(net_slot, tcp_handle);
#if AIC_RT_TLS_OPENSSL
        AIC_RT_TLS_NO_SIGPIPE();
        if (result == 0) {
            result = SSL_CTX_up_ref(slot->ctx) == 1
                ? aic_rt_tls_accept_with(slot->ctx, net_slot, slot->client_check,
                      aic_rt_net_deadline(timeout_ms), out_tls_handle)
                : 7;
        }
#endif
    }
    if (result != 0) {
        (void)aic_rt_net_tcp_close(tcp_handle);
    }
    return result;
}

int64_t aic_rt_tls_session_reused(int64_t tls_handle, int64_t* out_reused) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_session_reused", 2);
    *out_reused = 0;
    AIC_RT_USE_TLS(slot, tls_handle);
    if (slot == NULL) {
        return aic_rt_tls_handle_error(tls_handle);
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    if (pthread_mutex_lock(&slot->mutex) != 0) {
        return 7;
    }
    *out_reused = SSL_session_reused(slot->ssl) == 1;
    pthread_mutex_unlock(&slot->mutex);
    return 0;
#endif
}

/* Makes the handshake as a client. `timeout_ms` is its limit, and INT64_MAX is none. The new
 * stream takes the connection over, and an error closes it. */
int64_t aic_rt_tls_connect_timeout(
    int64_t tcp_handle,
    int64_t verify_server,
    const char* ca_cert_ptr,
    int64_t ca_cert_len,
    int64_t ca_cert_cap,
    int64_t has_ca_cert,
    const char* client_cert_ptr,
    int64_t client_cert_len,
    int64_t client_cert_cap,
    int64_t has_client_cert,
    const char* client_key_ptr,
    int64_t client_key_len,
    int64_t client_key_cap,
    int64_t has_client_key,
    const char* server_name_ptr,
    int64_t server_name_len,
    int64_t server_name_cap,
    int64_t has_server_name,
    int64_t timeout_ms,
    int64_t* out_tls_handle
) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_connect", 2);
    if (timeout_ms < 0) {
        (void)aic_rt_net_tcp_close(tcp_handle);
        return 5;
    }
    int64_t tls_rc = aic_rt_tls_connect_core(
        tcp_handle,
        verify_server,
        ca_cert_ptr,
        ca_cert_len,
        ca_cert_cap,
        has_ca_cert,
        client_cert_ptr,
        client_cert_len,
        client_cert_cap,
        has_client_cert,
        client_key_ptr,
        client_key_len,
        client_key_cap,
        has_client_key,
        server_name_ptr,
        server_name_len,
        server_name_cap,
        has_server_name,
        timeout_ms == INT64_MAX ? INT64_MAX : aic_rt_net_deadline(timeout_ms),
        out_tls_handle
    );
    if (tls_rc != 0) {
        (void)aic_rt_net_tcp_close(tcp_handle);
    }
    return tls_rc;
}

int64_t aic_rt_tls_connect(
    int64_t tcp_handle,
    int64_t verify_server,
    const char* ca_cert_ptr,
    int64_t ca_cert_len,
    int64_t ca_cert_cap,
    int64_t has_ca_cert,
    const char* client_cert_ptr,
    int64_t client_cert_len,
    int64_t client_cert_cap,
    int64_t has_client_cert,
    const char* client_key_ptr,
    int64_t client_key_len,
    int64_t client_key_cap,
    int64_t has_client_key,
    const char* server_name_ptr,
    int64_t server_name_len,
    int64_t server_name_cap,
    int64_t has_server_name,
    int64_t* out_tls_handle
) {
    return aic_rt_tls_connect_timeout(
        tcp_handle,
        verify_server,
        ca_cert_ptr,
        ca_cert_len,
        ca_cert_cap,
        has_ca_cert,
        client_cert_ptr,
        client_cert_len,
        client_cert_cap,
        has_client_cert,
        client_key_ptr,
        client_key_len,
        client_key_cap,
        has_client_key,
        server_name_ptr,
        server_name_len,
        server_name_cap,
        has_server_name,
        INT64_MAX,
        out_tls_handle
    );
}

/* Connects to `addr` and makes the handshake. A certificate that the client checks has to be
 * good for the host of `addr`, when the caller gives no other name. */
int64_t aic_rt_tls_connect_addr(
    const char* addr_ptr,
    int64_t addr_len,
    int64_t addr_cap,
    int64_t verify_server,
    const char* ca_cert_ptr,
    int64_t ca_cert_len,
    int64_t ca_cert_cap,
    int64_t has_ca_cert,
    const char* client_cert_ptr,
    int64_t client_cert_len,
    int64_t client_cert_cap,
    int64_t has_client_cert,
    const char* client_key_ptr,
    int64_t client_key_len,
    int64_t client_key_cap,
    int64_t has_client_key,
    const char* server_name_ptr,
    int64_t server_name_len,
    int64_t server_name_cap,
    int64_t has_server_name,
    int64_t timeout_ms,
    int64_t* out_tls_handle
) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_connect_addr", 2);
#if !AIC_RT_TLS_OPENSSL
    /* No connection can become a TLS stream, so the network does not matter. */
    return 5;
#endif
    int64_t deadline_ms = aic_rt_net_deadline(timeout_ms);
    int64_t tcp_handle = 0;
    int64_t connect_rc = aic_rt_net_tcp_connect(addr_ptr, addr_len, addr_cap, timeout_ms, &tcp_handle);
    if (connect_rc != 0) {
        return aic_rt_tls_map_net_error(connect_rc);
    }
    char* host = NULL;
    if (verify_server == 1 && has_server_name == 0) {
        char* port = NULL;
        char* addr = aic_rt_fs_copy_name(addr_ptr, addr_len);
        (void)aic_rt_net_split_host_port(addr, &host, &port);
        free(addr);
        free(port);
        if (host != NULL) {
            server_name_ptr = host;
            server_name_len = (int64_t)strlen(host);
            server_name_cap = server_name_len;
            has_server_name = 1;
        }
    }
    int64_t tls_rc = aic_rt_tls_connect_core(
        tcp_handle,
        verify_server,
        ca_cert_ptr,
        ca_cert_len,
        ca_cert_cap,
        has_ca_cert,
        client_cert_ptr,
        client_cert_len,
        client_cert_cap,
        has_client_cert,
        client_key_ptr,
        client_key_len,
        client_key_cap,
        has_client_key,
        server_name_ptr,
        server_name_len,
        server_name_cap,
        has_server_name,
        deadline_ms,
        out_tls_handle
    );
    free(host);
    if (tls_rc != 0) {
        (void)aic_rt_net_tcp_close(tcp_handle);
    }
    return tls_rc;
}

/* Makes the handshake as a server on a connection that aic_rt_net_tcp_accept returned. The new
 * stream takes the connection over, and an error closes it. */
int64_t aic_rt_tls_accept_stream(
    int64_t tcp_handle,
    int64_t verify_server,
    const char* ca_cert_ptr,
    int64_t ca_cert_len,
    int64_t ca_cert_cap,
    int64_t has_ca_cert,
    const char* client_cert_ptr,
    int64_t client_cert_len,
    int64_t client_cert_cap,
    int64_t has_client_cert,
    const char* client_key_ptr,
    int64_t client_key_len,
    int64_t client_key_cap,
    int64_t has_client_key,
    int64_t timeout_ms,
    int64_t* out_tls_handle
) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_accept", 2);
    if (timeout_ms < 0) {
        (void)aic_rt_net_tcp_close(tcp_handle);
        return 5;
    }
    int64_t tls_rc = aic_rt_tls_accept_core(
        tcp_handle,
        verify_server,
        ca_cert_ptr,
        ca_cert_len,
        ca_cert_cap,
        has_ca_cert,
        client_cert_ptr,
        client_cert_len,
        client_cert_cap,
        has_client_cert,
        client_key_ptr,
        client_key_len,
        client_key_cap,
        has_client_key,
        aic_rt_net_deadline(timeout_ms),
        out_tls_handle
    );
    if (tls_rc != 0) {
        (void)aic_rt_net_tcp_close(tcp_handle);
    }
    return tls_rc;
}

int64_t aic_rt_tls_accept(
    int64_t listener_handle,
    int64_t verify_server,
    const char* ca_cert_ptr,
    int64_t ca_cert_len,
    int64_t ca_cert_cap,
    int64_t has_ca_cert,
    const char* client_cert_ptr,
    int64_t client_cert_len,
    int64_t client_cert_cap,
    int64_t has_client_cert,
    const char* client_key_ptr,
    int64_t client_key_len,
    int64_t client_key_cap,
    int64_t has_client_key,
    int64_t timeout_ms,
    int64_t* out_tls_handle
) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_accept", 2);
#if !AIC_RT_TLS_OPENSSL
    /* No connection can become a TLS stream, so the network does not matter. */
    return 5;
#endif
    int64_t tcp_handle = 0;
    int64_t accept_rc = aic_rt_net_tcp_accept(listener_handle, timeout_ms, &tcp_handle);
    if (accept_rc != 0) {
        return aic_rt_tls_map_net_error(accept_rc);
    }
    /* The client gets the whole time again. So one that comes at the end of the wait is
     * not turned away. */
    return aic_rt_tls_accept_stream(
        tcp_handle,
        verify_server,
        ca_cert_ptr,
        ca_cert_len,
        ca_cert_cap,
        has_ca_cert,
        client_cert_ptr,
        client_cert_len,
        client_cert_cap,
        has_client_cert,
        client_key_ptr,
        client_key_len,
        client_key_cap,
        has_client_key,
        timeout_ms,
        out_tls_handle
    );
}

int64_t aic_rt_tls_send(
    int64_t tls_handle,
    const char* payload_ptr,
    int64_t payload_len,
    int64_t payload_cap,
    int64_t* out_sent
) {
    (void)payload_cap;
    AIC_RT_SANDBOX_BLOCK_NET("tls_send", 2);
    if (out_sent != NULL) {
        *out_sent = 0;
    }
    if (payload_len < 0 || (payload_len > 0 && payload_ptr == NULL)) {
        return 5;
    }
    int64_t sent = 0;
    int64_t err = aic_rt_tls_send_all(tls_handle, payload_ptr, payload_len, -1, &sent);
    if (err == 0 && out_sent != NULL) {
        *out_sent = sent;
    }
    return err;
}

int64_t aic_rt_tls_send_timeout(
    int64_t tls_handle,
    const char* payload_ptr,
    int64_t payload_len,
    int64_t payload_cap,
    int64_t timeout_ms,
    int64_t* out_sent
) {
    (void)payload_cap;
    AIC_RT_SANDBOX_BLOCK_NET("tls_send_timeout", 2);
    if (out_sent != NULL) {
        *out_sent = 0;
    }
    if (payload_len < 0 || timeout_ms < 0 || (payload_len > 0 && payload_ptr == NULL)) {
        return 5;
    }
    int64_t sent = 0;
    int64_t err =
        aic_rt_tls_send_all(tls_handle, payload_ptr, payload_len, timeout_ms, &sent);
    if (out_sent != NULL) {
        *out_sent = sent;
    }
    return err;
}

int64_t aic_rt_tls_recv(
    int64_t tls_handle,
    int64_t max_bytes,
    int64_t timeout_ms,
    char** out_ptr,
    int64_t* out_len
) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("tls_recv", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (max_bytes < 0 || timeout_ms < 0) {
        return 5;
    }
    char* text = NULL;
    int64_t text_len = 0;
    int64_t pos = 0;
    int64_t err =
        aic_rt_tls_recv_some(tls_handle, max_bytes, timeout_ms, &text, &text_len, &pos);
    if (out_ptr != NULL) {
        *out_ptr = text;
    } else {
        free(text);
    }
    if (out_len != NULL) {
        *out_len = text_len;
    }
    return err;
}

/* Reads `count` bytes, all or nothing. See aic_rt_kept_take_exact. */
int64_t aic_rt_tls_recv_exact(
    int64_t tls_handle,
    int64_t count,
    int64_t timeout_ms,
    char** out_ptr,
    int64_t* out_len
) {
    AIC_RT_CLEAR_OUT(out_ptr);
    *out_len = 0;
    AIC_RT_SANDBOX_BLOCK_NET("tls_recv", 2);
    if (count < 0 || timeout_ms < 0) {
        return 5;
    }
    AIC_RT_USE_TLS(slot, tls_handle);
    if (slot == NULL) {
        return aic_rt_tls_handle_error(tls_handle);
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    int64_t deadline_ms = aic_rt_net_deadline(timeout_ms);
    AicExactLate late = {0, 0};
    for (;;) {
        char bytes[AIC_RT_EXACT_READ_MAX];
        int rc = 0;
        int want_read = 1;
        int64_t err = 0;
        pthread_mutex_lock(&slot->mutex);
        uint64_t missing = aic_rt_kept_take_exact(&slot->kept, (uint64_t)count, out_ptr, out_len);
        if (missing > 0) {
            int64_t pos = slot->kept.next_pos;
            int cap = missing < sizeof(bytes) ? (int)missing : (int)sizeof(bytes);
            rc = aic_rt_tls_io_locked(slot, bytes, cap, 0, &want_read, &err);
            if (rc > 0) {
                aic_rt_kept_put(&slot->kept, pos, bytes, (size_t)rc);
                aic_rt_erase(bytes, (size_t)rc);
                aic_rt_net_tell(&slot->news);
            }
        }
        unsigned seen = atomic_load(&slot->news.changes);
        int is_late = rc > 0 && aic_rt_net_time_left(deadline_ms) == 0 &&
                      aic_rt_exact_is_late(
                          &late,
                          rc,
                          aic_rt_net_available(slot->fd) + SSL_pending(slot->ssl)
                      );
        pthread_mutex_unlock(&slot->mutex);
        if (missing == 0) {
            return 0;
        }
        if (rc > 0) {
            aic_rt_async_look(&slot->async);
            if (aic_rt_slot_is_closing(slot)) {
                return 6;
            }
            /* The last of the missing bytes can have come with this read. */
            if (is_late && (uint64_t)rc < missing) {
                return 8;
            }
            continue;
        }
        if (err == 0) {
            err = aic_rt_tls_wait_ready(slot, seen, want_read, deadline_ms);
        }
        if (err != 0) {
            return err;
        }
    }
#endif
}

/* The same for a secret, see aic_rt_net_tcp_recv_secret. */
int64_t aic_rt_tls_recv_secret(
    int64_t tls_handle,
    int64_t count,
    int64_t timeout_ms,
    int64_t* out_handle
) {
    *out_handle = 0;
    char* bytes = NULL;
    int64_t len = 0;
    int64_t err = aic_rt_tls_recv_exact(tls_handle, count, timeout_ms, &bytes, &len);
    if (err == 0) {
        *out_handle = aic_rt_secret_keep(bytes, (size_t)len);
    }
    return err;
}

int64_t aic_rt_tls_close(int64_t tls_handle) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_close", 2);
    AicTlsSlot* slot = (AicTlsSlot*)aic_rt_slot_close(&aic_rt_tls_streams, tls_handle);
    if (slot == NULL) {
        return aic_rt_tls_handle_error(tls_handle);
    }
    int is_shared = aic_rt_slot_is_shared(slot);
    aic_rt_async_close(&slot->async);
    if (!is_shared) {
        /* No other thread waits, so the last message to the peer may block. */
        (void)aic_rt_net_set_nonblocking_state(slot->fd, 0);
    }
#if AIC_RT_TLS_OPENSSL
    if (pthread_mutex_lock(&slot->mutex) == 0) {
        AIC_RT_TLS_NO_SIGPIPE();
        (void)SSL_shutdown(slot->ssl);
        pthread_cond_broadcast(&slot->write_turn);
        pthread_mutex_unlock(&slot->mutex);
    }
#endif
    if (is_shared) {
        aic_rt_net_wake_users(slot->fd, 1, &slot->news);
    }
    return aic_rt_tls_map_net_error(aic_rt_tls_stream_leave(slot));
}

static int64_t aic_rt_tls_push_string_item_slice(
    AicString** items,
    size_t* len,
    size_t* cap,
    const char* text,
    size_t text_len
) {
    if (items == NULL || len == NULL || cap == NULL) {
        return 7;
    }
    if (text_len > (size_t)INT64_MAX) {
        return 7;
    }
    if (*len >= *cap) {
        size_t next_cap = *cap == 0 ? 8 : *cap;
        while (next_cap <= *len) {
            if (next_cap > SIZE_MAX / 2) {
                return 7;
            }
            next_cap *= 2;
        }
        if (next_cap > SIZE_MAX / sizeof(AicString)) {
            return 7;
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

    const char* source = text == NULL ? "" : text;
    char* copy = aic_rt_fs_copy_slice(source, (int64_t)text_len);
    (*items)[*len].ptr = copy;
    (*items)[*len].len = (int64_t)text_len;
    (*items)[*len].cap = (int64_t)text_len;
    *len += 1;
    return 0;
}

#if AIC_RT_TLS_OPENSSL
/* The caller releases the certificate. */
static X509* aic_rt_tls_peer_certificate(AicTlsSlot* slot) {
    if (pthread_mutex_lock(&slot->mutex) != 0) {
        return NULL;
    }
    X509* cert = SSL_get_peer_certificate(slot->ssl);
    pthread_mutex_unlock(&slot->mutex);
    return cert;
}

static int64_t aic_rt_tls_peer_name_copy(X509_NAME* name, char** out_ptr, int64_t* out_len) {
    if (name == NULL) {
        return 7;
    }
    char* raw = X509_NAME_oneline(name, NULL, 0);
    if (raw == NULL) {
        return 7;
    }
    int64_t raw_len = (int64_t)strlen(raw);
    char* out = aic_rt_copy_bytes(raw, (size_t)raw_len);
    OPENSSL_free(raw);
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        *out_len = raw_len;
    }
    return 0;
}

/* The last common name of a subject. The text of the whole subject is not good enough for
 * this: any part of it can contain `/CN=`. */
static int64_t aic_rt_tls_peer_cn_copy(const X509_NAME* name, char** out_ptr, int64_t* out_len) {
    int last = -1;
    int next = -1;
    while ((next = X509_NAME_get_index_by_NID(name, NID_commonName, last)) >= 0) {
        last = next;
    }
    if (last < 0) {
        return 5;
    }
    unsigned char* text = NULL;
    int len = ASN1_STRING_to_UTF8(
        &text, X509_NAME_ENTRY_get_data(X509_NAME_get_entry(name, last)));
    if (len < 0) {
        return 5;
    }
    if (len == 0 || memchr(text, 0, (size_t)len) != NULL) {
        OPENSSL_free(text);
        return 5;
    }
    aic_rt_write_text_out(out_ptr, out_len, aic_rt_copy_bytes((char*)text, (size_t)len), (size_t)len);
    OPENSSL_free(text);
    return 0;
}
#endif

int64_t aic_rt_tls_peer_subject(int64_t tls_handle, char** out_ptr, int64_t* out_len) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("tls_peer_subject", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    AIC_RT_USE_TLS(slot, tls_handle);
    if (slot == NULL) {
        return aic_rt_tls_handle_error(tls_handle);
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    X509* cert = aic_rt_tls_peer_certificate(slot);
    if (cert == NULL) {
        return 6;
    }
    int64_t rc = aic_rt_tls_peer_name_copy(X509_get_subject_name(cert), out_ptr, out_len);
    X509_free(cert);
    return rc;
#endif
}

int64_t aic_rt_tls_peer_cn(int64_t tls_handle, char** out_ptr, int64_t* out_len) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("tls_peer_cn", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    AIC_RT_USE_TLS(slot, tls_handle);
    if (slot == NULL) {
        return aic_rt_tls_handle_error(tls_handle);
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    X509* cert = aic_rt_tls_peer_certificate(slot);
    if (cert == NULL) {
        return 6;
    }
    int64_t rc = aic_rt_tls_peer_cn_copy(X509_get_subject_name(cert), out_ptr, out_len);
    X509_free(cert);
    return rc;
#endif
}

int64_t aic_rt_tls_peer_issuer(int64_t tls_handle, char** out_ptr, int64_t* out_len) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("tls_peer_issuer", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    AIC_RT_USE_TLS(slot, tls_handle);
    if (slot == NULL) {
        return aic_rt_tls_handle_error(tls_handle);
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    X509* cert = aic_rt_tls_peer_certificate(slot);
    if (cert == NULL) {
        return 6;
    }
    int64_t rc = aic_rt_tls_peer_name_copy(X509_get_issuer_name(cert), out_ptr, out_len);
    X509_free(cert);
    return rc;
#endif
}

int64_t aic_rt_tls_peer_fingerprint_sha256(int64_t tls_handle, char** out_ptr, int64_t* out_len) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("tls_peer_fingerprint_sha256", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    AIC_RT_USE_TLS(slot, tls_handle);
    if (slot == NULL) {
        return aic_rt_tls_handle_error(tls_handle);
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    X509* cert = aic_rt_tls_peer_certificate(slot);
    if (cert == NULL) {
        return 6;
    }

    unsigned char digest[EVP_MAX_MD_SIZE];
    unsigned int digest_len = 0;
    int digest_rc = X509_digest(cert, EVP_sha256(), digest, &digest_len);
    X509_free(cert);
    if (digest_rc != 1 || digest_len == 0) {
        return 7;
    }

    size_t out_n = ((size_t)digest_len * 3) - 1;
    char* out = (char*)malloc(out_n + 1);
    static const char* hex = "0123456789ABCDEF";
    for (unsigned int i = 0; i < digest_len; ++i) {
        size_t offset = (size_t)i * 3;
        unsigned char byte = digest[i];
        out[offset] = hex[(byte >> 4) & 0x0F];
        out[offset + 1] = hex[byte & 0x0F];
        if (i + 1 < digest_len) {
            out[offset + 2] = ':';
        }
    }
    out[out_n] = '\0';
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)out_n;
    }
    return 0;
#endif
}

/* The certificate of the other side in its binary form (DER), or an empty text when the other
 * side showed none. */
int64_t aic_rt_tls_peer_certificate_der(int64_t tls_handle, char** out_ptr, int64_t* out_len) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("tls_peer_certificate", 2);
    *out_len = 0;
    AIC_RT_USE_TLS(slot, tls_handle);
    if (slot == NULL) {
        return aic_rt_tls_handle_error(tls_handle);
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    X509* cert = aic_rt_tls_peer_certificate(slot);
    if (cert == NULL) {
        return 0;
    }
    unsigned char* der = NULL;
    int len = i2d_X509(cert, &der);
    X509_free(cert);
    if (len <= 0) {
        ERR_clear_error();
        return 7;
    }
    aic_rt_write_text_out(out_ptr, out_len, aic_rt_copy_bytes((char*)der, (size_t)len), (size_t)len);
    OPENSSL_free(der);
    return 0;
#endif
}

#if AIC_RT_TLS_OPENSSL
/* Adds three texts for each part of `name`: `+` when it belongs to the part before it, the type
 * and the value. */
static int64_t aic_rt_tls_push_name_parts(
    const X509_NAME* name, AicString** items, size_t* len, size_t* cap
) {
    int last_set = -1;
    for (int i = 0; i < X509_NAME_entry_count(name); ++i) {
        const X509_NAME_ENTRY* entry = X509_NAME_get_entry(name, i);
        const ASN1_OBJECT* type = X509_NAME_ENTRY_get_object(entry);
        int nid = OBJ_obj2nid(type);
        char number[128];
        const char* kind = nid == NID_undef ? NULL : OBJ_nid2sn(nid);
        if (kind == NULL) {
            int needed = OBJ_obj2txt(number, sizeof(number), type, 1);
            if (needed <= 0 || needed >= (int)sizeof(number)) {
                return 5;
            }
            kind = number;
        }
        unsigned char* text = NULL;
        int text_len = ASN1_STRING_to_UTF8(&text, X509_NAME_ENTRY_get_data(entry));
        if (text_len < 0) {
            /* The value is no text. */
            ERR_clear_error();
            return 5;
        }
        int set = X509_NAME_ENTRY_set(entry);
        int64_t rc = aic_rt_tls_push_string_item_slice(items, len, cap, "+", set == last_set);
        if (rc == 0) {
            rc = aic_rt_tls_push_string_item_slice(items, len, cap, kind, strlen(kind));
        }
        if (rc == 0) {
            rc = aic_rt_tls_push_string_item_slice(items, len, cap, (char*)text, (size_t)text_len);
        }
        OPENSSL_free(text);
        if (rc != 0) {
            return rc;
        }
        last_set = set;
    }
    return 0;
}
#endif

/* The owner of the certificate of the other side, see aic_rt_tls_push_name_parts. An empty text
 * comes first, so no text at all means that the other side showed no certificate. */
int64_t aic_rt_tls_peer_name(int64_t tls_handle, char** out_ptr, int64_t* out_count) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("tls_peer_name", 2);
    *out_ptr = NULL;
    *out_count = 0;
    AIC_RT_USE_TLS(slot, tls_handle);
    if (slot == NULL) {
        return aic_rt_tls_handle_error(tls_handle);
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    X509* cert = aic_rt_tls_peer_certificate(slot);
    if (cert == NULL) {
        return 0;
    }
    AicString* items = NULL;
    size_t len = 0;
    size_t cap = 0;
    int64_t result = aic_rt_tls_push_string_item_slice(&items, &len, &cap, "", 0);
    if (result == 0) {
        result = aic_rt_tls_push_name_parts(X509_get_subject_name(cert), &items, &len, &cap);
    }
    X509_free(cert);
    if (result != 0) {
        aic_rt_fs_free_string_items(items, len);
        return result;
    }
    *out_ptr = (char*)items;
    *out_count = (int64_t)len;
    return 0;
#endif
}

/* The most that TLS 1.3 gives with SHA-256: 255 blocks. */
#define AIC_RT_TLS_EXPORT_MAX 8160

/* Bytes that both sides of the connection can compute, and nobody else (RFC 5705). */
int64_t aic_rt_tls_export(
    int64_t tls_handle,
    const char* label_ptr,
    int64_t label_len,
    int64_t label_cap,
    const char* context_ptr,
    int64_t context_len,
    int64_t context_cap,
    int64_t has_context,
    int64_t length,
    char** out_ptr,
    int64_t* out_len
) {
    (void)label_cap;
    (void)context_cap;
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("tls_export", 2);
    *out_len = 0;
    /* The label has at most 249 bytes in TLS 1.3, and a TLS 1.2 context has a length of 16 bits. */
    if (label_len <= 0 || label_len > 249 || context_len < 0 || context_len > UINT16_MAX ||
        length <= 0 || length > AIC_RT_TLS_EXPORT_MAX) {
        return 5;
    }
    AIC_RT_USE_TLS(slot, tls_handle);
    if (slot == NULL) {
        return aic_rt_tls_handle_error(tls_handle);
    }
#if !AIC_RT_TLS_OPENSSL
    (void)label_ptr;
    (void)context_ptr;
    (void)has_context;
    return 5;
#else
    char* out = (char*)malloc((size_t)length + 1);
    if (pthread_mutex_lock(&slot->mutex) != 0) {
        free(out);
        return 7;
    }
    /* Without the extended master secret (RFC 7627), an attacker can give two connections of
     * TLS 1.2 the same bytes. */
    int is_safe =
        SSL_version(slot->ssl) != TLS1_2_VERSION || SSL_get_extms_support(slot->ssl) == 1;
    int ok = is_safe &&
        SSL_export_keying_material(slot->ssl, (unsigned char*)out, (size_t)length, label_ptr,
            (size_t)label_len, (const unsigned char*)aic_rt_text_start(context_ptr),
            (size_t)context_len, has_context != 0) == 1;
    ERR_clear_error();
    pthread_mutex_unlock(&slot->mutex);
    if (!ok) {
        free(out);
        return 5;
    }
    out[length] = '\0';
    aic_rt_write_text_out(out_ptr, out_len, out, (size_t)length);
    return 0;
#endif
}

int64_t aic_rt_tls_peer_san_entries(int64_t tls_handle, char** out_ptr, int64_t* out_count) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("tls_peer_san_entries", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_count != NULL) {
        *out_count = 0;
    }
    AIC_RT_USE_TLS(slot, tls_handle);
    if (slot == NULL) {
        return aic_rt_tls_handle_error(tls_handle);
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    X509* cert = aic_rt_tls_peer_certificate(slot);
    if (cert == NULL) {
        return 6;
    }

    GENERAL_NAMES* sans =
        (GENERAL_NAMES*)X509_get_ext_d2i(cert, NID_subject_alt_name, NULL, NULL);
    if (sans == NULL) {
        X509_free(cert);
        return 0;
    }

    AicString* items = NULL;
    size_t len = 0;
    size_t cap = 0;
    int64_t result = 0;

    int san_count = sk_GENERAL_NAME_num(sans);
    for (int i = 0; i < san_count; ++i) {
        GENERAL_NAME* name = sk_GENERAL_NAME_value(sans, i);
        if (name == NULL) {
            continue;
        }

        if (name->type == GEN_DNS) {
            ASN1_IA5STRING* dns = name->d.dNSName;
            if (dns == NULL) {
                continue;
            }
            int dns_len = ASN1_STRING_length((ASN1_STRING*)dns);
            const unsigned char* dns_ptr = ASN1_STRING_get0_data((ASN1_STRING*)dns);
            if (dns_ptr == NULL || dns_len <= 0) {
                continue;
            }
            result = aic_rt_tls_push_string_item_slice(
                &items,
                &len,
                &cap,
                (const char*)dns_ptr,
                (size_t)dns_len
            );
            if (result != 0) {
                break;
            }
            continue;
        }

        if (name->type == GEN_IPADD) {
            ASN1_OCTET_STRING* ip = name->d.iPAddress;
            if (ip == NULL) {
                continue;
            }
            int ip_len = ASN1_STRING_length((ASN1_STRING*)ip);
            const unsigned char* ip_ptr = ASN1_STRING_get0_data((ASN1_STRING*)ip);
            if (ip_ptr == NULL) {
                continue;
            }
            char ip_text[INET6_ADDRSTRLEN];
            const char* converted = NULL;
            if (ip_len == 4) {
                converted = inet_ntop(AF_INET, ip_ptr, ip_text, sizeof(ip_text));
            } else if (ip_len == 16) {
                converted = inet_ntop(AF_INET6, ip_ptr, ip_text, sizeof(ip_text));
            }
            if (converted == NULL) {
                continue;
            }
            result = aic_rt_tls_push_string_item_slice(
                &items,
                &len,
                &cap,
                converted,
                strlen(converted)
            );
            if (result != 0) {
                break;
            }
        }
    }

    GENERAL_NAMES_free(sans);
    X509_free(cert);

    if (result != 0) {
        aic_rt_fs_free_string_items(items, len);
        return result;
    }
    aic_rt_fs_write_string_items(out_ptr, out_count, items, len);
    return 0;
#endif
}

int64_t aic_rt_tls_version(int64_t tls_handle, int64_t* out_version) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_version", 2);
    if (out_version != NULL) {
        *out_version = 0;
    }
    AIC_RT_USE_TLS(slot, tls_handle);
    if (slot == NULL) {
        return aic_rt_tls_handle_error(tls_handle);
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    int version = 0;
    if (pthread_mutex_lock(&slot->mutex) == 0) {
        version = SSL_version(slot->ssl);
        pthread_mutex_unlock(&slot->mutex);
    }
#ifdef TLS1_3_VERSION
    if (version == TLS1_3_VERSION) {
        if (out_version != NULL) {
            *out_version = 13;
        }
        return 0;
    }
#endif
#ifdef TLS1_2_VERSION
    if (version == TLS1_2_VERSION) {
        if (out_version != NULL) {
            *out_version = 12;
        }
        return 0;
    }
#endif
    return 5;
#endif
}
#endif

int64_t aic_rt_net_async_poll_int_once(int64_t op_handle, int64_t* out_value) {
    AIC_RT_SANDBOX_BLOCK_NET("async_poll_int_once", 2);
    if (out_value != NULL) {
        *out_value = 0;
    }
    return aic_rt_async_take(0, op_handle, 0, AIC_RT_ASYNC_NO_WAIT, out_value, NULL, NULL);
}

int64_t aic_rt_net_async_poll_string_once(int64_t op_handle, char** out_ptr, int64_t* out_len) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("async_poll_string_once", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    return aic_rt_async_take(0, op_handle, 1, AIC_RT_ASYNC_NO_WAIT, NULL, out_ptr, out_len);
}

int64_t aic_rt_tls_async_poll_int_once(int64_t op_handle, int64_t* out_value) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_poll_int_once", 2);
    aic_rt_tls_limits_ensure();
    if (out_value != NULL) {
        *out_value = 0;
    }
    return aic_rt_async_take(1, op_handle, 0, AIC_RT_ASYNC_NO_WAIT, out_value, NULL, NULL);
}

int64_t aic_rt_tls_async_poll_string_once(int64_t op_handle, char** out_ptr, int64_t* out_len) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_poll_string_once", 2);
    aic_rt_tls_limits_ensure();
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    return aic_rt_async_take(1, op_handle, 1, AIC_RT_ASYNC_NO_WAIT, NULL, out_ptr, out_len);
}

/* For `await`: waits for an operation of `std.net` or `std.tls` until it is over, or until no
 * value stands for it any more. */
int64_t aic_rt_async_poll_int(int64_t op_handle, int64_t* out_value) {
    AIC_RT_SANDBOX_BLOCK_NET("async_wait_int", 2);
    int is_tls = op_handle > AIC_RT_TLS_OP_MARK;
    return aic_rt_async_take(
        is_tls, op_handle, 0, AIC_RT_ASYNC_NO_LIMIT, out_value, NULL, NULL
    );
}

int64_t aic_rt_async_poll_string(int64_t op_handle, char** out_ptr, int64_t* out_len) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("async_wait_string", 2);
    int is_tls = op_handle > AIC_RT_TLS_OP_MARK;
    return aic_rt_async_take(
        is_tls, op_handle, 1, AIC_RT_ASYNC_NO_LIMIT, NULL, out_ptr, out_len
    );
}

#define AIC_RT_JSON_KIND_NULL 0L
#define AIC_RT_JSON_KIND_BOOL 1L
#define AIC_RT_JSON_KIND_NUMBER 2L
#define AIC_RT_JSON_KIND_STRING 3L
#define AIC_RT_JSON_KIND_ARRAY 4L
#define AIC_RT_JSON_KIND_OBJECT 5L

/* Values and plain keys point into the input. Only a key that needed
 * decoding has a buffer of its own. */
typedef struct {
    const char* key;
    size_t key_len;
    const char* value_ptr;
    size_t value_len;
    int64_t value_kind;
    char* decoded_key;
} AicJsonObjectEntry;

static AIC_RT_INLINE int aic_rt_json_is_space(char ch) {
    return (unsigned char)ch <= ' ' && (ch == ' ' || ch == '\n' || ch == '\r' || ch == '\t');
}

static void aic_rt_json_skip_ws(const char* text, size_t len, size_t* pos) {
    while (*pos < len && aic_rt_json_is_space(text[*pos])) {
        *pos += 1;
    }
}

static int aic_rt_json_hex_value(char ch) {
    if (ch >= '0' && ch <= '9') {
        return (int)(ch - '0');
    }
    if (ch >= 'a' && ch <= 'f') {
        return 10 + (int)(ch - 'a');
    }
    if (ch >= 'A' && ch <= 'F') {
        return 10 + (int)(ch - 'A');
    }
    return -1;
}

static int aic_rt_json_append_utf8(char* out, size_t cap, size_t* out_pos, unsigned codepoint) {
    if (codepoint <= 0x7F) {
        if (*out_pos + 1 > cap) {
            return 0;
        }
        out[(*out_pos)++] = (char)codepoint;
        return 1;
    }
    if (codepoint <= 0x7FF) {
        if (*out_pos + 2 > cap) {
            return 0;
        }
        out[(*out_pos)++] = (char)(0xC0 | ((codepoint >> 6) & 0x1F));
        out[(*out_pos)++] = (char)(0x80 | (codepoint & 0x3F));
        return 1;
    }
    if (codepoint <= 0xFFFF) {
        if (*out_pos + 3 > cap) {
            return 0;
        }
        out[(*out_pos)++] = (char)(0xE0 | ((codepoint >> 12) & 0x0F));
        out[(*out_pos)++] = (char)(0x80 | ((codepoint >> 6) & 0x3F));
        out[(*out_pos)++] = (char)(0x80 | (codepoint & 0x3F));
        return 1;
    }
    if (codepoint <= 0x10FFFF) {
        if (*out_pos + 4 > cap) {
            return 0;
        }
        out[(*out_pos)++] = (char)(0xF0 | ((codepoint >> 18) & 0x07));
        out[(*out_pos)++] = (char)(0x80 | ((codepoint >> 12) & 0x3F));
        out[(*out_pos)++] = (char)(0x80 | ((codepoint >> 6) & 0x3F));
        out[(*out_pos)++] = (char)(0x80 | (codepoint & 0x3F));
        return 1;
    }
    return 0;
}

static int64_t aic_rt_json_parse_value(
    const char* text,
    size_t len,
    size_t* pos,
    int64_t* out_kind,
    int depth
);

static int64_t aic_rt_json_parse_number_token(const char* text, size_t len, size_t* pos) {
    size_t i = *pos;
    if (i < len && text[i] == '-') {
        i += 1;
    }
    if (i >= len) {
        return 1;
    }
    if (text[i] == '0') {
        i += 1;
    } else if (text[i] >= '1' && text[i] <= '9') {
        i += 1;
        while (i < len && text[i] >= '0' && text[i] <= '9') {
            i += 1;
        }
    } else {
        return 1;
    }
    if (i < len && text[i] == '.') {
        i += 1;
        if (i >= len || text[i] < '0' || text[i] > '9') {
            return 1;
        }
        while (i < len && text[i] >= '0' && text[i] <= '9') {
            i += 1;
        }
    }
    if (i < len && (text[i] == 'e' || text[i] == 'E')) {
        i += 1;
        if (i < len && (text[i] == '+' || text[i] == '-')) {
            i += 1;
        }
        if (i >= len || text[i] < '0' || text[i] > '9') {
            return 1;
        }
        while (i < len && text[i] >= '0' && text[i] <= '9') {
            i += 1;
        }
    }
    *pos = i;
    return 0;
}
