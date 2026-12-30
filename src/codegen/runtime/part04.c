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

/* The value stays with the runtime. The caller makes a copy of it. `tl_get` returns
 * a value and no error, so there is nothing to go on with when there is none. */
int64_t aic_rt_conc_tl_get(int64_t handle, int64_t* out_value_raw) {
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
    *out_value_raw = (int64_t)(intptr_t)value->block;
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

static void aic_rt_kept_clear(AicKeptBytes* kept) {
    while (kept->first != NULL) {
        AicKeptChunk* chunk = kept->first;
        kept->first = chunk->next;
        free(chunk);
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
        taken += n;
        chunk->pos += (int64_t)n;
        chunk->start += n;
        chunk->len -= n;
        if (chunk->len == 0) {
            kept->first = chunk->next;
            if (kept->first == NULL) {
                kept->last = NULL;
            }
            free(chunk);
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

#define AIC_RT_NET_KIND_TCP_LISTENER 1
#define AIC_RT_NET_KIND_TCP_STREAM 2
#define AIC_RT_NET_KIND_UDP 3

typedef struct {
    AicSlotHeader header;
    aic_rt_socket_t fd;
    int kind;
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
} AicNetSlot;

static AicSlotTable aic_rt_net_sockets = AIC_RT_SLOT_TABLE_INIT(AicNetSlot);
static int64_t aic_rt_net_table_limit = AIC_RT_SLOT_MAX;
static pthread_mutex_t aic_rt_net_nonblocking_mutex = PTHREAD_MUTEX_INITIALIZER;
static pthread_once_t aic_rt_net_limits_once = PTHREAD_ONCE_INIT;

static void aic_rt_net_limits_init(void) {
    aic_rt_net_table_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_NET_HANDLES",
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
    slot->reading = 0;
    atomic_store(&slot->read_limit, 0);
    slot->nonblocking_users = 0;
    slot->nonblocking_before = 0;
    aic_rt_kept_init(&slot->kept);
    int64_t handle = aic_rt_slot_open(slot);
    if (out_handle != NULL) {
        *out_handle = handle;
    }
    return 0;
}

/* Wakes the threads that wait in a call on `fd`. A listener or a UDP socket
 * does not wake on every platform; its waits are short, see
 * aic_rt_net_wait_open. */
static void aic_rt_net_wake_users(aic_rt_socket_t fd) {
#ifdef SHUT_RDWR
    (void)shutdown(fd, SHUT_RDWR);
#else
    (void)shutdown(fd, SD_BOTH);
#endif
}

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
    if (aic_rt_slot_is_shared(slot)) {
        aic_rt_net_wake_users(slot->fd);
    }
    return aic_rt_net_socket_leave(slot);
}

/* Closes the handle but keeps the file descriptor, which now belongs to the
 * caller. The caller has entered the slot. Waits until no other thread works
 * with the socket. Returns 0 when another thread closed the handle first. */
static int aic_rt_net_socket_give_away(AicNetSlot* slot) {
    if (!aic_rt_slot_end(slot)) {
        return 0;
    }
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

static int64_t aic_rt_net_wait_fd(aic_rt_socket_t fd, int want_read, int64_t timeout_ms) {
    if (timeout_ms < 0) {
        return 6;
    }
    if (!aic_rt_net_socket_ensure_initialized()) {
        return 7;
    }

#ifdef _WIN32
    fd_set wanted;
    FD_ZERO(&wanted);
    FD_SET(fd, &wanted);
    struct timeval tv;
    tv.tv_sec = (time_t)(timeout_ms / 1000);
    tv.tv_usec = (suseconds_t)((timeout_ms % 1000) * 1000);
    int rc = select(0, want_read ? &wanted : NULL, want_read ? NULL : &wanted, NULL, &tv);
#else
    /* Not `select`: a program can have more than FD_SETSIZE descriptors. */
    struct pollfd poller = {fd, want_read ? POLLIN : POLLOUT, 0};
    int rc = poll(&poller, 1, timeout_ms > INT_MAX ? INT_MAX : (int)timeout_ms);
    if (rc > 0 && (poller.revents & POLLNVAL) != 0) {
        return aic_rt_net_map_errno(EBADF);
    }
#endif
    if (rc == 0) {
        return 4;
    }
    if (rc < 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    return 0;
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

/* How long a wait can miss that another thread closed the object, or that bytes went
 * back into the stream. */
#define AIC_RT_NET_CLOSE_CHECK_MS 50

/* Waits for `fd`, which belongs to the entered slot `slot` of any table. Ends
 * with 8 (ConnectionClosed) soon after another thread closed the handle. */
static int64_t aic_rt_net_wait_open(
    void* slot,
    aic_rt_socket_t fd,
    int want_read,
    int64_t timeout_ms
) {
    int64_t deadline_ms = aic_rt_net_deadline(timeout_ms);
    for (;;) {
        if (aic_rt_slot_is_closing(slot)) {
            return 8;
        }
        int64_t left = aic_rt_net_time_left(deadline_ms);
        int64_t slice = left > AIC_RT_NET_CLOSE_CHECK_MS ? AIC_RT_NET_CLOSE_CHECK_MS : left;
        int64_t waited = aic_rt_net_wait_fd(fd, want_read, slice);
        if (waited != 4 || slice == left) {
            return waited;
        }
    }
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
 * then waits with aic_rt_net_wait_open. With `keeps`, the bytes stay in the stream. */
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
    } else if (atomic_load(&slot->kept.len) > 0) {
        /* Bytes from before these went back into the stream during the wait. */
        aic_rt_kept_put(&slot->kept, pos, buffer, len);
        n = (ssize_t)aic_rt_kept_take(&slot->kept, buffer, cap, &pos);
    }
    pthread_mutex_unlock(&slot->read_mutex);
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

#define AIC_RT_NET_ASYNC_OP_CAP 512
#define AIC_RT_NET_ASYNC_QUEUE_CAP 64
/* A worker watches at most one socket for each of its operations. */
#define AIC_RT_NET_ASYNC_WATCHER_CAP AIC_RT_NET_ASYNC_OP_CAP
#define AIC_RT_NET_ASYNC_WORKER_CAP 32
#define AIC_RT_NET_ASYNC_OP_ACCEPT 1
#define AIC_RT_NET_ASYNC_OP_SEND 2
#define AIC_RT_NET_ASYNC_OP_RECV 3
#define AIC_RT_NET_ASYNC_EVENT_READ 1
#define AIC_RT_NET_ASYNC_EVENT_WRITE 2
#define AIC_RT_NET_ASYNC_EVENT_ERROR 4

/*
 * An `AsyncIntOp` or `AsyncStringOp` can stand for an operation of `std.net` or of
 * `std.tls`. The mark in the number says that it is one of `std.tls`, so the use
 * counters of the two tables leave this bit free.
 */
#define AIC_RT_TLS_OP_MARK (INT64_C(1) << 61)
#define AIC_RT_ASYNC_OP_TABLE_INIT(type) \
    {.slot_size = sizeof(type), .use_mask = AIC_RT_HANDLE_USE_MASK >> 1}

/* An operation that a worker thread runs. `mutex` guards every field after it.
 * A thread that uses the operation has entered its slot. The owners are the values of
 * the program; without them the operation is abandoned, and only a caller that waits
 * at that moment can still get the result. */
typedef struct {
    AicOwnedSlot owned_slot;
    pthread_mutex_t mutex;
    pthread_cond_t cond;
    int queued;
    int done;
    int claimed; /* one caller waits for the result, or took it */
    int abandoned;
    int op_kind;
    int64_t arg0;
    int64_t arg1;
    int64_t arg2;
    char* payload_ptr;
    int64_t payload_len;
    int64_t err_code;
    int64_t out_int; /* for a receive, the position of the text in the stream */
    char* out_string_ptr;
    int64_t out_string_len;
    int64_t closed_error; /* the result when the socket is closed before a worker starts */
    AicNetSlot* socket; /* entered and non-blocking while a worker runs the operation */
    int reactor_events;
    int64_t send_progress;
    int64_t deadline_ms;
} AicNetAsyncOp;

/* One worker owns a reactor. Its watchers and the operations of each watcher
 * are in order of first appearance in active_ops. Only the poller can survive
 * a turn, and only while its registrations still describe these watchers. */
typedef struct {
    aic_rt_socket_t fd;
    int64_t handle; /* includes the socket generation */
    int events;
    int ready;
    int registered; /* interests installed in the poller */
    AicNetSlot* held; /* entered during registration and through a poll or select wait */
    int16_t first;
    int16_t last;
} AicNetAsyncWatcher;

typedef struct {
    AicNetAsyncWatcher watchers[AIC_RT_NET_ASYNC_WATCHER_CAP];
    int64_t len;
    int64_t deadline_ms;
    int poller; /* -1 for a new reactor or a fallback wait */
    int16_t next[AIC_RT_NET_ASYNC_OP_CAP]; /* active_ops index, or -1 */
} AicNetAsyncReactor;

static AicSlotTable aic_rt_net_async_ops = AIC_RT_ASYNC_OP_TABLE_INIT(AicNetAsyncOp);
/* aic_rt_net_async_queue_mutex guards the queue, the workers and the shutdown.
 * It is locked before the mutex of an operation. */
static int64_t aic_rt_net_async_queue[AIC_RT_NET_ASYNC_QUEUE_CAP];
static int64_t aic_rt_net_async_queue_head = 0;
static int64_t aic_rt_net_async_queue_tail = 0;
static int64_t aic_rt_net_async_queue_len = 0;
static pthread_mutex_t aic_rt_net_async_queue_mutex = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t aic_rt_net_async_queue_not_empty = PTHREAD_COND_INITIALIZER;
static pthread_cond_t aic_rt_net_async_queue_not_full = PTHREAD_COND_INITIALIZER;
static pthread_cond_t aic_rt_net_async_stopped = PTHREAD_COND_INITIALIZER;
static pthread_t aic_rt_net_async_workers[AIC_RT_NET_ASYNC_WORKER_CAP];
static int aic_rt_net_async_workers_started = 0;
static int64_t aic_rt_net_async_worker_count = 0;
static int aic_rt_net_async_shutdown_requested = 0;
static int64_t aic_rt_net_async_op_limit = AIC_RT_NET_ASYNC_OP_CAP;
static int64_t aic_rt_net_async_queue_limit = AIC_RT_NET_ASYNC_QUEUE_CAP;
static int64_t aic_rt_net_async_worker_limit = 1;
static pthread_once_t aic_rt_net_async_limits_once = PTHREAD_ONCE_INIT;

static void aic_rt_net_async_limits_init(void) {
    aic_rt_net_limits_ensure();
    aic_rt_net_async_op_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_NET_ASYNC_OPS",
        AIC_RT_NET_ASYNC_OP_CAP,
        1,
        AIC_RT_NET_ASYNC_OP_CAP
    );
    aic_rt_net_async_queue_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_NET_ASYNC_QUEUE",
        AIC_RT_NET_ASYNC_QUEUE_CAP,
        1,
        AIC_RT_NET_ASYNC_QUEUE_CAP
    );
    aic_rt_net_async_worker_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_NET_ASYNC_WORKERS",
        1,
        1,
        AIC_RT_NET_ASYNC_WORKER_CAP
    );
    if (aic_rt_net_async_worker_limit > aic_rt_net_async_op_limit) {
        aic_rt_net_async_worker_limit = aic_rt_net_async_op_limit;
    }
}

static void aic_rt_net_async_limits_ensure(void) {
    (void)pthread_once(&aic_rt_net_async_limits_once, aic_rt_net_async_limits_init);
}

static void aic_rt_net_async_release_socket(AicNetSlot* socket) {
    if (socket != NULL) {
        aic_rt_net_nonblocking_end(socket);
        (void)aic_rt_net_socket_leave(socket);
    }
}

static void aic_rt_net_async_op_leave(AicNetAsyncOp** op_ptr) {
    AicNetAsyncOp* op = *op_ptr;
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
    aic_rt_slot_put(&aic_rt_net_async_ops, op);
}

#define AIC_RT_USE_NET_OP(op, handle) \
    AicNetAsyncOp* op AIC_RT_ON_EXIT(aic_rt_net_async_op_leave) = \
        (AicNetAsyncOp*)aic_rt_slot_enter(&aic_rt_net_async_ops, handle)

/* Stores the result and wakes the waiting thread. Nobody asks for the result of an
 * abandoned operation, so that one ends here. The caller holds `op->mutex`; after the
 * unlock it passes the returned socket to aic_rt_net_async_release_socket. */
static AicNetSlot* aic_rt_net_async_finish_locked(
    AicNetAsyncOp* op,
    int64_t err_code,
    int64_t out_int,
    char* out_ptr,
    int64_t out_len
) {
    op->err_code = err_code;
    op->out_int = out_int;
    op->out_string_ptr = out_ptr;
    op->out_string_len = out_len;
    op->done = 1;
    op->queued = 0;
    AicNetSlot* socket = op->socket;
    op->socket = NULL;
    pthread_cond_broadcast(&op->cond);
    if (op->abandoned) {
        (void)aic_rt_slot_end(op);
    }
    return socket;
}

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

static int64_t aic_rt_net_async_now_ms(void) {
#ifdef CLOCK_MONOTONIC
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) == 0) {
        int64_t sec_ms = (int64_t)now.tv_sec * 1000L;
        int64_t nsec_ms = (int64_t)(now.tv_nsec / 1000000L);
        return sec_ms + nsec_ms;
    }
#endif
    return 0;
}

static int64_t aic_rt_net_async_deadline_for_timeout(int64_t timeout_ms) {
    if (timeout_ms < 0) {
        return -1;
    }
    int64_t now_ms = aic_rt_net_async_now_ms();
    if (timeout_ms > INT64_MAX - now_ms) {
        return INT64_MAX;
    }
    return now_ms + timeout_ms;
}

static void aic_rt_net_async_fail_op(int64_t op_handle, int64_t err_code) {
    AIC_RT_USE_NET_OP(op, op_handle);
    if (op == NULL || pthread_mutex_lock(&op->mutex) != 0) {
        return;
    }
    AicNetSlot* socket =
        op->done ? NULL : aic_rt_net_async_finish_locked(op, err_code, 0, NULL, 0);
    pthread_mutex_unlock(&op->mutex);
    aic_rt_net_async_release_socket(socket);
}

/* Prepares an operation that a worker took from the queue. Returns 1 when the
 * worker has to run it. */
static int aic_rt_net_async_activate_op(int64_t op_handle) {
    AIC_RT_USE_NET_OP(op, op_handle);
    if (op == NULL || pthread_mutex_lock(&op->mutex) != 0) {
        return 0;
    }
    if (op->done) {
        pthread_mutex_unlock(&op->mutex);
        return 0;
    }
    op->queued = 0;
    int kind = op->op_kind;
    int wanted = kind == AIC_RT_NET_ASYNC_OP_ACCEPT ? AIC_RT_NET_KIND_TCP_LISTENER
                                                    : AIC_RT_NET_KIND_TCP_STREAM;
    AicNetSlot* socket = (AicNetSlot*)aic_rt_slot_enter(&aic_rt_net_sockets, op->arg0);
    int64_t err = socket == NULL ? op->closed_error : socket->kind != wanted ? 6 : 0;
    if (err == 0) {
        err = aic_rt_net_nonblocking_begin(socket);
    }
    if (err != 0) {
        (void)aic_rt_net_async_finish_locked(op, err, 0, NULL, 0);
        pthread_mutex_unlock(&op->mutex);
        (void)aic_rt_net_socket_leave(socket);
        return 0;
    }
    op->socket = socket;
    op->reactor_events = kind == AIC_RT_NET_ASYNC_OP_SEND ? AIC_RT_NET_ASYNC_EVENT_WRITE
                                                          : AIC_RT_NET_ASYNC_EVENT_READ;
    op->deadline_ms = -1;
    if (kind == AIC_RT_NET_ASYNC_OP_ACCEPT) {
        op->deadline_ms = aic_rt_net_async_deadline_for_timeout(op->arg1);
    } else if (kind == AIC_RT_NET_ASYNC_OP_RECV) {
        op->deadline_ms = aic_rt_net_async_deadline_for_timeout(op->arg2);
    }
    pthread_mutex_unlock(&op->mutex);
    return 1;
}

/* Keep the nearest deadline while building the watchers. Compute the remaining
 * time after registration, so even a slow registration counts against it. */
static int64_t aic_rt_net_async_wait_timeout(int64_t deadline_ms) {
    if (deadline_ms < 0) {
        return 25;
    }
    int64_t remaining = deadline_ms - aic_rt_net_async_now_ms();
    return remaining <= 0 ? 0 : remaining > 25 ? 25 : remaining;
}

#if defined(__APPLE__) || defined(__FreeBSD__) || defined(__OpenBSD__) || defined(__NetBSD__)
#define AIC_RT_NET_ASYNC_KQUEUE 1
#endif

/* The object of the system that waits for several sockets, or -1 when there is none.
 * Then the worker waits with `poll` or `select`. */
static int aic_rt_net_async_poller_open(void) {
#if defined(__linux__)
    return epoll_create1(EPOLL_CLOEXEC);
#elif defined(AIC_RT_NET_ASYNC_KQUEUE)
    return kqueue();
#else
    return -1;
#endif
}

/* Adds a socket to the poller, or changes what it waits for there. A closed socket
 * leaves the poller by itself. Returns 0 when the system refuses the socket. */
static int aic_rt_net_async_poller_add(int poller, const AicNetAsyncWatcher* watcher, int64_t index) {
#if defined(__linux__)
    struct epoll_event ev;
    memset(&ev, 0, sizeof(ev));
    ev.events = EPOLLERR | EPOLLHUP;
    if (watcher->events & AIC_RT_NET_ASYNC_EVENT_READ) {
        ev.events |= EPOLLIN;
    }
    if (watcher->events & AIC_RT_NET_ASYNC_EVENT_WRITE) {
        ev.events |= EPOLLOUT;
    }
    ev.data.u64 = (uint64_t)index;
    int rc = epoll_ctl(poller, EPOLL_CTL_ADD, watcher->fd, &ev);
    if (rc != 0 && errno == EEXIST) {
        rc = epoll_ctl(poller, EPOLL_CTL_MOD, watcher->fd, &ev);
    }
    return rc == 0;
#elif defined(AIC_RT_NET_ASYNC_KQUEUE)
    struct kevent changes[2];
    int len = 0;
    void* data = (void*)(intptr_t)index;
    if (watcher->events & AIC_RT_NET_ASYNC_EVENT_READ) {
        EV_SET(&changes[len], watcher->fd, EVFILT_READ, EV_ADD | EV_ENABLE, 0, 0, data);
        len += 1;
    }
    if (watcher->events & AIC_RT_NET_ASYNC_EVENT_WRITE) {
        EV_SET(&changes[len], watcher->fd, EVFILT_WRITE, EV_ADD | EV_ENABLE, 0, 0, data);
        len += 1;
    }
    return kevent(poller, changes, len, NULL, 0, NULL) == 0;
#else
    (void)poller;
    (void)watcher;
    (void)index;
    return 0;
#endif
}

static void aic_rt_net_async_poller_reset(AicNetAsyncReactor* reactor) {
#ifndef _WIN32
    if (reactor->poller >= 0) {
        close(reactor->poller);
        reactor->poller = -1;
    }
#else
    (void)reactor;
#endif
}

/* Collect all interests before registering anything. The index is at most
 * half full, with zero for an empty bucket and watcher index + 1 otherwise.
 * The socket stays open even if the operation is cancelled during this turn. */
static void aic_rt_net_async_build_watchers(
    const int64_t* active_ops,
    int64_t active_len,
    AicNetAsyncReactor* reactor
) {
    enum { buckets = 2 * AIC_RT_NET_ASYNC_WATCHER_CAP };
    int16_t index[buckets] = {0};
    int64_t previous_len = reactor->len;
    int same = reactor->poller >= 0;
    reactor->len = 0;
    reactor->deadline_ms = -1;
    for (int64_t i = 0; i < active_len; ++i) {
        AIC_RT_USE_NET_OP(op, active_ops[i]);
        if (op == NULL || pthread_mutex_lock(&op->mutex) != 0) {
            continue;
        }
        if (op->socket == NULL || op->reactor_events == 0) {
            pthread_mutex_unlock(&op->mutex);
            continue;
        }
        if (op->deadline_ms >= 0 &&
            (reactor->deadline_ms < 0 || op->deadline_ms < reactor->deadline_ms)) {
            reactor->deadline_ms = op->deadline_ms;
        }

        aic_rt_socket_t fd = op->socket->fd;
        uint32_t generation = (uint32_t)((uint64_t)op->arg0 >> 32);
        uint32_t bucket = ((uint32_t)fd ^ generation) % buckets;
        AicNetAsyncWatcher* watcher = NULL;
        while (index[bucket] != 0) {
            AicNetAsyncWatcher* entry = &reactor->watchers[index[bucket] - 1];
            if (entry->fd == fd && entry->handle == op->arg0) {
                watcher = entry;
                break;
            }
            bucket = (bucket + 1) % buckets;
        }
        if (watcher == NULL) {
            AicNetSlot* held = (AicNetSlot*)aic_rt_slot_enter(&aic_rt_net_sockets, op->arg0);
            if (held == NULL) {
                /* Closed since the last check. The next check finishes the operation. */
                pthread_mutex_unlock(&op->mutex);
                continue;
            }
            watcher = &reactor->watchers[reactor->len];
            /* Kernel events carry a watcher index. That position must still
             * name the same descriptor AND the same use of its socket slot. */
            if (same && (reactor->len >= previous_len || watcher->fd != fd ||
                         watcher->handle != op->arg0)) {
                same = 0;
            }
            ++reactor->len;
            index[bucket] = (int16_t)reactor->len;
            watcher->fd = fd;
            watcher->handle = op->arg0;
            watcher->events = 0;
            watcher->ready = 0;
            watcher->held = held;
            watcher->first = (int16_t)i;
        } else {
            reactor->next[watcher->last] = (int16_t)i;
        }
        watcher->last = (int16_t)i;
        reactor->next[i] = -1;
        watcher->events |= op->reactor_events;
        pthread_mutex_unlock(&op->mutex);
    }
    if (reactor->poller >= 0) {
        for (int64_t w = 0; same && w < reactor->len; ++w) {
            const AicNetAsyncWatcher* watcher = &reactor->watchers[w];
            same = watcher->events == watcher->registered;
        }
        if (!same || previous_len != reactor->len) {
            aic_rt_net_async_poller_reset(reactor);
        }
    }
}

/* Waits until a socket is ready, at most `timeout_ms`, and marks it. Returns 0 when the
 * system cannot wait. */
static int aic_rt_net_async_poller_wait(
    int poller,
    AicNetAsyncWatcher* watchers,
    int64_t watcher_len,
    int64_t timeout_ms
) {
#if defined(__linux__)
    struct epoll_event ready_events[AIC_RT_NET_ASYNC_WATCHER_CAP];
    int ready_n = epoll_wait(poller, ready_events, AIC_RT_NET_ASYNC_WATCHER_CAP, (int)timeout_ms);
    if (ready_n < 0) {
        return errno == EINTR;
    }
    for (int i = 0; i < ready_n; ++i) {
        uint64_t index = ready_events[i].data.u64;
        uint32_t ev = ready_events[i].events;
        if (index >= (uint64_t)watcher_len) {
            continue;
        }
        if (ev & (EPOLLIN | EPOLLPRI)) {
            watchers[index].ready |= AIC_RT_NET_ASYNC_EVENT_READ;
        }
        if (ev & EPOLLOUT) {
            watchers[index].ready |= AIC_RT_NET_ASYNC_EVENT_WRITE;
        }
        if (ev & (EPOLLERR | EPOLLHUP)) {
            watchers[index].ready |= AIC_RT_NET_ASYNC_EVENT_ERROR;
        }
    }
    return 1;
#elif defined(AIC_RT_NET_ASYNC_KQUEUE)
    struct kevent ready_events[AIC_RT_NET_ASYNC_WATCHER_CAP * 2];
    struct timespec timeout = {
        (time_t)(timeout_ms / 1000),
        (long)((timeout_ms % 1000) * 1000000L)
    };
    int ready_n = kevent(poller, NULL, 0, ready_events, AIC_RT_NET_ASYNC_WATCHER_CAP * 2, &timeout);
    if (ready_n < 0) {
        return errno == EINTR;
    }
    for (int i = 0; i < ready_n; ++i) {
        int64_t index = (int64_t)(intptr_t)ready_events[i].udata;
        if (index < 0 || index >= watcher_len) {
            continue;
        }
        if (ready_events[i].filter == EVFILT_READ) {
            watchers[index].ready |= AIC_RT_NET_ASYNC_EVENT_READ;
        }
        if (ready_events[i].filter == EVFILT_WRITE) {
            watchers[index].ready |= AIC_RT_NET_ASYNC_EVENT_WRITE;
        }
        if (ready_events[i].flags & (EV_EOF | EV_ERROR)) {
            watchers[index].ready |= AIC_RT_NET_ASYNC_EVENT_ERROR;
        }
    }
    return 1;
#else
    (void)poller;
    (void)watchers;
    (void)watcher_len;
    (void)timeout_ms;
    return 0;
#endif
}

/* The same without a poller. */
static int aic_rt_net_async_poll_wait(
    AicNetAsyncWatcher* watchers,
    int64_t watcher_len,
    int64_t timeout_ms
) {
#ifdef _WIN32
    fd_set read_set;
    fd_set write_set;
    fd_set error_set;
    FD_ZERO(&read_set);
    FD_ZERO(&write_set);
    FD_ZERO(&error_set);
    for (int64_t i = 0; i < watcher_len; ++i) {
        if (watchers[i].events & AIC_RT_NET_ASYNC_EVENT_READ) {
            FD_SET(watchers[i].fd, &read_set);
        }
        if (watchers[i].events & AIC_RT_NET_ASYNC_EVENT_WRITE) {
            FD_SET(watchers[i].fd, &write_set);
        }
        FD_SET(watchers[i].fd, &error_set);
    }
    struct timeval timeout_tv;
    struct timeval* timeout_ptr = NULL;
    if (timeout_ms >= 0) {
        timeout_tv.tv_sec = (int64_t)(timeout_ms / 1000);
        timeout_tv.tv_usec = (int64_t)((timeout_ms % 1000) * 1000);
        timeout_ptr = &timeout_tv;
    }
    int ready_n = select(0, &read_set, &write_set, &error_set, timeout_ptr);
    if (ready_n < 0) {
        int err = aic_rt_net_last_socket_error();
        if (err == WSAEINTR) {
            return 1;
        }
        return 0;
    }
    for (int64_t i = 0; i < watcher_len; ++i) {
        if (FD_ISSET(watchers[i].fd, &read_set)) {
            watchers[i].ready |= AIC_RT_NET_ASYNC_EVENT_READ;
        }
        if (FD_ISSET(watchers[i].fd, &write_set)) {
            watchers[i].ready |= AIC_RT_NET_ASYNC_EVENT_WRITE;
        }
        if (FD_ISSET(watchers[i].fd, &error_set)) {
            watchers[i].ready |= AIC_RT_NET_ASYNC_EVENT_ERROR;
        }
    }
    return 1;
#else
    struct pollfd pollers[AIC_RT_NET_ASYNC_WATCHER_CAP];
    memset(pollers, 0, sizeof(pollers));
    for (int64_t i = 0; i < watcher_len; ++i) {
        pollers[i].fd = watchers[i].fd;
        pollers[i].events = 0;
        if (watchers[i].events & AIC_RT_NET_ASYNC_EVENT_READ) {
            pollers[i].events |= POLLIN;
        }
        if (watchers[i].events & AIC_RT_NET_ASYNC_EVENT_WRITE) {
            pollers[i].events |= POLLOUT;
        }
    }
    int ready_n = poll(pollers, (nfds_t)watcher_len, (int)timeout_ms);
    if (ready_n < 0) {
        if (errno == EINTR) {
            return 1;
        }
        return 0;
    }
    for (int64_t i = 0; i < watcher_len; ++i) {
        short ev = pollers[i].revents;
        if (ev & POLLIN) {
            watchers[i].ready |= AIC_RT_NET_ASYNC_EVENT_READ;
        }
        if (ev & POLLOUT) {
            watchers[i].ready |= AIC_RT_NET_ASYNC_EVENT_WRITE;
        }
        if (ev & (POLLERR | POLLHUP | POLLNVAL)) {
            watchers[i].ready |= AIC_RT_NET_ASYNC_EVENT_ERROR;
        }
    }
    return 1;
#endif
}

static void aic_rt_net_async_release_watchers(AicNetAsyncReactor* reactor) {
    for (int64_t w = 0; w < reactor->len; ++w) {
        (void)aic_rt_net_socket_leave(reactor->watchers[w].held);
        reactor->watchers[w].held = NULL;
    }
}

/* Only one registration per socket, including when both reads and writes
 * are pending. Discard a partial poller without rebuilding the index or
 * dropping the socket references needed by poll or select. */
static int aic_rt_net_async_reactor_wait(
    const int64_t* active_ops,
    int64_t active_len,
    AicNetAsyncReactor* reactor
) {
    aic_rt_net_async_build_watchers(active_ops, active_len, reactor);
    if (reactor->len != 0 && reactor->poller < 0) {
        reactor->poller = aic_rt_net_async_poller_open();
        for (int64_t w = 0; reactor->poller >= 0 && w < reactor->len; ++w) {
            AicNetAsyncWatcher* watcher = &reactor->watchers[w];
            if (!aic_rt_net_async_poller_add(reactor->poller, watcher, w)) {
                aic_rt_net_async_poller_reset(reactor);
                break;
            }
            watcher->registered = watcher->events;
        }
    }
    int64_t timeout_ms = aic_rt_net_async_wait_timeout(reactor->deadline_ms);
    if (reactor->len == 0) {
        if (timeout_ms > 0) {
            aic_rt_time_sleep_ms(timeout_ms);
        }
        return 1;
    }
    if (reactor->poller >= 0) {
        /* epoll and kqueue can track a socket that closes during the wait.
         * Never keep a socket entered across turns. */
        aic_rt_net_async_release_watchers(reactor);
        int ok = aic_rt_net_async_poller_wait(
            reactor->poller, reactor->watchers, reactor->len, timeout_ms
        );
        if (!ok) {
            aic_rt_net_async_poller_reset(reactor);
        }
        return ok;
    }
    int ok = aic_rt_net_async_poll_wait(reactor->watchers, reactor->len, timeout_ms);
    aic_rt_net_async_release_watchers(reactor);
    return ok;
}

/* Runs the operation as far as it goes. The caller holds `op->mutex`: the
 * socket is in non-blocking mode, so no call waits here. Returns 1 when the
 * operation has a result, which is in the out parameters. */
static int aic_rt_net_async_progress_locked(
    AicNetAsyncOp* op,
    int64_t* out_err,
    int64_t* out_int,
    char** out_ptr,
    int64_t* out_len
) {
    aic_rt_socket_t fd = op->socket->fd;
    if (op->op_kind == AIC_RT_NET_ASYNC_OP_ACCEPT) {
        struct sockaddr_storage peer;
        socklen_t peer_len = (socklen_t)sizeof(peer);
        aic_rt_socket_t client_fd = accept(fd, (struct sockaddr*)&peer, &peer_len);
        if (client_fd == AIC_RT_INVALID_SOCKET) {
            int err = aic_rt_net_last_socket_error();
            if (err == EINTR || aic_rt_net_is_would_block(err)) {
                return 0;
            }
            *out_err = aic_rt_net_call_error(op->socket, err);
            return 1;
        }
        /* The new socket can inherit the non-blocking mode of the listener. */
        (void)aic_rt_net_set_nonblocking_state(client_fd, 0);
        *out_err = aic_rt_net_alloc_handle(client_fd, AIC_RT_NET_KIND_TCP_STREAM, out_int);
        return 1;
    }

    if (op->op_kind == AIC_RT_NET_ASYNC_OP_SEND) {
        if (op->payload_len <= 0 || op->send_progress >= op->payload_len) {
            *out_int = op->payload_len;
            return 1;
        }
        int send_flags = 0;
#ifdef MSG_NOSIGNAL
        send_flags |= MSG_NOSIGNAL;
#endif
#ifdef MSG_DONTWAIT
        send_flags |= MSG_DONTWAIT;
#endif
        const char* cursor = op->payload_ptr + op->send_progress;
        size_t remaining = (size_t)(op->payload_len - op->send_progress);
        ssize_t n = send(fd, cursor, remaining, send_flags);
        if (n > 0) {
            op->send_progress += (int64_t)n;
            *out_int = op->send_progress;
            return op->send_progress >= op->payload_len;
        }
        if (n == 0) {
            *out_int = op->send_progress;
            return 1;
        }
        int err = aic_rt_net_last_socket_error();
        if (err == EINTR || aic_rt_net_is_would_block(err)) {
            return 0;
        }
        *out_err = aic_rt_net_call_error(op->socket, err);
        return 1;
    }

    size_t cap = aic_rt_net_read_size(op->arg1);
    if (cap == 0) {
        /* A read of 0 bytes looks like the end of the stream. */
        *out_ptr = aic_rt_copy_bytes("", 0);
        return 1;
    }
    char* buffer = (char*)malloc(cap + 1);
    int err = 0;
    ssize_t n = aic_rt_net_read_now(op->socket, buffer, cap, out_int, &err);
    if (n > 0) {
        buffer[(size_t)n] = '\0';
        *out_ptr = buffer;
        *out_len = (int64_t)n;
        return 1;
    }
    free(buffer);
    if (n == 0) {
        *out_err = 8;
        return 1;
    }
    if (err == EINTR || aic_rt_net_is_would_block(err)) {
        return 0;
    }
    *out_err = aic_rt_net_call_error(op->socket, err);
    return 1;
}

/* One step of an operation. When that was the last one, `op->done` is set, and the
 * caller releases the returned socket like that of aic_rt_net_async_finish_locked. */
static AicNetSlot* aic_rt_net_async_step_locked(AicNetAsyncOp* op) {
    int64_t err = 0;
    int64_t value = 0;
    char* text = NULL;
    int64_t text_len = 0;
    if (!aic_rt_net_async_progress_locked(op, &err, &value, &text, &text_len)) {
        return NULL;
    }
    return aic_rt_net_async_finish_locked(op, err, value, text, text_len);
}

/* Returns 1 when the worker is done with the operation. */
static int aic_rt_net_async_try_progress(int64_t op_handle, const AicNetAsyncWatcher* watcher) {
    AIC_RT_USE_NET_OP(op, op_handle);
    if (op == NULL || pthread_mutex_lock(&op->mutex) != 0) {
        return 1;
    }
    if (op->done) {
        pthread_mutex_unlock(&op->mutex);
        return 1;
    }
    if (op->arg0 != watcher->handle || op->socket == NULL || op->socket->fd != watcher->fd ||
        (watcher->ready & (op->reactor_events | AIC_RT_NET_ASYNC_EVENT_ERROR)) == 0) {
        pthread_mutex_unlock(&op->mutex);
        return 0;
    }
    AicNetSlot* socket = aic_rt_net_async_step_locked(op);
    int done = op->done;
    pthread_mutex_unlock(&op->mutex);
    aic_rt_net_async_release_socket(socket);
    return done;
}

/* Looks at what the socket does not tell: bytes that went back into the stream, the
 * end of the time, and a socket that another thread closed. Returns 1 when the worker is
 * done with the operation. */
static int aic_rt_net_async_check(int64_t op_handle, int64_t now_ms) {
    AIC_RT_USE_NET_OP(op, op_handle);
    if (op == NULL || pthread_mutex_lock(&op->mutex) != 0) {
        return 1;
    }
    AicNetSlot* socket = NULL;
    if (!op->done && op->op_kind == AIC_RT_NET_ASYNC_OP_RECV &&
        atomic_load(&op->socket->kept.len) != 0) {
        socket = aic_rt_net_async_step_locked(op);
    }
    if (!op->done && aic_rt_slot_is_closing(op->socket)) {
        socket = aic_rt_net_async_finish_locked(op, 8, 0, NULL, 0);
    } else if (!op->done && op->deadline_ms >= 0 && now_ms >= op->deadline_ms) {
        socket = aic_rt_net_async_finish_locked(op, 4, 0, NULL, 0);
    }
    int done = op->done;
    pthread_mutex_unlock(&op->mutex);
    aic_rt_net_async_release_socket(socket);
    return done;
}

/* The caller holds aic_rt_net_async_queue_mutex. */
static int64_t aic_rt_net_async_worker_target_locked(void) {
    int64_t worker_count = aic_rt_net_async_worker_count;
    if (worker_count <= 1) {
        return aic_rt_net_async_op_limit;
    }
    int64_t target = aic_rt_net_async_op_limit / worker_count;
    if ((aic_rt_net_async_op_limit % worker_count) != 0) {
        target += 1;
    }
    if (target < 1) {
        target = 1;
    }
    if (target > aic_rt_net_async_op_limit) {
        target = aic_rt_net_async_op_limit;
    }
    return target;
}

/* Do not move active_ops while a watcher still names its positions. A zero
 * marks a completed operation for the next stable compaction. */
static void aic_rt_net_async_dispatch(int64_t* active_ops, const AicNetAsyncReactor* reactor) {
    for (int64_t w = 0; w < reactor->len; ++w) {
        const AicNetAsyncWatcher* watcher = &reactor->watchers[w];
        if (watcher->ready == 0) {
            continue;
        }
        for (int i = watcher->first; i >= 0; i = reactor->next[i]) {
            if (aic_rt_net_async_try_progress(active_ops[i], watcher)) {
                active_ops[i] = 0;
            }
        }
    }
}

static int64_t aic_rt_net_async_compact(int64_t* active_ops, int64_t len) {
    int64_t kept = 0;
    for (int64_t i = 0; i < len; ++i) {
        if (active_ops[i] != 0) {
            if (i != kept) {
                active_ops[kept] = active_ops[i];
            }
            ++kept;
        }
    }
    return kept;
}

static int64_t aic_rt_net_async_check_active(int64_t* active_ops, int64_t len) {
    int64_t now_ms = aic_rt_net_async_now_ms();
    int removed = 0;
    for (int64_t i = 0; i < len; ++i) {
        if (active_ops[i] == 0 || aic_rt_net_async_check(active_ops[i], now_ms)) {
            active_ops[i] = 0;
            removed = 1;
        }
    }
    return removed ? aic_rt_net_async_compact(active_ops, len) : len;
}

static void* aic_rt_net_async_worker_main(void* raw) {
    (void)raw;
    aic_rt_net_async_limits_ensure();
    int64_t active_ops[AIC_RT_NET_ASYNC_OP_CAP];
    int64_t active_len = 0;
    AicNetAsyncReactor reactor = {.poller = -1};

    for (;;) {
        if (active_len == 0) {
            aic_rt_net_async_poller_reset(&reactor);
        }
        for (;;) {
            int64_t queued_op = 0;
            int should_exit = 0;
            int lock_rc = pthread_mutex_lock(&aic_rt_net_async_queue_mutex);
            if (lock_rc != 0) {
                aic_rt_net_async_poller_reset(&reactor);
                return NULL;
            }
            while (aic_rt_net_async_queue_len == 0
                && active_len == 0
                && !aic_rt_net_async_shutdown_requested) {
                pthread_cond_wait(
                    &aic_rt_net_async_queue_not_empty,
                    &aic_rt_net_async_queue_mutex
                );
            }
            if (aic_rt_net_async_queue_len > 0 &&
                active_len < aic_rt_net_async_worker_target_locked()) {
                queued_op = aic_rt_net_async_queue[aic_rt_net_async_queue_head];
                aic_rt_net_async_queue_head =
                    (aic_rt_net_async_queue_head + 1) % aic_rt_net_async_queue_limit;
                aic_rt_net_async_queue_len -= 1;
                pthread_cond_signal(&aic_rt_net_async_queue_not_full);
            } else if (active_len == 0
                && aic_rt_net_async_shutdown_requested
                && aic_rt_net_async_queue_len == 0) {
                should_exit = 1;
            }
            pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
            if (should_exit) {
                return NULL;
            }
            if (queued_op == 0) {
                break;
            }
            if (aic_rt_net_async_activate_op(queued_op)) {
                active_ops[active_len] = queued_op;
                active_len += 1;
            }
        }

        if (active_len == 0) {
            continue;
        }

        active_len = aic_rt_net_async_check_active(active_ops, active_len);
        if (active_len == 0) {
            continue;
        }
        if (!aic_rt_net_async_reactor_wait(active_ops, active_len, &reactor)) {
            for (int64_t i = 0; i < active_len; ++i) {
                aic_rt_net_async_fail_op(active_ops[i], 7);
            }
        } else {
            aic_rt_net_async_dispatch(active_ops, &reactor);
        }
        active_len = aic_rt_net_async_check_active(active_ops, active_len);
    }
}

static int aic_rt_net_async_ensure_workers_locked(void) {
    if (aic_rt_net_async_workers_started) {
        return aic_rt_net_async_worker_count > 0;
    }
    if (aic_rt_net_async_shutdown_requested) {
        return 0;
    }
    int64_t started_workers = 0;
    for (int64_t i = 0; i < aic_rt_net_async_worker_limit; ++i) {
        int rc = pthread_create(
            &aic_rt_net_async_workers[i],
            NULL,
            aic_rt_net_async_worker_main,
            NULL
        );
        if (rc != 0) {
            break;
        }
        started_workers += 1;
    }
    aic_rt_net_async_worker_count = started_workers;
    aic_rt_net_async_workers_started = started_workers > 0;
    return started_workers > 0;
}

static int aic_rt_net_async_remove_queued_op_locked(int64_t op_handle) {
    if (op_handle <= 0 || aic_rt_net_async_queue_len <= 0 || aic_rt_net_async_queue_limit <= 0) {
        return 0;
    }

    int64_t old_len = aic_rt_net_async_queue_len;
    int64_t read = aic_rt_net_async_queue_head;
    int64_t write = aic_rt_net_async_queue_head;
    int removed = 0;

    for (int64_t i = 0; i < old_len; ++i) {
        int64_t queued_op = aic_rt_net_async_queue[read];
        read = (read + 1) % aic_rt_net_async_queue_limit;
        if (!removed && queued_op == op_handle) {
            removed = 1;
            continue;
        }
        aic_rt_net_async_queue[write] = queued_op;
        write = (write + 1) % aic_rt_net_async_queue_limit;
    }

    if (removed) {
        aic_rt_net_async_queue_tail = write;
        aic_rt_net_async_queue_len = old_len - 1;
        pthread_cond_signal(&aic_rt_net_async_queue_not_full);
    }
    return removed;
}

/* Puts a new operation into the queue. `payload` belongs to the operation, or
 * is released here on failure. */
static int64_t aic_rt_net_async_submit(
    int op_kind,
    int64_t arg0,
    int64_t arg1,
    int64_t arg2,
    char* payload,
    int64_t payload_len,
    int64_t* out_op
) {
    int lock_rc = pthread_mutex_lock(&aic_rt_net_async_queue_mutex);
    if (lock_rc != 0) {
        free(payload);
        return aic_rt_net_map_errno(lock_rc);
    }
    int64_t err = 0;
    AicNetAsyncOp* op = NULL;
    if (aic_rt_net_async_shutdown_requested) {
        err = 4;
    } else if (!aic_rt_net_async_ensure_workers_locked()) {
        err = 7;
    } else if (aic_rt_net_async_queue_len >= aic_rt_net_async_queue_limit) {
        err = 4;
    } else {
        op = (AicNetAsyncOp*)aic_rt_slot_take(&aic_rt_net_async_ops, aic_rt_net_async_op_limit);
        if (op == NULL) {
            err = 7;
        } else if (pthread_mutex_init(&op->mutex, NULL) != 0) {
            aic_rt_slot_put(&aic_rt_net_async_ops, op);
            err = 7;
        } else if (pthread_cond_init(&op->cond, NULL) != 0) {
            pthread_mutex_destroy(&op->mutex);
            aic_rt_slot_put(&aic_rt_net_async_ops, op);
            err = 7;
        }
    }
    if (err != 0) {
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        free(payload);
        return err;
    }
    AIC_RT_USE_SOCKET(socket, arg0);
    atomic_store(&op->owned_slot.owners, 1);
    op->queued = 1;
    op->done = 0;
    op->claimed = 0;
    op->abandoned = 0;
    op->op_kind = op_kind;
    op->arg0 = arg0;
    op->arg1 = arg1;
    op->arg2 = arg2;
    op->payload_ptr = payload;
    op->payload_len = payload_len;
    op->err_code = 0;
    op->out_int = 0;
    op->out_string_ptr = NULL;
    op->out_string_len = 0;
    op->closed_error = socket == NULL ? aic_rt_net_handle_error(NULL, arg0) : 8;
    op->socket = NULL;
    op->reactor_events = 0;
    op->send_progress = 0;
    op->deadline_ms = -1;
    int64_t op_handle = aic_rt_slot_open(op);
    aic_rt_net_async_queue[aic_rt_net_async_queue_tail] = op_handle;
    aic_rt_net_async_queue_tail =
        (aic_rt_net_async_queue_tail + 1) % aic_rt_net_async_queue_limit;
    aic_rt_net_async_queue_len += 1;
    if (aic_rt_net_async_worker_count > 1) {
        pthread_cond_broadcast(&aic_rt_net_async_queue_not_empty);
    } else {
        pthread_cond_signal(&aic_rt_net_async_queue_not_empty);
    }
    pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
    if (out_op != NULL) {
        *out_op = op_handle;
    }
    return 0;
}

int64_t aic_rt_net_async_accept_submit(int64_t listener, int64_t timeout_ms, int64_t* out_op) {
    AIC_RT_SANDBOX_BLOCK_NET("async_accept_submit", 2);
    aic_rt_net_async_limits_ensure();
    if (out_op != NULL) {
        *out_op = 0;
    }
    if (timeout_ms < 0) {
        return 6;
    }
    return aic_rt_net_async_submit(
        AIC_RT_NET_ASYNC_OP_ACCEPT,
        listener,
        timeout_ms,
        0,
        NULL,
        0,
        out_op
    );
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
    aic_rt_net_async_limits_ensure();
    if (out_op != NULL) {
        *out_op = 0;
    }
    if (payload_len < 0 || (payload_len > 0 && payload_ptr == NULL)) {
        return 6;
    }
    char* payload = aic_rt_copy_bytes(payload_ptr, (size_t)payload_len);
    return aic_rt_net_async_submit(
        AIC_RT_NET_ASYNC_OP_SEND,
        handle,
        0,
        0,
        payload,
        payload_len,
        out_op
    );
}

int64_t aic_rt_net_async_recv_submit(int64_t handle, int64_t max_bytes, int64_t timeout_ms, int64_t* out_op) {
    AIC_RT_SANDBOX_BLOCK_NET("async_recv_submit", 2);
    aic_rt_net_async_limits_ensure();
    if (out_op != NULL) {
        *out_op = 0;
    }
    if (max_bytes < 0 || timeout_ms < 0) {
        return 6;
    }
    return aic_rt_net_async_submit(
        AIC_RT_NET_ASYNC_OP_RECV,
        handle,
        max_bytes,
        timeout_ms,
        NULL,
        0,
        out_op
    );
}

/* No value stands for the operation any more. A send goes on, and its place is free
 * after it. Any other operation ends now: what it got from the peer goes back into the
 * stream, and a connection that it accepted is closed. This does not wait for the
 * worker. While a caller waits for the result, that caller ends the operation. The
 * caller has entered the slot. */
static void aic_rt_net_async_abandon(AicNetAsyncOp* op, int64_t op_handle) {
    pthread_mutex_lock(&aic_rt_net_async_queue_mutex);
    pthread_mutex_lock(&op->mutex);
    AicNetSlot* socket = NULL;
    int has_result = 0;
    op->abandoned = 1;
    if (!op->claimed && op->done) {
        op->claimed = 1;
        has_result = op->err_code == 0;
        (void)aic_rt_slot_end(op);
    } else if (!op->claimed && op->op_kind != AIC_RT_NET_ASYNC_OP_SEND) {
        op->claimed = 1;
        if (op->queued) {
            (void)aic_rt_net_async_remove_queued_op_locked(op_handle);
        }
        socket = aic_rt_net_async_finish_locked(op, 9, 0, NULL, 0);
    }
    pthread_mutex_unlock(&op->mutex);
    pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
    aic_rt_net_async_release_socket(socket);
    /* Nothing changes the result of a claimed operation. */
    if (has_result && op->op_kind == AIC_RT_NET_ASYNC_OP_RECV) {
        (void)aic_rt_net_keep(
            op->arg0, op->out_int, op->out_string_ptr, (size_t)op->out_string_len
        );
    } else if (has_result && op->op_kind == AIC_RT_NET_ASYNC_OP_ACCEPT) {
        (void)aic_rt_net_socket_close(
            op->out_int, AIC_RT_NET_KIND_TCP_STREAM, AIC_RT_NET_KIND_TCP_STREAM
        );
    }
}

static void aic_rt_net_async_op_retain(int64_t op_handle) {
    AIC_RT_USE_NET_OP(op, op_handle);
    if (op != NULL) {
        aic_rt_count(AIC_RT_OP_RETAIN_OWNER, 1);
        (void)atomic_fetch_add_explicit(&op->owned_slot.owners, 1, memory_order_relaxed);
    }
}

static void aic_rt_net_async_op_end(int64_t op_handle) {
    AIC_RT_USE_NET_OP(op, op_handle);
    if (op != NULL && atomic_fetch_sub(&op->owned_slot.owners, 1) == 1) {
        aic_rt_net_async_abandon(op, op_handle);
    }
}

/* Takes the result of an operation and closes its handle. `want_text` says which
 * result the caller expects; for a text, `*out_value` is its position in the stream.
 * With `timeout_ms` below 0 it does not wait: it returns -1 while there is no result. */
static int64_t aic_rt_net_async_take_result(
    int64_t op_handle,
    int want_text,
    int64_t timeout_ms,
    int64_t* out_value,
    char** out_ptr,
    int64_t* out_len
) {
    if (aic_rt_handle_index(op_handle, aic_rt_net_async_op_limit) < 0) {
        return 6;
    }
    AIC_RT_USE_NET_OP(op, op_handle);
    if (op == NULL) {
        return 1;
    }
    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        return aic_rt_net_map_errno(lock_rc);
    }
    if ((op->op_kind == AIC_RT_NET_ASYNC_OP_RECV) != want_text) {
        pthread_mutex_unlock(&op->mutex);
        return 6;
    }
    if (op->claimed || op->abandoned) {
        pthread_mutex_unlock(&op->mutex);
        return 1;
    }
    if (timeout_ms < 0) {
        if (!op->done) {
            pthread_mutex_unlock(&op->mutex);
            return -1;
        }
        op->claimed = 1;
    } else {
        op->claimed = 1;
        struct timespec deadline;
        int wait_rc = aic_rt_net_async_make_deadline(timeout_ms, &deadline);
        while (wait_rc == 0 && !op->done) {
            wait_rc = pthread_cond_timedwait(&op->cond, &op->mutex, &deadline);
        }
        if (!op->done) {
            op->claimed = 0;
            int abandoned = op->abandoned;
            pthread_mutex_unlock(&op->mutex);
            if (abandoned) {
                aic_rt_net_async_abandon(op, op_handle);
            }
            return wait_rc == ETIMEDOUT ? 4 : aic_rt_net_map_errno(wait_rc);
        }
    }

    int64_t err = op->err_code;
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
    /* The worker leaves the socket and then the operation. When this call
     * returns, both slots are free for the next call of this thread. */
    (void)aic_rt_slot_end(op);
    aic_rt_slot_wait_alone(op);
    return err;
}

