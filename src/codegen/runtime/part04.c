
int64_t aic_rt_conc_mutex_unlock(int64_t handle, int64_t value) {
    AicConcMutexSlot* slot = aic_rt_conc_get_mutex(handle);
    if (slot == NULL) {
        return 1;
    }
    int lock_rc = pthread_mutex_lock(&slot->mutex);
    if (lock_rc != 0) {
        return aic_rt_conc_map_errno(lock_rc);
    }
    if (slot->closed) {
        pthread_mutex_unlock(&slot->mutex);
        return 6;
    }
    if (!slot->locked) {
        pthread_mutex_unlock(&slot->mutex);
        return 4;
    }
    slot->value = value;
    slot->locked = 0;
    pthread_cond_signal(&slot->cond);
    pthread_mutex_unlock(&slot->mutex);
    return 0;
}

int64_t aic_rt_conc_mutex_close(int64_t handle) {
    AicConcMutexSlot* slot = aic_rt_conc_get_mutex(handle);
    if (slot == NULL) {
        return 1;
    }
    int lock_rc = pthread_mutex_lock(&slot->mutex);
    if (lock_rc != 0) {
        return aic_rt_conc_map_errno(lock_rc);
    }
    slot->closed = 1;
    slot->locked = 0;
    pthread_cond_broadcast(&slot->cond);
    pthread_mutex_unlock(&slot->mutex);
    return 0;
}

int64_t aic_rt_conc_rwlock_int(int64_t initial, int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }

    int64_t slot_index = -1;
    for (int64_t i = 0; i < AIC_RT_CONC_RWLOCK_CAP; ++i) {
        if (!aic_rt_conc_rwlocks[i].active) {
            slot_index = i;
            break;
        }
    }
    if (slot_index < 0) {
        return 7;
    }

    AicConcRwLockSlot* slot = &aic_rt_conc_rwlocks[slot_index];
    memset(slot, 0, sizeof(*slot));
    if (pthread_rwlock_init(&slot->rwlock, NULL) != 0) {
        memset(slot, 0, sizeof(*slot));
        return 7;
    }
    if (pthread_mutex_init(&slot->meta_mutex, NULL) != 0) {
        pthread_rwlock_destroy(&slot->rwlock);
        memset(slot, 0, sizeof(*slot));
        return 7;
    }
    slot->active = 1;
    slot->closed = 0;
    slot->write_locked = 0;
    slot->value = initial;
    if (out_handle != NULL) {
        *out_handle = slot_index + 1;
    }
    return 0;
}