int64_t aic_rt_net_async_wait_int(int64_t op_handle, int64_t timeout_ms, int64_t* out_value) {
    AIC_RT_SANDBOX_BLOCK_NET("async_wait_int", 2);
    aic_rt_net_async_limits_ensure();
    if (out_value != NULL) {
        *out_value = 0;
    }
    if (timeout_ms < 0) {
        return 6;
    }
    return aic_rt_net_async_take_result(op_handle, 0, timeout_ms, out_value, NULL, NULL);
}

int64_t aic_rt_net_async_wait_string(
    int64_t op_handle,
    int64_t timeout_ms,
    char** out_ptr,
    int64_t* out_len
) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("async_wait_string", 2);
    aic_rt_net_async_limits_ensure();
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (timeout_ms < 0) {
        return 6;
    }
    return aic_rt_net_async_take_result(op_handle, 1, timeout_ms, NULL, out_ptr, out_len);
}

int64_t aic_rt_net_async_cancel(int64_t op_handle, int64_t* out_cancelled) {
    AIC_RT_SANDBOX_BLOCK_NET("async_cancel", 2);
    aic_rt_net_async_limits_ensure();
    if (out_cancelled != NULL) {
        *out_cancelled = 0;
    }
    if (aic_rt_handle_index(op_handle, aic_rt_slot_table_len(&aic_rt_net_async_ops)) < 0) {
        return 6;
    }
    AIC_RT_USE_NET_OP(op, op_handle);
    if (op == NULL) {
        return 1;
    }
    int queue_lock_rc = pthread_mutex_lock(&aic_rt_net_async_queue_mutex);
    if (queue_lock_rc != 0) {
        return aic_rt_net_map_errno(queue_lock_rc);
    }
    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        return aic_rt_net_map_errno(lock_rc);
    }
    AicNetSlot* socket = NULL;
    if (!op->done) {
        if (op->queued) {
            (void)aic_rt_net_async_remove_queued_op_locked(op_handle);
        }
        socket = aic_rt_net_async_finish_locked(op, 9, 0, NULL, 0);
        if (out_cancelled != NULL) {
            *out_cancelled = 1;
        }
    }
    pthread_mutex_unlock(&op->mutex);
    pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
    aic_rt_net_async_release_socket(socket);
    return 0;
}

int64_t aic_rt_net_async_shutdown(void) {
    AIC_RT_SANDBOX_BLOCK_NET("async_shutdown", 2);
    aic_rt_net_async_limits_ensure();
    int lock_rc = pthread_mutex_lock(&aic_rt_net_async_queue_mutex);
    if (lock_rc != 0) {
        return aic_rt_net_map_errno(lock_rc);
    }
    while (aic_rt_net_async_shutdown_requested) {
        /* Another thread joins the workers. */
        pthread_cond_wait(&aic_rt_net_async_stopped, &aic_rt_net_async_queue_mutex);
    }
    if (!aic_rt_net_async_workers_started || aic_rt_net_async_worker_count <= 0) {
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        return 0;
    }
    aic_rt_net_async_shutdown_requested = 1;
    pthread_cond_broadcast(&aic_rt_net_async_queue_not_empty);
    int64_t worker_count = aic_rt_net_async_worker_count;
    pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);

    for (int64_t i = 0; i < worker_count; ++i) {
        pthread_join(aic_rt_net_async_workers[i], NULL);
    }

    lock_rc = pthread_mutex_lock(&aic_rt_net_async_queue_mutex);
    if (lock_rc == 0) {
        aic_rt_net_async_workers_started = 0;
        aic_rt_net_async_worker_count = 0;
        aic_rt_net_async_shutdown_requested = 0;
        pthread_cond_broadcast(&aic_rt_net_async_stopped);
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
    }
    return 0;
}