int64_t aic_rt_conc_rwlock_read(int64_t handle, int64_t timeout_ms, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    if (timeout_ms < 0) {
        return 4;
    }
    AicConcRwLockSlot* slot = aic_rt_conc_get_rwlock(handle);
    if (slot == NULL) {
        return 1;
    }

    int64_t started_ms = aic_rt_time_monotonic_ms();
    if (started_ms < 0) {
        started_ms = 0;
    }
    for (;;) {
        int try_rc = pthread_rwlock_tryrdlock(&slot->rwlock);
        if (try_rc == 0) {
            break;
        }
#if defined(EBUSY) && defined(EAGAIN)
        if (try_rc == EBUSY || try_rc == EAGAIN) {
#elif defined(EBUSY)
        if (try_rc == EBUSY) {
#elif defined(EAGAIN)
        if (try_rc == EAGAIN) {
#else
        if (0) {
#endif
            if (timeout_ms == 0) {
                return 2;
            }
            int64_t now_ms = aic_rt_time_monotonic_ms();
            if (now_ms < 0) {
                now_ms = started_ms;
            }
            if (now_ms - started_ms >= timeout_ms) {
                return 2;
            }
            aic_rt_time_sleep_ms(1);
            continue;
        }
        return aic_rt_conc_map_errno(try_rc);
    }

    int meta_lock_rc = pthread_mutex_lock(&slot->meta_mutex);
    if (meta_lock_rc != 0) {
        pthread_rwlock_unlock(&slot->rwlock);
        return aic_rt_conc_map_errno(meta_lock_rc);
    }
    if (slot->closed) {
        pthread_mutex_unlock(&slot->meta_mutex);
        pthread_rwlock_unlock(&slot->rwlock);
        return 6;
    }
    int64_t payload_id = slot->value;
    pthread_mutex_unlock(&slot->meta_mutex);

    int64_t cloned_payload_id = 0;
    int64_t clone_rc = aic_rt_conc_payload_clone_internal(payload_id, &cloned_payload_id);
    pthread_rwlock_unlock(&slot->rwlock);
    if (clone_rc != 0) {
        return clone_rc;
    }
    if (out_value != NULL) {
        *out_value = cloned_payload_id;
    }
    return 0;
}

int64_t aic_rt_conc_rwlock_write_lock(int64_t handle, int64_t timeout_ms, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    if (timeout_ms < 0) {
        return 4;
    }
    AicConcRwLockSlot* slot = aic_rt_conc_get_rwlock(handle);
    if (slot == NULL) {
        return 1;
    }

    int64_t started_ms = aic_rt_time_monotonic_ms();
    if (started_ms < 0) {
        started_ms = 0;
    }
    for (;;) {
        int try_rc = pthread_rwlock_trywrlock(&slot->rwlock);
        if (try_rc == 0) {
            break;
        }
#if defined(EBUSY) && defined(EAGAIN)
        if (try_rc == EBUSY || try_rc == EAGAIN) {
#elif defined(EBUSY)
        if (try_rc == EBUSY) {
#elif defined(EAGAIN)
        if (try_rc == EAGAIN) {
#else
        if (0) {
#endif
            if (timeout_ms == 0) {
                return 2;
            }
            int64_t now_ms = aic_rt_time_monotonic_ms();
            if (now_ms < 0) {
                now_ms = started_ms;
            }
            if (now_ms - started_ms >= timeout_ms) {
                return 2;
            }
            aic_rt_time_sleep_ms(1);
            continue;
        }
        return aic_rt_conc_map_errno(try_rc);
    }

    int meta_lock_rc = pthread_mutex_lock(&slot->meta_mutex);
    if (meta_lock_rc != 0) {
        pthread_rwlock_unlock(&slot->rwlock);
        return aic_rt_conc_map_errno(meta_lock_rc);
    }
    if (slot->closed) {
        pthread_mutex_unlock(&slot->meta_mutex);
        pthread_rwlock_unlock(&slot->rwlock);
        return 6;
    }
    slot->write_locked = 1;
    int64_t payload_id = slot->value;
    pthread_mutex_unlock(&slot->meta_mutex);
    if (out_value != NULL) {
        *out_value = payload_id;
    }
    return 0;
}

int64_t aic_rt_conc_rwlock_write_unlock(int64_t handle, int64_t value) {
    AicConcRwLockSlot* slot = aic_rt_conc_get_rwlock(handle);
    if (slot == NULL) {
        return 1;
    }

    int meta_lock_rc = pthread_mutex_lock(&slot->meta_mutex);
    if (meta_lock_rc != 0) {
        return aic_rt_conc_map_errno(meta_lock_rc);
    }
    if (!slot->write_locked) {
        pthread_mutex_unlock(&slot->meta_mutex);
        return 4;
    }
    slot->value = value;
    slot->write_locked = 0;
    pthread_mutex_unlock(&slot->meta_mutex);

    int unlock_rc = pthread_rwlock_unlock(&slot->rwlock);
    if (unlock_rc != 0) {
        return aic_rt_conc_map_errno(unlock_rc);
    }
    return 0;
}

int64_t aic_rt_conc_rwlock_close(int64_t handle) {
    AicConcRwLockSlot* slot = aic_rt_conc_get_rwlock(handle);
    if (slot == NULL) {
        return 1;
    }
    int meta_lock_rc = pthread_mutex_lock(&slot->meta_mutex);
    if (meta_lock_rc != 0) {
        return aic_rt_conc_map_errno(meta_lock_rc);
    }
    slot->closed = 1;
    pthread_mutex_unlock(&slot->meta_mutex);
    return 0;
}

/* std hands the resource out as a plain id (`Mutex[T]`, `Sender[T]`, ...): it has
 * no owner that closes it, and it may stay open until the program ends. */
void aic_rt_handle_detach(int64_t handle, AicRtCloseFn close_fn) {
    if (close_fn == aic_rt_conc_close_channel) {
        AicConcChannelSlot* slot = NULL;
        int lock_rc = 0;
        if (aic_rt_conc_channel_lock(handle, &slot, &lock_rc) == AIC_RT_CONC_CHANNEL_LIVE) {
            slot->detached = 1;
            aic_rt_conc_channel_unlock(slot);
        }
    } else if (close_fn == aic_rt_conc_mutex_close) {
        AicConcMutexSlot* slot = aic_rt_conc_get_mutex(handle);
        if (slot != NULL) {
            slot->detached = 1;
        }
    } else if (close_fn == aic_rt_conc_rwlock_close) {
        AicConcRwLockSlot* slot = aic_rt_conc_get_rwlock(handle);
        if (slot != NULL) {
            slot->detached = 1;
        }
    }
}

/* Stores the counted block `block`, whose first `len` bytes are the payload.
 * The payload table owns it, or it is released here when there is no slot. */
int64_t aic_rt_conc_payload_store_block(void* block, int64_t len, int64_t* out_payload_id) {
    if (out_payload_id != NULL) {
        *out_payload_id = 0;
    }
    if (block == NULL) {
        return 7;
    }

    int lock_rc = pthread_mutex_lock(&aic_rt_conc_payload_mutex);
    if (lock_rc != 0) {
        aic_rt_box_release(block);
        return aic_rt_conc_map_errno(lock_rc);
    }
    for (int64_t i = 0; i < AIC_RT_CONC_PAYLOAD_CAP; ++i) {
        AicConcPayloadSlot* slot = &aic_rt_conc_payloads[i];
        if (slot->active) {
            continue;
        }
        slot->active = 1;
        slot->ptr = (char*)block;
        slot->len = len;
        pthread_mutex_unlock(&aic_rt_conc_payload_mutex);
        if (out_payload_id != NULL) {
            *out_payload_id = i + 1;
        }
        return 0;
    }
    pthread_mutex_unlock(&aic_rt_conc_payload_mutex);
    aic_rt_box_release(block);
    return 7;
}

int64_t aic_rt_conc_payload_store(
    const char* payload_ptr,
    int64_t payload_len,
    int64_t payload_cap,
    int64_t* out_payload_id
) {
    (void)payload_cap;
    if (out_payload_id != NULL) {
        *out_payload_id = 0;
    }
    if (payload_ptr == NULL || payload_len < 0) {
        return 4;
    }
    if ((uint64_t)payload_len > SIZE_MAX - 1UL) {
        return 4;
    }
    return aic_rt_conc_payload_store_block(
        aic_rt_string_clone(payload_ptr, payload_len),
        payload_len,
        out_payload_id
    );
}

int64_t aic_rt_conc_payload_take(int64_t payload_id, char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (payload_id <= 0 || payload_id > AIC_RT_CONC_PAYLOAD_CAP) {
        return 1;
    }

    int lock_rc = pthread_mutex_lock(&aic_rt_conc_payload_mutex);
    if (lock_rc != 0) {
        return aic_rt_conc_map_errno(lock_rc);
    }

    AicConcPayloadSlot* slot = &aic_rt_conc_payloads[payload_id - 1];
    if (!slot->active || slot->ptr == NULL) {
        pthread_mutex_unlock(&aic_rt_conc_payload_mutex);
        return 1;
    }

    if (out_ptr != NULL) {
        *out_ptr = slot->ptr;
    }
    if (out_len != NULL) {
        *out_len = slot->len;
    }
    slot->active = 0;
    slot->ptr = NULL;
    slot->len = 0;

    pthread_mutex_unlock(&aic_rt_conc_payload_mutex);
    return 0;
}

int64_t aic_rt_conc_payload_drop(int64_t payload_id, int64_t* out_dropped) {
    if (out_dropped != NULL) {
        *out_dropped = 0;
    }
    if (payload_id <= 0 || payload_id > AIC_RT_CONC_PAYLOAD_CAP) {
        return 1;
    }

    int lock_rc = pthread_mutex_lock(&aic_rt_conc_payload_mutex);
    if (lock_rc != 0) {
        return aic_rt_conc_map_errno(lock_rc);
    }

    char* dropped = NULL;
    AicConcPayloadSlot* slot = &aic_rt_conc_payloads[payload_id - 1];
    if (slot->active && slot->ptr != NULL) {
        dropped = slot->ptr;
        slot->ptr = NULL;
        slot->len = 0;
        slot->active = 0;
        if (out_dropped != NULL) {
            *out_dropped = 1;
        }
    }

    pthread_mutex_unlock(&aic_rt_conc_payload_mutex);
    aic_rt_box_release(dropped);
    return 0;
}

/* Puts the counted block `block`, whose first `len` bytes are the value, under
 * a new shared handle. The handle owns it, or it is released here on failure. */
int64_t aic_rt_conc_arc_new_block(void* block, int64_t len, int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    if (block == NULL) {
        return 7;
    }

    int lock_rc = pthread_mutex_lock(&aic_rt_conc_arc_mutex);
    if (lock_rc != 0) {
        aic_rt_box_release(block);
        return aic_rt_conc_map_errno(lock_rc);
    }
    for (int64_t i = 0; i < AIC_RT_CONC_ARC_CAP; ++i) {
        AicConcArcSlot* slot = &aic_rt_conc_arcs[i];
        if (slot->active) {
            continue;
        }
        slot->active = 1;
        atomic_store_explicit(&slot->ref_count, 1, memory_order_seq_cst);
        slot->payload_ptr = (char*)block;
        slot->payload_len = len;
        if (out_handle != NULL) {
            *out_handle = aic_rt_handle_make(i, slot->use);
        }
        pthread_mutex_unlock(&aic_rt_conc_arc_mutex);
        return 0;
    }
    pthread_mutex_unlock(&aic_rt_conc_arc_mutex);
    aic_rt_box_release(block);
    return 7;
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
    if (payload_ptr == NULL || payload_len < 0) {
        return 4;
    }
    if ((uint64_t)payload_len > SIZE_MAX - 1UL) {
        return 4;
    }
    return aic_rt_conc_arc_new_block(
        aic_rt_string_clone(payload_ptr, payload_len),
        payload_len,
        out_handle
    );
}

int64_t aic_rt_conc_arc_clone(int64_t handle, int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    int64_t index = aic_rt_handle_index(handle, AIC_RT_CONC_ARC_CAP);
    if (index < 0) {
        return 1;
    }

    int lock_rc = pthread_mutex_lock(&aic_rt_conc_arc_mutex);
    if (lock_rc != 0) {
        return aic_rt_conc_map_errno(lock_rc);
    }

    AicConcArcSlot* slot = &aic_rt_conc_arcs[index];
    if (!slot->active || !aic_rt_handle_is_current(handle, slot->use) ||
        slot->payload_ptr == NULL) {
        pthread_mutex_unlock(&aic_rt_conc_arc_mutex);
        return 1;
    }

    int64_t prev = atomic_fetch_add_explicit(&slot->ref_count, 1, memory_order_seq_cst);
    if (prev <= 0) {
        atomic_fetch_sub_explicit(&slot->ref_count, 1, memory_order_seq_cst);
        pthread_mutex_unlock(&aic_rt_conc_arc_mutex);
        return 1;
    }
    if (out_handle != NULL) {
        *out_handle = handle;
    }
    pthread_mutex_unlock(&aic_rt_conc_arc_mutex);
    return 0;
}

int64_t aic_rt_conc_arc_get(int64_t handle, char** out_ptr, int64_t* out_len) {
    if (out_ptr == NULL || out_len == NULL) {
        return 4;
    }
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    int64_t index = aic_rt_handle_index(handle, AIC_RT_CONC_ARC_CAP);
    if (index < 0) {
        return 1;
    }

    int lock_rc = pthread_mutex_lock(&aic_rt_conc_arc_mutex);
    if (lock_rc != 0) {
        return aic_rt_conc_map_errno(lock_rc);
    }

    AicConcArcSlot* slot = &aic_rt_conc_arcs[index];
    int64_t ref_count = atomic_load_explicit(&slot->ref_count, memory_order_seq_cst);
    if (!slot->active || !aic_rt_handle_is_current(handle, slot->use) || ref_count <= 0 ||
        slot->payload_ptr == NULL || slot->payload_len < 0) {
        pthread_mutex_unlock(&aic_rt_conc_arc_mutex);
        return 1;
    }

    char* copy = (char*)aic_rt_conc_block_clone(slot->payload_ptr, slot->payload_len);
    if (copy == NULL) {
        pthread_mutex_unlock(&aic_rt_conc_arc_mutex);
        return 7;
    }
    if (out_ptr != NULL) {
        *out_ptr = copy;
    }
    if (out_len != NULL) {
        *out_len = slot->payload_len;
    }
    pthread_mutex_unlock(&aic_rt_conc_arc_mutex);
    return 0;
}

int64_t aic_rt_conc_arc_strong_count(int64_t handle, int64_t* out_count) {
    if (out_count != NULL) {
        *out_count = 0;
    }
    int64_t index = aic_rt_handle_index(handle, AIC_RT_CONC_ARC_CAP);
    if (index < 0) {
        return 1;
    }

    int lock_rc = pthread_mutex_lock(&aic_rt_conc_arc_mutex);
    if (lock_rc != 0) {
        return aic_rt_conc_map_errno(lock_rc);
    }

    AicConcArcSlot* slot = &aic_rt_conc_arcs[index];
    int64_t ref_count = atomic_load_explicit(&slot->ref_count, memory_order_seq_cst);
    if (!slot->active || !aic_rt_handle_is_current(handle, slot->use) || ref_count <= 0) {
        pthread_mutex_unlock(&aic_rt_conc_arc_mutex);
        return 1;
    }
    if (out_count != NULL) {
        *out_count = ref_count;
    }
    pthread_mutex_unlock(&aic_rt_conc_arc_mutex);
    return 0;
}

int64_t aic_rt_conc_arc_release(int64_t handle) {
    int64_t index = aic_rt_handle_index(handle, AIC_RT_CONC_ARC_CAP);
    if (index < 0) {
        return 1;
    }

    char* payload_to_free = NULL;
    int lock_rc = pthread_mutex_lock(&aic_rt_conc_arc_mutex);
    if (lock_rc != 0) {
        return aic_rt_conc_map_errno(lock_rc);
    }

    AicConcArcSlot* slot = &aic_rt_conc_arcs[index];
    int64_t current = atomic_load_explicit(&slot->ref_count, memory_order_seq_cst);
    if (!slot->active || !aic_rt_handle_is_current(handle, slot->use) || current <= 0) {
        pthread_mutex_unlock(&aic_rt_conc_arc_mutex);
        return 1;
    }

    int64_t prev = atomic_fetch_sub_explicit(&slot->ref_count, 1, memory_order_seq_cst);
    if (prev <= 0) {
        atomic_fetch_add_explicit(&slot->ref_count, 1, memory_order_seq_cst);
        pthread_mutex_unlock(&aic_rt_conc_arc_mutex);
        return 1;
    }
    if (prev == 1) {
        payload_to_free = slot->payload_ptr;
        slot->active = 0;
        slot->use += 1;
        slot->payload_ptr = NULL;
        slot->payload_len = 0;
    }

    pthread_mutex_unlock(&aic_rt_conc_arc_mutex);
    if (payload_to_free != NULL) {
        aic_rt_box_release(payload_to_free);
    }
    return 0;
}

int64_t aic_rt_conc_atomic_int_new(int64_t initial, int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    for (int64_t i = 0; i < AIC_RT_CONC_ATOMIC_INT_CAP; ++i) {
        AicConcAtomicIntSlot* slot = &aic_rt_conc_atomic_ints[i];
        int expected = 0;
        if (atomic_compare_exchange_strong_explicit(
                &slot->active,
                &expected,
                1,
                memory_order_seq_cst,
                memory_order_seq_cst
            )) {
            atomic_store_explicit(&slot->value, initial, memory_order_seq_cst);
            if (out_handle != NULL) {
                *out_handle = i + 1;
            }
            return 0;
        }
    }
    return 7;
}

int64_t aic_rt_conc_atomic_int_load(int64_t handle, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    AicConcAtomicIntSlot* slot = aic_rt_conc_get_atomic_int(handle);
    if (slot == NULL) {
        return 1;
    }
    if (out_value != NULL) {
        *out_value = atomic_load_explicit(&slot->value, memory_order_seq_cst);
    }
    return 0;
}

int64_t aic_rt_conc_atomic_int_store(int64_t handle, int64_t value) {
    AicConcAtomicIntSlot* slot = aic_rt_conc_get_atomic_int(handle);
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
    AicConcAtomicIntSlot* slot = aic_rt_conc_get_atomic_int(handle);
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
    AicConcAtomicIntSlot* slot = aic_rt_conc_get_atomic_int(handle);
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
    AicConcAtomicIntSlot* slot = aic_rt_conc_get_atomic_int(handle);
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

int64_t aic_rt_conc_atomic_int_close(int64_t handle) {
    if (handle <= 0 || handle > AIC_RT_CONC_ATOMIC_INT_CAP) {
        return 1;
    }
    AicConcAtomicIntSlot* slot = &aic_rt_conc_atomic_ints[handle - 1];
    int was_active = atomic_exchange_explicit(&slot->active, 0, memory_order_seq_cst);
    if (!was_active) {
        return 1;
    }
    atomic_store_explicit(&slot->value, 0, memory_order_seq_cst);
    return 0;
}

int64_t aic_rt_conc_atomic_bool_new(int64_t initial, int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    int normalized = initial != 0 ? 1 : 0;
    for (int64_t i = 0; i < AIC_RT_CONC_ATOMIC_BOOL_CAP; ++i) {
        AicConcAtomicBoolSlot* slot = &aic_rt_conc_atomic_bools[i];
        int expected = 0;
        if (atomic_compare_exchange_strong_explicit(
                &slot->active,
                &expected,
                1,
                memory_order_seq_cst,
                memory_order_seq_cst
            )) {
            atomic_store_explicit(&slot->value, normalized, memory_order_seq_cst);
            if (out_handle != NULL) {
                *out_handle = i + 1;
            }
            return 0;
        }
    }
    return 7;
}

int64_t aic_rt_conc_atomic_bool_load(int64_t handle, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    AicConcAtomicBoolSlot* slot = aic_rt_conc_get_atomic_bool(handle);
    if (slot == NULL) {
        return 1;
    }
    if (out_value != NULL) {
        *out_value = atomic_load_explicit(&slot->value, memory_order_seq_cst) != 0 ? 1 : 0;
    }
    return 0;
}

int64_t aic_rt_conc_atomic_bool_store(int64_t handle, int64_t value) {
    AicConcAtomicBoolSlot* slot = aic_rt_conc_get_atomic_bool(handle);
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
    AicConcAtomicBoolSlot* slot = aic_rt_conc_get_atomic_bool(handle);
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

int64_t aic_rt_conc_atomic_bool_close(int64_t handle) {
    if (handle <= 0 || handle > AIC_RT_CONC_ATOMIC_BOOL_CAP) {
        return 1;
    }
    AicConcAtomicBoolSlot* slot = &aic_rt_conc_atomic_bools[handle - 1];
    int was_active = atomic_exchange_explicit(&slot->active, 0, memory_order_seq_cst);
    if (!was_active) {
        return 1;
    }
    atomic_store_explicit(&slot->value, 0, memory_order_seq_cst);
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

    for (int64_t i = 0; i < AIC_RT_CONC_TL_CAP; ++i) {
        AicConcThreadLocalSlot* slot = &aic_rt_conc_tls[i];
        int expected = 0;
        if (!atomic_compare_exchange_strong_explicit(
                &slot->active,
                &expected,
                1,
                memory_order_seq_cst,
                memory_order_seq_cst
            )) {
            continue;
        }

        slot->value_size = value_size;
        slot->init_fn = (AicConcEntryFn)(intptr_t)entry_fn;
        slot->init_env = (void*)(intptr_t)entry_env;
        int key_rc = pthread_key_create(&slot->key, aic_rt_conc_tl_value_destroy);
        if (key_rc != 0) {
            slot->value_size = 0;
            slot->init_fn = NULL;
            slot->init_env = NULL;
            atomic_store_explicit(&slot->active, 0, memory_order_seq_cst);
            aic_rt_box_release((void*)(intptr_t)entry_env);
            return aic_rt_conc_map_errno(key_rc);
        }

        if (out_handle != NULL) {
            *out_handle = i + 1;
        }
        return 0;
    }
    aic_rt_box_release((void*)(intptr_t)entry_env);
    return 7;
}

#ifdef AIC_RT_CHECK_LEAKS
static void aic_rt_router_release_all(void);

/* Releases what the runtime keeps for the whole run of the program, before the
 * leak report: routers and the values of mutexes, reader-writer locks and
 * thread-locals have no owner that could close them. */
static void aic_rt_release_process_values(void) {
    aic_rt_router_release_all();
    free(aic_rt_mock_stdin_data);
    aic_rt_mock_stdin_data = NULL;
    for (int64_t i = 0; i < AIC_RT_CONC_TL_CAP; ++i) {
        AicConcThreadLocalSlot* slot = &aic_rt_conc_tls[i];
        if (!atomic_load_explicit(&slot->active, memory_order_seq_cst)) {
            continue;
        }
        aic_rt_conc_tl_value_destroy(pthread_getspecific(slot->key));
        (void)pthread_setspecific(slot->key, NULL);
        aic_rt_box_release(slot->init_env);
        slot->init_env = NULL;
        atomic_store_explicit(&slot->active, 0, memory_order_seq_cst);
    }
    for (int64_t i = 0; i < AIC_RT_CONC_MUTEX_CAP; ++i) {
        AicConcMutexSlot* slot = &aic_rt_conc_mutexes[i];
        if (slot->active && !slot->closed && !slot->locked) {
            (void)aic_rt_conc_payload_drop(slot->value, NULL);
        }
    }
    for (int64_t i = 0; i < AIC_RT_CONC_RWLOCK_CAP; ++i) {
        AicConcRwLockSlot* slot = &aic_rt_conc_rwlocks[i];
        if (slot->active && !slot->write_locked) {
            (void)aic_rt_conc_payload_drop(slot->value, NULL);
        }
    }
}
#endif

int64_t aic_rt_conc_tl_get(int64_t handle, int64_t* out_value_raw) {
    if (out_value_raw != NULL) {
        *out_value_raw = 0;
    }

    AicConcThreadLocalSlot* slot = aic_rt_conc_get_tl(handle);
    if (slot == NULL) {
        return 1;
    }

    AicConcThreadLocalValue* value =
        (AicConcThreadLocalValue*)pthread_getspecific(slot->key);
    if (value == NULL) {
        int64_t init_rc = aic_rt_conc_tl_init_current(slot);
        if (init_rc != 0) {
            return init_rc;
        }
        value = (AicConcThreadLocalValue*)pthread_getspecific(slot->key);
        if (value == NULL) {
            return 7;
        }
    }
    if (slot->value_size > 0 && value->block == NULL) {
        return 7;
    }
    if (out_value_raw != NULL) {
        if (slot->value_size > 0) {
            *out_value_raw = (int64_t)(intptr_t)value->block;
        } else {
            *out_value_raw = 0;
        }
    }
    return 0;
}

/* Takes ownership of the box `block`. */
int64_t aic_rt_conc_tl_set(int64_t handle, void* block, int64_t value_size) {
    AicConcThreadLocalSlot* slot = aic_rt_conc_get_tl(handle);
    if (slot == NULL) {
        aic_rt_box_release(block);
        return 1;
    }
    return aic_rt_conc_tl_set_current(slot, block, value_size);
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

#define AIC_RT_NET_TABLE_CAP 128
#define AIC_RT_NET_KIND_TCP_LISTENER 1
#define AIC_RT_NET_KIND_TCP_STREAM 2
#define AIC_RT_NET_KIND_UDP 3

typedef struct {
    int active;
    uint32_t use; /* see aic_rt_handle_make */
    aic_rt_socket_t fd;
    int kind;
    int owned; /* a `TcpReader` closes it; other sockets are plain numbers */
} AicNetSlot;

static AicNetSlot aic_rt_net_table[AIC_RT_NET_TABLE_CAP];
static int64_t aic_rt_net_table_limit = AIC_RT_NET_TABLE_CAP;
static pthread_mutex_t aic_rt_net_table_mutex = PTHREAD_MUTEX_INITIALIZER;
static pthread_once_t aic_rt_net_limits_once = PTHREAD_ONCE_INIT;

static void aic_rt_net_limits_init(void) {
    aic_rt_net_table_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_NET_HANDLES",
        AIC_RT_NET_TABLE_CAP,
        1,
        AIC_RT_NET_TABLE_CAP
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

static void aic_rt_net_reset_slot(AicNetSlot* slot) {
    if (slot == NULL) {
        return;
    }
    slot->active = 0;
    slot->use += 1;
    slot->fd = AIC_RT_INVALID_SOCKET;
    slot->kind = 0;
    slot->owned = 0;
}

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

static AicNetSlot* aic_rt_net_get_slot(int64_t handle) {
    aic_rt_net_limits_ensure();
    int64_t index = aic_rt_handle_index(handle, aic_rt_net_table_limit);
    if (index < 0) {
        return NULL;
    }
    AicNetSlot* slot = &aic_rt_net_table[index];
    if (!slot->active || !aic_rt_handle_is_current(handle, slot->use)) {
        return NULL;
    }
    return slot;
}

static int64_t aic_rt_net_alloc_handle(aic_rt_socket_t fd, int kind, int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    aic_rt_net_limits_ensure();
    int lock_rc = pthread_mutex_lock(&aic_rt_net_table_mutex);
    if (lock_rc != 0) {
        aic_rt_net_close_fd(fd);
        return aic_rt_net_map_errno(lock_rc);
    }
    for (int64_t i = 0; i < aic_rt_net_table_limit; ++i) {
        if (!aic_rt_net_table[i].active) {
            aic_rt_net_table[i].active = 1;
            aic_rt_net_table[i].fd = fd;
            aic_rt_net_table[i].kind = kind;
            if (out_handle != NULL) {
                *out_handle = aic_rt_handle_make(i, aic_rt_net_table[i].use);
            }
            pthread_mutex_unlock(&aic_rt_net_table_mutex);
            return 0;
        }
    }
    pthread_mutex_unlock(&aic_rt_net_table_mutex);
    aic_rt_net_close_fd(fd);
    return 7;
}

static int64_t aic_rt_net_take_handle(int64_t handle, int kind_a, int kind_b, aic_rt_socket_t* out_fd) {
    if (out_fd != NULL) {
        *out_fd = AIC_RT_INVALID_SOCKET;
    }
    aic_rt_net_limits_ensure();
    int64_t index = aic_rt_handle_index(handle, aic_rt_net_table_limit);
    if (index < 0) {
        return 6;
    }
    int lock_rc = pthread_mutex_lock(&aic_rt_net_table_mutex);
    if (lock_rc != 0) {
        return aic_rt_net_map_errno(lock_rc);
    }
    AicNetSlot* slot = &aic_rt_net_table[index];
    if (!slot->active || !aic_rt_handle_is_current(handle, slot->use) ||
        (slot->kind != kind_a && slot->kind != kind_b)) {
        pthread_mutex_unlock(&aic_rt_net_table_mutex);
        return 6;
    }
    aic_rt_socket_t fd = slot->fd;
    aic_rt_net_reset_slot(slot);
    pthread_mutex_unlock(&aic_rt_net_table_mutex);
    if (out_fd != NULL) {
        *out_fd = fd;
    }
    return 0;
}

static void aic_rt_net_reset_handle_if_matches(int64_t handle, aic_rt_socket_t fd, int kind) {
    aic_rt_net_limits_ensure();
    int64_t index = aic_rt_handle_index(handle, aic_rt_net_table_limit);
    if (index < 0) {
        return;
    }
    int lock_rc = pthread_mutex_lock(&aic_rt_net_table_mutex);
    if (lock_rc != 0) {
        return;
    }
    AicNetSlot* slot = &aic_rt_net_table[index];
    if (slot->active && aic_rt_handle_is_current(handle, slot->use) && slot->fd == fd &&
        slot->kind == kind) {
        aic_rt_net_reset_slot(slot);
    }
    pthread_mutex_unlock(&aic_rt_net_table_mutex);
}

static int64_t aic_rt_net_wait_fd(aic_rt_socket_t fd, int want_read, int64_t timeout_ms) {
    if (timeout_ms < 0) {
        return 6;
    }
    if (!aic_rt_net_socket_ensure_initialized()) {
        return 7;
    }

    fd_set read_set;
    fd_set write_set;
    FD_ZERO(&read_set);
    FD_ZERO(&write_set);
    if (want_read) {
        FD_SET(fd, &read_set);
    } else {
        FD_SET(fd, &write_set);
    }

    struct timeval tv;
    tv.tv_sec = (time_t)(timeout_ms / 1000);
    tv.tv_usec = (suseconds_t)((timeout_ms % 1000) * 1000);

#ifdef _WIN32
    int rc = select(0, want_read ? &read_set : NULL, want_read ? NULL : &write_set, NULL, &tv);
#else
    int rc = select(
        (int)fd + 1,
        want_read ? &read_set : NULL,
        want_read ? NULL : &write_set,
        NULL,
        &tv
    );
#endif
    if (rc == 0) {
        return 4;
    }
    if (rc < 0) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    return 0;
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
    if (host == NULL) {
        return 7;
    }
    char* port = aic_rt_copy_bytes(port_ptr, strlen(port_ptr));
    if (port == NULL) {
        free(host);
        return 7;
    }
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
    if (out == NULL) {
        return NULL;
    }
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
#define AIC_RT_NET_ASYNC_WATCHER_CAP AIC_RT_NET_TABLE_CAP
#define AIC_RT_NET_ASYNC_WORKER_CAP 32
#define AIC_RT_NET_ASYNC_OP_ACCEPT 1
#define AIC_RT_NET_ASYNC_OP_SEND 2
#define AIC_RT_NET_ASYNC_OP_RECV 3
#define AIC_RT_NET_ASYNC_EVENT_READ 1
#define AIC_RT_NET_ASYNC_EVENT_WRITE 2
#define AIC_RT_NET_ASYNC_EVENT_ERROR 4

typedef struct {
    int initialized;
    int active;
    int queued;
    int done;
    int claimed;
    int op_kind;
    int64_t arg0;
    int64_t arg1;
    int64_t arg2;
    char* payload_ptr;
    int64_t payload_len;
    int64_t err_code;
    int64_t out_int;
    char* out_string_ptr;
    int64_t out_string_len;
    aic_rt_socket_t reactor_fd;
    int reactor_events;
    int nonblocking_held;
    int64_t send_progress;
    int64_t deadline_ms;
    pthread_mutex_t mutex;
    pthread_cond_t cond;
} AicNetAsyncOp;

typedef struct {
    aic_rt_socket_t fd;
    int events;
    int ready;
} AicNetAsyncWatcher;

static AicNetAsyncOp aic_rt_net_async_ops[AIC_RT_NET_ASYNC_OP_CAP];
static int64_t aic_rt_net_async_queue[AIC_RT_NET_ASYNC_QUEUE_CAP];
static int64_t aic_rt_net_async_queue_head = 0;
static int64_t aic_rt_net_async_queue_tail = 0;
static int64_t aic_rt_net_async_queue_len = 0;
static pthread_mutex_t aic_rt_net_async_queue_mutex = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t aic_rt_net_async_queue_not_empty = PTHREAD_COND_INITIALIZER;
static pthread_cond_t aic_rt_net_async_queue_not_full = PTHREAD_COND_INITIALIZER;
static pthread_t aic_rt_net_async_workers[AIC_RT_NET_ASYNC_WORKER_CAP];
static int aic_rt_net_async_workers_started = 0;
static int64_t aic_rt_net_async_worker_count = 0;
static int aic_rt_net_async_shutdown_requested = 0;
static int aic_rt_net_async_nonblock_refs[AIC_RT_NET_TABLE_CAP];
static int aic_rt_net_async_nonblock_prev_flags[AIC_RT_NET_TABLE_CAP];
static pthread_mutex_t aic_rt_net_async_nonblock_mutex = PTHREAD_MUTEX_INITIALIZER;
static int64_t aic_rt_net_async_op_limit = AIC_RT_NET_ASYNC_OP_CAP;
static int64_t aic_rt_net_async_queue_limit = AIC_RT_NET_ASYNC_QUEUE_CAP;
static int64_t aic_rt_net_async_watcher_limit = AIC_RT_NET_TABLE_CAP;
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
    aic_rt_net_async_watcher_limit = aic_rt_net_table_limit;
}

static void aic_rt_net_async_limits_ensure(void) {
    (void)pthread_once(&aic_rt_net_async_limits_once, aic_rt_net_async_limits_init);
}

static void aic_rt_net_async_reset_op(AicNetAsyncOp* op) {
    if (op == NULL) {
        return;
    }
    if (op->payload_ptr != NULL) {
        free(op->payload_ptr);
        op->payload_ptr = NULL;
    }
    if (op->out_string_ptr != NULL) {
        free(op->out_string_ptr);
        op->out_string_ptr = NULL;
    }
    op->active = 0;
    op->queued = 0;
    op->done = 0;
    op->claimed = 0;
    op->op_kind = 0;
    op->arg0 = 0;
    op->arg1 = 0;
    op->arg2 = 0;
    op->payload_len = 0;
    op->err_code = 0;
    op->out_int = 0;
    op->out_string_len = 0;
    op->reactor_fd = AIC_RT_INVALID_SOCKET;
    op->reactor_events = 0;
    op->nonblocking_held = 0;
    op->send_progress = 0;
    op->deadline_ms = -1;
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

static int aic_rt_net_async_is_would_block_errno(int err) {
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

static int64_t aic_rt_net_async_enable_nonblocking_for_handle(int64_t handle) {
    aic_rt_net_limits_ensure();
    int64_t idx = aic_rt_handle_index(handle, aic_rt_net_table_limit);
    if (idx < 0) {
        return 6;
    }
    int lock_rc = pthread_mutex_lock(&aic_rt_net_async_nonblock_mutex);
    if (lock_rc != 0) {
        return aic_rt_net_map_errno(lock_rc);
    }
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL) {
        pthread_mutex_unlock(&aic_rt_net_async_nonblock_mutex);
        return 6;
    }
    if (aic_rt_net_async_nonblock_refs[idx] == 0) {
        int prev_state = 0;
        int get_rc = aic_rt_net_get_nonblocking_state(slot->fd, &prev_state);
        if (get_rc != 0) {
            pthread_mutex_unlock(&aic_rt_net_async_nonblock_mutex);
            return aic_rt_net_map_errno(get_rc);
        }
        aic_rt_net_async_nonblock_prev_flags[idx] = prev_state;
        if (prev_state == 0) {
            int set_rc = aic_rt_net_set_nonblocking_state(slot->fd, 1);
            if (set_rc != 0) {
                pthread_mutex_unlock(&aic_rt_net_async_nonblock_mutex);
                return aic_rt_net_map_errno(set_rc);
            }
        }
    }
    aic_rt_net_async_nonblock_refs[idx] += 1;
    pthread_mutex_unlock(&aic_rt_net_async_nonblock_mutex);
    return 0;
}

static void aic_rt_net_async_release_nonblocking_for_handle(int64_t handle) {
    aic_rt_net_limits_ensure();
    int64_t idx = aic_rt_handle_index(handle, aic_rt_net_table_limit);
    if (idx < 0) {
        return;
    }
    int lock_rc = pthread_mutex_lock(&aic_rt_net_async_nonblock_mutex);
    if (lock_rc != 0) {
        return;
    }
    if (aic_rt_net_async_nonblock_refs[idx] <= 0) {
        pthread_mutex_unlock(&aic_rt_net_async_nonblock_mutex);
        return;
    }
    aic_rt_net_async_nonblock_refs[idx] -= 1;
    if (aic_rt_net_async_nonblock_refs[idx] != 0) {
        pthread_mutex_unlock(&aic_rt_net_async_nonblock_mutex);
        return;
    }
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL) {
        pthread_mutex_unlock(&aic_rt_net_async_nonblock_mutex);
        return;
    }
    (void)aic_rt_net_set_nonblocking_state(slot->fd, aic_rt_net_async_nonblock_prev_flags[idx]);
    pthread_mutex_unlock(&aic_rt_net_async_nonblock_mutex);
}

static void aic_rt_net_async_complete_op(
    int64_t op_handle,
    int64_t err_code,
    int64_t out_int,
    char* out_ptr,
    int64_t out_len
) {
    if (op_handle <= 0 || op_handle > aic_rt_net_async_op_limit) {
        if (out_ptr != NULL) {
            free(out_ptr);
        }
        return;
    }
    AicNetAsyncOp* op = &aic_rt_net_async_ops[op_handle - 1];
    int64_t release_handle = 0;
    int release_nonblocking = 0;
    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        if (out_ptr != NULL) {
            free(out_ptr);
        }
        return;
    }
    if (op->active && !op->done) {
        op->err_code = err_code;
        op->out_int = out_int;
        op->out_string_ptr = out_ptr;
        op->out_string_len = out_len;
        op->done = 1;
        op->queued = 0;
        op->reactor_fd = AIC_RT_INVALID_SOCKET;
        op->reactor_events = 0;
        op->deadline_ms = -1;
        if (op->nonblocking_held) {
            release_nonblocking = 1;
            release_handle = op->arg0;
            op->nonblocking_held = 0;
        }
        pthread_cond_broadcast(&op->cond);
    } else if (out_ptr != NULL) {
        free(out_ptr);
    }
    pthread_mutex_unlock(&op->mutex);
    if (release_nonblocking) {
        aic_rt_net_async_release_nonblocking_for_handle(release_handle);
    }
}

static void aic_rt_net_async_activate_op(int64_t op_handle, int64_t* active_ops, int64_t* active_len) {
    if (op_handle <= 0 || op_handle > aic_rt_net_async_op_limit) {
        return;
    }
    AicNetAsyncOp* op = &aic_rt_net_async_ops[op_handle - 1];
    int64_t kind = 0;
    int64_t handle = 0;
    int64_t timeout_ms = -1;

    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        return;
    }
    if (!op->active || op->done) {
        pthread_mutex_unlock(&op->mutex);
        return;
    }
    kind = op->op_kind;
    handle = op->arg0;
    if (kind == AIC_RT_NET_ASYNC_OP_ACCEPT) {
        timeout_ms = op->arg1;
    } else if (kind == AIC_RT_NET_ASYNC_OP_RECV) {
        timeout_ms = op->arg2;
    }
    op->queued = 0;
    op->reactor_fd = AIC_RT_INVALID_SOCKET;
    op->reactor_events = 0;
    op->send_progress = 0;
    op->deadline_ms = -1;
    pthread_mutex_unlock(&op->mutex);

    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL) {
        aic_rt_net_async_complete_op(op_handle, 6, 0, NULL, 0);
        return;
    }
    if (kind == AIC_RT_NET_ASYNC_OP_ACCEPT && slot->kind != AIC_RT_NET_KIND_TCP_LISTENER) {
        aic_rt_net_async_complete_op(op_handle, 6, 0, NULL, 0);
        return;
    }
    if ((kind == AIC_RT_NET_ASYNC_OP_SEND || kind == AIC_RT_NET_ASYNC_OP_RECV)
        && slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        aic_rt_net_async_complete_op(op_handle, 6, 0, NULL, 0);
        return;
    }

    int64_t nonblock = aic_rt_net_async_enable_nonblocking_for_handle(handle);
    if (nonblock != 0) {
        aic_rt_net_async_complete_op(op_handle, nonblock, 0, NULL, 0);
        return;
    }
    slot = aic_rt_net_get_slot(handle);
    if (slot == NULL) {
        aic_rt_net_async_release_nonblocking_for_handle(handle);
        aic_rt_net_async_complete_op(op_handle, 6, 0, NULL, 0);
        return;
    }

    lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        aic_rt_net_async_release_nonblocking_for_handle(handle);
        return;
    }
    if (!op->active || op->done) {
        pthread_mutex_unlock(&op->mutex);
        aic_rt_net_async_release_nonblocking_for_handle(handle);
        return;
    }
    op->reactor_fd = slot->fd;
    op->reactor_events = (kind == AIC_RT_NET_ASYNC_OP_SEND)
        ? AIC_RT_NET_ASYNC_EVENT_WRITE
        : AIC_RT_NET_ASYNC_EVENT_READ;
    if (kind == AIC_RT_NET_ASYNC_OP_ACCEPT || kind == AIC_RT_NET_ASYNC_OP_RECV) {
        op->deadline_ms = aic_rt_net_async_deadline_for_timeout(timeout_ms);
    } else {
        op->deadline_ms = -1;
    }
    op->nonblocking_held = 1;
    pthread_mutex_unlock(&op->mutex);

    if (*active_len >= aic_rt_net_async_op_limit) {
        aic_rt_net_async_complete_op(op_handle, 4, 0, NULL, 0);
        return;
    }
    active_ops[*active_len] = op_handle;
    *active_len += 1;
}

static void aic_rt_net_async_build_watchers(
    const int64_t* active_ops,
    int64_t active_len,
    AicNetAsyncWatcher* watchers,
    int64_t* watcher_len
) {
    *watcher_len = 0;
    for (int64_t i = 0; i < active_len; ++i) {
        int64_t op_handle = active_ops[i];
        if (op_handle <= 0 || op_handle > aic_rt_net_async_op_limit) {
            continue;
        }
        AicNetAsyncOp* op = &aic_rt_net_async_ops[op_handle - 1];
        aic_rt_socket_t fd = AIC_RT_INVALID_SOCKET;
        int events = 0;
        int lock_rc = pthread_mutex_lock(&op->mutex);
        if (lock_rc != 0) {
            continue;
        }
        if (op->active && !op->done) {
            fd = op->reactor_fd;
            events = op->reactor_events;
        }
        pthread_mutex_unlock(&op->mutex);
        if (fd == AIC_RT_INVALID_SOCKET || events == 0) {
            continue;
        }

        int64_t found = -1;
        for (int64_t w = 0; w < *watcher_len; ++w) {
            if (watchers[w].fd == fd) {
                found = w;
                break;
            }
        }
        if (found >= 0) {
            watchers[found].events |= events;
            continue;
        }
        if (*watcher_len >= aic_rt_net_async_watcher_limit) {
            continue;
        }
        watchers[*watcher_len].fd = fd;
        watchers[*watcher_len].events = events;
        watchers[*watcher_len].ready = 0;
        *watcher_len += 1;
    }
}

static int aic_rt_net_async_reactor_wait(
    AicNetAsyncWatcher* watchers,
    int64_t watcher_len,
    int64_t timeout_ms
) {
    for (int64_t i = 0; i < watcher_len; ++i) {
        watchers[i].ready = 0;
    }
    if (watcher_len <= 0) {
        if (timeout_ms > 0) {
            int64_t sleep_ms = timeout_ms > 25 ? 25 : timeout_ms;
            aic_rt_time_sleep_ms(sleep_ms);
        }
        return 1;
    }
    if (timeout_ms < 0) {
        timeout_ms = -1;
    }

#ifdef __linux__
    {
        int epfd = epoll_create1(EPOLL_CLOEXEC);
        if (epfd >= 0) {
            int setup_ok = 1;
            for (int64_t i = 0; i < watcher_len; ++i) {
                struct epoll_event ev;
                memset(&ev, 0, sizeof(ev));
                if (watchers[i].events & AIC_RT_NET_ASYNC_EVENT_READ) {
                    ev.events |= EPOLLIN;
                }
                if (watchers[i].events & AIC_RT_NET_ASYNC_EVENT_WRITE) {
                    ev.events |= EPOLLOUT;
                }
                ev.events |= EPOLLERR | EPOLLHUP;
                ev.data.u64 = (uint64_t)i;
                if (epoll_ctl(epfd, EPOLL_CTL_ADD, watchers[i].fd, &ev) != 0) {
                    setup_ok = 0;
                    break;
                }
            }
            if (setup_ok) {
                struct epoll_event ready_events[AIC_RT_NET_ASYNC_WATCHER_CAP];
                int ready_n =
                    epoll_wait(epfd, ready_events, (int)aic_rt_net_async_watcher_limit, (int)timeout_ms);
                if (ready_n < 0) {
                    if (errno == EINTR) {
                        ready_n = 0;
                    } else {
                        close(epfd);
                        return 0;
                    }
                }
                for (int i = 0; i < ready_n; ++i) {
                    uint64_t raw = ready_events[i].data.u64;
                    if (raw >= (uint64_t)watcher_len) {
                        continue;
                    }
                    int64_t idx = (int64_t)raw;
                    uint32_t ev = ready_events[i].events;
                    if (ev & (EPOLLIN | EPOLLPRI)) {
                        watchers[idx].ready |= AIC_RT_NET_ASYNC_EVENT_READ;
                    }
                    if (ev & EPOLLOUT) {
                        watchers[idx].ready |= AIC_RT_NET_ASYNC_EVENT_WRITE;
                    }
                    if (ev & (EPOLLERR | EPOLLHUP)) {
                        watchers[idx].ready |= AIC_RT_NET_ASYNC_EVENT_ERROR;
                    }
                }
                close(epfd);
                return 1;
            }
            close(epfd);
        }
    }
#endif

#if defined(__APPLE__) || defined(__FreeBSD__) || defined(__OpenBSD__) || defined(__NetBSD__)
    {
        int kq = kqueue();
        if (kq >= 0) {
            struct kevent changes[AIC_RT_NET_ASYNC_WATCHER_CAP * 2];
            int change_n = 0;
            for (int64_t i = 0; i < watcher_len; ++i) {
                if (watchers[i].events & AIC_RT_NET_ASYNC_EVENT_READ) {
                    EV_SET(
                        &changes[change_n],
                        watchers[i].fd,
                        EVFILT_READ,
                        EV_ADD | EV_ENABLE,
                        0,
                        0,
                        (void*)(intptr_t)i
                    );
                    change_n += 1;
                }
                if (watchers[i].events & AIC_RT_NET_ASYNC_EVENT_WRITE) {
                    EV_SET(
                        &changes[change_n],
                        watchers[i].fd,
                        EVFILT_WRITE,
                        EV_ADD | EV_ENABLE,
                        0,
                        0,
                        (void*)(intptr_t)i
                    );
                    change_n += 1;
                }
            }
            struct timespec timeout_spec;
            struct timespec* timeout_ptr = NULL;
            if (timeout_ms >= 0) {
                timeout_spec.tv_sec = (time_t)(timeout_ms / 1000);
                timeout_spec.tv_nsec = (int64_t)((timeout_ms % 1000) * 1000000L);
                timeout_ptr = &timeout_spec;
            }
            struct kevent ready_events[AIC_RT_NET_ASYNC_WATCHER_CAP * 2];
            int ready_n = kevent(
                kq,
                changes,
                change_n,
                ready_events,
                (int)(aic_rt_net_async_watcher_limit * 2),
                timeout_ptr
            );
            if (ready_n < 0) {
                if (errno == EINTR) {
                    ready_n = 0;
                } else {
                    close(kq);
                    return 0;
                }
            }
            for (int i = 0; i < ready_n; ++i) {
                int64_t idx = (int64_t)(intptr_t)ready_events[i].udata;
                if (idx < 0 || idx >= watcher_len) {
                    continue;
                }
                if (ready_events[i].filter == EVFILT_READ) {
                    watchers[idx].ready |= AIC_RT_NET_ASYNC_EVENT_READ;
                }
                if (ready_events[i].filter == EVFILT_WRITE) {
                    watchers[idx].ready |= AIC_RT_NET_ASYNC_EVENT_WRITE;
                }
                if (ready_events[i].flags & (EV_EOF | EV_ERROR)) {
                    watchers[idx].ready |= AIC_RT_NET_ASYNC_EVENT_ERROR;
                }
            }
            close(kq);
            return 1;
        }
    }
#endif

#ifdef _WIN32
    {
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
    }
#else
    {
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
    }
#endif
}

static int aic_rt_net_async_op_matches_fd(int64_t op_handle, aic_rt_socket_t fd) {
    if (op_handle <= 0 || op_handle > aic_rt_net_async_op_limit) {
        return 0;
    }
    AicNetAsyncOp* op = &aic_rt_net_async_ops[op_handle - 1];
    int matches = 0;
    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        return 0;
    }
    if (op->active && !op->done && op->reactor_fd == fd) {
        matches = 1;
    }
    pthread_mutex_unlock(&op->mutex);
    return matches;
}

static int aic_rt_net_async_try_progress(int64_t op_handle, int ready_mask) {
    if (op_handle <= 0 || op_handle > aic_rt_net_async_op_limit) {
        return 1;
    }
    AicNetAsyncOp* op = &aic_rt_net_async_ops[op_handle - 1];
    int64_t kind = 0;
    aic_rt_socket_t reactor_fd = AIC_RT_INVALID_SOCKET;
    int reactor_events = 0;
    int64_t payload_len = 0;
    int64_t send_progress = 0;
    char* payload_ptr = NULL;
    int64_t max_bytes = 0;
    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        return 1;
    }
    if (!op->active || op->done) {
        pthread_mutex_unlock(&op->mutex);
        return 1;
    }
    kind = op->op_kind;
    reactor_fd = op->reactor_fd;
    reactor_events = op->reactor_events;
    payload_len = op->payload_len;
    send_progress = op->send_progress;
    payload_ptr = op->payload_ptr;
    max_bytes = op->arg1;
    pthread_mutex_unlock(&op->mutex);

    if (reactor_fd == AIC_RT_INVALID_SOCKET) {
        aic_rt_net_async_complete_op(op_handle, 6, 0, NULL, 0);
        return 1;
    }
    if ((ready_mask & reactor_events) == 0 && (ready_mask & AIC_RT_NET_ASYNC_EVENT_ERROR) == 0) {
        return 0;
    }

    if (kind == AIC_RT_NET_ASYNC_OP_ACCEPT) {
        struct sockaddr_storage peer;
        socklen_t peer_len = (socklen_t)sizeof(peer);
        aic_rt_socket_t client_fd = accept(reactor_fd, (struct sockaddr*)&peer, &peer_len);
        if (client_fd == AIC_RT_INVALID_SOCKET) {
            int err = aic_rt_net_last_socket_error();
            if (err == EINTR || aic_rt_net_async_is_would_block_errno(err)) {
                return 0;
            }
            aic_rt_net_async_complete_op(op_handle, aic_rt_net_map_errno(err), 0, NULL, 0);
            return 1;
        }
        int64_t out_handle = 0;
        int64_t alloc = aic_rt_net_alloc_handle(client_fd, AIC_RT_NET_KIND_TCP_STREAM, &out_handle);
        aic_rt_net_async_complete_op(op_handle, alloc, out_handle, NULL, 0);
        return 1;
    }

    if (kind == AIC_RT_NET_ASYNC_OP_SEND) {
        if (payload_len <= 0 || send_progress >= payload_len) {
            aic_rt_net_async_complete_op(op_handle, 0, payload_len, NULL, 0);
            return 1;
        }
        int send_flags = 0;
#ifdef MSG_NOSIGNAL
        send_flags |= MSG_NOSIGNAL;
#endif
#ifdef MSG_DONTWAIT
        send_flags |= MSG_DONTWAIT;
#endif
        const char* cursor = payload_ptr + send_progress;
        size_t remaining = (size_t)(payload_len - send_progress);
        ssize_t n = send(reactor_fd, cursor, remaining, send_flags);
        if (n > 0) {
            int64_t next_progress = send_progress + (int64_t)n;
            if (next_progress >= payload_len) {
                aic_rt_net_async_complete_op(op_handle, 0, next_progress, NULL, 0);
                return 1;
            }
            lock_rc = pthread_mutex_lock(&op->mutex);
            if (lock_rc == 0) {
                if (op->active && !op->done) {
                    op->send_progress = next_progress;
                }
                pthread_mutex_unlock(&op->mutex);
            }
            return 0;
        }
        if (n == 0) {
            aic_rt_net_async_complete_op(op_handle, 0, send_progress, NULL, 0);
            return 1;
        }
        int err = aic_rt_net_last_socket_error();
        if (err == EINTR || aic_rt_net_async_is_would_block_errno(err)) {
            return 0;
        }
        aic_rt_net_async_complete_op(op_handle, aic_rt_net_map_errno(err), 0, NULL, 0);
        return 1;
    }

    if (kind == AIC_RT_NET_ASYNC_OP_RECV) {
        if (max_bytes < 0) {
            aic_rt_net_async_complete_op(op_handle, 6, 0, NULL, 0);
            return 1;
        }
        size_t cap = (size_t)max_bytes;
        char* buffer = (char*)malloc(cap + 1);
        if (buffer == NULL) {
            aic_rt_net_async_complete_op(op_handle, 7, 0, NULL, 0);
            return 1;
        }
        int recv_flags = 0;
#ifdef MSG_DONTWAIT
        recv_flags |= MSG_DONTWAIT;
#endif
        ssize_t n = recv(reactor_fd, buffer, cap, recv_flags);
        if (n < 0) {
            int err = aic_rt_net_last_socket_error();
            free(buffer);
            if (err == EINTR || aic_rt_net_async_is_would_block_errno(err)) {
                return 0;
            }
            aic_rt_net_async_complete_op(op_handle, aic_rt_net_map_errno(err), 0, NULL, 0);
            return 1;
        }
        if (n == 0) {
            free(buffer);
            aic_rt_net_async_complete_op(op_handle, 8, 0, NULL, 0);
            return 1;
        }
        buffer[(size_t)n] = '\0';
        aic_rt_net_async_complete_op(op_handle, 0, 0, buffer, (int64_t)n);
        return 1;
    }

    aic_rt_net_async_complete_op(op_handle, 6, 0, NULL, 0);
    return 1;
}

static int aic_rt_net_async_handle_timeout(int64_t op_handle, int64_t now_ms) {
    if (op_handle <= 0 || op_handle > aic_rt_net_async_op_limit) {
        return 1;
    }
    AicNetAsyncOp* op = &aic_rt_net_async_ops[op_handle - 1];
    int64_t deadline_ms = -1;
    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        return 1;
    }
    if (!op->active || op->done) {
        pthread_mutex_unlock(&op->mutex);
        return 1;
    }
    deadline_ms = op->deadline_ms;
    pthread_mutex_unlock(&op->mutex);
    if (deadline_ms >= 0 && now_ms >= deadline_ms) {
        aic_rt_net_async_complete_op(op_handle, 4, 0, NULL, 0);
        return 1;
    }
    return 0;
}

static int64_t aic_rt_net_async_compute_wait_timeout(const int64_t* active_ops, int64_t active_len) {
    int64_t now_ms = aic_rt_net_async_now_ms();
    int64_t best = -1;
    for (int64_t i = 0; i < active_len; ++i) {
        int64_t op_handle = active_ops[i];
        if (op_handle <= 0 || op_handle > aic_rt_net_async_op_limit) {
            continue;
        }
        AicNetAsyncOp* op = &aic_rt_net_async_ops[op_handle - 1];
        int64_t deadline_ms = -1;
        int lock_rc = pthread_mutex_lock(&op->mutex);
        if (lock_rc != 0) {
            continue;
        }
        if (op->active && !op->done) {
            deadline_ms = op->deadline_ms;
        }
        pthread_mutex_unlock(&op->mutex);
        if (deadline_ms < 0) {
            continue;
        }
        int64_t remaining = deadline_ms - now_ms;
        if (remaining <= 0) {
            return 0;
        }
        if (best < 0 || remaining < best) {
            best = remaining;
        }
    }
    if (best < 0) {
        return 25;
    }
    if (best > 25) {
        return 25;
    }
    return best;
}

static int64_t aic_rt_net_async_worker_active_target(void) {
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

static void* aic_rt_net_async_worker_main(void* raw) {
    (void)raw;
    aic_rt_net_async_limits_ensure();
    int64_t active_ops[AIC_RT_NET_ASYNC_OP_CAP];
    int64_t active_len = 0;
    AicNetAsyncWatcher watchers[AIC_RT_NET_ASYNC_WATCHER_CAP];

    for (;;) {
        int64_t worker_target = aic_rt_net_async_worker_active_target();
        for (;;) {
            int64_t queued_op = 0;
            int should_exit = 0;
            int lock_rc = pthread_mutex_lock(&aic_rt_net_async_queue_mutex);
            if (lock_rc != 0) {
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
            if (aic_rt_net_async_queue_len > 0 && active_len < worker_target) {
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
            aic_rt_net_async_activate_op(queued_op, active_ops, &active_len);
        }

        if (active_len == 0) {
            continue;
        }

        int64_t now_ms = aic_rt_net_async_now_ms();
        for (int64_t i = 0; i < active_len;) {
            if (aic_rt_net_async_handle_timeout(active_ops[i], now_ms)) {
                active_ops[i] = active_ops[active_len - 1];
                active_len -= 1;
            } else {
                i += 1;
            }
        }
        if (active_len == 0) {
            continue;
        }

        int64_t watcher_len = 0;
        aic_rt_net_async_build_watchers(active_ops, active_len, watchers, &watcher_len);
        int64_t wait_timeout_ms = aic_rt_net_async_compute_wait_timeout(active_ops, active_len);
        int reactor_ok = aic_rt_net_async_reactor_wait(watchers, watcher_len, wait_timeout_ms);
        if (!reactor_ok) {
            for (int64_t i = 0; i < active_len; ++i) {
                aic_rt_net_async_complete_op(active_ops[i], 7, 0, NULL, 0);
            }
        } else {
            for (int64_t w = 0; w < watcher_len; ++w) {
                if (watchers[w].ready == 0) {
                    continue;
                }
                for (int64_t i = 0; i < active_len;) {
                    if (!aic_rt_net_async_op_matches_fd(active_ops[i], watchers[w].fd)) {
                        i += 1;
                        continue;
                    }
                    if (aic_rt_net_async_try_progress(active_ops[i], watchers[w].ready)) {
                        active_ops[i] = active_ops[active_len - 1];
                        active_len -= 1;
                    } else {
                        i += 1;
                    }
                }
            }
        }

        now_ms = aic_rt_net_async_now_ms();
        for (int64_t i = 0; i < active_len;) {
            if (aic_rt_net_async_handle_timeout(active_ops[i], now_ms)) {
                active_ops[i] = active_ops[active_len - 1];
                active_len -= 1;
            } else {
                i += 1;
            }
        }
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

static int64_t aic_rt_net_async_alloc_slot_locked(void) {
    aic_rt_net_async_limits_ensure();
    for (int64_t i = 0; i < aic_rt_net_async_op_limit; ++i) {
        if (!aic_rt_net_async_ops[i].active) {
            AicNetAsyncOp* op = &aic_rt_net_async_ops[i];
            if (!op->initialized) {
                if (pthread_mutex_init(&op->mutex, NULL) != 0) {
                    return -1;
                }
                if (pthread_cond_init(&op->cond, NULL) != 0) {
                    pthread_mutex_destroy(&op->mutex);
                    return -1;
                }
                op->initialized = 1;
            }
            return i;
        }
    }
    return -1;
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

    int lock_rc = pthread_mutex_lock(&aic_rt_net_async_queue_mutex);
    if (lock_rc != 0) {
        return aic_rt_net_map_errno(lock_rc);
    }
    if (aic_rt_net_async_shutdown_requested) {
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        return 4;
    }
    if (!aic_rt_net_async_ensure_workers_locked()) {
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        return 7;
    }
    if (aic_rt_net_async_queue_len >= aic_rt_net_async_queue_limit) {
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        return 4;
    }
    int64_t slot_index = aic_rt_net_async_alloc_slot_locked();
    if (slot_index < 0) {
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        return 7;
    }
    AicNetAsyncOp* op = &aic_rt_net_async_ops[slot_index];
    aic_rt_net_async_reset_op(op);
    op->active = 1;
    op->queued = 1;
    op->op_kind = AIC_RT_NET_ASYNC_OP_ACCEPT;
    op->arg0 = listener;
    op->arg1 = timeout_ms;
    int64_t op_handle = slot_index + 1;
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

    int lock_rc = pthread_mutex_lock(&aic_rt_net_async_queue_mutex);
    if (lock_rc != 0) {
        return aic_rt_net_map_errno(lock_rc);
    }
    if (aic_rt_net_async_shutdown_requested) {
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        return 4;
    }
    if (!aic_rt_net_async_ensure_workers_locked()) {
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        return 7;
    }
    if (aic_rt_net_async_queue_len >= aic_rt_net_async_queue_limit) {
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        return 4;
    }
    int64_t slot_index = aic_rt_net_async_alloc_slot_locked();
    if (slot_index < 0) {
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        return 7;
    }
    AicNetAsyncOp* op = &aic_rt_net_async_ops[slot_index];
    aic_rt_net_async_reset_op(op);
    op->active = 1;
    op->queued = 1;
    op->op_kind = AIC_RT_NET_ASYNC_OP_SEND;
    op->arg0 = handle;
    op->payload_ptr = aic_rt_copy_bytes(payload_ptr, (size_t)payload_len);
    if (payload_len > 0 && op->payload_ptr == NULL) {
        aic_rt_net_async_reset_op(op);
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        return 7;
    }
    op->payload_len = payload_len;
    int64_t op_handle = slot_index + 1;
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

int64_t aic_rt_net_async_recv_submit(int64_t handle, int64_t max_bytes, int64_t timeout_ms, int64_t* out_op) {
    AIC_RT_SANDBOX_BLOCK_NET("async_recv_submit", 2);
    aic_rt_net_async_limits_ensure();
    if (out_op != NULL) {
        *out_op = 0;
    }
    if (max_bytes < 0 || timeout_ms < 0) {
        return 6;
    }

    int lock_rc = pthread_mutex_lock(&aic_rt_net_async_queue_mutex);
    if (lock_rc != 0) {
        return aic_rt_net_map_errno(lock_rc);
    }
    if (aic_rt_net_async_shutdown_requested) {
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        return 4;
    }
    if (!aic_rt_net_async_ensure_workers_locked()) {
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        return 7;
    }
    if (aic_rt_net_async_queue_len >= aic_rt_net_async_queue_limit) {
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        return 4;
    }
    int64_t slot_index = aic_rt_net_async_alloc_slot_locked();
    if (slot_index < 0) {
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        return 7;
    }
    AicNetAsyncOp* op = &aic_rt_net_async_ops[slot_index];
    aic_rt_net_async_reset_op(op);
    op->active = 1;
    op->queued = 1;
    op->op_kind = AIC_RT_NET_ASYNC_OP_RECV;
    op->arg0 = handle;
    op->arg1 = max_bytes;
    op->arg2 = timeout_ms;
    int64_t op_handle = slot_index + 1;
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

int64_t aic_rt_net_async_wait_int(int64_t op_handle, int64_t timeout_ms, int64_t* out_value) {
    AIC_RT_SANDBOX_BLOCK_NET("async_wait_int", 2);
    aic_rt_net_async_limits_ensure();
    if (out_value != NULL) {
        *out_value = 0;
    }
    if (timeout_ms < 0 || op_handle <= 0 || op_handle > aic_rt_net_async_op_limit) {
        return 6;
    }
    AicNetAsyncOp* op = &aic_rt_net_async_ops[op_handle - 1];
    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        return aic_rt_net_map_errno(lock_rc);
    }
    if (!op->active) {
        pthread_mutex_unlock(&op->mutex);
        return 1;
    }
    if (op->op_kind != AIC_RT_NET_ASYNC_OP_ACCEPT && op->op_kind != AIC_RT_NET_ASYNC_OP_SEND) {
        pthread_mutex_unlock(&op->mutex);
        return 6;
    }
    if (op->claimed) {
        pthread_mutex_unlock(&op->mutex);
        return 1;
    }
    op->claimed = 1;

    struct timespec deadline;
    int deadline_rc = aic_rt_net_async_make_deadline(timeout_ms, &deadline);
    if (deadline_rc != 0) {
        op->claimed = 0;
        pthread_mutex_unlock(&op->mutex);
        return aic_rt_net_map_errno(deadline_rc);
    }
    while (!op->done) {
        int wait_rc = pthread_cond_timedwait(&op->cond, &op->mutex, &deadline);
#ifdef ETIMEDOUT
        if (wait_rc == ETIMEDOUT) {
            op->claimed = 0;
            pthread_mutex_unlock(&op->mutex);
            return 4;
        }
#endif
        if (wait_rc != 0) {
            op->claimed = 0;
            pthread_mutex_unlock(&op->mutex);
            return aic_rt_net_map_errno(wait_rc);
        }
    }

    int64_t err = op->err_code;
    int64_t out = op->out_int;
    aic_rt_net_async_reset_op(op);
    pthread_mutex_unlock(&op->mutex);
    if (err == 0 && out_value != NULL) {
        *out_value = out;
    }
    return err;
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
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (timeout_ms < 0 || op_handle <= 0 || op_handle > aic_rt_net_async_op_limit) {
        return 6;
    }
    AicNetAsyncOp* op = &aic_rt_net_async_ops[op_handle - 1];
    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        return aic_rt_net_map_errno(lock_rc);
    }
    if (!op->active) {
        pthread_mutex_unlock(&op->mutex);
        return 1;
    }
    if (op->op_kind != AIC_RT_NET_ASYNC_OP_RECV) {
        pthread_mutex_unlock(&op->mutex);
        return 6;
    }
    if (op->claimed) {
        pthread_mutex_unlock(&op->mutex);
        return 1;
    }
    op->claimed = 1;

    struct timespec deadline;
    int deadline_rc = aic_rt_net_async_make_deadline(timeout_ms, &deadline);
    if (deadline_rc != 0) {
        op->claimed = 0;
        pthread_mutex_unlock(&op->mutex);
        return aic_rt_net_map_errno(deadline_rc);
    }
    while (!op->done) {
        int wait_rc = pthread_cond_timedwait(&op->cond, &op->mutex, &deadline);
#ifdef ETIMEDOUT
        if (wait_rc == ETIMEDOUT) {
            op->claimed = 0;
            pthread_mutex_unlock(&op->mutex);
            return 4;
        }
#endif
        if (wait_rc != 0) {
            op->claimed = 0;
            pthread_mutex_unlock(&op->mutex);
            return aic_rt_net_map_errno(wait_rc);
        }
    }

    int64_t err = op->err_code;
    char* text = op->out_string_ptr;
    int64_t text_len = op->out_string_len;
    op->out_string_ptr = NULL;
    op->out_string_len = 0;
    aic_rt_net_async_reset_op(op);
    pthread_mutex_unlock(&op->mutex);
    if (err != 0) {
        free(text);
        return err;
    }
    if (out_ptr != NULL) {
        *out_ptr = text;
    } else {
        free(text);
    }
    if (out_len != NULL) {
        *out_len = text_len;
    }
    return 0;
}

int64_t aic_rt_net_async_cancel(int64_t op_handle, int64_t* out_cancelled) {
    AIC_RT_SANDBOX_BLOCK_NET("async_cancel", 2);
    aic_rt_net_async_limits_ensure();
    if (out_cancelled != NULL) {
        *out_cancelled = 0;
    }
    if (op_handle <= 0 || op_handle > aic_rt_net_async_op_limit) {
        return 6;
    }
    AicNetAsyncOp* op = &aic_rt_net_async_ops[op_handle - 1];
    if (!op->initialized) {
        return 6;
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
    if (!op->active) {
        pthread_mutex_unlock(&op->mutex);
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        return 1;
    }
    if (op->done) {
        pthread_mutex_unlock(&op->mutex);
        pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
        return 0;
    }

    int64_t release_handle = 0;
    if (op->queued) {
        (void)aic_rt_net_async_remove_queued_op_locked(op_handle);
        op->queued = 0;
    }
    if (op->nonblocking_held) {
        release_handle = op->arg0;
        op->nonblocking_held = 0;
    }
    op->err_code = 9;
    op->out_int = 0;
    if (op->out_string_ptr != NULL) {
        free(op->out_string_ptr);
        op->out_string_ptr = NULL;
        op->out_string_len = 0;
    }
    op->done = 1;
    if (out_cancelled != NULL) {
        *out_cancelled = 1;
    }
    pthread_cond_broadcast(&op->cond);
    pthread_mutex_unlock(&op->mutex);
    pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);

    if (release_handle > 0) {
        aic_rt_net_async_release_nonblocking_for_handle(release_handle);
    }
    return 0;
}

int64_t aic_rt_net_async_shutdown(void) {
    AIC_RT_SANDBOX_BLOCK_NET("async_shutdown", 2);
    aic_rt_net_async_limits_ensure();
    int lock_rc = pthread_mutex_lock(&aic_rt_net_async_queue_mutex);
    if (lock_rc != 0) {
        return aic_rt_net_map_errno(lock_rc);
    }
    if (!aic_rt_net_async_workers_started || aic_rt_net_async_worker_count <= 0) {
        aic_rt_net_async_shutdown_requested = 0;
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

    for (int64_t i = 0; i < op_limit; ++i) {
        AicNetAsyncOp* op = &aic_rt_net_async_ops[i];
        if (!op->initialized) {
            continue;
        }
        int op_lock_rc = pthread_mutex_lock(&op->mutex);
        if (op_lock_rc != 0) {
            pthread_mutex_unlock(&aic_rt_net_async_queue_mutex);
            return aic_rt_net_map_errno(op_lock_rc);
        }
        if (op->active && !op->done) {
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

int64_t aic_rt_net_tcp_listen(const char* addr_ptr, int64_t addr_len, int64_t addr_cap, int64_t* out_handle) {
    (void)addr_cap;
    AIC_RT_SANDBOX_BLOCK_NET("tcp_listen", 2);
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    char* addr = aic_rt_fs_copy_slice(addr_ptr, addr_len);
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
        if (listen(fd, 128) != 0) {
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

    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || (slot->kind != AIC_RT_NET_KIND_TCP_LISTENER && slot->kind != AIC_RT_NET_KIND_TCP_STREAM)) {
        return 6;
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
    if (out_ptr != NULL) {
        *out_ptr = text;
    } else {
        free(text);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)strlen(text);
    }
    return 0;
}

int64_t aic_rt_net_tcp_accept(int64_t listener, int64_t timeout_ms, int64_t* out_handle) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_accept", 2);
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    AicNetSlot* slot = aic_rt_net_get_slot(listener);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_LISTENER) {
        return 6;
    }
    int64_t waited = aic_rt_net_wait_fd(slot->fd, 1, timeout_ms);
    if (waited != 0) {
        return waited;
    }
    struct sockaddr_storage peer;
    socklen_t peer_len = (socklen_t)sizeof(peer);
    aic_rt_socket_t client_fd = accept(slot->fd, (struct sockaddr*)&peer, &peer_len);
    if (client_fd == AIC_RT_INVALID_SOCKET) {
        return aic_rt_net_map_errno(aic_rt_net_last_socket_error());
    }
    return aic_rt_net_alloc_handle(client_fd, AIC_RT_NET_KIND_TCP_STREAM, out_handle);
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
    char* addr = aic_rt_fs_copy_slice(addr_ptr, addr_len);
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

    int64_t result = 7;
    for (struct addrinfo* ai = infos; ai != NULL; ai = ai->ai_next) {
        aic_rt_socket_t fd = socket(ai->ai_family, ai->ai_socktype, ai->ai_protocol);
        if (fd == AIC_RT_INVALID_SOCKET) {
            result = aic_rt_net_map_errno(aic_rt_net_last_socket_error());
            continue;
        }

        int prev_flags = 0;
        int prev_flags_rc = aic_rt_net_get_nonblocking_state(fd, &prev_flags);
        if (prev_flags_rc != 0) {
            result = aic_rt_net_map_errno(prev_flags_rc);
            aic_rt_net_close_fd(fd);
            continue;
        }
        if (aic_rt_net_set_nonblocking_state(fd, 1) != 0) {
            result = aic_rt_net_map_errno(aic_rt_net_last_socket_error());
            aic_rt_net_close_fd(fd);
            continue;
        }

        int rc = connect(fd, ai->ai_addr, (socklen_t)ai->ai_addrlen);
        if (rc != 0) {
            int err = aic_rt_net_last_socket_error();
            int in_progress = 0;
#ifdef EINPROGRESS
            if (err == EINPROGRESS) {
                in_progress = 1;
            }
#endif
#ifdef EWOULDBLOCK
            if (err == EWOULDBLOCK) {
                in_progress = 1;
            }
#endif
#ifdef _WIN32
            if (err == WSAEWOULDBLOCK || err == WSAEINPROGRESS) {
                in_progress = 1;
            }
#endif
            if (in_progress) {
                int64_t waited = aic_rt_net_wait_fd(fd, 0, timeout_ms);
                if (waited != 0) {
                    result = waited;
                    aic_rt_net_close_fd(fd);
                    continue;
                }
                int so_err = 0;
                socklen_t so_len = (socklen_t)sizeof(so_err);
                if (getsockopt(fd, SOL_SOCKET, SO_ERROR, &so_err, &so_len) != 0) {
                    result = aic_rt_net_map_errno(aic_rt_net_last_socket_error());
                    aic_rt_net_close_fd(fd);
                    continue;
                }
                if (so_err != 0) {
                    result = aic_rt_net_map_errno(so_err);
                    aic_rt_net_close_fd(fd);
                    continue;
                }
            } else {
                result = aic_rt_net_map_errno(err);
                aic_rt_net_close_fd(fd);
                continue;
            }
        }

        if (aic_rt_net_set_nonblocking_state(fd, prev_flags) != 0) {
            result = aic_rt_net_map_errno(aic_rt_net_last_socket_error());
            aic_rt_net_close_fd(fd);
            continue;
        }

        result = aic_rt_net_alloc_handle(fd, AIC_RT_NET_KIND_TCP_STREAM, out_handle);
        if (result == 0) {
            break;
        }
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
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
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
            return aic_rt_net_map_errno(err);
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
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
    }

    int64_t deadline_ms = -1;
    int64_t start_ms = aic_rt_time_monotonic_ms();
    if (start_ms >= 0) {
        if (timeout_ms > INT64_MAX - start_ms) {
            deadline_ms = INT64_MAX;
        } else {
            deadline_ms = start_ms + timeout_ms;
        }
    }

    size_t remaining = (size_t)payload_len;
    const char* cursor = payload_ptr;
    size_t total = 0;
    while (remaining > 0) {
        int64_t wait_timeout = timeout_ms;
        if (deadline_ms >= 0) {
            int64_t now_ms = aic_rt_time_monotonic_ms();
            if (now_ms >= 0) {
                if (now_ms >= deadline_ms) {
                    if (out_sent != NULL) {
                        *out_sent = (int64_t)total;
                    }
                    return 4;
                }
                wait_timeout = deadline_ms - now_ms;
            }
        }

        int64_t waited = aic_rt_net_wait_fd(slot->fd, 0, wait_timeout);
        if (waited != 0) {
            if (out_sent != NULL) {
                *out_sent = (int64_t)total;
            }
            return waited;
        }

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
#ifdef EAGAIN
            if (err == EAGAIN) {
                continue;
            }
#endif
#ifdef EWOULDBLOCK
#if !defined(EAGAIN) || EWOULDBLOCK != EAGAIN
            if (err == EWOULDBLOCK) {
                continue;
            }
#endif
#endif
            if (out_sent != NULL) {
                *out_sent = (int64_t)total;
            }
            return aic_rt_net_map_errno(err);
        }
        if (n == 0) {
            if (out_sent != NULL) {
                *out_sent = (int64_t)total;
            }
            return 8;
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

int64_t aic_rt_net_tcp_recv(
    int64_t handle,
    int64_t max_bytes,
    int64_t timeout_ms,
    char** out_ptr,
    int64_t* out_len
) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("tcp_recv", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (max_bytes < 0 || timeout_ms < 0) {
        return 6;
    }
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
    }
    int64_t waited = aic_rt_net_wait_fd(slot->fd, 1, timeout_ms);
    if (waited != 0) {
        return waited;
    }
    size_t cap = (size_t)max_bytes;
    char* buffer = (char*)malloc(cap + 1);
    if (buffer == NULL) {
        return 7;
    }
    ssize_t n = recv(slot->fd, buffer, cap, 0);
    if (n < 0) {
        int err = aic_rt_net_last_socket_error();
        free(buffer);
        return aic_rt_net_map_errno(err);
    }
    if (n == 0) {
        free(buffer);
        return 8;
    }
    buffer[(size_t)n] = '\0';
    if (out_ptr != NULL) {
        *out_ptr = buffer;
    } else {
        free(buffer);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)n;
    }
    return 0;
}

/* A `TcpReader` owns the socket from now on. */
void aic_rt_net_tcp_own(int64_t handle) {
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot != NULL) {
        slot->owned = 1;
    }
}

int64_t aic_rt_net_tcp_close(int64_t handle) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_close", 2);
    aic_rt_socket_t fd = AIC_RT_INVALID_SOCKET;
    int64_t take = aic_rt_net_take_handle(
        handle,
        AIC_RT_NET_KIND_TCP_LISTENER,
        AIC_RT_NET_KIND_TCP_STREAM,
        &fd
    );
    if (take != 0) {
        return take;
    }
    return aic_rt_net_close_fd(fd);
}

int64_t aic_rt_net_tcp_set_nodelay(int64_t handle, int64_t enabled) {
    AIC_RT_SANDBOX_BLOCK_NET("tcp_set_nodelay", 2);
    if (enabled != 0 && enabled != 1) {
        return 6;
    }
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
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
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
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
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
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
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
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
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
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
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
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
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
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
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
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
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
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
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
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

    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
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
    if (out_ptr != NULL) {
        *out_ptr = text;
    } else {
        free(text);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)strlen(text);
    }
    return 0;
}

static int64_t aic_rt_net_tcp_shutdown_mode(int64_t handle, int how) {
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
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
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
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
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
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
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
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
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 6;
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
    char* addr = aic_rt_fs_copy_slice(addr_ptr, addr_len);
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
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_UDP) {
        return 6;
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
    if (out_ptr != NULL) {
        *out_ptr = text;
    } else {
        free(text);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)strlen(text);
    }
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
    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_UDP) {
        return 6;
    }

    char* addr = aic_rt_fs_copy_slice(addr_ptr, addr_len);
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

    AicNetSlot* slot = aic_rt_net_get_slot(handle);
    if (slot == NULL || slot->kind != AIC_RT_NET_KIND_UDP) {
        return 6;
    }

    int64_t waited = aic_rt_net_wait_fd(slot->fd, 1, timeout_ms);
    if (waited != 0) {
        return waited;
    }

    size_t cap = (size_t)max_bytes;
    char* payload = (char*)malloc(cap + 1);
    if (payload == NULL) {
        return 7;
    }
    struct sockaddr_storage from;
    socklen_t from_len = (socklen_t)sizeof(from);
    ssize_t got = recvfrom(
        slot->fd,
        payload,
        cap,
        0,
        (struct sockaddr*)&from,
        &from_len
    );
    if (got < 0) {
        int err = aic_rt_net_last_socket_error();
        free(payload);
        return aic_rt_net_map_errno(err);
    }
    payload[(size_t)got] = '\0';

    char* from_text = aic_rt_net_format_sockaddr((struct sockaddr*)&from, from_len);
    if (from_text == NULL) {
        free(payload);
        return 7;
    }

    if (out_from_ptr != NULL) {
        *out_from_ptr = from_text;
    } else {
        free(from_text);
    }
    if (out_from_len != NULL) {
        *out_from_len = (int64_t)strlen(from_text);
    }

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
    aic_rt_socket_t fd = AIC_RT_INVALID_SOCKET;
    int64_t take = aic_rt_net_take_handle(handle, AIC_RT_NET_KIND_UDP, AIC_RT_NET_KIND_UDP, &fd);
    if (take != 0) {
        return take;
    }
    return aic_rt_net_close_fd(fd);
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

    char* host = aic_rt_fs_copy_slice(host_ptr, host_len);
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
    if (first == NULL && first_len > 0) {
        return 7;
    }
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
    char* addr = aic_rt_fs_copy_slice(addr_ptr, addr_len);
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
    if (out == NULL) {
        freeaddrinfo(infos);
        return 7;
    }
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

#define AIC_RT_TLS_TABLE_CAP 128
#define AIC_RT_TLS_ASYNC_OP_CAP 256
#define AIC_RT_TLS_ASYNC_OP_SEND 1
#define AIC_RT_TLS_ASYNC_OP_RECV 2

typedef struct {
    int active;
#if AIC_RT_TLS_OPENSSL
    SSL* ssl;
    SSL_CTX* ctx;
#endif
    uint32_t use; /* see aic_rt_handle_make */
    aic_rt_socket_t fd;
    int64_t consumed_net_handle;
} AicTlsSlot;

typedef struct {
    int initialized;
    int active;
    int done;
    int claimed;
    int worker_running;
    int op_kind;
    int64_t tls_handle;
    int64_t max_bytes;
    int64_t timeout_ms;
    char* payload_ptr;
    int64_t payload_len;
    int64_t err_code;
    int64_t out_int;
    char* out_string_ptr;
    int64_t out_string_len;
    pthread_t worker;
    pthread_mutex_t mutex;
    pthread_cond_t cond;
} AicTlsAsyncOp;

static AicTlsSlot aic_rt_tls_table[AIC_RT_TLS_TABLE_CAP];
static AicTlsAsyncOp aic_rt_tls_async_ops[AIC_RT_TLS_ASYNC_OP_CAP];
static pthread_mutex_t aic_rt_tls_async_ops_mutex = PTHREAD_MUTEX_INITIALIZER;
/* Async TLS ops on one stream run on separate worker threads. OpenSSL forbids
   concurrent calls on one SSL object, so every SSL_read/SSL_write of an async
   op (with its SSL_get_error and errno capture) holds this lock. The lock also
   guards the per-stream count of running async ops: the first op switches the
   socket to non-blocking and the last one restores the mode it found, so one
   op never flips the mode under another. */
static pthread_mutex_t aic_rt_tls_async_io_mutex = PTHREAD_MUTEX_INITIALIZER;
static int64_t aic_rt_tls_async_io_users[AIC_RT_TLS_TABLE_CAP];
static int aic_rt_tls_async_io_restore_blocking[AIC_RT_TLS_TABLE_CAP];
static int64_t aic_rt_tls_table_limit = AIC_RT_TLS_TABLE_CAP;
static int64_t aic_rt_tls_async_op_limit = AIC_RT_TLS_ASYNC_OP_CAP;
static int aic_rt_tls_async_shutdown_requested = 0;
static pthread_once_t aic_rt_tls_limits_once = PTHREAD_ONCE_INIT;
#if AIC_RT_TLS_OPENSSL
static int aic_rt_tls_initialized = 0;
static int aic_rt_tls_warned_insecure = 0;
#endif

static void aic_rt_tls_limits_init(void) {
    aic_rt_tls_table_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_TLS_HANDLES",
        AIC_RT_TLS_TABLE_CAP,
        1,
        AIC_RT_TLS_TABLE_CAP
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

static void aic_rt_tls_reset_slot(AicTlsSlot* slot) {
    if (slot == NULL) {
        return;
    }
    slot->active = 0;
#if AIC_RT_TLS_OPENSSL
    slot->ssl = NULL;
    slot->ctx = NULL;
#endif
    slot->use += 1;
    slot->fd = AIC_RT_INVALID_SOCKET;
    slot->consumed_net_handle = 0;
}

static AicTlsSlot* aic_rt_tls_get_slot(int64_t handle) {
    aic_rt_tls_limits_ensure();
    int64_t index = aic_rt_handle_index(handle, aic_rt_tls_table_limit);
    if (index < 0) {
        return NULL;
    }
    AicTlsSlot* slot = &aic_rt_tls_table[index];
    if (!slot->active || !aic_rt_handle_is_current(handle, slot->use)) {
        return NULL;
    }
    return slot;
}

static int64_t aic_rt_tls_alloc_slot(
#if AIC_RT_TLS_OPENSSL
    SSL* ssl,
    SSL_CTX* ctx,
#endif
    aic_rt_socket_t fd,
    int64_t consumed_net_handle,
    int64_t* out_tls_handle
) {
    aic_rt_tls_limits_ensure();
    if (out_tls_handle != NULL) {
        *out_tls_handle = 0;
    }
    for (int64_t i = 0; i < aic_rt_tls_table_limit; ++i) {
        AicTlsSlot* slot = &aic_rt_tls_table[i];
        if (!slot->active) {
            slot->active = 1;
#if AIC_RT_TLS_OPENSSL
            slot->ssl = ssl;
            slot->ctx = ctx;
#endif
            slot->fd = fd;
            slot->consumed_net_handle = consumed_net_handle;
            if (out_tls_handle != NULL) {
                *out_tls_handle = aic_rt_handle_make(i, slot->use);
            }
            return 0;
        }
    }
    return 7;
}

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
    char* copy = aic_rt_fs_copy_slice(ptr, len);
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

static void aic_rt_tls_async_interrupt_handle(int64_t tls_handle) {
    AicTlsSlot* slot = aic_rt_tls_get_slot(tls_handle);
    if (slot == NULL || slot->fd == AIC_RT_INVALID_SOCKET) {
        return;
    }
    (void)shutdown(slot->fd, SHUT_RDWR);
}

static void aic_rt_tls_async_reset_op(AicTlsAsyncOp* op) {
    if (op == NULL) {
        return;
    }
    int worker_running = op->worker_running;
    if (op->payload_ptr != NULL) {
        free(op->payload_ptr);
        op->payload_ptr = NULL;
    }
    if (op->out_string_ptr != NULL) {
        free(op->out_string_ptr);
        op->out_string_ptr = NULL;
    }
    op->active = 0;
    op->done = 0;
    op->claimed = 0;
    op->worker_running = worker_running;
    op->op_kind = 0;
    op->tls_handle = 0;
    op->max_bytes = 0;
    op->timeout_ms = 0;
    op->payload_len = 0;
    op->err_code = 0;
    op->out_int = 0;
    op->out_string_len = 0;
    op->worker = (pthread_t)0;
}

static void aic_rt_tls_async_complete_op(
    int64_t op_handle,
    int64_t err_code,
    int64_t out_int,
    char* out_ptr,
    int64_t out_len
) {
    if (op_handle <= 0 || op_handle > aic_rt_tls_async_op_limit) {
        if (out_ptr != NULL) {
            free(out_ptr);
        }
        return;
    }
    AicTlsAsyncOp* op = &aic_rt_tls_async_ops[op_handle - 1];
    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        if (out_ptr != NULL) {
            free(out_ptr);
        }
        return;
    }
    if (op->active && !op->done) {
        op->err_code = err_code;
        op->out_int = out_int;
        op->out_string_ptr = out_ptr;
        op->out_string_len = out_len;
        op->done = 1;
        pthread_cond_broadcast(&op->cond);
    } else if (out_ptr != NULL) {
        free(out_ptr);
    }
    pthread_mutex_unlock(&op->mutex);
}

static int64_t aic_rt_tls_async_current_error(int64_t op_handle) {
    if (op_handle <= 0 || op_handle > aic_rt_tls_async_op_limit) {
        return 9;
    }
    AicTlsAsyncOp* op = &aic_rt_tls_async_ops[op_handle - 1];
    if (!op->initialized) {
        return 9;
    }
    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        return 7;
    }
    int64_t err = 0;
    if (!op->active) {
        err = 9;
    } else if (op->done) {
        err = op->err_code;
    }
    pthread_mutex_unlock(&op->mutex);
    return err;
}

static int64_t aic_rt_tls_async_wait_slice(int64_t timeout_ms, int64_t deadline_ms) {
    int64_t wait_timeout = timeout_ms;
    if (deadline_ms >= 0) {
        int64_t now_ms = aic_rt_time_monotonic_ms();
        if (now_ms >= 0) {
            if (now_ms >= deadline_ms) {
                return -1;
            }
            wait_timeout = deadline_ms - now_ms;
        }
    }
    if (wait_timeout > 25) {
        wait_timeout = 25;
    }
    if (wait_timeout < 0) {
        wait_timeout = 0;
    }
    return wait_timeout;
}

#if AIC_RT_TLS_OPENSSL
/* Registers an async op on `tls_handle`; returns 0 or a TLS error code. */
static int64_t aic_rt_tls_async_io_begin(int64_t tls_handle, AicTlsSlot* slot) {
    int64_t index = aic_rt_handle_index(tls_handle, AIC_RT_TLS_TABLE_CAP);
    if (pthread_mutex_lock(&aic_rt_tls_async_io_mutex) != 0) {
        return 7;
    }
    if (aic_rt_tls_async_io_users[index] == 0) {
        int prev_nonblocking = 0;
        int get_rc = aic_rt_net_get_nonblocking_state(slot->fd, &prev_nonblocking);
        if (get_rc != 0) {
            pthread_mutex_unlock(&aic_rt_tls_async_io_mutex);
            return aic_rt_tls_map_net_error(aic_rt_net_map_errno(get_rc));
        }
        aic_rt_tls_async_io_restore_blocking[index] = 0;
        if (prev_nonblocking == 0) {
            int set_rc = aic_rt_net_set_nonblocking_state(slot->fd, 1);
            if (set_rc != 0) {
                pthread_mutex_unlock(&aic_rt_tls_async_io_mutex);
                return aic_rt_tls_map_net_error(aic_rt_net_map_errno(set_rc));
            }
            aic_rt_tls_async_io_restore_blocking[index] = 1;
        }
    }
    aic_rt_tls_async_io_users[index] += 1;
    pthread_mutex_unlock(&aic_rt_tls_async_io_mutex);
    return 0;
}

static void aic_rt_tls_async_io_end(int64_t tls_handle, AicTlsSlot* slot) {
    int64_t index = aic_rt_handle_index(tls_handle, AIC_RT_TLS_TABLE_CAP);
    if (pthread_mutex_lock(&aic_rt_tls_async_io_mutex) != 0) {
        return;
    }
    if (aic_rt_tls_async_io_users[index] > 0) {
        aic_rt_tls_async_io_users[index] -= 1;
        if (aic_rt_tls_async_io_users[index] == 0
            && aic_rt_tls_async_io_restore_blocking[index]) {
            (void)aic_rt_net_set_nonblocking_state(slot->fd, 0);
            aic_rt_tls_async_io_restore_blocking[index] = 0;
        }
    }
    pthread_mutex_unlock(&aic_rt_tls_async_io_mutex);
}

/* One SSL_read or SSL_write under the async I/O lock. Returns the SSL call's
   result; `*out_ssl_error` is SSL_get_error's verdict and `*out_net_error` the
   mapped socket error for SSL_ERROR_SYSCALL (0 when errno was 0). */
static int aic_rt_tls_async_ssl_io(
    SSL* ssl,
    int is_write,
    void* buffer,
    int len,
    int* out_ssl_error,
    int64_t* out_net_error
) {
    *out_ssl_error = SSL_ERROR_SSL;
    *out_net_error = 0;
    if (pthread_mutex_lock(&aic_rt_tls_async_io_mutex) != 0) {
        return -1;
    }
    errno = 0;
    int rc = is_write ? SSL_write(ssl, buffer, len) : SSL_read(ssl, buffer, len);
    if (rc <= 0) {
        *out_ssl_error = SSL_get_error(ssl, rc);
        if (*out_ssl_error == SSL_ERROR_SYSCALL && errno != 0) {
            *out_net_error = aic_rt_net_map_errno(aic_rt_net_last_socket_error());
        }
    }
    pthread_mutex_unlock(&aic_rt_tls_async_io_mutex);
    return rc;
}
#endif

static int64_t aic_rt_tls_async_send_timeout(
    int64_t op_handle,
    int64_t tls_handle,
    const char* payload_ptr,
    int64_t payload_len,
    int64_t timeout_ms,
    int64_t* out_sent
) {
    if (out_sent != NULL) {
        *out_sent = 0;
    }
    if (payload_len < 0 || timeout_ms < 0 || (payload_len > 0 && payload_ptr == NULL)) {
        return 5;
    }

    AicTlsSlot* slot = aic_rt_tls_get_slot(tls_handle);
    if (slot == NULL || slot->fd == AIC_RT_INVALID_SOCKET) {
        return 5;
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    int64_t begin_err = aic_rt_tls_async_io_begin(tls_handle, slot);
    if (begin_err != 0) {
        return begin_err;
    }

    int64_t deadline_ms = -1;
    int64_t start_ms = aic_rt_time_monotonic_ms();
    if (start_ms >= 0) {
        if (timeout_ms > INT64_MAX - start_ms) {
            deadline_ms = INT64_MAX;
        } else {
            deadline_ms = start_ms + timeout_ms;
        }
    } else if (timeout_ms == 0) {
        aic_rt_tls_async_io_end(tls_handle, slot);
        return 8;
    }

    int64_t result = 7;
    size_t remaining = (size_t)payload_len;
    const unsigned char* cursor = (const unsigned char*)payload_ptr;
    size_t total = 0;
    while (remaining > 0) {
        int64_t cancel_err = aic_rt_tls_async_current_error(op_handle);
        if (cancel_err != 0) {
            result = cancel_err;
            goto cleanup;
        }

        size_t chunk = remaining > (size_t)INT_MAX ? (size_t)INT_MAX : remaining;
        int ssl_error = 0;
        int64_t net_error = 0;
        int rc = aic_rt_tls_async_ssl_io(
            slot->ssl,
            1,
            (void*)cursor,
            (int)chunk,
            &ssl_error,
            &net_error
        );
        if (rc > 0) {
            total += (size_t)rc;
            cursor += (size_t)rc;
            remaining -= (size_t)rc;
            continue;
        }

        if (ssl_error == SSL_ERROR_ZERO_RETURN) {
            result = 6;
            goto cleanup;
        }
        if (ssl_error == SSL_ERROR_SYSCALL) {
            result = net_error == 0 ? 6 : aic_rt_tls_map_net_error(net_error);
            goto cleanup;
        }
        if (ssl_error == SSL_ERROR_WANT_READ || ssl_error == SSL_ERROR_WANT_WRITE) {
            int64_t wait_timeout = aic_rt_tls_async_wait_slice(timeout_ms, deadline_ms);
            if (wait_timeout < 0) {
                result = 8;
                goto cleanup;
            }
            int64_t waited = aic_rt_net_wait_fd(
                slot->fd,
                ssl_error == SSL_ERROR_WANT_READ ? 1 : 0,
                wait_timeout
            );
            if (waited == 4) {
                continue;
            }
            if (waited != 0) {
                result = aic_rt_tls_map_net_error(waited);
                goto cleanup;
            }
            continue;
        }
        result = 7;
        goto cleanup;
    }
    result = 0;

cleanup:
    aic_rt_tls_async_io_end(tls_handle, slot);
    if (out_sent != NULL) {
        *out_sent = (int64_t)total;
    }
    return result;
#endif
}

static int64_t aic_rt_tls_async_recv(
    int64_t op_handle,
    int64_t tls_handle,
    int64_t max_bytes,
    int64_t timeout_ms,
    char** out_ptr,
    int64_t* out_len
) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (max_bytes < 0 || timeout_ms < 0) {
        return 5;
    }

    AicTlsSlot* slot = aic_rt_tls_get_slot(tls_handle);
    if (slot == NULL || slot->fd == AIC_RT_INVALID_SOCKET) {
        return 5;
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    int64_t begin_err = aic_rt_tls_async_io_begin(tls_handle, slot);
    if (begin_err != 0) {
        return begin_err;
    }

    int64_t deadline_ms = -1;
    int64_t start_ms = aic_rt_time_monotonic_ms();
    if (start_ms >= 0) {
        if (timeout_ms > INT64_MAX - start_ms) {
            deadline_ms = INT64_MAX;
        } else {
            deadline_ms = start_ms + timeout_ms;
        }
    } else if (timeout_ms == 0) {
        aic_rt_tls_async_io_end(tls_handle, slot);
        return 8;
    }

    size_t cap = (size_t)max_bytes;
    char* buffer = (char*)malloc(cap + 1);
    if (buffer == NULL) {
        aic_rt_tls_async_io_end(tls_handle, slot);
        return 7;
    }

    int64_t result = 7;
    int chunk = cap > (size_t)INT_MAX ? INT_MAX : (int)cap;
    for (;;) {
        int64_t cancel_err = aic_rt_tls_async_current_error(op_handle);
        if (cancel_err != 0) {
            result = cancel_err;
            break;
        }

        int64_t wait_timeout = aic_rt_tls_async_wait_slice(timeout_ms, deadline_ms);
        if (wait_timeout < 0) {
            result = 8;
            break;
        }

        int64_t waited = aic_rt_net_wait_fd(slot->fd, 1, wait_timeout);
        if (waited == 4) {
            continue;
        }
        if (waited != 0) {
            result = aic_rt_tls_map_net_error(waited);
            break;
        }

        int ssl_error = 0;
        int64_t net_error = 0;
        int rc = aic_rt_tls_async_ssl_io(slot->ssl, 0, buffer, chunk, &ssl_error, &net_error);
        if (rc > 0) {
            buffer[(size_t)rc] = '\0';
            if (out_ptr != NULL) {
                *out_ptr = buffer;
                buffer = NULL;
            }
            if (out_len != NULL) {
                *out_len = (int64_t)rc;
            }
            result = 0;
            break;
        }

        if (ssl_error == SSL_ERROR_ZERO_RETURN) {
            result = 6;
            break;
        }
        if (ssl_error == SSL_ERROR_SYSCALL) {
            result = net_error == 0 ? 6 : aic_rt_tls_map_net_error(net_error);
            break;
        }
        if (ssl_error == SSL_ERROR_WANT_READ || ssl_error == SSL_ERROR_WANT_WRITE) {
            continue;
        }
        result = 7;
        break;
    }

    if (buffer != NULL) {
        free(buffer);
    }
    aic_rt_tls_async_io_end(tls_handle, slot);
    return result;
#endif
}

static void* aic_rt_tls_async_worker_main(void* raw) {
    int64_t op_handle = (int64_t)(intptr_t)raw;
    if (op_handle <= 0 || op_handle > aic_rt_tls_async_op_limit) {
        return NULL;
    }
    AicTlsAsyncOp* op = &aic_rt_tls_async_ops[op_handle - 1];
    int64_t op_kind = 0;
    int64_t tls_handle = 0;
    int64_t max_bytes = 0;
    int64_t timeout_ms = 0;
    const char* payload_ptr = NULL;
    int64_t payload_len = 0;
    char* worker_payload_ptr = NULL;
    int have_lock = 0;
    int should_complete = 0;
    /* Declared before the first `goto unlock_then_finish` so the finish path
       never reads (or frees) an uninitialized value. */
    int64_t err = 5;
    int64_t out_int = 0;
    char* out_string_ptr = NULL;
    int64_t out_string_len = 0;

    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        return NULL;
    }
    have_lock = 1;
    if (!op->active || op->done) {
        should_complete = 0;
        goto unlock_then_finish;
    }
    op_kind = op->op_kind;
    tls_handle = op->tls_handle;
    max_bytes = op->max_bytes;
    timeout_ms = op->timeout_ms;
    payload_ptr = op->payload_ptr;
    payload_len = op->payload_len;
    if (op_kind == AIC_RT_TLS_ASYNC_OP_SEND && payload_len > 0) {
        worker_payload_ptr = aic_rt_copy_bytes(payload_ptr, (size_t)payload_len);
        if (worker_payload_ptr == NULL) {
            should_complete = 1;
            goto unlock_then_finish;
        }
        payload_ptr = worker_payload_ptr;
    }
    pthread_mutex_unlock(&op->mutex);
    have_lock = 0;

    should_complete = 1;

    if (op_kind == AIC_RT_TLS_ASYNC_OP_SEND) {
        err = aic_rt_tls_async_send_timeout(
            op_handle,
            tls_handle,
            payload_ptr,
            payload_len,
            timeout_ms,
            &out_int
        );
    } else if (op_kind == AIC_RT_TLS_ASYNC_OP_RECV) {
        err = aic_rt_tls_async_recv(
            op_handle,
            tls_handle,
            max_bytes,
            timeout_ms,
            &out_string_ptr,
            &out_string_len
        );
    }

unlock_then_finish:
    if (have_lock) {
        pthread_mutex_unlock(&op->mutex);
        have_lock = 0;
    }
    if (should_complete) {
        aic_rt_tls_async_complete_op(op_handle, err, out_int, out_string_ptr, out_string_len);
    } else if (out_string_ptr != NULL) {
        free(out_string_ptr);
    }
    if (worker_payload_ptr != NULL) {
        free(worker_payload_ptr);
    }
    lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc == 0) {
        op->worker_running = 0;
        pthread_cond_broadcast(&op->cond);
        pthread_mutex_unlock(&op->mutex);
    }
    return NULL;
}

static int64_t aic_rt_tls_async_alloc_slot_locked(void) {
    aic_rt_tls_limits_ensure();
    for (int64_t i = 0; i < aic_rt_tls_async_op_limit; ++i) {
        AicTlsAsyncOp* op = &aic_rt_tls_async_ops[i];
        if (op->active || op->worker_running) {
            continue;
        }
        if (!op->initialized) {
            if (pthread_mutex_init(&op->mutex, NULL) != 0) {
                return -2;
            }
            if (pthread_cond_init(&op->cond, NULL) != 0) {
                pthread_mutex_destroy(&op->mutex);
                return -2;
            }
            op->initialized = 1;
        }
        aic_rt_tls_async_reset_op(op);
        op->active = 1;
        return i;
    }
    return -1;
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

    int lock_rc = pthread_mutex_lock(&aic_rt_tls_async_ops_mutex);
    if (lock_rc != 0) {
        return 7;
    }
    if (aic_rt_tls_async_shutdown_requested) {
        pthread_mutex_unlock(&aic_rt_tls_async_ops_mutex);
        return 8;
    }
    int64_t slot_index = aic_rt_tls_async_alloc_slot_locked();
    if (slot_index == -1) {
        pthread_mutex_unlock(&aic_rt_tls_async_ops_mutex);
        return 8;
    }
    if (slot_index < 0) {
        pthread_mutex_unlock(&aic_rt_tls_async_ops_mutex);
        return 7;
    }

    AicTlsAsyncOp* op = &aic_rt_tls_async_ops[slot_index];
    op->op_kind = AIC_RT_TLS_ASYNC_OP_SEND;
    op->tls_handle = tls_handle;
    op->timeout_ms = timeout_ms;
    op->payload_ptr = aic_rt_copy_bytes(payload_ptr, (size_t)payload_len);
    if (payload_len > 0 && op->payload_ptr == NULL) {
        aic_rt_tls_async_reset_op(op);
        pthread_mutex_unlock(&aic_rt_tls_async_ops_mutex);
        return 7;
    }
    op->payload_len = payload_len;
    op->worker_running = 1;
    int64_t op_handle = slot_index + 1;

    int create_rc = pthread_create(
        &op->worker,
        NULL,
        aic_rt_tls_async_worker_main,
        (void*)(intptr_t)op_handle
    );
    if (create_rc != 0) {
        op->worker_running = 0;
        aic_rt_tls_async_reset_op(op);
        pthread_mutex_unlock(&aic_rt_tls_async_ops_mutex);
        return 7;
    }
    (void)pthread_detach(op->worker);
    pthread_mutex_unlock(&aic_rt_tls_async_ops_mutex);

    if (out_op != NULL) {
        *out_op = op_handle;
    }
    return 0;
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

    int lock_rc = pthread_mutex_lock(&aic_rt_tls_async_ops_mutex);
    if (lock_rc != 0) {
        return 7;
    }
    if (aic_rt_tls_async_shutdown_requested) {
        pthread_mutex_unlock(&aic_rt_tls_async_ops_mutex);
        return 8;
    }
    int64_t slot_index = aic_rt_tls_async_alloc_slot_locked();
    if (slot_index == -1) {
        pthread_mutex_unlock(&aic_rt_tls_async_ops_mutex);
        return 8;
    }
    if (slot_index < 0) {
        pthread_mutex_unlock(&aic_rt_tls_async_ops_mutex);
        return 7;
    }

    AicTlsAsyncOp* op = &aic_rt_tls_async_ops[slot_index];
    op->op_kind = AIC_RT_TLS_ASYNC_OP_RECV;
    op->tls_handle = tls_handle;
    op->max_bytes = max_bytes;
    op->timeout_ms = timeout_ms;
    op->worker_running = 1;
    int64_t op_handle = slot_index + 1;

    int create_rc = pthread_create(
        &op->worker,
        NULL,
        aic_rt_tls_async_worker_main,
        (void*)(intptr_t)op_handle
    );
    if (create_rc != 0) {
        op->worker_running = 0;
        aic_rt_tls_async_reset_op(op);
        pthread_mutex_unlock(&aic_rt_tls_async_ops_mutex);
        return 7;
    }
    (void)pthread_detach(op->worker);
    pthread_mutex_unlock(&aic_rt_tls_async_ops_mutex);

    if (out_op != NULL) {
        *out_op = op_handle;
    }
    return 0;
}

int64_t aic_rt_tls_async_wait_int(int64_t op_handle, int64_t timeout_ms, int64_t* out_value) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_wait_int", 2);
    aic_rt_tls_limits_ensure();
    if (out_value != NULL) {
        *out_value = 0;
    }
    if (timeout_ms < 0 || op_handle <= 0 || op_handle > aic_rt_tls_async_op_limit) {
        return 5;
    }
    AicTlsAsyncOp* op = &aic_rt_tls_async_ops[op_handle - 1];
    if (!op->initialized) {
        return 5;
    }
    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        return 7;
    }
    if (!op->active) {
        pthread_mutex_unlock(&op->mutex);
        return 5;
    }
    if (op->op_kind != AIC_RT_TLS_ASYNC_OP_SEND) {
        pthread_mutex_unlock(&op->mutex);
        return 5;
    }
    if (op->claimed) {
        pthread_mutex_unlock(&op->mutex);
        return 5;
    }
    op->claimed = 1;

    struct timespec deadline;
    int deadline_rc = aic_rt_net_async_make_deadline(timeout_ms, &deadline);
    if (deadline_rc != 0) {
        op->claimed = 0;
        pthread_mutex_unlock(&op->mutex);
        return 7;
    }
    while (!op->done || op->worker_running) {
        int wait_rc = pthread_cond_timedwait(&op->cond, &op->mutex, &deadline);
#ifdef ETIMEDOUT
        if (wait_rc == ETIMEDOUT) {
            op->claimed = 0;
            pthread_mutex_unlock(&op->mutex);
            return 8;
        }
#endif
        if (wait_rc != 0) {
            op->claimed = 0;
            pthread_mutex_unlock(&op->mutex);
            return 7;
        }
    }

    int64_t err = op->err_code;
    int64_t out = op->out_int;
    aic_rt_tls_async_reset_op(op);
    pthread_mutex_unlock(&op->mutex);
    if (err == 0 && out_value != NULL) {
        *out_value = out;
    }
    return err;
}

int64_t aic_rt_tls_async_wait_string(
    int64_t op_handle,
    int64_t timeout_ms,
    char** out_ptr,
    int64_t* out_len
) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_wait_string", 2);
    aic_rt_tls_limits_ensure();
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (timeout_ms < 0 || op_handle <= 0 || op_handle > aic_rt_tls_async_op_limit) {
        return 5;
    }
    AicTlsAsyncOp* op = &aic_rt_tls_async_ops[op_handle - 1];
    if (!op->initialized) {
        return 5;
    }
    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        return 7;
    }
    if (!op->active) {
        pthread_mutex_unlock(&op->mutex);
        return 5;
    }
    if (op->op_kind != AIC_RT_TLS_ASYNC_OP_RECV) {
        pthread_mutex_unlock(&op->mutex);
        return 5;
    }
    if (op->claimed) {
        pthread_mutex_unlock(&op->mutex);
        return 5;
    }
    op->claimed = 1;

    struct timespec deadline;
    int deadline_rc = aic_rt_net_async_make_deadline(timeout_ms, &deadline);
    if (deadline_rc != 0) {
        op->claimed = 0;
        pthread_mutex_unlock(&op->mutex);
        return 7;
    }
    while (!op->done || op->worker_running) {
        int wait_rc = pthread_cond_timedwait(&op->cond, &op->mutex, &deadline);
#ifdef ETIMEDOUT
        if (wait_rc == ETIMEDOUT) {
            op->claimed = 0;
            pthread_mutex_unlock(&op->mutex);
            return 8;
        }
#endif
        if (wait_rc != 0) {
            op->claimed = 0;
            pthread_mutex_unlock(&op->mutex);
            return 7;
        }
    }

    int64_t err = op->err_code;
    char* text = op->out_string_ptr;
    int64_t text_len = op->out_string_len;
    op->out_string_ptr = NULL;
    op->out_string_len = 0;
    aic_rt_tls_async_reset_op(op);
    pthread_mutex_unlock(&op->mutex);
    if (err != 0) {
        free(text);
        return err;
    }
    if (out_ptr != NULL) {
        *out_ptr = text;
    } else {
        free(text);
    }
    if (out_len != NULL) {
        *out_len = text_len;
    }
    return 0;
}

int64_t aic_rt_tls_async_cancel(int64_t op_handle, int64_t* out_cancelled) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_cancel", 2);
    aic_rt_tls_limits_ensure();
    if (out_cancelled != NULL) {
        *out_cancelled = 0;
    }
    if (op_handle <= 0 || op_handle > aic_rt_tls_async_op_limit) {
        return 5;
    }
    AicTlsAsyncOp* op = &aic_rt_tls_async_ops[op_handle - 1];
    if (!op->initialized) {
        return 5;
    }
    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        return 7;
    }
    if (!op->active) {
        pthread_mutex_unlock(&op->mutex);
        return 5;
    }
    if (op->done) {
        pthread_mutex_unlock(&op->mutex);
        return 0;
    }
    op->err_code = 9;
    op->out_int = 0;
    if (op->out_string_ptr != NULL) {
        free(op->out_string_ptr);
        op->out_string_ptr = NULL;
        op->out_string_len = 0;
    }
    op->done = 1;
    if (out_cancelled != NULL) {
        *out_cancelled = 1;
    }
    pthread_cond_broadcast(&op->cond);
    pthread_mutex_unlock(&op->mutex);
    return 0;
}

int64_t aic_rt_tls_async_shutdown(void) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_shutdown", 2);
    aic_rt_tls_limits_ensure();
    int lock_rc = pthread_mutex_lock(&aic_rt_tls_async_ops_mutex);
    if (lock_rc != 0) {
        return 7;
    }
    aic_rt_tls_async_shutdown_requested = 1;
    for (int64_t i = 0; i < aic_rt_tls_async_op_limit; ++i) {
        AicTlsAsyncOp* op = &aic_rt_tls_async_ops[i];
        if (!op->initialized) {
            continue;
        }
        int64_t interrupt_handle = 0;
        int op_lock_rc = pthread_mutex_lock(&op->mutex);
        if (op_lock_rc != 0) {
            continue;
        }
        if (op->active && !op->done) {
            interrupt_handle = op->tls_handle;
            op->err_code = 9;
            op->out_int = 0;
            if (op->out_string_ptr != NULL) {
                free(op->out_string_ptr);
                op->out_string_ptr = NULL;
                op->out_string_len = 0;
            }
            op->done = 1;
            pthread_cond_broadcast(&op->cond);
        }
        if (op->active && op->done && !op->claimed && !op->worker_running) {
            aic_rt_tls_async_reset_op(op);
        }
        pthread_mutex_unlock(&op->mutex);
        if (interrupt_handle > 0) {
            aic_rt_tls_async_interrupt_handle(interrupt_handle);
        }
    }
    aic_rt_tls_async_shutdown_requested = 0;
    pthread_mutex_unlock(&aic_rt_tls_async_ops_mutex);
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

    if (out_active_ops != NULL) {
        *out_active_ops = 0;
    }
    if (out_queue_depth != NULL) {
        *out_queue_depth = 0;
    }
    if (out_op_limit != NULL) {
        *out_op_limit = aic_rt_tls_async_op_limit;
    }
    if (out_queue_limit != NULL) {
        *out_queue_limit = 0;
    }

    int64_t active_ops = 0;
    int64_t occupied_ops = 0;
    int64_t op_limit = aic_rt_tls_async_op_limit;

    int lock_rc = pthread_mutex_lock(&aic_rt_tls_async_ops_mutex);
    if (lock_rc != 0) {
        return 7;
    }
    op_limit = aic_rt_tls_async_op_limit;
    for (int64_t i = 0; i < op_limit; ++i) {
        AicTlsAsyncOp* op = &aic_rt_tls_async_ops[i];
        if (!op->initialized) {
            continue;
        }
        int op_lock_rc = pthread_mutex_trylock(&op->mutex);
        if (op_lock_rc == 0) {
            if (op->active || op->worker_running) {
                occupied_ops += 1;
            }
            if (op->active && !op->done) {
                active_ops += 1;
            }
            pthread_mutex_unlock(&op->mutex);
            continue;
        }
#ifdef EBUSY
        if (op_lock_rc == EBUSY) {
            if (op->active || op->worker_running) {
                occupied_ops += 1;
            }
            if (op->active && !op->done) {
                active_ops += 1;
            }
            continue;
        }
#endif
        if (op_lock_rc != 0) {
            pthread_mutex_unlock(&aic_rt_tls_async_ops_mutex);
            return 7;
        }
    }
    pthread_mutex_unlock(&aic_rt_tls_async_ops_mutex);

    if (out_active_ops != NULL) {
        *out_active_ops = active_ops;
    }
    if (out_queue_depth != NULL) {
        *out_queue_depth = occupied_ops;
    }
    if (out_op_limit != NULL) {
        *out_op_limit = op_limit;
    }
    if (out_queue_limit != NULL) {
        *out_queue_limit = op_limit;
    }
    return 0;
}