int64_t aic_rt_net_async_pressure(
    int64_t* out_active_ops,
    int64_t* out_queue_depth,
    int64_t* out_op_limit,
    int64_t* out_queue_limit
) {
    AIC_RT_SANDBOX_BLOCK_NET("async_pressure", 2);
    aic_rt_net_async_limits_ensure();

    if (out_active_ops != NULL) {
        *out_active_ops = 0;
    }
    if (out_queue_depth != NULL) {
        *out_queue_depth = 0;
    }
    if (out_op_limit != NULL) {
        *out_op_limit = aic_rt_net_async_op_limit;
    }
    if (out_queue_limit != NULL) {
        *out_queue_limit = aic_rt_net_async_queue_limit;
    }

    int64_t active_ops = 0;
    int64_t queue_depth = 0;
    int64_t op_limit = aic_rt_net_async_op_limit;
    int64_t queue_limit = aic_rt_net_async_queue_limit;

    int lock_rc = pthread_mutex_lock(&aic_rt_net_async_queue_mutex);
    if (lock_rc != 0) {
        return aic_rt_net_map_errno(lock_rc);
    }
    queue_depth = aic_rt_net_async_queue_len;
    op_limit = aic_rt_net_async_op_limit;
    queue_limit = aic_rt_net_async_queue_limit;

    for (int64_t i = 0; i < aic_rt_slot_table_len(&aic_rt_net_async_ops); ++i) {
        AIC_RT_USE_NET_OP(op, aic_rt_slot_handle_at(&aic_rt_net_async_ops, i));
        if (op == NULL) {
            continue;
        }
        int op_lock_rc = pthread_mutex_lock(&op->mutex);
        if (op_lock_rc != 0) {
            pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
            return aic_rt_net_map_errno(op_lock_rc);
        }
        if (!op->done) {
            active_ops += 1;
        }
        pthread_mutex_unlock(&op->mutex);
    }
    pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);

    if (out_active_ops != NULL) {
        *out_active_ops = active_ops;
    }
    if (out_queue_depth != NULL) {
        *out_queue_depth = queue_depth;
    }
    if (out_op_limit != NULL) {
        *out_op_limit = op_limit;
    }
    if (out_queue_limit != NULL) {
        *out_queue_limit = queue_limit;
    }
    return 0;
}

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
    char* text = aic_rt_net_format_sockaddr((struct sockaddr*)&addr, addr_len);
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
        err = aic_rt_net_wait_open(slot, slot->fd, 1, left);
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
                int64_t waited = aic_rt_net_wait_open(slot, slot->fd, 0, INT64_MAX);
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
        result = left == 0 ? 4 : is_full ? aic_rt_net_wait_open(slot, slot->fd, 0, left) : 0;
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
        if (atomic_load(&slot->kept.len) == 0) {
            int64_t slice = left > AIC_RT_NET_CLOSE_CHECK_MS ? AIC_RT_NET_CLOSE_CHECK_MS : left;
            int64_t waited = aic_rt_net_wait_open(slot, slot->fd, 1, slice);
            if (waited == 4 && slice < left) {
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
            aic_rt_kept_put(&slot->kept, pos, bytes, n > 0 ? (size_t)n : 0);
        }
        pthread_mutex_unlock(&slot->read_mutex);
        if (missing == 0) {
            return 0;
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
        /* The wait is short, because another reader can give bytes back. */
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
        int64_t slice = left > AIC_RT_NET_CLOSE_CHECK_MS ? AIC_RT_NET_CLOSE_CHECK_MS : left;
        int64_t waited = aic_rt_net_wait_open(slot, slot->fd, 1, slice);
        if (waited != 0 && (waited != 4 || slice == left)) {
            return waited;
        }
        is_ready = waited == 0;
    }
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
        int64_t waited = waits_in_read ? 0 : aic_rt_net_wait_open(slot, slot->fd, 1, left);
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

#define AIC_RT_TLS_ASYNC_OP_CAP 256
#define AIC_RT_TLS_ASYNC_OP_SEND 1
#define AIC_RT_TLS_ASYNC_OP_RECV 2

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
    int64_t write_error; /* what ended the writes, or 0; guarded by `mutex` */
    AicKeptBytes kept;   /* guarded by `mutex` */
} AicTlsSlot;

/* A send or a receive with a worker of its own until completion. `mutex` guards every field after
 * it. A thread that uses the operation has entered its slot. The owners have the same
 * meaning as for AicNetAsyncOp. */
typedef struct {
    AicOwnedSlot owned_slot;
    pthread_mutex_t mutex;
    pthread_cond_t cond;
    int done;
    int claimed; /* one caller waits for the result, or took it */
    int abandoned;
    int worker_running;
    uint64_t worker_generation;
    int op_kind;
    int64_t tls_handle;
    int64_t max_bytes;
    int64_t timeout_ms;
    char* payload_ptr; /* does not change while the worker runs */
    int64_t payload_len;
    int64_t err_code;
    int64_t out_int; /* for a receive, the position of the text in the stream */
    char* out_string_ptr;
    int64_t out_string_len;
} AicTlsAsyncOp;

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
static AicSlotTable aic_rt_tls_async_ops = AIC_RT_ASYNC_OP_TABLE_INIT(AicTlsAsyncOp);
static int64_t aic_rt_tls_table_limit = AIC_RT_SLOT_MAX;
static int64_t aic_rt_tls_async_op_limit = AIC_RT_TLS_ASYNC_OP_CAP;
static atomic_int aic_rt_tls_async_threads = 0;
static AicWorkers aic_rt_tls_workers = {.mutex = PTHREAD_MUTEX_INITIALIZER};
static pthread_once_t aic_rt_tls_limits_once = PTHREAD_ONCE_INIT;
#if AIC_RT_TLS_OPENSSL
static pthread_once_t aic_rt_tls_init_once = PTHREAD_ONCE_INIT;
static int aic_rt_tls_init_ok = 0;
static atomic_int aic_rt_tls_warned_insecure = 0;
#endif