#if AIC_RT_TLS_OPENSSL
static int aic_rt_tls_ensure_initialized(void) {
    if (aic_rt_tls_initialized) {
        return 1;
    }
#if OPENSSL_VERSION_NUMBER >= 0x10100000L
    if (OPENSSL_init_ssl(0, NULL) != 1) {
        return 0;
    }
#else
    SSL_library_init();
    SSL_load_error_strings();
    OpenSSL_add_ssl_algorithms();
#endif
    aic_rt_tls_initialized = 1;
    return 1;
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
    int64_t* out_tls_handle,
    int close_net_on_fail
) {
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

    AicNetSlot* net_slot = aic_rt_net_get_slot(tcp_handle);
    if (net_slot == NULL || net_slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 5;
    }
    aic_rt_socket_t fd = net_slot->fd;
    int nonblocking_state = 0;
    int nonblocking_rc = aic_rt_net_get_nonblocking_state(fd, &nonblocking_state);
    if (nonblocking_rc != 0) {
        return aic_rt_tls_map_net_error(aic_rt_net_map_errno(nonblocking_rc));
    }
    if (nonblocking_state != 0) {
        int restore_rc = aic_rt_net_set_nonblocking_state(fd, 0);
        if (restore_rc != 0) {
            return aic_rt_tls_map_net_error(aic_rt_net_map_errno(restore_rc));
        }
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
            if (SSL_CTX_load_verify_locations(ctx, ca_cert, NULL) != 1) {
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
        if (!aic_rt_tls_warned_insecure) {
            aic_rt_tls_warned_insecure = 1;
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
        if (SSL_CTX_use_certificate_file(ctx, client_cert, SSL_FILETYPE_PEM) != 1) {
            SSL_CTX_free(ctx);
            result = 5;
            goto cleanup;
        }
        if (SSL_CTX_use_PrivateKey_file(ctx, client_key, SSL_FILETYPE_PEM) != 1) {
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
        if (SSL_set_tlsext_host_name(ssl, server_name) != 1) {
            SSL_free(ssl);
            SSL_CTX_free(ctx);
            result = 5;
            goto cleanup;
        }
#if OPENSSL_VERSION_NUMBER >= 0x10002000L
        if (verify_server != 0) {
            X509_VERIFY_PARAM* param = SSL_get0_param(ssl);
            if (param == NULL || X509_VERIFY_PARAM_set1_host(param, server_name, 0) != 1) {
                SSL_free(ssl);
                SSL_CTX_free(ctx);
                result = 5;
                goto cleanup;
            }
            /* Match the host against subjectAltName only (RFC 6125). OpenSSL 3.x
               falls back to the subject CN when the certificate has no DNS SAN;
               OpenSSL 4.1 does not. The flag gives one behavior on both. */
#ifdef X509_CHECK_FLAG_NEVER_CHECK_SUBJECT
            X509_VERIFY_PARAM_set_hostflags(param, X509_CHECK_FLAG_NEVER_CHECK_SUBJECT);
#endif
        }
#endif
    }

    int connect_rc = SSL_connect(ssl);
    if (connect_rc != 1) {
        int ssl_error = SSL_get_error(ssl, connect_rc);
        result = aic_rt_tls_map_ssl_handshake_error(ssl, ssl_error, verify_server);
        SSL_free(ssl);
        SSL_CTX_free(ctx);
        goto cleanup;
    }

    result = aic_rt_tls_alloc_slot(ssl, ctx, fd, tcp_handle, out_tls_handle);
    if (result != 0) {
        SSL_shutdown(ssl);
        SSL_free(ssl);
        SSL_CTX_free(ctx);
        goto cleanup;
    }

    aic_rt_net_reset_handle_if_matches(tcp_handle, fd, AIC_RT_NET_KIND_TCP_STREAM);
#else
    result = 5;
#endif

cleanup:
    if (result != 0 && close_net_on_fail && tcp_handle > 0) {
        (void)aic_rt_net_tcp_close(tcp_handle);
    }
    free(ca_cert);
    free(client_cert);
    free(client_key);
    free(server_name);
    return result;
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
    int64_t* out_tls_handle,
    int close_net_on_fail
) {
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

    AicNetSlot* net_slot = aic_rt_net_get_slot(tcp_handle);
    if (net_slot == NULL || net_slot->kind != AIC_RT_NET_KIND_TCP_STREAM) {
        return 5;
    }
    aic_rt_socket_t fd = net_slot->fd;
    int nonblocking_state = 0;
    int nonblocking_rc = aic_rt_net_get_nonblocking_state(fd, &nonblocking_state);
    if (nonblocking_rc != 0) {
        return aic_rt_tls_map_net_error(aic_rt_net_map_errno(nonblocking_rc));
    }
    if (nonblocking_state != 0) {
        int restore_rc = aic_rt_net_set_nonblocking_state(fd, 0);
        if (restore_rc != 0) {
            return aic_rt_tls_map_net_error(aic_rt_net_map_errno(restore_rc));
        }
    }

    char* ca_cert = NULL;
    char* client_cert = NULL;
    char* client_key = NULL;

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

    int64_t result = 5;
#if AIC_RT_TLS_OPENSSL
    if (!aic_rt_tls_ensure_initialized()) {
        result = 7;
        goto cleanup;
    }
    SSL_CTX* ctx = SSL_CTX_new(TLS_server_method());
    if (ctx == NULL) {
        result = 7;
        goto cleanup;
    }
#ifdef TLS1_2_VERSION
    SSL_CTX_set_min_proto_version(ctx, TLS1_2_VERSION);
#endif

    if (client_cert == NULL || client_cert[0] == '\0' ||
        client_key == NULL || client_key[0] == '\0') {
        SSL_CTX_free(ctx);
        result = 5;
        goto cleanup;
    }
    if (SSL_CTX_use_certificate_file(ctx, client_cert, SSL_FILETYPE_PEM) != 1) {
        SSL_CTX_free(ctx);
        result = 5;
        goto cleanup;
    }
    if (SSL_CTX_use_PrivateKey_file(ctx, client_key, SSL_FILETYPE_PEM) != 1) {
        SSL_CTX_free(ctx);
        result = 5;
        goto cleanup;
    }
    if (SSL_CTX_check_private_key(ctx) != 1) {
        SSL_CTX_free(ctx);
        result = 5;
        goto cleanup;
    }

    if (verify_server != 0) {
        if (has_ca_cert == 0 || ca_cert == NULL || ca_cert[0] == '\0') {
            SSL_CTX_free(ctx);
            result = 5;
            goto cleanup;
        }
        if (SSL_CTX_load_verify_locations(ctx, ca_cert, NULL) != 1) {
            SSL_CTX_free(ctx);
            result = 2;
            goto cleanup;
        }
        SSL_CTX_set_verify(ctx, SSL_VERIFY_PEER | SSL_VERIFY_FAIL_IF_NO_PEER_CERT, NULL);
    } else {
        SSL_CTX_set_verify(ctx, SSL_VERIFY_NONE, NULL);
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

    int accept_rc = SSL_accept(ssl);
    if (accept_rc != 1) {
        int ssl_error = SSL_get_error(ssl, accept_rc);
        result = aic_rt_tls_map_ssl_handshake_error(ssl, ssl_error, verify_server);
        SSL_free(ssl);
        SSL_CTX_free(ctx);
        goto cleanup;
    }

    result = aic_rt_tls_alloc_slot(ssl, ctx, fd, tcp_handle, out_tls_handle);
    if (result != 0) {
        SSL_shutdown(ssl);
        SSL_free(ssl);
        SSL_CTX_free(ctx);
        goto cleanup;
    }

    aic_rt_net_reset_handle_if_matches(tcp_handle, fd, AIC_RT_NET_KIND_TCP_STREAM);
#else
    result = 5;
#endif

cleanup:
    if (result != 0 && close_net_on_fail && tcp_handle > 0) {
        (void)aic_rt_net_tcp_close(tcp_handle);
    }
    free(ca_cert);
    free(client_cert);
    free(client_key);
    return result;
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
    AIC_RT_SANDBOX_BLOCK_NET("tls_connect", 2);
    return aic_rt_tls_connect_core(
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
        out_tls_handle,
        0
    );
}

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
    int64_t tcp_handle = 0;
    int64_t connect_rc = aic_rt_net_tcp_connect(addr_ptr, addr_len, addr_cap, timeout_ms, &tcp_handle);
    if (connect_rc != 0) {
        return aic_rt_tls_map_net_error(connect_rc);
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
        out_tls_handle,
        1
    );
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
    int64_t tcp_handle = 0;
    int64_t accept_rc = aic_rt_net_tcp_accept(listener_handle, timeout_ms, &tcp_handle);
    if (accept_rc != 0) {
        return aic_rt_tls_map_net_error(accept_rc);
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
        out_tls_handle,
        1
    );
    return tls_rc;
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
    AicTlsSlot* slot = aic_rt_tls_get_slot(tls_handle);
    if (slot == NULL || slot->fd == AIC_RT_INVALID_SOCKET) {
        return 5;
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    size_t remaining = (size_t)payload_len;
    const unsigned char* cursor = (const unsigned char*)payload_ptr;
    size_t total = 0;
    while (remaining > 0) {
        size_t chunk = remaining > (size_t)INT_MAX ? (size_t)INT_MAX : remaining;
        errno = 0;
        int rc = SSL_write(slot->ssl, cursor, (int)chunk);
        if (rc > 0) {
            total += (size_t)rc;
            cursor += (size_t)rc;
            remaining -= (size_t)rc;
            continue;
        }
        int ssl_error = SSL_get_error(slot->ssl, rc);
        if (ssl_error == SSL_ERROR_ZERO_RETURN) {
            return 6;
        }
        if (ssl_error == SSL_ERROR_SYSCALL) {
            if (errno == 0) {
                return 6;
            }
            return aic_rt_tls_map_net_error(aic_rt_net_map_errno(aic_rt_net_last_socket_error()));
        }
        if (ssl_error == SSL_ERROR_WANT_READ || ssl_error == SSL_ERROR_WANT_WRITE) {
            continue;
        }
        return 7;
    }
    if (out_sent != NULL) {
        *out_sent = (int64_t)total;
    }
    return 0;
#endif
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
    AicTlsSlot* slot = aic_rt_tls_get_slot(tls_handle);
    if (slot == NULL || slot->fd == AIC_RT_INVALID_SOCKET) {
        return 5;
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    int64_t deadline_ms = -1;
    int64_t start_ms = aic_rt_time_monotonic_ms();
    if (start_ms >= 0) {
        if (timeout_ms > INT64_MAX - start_ms) {
            deadline_ms = INT64_MAX;
        } else {
            deadline_ms = start_ms + timeout_ms;
        }
    }

    size_t remaining = (size_t)payload_len;
    const unsigned char* cursor = (const unsigned char*)payload_ptr;
    size_t total = 0;
    while (remaining > 0) {
        size_t chunk = remaining > (size_t)INT_MAX ? (size_t)INT_MAX : remaining;
        errno = 0;
        int rc = SSL_write(slot->ssl, cursor, (int)chunk);
        if (rc > 0) {
            total += (size_t)rc;
            cursor += (size_t)rc;
            remaining -= (size_t)rc;
            continue;
        }

        int ssl_error = SSL_get_error(slot->ssl, rc);
        if (ssl_error == SSL_ERROR_ZERO_RETURN) {
            if (out_sent != NULL) {
                *out_sent = (int64_t)total;
            }
            return 6;
        }
        if (ssl_error == SSL_ERROR_SYSCALL) {
            if (out_sent != NULL) {
                *out_sent = (int64_t)total;
            }
            if (errno == 0) {
                return 6;
            }
            return aic_rt_tls_map_net_error(aic_rt_net_map_errno(aic_rt_net_last_socket_error()));
        }
        if (ssl_error == SSL_ERROR_WANT_READ || ssl_error == SSL_ERROR_WANT_WRITE) {
            int64_t wait_timeout = timeout_ms;
            if (deadline_ms >= 0) {
                int64_t now_ms = aic_rt_time_monotonic_ms();
                if (now_ms >= 0) {
                    if (now_ms >= deadline_ms) {
                        if (out_sent != NULL) {
                            *out_sent = (int64_t)total;
                        }
                        return 8;
                    }
                    wait_timeout = deadline_ms - now_ms;
                }
            }
            int want_read = ssl_error == SSL_ERROR_WANT_READ ? 1 : 0;
            int64_t waited = aic_rt_net_wait_fd(slot->fd, want_read, wait_timeout);
            if (waited != 0) {
                if (out_sent != NULL) {
                    *out_sent = (int64_t)total;
                }
                return aic_rt_tls_map_net_error(waited);
            }
            continue;
        }
        if (out_sent != NULL) {
            *out_sent = (int64_t)total;
        }
        return 7;
    }
    if (out_sent != NULL) {
        *out_sent = (int64_t)total;
    }
    return 0;
#endif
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
    AicTlsSlot* slot = aic_rt_tls_get_slot(tls_handle);
    if (slot == NULL || slot->fd == AIC_RT_INVALID_SOCKET) {
        return 5;
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    int64_t deadline_ms = -1;
    if (timeout_ms > 0) {
        int64_t now_ms = aic_rt_time_monotonic_ms();
        if (now_ms >= 0 && now_ms <= INT64_MAX - timeout_ms) {
            deadline_ms = now_ms + timeout_ms;
        }
    }

    size_t cap = (size_t)max_bytes;
    char* buffer = (char*)malloc(cap + 1);
    if (buffer == NULL) {
        return 7;
    }
    int chunk = cap > (size_t)INT_MAX ? INT_MAX : (int)cap;
    for (;;) {
        int64_t wait_timeout = timeout_ms;
        if (deadline_ms >= 0) {
            int64_t now_ms = aic_rt_time_monotonic_ms();
            if (now_ms >= 0) {
                if (now_ms >= deadline_ms) {
                    free(buffer);
                    return 8;
                }
                wait_timeout = deadline_ms - now_ms;
            }
        }

        int64_t waited = aic_rt_net_wait_fd(slot->fd, 1, wait_timeout);
        if (waited != 0) {
            free(buffer);
            return aic_rt_tls_map_net_error(waited);
        }

        errno = 0;
        int rc = SSL_read(slot->ssl, buffer, chunk);
        if (rc > 0) {
            buffer[(size_t)rc] = '\0';
            if (out_ptr != NULL) {
                *out_ptr = buffer;
            } else {
                free(buffer);
            }
            if (out_len != NULL) {
                *out_len = (int64_t)rc;
            }
            return 0;
        }

        int ssl_error = SSL_get_error(slot->ssl, rc);
        if (ssl_error == SSL_ERROR_ZERO_RETURN) {
            free(buffer);
            return 6;
        }
        if (ssl_error == SSL_ERROR_SYSCALL) {
            free(buffer);
            if (errno == 0) {
                return 6;
            }
            return aic_rt_tls_map_net_error(aic_rt_net_map_errno(aic_rt_net_last_socket_error()));
        }
        if (ssl_error == SSL_ERROR_WANT_READ || ssl_error == SSL_ERROR_WANT_WRITE) {
            continue;
        }
        free(buffer);
        return 7;
    }
#endif
}

int64_t aic_rt_tls_close(int64_t tls_handle) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_close", 2);
    AicTlsSlot* slot = aic_rt_tls_get_slot(tls_handle);
    if (slot == NULL) {
        return 5;
    }
    aic_rt_socket_t fd = slot->fd;
#if AIC_RT_TLS_OPENSSL
    SSL* ssl = slot->ssl;
    SSL_CTX* ctx = slot->ctx;
#endif
    aic_rt_tls_reset_slot(slot);
#if AIC_RT_TLS_OPENSSL
    if (ssl != NULL) {
        (void)SSL_shutdown(ssl);
        SSL_free(ssl);
    }
    if (ctx != NULL) {
        SSL_CTX_free(ctx);
    }
#endif
    if (fd >= 0) {
        int64_t close_rc = aic_rt_net_close_fd(fd);
        return aic_rt_tls_map_net_error(close_rc);
    }
    return 0;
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
        if (grown == NULL) {
            return 7;
        }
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
    if (copy == NULL) {
        return 7;
    }
    (*items)[*len].ptr = copy;
    (*items)[*len].len = (int64_t)text_len;
    (*items)[*len].cap = (int64_t)text_len;
    *len += 1;
    return 0;
}

#if AIC_RT_TLS_OPENSSL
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
    if (out == NULL) {
        return 7;
    }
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
    AicTlsSlot* slot = aic_rt_tls_get_slot(tls_handle);
    if (slot == NULL) {
        return 5;
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    X509* cert = SSL_get_peer_certificate(slot->ssl);
    if (cert == NULL) {
        return 6;
    }
    int64_t rc = aic_rt_tls_peer_name_copy(X509_get_subject_name(cert), out_ptr, out_len);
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
    AicTlsSlot* slot = aic_rt_tls_get_slot(tls_handle);
    if (slot == NULL) {
        return 5;
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    X509* cert = SSL_get_peer_certificate(slot->ssl);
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
    AicTlsSlot* slot = aic_rt_tls_get_slot(tls_handle);
    if (slot == NULL) {
        return 5;
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    X509* cert = SSL_get_peer_certificate(slot->ssl);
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
    if (out == NULL) {
        return 7;
    }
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

int64_t aic_rt_tls_peer_san_entries(int64_t tls_handle, char** out_ptr, int64_t* out_count) {
    AIC_RT_CLEAR_OUT(out_ptr);
    AIC_RT_SANDBOX_BLOCK_NET("tls_peer_san_entries", 2);
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_count != NULL) {
        *out_count = 0;
    }
    AicTlsSlot* slot = aic_rt_tls_get_slot(tls_handle);
    if (slot == NULL) {
        return 5;
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    X509* cert = SSL_get_peer_certificate(slot->ssl);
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
    AicTlsSlot* slot = aic_rt_tls_get_slot(tls_handle);
    if (slot == NULL) {
        return 5;
    }
#if !AIC_RT_TLS_OPENSSL
    return 5;
#else
    int version = SSL_version(slot->ssl);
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
    if (op_handle <= 0 || op_handle > aic_rt_net_async_op_limit) {
        return 6;
    }
    AicNetAsyncOp* op = &aic_rt_net_async_ops[op_handle - 1];
    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        return aic_rt_net_map_errno(lock_rc);
    }
    if (!op->active) {
        pthread_mutex_unlock(&op->mutex);
        return 1;
    }
    if (op->op_kind != AIC_RT_NET_ASYNC_OP_ACCEPT && op->op_kind != AIC_RT_NET_ASYNC_OP_SEND) {
        pthread_mutex_unlock(&op->mutex);
        return 6;
    }
    if (op->claimed) {
        pthread_mutex_unlock(&op->mutex);
        return 1;
    }
    if (!op->done) {
        pthread_mutex_unlock(&op->mutex);
        return -1;
    }

    int64_t err = op->err_code;
    int64_t out = op->out_int;
    aic_rt_net_async_reset_op(op);
    pthread_mutex_unlock(&op->mutex);
    if (err == 0 && out_value != NULL) {
        *out_value = out;
    }
    return err;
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
    if (op_handle <= 0 || op_handle > aic_rt_net_async_op_limit) {
        return 6;
    }
    AicNetAsyncOp* op = &aic_rt_net_async_ops[op_handle - 1];
    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        return aic_rt_net_map_errno(lock_rc);
    }
    if (!op->active) {
        pthread_mutex_unlock(&op->mutex);
        return 1;
    }
    if (op->op_kind != AIC_RT_NET_ASYNC_OP_RECV) {
        pthread_mutex_unlock(&op->mutex);
        return 6;
    }
    if (op->claimed) {
        pthread_mutex_unlock(&op->mutex);
        return 1;
    }
    if (!op->done) {
        pthread_mutex_unlock(&op->mutex);
        return -1;
    }

    int64_t err = op->err_code;
    char* text = op->out_string_ptr;
    int64_t text_len = op->out_string_len;
    op->out_string_ptr = NULL;
    op->out_string_len = 0;
    aic_rt_net_async_reset_op(op);
    pthread_mutex_unlock(&op->mutex);
    if (err == 0) {
        if (out_ptr != NULL) {
            *out_ptr = text;
        } else {
            free(text);
        }
        if (out_len != NULL) {
            *out_len = text_len;
        }
    } else {
        free(text);
    }
    return err;
}

int64_t aic_rt_tls_async_poll_int_once(int64_t op_handle, int64_t* out_value) {
    AIC_RT_SANDBOX_BLOCK_NET("tls_async_poll_int_once", 2);
    aic_rt_tls_limits_ensure();
    if (out_value != NULL) {
        *out_value = 0;
    }
    if (op_handle <= 0 || op_handle > aic_rt_tls_async_op_limit) {
        return 5;
    }
    AicTlsAsyncOp* op = &aic_rt_tls_async_ops[op_handle - 1];
    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        return 7;
    }
    if (!op->active) {
        pthread_mutex_unlock(&op->mutex);
        return 5;
    }
    if (op->op_kind != AIC_RT_TLS_ASYNC_OP_SEND) {
        pthread_mutex_unlock(&op->mutex);
        return 5;
    }
    if (op->claimed) {
        pthread_mutex_unlock(&op->mutex);
        return 5;
    }
    if (!op->done) {
        pthread_mutex_unlock(&op->mutex);
        return -1;
    }

    int64_t err = op->err_code;
    int64_t out = op->out_int;
    aic_rt_tls_async_reset_op(op);
    pthread_mutex_unlock(&op->mutex);
    if (err == 0 && out_value != NULL) {
        *out_value = out;
    }
    return err;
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
    if (op_handle <= 0 || op_handle > aic_rt_tls_async_op_limit) {
        return 5;
    }
    AicTlsAsyncOp* op = &aic_rt_tls_async_ops[op_handle - 1];
    int lock_rc = pthread_mutex_lock(&op->mutex);
    if (lock_rc != 0) {
        return 7;
    }
    if (!op->active) {
        pthread_mutex_unlock(&op->mutex);
        return 5;
    }
    if (op->op_kind != AIC_RT_TLS_ASYNC_OP_RECV) {
        pthread_mutex_unlock(&op->mutex);
        return 5;
    }
    if (op->claimed) {
        pthread_mutex_unlock(&op->mutex);
        return 5;
    }
    if (!op->done) {
        pthread_mutex_unlock(&op->mutex);
        return -1;
    }

    int64_t err = op->err_code;
    char* text = op->out_string_ptr;
    int64_t text_len = op->out_string_len;
    op->out_string_ptr = NULL;
    op->out_string_len = 0;
    aic_rt_tls_async_reset_op(op);
    pthread_mutex_unlock(&op->mutex);
    if (err == 0) {
        if (out_ptr != NULL) {
            *out_ptr = text;
        } else {
            free(text);
        }
        if (out_len != NULL) {
            *out_len = text_len;
        }
    } else {
        free(text);
    }
    return err;
}

int64_t aic_rt_async_poll_int(int64_t op_handle, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    int saw_timeout = 0;
    for (;;) {
        int64_t err = aic_rt_net_async_wait_int(op_handle, AIC_RT_ASYNC_POLL_SLICE_MS, out_value);
        if (err == 4) {
            saw_timeout = 1;
            aic_rt_time_sleep_ms(1);
            continue;
        }
        if (err == 1 && saw_timeout) {
            // Timed-out operation completion can consume the slot and surface as NotFound.
            return 4;
        }
        return err;
    }
}

int64_t aic_rt_async_poll_string(int64_t op_handle, char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    int saw_timeout = 0;
    for (;;) {
        int64_t err = aic_rt_net_async_wait_string(
            op_handle,
            AIC_RT_ASYNC_POLL_SLICE_MS,
            out_ptr,
            out_len
        );
        if (err == 4) {
            saw_timeout = 1;
            aic_rt_time_sleep_ms(1);
            continue;
        }
        if (err == 1 && saw_timeout) {
            // Timed-out operation completion can consume the slot and surface as NotFound.
            return 4;
        }
        return err;
    }
}

#define AIC_RT_JSON_KIND_NULL 0L
#define AIC_RT_JSON_KIND_BOOL 1L
#define AIC_RT_JSON_KIND_NUMBER 2L
#define AIC_RT_JSON_KIND_STRING 3L
#define AIC_RT_JSON_KIND_ARRAY 4L
#define AIC_RT_JSON_KIND_OBJECT 5L

typedef struct {
    char* key;
    const char* value_ptr;
    size_t value_len;
    int64_t value_kind;
    int value_owned;
} AicJsonObjectEntry;

static int aic_rt_json_is_space(char ch) {
    return ch == ' ' || ch == '\n' || ch == '\r' || ch == '\t';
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

static int64_t aic_rt_json_parse_string_token(const char* text, size_t len, size_t* pos) {
    if (*pos >= len || text[*pos] != '"') {
        return 1;
    }
    *pos += 1;
    while (*pos < len) {
        char ch = text[*pos];
        *pos += 1;
        if (ch == '"') {
            return 0;
        }
        if ((unsigned char)ch < 0x20) {
            return 1;
        }
        if (ch == '\\') {
            if (*pos >= len) {
                return 1;
            }
            char esc = text[*pos];
            *pos += 1;
            switch (esc) {
                case '"':
                case '\\':
                case '/':
                case 'b':
                case 'f':
                case 'n':
                case 'r':
                case 't':
                    break;
                case 'u':
                    for (int i = 0; i < 4; ++i) {
                        if (*pos >= len || aic_rt_json_hex_value(text[*pos]) < 0) {
                            return 1;
                        }
                        *pos += 1;
                    }
                    break;
                default:
                    return 1;
            }
        }
    }
    return 1;
}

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