static void aic_rt_tls_limits_init(void) {
    aic_rt_tls_table_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_TLS_HANDLES",
        AIC_RT_SLOT_MAX,
        1,
        AIC_RT_SLOT_MAX
    );
    aic_rt_tls_async_op_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_TLS_ASYNC_OPS",
        AIC_RT_TLS_ASYNC_OP_CAP,
        1,
        AIC_RT_TLS_ASYNC_OP_CAP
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
    aic_rt_socket_t fd = net_slot->fd;
    if (!aic_rt_net_socket_give_away(net_slot)) {
        /* Another thread closed the socket during the handshake. */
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
    aic_rt_kept_init(&slot->kept);
    int64_t handle = aic_rt_slot_open(slot);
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

static void aic_rt_tls_async_op_leave(AicTlsAsyncOp** op_ptr) {
    AicTlsAsyncOp* op = *op_ptr;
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
    aic_rt_slot_put(&aic_rt_tls_async_ops, op);
}

/* `id` is the number that the program has. */
#define AIC_RT_USE_TLS_OP(op, id) \
    AicTlsAsyncOp* op AIC_RT_ON_EXIT(aic_rt_tls_async_op_leave) = \
        (AicTlsAsyncOp*)aic_rt_slot_enter(&aic_rt_tls_async_ops, aic_rt_tls_op_handle(id))

static int64_t aic_rt_tls_op_handle(int64_t id) {
    return id > AIC_RT_TLS_OP_MARK ? id - AIC_RT_TLS_OP_MARK : 0;
}

/* The id of the open operation in the slot with this index, or 0. */
static int64_t aic_rt_tls_op_id_at(int64_t index) {
    int64_t handle = aic_rt_slot_handle_at(&aic_rt_tls_async_ops, index);
    return handle == 0 ? 0 : handle + AIC_RT_TLS_OP_MARK;
}

/* How long a wait can miss that another thread cancelled the operation or
 * closed the stream. */
#define AIC_RT_TLS_WAIT_SLICE_MS 25

/* Ends an operation that has no result yet. The caller holds `op->mutex`. */
static void aic_rt_tls_async_cancel_locked(AicTlsAsyncOp* op) {
    op->err_code = 9;
    op->done = 1;
    pthread_cond_broadcast(&op->cond);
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
        if (is_write && *out_error != 0) {
            /* OpenSSL gives the reason only once. */
            if (slot->write_error == 0) {
                slot->write_error = *out_error;
            }
            *out_error = slot->write_error;
        }
    } else if (!is_write) {
        slot->kept.next_pos += rc;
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

/* Why the caller must stop to wait: an error code, or 0. `op` is the operation
 * that the caller runs, or NULL. */
static int64_t aic_rt_tls_stop_reason(AicTlsSlot* slot, AicTlsAsyncOp* op, int64_t deadline_ms) {
    if (op != NULL) {
        if (pthread_mutex_lock(&op->mutex) != 0) {
            return 7;
        }
        int64_t err = op->done ? op->err_code : 0;
        pthread_mutex_unlock(&op->mutex);
        if (err != 0) {
            return err;
        }
    }
    if (aic_rt_slot_is_closing(slot)) {
        return 6;
    }
    return aic_rt_net_time_left(deadline_ms) == 0 ? 8 : 0;
}

/* Waits until the socket is ready or the caller must stop. A receive also goes on when
 * bytes went back into the stream: `seen` is the number that it saw there. It is NULL for
 * a send. */
static int64_t aic_rt_tls_wait_ready(
    AicTlsSlot* slot,
    AicTlsAsyncOp* op,
    const size_t* seen,
    int want_read,
    int64_t deadline_ms
) {
    for (;;) {
        int64_t stop = aic_rt_tls_stop_reason(slot, op, deadline_ms);
        if (stop != 0) {
            return stop;
        }
        if (seen != NULL && atomic_load(&slot->kept.len) != *seen) {
            return 0;
        }
        int64_t left = aic_rt_net_time_left(deadline_ms);
        int64_t waited = aic_rt_net_wait_fd(
            slot->fd,
            want_read,
            left > AIC_RT_TLS_WAIT_SLICE_MS ? AIC_RT_TLS_WAIT_SLICE_MS : left
        );
        if (waited != 4) {
            return aic_rt_tls_map_net_error(waited);
        }
    }
}

/* OpenSSL must finish one message before the next one starts, so a second
 * sender waits for its turn. */
static int64_t aic_rt_tls_write_begin(AicTlsSlot* slot, AicTlsAsyncOp* op, int64_t deadline_ms) {
    for (;;) {
        if (pthread_mutex_lock(&slot->mutex) != 0) {
            return 7;
        }
        int busy = slot->writing;
        slot->writing = 1;
        pthread_mutex_unlock(&slot->mutex);
        if (!busy) {
            return 0;
        }
        int64_t stop = aic_rt_tls_stop_reason(slot, op, deadline_ms);
        if (stop != 0) {
            return stop;
        }
        aic_rt_slot_lock_wait(128);
    }
}

static void aic_rt_tls_write_end(AicTlsSlot* slot) {
    if (pthread_mutex_lock(&slot->mutex) == 0) {
        slot->writing = 0;
        pthread_mutex_unlock(&slot->mutex);
    }
}
#endif

/* `timeout_ms` below 0 means no timeout. `*out_sent` is right after an error
 * too. */
static int64_t aic_rt_tls_send_all(
    AicTlsAsyncOp* op,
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
    (void)op;
    (void)payload_ptr;
    (void)payload_len;
    (void)timeout_ms;
    return 5;
#else
    int64_t deadline_ms = timeout_ms < 0 ? INT64_MAX : aic_rt_net_deadline(timeout_ms);
    int64_t err = aic_rt_tls_write_begin(slot, op, deadline_ms);
    if (err != 0) {
        return err;
    }
    while (err == 0 && *out_sent < payload_len) {
        int64_t remaining = payload_len - *out_sent;
        int want_read = 0;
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
            err = aic_rt_tls_wait_ready(slot, op, NULL, want_read, deadline_ms);
        }
    }
    aic_rt_tls_write_end(slot);
    return err;
#endif
}

/* With an operation, the text goes to `op->out_string_ptr` and the operation is done
 * together with the read. So a cancel comes before the read, and the data stays in
 * the stream, or it comes too late. */
static int64_t aic_rt_tls_recv_some(
    AicTlsAsyncOp* op,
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
    (void)op;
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
    size_t nothing = 0;
    for (;;) {
        /* Reads before it waits: another reader can have moved the data from the
         * socket into the SSL object. */
        int want_read = 1;
        int64_t err = 0;
        int rc = 0;
        if (op != NULL) {
            pthread_mutex_lock(&op->mutex);
            err = op->done ? op->err_code : 0;
        }
        if (err == 0) {
            rc = aic_rt_tls_io(
                slot,
                buffer,
                (int)cap,
                out_pos,
                &want_read,
                &err
            );
        }
        if (rc > 0) {
            buffer[(size_t)rc] = '\0';
            *out_ptr = buffer;
            *out_len = rc;
        }
        if (op != NULL) {
            op->done |= rc > 0;
            pthread_mutex_unlock(&op->mutex);
        }
        if (rc > 0) {
            return 0;
        }
        if (err == 0) {
            err = aic_rt_tls_wait_ready(slot, op, &nothing, want_read, deadline_ms);
        }
        if (err != 0) {
            free(buffer);
            return err;
        }
    }
#endif
}

static void aic_rt_tls_async_thread_ends(atomic_int** threads) {
    (void)atomic_fetch_sub(*threads, 1);
}

/* The submitting thread entered the operation for this worker. */
static int aic_rt_tls_async_work(AicTlsAsyncOp* raw, AicIdleWorker* worker) {
    /* Runs last, when the thread holds nothing any more. */
    atomic_int* threads AIC_RT_ON_EXIT(aic_rt_tls_async_thread_ends) = &aic_rt_tls_async_threads;
    (void)threads;
    AicTlsAsyncOp* op AIC_RT_ON_EXIT(aic_rt_tls_async_op_leave) = raw;
    int64_t err = 0;
    int64_t sent = 0;
    if (op->op_kind == AIC_RT_TLS_ASYNC_OP_SEND) {
        err = aic_rt_tls_send_all(
            op,
            op->tls_handle,
            op->payload_ptr,
            op->payload_len,
            op->timeout_ms,
            &sent
        );
    } else {
        err = aic_rt_tls_recv_some(
            op,
            op->tls_handle,
            op->max_bytes,
            op->timeout_ms,
            &op->out_string_ptr,
            &op->out_string_len,
            &op->out_int
        );
    }
    pthread_mutex_lock(&op->mutex);
    if (!op->done) {
        op->err_code = err;
        op->out_int = sent;
        op->done = 1;
    }
    int keep = aic_rt_worker_offer(&aic_rt_tls_workers, worker, op->worker_generation);
    op->worker_running = 0;
    pthread_cond_broadcast(&op->cond);
    if (op->abandoned) {
        (void)aic_rt_slot_end(op);
    }
    pthread_mutex_unlock(&op->mutex);
    return keep;
}

static void* aic_rt_tls_async_worker_main(void* raw) {
    AicIdleWorker worker = {.wake = PTHREAD_COND_INITIALIZER};
    AicTlsAsyncOp* op = (AicTlsAsyncOp*)raw;
    while (op != NULL) {
        uint64_t generation = op->worker_generation;
        if (!aic_rt_tls_async_work(op, &worker)) {
            break;
        }
        op = (AicTlsAsyncOp*)aic_rt_worker_next(&aic_rt_tls_workers, &worker, generation);
    }
    pthread_cond_destroy(&worker.wake);
    return NULL;
}

/* A slot for a new operation, or NULL. The thread of a receive that was cancelled gives
 * its slot back when it sees that, so a full table can have a free slot soon. */
static AicTlsAsyncOp* aic_rt_tls_async_take_slot(void) {
    for (int waited_ms = 0;; ++waited_ms) {
        AicTlsAsyncOp* op =
            (AicTlsAsyncOp*)aic_rt_slot_take(&aic_rt_tls_async_ops, aic_rt_tls_async_op_limit);
        if (op != NULL || waited_ms >= 4 * AIC_RT_TLS_WAIT_SLICE_MS) {
            return op;
        }
        int64_t open = 0;
        for (int64_t i = 0; i < aic_rt_slot_table_len(&aic_rt_tls_async_ops); ++i) {
            open += aic_rt_tls_op_id_at(i) != 0;
        }
        if (open >= aic_rt_tls_async_op_limit) {
            return NULL;
        }
        aic_rt_time_sleep_ms(1);
    }
}

/* `payload` belongs to the operation, or is released here on failure. */
static int64_t aic_rt_tls_async_submit(
    int op_kind,
    int64_t tls_handle,
    int64_t max_bytes,
    int64_t timeout_ms,
    char* payload,
    int64_t payload_len,
    int64_t* out_op
) {
    AicTlsAsyncOp* op = aic_rt_tls_async_take_slot();
    if (op == NULL) {
        free(payload);
        return 8;
    }
    int has_mutex = pthread_mutex_init(&op->mutex, NULL) == 0;
    if (!has_mutex || pthread_cond_init(&op->cond, NULL) != 0) {
        if (has_mutex) {
            pthread_mutex_destroy(&op->mutex);
        }
        aic_rt_slot_put(&aic_rt_tls_async_ops, op);
        free(payload);
        return 7;
    }
    atomic_store(&op->owned_slot.owners, 1);
    op->done = 0;
    op->claimed = 0;
    op->abandoned = 0;
    op->worker_running = 1;
    op->op_kind = op_kind;
    op->tls_handle = tls_handle;
    op->max_bytes = max_bytes;
    op->timeout_ms = timeout_ms;
    op->payload_ptr = payload;
    op->payload_len = payload_len;
    op->err_code = 0;
    op->out_int = 0;
    op->out_string_ptr = NULL;
    op->out_string_len = 0;

    int64_t op_id = aic_rt_slot_open(op) + AIC_RT_TLS_OP_MARK;
    AIC_RT_USE_TLS_OP(for_worker, op_id);
    (void)atomic_fetch_add(&aic_rt_tls_async_threads, 1);
    if (!aic_rt_worker_reuse(&aic_rt_tls_workers, for_worker, &op->worker_generation)) {
        pthread_t worker;
        if (pthread_create(&worker, NULL, aic_rt_tls_async_worker_main, for_worker) != 0) {
            (void)atomic_fetch_sub(&aic_rt_tls_async_threads, 1);
            (void)aic_rt_slot_end(op);
            return 7;
        }
        (void)pthread_detach(worker);
    }
    for_worker = NULL;
    if (out_op != NULL) {
        *out_op = op_id;
    }
    return 0;
}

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
    return aic_rt_tls_async_submit(
        AIC_RT_TLS_ASYNC_OP_SEND,
        tls_handle,
        0,
        timeout_ms,
        payload,
        payload_len,
        out_op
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
    return aic_rt_tls_async_submit(
        AIC_RT_TLS_ASYNC_OP_RECV,
        tls_handle,
        max_bytes,
        timeout_ms,
        NULL,
        0,
        out_op
    );
}

/* See aic_rt_net_async_abandon. The thread of a receive ends soon after this. */
static void aic_rt_tls_async_abandon(AicTlsAsyncOp* op) {
    int is_receive = op->op_kind == AIC_RT_TLS_ASYNC_OP_RECV;
    int has_text = 0;
    pthread_mutex_lock(&op->mutex);
    op->abandoned = 1;
    int is_over = !op->claimed && (op->done || is_receive);
    if (is_over) {
        op->claimed = 1;
        if (!op->done) {
            aic_rt_tls_async_cancel_locked(op);
        }
        has_text = is_receive && op->err_code == 0;
        (void)aic_rt_slot_end(op);
    }
    pthread_mutex_unlock(&op->mutex);
    if (has_text) {
        AIC_RT_USE_TLS(slot, op->tls_handle);
        if (slot != NULL) {
            pthread_mutex_lock(&slot->mutex);
            aic_rt_kept_put(
                &slot->kept, op->out_int, op->out_string_ptr, (size_t)op->out_string_len
            );
            pthread_mutex_unlock(&slot->mutex);
        }
    }
}

/* A copy of an `AsyncIntOp` or `AsyncStringOp`. */
void aic_rt_async_op_retain(int64_t id) {
    if (id < AIC_RT_TLS_OP_MARK) {
        aic_rt_net_async_op_retain(id);
        return;
    }
    AIC_RT_USE_TLS_OP(op, id);
    if (op != NULL) {
        aic_rt_count(AIC_RT_OP_RETAIN_OWNER, 1);
        (void)atomic_fetch_add_explicit(&op->owned_slot.owners, 1, memory_order_relaxed);
    }
}

/* An `AsyncIntOp` or `AsyncStringOp` goes away. */
int64_t aic_rt_async_op_end(int64_t id) {
    if (id < AIC_RT_TLS_OP_MARK) {
        aic_rt_net_async_op_end(id);
        return 0;
    }
    AIC_RT_USE_TLS_OP(op, id);
    if (op != NULL && atomic_fetch_sub(&op->owned_slot.owners, 1) == 1) {
        aic_rt_tls_async_abandon(op);
    }
    return 0;
}

/* Takes the result of an operation and closes its handle. `op_kind` says which
 * result the caller expects. With `timeout_ms` below 0 it does not wait: it
 * returns -1 while the worker runs. */
static int64_t aic_rt_tls_async_take_result(
    int64_t op_handle,
    int op_kind,
    int64_t timeout_ms,
    int64_t* out_value,
    char** out_ptr,
    int64_t* out_len
) {
    AIC_RT_USE_TLS_OP(op, op_handle);
    if (op == NULL) {
        return 5;
    }
    if (pthread_mutex_lock(&op->mutex) != 0) {
        return 7;
    }
    if (op->op_kind != op_kind || op->claimed || op->abandoned) {
        pthread_mutex_unlock(&op->mutex);
        return 5;
    }
    if (timeout_ms < 0) {
        if (!op->done || op->worker_running) {
            pthread_mutex_unlock(&op->mutex);
            return -1;
        }
        op->claimed = 1;
    } else {
        op->claimed = 1;
        struct timespec deadline;
        int wait_rc = aic_rt_net_async_make_deadline(timeout_ms, &deadline);
        while (wait_rc == 0 && (!op->done || op->worker_running)) {
            wait_rc = pthread_cond_timedwait(&op->cond, &op->mutex, &deadline);
        }
        if (!op->done || op->worker_running) {
            op->claimed = 0;
            int abandoned = op->abandoned;
            pthread_mutex_unlock(&op->mutex);
            if (abandoned) {
                aic_rt_tls_async_abandon(op);
            }
            return wait_rc == ETIMEDOUT ? 8 : 7;
        }
    }

    int64_t err = op->err_code;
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
    /* The worker is at its end. When this call returns, the slot is free. */
    (void)aic_rt_slot_end(op);
    aic_rt_slot_wait_alone(op);
    return err;
}

int64_t aic_rt_tls_async_wait_int(int64_t op_handle, int64_t timeout_ms, int64_t* out_value) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_wait_int", 2);
    if (out_value != NULL) {
        *out_value = 0;
    }
    if (timeout_ms < 0) {
        return 5;
    }
    return aic_rt_tls_async_take_result(
        op_handle,
        AIC_RT_TLS_ASYNC_OP_SEND,
        timeout_ms,
        out_value,
        NULL,
        NULL
    );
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
    return aic_rt_tls_async_take_result(
        op_handle,
        AIC_RT_TLS_ASYNC_OP_RECV,
        timeout_ms,
        NULL,
        out_ptr,
        out_len
    );
}

int64_t aic_rt_tls_async_cancel(int64_t op_handle, int64_t* out_cancelled) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_cancel", 2);
    if (out_cancelled != NULL) {
        *out_cancelled = 0;
    }
    AIC_RT_USE_TLS_OP(op, op_handle);
    if (op == NULL) {
        return 5;
    }
    if (pthread_mutex_lock(&op->mutex) != 0) {
        return 7;
    }
    if (!op->done) {
        aic_rt_tls_async_cancel_locked(op);
        if (out_cancelled != NULL) {
            *out_cancelled = 1;
        }
    }
    pthread_mutex_unlock(&op->mutex);
    return 0;
}

int64_t aic_rt_tls_async_shutdown(void) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_shutdown", 2);
    for (int64_t i = 0; i < aic_rt_slot_table_len(&aic_rt_tls_async_ops); ++i) {
        AIC_RT_USE_TLS_OP(op, aic_rt_tls_op_id_at(i));
        if (op == NULL || pthread_mutex_lock(&op->mutex) != 0) {
            continue;
        }
        int64_t interrupt_handle = 0;
        if (!op->done) {
            interrupt_handle = op->tls_handle;
            aic_rt_tls_async_cancel_locked(op);
        }
        int unused = !op->claimed && !op->worker_running;
        if (unused) {
            op->claimed = 1;
        }
        pthread_mutex_unlock(&op->mutex);
        if (unused) {
            (void)aic_rt_slot_end(op);
        }
        AIC_RT_USE_TLS(stream, interrupt_handle);
        if (stream != NULL) {
            aic_rt_net_wake_users(stream->fd);
        }
    }
    aic_rt_workers_retire(&aic_rt_tls_workers);
    return 0;
}

int64_t aic_rt_tls_async_pressure(
    int64_t* out_active_ops,
    int64_t* out_queue_depth,
    int64_t* out_op_limit,
    int64_t* out_queue_limit
) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_pressure", 2);
    aic_rt_tls_limits_ensure();
    int64_t active_ops = 0;
    int64_t occupied_ops = 0;
    for (int64_t i = 0; i < aic_rt_slot_table_len(&aic_rt_tls_async_ops); ++i) {
        AIC_RT_USE_TLS_OP(op, aic_rt_tls_op_id_at(i));
        if (op == NULL || pthread_mutex_lock(&op->mutex) != 0) {
            continue;
        }
        occupied_ops += 1;
        active_ops += !op->done;
        pthread_mutex_unlock(&op->mutex);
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
        int64_t waited = aic_rt_net_wait_open(net_slot, net_slot->fd, want_read, left);
        if (waited != 0) {
            return aic_rt_tls_map_net_error(waited);
        }
    }
}
#endif

#if AIC_RT_TLS_OPENSSL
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
    int64_t err = aic_rt_tls_send_all(NULL, tls_handle, payload_ptr, payload_len, -1, &sent);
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
        aic_rt_tls_send_all(NULL, tls_handle, payload_ptr, payload_len, timeout_ms, &sent);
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
        aic_rt_tls_recv_some(NULL, tls_handle, max_bytes, timeout_ms, &text, &text_len, &pos);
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
            aic_rt_kept_put(&slot->kept, pos, bytes, rc > 0 ? (size_t)rc : 0);
        }
        size_t seen = atomic_load(&slot->kept.len);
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
            err = aic_rt_tls_wait_ready(slot, NULL, &seen, want_read, deadline_ms);
        }
        if (err != 0) {
            return err;
        }
    }
#endif
}

int64_t aic_rt_tls_close(int64_t tls_handle) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_close", 2);
    AicTlsSlot* slot = (AicTlsSlot*)aic_rt_slot_close(&aic_rt_tls_streams, tls_handle);
    if (slot == NULL) {
        return aic_rt_tls_handle_error(tls_handle);
    }
    if (!aic_rt_slot_is_shared(slot)) {
        /* No other thread waits, so the last message to the peer may block. */
        (void)aic_rt_net_set_nonblocking_state(slot->fd, 0);
    }
#if AIC_RT_TLS_OPENSSL
    if (pthread_mutex_lock(&slot->mutex) == 0) {
        AIC_RT_TLS_NO_SIGPIPE();
        (void)SSL_shutdown(slot->ssl);
        pthread_mutex_unlock(&slot->mutex);
    }
#endif
    /* The other threads see the close at their next look, see
     * aic_rt_tls_wait_ready. */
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

#define AIC_RT_ASYNC_POLL_SLICE_MS 5

int64_t aic_rt_net_async_poll_int_once(int64_t op_handle, int64_t* out_value) {
    AIC_RT_SANDBOX_BLOCK_NET("async_poll_int_once", 2);
    aic_rt_net_async_limits_ensure();
    if (out_value != NULL) {
        *out_value = 0;
    }
    return aic_rt_net_async_take_result(op_handle, 0, -1, out_value, NULL, NULL);
}

int64_t aic_rt_net_async_poll_string_once(int64_t op_handle, char** out_ptr, int64_t* out_len) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("async_poll_string_once", 2);
    aic_rt_net_async_limits_ensure();
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    return aic_rt_net_async_take_result(op_handle, 1, -1, NULL, out_ptr, out_len);
}

int64_t aic_rt_tls_async_poll_int_once(int64_t op_handle, int64_t* out_value) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_poll_int_once", 2);
    aic_rt_tls_limits_ensure();
    if (out_value != NULL) {
        *out_value = 0;
    }
    return aic_rt_tls_async_take_result(op_handle, AIC_RT_TLS_ASYNC_OP_SEND, -1, out_value, NULL, NULL);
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
    return aic_rt_tls_async_take_result(op_handle, AIC_RT_TLS_ASYNC_OP_RECV, -1, NULL, out_ptr, out_len);
}

/* Waits for an operation of `std.net` or `std.tls` until it ends. */
static int64_t aic_rt_async_wait_for_end(
    int64_t op_handle,
    int64_t* out_value,
    char** out_ptr,
    int64_t* out_len
) {
    int is_tls = op_handle > AIC_RT_TLS_OP_MARK;
    int64_t timeout = is_tls ? 8 : 4;
    int64_t not_found = is_tls ? 5 : 1;
    int saw_timeout = 0;
    for (;;) {
        int64_t err;
        if (out_ptr != NULL) {
            err = (is_tls ? aic_rt_tls_async_wait_string : aic_rt_net_async_wait_string)(
                op_handle, AIC_RT_ASYNC_POLL_SLICE_MS, out_ptr, out_len
            );
        } else {
            err = (is_tls ? aic_rt_tls_async_wait_int : aic_rt_net_async_wait_int)(
                op_handle, AIC_RT_ASYNC_POLL_SLICE_MS, out_value
            );
        }
        if (err == timeout) {
            saw_timeout = 1;
            aic_rt_time_sleep_ms(1);
            continue;
        }
        /* The time of the operation itself was over: that wait ended it. */
        return err == not_found && saw_timeout ? timeout : err;
    }
}

int64_t aic_rt_async_poll_int(int64_t op_handle, int64_t* out_value) {
    return aic_rt_async_wait_for_end(op_handle, out_value, NULL, NULL);
}

int64_t aic_rt_async_poll_string(int64_t op_handle, char** out_ptr, int64_t* out_len) {
    return aic_rt_async_wait_for_end(op_handle, NULL, out_ptr, out_len);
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
