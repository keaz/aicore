    const char* needle_ptr,
    int64_t needle_len,
    int64_t needle_cap,
    int64_t* out_index
) {
    if (out_index != NULL) {
        *out_index = 0;
    }
    if (!aic_rt_string_slice_valid_cap(s_ptr, s_len, s_cap) ||
        !aic_rt_string_slice_valid_cap(needle_ptr, needle_len, needle_cap)) {
        return 0;
    }
    int64_t found = aic_rt_string_find_first_raw(
        s_ptr,
        (size_t)s_len,
        needle_ptr,
        (size_t)needle_len,
        0
    );
    if (found < 0) {
        return 0;
    }
    if (out_index != NULL) {
        *out_index = found;
    }
    return 1;
}

int64_t aic_rt_string_last_index_of(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    const char* needle_ptr,
    int64_t needle_len,
    int64_t needle_cap,
    int64_t* out_index
) {
    if (out_index != NULL) {
        *out_index = 0;
    }
    if (!aic_rt_string_slice_valid_cap(s_ptr, s_len, s_cap) ||
        !aic_rt_string_slice_valid_cap(needle_ptr, needle_len, needle_cap)) {
        return 0;
    }
    int64_t found = aic_rt_string_find_last_raw(
        s_ptr,
        (size_t)s_len,
        needle_ptr,
        (size_t)needle_len
    );
    if (found < 0) {
        return 0;
    }
    if (out_index != NULL) {
        *out_index = found;
    }
    return 1;
}

/* Moves `cursor` over up to `count` characters and returns how many there were. */
static int64_t aic_rt_string_walk(const char* s_ptr, size_t n, size_t* cursor, int64_t count) {
    size_t at = *cursor;
    int64_t passed = 0;
    while (passed < count && at < n) {
        uint64_t eight = 0;
        if (n - at >= sizeof(eight) && count - passed >= (int64_t)sizeof(eight)) {
            memcpy(&eight, s_ptr + at, sizeof(eight));
            if ((eight & UINT64_C(0x8080808080808080)) == 0) {
                at += sizeof(eight);
                passed += (int64_t)sizeof(eight);
                continue;
            }
        }
        at += aic_rt_string_char_width((const unsigned char*)(s_ptr + at), n - at);
        passed += 1;
    }
    *cursor = at;
    return passed;
}

/* Reads the text only up to `end`: a part near the start of a long text is cheap. The bytes stay
 * as they are, also those that belong to no character. */
void aic_rt_string_substring(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    int64_t start,
    int64_t end,
    char** out_ptr,
    int64_t* out_len
) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (!aic_rt_string_slice_valid_cap(s_ptr, s_len, s_cap)) {
        aic_rt_string_runtime_panic("substring", "INVALID_INPUT", "invalid-string-slice");
        return;
    }
    int64_t from = start < 0 ? 0 : start;
    size_t n = (size_t)s_len;
    size_t start_byte = 0;
    size_t end_byte = 0;
    if (end > from) {
        aic_rt_string_walk(s_ptr, n, &start_byte, from);
        end_byte = start_byte;
        aic_rt_string_walk(s_ptr, n, &end_byte, end - from);
    }
    size_t part_len = end_byte - start_byte;
    if (part_len == 0) {
        aic_rt_write_empty_string_out(out_ptr, out_len);
        return;
    }
    char* out = aic_rt_copy_bytes(s_ptr + start_byte, part_len);
    aic_rt_write_text_out(out_ptr, out_len, out, part_len);
}

void aic_rt_string_byte_substring(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    int64_t start,
    int64_t end,
    char** out_ptr,
    int64_t* out_len
) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (!aic_rt_string_slice_valid_cap(s_ptr, s_len, s_cap)) {
        aic_rt_string_runtime_panic("byte_substring", "INVALID_INPUT", "invalid-byte-slice");
        return;
    }
    int64_t clamped_start = start < 0 ? 0 : start;
    int64_t clamped_end = end < 0 ? 0 : end;
    if (clamped_start > s_len) {
        clamped_start = s_len;
    }
    if (clamped_end > s_len) {
        clamped_end = s_len;
    }
    if (clamped_end <= clamped_start) {
        aic_rt_write_empty_string_out(out_ptr, out_len);
        return;
    }
    size_t part_len = (size_t)(clamped_end - clamped_start);
    char* out = aic_rt_copy_bytes(s_ptr + clamped_start, part_len);
    aic_rt_write_text_out(out_ptr, out_len, out, part_len);
}

int64_t aic_rt_string_char_at(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    int64_t index,
    char** out_ptr,
    int64_t* out_len
) {
    (void)s_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (!aic_rt_string_slice_valid(s_ptr, s_len) || index < 0) {
        return 0;
    }

    size_t n = (size_t)s_len;
    size_t start = 0;
    if (aic_rt_string_walk(s_ptr, n, &start, index) != index || start == n) {
        return 0;
    }
    const char* bytes = s_ptr + start;
    size_t width = aic_rt_string_char_width((const unsigned char*)bytes, n - start);
    if (width == 1 && (unsigned char)bytes[0] > 0x7F) {
        bytes = AIC_RT_REPLACEMENT_UTF8;
        width = 3;
    }
    aic_rt_write_text_out(out_ptr, out_len, aic_rt_copy_bytes(bytes, width), width);
    return 1;
}

int64_t aic_rt_string_compare(
    const char* lhs_ptr,
    int64_t lhs_len,
    int64_t lhs_cap,
    const char* rhs_ptr,
    int64_t rhs_len,
    int64_t rhs_cap
) {
    (void)lhs_cap;
    (void)rhs_cap;
    if (!aic_rt_string_slice_valid(lhs_ptr, lhs_len) ||
        !aic_rt_string_slice_valid(rhs_ptr, rhs_len)) {
        return 0;
    }
    return (int64_t)aic_rt_map_key_compare_raw(lhs_ptr, lhs_len, rhs_ptr, rhs_len);
}

void aic_rt_string_concat(
    const char* lhs_ptr,
    int64_t lhs_len,
    int64_t lhs_cap,
    const char* rhs_ptr,
    int64_t rhs_len,
    int64_t rhs_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)lhs_cap;
    (void)rhs_cap;
    size_t left = aic_rt_string_slice_valid(lhs_ptr, lhs_len) ? (size_t)lhs_len : 0;
    size_t right = aic_rt_string_slice_valid(rhs_ptr, rhs_len) ? (size_t)rhs_len : 0;
    char* joined = (char*)malloc(left + right + 1);
    if (left > 0) {
        memcpy(joined, lhs_ptr, left);
    }
    if (right > 0) {
        memcpy(joined + left, rhs_ptr, right);
    }
    joined[left + right] = '\0';
    if (out_len != NULL) {
        *out_len = (int64_t)(left + right);
    }
    if (out_ptr != NULL) {
        *out_ptr = joined;
    } else {
        free(joined);
    }
}

/* The least capacity of a text that grows. */
#define AIC_RT_STRING_MIN_CAP 15

/* Room for `need` bytes and a zero byte, of which the first `left` ones are those
 * of `text`. This is the storage of `text` when nobody else has it and it has the
 * room. Otherwise it is new storage, and the caller releases the old one once it
 * has read everything that can point into it. With `leaves_room`, new storage is
 * at least twice as large as the old one, so that a text that grows in many steps
 * is copied once for each of its bytes on average. */
static char* aic_rt_string_room(AicString* text, size_t left, size_t need, int64_t leaves_room) {
    size_t cap = need;
    if (text->ptr != NULL && aic_rt_own(text->ptr)) {
        size_t old_cap = (size_t)text->cap;
        if (need <= old_cap) {
            return (char*)(uintptr_t)text->ptr;
        }
        /* Text that grew before has more room than bytes. */
        if ((leaves_room != 0 || old_cap > left) && old_cap <= (size_t)INT64_MAX / 2) {
            cap = old_cap * 2 > need ? old_cap * 2 : need;
            cap = cap < AIC_RT_STRING_MIN_CAP ? AIC_RT_STRING_MIN_CAP : cap;
        }
    }
    char* room = (char*)malloc(cap + 1);
    if (left > 0) {
        memcpy(room, text->ptr, left);
    }
    text->cap = (int64_t)cap;
    return room;
}

/* `text` gets its new bytes, which are in `room`. */
static void aic_rt_string_put(AicString* text, char* room, size_t len) {
    const char* before = text->ptr;
    room[len] = '\0';
    text->ptr = room;
    text->len = (int64_t)len;
    if (before != room) {
        aic_rt_release((void*)(uintptr_t)before, NULL);
    }
}

/* `*text = *text + rhs`. Takes over the reference in `text` and leaves the only
 * reference to the joined text there. `rhs` can be the same text. */
void aic_rt_string_append(
    AicString* text,
    const char* rhs_ptr,
    int64_t rhs_len,
    int64_t leaves_room
) {
    size_t left = aic_rt_string_slice_valid(text->ptr, text->len) ? (size_t)text->len : 0;
    size_t right = aic_rt_string_slice_valid(rhs_ptr, rhs_len) ? (size_t)rhs_len : 0;
    if (right == 0) {
        return;
    }
    char* room = aic_rt_string_room(text, left, left + right, leaves_room);
    memcpy(room + left, rhs_ptr, right);
    aic_rt_string_put(text, room, left + right);
}

void aic_rt_string_i128_to_string(__int128 value, int64_t is_unsigned, char** out_ptr, int64_t* out_len) {
    char buffer[AIC_RT_INT_TEXT_MAX];
    char* end = buffer + sizeof(buffer);
    char* text = aic_rt_int_text(value, is_unsigned != 0, end);
    size_t len = (size_t)(end - text);
    aic_rt_write_text_out(out_ptr, out_len, aic_rt_copy_bytes(text, len), len);
}

/* The room on the stack for the text of a number in an f-string. The compiler has the
 * same number in `NUMBER_ROOM`. */
#define AIC_RT_NUMBER_ROOM 40
_Static_assert(AIC_RT_NUMBER_ROOM >= AIC_RT_FLOAT_TEXT_MAX, "a float has to fit");
/* AIC_RT_INT_TEXT_MAX has one more byte, for the end of a line. */
_Static_assert(AIC_RT_NUMBER_ROOM == AIC_RT_INT_TEXT_MAX - 1, "an integer has to fit");

/* Writes the text of an integer to the end of `room` and returns its length. */
int64_t aic_rt_int_text_to(__int128 value, int64_t is_unsigned, char* room) {
    char* end = room + AIC_RT_NUMBER_ROOM;
    return (int64_t)(end - aic_rt_int_text(value, is_unsigned != 0, end));
}

/* Writes the text of a float to the start of `room` and returns its length. */
int64_t aic_rt_float_text_to(double value, int64_t is_single, char* room) {
    return (int64_t)aic_rt_float_text(value, is_single != 0, room);
}

void aic_rt_string_from_char(int32_t code, char** out_ptr, int64_t* out_len) {
    char buffer[4];
    size_t n = 0;
    uint32_t c = (uint32_t)code;
    if (c < 0x80) {
        buffer[n++] = (char)c;
    } else if (c < 0x800) {
        buffer[n++] = (char)(0xC0 | (c >> 6));
        buffer[n++] = (char)(0x80 | (c & 0x3F));
    } else if (c < 0x10000) {
        buffer[n++] = (char)(0xE0 | (c >> 12));
        buffer[n++] = (char)(0x80 | ((c >> 6) & 0x3F));
        buffer[n++] = (char)(0x80 | (c & 0x3F));
    } else {
        buffer[n++] = (char)(0xF0 | (c >> 18));
        buffer[n++] = (char)(0x80 | ((c >> 12) & 0x3F));
        buffer[n++] = (char)(0x80 | ((c >> 6) & 0x3F));
        buffer[n++] = (char)(0x80 | (c & 0x3F));
    }
    aic_rt_write_text_out(out_ptr, out_len, aic_rt_copy_bytes(buffer, n), n);
}

int64_t aic_rt_bytes_byte_at(const char* data_ptr, int64_t data_len, int64_t data_cap, int64_t index) {
    (void)data_cap;
    if (!aic_rt_string_slice_valid(data_ptr, data_len) || index < 0 || index >= data_len) {
        return 0;
    }
    return (int64_t)(unsigned char)data_ptr[index];
}

/* Whether a byte has the value. `out_index` gets the index of the first one. */
int64_t aic_rt_bytes_find_byte(
    const char* data_ptr,
    int64_t data_len,
    int64_t data_cap,
    int64_t value,
    int64_t* out_index
) {
    (void)data_cap;
    *out_index = 0;
    if (!aic_rt_string_slice_valid(data_ptr, data_len) || data_len == 0) {
        return 0;
    }
    const char* found = memchr(data_ptr, (int)value, (size_t)data_len);
    if (found == NULL) {
        return 0;
    }
    *out_index = found - data_ptr;
    return 1;
}

void aic_rt_bytes_from_byte_values(
    const char* values_ptr,
    int64_t values_len,
    int64_t values_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)values_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (values_len < 0 || (values_len > 0 && values_ptr == NULL)) {
        aic_rt_string_runtime_panic("bytes_from_ints", "INVALID_INPUT", "invalid-values-slice");
        return;
    }

    size_t count = (size_t)values_len;
    if (count == 0) {
        aic_rt_write_empty_string_out(out_ptr, out_len);
        return;
    }
    if (count > SIZE_MAX - 1 || count > (size_t)INT64_MAX) {
        aic_rt_string_runtime_panic("bytes_from_ints", "OVERFLOW", "byte-count-overflow");
        return;
    }

    const int64_t* values = (const int64_t*)values_ptr;
    char* out = (char*)malloc(count + 1);

    for (size_t i = 0; i < count; ++i) {
        int64_t value = values[i];
        if (value < 0 || value > 255) {
            free(out);
            aic_rt_string_runtime_panic("bytes_from_ints", "INVALID_INPUT", "value-out-of-byte-range");
            return;
        }
        out[i] = (char)(unsigned char)value;
    }
    out[count] = '\0';
    if (out_len != NULL) {
        *out_len = (int64_t)count;
    }
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
}

void aic_rt_bytes_from_u8_values(
    const char* values_ptr,
    int64_t values_len,
    int64_t values_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)values_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (values_len < 0 || (values_len > 0 && values_ptr == NULL)) {
        aic_rt_string_runtime_panic("bytes_from_u8", "INVALID_INPUT", "invalid-values-slice");
        return;
    }

    if (values_len == 0) {
        aic_rt_write_empty_string_out(out_ptr, out_len);
        return;
    }

    size_t count = (size_t)values_len;
    if (count > SIZE_MAX - 1 || count > (size_t)INT64_MAX) {
        aic_rt_string_runtime_panic("bytes_from_u8", "OVERFLOW", "byte-count-overflow");
        return;
    }

    char* out = (char*)malloc(count + 1);

    memcpy(out, values_ptr, count);
    out[count] = '\0';
    if (out_len != NULL) {
        *out_len = (int64_t)count;
    }
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
}

/* The places of a needle in a text. */
typedef struct {
    size_t* at;
    size_t count;
    size_t first[64];
} AicRtPlaces;

/* Single-byte separators need no substring setup. The cursor can equal
 * the length on the last empty field. Avoid even pointer arithmetic then. */
static AIC_RT_INLINE int64_t aic_rt_split_find(
    const char* text, size_t len, const char* delimiter, size_t width, size_t cursor
) {
    if (width != 1) {
        return aic_rt_string_find_first_raw(text, len, delimiter, width, cursor);
    }
    if (cursor >= len) {
        return -1;
    }
    const char* hit = memchr(text + cursor, (unsigned char)*delimiter, len - cursor);
    return hit == NULL ? -1 : (int64_t)(hit - text);
}

/* Finds all places of `needle`, which is not empty, in one walk. */
static void aic_rt_string_find_places(
    const char* text,
    size_t text_len,
    const char* needle,
    size_t needle_len,
    AicRtPlaces* places
) {
    size_t room = sizeof(places->first) / sizeof(places->first[0]);
    places->at = places->first;
    places->count = 0;
    size_t cursor = 0;
    for (;;) {
        int64_t found = aic_rt_split_find(text, text_len, needle, needle_len, cursor);
        if (found < 0) {
            return;
        }
        if (places->count == room) {
            size_t bytes = room * sizeof(size_t);
            size_t* more = (size_t*)aic_rt_sys_malloc(bytes * 2);
            if (more == NULL) {
                aic_rt_out_of_memory(1, bytes * 2);
            }
            memcpy(more, places->at, bytes);
            if (places->at != places->first) {
                aic_rt_sys_free(places->at);
            }
            places->at = more;
            room *= 2;
        }
        places->at[places->count++] = (size_t)found;
        cursor = (size_t)found + needle_len;
    }
}

void aic_rt_string_split(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    const char* delimiter_ptr,
    int64_t delimiter_len,
    int64_t delimiter_cap,
    char** out_ptr,
    int64_t* out_count
) {
    (void)s_cap;
    (void)delimiter_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_count != NULL) {
        *out_count = 0;
    }
    if (!aic_rt_string_slice_valid(s_ptr, s_len) ||
        !aic_rt_string_slice_valid(delimiter_ptr, delimiter_len)) {
        aic_rt_string_runtime_panic("split", "INVALID_INPUT", "invalid-string-slice");
        return;
    }

    size_t text_len = (size_t)s_len;
    size_t delim_len = (size_t)delimiter_len;
    AicRtPlaces places;
    places.at = places.first;
    places.count = 0;
    if (delim_len > 0) {
        aic_rt_string_find_places(s_ptr, text_len, delimiter_ptr, delim_len, &places);
    }
    /* The places are in memory, and there are 8 bytes for each. */
    size_t part_count = places.count + 1;
    if (part_count > SIZE_MAX / sizeof(AicString)) {
        aic_rt_string_runtime_panic("split", "OVERFLOW", "segment-count-overflow");
        return;
    }

    AicString* items = (AicString*)malloc(part_count * sizeof(AicString));
    size_t cursor = 0;
    for (size_t i = 0; i < part_count; ++i) {
        size_t end = i < places.count ? places.at[i] : text_len;
        size_t part_len = end - cursor;
        items[i].ptr = aic_rt_copy_bytes(aic_rt_text_start(s_ptr) + cursor, part_len);
        items[i].len = (int64_t)part_len;
        items[i].cap = (int64_t)part_len;
        cursor = end + delim_len;
    }
    if (places.at != places.first) {
        aic_rt_sys_free(places.at);
    }
    aic_rt_string_write_vec_out(out_ptr, out_count, items, part_count);
}

/* The next part of a text for a loop over `string.split`, which has no list. `place` is
 * the index of the byte where the part starts, or -1 after the last part. Returns 0 when
 * there is no part. The parts are those of `aic_rt_string_split`. */
int64_t aic_rt_string_next_part(
    const char* s_ptr,
    int64_t s_len,
    const char* delimiter_ptr,
    int64_t delimiter_len,
    int64_t* place,
    char** out_ptr,
    int64_t* out_len
) {
    *out_ptr = NULL;
    *out_len = 0;
    if (*place < 0) {
        return 0;
    }
    if (!aic_rt_string_slice_valid(s_ptr, s_len) ||
        !aic_rt_string_slice_valid(delimiter_ptr, delimiter_len)) {
        aic_rt_string_runtime_panic("split", "INVALID_INPUT", "invalid-string-slice");
        return 0;
    }
    size_t start = (size_t)*place;
    size_t end = (size_t)s_len;
    int64_t found = -1;
    if (delimiter_len > 0) {
        found = aic_rt_split_find(s_ptr, end, delimiter_ptr, (size_t)delimiter_len, start);
    }
    if (found >= 0) {
        end = (size_t)found;
    }
    *out_ptr = aic_rt_copy_bytes(aic_rt_text_start(s_ptr) + start, end - start);
    *out_len = (int64_t)(end - start);
    *place = found >= 0 ? found + delimiter_len : -1;
    return 1;
}

int64_t aic_rt_string_split_first(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    const char* delimiter_ptr,
    int64_t delimiter_len,
    int64_t delimiter_cap,
    char** out_ptr,
    int64_t* out_count
) {
    (void)s_cap;
    (void)delimiter_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_count != NULL) {
        *out_count = 0;
    }
    if (!aic_rt_string_slice_valid(s_ptr, s_len) ||
        !aic_rt_string_slice_valid(delimiter_ptr, delimiter_len) ||
        delimiter_len <= 0) {
        return 0;
    }

    size_t text_len = (size_t)s_len;
    size_t delim_len = (size_t)delimiter_len;
    int64_t pos = aic_rt_string_find_first_raw(s_ptr, text_len, delimiter_ptr, delim_len, 0);
    if (pos < 0) {
        return 0;
    }
    size_t left_len = (size_t)pos;
    size_t right_start = (size_t)pos + delim_len;
    size_t right_len = right_start <= text_len ? text_len - right_start : 0;
    AicString* items = (AicString*)calloc(2, sizeof(AicString));
    char* left = aic_rt_copy_bytes(s_ptr, left_len);
    char* right = aic_rt_copy_bytes(s_ptr + right_start, right_len);
    items[0].ptr = left;
    items[0].len = (int64_t)left_len;
    items[0].cap = (int64_t)left_len;
    items[1].ptr = right;
    items[1].len = (int64_t)right_len;
    items[1].cap = (int64_t)right_len;
    aic_rt_string_write_vec_out(out_ptr, out_count, items, 2);
    return 1;
}

void aic_rt_string_trim(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)s_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (!aic_rt_string_slice_valid(s_ptr, s_len)) {
        aic_rt_string_runtime_panic("trim", "INVALID_INPUT", "invalid-string-slice");
        return;
    }
    size_t start = 0;
    size_t end = 0;
    aic_rt_string_trim_bounds(s_ptr, (size_t)s_len, &start, &end);
    size_t kept = end - start;
    aic_rt_write_text_out(out_ptr, out_len, aic_rt_copy_bytes(aic_rt_text_start(s_ptr) + start, kept), kept);
}

void aic_rt_string_trim_start(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)s_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (!aic_rt_string_slice_valid(s_ptr, s_len)) {
        aic_rt_string_runtime_panic("trim_start", "INVALID_INPUT", "invalid-string-slice");
        return;
    }
    size_t start = 0;
    size_t ignored_end = 0;
    aic_rt_string_trim_bounds(s_ptr, (size_t)s_len, &start, &ignored_end);
    size_t kept = (size_t)s_len - start;
    aic_rt_write_text_out(out_ptr, out_len, aic_rt_copy_bytes(aic_rt_text_start(s_ptr) + start, kept), kept);
}

void aic_rt_string_trim_end(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)s_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (!aic_rt_string_slice_valid(s_ptr, s_len)) {
        aic_rt_string_runtime_panic("trim_end", "INVALID_INPUT", "invalid-string-slice");
        return;
    }
    size_t start = 0;
    size_t end = 0;
    aic_rt_string_trim_bounds(s_ptr, (size_t)s_len, &start, &end);
    if (start == end) {
        /* Only whitespace. The bounds are both at the end of the text then. */
        end = 0;
    }
    aic_rt_write_text_out(out_ptr, out_len, aic_rt_copy_bytes(s_ptr, end), end);
}

/* Writes the text with the other case to `out` and returns its length. Without `out` it
 * only returns the length. A byte that belongs to no character stays as it is. */
static size_t aic_rt_string_write_case(
    const char* text,
    size_t len,
    int is_upper,
    char* out
) {
    size_t written = 0;
    size_t cursor = 0;
    size_t near = 0;
    while (cursor < len) {
        uint32_t codepoint = 0;
        size_t width = aic_rt_char_decode_utf8(
            (const unsigned char*)(text + cursor), len - cursor, &codepoint);
        uint32_t mapped = is_upper
            ? aic_rt_unicode_simple_to_upper(codepoint, &near)
            : aic_rt_unicode_simple_to_lower(codepoint, &near);
        unsigned char encoded[4] = { 0, 0, 0, 0 };
        size_t encoded_len = width;
        if (mapped == codepoint) {
            /* `memcpy` would count as a copy of the text, and this is only a place in between. */
            for (size_t i = 0; i < width; ++i) {
                encoded[i] = (unsigned char)text[cursor + i];
            }
        } else {
            encoded_len = aic_rt_char_encode_utf8(mapped, encoded);
        }
        if (out != NULL) {
            for (size_t i = 0; i < encoded_len; ++i) {
                out[written + i] = (char)encoded[i];
            }
        }
        written += encoded_len;
        cursor += width;
    }
    return written;
}

static void aic_rt_string_change_case(
    const char* s_ptr,
    int64_t s_len,
    int is_upper,
    char** out_ptr,
    int64_t* out_len
) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    const char* name = is_upper ? "to_upper" : "to_lower";
    if (!aic_rt_string_slice_valid(s_ptr, s_len)) {
        aic_rt_string_runtime_panic(name, "INVALID_INPUT", "invalid-string-slice");
        return;
    }
    size_t len = (size_t)s_len;
    if (len > (SIZE_MAX - 1) / 4) {
        aic_rt_string_runtime_panic(name, "OVERFLOW", "output-buffer-overflow");
        return;
    }
    if (aic_rt_string_ascii_prefix(s_ptr, len) == len) {
        char* ascii = (char*)malloc(len + 1);
        unsigned char first = is_upper ? 'a' : 'A';
        for (size_t i = 0; i < len; ++i) {
            unsigned char byte = (unsigned char)s_ptr[i];
            ascii[i] = (char)((unsigned char)(byte - first) < 26 ? byte ^ 0x20 : byte);
        }
        ascii[len] = '\0';
        aic_rt_count_copy(len);
        aic_rt_write_text_out(out_ptr, out_len, ascii, len);
        return;
    }
    /* The block has the size of the text, because it can live long. */
    size_t new_len = aic_rt_string_write_case(s_ptr, len, is_upper, NULL);
    char* out = (char*)malloc(new_len + 1);
    aic_rt_string_write_case(s_ptr, len, is_upper, out);
    out[new_len] = '\0';
    aic_rt_count_copy(new_len);
    aic_rt_write_text_out(out_ptr, out_len, out, new_len);
}

void aic_rt_string_to_upper(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)s_cap;
    aic_rt_string_change_case(s_ptr, s_len, 1, out_ptr, out_len);
}

void aic_rt_string_to_lower(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)s_cap;
    aic_rt_string_change_case(s_ptr, s_len, 0, out_ptr, out_len);
}

void aic_rt_string_replace(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    const char* from_ptr,
    int64_t from_len,
    int64_t from_cap,
    const char* to_ptr,
    int64_t to_len,
    int64_t to_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)s_cap;
    (void)from_cap;
    (void)to_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (!aic_rt_string_slice_valid(s_ptr, s_len) ||
        !aic_rt_string_slice_valid(from_ptr, from_len) ||
        !aic_rt_string_slice_valid(to_ptr, to_len)) {
        aic_rt_string_runtime_panic("replace", "INVALID_INPUT", "invalid-string-slice");
        return;
    }
    if (from_len == 0) {
        size_t kept = (size_t)s_len;
        aic_rt_write_text_out(out_ptr, out_len, aic_rt_copy_bytes(s_ptr, kept), kept);
        return;
    }

    size_t text_len = (size_t)s_len;
    size_t from_n = (size_t)from_len;
    size_t to_n = (size_t)to_len;
    size_t cursor = 0;
    size_t matches = 0;
    while (cursor <= text_len) {
        int64_t pos = aic_rt_string_find_first_raw(s_ptr, text_len, from_ptr, from_n, cursor);
        if (pos < 0) {
            break;
        }
        matches += 1;
        cursor = (size_t)pos + from_n;
    }
    if (matches == 0) {
        aic_rt_write_text_out(out_ptr, out_len, aic_rt_copy_bytes(s_ptr, text_len), text_len);
        return;
    }

    size_t out_bytes = text_len;
    if (to_n >= from_n) {
        size_t delta = to_n - from_n;
        if (delta > 0) {
            if (matches > (SIZE_MAX - out_bytes) / delta) {
                aic_rt_string_runtime_panic("replace", "OVERFLOW", "output-size-overflow");
                return;
            }
            out_bytes += matches * delta;
        }
    } else {
        size_t delta = from_n - to_n;
        out_bytes -= matches * delta;
    }
    if (out_bytes > (size_t)INT64_MAX) {
        aic_rt_string_runtime_panic("replace", "OVERFLOW", "output-size-overflow");
        return;
    }

    char* out = (char*)malloc(out_bytes + 1);
    size_t in_pos = 0;
    size_t out_pos = 0;
    while (in_pos <= text_len) {
        int64_t match_pos = aic_rt_string_find_first_raw(s_ptr, text_len, from_ptr, from_n, in_pos);
        if (match_pos < 0) {
            size_t tail = text_len - in_pos;
            if (tail > 0) {
                memcpy(out + out_pos, s_ptr + in_pos, tail);
                out_pos += tail;
            }
            break;
        }
        size_t match_start = (size_t)match_pos;
        size_t prefix = match_start - in_pos;
        if (prefix > 0) {
            memcpy(out + out_pos, s_ptr + in_pos, prefix);
            out_pos += prefix;
        }
        if (to_n > 0) {
            memcpy(out + out_pos, to_ptr, to_n);
            out_pos += to_n;
        }
        in_pos = match_start + from_n;
    }
    out[out_pos] = '\0';
    aic_rt_write_text_out(out_ptr, out_len, out, out_pos);
}

/* `repeat` in `std.string` has the clause `count >= 0`. */
void aic_rt_string_repeat(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    int64_t count,
    char** out_ptr,
    int64_t* out_len
) {
    (void)s_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (!aic_rt_string_slice_valid(s_ptr, s_len)) {
        aic_rt_string_runtime_panic("repeat", "INVALID_INPUT", "invalid-string-slice");
        return;
    }
    if (count <= 0 || s_len <= 0) {
        aic_rt_write_empty_string_out(out_ptr, out_len);
        return;
    }
    size_t n = (size_t)s_len;
    size_t reps = (size_t)count;
    if (n > 0 && reps > SIZE_MAX / n) {
        aic_rt_string_runtime_panic("repeat", "OVERFLOW", "output-size-overflow");
        return;
    }
    size_t out_bytes = n * reps;
    if (out_bytes > (size_t)INT64_MAX) {
        aic_rt_string_runtime_panic("repeat", "OVERFLOW", "output-size-overflow");
        return;
    }
    char* out = (char*)malloc(out_bytes + 1);
    size_t pos = 0;
    for (size_t i = 0; i < reps; ++i) {
        memcpy(out + pos, s_ptr, n);
        pos += n;
    }
    out[out_bytes] = '\0';
    aic_rt_write_text_out(out_ptr, out_len, out, out_bytes);
}

static int64_t aic_rt_string_parse_int_error(const char* message, char** out_err_ptr, int64_t* out_err_len) {
    size_t message_len = strlen(message);
    char* out = aic_rt_copy_bytes(message, message_len);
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

int64_t aic_rt_string_parse_int(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    int64_t* out_value,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    (void)s_cap;
    if (out_value != NULL) {
        *out_value = 0;
    }
    if (out_err_ptr != NULL) {
        *out_err_ptr = NULL;
    }
    if (out_err_len != NULL) {
        *out_err_len = 0;
    }
    if (!aic_rt_string_slice_valid(s_ptr, s_len)) {
        return aic_rt_string_parse_int_error("invalid integer: invalid input", out_err_ptr, out_err_len);
    }
    size_t start = 0;
    size_t end = 0;
    aic_rt_string_trim_bounds(s_ptr, (size_t)s_len, &start, &end);
    if (start >= end) {
        return aic_rt_string_parse_int_error("invalid integer: empty", out_err_ptr, out_err_len);
    }

    int negative = 0;
    if (s_ptr[start] == '+' || s_ptr[start] == '-') {
        negative = s_ptr[start] == '-';
        start += 1;
    }
    if (start >= end) {
        return aic_rt_string_parse_int_error("invalid integer: no digits", out_err_ptr, out_err_len);
    }

    unsigned long long value = 0;
    unsigned long long limit = negative
        ? (unsigned long long)INT64_MAX + 1ULL
        : (unsigned long long)INT64_MAX;
    for (size_t i = start; i < end; ++i) {
        char ch = s_ptr[i];
        if (ch < '0' || ch > '9') {
            return aic_rt_string_parse_int_error(
                "invalid integer: invalid character",
                out_err_ptr,
                out_err_len
            );
        }
        unsigned digit = (unsigned)(ch - '0');
        if (value > (limit - digit) / 10ULL) {
            return aic_rt_string_parse_int_error("invalid integer: overflow", out_err_ptr, out_err_len);
        }
        value = value * 10ULL + digit;
    }

    int64_t parsed = 0;
    if (negative) {
        if (value == (unsigned long long)INT64_MAX + 1ULL) {
            parsed = INT64_MIN;
        } else {
            parsed = -(int64_t)value;
        }
    } else {
        parsed = (int64_t)value;
    }
    if (out_value != NULL) {
        *out_value = parsed;
    }
    return 0;
}

static int64_t aic_rt_string_parse_float_error(const char* message, char** out_err_ptr, int64_t* out_err_len) {
    size_t message_len = strlen(message);
    char* out = aic_rt_copy_bytes(message, message_len);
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

/*
 * Whether the text is a decimal number: digits with a sign, a point and an
 * exponent where wanted. `strtod` also takes `0x10`, `nan(1)` and a text that
 * goes on after a zero byte.
 */
static int aic_rt_string_is_decimal_float(const char* text, size_t len) {
    size_t i = 0;
    size_t digits = 0;
    if (i < len && (text[i] == '+' || text[i] == '-')) {
        ++i;
    }
    for (; i < len && text[i] >= '0' && text[i] <= '9'; ++i) {
        ++digits;
    }
    if (i < len && text[i] == '.') {
        for (++i; i < len && text[i] >= '0' && text[i] <= '9'; ++i) {
            ++digits;
        }
    }
    if (digits == 0) {
        return 0;
    }
    if (i < len && (text[i] == 'e' || text[i] == 'E')) {
        ++i;
        if (i < len && (text[i] == '+' || text[i] == '-')) {
            ++i;
        }
        size_t exponent = i;
        for (; i < len && text[i] >= '0' && text[i] <= '9'; ++i) {
        }
        if (i == exponent) {
            return 0;
        }
    }
    return i == len;
}

/* Reads digits with a point or without one, when there are at most 15 of them. Then the
 * digits and the power of ten are exact as a `double`, so the division rounds only once
 * and gives the same number as `strtod`. Returns 0 for every other text. */
static int aic_rt_float_from_short(const char* text, size_t len, double* out) {
    static const double tens[] = {
        1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15,
    };
    size_t i = len > 0 && (text[0] == '-' || text[0] == '+') ? 1 : 0;
    if (len - i > 16) {
        return 0;
    }
    uint64_t digits = 0;
    size_t count = 0;
    size_t point = len;
    for (; i < len; ++i) {
        if (text[i] >= '0' && text[i] <= '9') {
            digits = digits * 10 + (uint64_t)(text[i] - '0');
            count += 1;
        } else if (text[i] == '.' && point == len) {
            point = i;
        } else {
            return 0;
        }
    }
    if (count == 0 || count > 15) {
        return 0;
    }
    double value = (double)digits / tens[point == len ? 0 : len - point - 1];
    *out = text[0] == '-' ? -value : value;
    return 1;
}

int64_t aic_rt_string_parse_float(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    double* out_value,
    char** out_err_ptr,
    int64_t* out_err_len
) {
    (void)s_cap;
    if (out_value != NULL) {
        *out_value = 0.0;
    }
    if (out_err_ptr != NULL) {
        *out_err_ptr = NULL;
    }
    if (out_err_len != NULL) {
        *out_err_len = 0;
    }
    if (!aic_rt_string_slice_valid(s_ptr, s_len)) {
        return aic_rt_string_parse_float_error("invalid float: invalid input", out_err_ptr, out_err_len);
    }
    size_t start = 0;
    size_t end = 0;
    aic_rt_string_trim_bounds(s_ptr, (size_t)s_len, &start, &end);
    if (start >= end) {
        return aic_rt_string_parse_float_error("invalid float: empty", out_err_ptr, out_err_len);
    }

    double parsed = 0.0;
    if (aic_rt_float_from_short(s_ptr + start, end - start, &parsed)) {
        if (out_value != NULL) {
            *out_value = parsed;
        }
        return 0;
    }
    char* text = aic_rt_copy_bytes(s_ptr + start, end - start);
    char* tail = NULL;
    parsed = strtod(text, &tail);
    int is_finite = isfinite(parsed);
    int is_whole = tail == text + (end - start);
    free(text);
    if (!aic_rt_string_is_decimal_float(s_ptr + start, end - start)) {
        const char* message = is_whole && !is_finite ? "invalid float: non-finite" : "invalid float: malformed";
        return aic_rt_string_parse_float_error(message, out_err_ptr, out_err_len);
    }
    /* `strtod` also sets ERANGE for a number close to zero, which is right. */
    if (!is_finite) {
        return aic_rt_string_parse_float_error("invalid float: out of range", out_err_ptr, out_err_len);
    }
    if (out_value != NULL) {
        *out_value = parsed;
    }
    return 0;
}

void aic_rt_string_int_to_string(int64_t value, char** out_ptr, int64_t* out_len) {
    aic_rt_string_i128_to_string(value, 0, out_ptr, out_len);
}

/* `is_single` is not zero for a `Float32`, whose text is shorter. */
void aic_rt_string_float_to_string(double value, int64_t is_single, char** out_ptr, int64_t* out_len) {
    char text[AIC_RT_FLOAT_TEXT_MAX];
    size_t len = aic_rt_float_text(value, is_single != 0, text);
    aic_rt_write_text_out(out_ptr, out_len, aic_rt_copy_bytes(text, len), len);
}

/* A `double` has no digit other than 0 after this many decimals, and no more
 * significant digits than this. */
#define AIC_RT_FLOAT_DECIMALS_MAX 1074
#define AIC_RT_FLOAT_DIGITS_MAX 767

/* Writes `count` times "0" and returns the end. */
static char* aic_rt_float_zeros(char* at, size_t count) {
    memset(at, '0', count);
    return at + count;
}

typedef enum {
    /* `string.float_to_fixed`: the count is the number of digits after the point. */
    AIC_RT_FLOAT_FIXED,
    /* `string.float_to_precision`: the count is the number of significant digits, and
     * the exponent shows below 0.0001 and when the whole part has more digits. */
    AIC_RT_FLOAT_PRECISION,
    /* `string.float_to_exponent`: as before, and the exponent always shows. */
    AIC_RT_FLOAT_EXPONENT
} AicFloatForm;

/*
 * Writes the text of a float with a chosen number of digits. `printf` rounds the exact
 * value, and a tie goes to the even digit. The caller frees the text. It is NULL when
 * there is not enough memory for the zeros.
 */
static char* aic_rt_float_with_digits(
    double value,
    int64_t count,
    AicFloatForm form,
    size_t* out_len
) {
    int is_fixed = form == AIC_RT_FLOAT_FIXED;
    char special[AIC_RT_FLOAT_TEXT_MAX];
    if (!isfinite(value)) {
        *out_len = aic_rt_float_text(value, 0, special);
        return aic_rt_copy_bytes(special, *out_len);
    }
    /* `printf` gives all digits that are not 0, and the rest is written here. */
    int64_t most = is_fixed ? AIC_RT_FLOAT_DECIMALS_MAX : AIC_RT_FLOAT_DIGITS_MAX;
    int known = (int)(count < most ? count : most);
    if ((uint64_t)(count - known) > SIZE_MAX / 2) {
        return NULL;
    }
    size_t zeros = (size_t)(count - known);
    /* 309 digits before the point, the sign, a point of any locale, the exponent. */
    char text[AIC_RT_FLOAT_DECIMALS_MAX + 400];
    char digits[AIC_RT_FLOAT_DECIMALS_MAX + 400];
    int is_negative = signbit(value) != 0;
    value = fabs(value);

    int whole = 0; /* the number of digits before the point */
    int exponent = 0;
    size_t len = 0;
    if (is_fixed) {
        (void)snprintf(text, sizeof(text), "%.*f", known, value);
        while (text[whole] >= '0' && text[whole] <= '9') {
            whole += 1;
        }
        memcpy(digits, text, (size_t)whole);
        len = strlen(text);
        memcpy(digits + whole, text + len - known, (size_t)known);
        len = (size_t)(whole + known);
    } else {
        (void)snprintf(text, sizeof(text), "%.*e", known - 1, value);
        exponent = aic_rt_float_digits(text, digits);
        len = (size_t)known;
        whole = exponent + 1;
    }
    int has_exponent = form == AIC_RT_FLOAT_EXPONENT
        || (form == AIC_RT_FLOAT_PRECISION && (exponent < -4 || exponent >= count));
    if (has_exponent) {
        whole = 1;
    }

    /* The sign, `0.000` before the first digit, the point, and the exponent. */
    char* out = (char*)aic_rt_try_malloc(len + zeros + 32);
    if (out == NULL) {
        return NULL;
    }
    char* at = out;
    if (is_negative) {
        *at++ = '-';
    }
    if (whole <= 0) {
        at = aic_rt_float_zeros(at, 1);
        *at++ = '.';
        at = aic_rt_float_zeros(at, (size_t)-whole);
        memcpy(at, digits, len);
        at = aic_rt_float_zeros(at + len, zeros);
    } else {
        /* The digits before the point can be among the zeros at the end. */
        size_t before = (size_t)whole < len ? (size_t)whole : len;
        memcpy(at, digits, before);
        at = aic_rt_float_zeros(at + before, (size_t)whole - before);
        zeros -= (size_t)whole - before;
        if (len - before + zeros > 0) {
            *at++ = '.';
            memcpy(at, digits + before, len - before);
            at = aic_rt_float_zeros(at + len - before, zeros);
        }
    }
    if (has_exponent) {
        at += snprintf(at, 8, "e%c%02d", exponent < 0 ? '-' : '+', abs(exponent));
    }
    *at = '\0';
    *out_len = (size_t)(at - out);
    return out;
}

/* The functions of `std.string` have a clause: `decimals >= 0` or `digits >= 1`. */
static void aic_rt_string_float_digits(
    const char* api,
    double value,
    int64_t count,
    AicFloatForm form,
    char** out_ptr,
    int64_t* out_len
) {
    aic_rt_write_string_out(out_ptr, out_len, NULL);
    size_t len = 0;
    char* text = aic_rt_float_with_digits(value, count, form, &len);
    if (text == NULL) {
        aic_rt_string_runtime_panic(api, "OVERFLOW", "output-size-overflow");
        return;
    }
    aic_rt_write_text_out(out_ptr, out_len, text, len);
}

void aic_rt_string_float_to_fixed(double value, int64_t decimals, char** out_ptr, int64_t* out_len) {
    aic_rt_string_float_digits("float_to_fixed", value, decimals, AIC_RT_FLOAT_FIXED, out_ptr, out_len);
}

void aic_rt_string_float_to_precision(double value, int64_t digits, char** out_ptr, int64_t* out_len) {
    aic_rt_string_float_digits("float_to_precision", value, digits, AIC_RT_FLOAT_PRECISION, out_ptr, out_len);
}

void aic_rt_string_float_to_exponent(double value, int64_t decimals, char** out_ptr, int64_t* out_len) {
    /* One more digit is before the point. No program has memory for the largest count. */
    int64_t digits = decimals < INT64_MAX ? decimals + 1 : decimals;
    aic_rt_string_float_digits("float_to_exponent", value, digits, AIC_RT_FLOAT_EXPONENT, out_ptr, out_len);
}

void aic_rt_string_bool_to_string(int64_t value, char** out_ptr, int64_t* out_len) {
    if (value != 0) {
        aic_rt_write_string_out(out_ptr, out_len, aic_rt_copy_bytes("true", 4));
    } else {
        aic_rt_write_string_out(out_ptr, out_len, aic_rt_copy_bytes("false", 5));
    }
}

/* `aic_hash_mix` in the generated code computes the same. */
static uint64_t aic_rt_hash_mix(uint64_t hash, uint64_t value) {
    uint64_t x = ((hash ^ value) + UINT64_C(0x9E3779B97F4A7C15)) * UINT64_C(0x9E3779B97F4A7C15);
    x ^= x >> 32;
    x *= UINT64_C(0xD6E8FEB86659FD93);
    return x ^ (x >> 32);
}

/*
 * The hash of a `String` (`std.traits`). It reads the bytes in little-endian
 * order on every platform.
 */
int64_t aic_rt_string_hash(const char* ptr, int64_t len) {
    size_t n = aic_rt_string_slice_valid(ptr, len) ? (size_t)len : 0;
    uint64_t hash = aic_rt_hash_mix(UINT64_C(0x243F6A8885A308D3), (uint64_t)n);
    for (size_t i = 0; i < n; i += 8) {
        size_t rest = n - i < 8 ? n - i : 8;
        uint64_t word = 0;
        for (size_t k = 0; k < rest; ++k) {
            word |= (uint64_t)(unsigned char)ptr[i + k] << (8 * k);
        }
        hash = aic_rt_hash_mix(hash, word);
    }
    return (int64_t)hash;
}

/*
 * The text of `debug()`. It starts as zeros, the generated code adds the parts,
 * and `aic_rt_text_finish` leaves it as a `String`.
 */
typedef struct {
    char* data;
    int64_t len;
    int64_t cap;
} AicRtText;

/* Makes room for `len` more bytes and one, and returns the place for them. */
static AIC_RT_INLINE char* aic_rt_text_room(AicRtText* text, int64_t len) {
    if (len >= INT64_MAX - text->len) {
        aic_rt_string_runtime_panic("debug", "ALLOC_FAILURE", "output-allocation");
    }
    int64_t needed = text->len + len + 1;
    if (needed > text->cap) {
        int64_t cap = text->cap < 32 ? 64 : text->cap;
        while (cap < needed) {
            cap = cap > INT64_MAX / 2 ? needed : cap * 2;
        }
        char* data = (char*)malloc((size_t)cap);
        if (text->len > 0) {
            memcpy(data, text->data, (size_t)text->len);
        }
        free(text->data);
        text->data = data;
        text->cap = cap;
    }
    return text->data + text->len;
}

void aic_rt_text_add(void* raw, const char* ptr, int64_t len) {
    AicRtText* text = (AicRtText*)raw;
    if (!aic_rt_string_slice_valid(ptr, len) || len == 0) {
        return;
    }
    aic_rt_copy_text(aic_rt_text_room(text, len), ptr, (size_t)len);
    text->len += len;
}

static void aic_rt_text_add_owned(void* raw, char* ptr, int64_t len) {
    aic_rt_text_add(raw, ptr, len);
    free(ptr);
}

void aic_rt_text_add_int(void* raw, __int128 value, int64_t is_unsigned) {
    char buffer[AIC_RT_INT_TEXT_MAX];
    char* end = buffer + sizeof(buffer);
    char* text = aic_rt_int_text(value, is_unsigned != 0, end);
    aic_rt_text_add(raw, text, (int64_t)(end - text));
}

void aic_rt_text_add_float(void* raw, double value, int64_t is_single) {
    char text[AIC_RT_FLOAT_TEXT_MAX];
    size_t len = aic_rt_float_text(value, is_single != 0, text);
    aic_rt_text_add(raw, text, (int64_t)len);
}

/*
 * Adds the escape sequence of `c`, if a literal in `quote`s needs one for it.
 * Bytes that are not text are `\xNN` in the literal of `Bytes`.
 */
static int aic_rt_text_add_escape(void* raw, unsigned char c, char quote, int is_bytes) {
    char escape[8];
    int len = 2;
    escape[0] = '\\';
    if (c == '\n') {
        escape[1] = 'n';
    } else if (c == '\t') {
        escape[1] = 't';
    } else if (c == '\r') {
        escape[1] = 'r';
    } else if (c == '\0') {
        escape[1] = '0';
    } else if (c == '\\' || c == (unsigned char)quote) {
        escape[1] = (char)c;
    } else if (c < 0x20 || c == 0x7F || (is_bytes && c >= 0x80)) {
        len = snprintf(escape, sizeof(escape), is_bytes ? "\\x%02x" : "\\u{%x}", (unsigned)c);
    } else {
        return 0;
    }
    aic_rt_text_add(raw, escape, len);
    return 1;
}

/* `"text"`, or `b"text"` for `Bytes`. */
void aic_rt_text_add_quoted(void* raw, const char* ptr, int64_t len, int64_t is_bytes) {
    aic_rt_text_add(raw, is_bytes ? "b\"" : "\"", is_bytes ? 2 : 1);
    int64_t n = aic_rt_string_slice_valid(ptr, len) ? len : 0;
    int64_t start = 0;
    for (int64_t i = 0; i < n; ++i) {
        unsigned char c = (unsigned char)ptr[i];
        if (c >= 0x20 && c < 0x7F && c != '"' && c != '\\') {
            continue;
        }
        aic_rt_text_add(raw, ptr + start, i - start);
        start = aic_rt_text_add_escape(raw, c, '"', is_bytes != 0) ? i + 1 : i;
    }
    aic_rt_text_add(raw, aic_rt_text_start(ptr) + start, n - start);
    aic_rt_text_add(raw, "\"", 1);
}

void aic_rt_text_add_char(void* raw, int32_t code) {
    aic_rt_text_add(raw, "'", 1);
    if (code < 0 || code > 0x7F || !aic_rt_text_add_escape(raw, (unsigned char)code, '\'', 0)) {
        char* ptr = NULL;
        int64_t len = 0;
        aic_rt_string_from_char(code, &ptr, &len);
        aic_rt_text_add_owned(raw, ptr, len);
    }
    aic_rt_text_add(raw, "'", 1);
}

void aic_rt_text_finish(void* raw) {
    AicRtText* text = (AicRtText*)raw;
    if (text->data != NULL) {
        text->data[text->len] = '\0';
    }
    text->cap = text->len;
}

int64_t aic_rt_char_is_digit(int value) {
    uint32_t cp = (uint32_t)value;
    return (cp >= (uint32_t)'0' && cp <= (uint32_t)'9') ? 1 : 0;
}

int64_t aic_rt_char_is_alpha(int value) {
    uint32_t cp = (uint32_t)value;
    if ((cp >= (uint32_t)'A' && cp <= (uint32_t)'Z') ||
        (cp >= (uint32_t)'a' && cp <= (uint32_t)'z')) {
        return 1;
    }
    return 0;
}

int64_t aic_rt_char_is_whitespace(int value) {
    uint32_t cp = (uint32_t)value;
    if (cp == 0x0009u || cp == 0x000Au || cp == 0x000Bu || cp == 0x000Cu ||
        cp == 0x000Du || cp == 0x0020u || cp == 0x0085u || cp == 0x00A0u ||
        cp == 0x1680u || cp == 0x2028u || cp == 0x2029u || cp == 0x202Fu ||
        cp == 0x205Fu || cp == 0x3000u) {
        return 1;
    }
    if (cp >= 0x2000u && cp <= 0x200Au) {
        return 1;
    }
    return 0;
}

int64_t aic_rt_char_to_int(int value) {
    return (int64_t)(uint32_t)value;
}

int64_t aic_rt_char_int_to_char(int64_t value, int* out_char) {
    if (out_char != NULL) {
        *out_char = 0;
    }
    if (value < 0 || value > 0x10FFFFL) {
        return 0;
    }
    if (value >= 0xD800L && value <= 0xDFFFL) {
        return 0;
    }
    if (out_char != NULL) {
        *out_char = (int)value;
    }
    return 1;
}

/* The direct loop over char.chars owns the text and advances the byte index.
 * A negative result ends the loop. Zero is a character. */
int32_t aic_rt_char_next(const char* text, int64_t len, int64_t* place) {
    if (!aic_rt_string_slice_valid(text, len) || place == NULL || *place < 0 || *place >= len) {
        return -1;
    }
    uint32_t codepoint;
    size_t width = aic_rt_char_decode_utf8(
        (const unsigned char*)(text + *place), (size_t)(len - *place), &codepoint);
    *place += (int64_t)width;
    return (int32_t)codepoint;
}

void aic_rt_char_chars(
    const char* s_ptr,
    int64_t s_len,
    int64_t s_cap,
    char** out_ptr,
    int64_t* out_count
) {
    (void)s_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_count != NULL) {
        *out_count = 0;
    }
    if (!aic_rt_string_slice_valid(s_ptr, s_len)) {
        return;
    }
    size_t n = (size_t)s_len;
    if (n == 0) {
        return;
    }

    size_t cursor = 0;
    size_t count = 0;
    while (cursor < n) {
        cursor += aic_rt_string_char_width((const unsigned char*)(s_ptr + cursor), n - cursor);
        count += 1;
    }
    if (count > (size_t)INT64_MAX) {
        return;
    }

    int32_t* codepoints = (int32_t*)calloc(count, sizeof(int32_t));

    cursor = 0;
    size_t index = 0;
    while (cursor < n && index < count) {
        uint32_t codepoint = 0;
        cursor += aic_rt_char_decode_utf8((const unsigned char*)(s_ptr + cursor), n - cursor, &codepoint);
        codepoints[index++] = (int32_t)codepoint;
    }

    if (out_count != NULL) {
        *out_count = (int64_t)count;
    }
    if (out_ptr != NULL) {
        *out_ptr = (char*)codepoints;
    } else {
        free(codepoints);
    }
}

/* Writes the characters as UTF-8 to `out` and returns the length of the text. Without
 * `out` it only returns the length. */
static size_t aic_rt_char_write_all(const int32_t* codepoints, size_t count, char* out) {
    size_t written = 0;
    for (size_t i = 0; i < count; ++i) {
        unsigned char encoded[4];
        size_t width = aic_rt_char_encode_utf8((uint32_t)codepoints[i], encoded);
        if (width == 0) {
            /* No character, also a negative number. */
            width = aic_rt_char_encode_utf8(AIC_RT_REPLACEMENT, encoded);
        }
        if (out != NULL) {
            for (size_t j = 0; j < width; ++j) {
                out[written + j] = (char)encoded[j];
            }
        }
        written += width;
    }
    return written;
}

void aic_rt_char_from_chars(
    const char* chars_ptr,
    int64_t chars_len,
    int64_t chars_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)chars_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (chars_len < 0 || (chars_len > 0 && chars_ptr == NULL)) {
        aic_rt_string_runtime_panic("char_from_chars", "INVALID_INPUT", "invalid-char-slice");
        return;
    }

    size_t count = (size_t)chars_len;
    if (count == 0) {
        aic_rt_write_empty_string_out(out_ptr, out_len);
        return;
    }
    if (count > (SIZE_MAX - 1) / 4) {
        aic_rt_string_runtime_panic("char_from_chars", "OVERFLOW", "output-size-overflow");
        return;
    }

    /* The block has the size of the text, because it can live long. */
    const int32_t* codepoints = (const int32_t*)chars_ptr;
    size_t len = aic_rt_char_write_all(codepoints, count, NULL);
    char* out = (char*)malloc(len + 1);
    aic_rt_char_write_all(codepoints, count, out);
    out[len] = '\0';
    aic_rt_count_copy(len);
    aic_rt_write_text_out(out_ptr, out_len, out, len);
}

void aic_rt_string_join(
    const char* parts_ptr,
    int64_t parts_len,
    int64_t parts_cap,
    const char* separator_ptr,
    int64_t separator_len,
    int64_t separator_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)parts_cap;
    (void)separator_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (!aic_rt_string_slice_valid(separator_ptr, separator_len) || parts_len < 0) {
        aic_rt_string_runtime_panic("join", "INVALID_INPUT", "invalid-join-input");
        return;
    }
    if (parts_len == 0) {
        aic_rt_write_empty_string_out(out_ptr, out_len);
        return;
    }
    if (parts_ptr == NULL) {
        aic_rt_string_runtime_panic("join", "INVALID_INPUT", "missing-parts-pointer");
        return;
    }

    size_t count = (size_t)parts_len;
    size_t sep_len = (size_t)separator_len;
    const AicString* parts = (const AicString*)(const void*)parts_ptr;
    size_t total = 0;
    for (size_t i = 0; i < count; ++i) {
        int64_t part_len_long = parts[i].len;
        const char* part_ptr = parts[i].ptr;
        if (part_len_long < 0 || (part_len_long > 0 && part_ptr == NULL)) {
            aic_rt_string_runtime_panic("join", "INVALID_INPUT", "invalid-part-slice");
            return;
        }
        size_t part_len = (size_t)part_len_long;
        if (total > SIZE_MAX - part_len) {
            aic_rt_string_runtime_panic("join", "OVERFLOW", "output-size-overflow");
            return;
        }
        total += part_len;
        if (i + 1 < count) {
            if (total > SIZE_MAX - sep_len) {
                aic_rt_string_runtime_panic("join", "OVERFLOW", "output-size-overflow");
                return;
            }
            total += sep_len;
        }
    }
    if (total > (size_t)INT64_MAX) {
        aic_rt_string_runtime_panic("join", "OVERFLOW", "output-size-overflow");
        return;
    }

    char* out = (char*)malloc(total + 1);
    size_t pos = 0;
    for (size_t i = 0; i < count; ++i) {
        size_t part_len = (size_t)parts[i].len;
        if (part_len > 0) {
            aic_rt_copy_text(out + pos, parts[i].ptr, part_len);
            pos += part_len;
        }
        if (i + 1 < count && sep_len > 0) {
            aic_rt_copy_text(out + pos, separator_ptr, sep_len);
            pos += sep_len;
        }
    }
    out[total] = '\0';
    aic_rt_write_text_out(out_ptr, out_len, out, total);
}

/* The index in the `{1}` at the start of `text`, and the end of it in `end`. SIZE_MAX when
 * there is no index there, or one that is too large for each list. */
static size_t aic_rt_string_format_index(const char* text, const char* limit, const char** end) {
    const char* at = text + 1;
    size_t index = 0;
    while (at < limit && *at >= '0' && *at <= '9') {
        size_t digit = (size_t)(*at - '0');
        if (index > (SIZE_MAX - 1 - digit) / 10) {
            return SIZE_MAX;
        }
        index = index * 10 + digit;
        at += 1;
    }
    if (at == text + 1 || at == limit || *at != '}') {
        return SIZE_MAX;
    }
    *end = at + 1;
    return index;
}

/* Writes the text of a template to `out`, as far as `room` bytes are enough. `{1}` stands
 * for the argument with this index, and stays as it is when there is none. Returns the
 * length of the whole text, or SIZE_MAX when no text can be so long. */
static size_t aic_rt_string_format_into(
    const char* template_ptr,
    size_t template_n,
    const AicString* args,
    size_t arg_count,
    char* out,
    size_t room
) {
    size_t total = 0;
    const char* at = aic_rt_text_start(template_ptr);
    const char* limit = at + template_n;
    while (at < limit) {
        if (*at == '{') {
            const char* end = at;
            size_t index = aic_rt_string_format_index(at, limit, &end);
            if (index < arg_count) {
                size_t arg_len = (size_t)args[index].len;
                if (total > (size_t)INT64_MAX || arg_len > (size_t)INT64_MAX - total) {
                    return SIZE_MAX;
                }
                if (arg_len > 0 && total + arg_len <= room) {
                    aic_rt_copy_text(out + total, args[index].ptr, arg_len);
                }
                total += arg_len;
                at = end;
                continue;
            }
        }
        /* The template is in memory, so its bytes cannot make `total` wrap around. */
        do {
            if (total < room) {
                out[total] = *at;
            }
            total += 1;
            at += 1;
        } while (at < limit && *at != '{');
    }
    return total;
}

void aic_rt_string_format(
    const char* template_ptr,
    int64_t template_len,
    int64_t template_cap,
    const char* args_ptr,
    int64_t args_len,
    int64_t args_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)template_cap;
    (void)args_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (!aic_rt_string_slice_valid(template_ptr, template_len) || args_len < 0) {
        aic_rt_string_runtime_panic("format", "INVALID_INPUT", "invalid-format-input");
        return;
    }

    size_t template_n = (size_t)template_len;
    size_t arg_count = (size_t)args_len;
    const AicString* args = NULL;
    /* The length when each argument occurs once, as in the template of an f-string. Then one
     * walk is enough. This is only for short texts with up to 10 arguments: `{1}` has 3
     * bytes, and a wrong guess needs little memory. */
    const size_t most = 4096;
    size_t guess = template_n;
    if (arg_count > 0) {
        if (args_ptr == NULL) {
            aic_rt_string_runtime_panic("format", "INVALID_INPUT", "missing-args-pointer");
            return;
        }
        args = (const AicString*)(const void*)args_ptr;
        for (size_t idx = 0; idx < arg_count; ++idx) {
            int64_t arg_len = args[idx].len;
            if (arg_len < 0 || (arg_len > 0 && args[idx].ptr == NULL)) {
                aic_rt_string_runtime_panic("format", "INVALID_INPUT", "invalid-arg-slice");
                return;
            }
            guess = guess > most || (size_t)arg_len > most ? SIZE_MAX : guess + (size_t)arg_len;
        }
    }
    char* out = NULL;
    size_t room = 0;
    if (arg_count <= 10 && guess <= most && 3 * arg_count <= template_n) {
        room = guess - 3 * arg_count;
        out = (char*)malloc(room + 1);
    }
    size_t total = aic_rt_string_format_into(template_ptr, template_n, args, arg_count, out, room);
    if (out == NULL || total != room) {
        free(out);
        if (total > (size_t)INT64_MAX) {
            aic_rt_string_runtime_panic("format", "OVERFLOW", "output-size-overflow");
            return;
        }
        out = (char*)malloc(total + 1);
        (void)aic_rt_string_format_into(template_ptr, template_n, args, arg_count, out, total);
    }
    out[total] = '\0';
    aic_rt_write_text_out(out_ptr, out_len, out, total);
}

/* Like aic_rt_string_append, for the text that a template with its arguments makes.
 * An argument can be the same text. The compiler wrote the template. */
void aic_rt_string_append_format(
    AicString* text,
    const char* template_ptr,
    int64_t template_len,
    const AicString* args,
    int64_t args_len,
    int64_t leaves_room
) {
    size_t left = aic_rt_string_slice_valid(text->ptr, text->len) ? (size_t)text->len : 0;
    size_t template_n = (size_t)template_len;
    size_t arg_count = (size_t)args_len;
    size_t right = aic_rt_string_format_into(template_ptr, template_n, args, arg_count, NULL, 0);
    if (right == 0) {
        return;
    }
    if (right > (size_t)INT64_MAX - left) {
        aic_rt_out_of_memory(1, right);
    }
    char* room = aic_rt_string_room(text, left, left + right, leaves_room);
    (void)aic_rt_string_format_into(template_ptr, template_n, args, arg_count, room + left, right);
    aic_rt_string_put(text, room, left + right);
}

/* The functions of `std.path` only work on text, so they keep a zero byte. The functions that
 * use the path refuse it. */
void aic_rt_path_join(
    const char* left_ptr,
    int64_t left_len,
    int64_t left_cap,
    const char* right_ptr,
    int64_t right_len,
    int64_t right_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)left_cap;
    (void)right_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    char* left = aic_rt_fs_copy_slice(left_ptr, left_len);
    char* right = aic_rt_fs_copy_slice(right_ptr, right_len);
    if (left == NULL || right == NULL) {
        free(left);
        free(right);
        return;
    }
    size_t left_n = (size_t)left_len;
    size_t right_n = (size_t)right_len;
    if (right_n == 0) {
        aic_rt_write_text_out(out_ptr, out_len, left, left_n);
        free(right);
        return;
    }
    if (left_n == 0 || aic_rt_path_is_abs_cstr(right)) {
        aic_rt_write_text_out(out_ptr, out_len, right, right_n);
        free(left);
        return;
    }
    int need_sep = !(aic_rt_path_is_sep(left[left_n - 1]) || aic_rt_path_is_sep(right[0]));
#ifdef _WIN32
    char sep = '\\';
#else
    char sep = '/';
#endif
    size_t out_n = left_n + (need_sep ? 1 : 0) + right_n;
    char* out = (char*)malloc(out_n + 1);
    size_t pos = 0;
    memcpy(out + pos, left, left_n);
    pos += left_n;
    if (need_sep) {
        out[pos++] = sep;
    }
    memcpy(out + pos, right, right_n);
    out[out_n] = '\0';
    free(left);
    free(right);
    aic_rt_write_text_out(out_ptr, out_len, out, out_n);
}

void aic_rt_path_basename(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)path_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    char* path = aic_rt_fs_copy_slice(path_ptr, path_len);
    if (path == NULL) {
        return;
    }
    size_t n = (size_t)path_len;
    while (n > 0 && aic_rt_path_is_sep(path[n - 1])) {
        n -= 1;
    }
    if (n == 0) {
        free(path);
        aic_rt_write_string_out(out_ptr, out_len, aic_rt_copy_bytes("", 0));
        return;
    }
    size_t start = n;
    while (start > 0 && !aic_rt_path_is_sep(path[start - 1])) {
        start -= 1;
    }
    char* out = aic_rt_copy_bytes(path + start, n - start);
    free(path);
    aic_rt_write_text_out(out_ptr, out_len, out, n - start);
}

void aic_rt_path_dirname(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)path_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    char* path = aic_rt_fs_copy_slice(path_ptr, path_len);
    if (path == NULL) {
        return;
    }
    if (path_len == 0) {
        /* The empty path has no file name, and it is not the root. */
        free(path);
        aic_rt_write_string_out(out_ptr, out_len, aic_rt_copy_bytes(".", 1));
        return;
    }
    size_t n = (size_t)path_len;
    while (n > 0 && aic_rt_path_is_sep(path[n - 1])) {
        n -= 1;
    }
    if (n == 0) {
#ifdef _WIN32
        char* root = aic_rt_copy_bytes("\\", 1);
#else
        char* root = aic_rt_copy_bytes("/", 1);
#endif
        free(path);
        aic_rt_write_string_out(out_ptr, out_len, root);
        return;
    }
    size_t end = n;
    while (end > 0 && !aic_rt_path_is_sep(path[end - 1])) {
        end -= 1;
    }
    if (end == 0) {
        free(path);
        aic_rt_write_string_out(out_ptr, out_len, aic_rt_copy_bytes(".", 1));
        return;
    }
    if (end == 1 && aic_rt_path_is_sep(path[0])) {
        char* root = aic_rt_copy_bytes(path, 1);
        free(path);
        aic_rt_write_string_out(out_ptr, out_len, root);
        return;
    }
    char* out = aic_rt_copy_bytes(path, end - 1);
    free(path);
    aic_rt_write_text_out(out_ptr, out_len, out, end - 1);
}

void aic_rt_path_extension(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)path_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    char* path = aic_rt_fs_copy_slice(path_ptr, path_len);
    if (path == NULL) {
        return;
    }
    size_t n = (size_t)path_len;
    while (n > 0 && aic_rt_path_is_sep(path[n - 1])) {
        n -= 1;
    }
    if (n == 0) {
        free(path);
        aic_rt_write_string_out(out_ptr, out_len, aic_rt_copy_bytes("", 0));
        return;
    }
    size_t start = n;
    while (start > 0 && !aic_rt_path_is_sep(path[start - 1])) {
        start -= 1;
    }
    const char* name = path + start;
    size_t name_n = n - start;
    const char* dot = NULL;
    for (size_t i = 0; i < name_n; ++i) {
        if (name[i] == '.') {
            dot = &name[i];
        }
    }
    if (dot == NULL || dot == name) {
        free(path);
        aic_rt_write_string_out(out_ptr, out_len, aic_rt_copy_bytes("", 0));
        return;
    }
    size_t ext_n = (size_t)(name + name_n - (dot + 1));
    char* out = aic_rt_copy_bytes(dot + 1, ext_n);
    free(path);
    aic_rt_write_text_out(out_ptr, out_len, out, ext_n);
}

int64_t aic_rt_path_is_abs(const char* path_ptr, int64_t path_len, int64_t path_cap) {
    (void)path_cap;
    char* path = aic_rt_fs_copy_slice(path_ptr, path_len);
    if (path == NULL) {
        return 0;
    }
    int64_t out = aic_rt_path_is_abs_cstr(path) ? 1 : 0;
    free(path);
    return out;
}

static int64_t aic_rt_proc_map_errno(int err) {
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
        #ifdef ESRCH
        case ESRCH:
            return 5;  // UnknownProcess
        #endif
        #ifdef ECHILD
        case ECHILD:
            return 5;  // UnknownProcess
        #endif
        default:
            return 4;  // Io
    }
}

#ifdef _WIN32
static int64_t aic_rt_proc_map_win_error(uint64_t err) {
    switch (err) {
        case ERROR_FILE_NOT_FOUND:
        case ERROR_PATH_NOT_FOUND:
        case ERROR_INVALID_DRIVE:
        case ERROR_BAD_PATHNAME:
        case ERROR_DIRECTORY:
            return 1;  // NotFound
        case ERROR_ACCESS_DENIED:
        case ERROR_SHARING_VIOLATION:
        case ERROR_PRIVILEGE_NOT_HELD:
            return 2;  // PermissionDenied
        case ERROR_INVALID_PARAMETER:
        case ERROR_INVALID_NAME:
        case ERROR_BAD_ARGUMENTS:
        case ERROR_BAD_ENVIRONMENT:
            return 3;  // InvalidInput
        case ERROR_INVALID_HANDLE:
        case ERROR_NOT_FOUND:
        case ERROR_NO_MORE_FILES:
            return 5;  // UnknownProcess
        default:
            return 4;  // Io
    }
}
#endif

static int64_t aic_rt_proc_decode_wait_status(int status) {
#ifdef _WIN32
    return (int64_t)status;
#else
    if (WIFEXITED(status)) {
        return (int64_t)WEXITSTATUS(status);
    }
    if (WIFSIGNALED(status)) {
        return 128 + (int64_t)WTERMSIG(status);
    }
    return 1;
#endif
}

static int64_t aic_rt_proc_validate_env_items(const AicString* items, int64_t count) {
    if (count < 0) {
        return 3;
    }
    if (count == 0) {
        return 0;
    }
    if (items == NULL) {
        return 3;
    }
    size_t count_n = (size_t)count;
    for (size_t i = 0; i < count_n; ++i) {
        int64_t item_len_long = items[i].len;
        const char* item_ptr = items[i].ptr;
        if (item_len_long <= 0 || item_ptr == NULL) {
            return 3;
        }
        size_t item_len = (size_t)item_len_long;
        if (memchr(item_ptr, '\0', item_len) != NULL) {
            return 3;
        }
        const char* eq = memchr(item_ptr, '=', item_len);
        if (eq == NULL || eq == item_ptr) {
            return 3;
        }
        if (aic_rt_sandbox_keeps(item_ptr, (size_t)(eq - item_ptr))) {
            return aic_rt_sandbox_violation("env", "child", 2);
        }
    }
    return 0;
}

#ifdef _WIN32
static char* aic_rt_proc_read_text_file(const char* path, int64_t* out_len) {
    if (out_len != NULL) {
        *out_len = 0;
    }
    FILE* f = fopen(path, "rb");
    if (f == NULL) {
        return NULL;
    }
    char* text = NULL;
    size_t len = 0;
    int err = aic_rt_file_read_rest(f, &text, &len);
    fclose(f);
    if (err != 0) {
        return NULL;
    }
    if (out_len != NULL) {
        *out_len = (int64_t)len;
    }
    return text;
}

static int64_t aic_rt_proc_make_temp_file_path(const char* prefix, char** out_path) {
    (void)prefix;
    if (out_path == NULL) {
        return 3;
    }
    *out_path = NULL;
    char tmp[L_tmpnam];
    if (tmpnam_s(tmp, sizeof(tmp)) != 0) {
        return 4;
    }
    size_t n = strlen(tmp);
    char* out = (char*)malloc(n + 1);
    memcpy(out, tmp, n + 1);
    FILE* f = fopen(out, "wb");
    if (f != NULL) {
        fclose(f);
    }
    *out_path = out;
    return 0;
}

static int64_t aic_rt_proc_write_text_file(const char* path, const char* text, size_t n) {
    if (path == NULL) {
        return 3;
    }
    FILE* f = fopen(path, "wb");
    if (f == NULL) {
        return aic_rt_proc_map_errno(errno);
    }
    if (n > 0) {
        size_t wrote = fwrite(text, 1, n, f);
        if (wrote != n) {
            fclose(f);
            return 4;
        }
    }
    if (fclose(f) != 0) {
        return 4;
    }
    return 0;
}

static int aic_rt_proc_env_name_overridden(
    const char* entry,
    const AicString* items,
    size_t count
) {
    const char* eq = strchr(entry, '=');
    // Entries such as "=C:=C:\dir" track per-drive working directories; never drop them.
    if (eq == NULL || eq == entry) {
        return 0;
    }
    size_t name_n = (size_t)(eq - entry);
    for (size_t i = 0; i < count; ++i) {
        const char* item_eq = memchr(items[i].ptr, '=', (size_t)items[i].len);
        if (item_eq == NULL) {
            continue;
        }
        size_t item_name_n = (size_t)(item_eq - items[i].ptr);
        if (item_name_n == name_n && _strnicmp(entry, items[i].ptr, name_n) == 0) {
            return 1;
        }
    }
    return 0;
}

// Builds an ANSI environment block for CreateProcessA: the current environment with
// `items` (NAME=VALUE) overriding variables of the same (case-insensitive) name.
static int64_t aic_rt_proc_build_windows_env_block(
    const AicString* items,
    int64_t count,
    char** out_block
) {
    *out_block = NULL;
    if (count <= 0) {
        return 0;
    }
    size_t count_n = (size_t)count;
    LPCH current = GetEnvironmentStringsA();
    if (current == NULL) {
        return aic_rt_proc_map_win_error(GetLastError());
    }
    size_t total = 1;
    for (const char* entry = current; *entry != '\0'; entry += strlen(entry) + 1) {
        if (!aic_rt_proc_env_name_overridden(entry, items, count_n)) {
            total += strlen(entry) + 1;
        }
    }
    for (size_t i = 0; i < count_n; ++i) {
        total += (size_t)items[i].len + 1;
    }
    char* block = (char*)malloc(total);
    size_t pos = 0;
    for (const char* entry = current; *entry != '\0'; entry += strlen(entry) + 1) {
        if (!aic_rt_proc_env_name_overridden(entry, items, count_n)) {
            size_t entry_n = strlen(entry) + 1;
            memcpy(block + pos, entry, entry_n);
            pos += entry_n;
        }
    }
    FreeEnvironmentStringsA(current);
    for (size_t i = 0; i < count_n; ++i) {
        size_t item_n = (size_t)items[i].len;
        memcpy(block + pos, items[i].ptr, item_n);
        pos += item_n;
        block[pos++] = '\0';
    }
    block[pos] = '\0';
    *out_block = block;
    return 0;
}

static int64_t aic_rt_proc_run_windows_command(
    const char* command_line,
    const char* cwd,
    char* env_block,
    int64_t timeout_ms,
    int64_t* out_status,
    int* out_timed_out
) {
    if (out_status != NULL) {
        *out_status = 0;
    }
    if (out_timed_out != NULL) {
        *out_timed_out = 0;
    }
    if (command_line == NULL || command_line[0] == '\0' || timeout_ms < 0) {
        return 3;
    }

    size_t command_len = strlen(command_line);
    char* mutable_command = (char*)malloc(command_len + 1);
    memcpy(mutable_command, command_line, command_len + 1);

    STARTUPINFOA startup;
    PROCESS_INFORMATION process_info;
    ZeroMemory(&startup, sizeof(startup));
    ZeroMemory(&process_info, sizeof(process_info));
    startup.cb = (DWORD)sizeof(startup);

    const char* launch_cwd = (cwd != NULL && cwd[0] != '\0') ? cwd : NULL;
    BOOL created = CreateProcessA(
        NULL,
        mutable_command,
        NULL,
        NULL,
        FALSE,
        CREATE_NO_WINDOW,
        env_block,
        launch_cwd,
        &startup,
        &process_info
    );
    free(mutable_command);
    if (!created) {
        return aic_rt_proc_map_win_error(GetLastError());
    }
    CloseHandle(process_info.hThread);

    DWORD wait_budget = timeout_ms == 0 ? INFINITE : (DWORD)timeout_ms;
    DWORD wait_rc = WaitForSingleObject(process_info.hProcess, wait_budget);
    int timed_out = 0;
    if (wait_rc == WAIT_TIMEOUT) {
        timed_out = 1;
        (void)TerminateProcess(process_info.hProcess, 124);
        wait_rc = WaitForSingleObject(process_info.hProcess, INFINITE);
    }
    if (wait_rc == WAIT_FAILED) {
        DWORD wait_err = GetLastError();
        CloseHandle(process_info.hProcess);
        return aic_rt_proc_map_win_error(wait_err);
    }

    DWORD exit_code = 0;
    if (!GetExitCodeProcess(process_info.hProcess, &exit_code)) {
        DWORD code_err = GetLastError();
        CloseHandle(process_info.hProcess);
        return aic_rt_proc_map_win_error(code_err);
    }
    CloseHandle(process_info.hProcess);

    if (out_timed_out != NULL) {
        *out_timed_out = timed_out;
    }
    if (out_status != NULL) {
        *out_status = timed_out ? 124 : (int64_t)exit_code;
    }
    return 0;
}

static int64_t aic_rt_proc_run_shell_with_options(
    const char* command,
    const char* stdin_text,
    size_t stdin_len,
    const char* cwd,
    const AicString* env_items,
    int64_t env_count,
    int64_t timeout_ms,
    int64_t* out_status,
    char** out_stdout_ptr,
    int64_t* out_stdout_len,
    char** out_stderr_ptr,
    int64_t* out_stderr_len
) {
    if (out_status != NULL) {
        *out_status = 0;
    }
    if (out_stdout_ptr != NULL) {
        *out_stdout_ptr = NULL;
    }
    if (out_stdout_len != NULL) {
        *out_stdout_len = 0;
    }
    if (out_stderr_ptr != NULL) {
        *out_stderr_ptr = NULL;
    }
    if (out_stderr_len != NULL) {
        *out_stderr_len = 0;
    }
    if (command == NULL || command[0] == '\0' || timeout_ms < 0) {
        return 3;
    }

    int64_t env_valid = aic_rt_proc_validate_env_items(env_items, env_count);
    if (env_valid != 0) {
        return env_valid;
    }

    char* stdout_path = NULL;
    char* stderr_path = NULL;
    char* stdin_path = NULL;
    int64_t mk_out = aic_rt_proc_make_temp_file_path("aic_proc_out_", &stdout_path);
    if (mk_out != 0) {
        free(stdout_path);
        return mk_out;
    }
    int64_t mk_err = aic_rt_proc_make_temp_file_path("aic_proc_err_", &stderr_path);
    if (mk_err != 0) {
        remove(stdout_path);
        free(stdout_path);
        free(stderr_path);
        return mk_err;
    }
    int64_t mk_in = aic_rt_proc_make_temp_file_path("aic_proc_in_", &stdin_path);
    if (mk_in != 0) {
        remove(stdout_path);
        remove(stderr_path);
        free(stdout_path);
        free(stderr_path);
        free(stdin_path);
        return mk_in;
    }
    int64_t wrote = aic_rt_proc_write_text_file(stdin_path, stdin_text, stdin_len);
    if (wrote != 0) {
        remove(stdout_path);
        remove(stderr_path);
        remove(stdin_path);
        free(stdout_path);
        free(stderr_path);
        free(stdin_path);
        return wrote;
    }

    size_t body_n = strlen(command) + strlen(stdin_path) +
                    strlen(stdout_path) + strlen(stderr_path) + 64;
    char* body = (char*)malloc(body_n);

    size_t pos = 0;
    int written_n = snprintf(
        body + pos,
        body_n - pos,
        "( %s ) <\"%s\" >\"%s\" 2>\"%s\"",
        command,
        stdin_path,
        stdout_path,
        stderr_path
    );
    if (written_n < 0 || (size_t)written_n >= body_n - pos) {
        free(body);
        remove(stdout_path);
        remove(stderr_path);
        remove(stdin_path);
        free(stdout_path);
        free(stderr_path);
        free(stdin_path);
        return 4;
    }
    pos += (size_t)written_n;

    size_t command_n = 11 + pos + 1;
    char* command_line = (char*)malloc(command_n);
    memcpy(command_line, "cmd.exe /C ", 11);
    memcpy(command_line + 11, body, pos);
    command_line[11 + pos] = '\0';
    free(body);

    char* env_block = NULL;
    int64_t env_rc = aic_rt_proc_build_windows_env_block(env_items, env_count, &env_block);
    int64_t run_status = 0;
    int timed_out = 0;
    int64_t run_rc = env_rc;
    if (env_rc == 0) {
        run_rc = aic_rt_proc_run_windows_command(
            command_line,
            cwd,
            env_block,
            timeout_ms,
            &run_status,
            &timed_out
        );
    }
    free(env_block);
    free(command_line);

    int64_t stdout_n = 0;
    int64_t stderr_n = 0;
    char* stdout_text = aic_rt_proc_read_text_file(stdout_path, &stdout_n);
    char* stderr_text = aic_rt_proc_read_text_file(stderr_path, &stderr_n);
    remove(stdout_path);
    remove(stderr_path);
    remove(stdin_path);
    free(stdout_path);
    free(stderr_path);
    free(stdin_path);
    if (run_rc != 0) {
        free(stdout_text);
        free(stderr_text);
        return run_rc;
    }
    if (stdout_text == NULL || stderr_text == NULL) {
        free(stdout_text);
        free(stderr_text);
        return 4;
    }

    if (out_status != NULL) {
        *out_status = timed_out ? 124 : run_status;
    }
    if (out_stdout_ptr != NULL) {
        *out_stdout_ptr = stdout_text;
    } else {
        free(stdout_text);
    }
    if (out_stdout_len != NULL) {
        *out_stdout_len = stdout_n;
    }
    if (out_stderr_ptr != NULL) {
        *out_stderr_ptr = stderr_text;
    } else {
        free(stderr_text);
    }
    if (out_stderr_len != NULL) {
        *out_stderr_len = stderr_n;
    }
    return 0;
}

static int64_t aic_rt_proc_run_shell(
    const char* command,
    int64_t* out_status,
    char** out_stdout_ptr,
    int64_t* out_stdout_len,
    char** out_stderr_ptr,
    int64_t* out_stderr_len
) {
    if (out_status != NULL) {
        *out_status = 0;
    }
    if (out_stdout_ptr != NULL) {
        *out_stdout_ptr = NULL;
    }
    if (out_stdout_len != NULL) {
        *out_stdout_len = 0;
    }
    if (out_stderr_ptr != NULL) {
        *out_stderr_ptr = NULL;
    }
    if (out_stderr_len != NULL) {
        *out_stderr_len = 0;
    }
    if (command == NULL || command[0] == '\0') {
        return 3;
    }

    char* stdout_path = NULL;
    char* stderr_path = NULL;
    int64_t mk_out = aic_rt_proc_make_temp_file_path("aic_proc_out_", &stdout_path);
    if (mk_out != 0) {
        free(stdout_path);
        return mk_out;
    }
    int64_t mk_err = aic_rt_proc_make_temp_file_path("aic_proc_err_", &stderr_path);
    if (mk_err != 0) {
        free(stdout_path);
        free(stderr_path);
        return mk_err;
    }

    size_t wrapped_n = strlen(command) + strlen(stdout_path) + strlen(stderr_path) + 40;
    char* wrapped = (char*)malloc(wrapped_n);
    snprintf(
        wrapped,
        wrapped_n,
        "( %s ) >\"%s\" 2>\"%s\"",
        command,
        stdout_path,
        stderr_path
    );

    int rc = system(wrapped);
    int err = errno;
    free(wrapped);
    if (rc == -1) {
        remove(stdout_path);
        remove(stderr_path);
        free(stdout_path);
        free(stderr_path);
        return aic_rt_proc_map_errno(err);
    }

    int64_t stdout_n = 0;
    int64_t stderr_n = 0;
    char* stdout_text = aic_rt_proc_read_text_file(stdout_path, &stdout_n);
    char* stderr_text = aic_rt_proc_read_text_file(stderr_path, &stderr_n);
    remove(stdout_path);
    remove(stderr_path);
    free(stdout_path);
    free(stderr_path);
    if (stdout_text == NULL || stderr_text == NULL) {
        free(stdout_text);
        free(stderr_text);
        return 4;
    }

    if (out_status != NULL) {
        *out_status = aic_rt_proc_decode_wait_status(rc);
    }
    if (out_stdout_ptr != NULL) {
        *out_stdout_ptr = stdout_text;
    } else {
        free(stdout_text);
    }
    if (out_stdout_len != NULL) {
        *out_stdout_len = stdout_n;
    }
    if (out_stderr_ptr != NULL) {
        *out_stderr_ptr = stderr_text;
    } else {
        free(stderr_text);
    }
    if (out_stderr_len != NULL) {
        *out_stderr_len = stderr_n;
    }
    return 0;
}
#endif

/*
 * How std.proc starts processes. (Windows has its own way above.)
 *
 * A program gets a list of arguments, and no shell reads them, so each of them
 * arrives as it is. The functions that take a command start the shell in this way.
 *
 * The child of a `fork` in a program with threads may call only functions that
 * take no lock and allocate nothing: another thread can hold the lock of
 * `malloc` or `setenv` at the moment of the fork. The parent therefore prepares
 * everything, and each `fork` holds `aic_rt_env_lock`.
 */
#ifndef _WIN32
#if defined(__linux__) && !defined(SYS_close_range)
#define SYS_close_range 436
#endif

static int aic_rt_proc_env_same_name(const char* entry, const AicString* item) {
    const char* eq = memchr(item->ptr, '=', (size_t)item->len);
    if (eq == NULL) {
        return 0;
    }
    size_t bytes = (size_t)(eq - item->ptr) + 1; /* the name and the '=' */
    return strncmp(entry, item->ptr, bytes) == 0;
}

/* The environment for a child: the present one, with `items` (NAME=VALUE) in
 * place of variables with the same name. The caller holds `aic_rt_env_lock`
 * until the fork, because the block points to the present environment. It is one
 * allocation for `aic_rt_sys_free`. */
static char** aic_rt_proc_build_env(const AicString* items, int64_t count) {
    size_t count_n = (size_t)count;
    size_t present = 0;
    while (environ != NULL && environ[present] != NULL) {
        present += 1;
    }
    size_t text = 0;
    for (size_t i = 0; i < count_n; ++i) {
        text += (size_t)items[i].len + 1;
    }
    char** block = (char**)aic_rt_sys_malloc((present + count_n + 1) * sizeof(char*) + text);
    char* cursor = (char*)(block + present + count_n + 1);
    size_t len = 0;
    for (size_t i = 0; i < present; ++i) {
        int replaced = 0;
        for (size_t j = 0; j < count_n && !replaced; ++j) {
            replaced = aic_rt_proc_env_same_name(environ[i], &items[j]);
        }
        if (!replaced) {
            block[len++] = environ[i];
        }
    }
    for (size_t i = 0; i < count_n; ++i) {
        /* The last item with a name counts. */
        int replaced = 0;
        for (size_t j = i + 1; j < count_n && !replaced; ++j) {
            replaced = aic_rt_proc_env_same_name(items[i].ptr, &items[j]);
        }
        if (!replaced) {
            memcpy(cursor, items[i].ptr, (size_t)items[i].len);
            cursor[items[i].len] = '\0';
            block[len++] = cursor;
            cursor += (size_t)items[i].len + 1;
        }
    }
    block[len] = NULL;
    return block;
}

static int64_t aic_rt_proc_wait_for_pid(
    pid_t pid,
    int64_t timeout_ms,
    int* out_status,
    int* out_timed_out
) {
    if (out_status != NULL) {
        *out_status = 0;
    }
    if (out_timed_out != NULL) {
        *out_timed_out = 0;
    }
    if (timeout_ms < 0) {
        return 3;
    }

    int status = 0;
    if (timeout_ms == 0) {
        pid_t rc = waitpid(pid, &status, 0);
        while (rc < 0 && errno == EINTR) {
            rc = waitpid(pid, &status, 0);
        }
        if (rc < 0) {
            return aic_rt_proc_map_errno(errno);
        }
        if (out_status != NULL) {
            *out_status = status;
        }
        return 0;
    }

    struct timespec start;
    if (clock_gettime(CLOCK_MONOTONIC, &start) != 0) {
        return aic_rt_proc_map_errno(errno);
    }
    while (1) {
        pid_t rc = waitpid(pid, &status, WNOHANG);
        if (rc == pid) {
            if (out_status != NULL) {
                *out_status = status;
            }
            return 0;
        }
        if (rc < 0) {
            if (errno == EINTR) {
                continue;
            }
            return aic_rt_proc_map_errno(errno);
        }

        struct timespec now;
        if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) {
            return aic_rt_proc_map_errno(errno);
        }
        int64_t elapsed_ms = (int64_t)(now.tv_sec - start.tv_sec) * 1000L;
        elapsed_ms += (int64_t)((now.tv_nsec - start.tv_nsec) / 1000000L);
        if (elapsed_ms >= timeout_ms) {
            if (kill(pid, SIGKILL) != 0 && errno != ESRCH) {
                return aic_rt_proc_map_errno(errno);
            }
            rc = waitpid(pid, &status, 0);
            while (rc < 0 && errno == EINTR) {
                rc = waitpid(pid, &status, 0);
            }
            if (rc < 0) {
                return aic_rt_proc_map_errno(errno);
            }
            if (out_status != NULL) {
                *out_status = status;
            }
            if (out_timed_out != NULL) {
                *out_timed_out = 1;
            }
            return 0;
        }
        struct timespec pause;
        pause.tv_sec = 0;
        pause.tv_nsec = 5 * 1000000L;
        (void)nanosleep(&pause, NULL);
    }
}

/* The descriptor that a child reports a failure with. The next ones are closed. */
#define AIC_RT_PROC_REPORT 3

typedef struct {
    char** args;  /* the name first; ends with NULL */
    char** files; /* where the program can be, in this order; ends with NULL */
} AicProgram;

/* What a child gets. The descriptors come after AIC_RT_PROC_REPORT, or are -1 for
 * the ones of this process. */
typedef struct {
    int input;
    int output;
    int errors;
    int report;
    const char* cwd; /* empty for the present folder */
    char** env;      /* NULL for the present environment */
} AicProgramPlace;

static int aic_rt_proc_words_are_valid(const AicString* words, int64_t count) {
    if (words == NULL || count <= 0 || words[0].len <= 0) {
        return 0;
    }
    for (int64_t i = 0; i < count; ++i) {
        size_t len = (size_t)words[i].len;
        /* The system ends a text at the first zero byte. */
        if (len > 0 && (words[i].ptr == NULL || memchr(words[i].ptr, '\0', len) != NULL)) {
            return 0;
        }
    }
    return 1;
}

/* What a caller can choose for the programs that it starts. */
typedef struct {
    const char* search;    /* the folders for the names of programs; NULL for the PATH of the child */
    const char* input;     /* NULL for the input of this process */
    size_t input_len;
    const char* cwd;       /* empty for the present folder */
    const AicString* env;
    int64_t env_count;
} AicProgramOptions;

/* The caller frees the result with `aic_rt_sys_free`. */
static char* aic_rt_proc_search_path(const AicProgramOptions* options) {
    const char* path = options->search;
    size_t len = path != NULL ? strlen(path) : 0;
    /* The last entry with a name counts. */
    for (int64_t i = options->env_count; path == NULL && i > 0; --i) {
        const AicString* entry = &options->env[i - 1];
        if (entry->len >= 5 && memcmp(entry->ptr, "PATH=", 5) == 0) {
            path = entry->ptr + 5;
            len = (size_t)entry->len - 5;
        }
    }
    if (path == NULL) {
        return aic_rt_env_copy_or("PATH", "/usr/bin:/bin");
    }
    char* copy = (char*)aic_rt_sys_malloc(len + 1);
    memcpy(copy, path, len);
    copy[len] = '\0';
    return copy;
}

/* The caller frees `args` of the result, which has everything in it. */
static AicProgram aic_rt_proc_program(const AicString* words, size_t count, const char* path) {
    size_t name_len = (size_t)words[0].len;
    int is_path = memchr(words[0].ptr, '/', name_len) != NULL;
    size_t places = 1;
    size_t text = 0;
    for (size_t i = 0; i < count; ++i) {
        text += (size_t)words[i].len + 1;
    }
    if (!is_path) {
        for (const char* at = path; *at != '\0'; ++at) {
            places += *at == ':';
        }
        /* Each place has a folder, or a '.' for an empty one, a '/', the name and a zero. */
        text += strlen(path) + places * (name_len + 3);
    }
    char** args = (char**)malloc((count + places + 2) * sizeof(char*) + text);
    char** files = args + count + 1;
    char* cursor = (char*)(files + places + 1);
    for (size_t i = 0; i < count; ++i) {
        size_t len = (size_t)words[i].len;
        args[i] = cursor;
        if (len > 0) {
            memcpy(cursor, words[i].ptr, len);
        }
        cursor[len] = '\0';
        cursor += len + 1;
    }
    args[count] = NULL;
    if (is_path) {
        files[0] = args[0];
        files[1] = NULL;
        return (AicProgram){args, files};
    }
    const char* folder = path;
    for (size_t i = 0; i < places; ++i) {
        size_t len = strcspn(folder, ":");
        files[i] = cursor;
        /* An empty entry is the present folder. */
        if (len == 0) {
            *cursor++ = '.';
        }
        memcpy(cursor, folder, len);
        cursor += len;
        *cursor++ = '/';
        memcpy(cursor, args[0], name_len + 1);
        cursor += name_len + 1;
        folder += len + 1;
    }
    files[places] = NULL;
    return (AicProgram){args, files};
}

/* `fd`, or a copy of it, after AIC_RT_PROC_REPORT and without a way into another
 * program. Returns -1 with `errno` when there is none, also for an `fd` of -1. */
static int aic_rt_proc_own_fd(int fd) {
    if (fd > AIC_RT_PROC_REPORT) {
        (void)fcntl(fd, F_SETFD, FD_CLOEXEC);
        return fd;
    }
    if (fd < 0) {
        return -1;
    }
    int copy = fcntl(fd, F_DUPFD_CLOEXEC, AIC_RT_PROC_REPORT + 1);
    int err = errno;
    (void)close(fd);
    errno = err;
    return copy;
}

/* Returns 0, or the `errno` of the failure. */
static int aic_rt_proc_pipe_pair(int ends[2]) {
    int raw[2];
    if (pipe(raw) != 0) {
        return errno;
    }
    ends[0] = aic_rt_proc_own_fd(raw[0]);
    int err = ends[0] < 0 ? errno : 0;
    ends[1] = aic_rt_proc_own_fd(raw[1]);
    return ends[1] < 0 ? errno : err;
}

static void aic_rt_proc_drop_fd(int* fd) {
    if (*fd >= 0) {
        (void)close(*fd);
    }
    *fd = -1;
}

/* A file without a name, which goes away with its last descriptor. */
static int aic_rt_proc_nameless_file(void) {
    char* folder = aic_rt_env_copy_or("TMPDIR", "/tmp");
    size_t bytes = strlen(folder) + sizeof("/aic_proc_XXXXXX");
    char* name = (char*)aic_rt_sys_malloc(bytes);
    snprintf(name, bytes, "%s/aic_proc_XXXXXX", folder);
    aic_rt_sys_free(folder);
    int fd = mkstemp(name);
    int err = errno;
    if (fd >= 0) {
        (void)unlink(name);
    }
    aic_rt_sys_free(name);
    errno = err;
    return aic_rt_proc_own_fd(fd);
}

/* Returns 0, or the `errno` of the failure. */
static int aic_rt_proc_fill_file(int fd, const char* text, size_t len) {
    size_t done = 0;
    while (done < len) {
        ssize_t part = write(fd, text + done, len - done);
        if (part < 0 && errno != EINTR) {
            return errno;
        }
        done += part > 0 ? (size_t)part : 0;
    }
    return lseek(fd, 0, SEEK_SET) < 0 ? errno : 0;
}

/* The text of the file. A process that still writes to it does not matter. */
static int64_t aic_rt_proc_take_file(int fd, char** out_text, int64_t* out_len) {
    struct stat info;
    if (fstat(fd, &info) != 0) {
        return aic_rt_proc_map_errno(errno);
    }
    size_t size = (size_t)info.st_size;
    char* text = (char*)malloc(size + 1);
    size_t done = 0;
    while (done < size) {
        ssize_t part = pread(fd, text + done, size - done, (off_t)done);
        if (part < 0 && errno == EINTR) {
            continue;
        }
        if (part < 0) {
            int err = errno;
            free(text);
            return aic_rt_proc_map_errno(err);
        }
        if (part == 0) {
            break;
        }
        done += (size_t)part;
    }
    text[done] = '\0';
    *out_text = text;
    *out_len = (int64_t)done;
    return 0;
}

/* In the child: closes everything after AIC_RT_PROC_REPORT. Another thread of this
 * process can have opened a file or a socket at any moment. In the new program, a
 * connection would stay open, and the program could read it. */
static void aic_rt_proc_close_others(void) {
    int first = AIC_RT_PROC_REPORT + 1;
#ifdef __linux__
    if (syscall(SYS_close_range, (unsigned)first, ~0U, 0U) == 0) {
        return;
    }
#endif
#ifdef __APPLE__
    struct proc_fdinfo open_fds[256];
    for (int closed = 1; closed > 0;) {
        int bytes = proc_pidinfo(getpid(), PROC_PIDLISTFDS, 0, open_fds, sizeof(open_fds));
        closed = 0;
        for (size_t i = 0; bytes > 0 && i < (size_t)bytes / sizeof(open_fds[0]); ++i) {
            if (open_fds[i].proc_fd >= first && close(open_fds[i].proc_fd) == 0) {
                closed += 1;
            }
        }
    }
#else
    struct rlimit limit;
    int end = 1 << 20;
    if (getrlimit(RLIMIT_NOFILE, &limit) == 0 && limit.rlim_cur < (rlim_t)end) {
        end = (int)limit.rlim_cur;
    }
    for (int fd = first; fd < end; ++fd) {
        (void)close(fd);
    }
#endif
}

/* In the child. Returns the `errno` of the first step that fails. */
static int aic_rt_proc_become(const AicProgram* program, const AicProgramPlace* place) {
    if (place->input >= 0 && dup2(place->input, STDIN_FILENO) < 0) {
        return errno;
    }
    if (place->output >= 0 && dup2(place->output, STDOUT_FILENO) < 0) {
        return errno;
    }
    if (place->errors >= 0 && dup2(place->errors, STDERR_FILENO) < 0) {
        return errno;
    }
    aic_rt_proc_close_others();
    if (place->cwd[0] != '\0' && chdir(place->cwd) != 0) {
        return errno;
    }
    /* A program that waits for signals (`std.signal`) blocks them. The new program would
     * keep the mask, and `kill` would not end it. */
    sigset_t none;
    (void)sigemptyset(&none);
    (void)sigprocmask(SIG_SETMASK, &none, NULL);
    char** env = place->env != NULL ? place->env : environ;
    int reason = ENOENT;
    for (char** file = program->files; *file != NULL; ++file) {
        (void)execve(*file, program->args, env);
        if (errno == EACCES) {
            /* A later place can have one that runs. */
            reason = EACCES;
        } else if (errno != ENOENT && errno != ENOTDIR) {
            return errno;
        }
    }
    return reason;
}

/* The caller holds `aic_rt_env_lock`. Returns -1 with `errno` on failure. */
static pid_t aic_rt_proc_fork_program(const AicProgram* program, const AicProgramPlace* place) {
    pid_t pid = fork();
    if (pid != 0) {
        return pid;
    }
    if (dup2(place->report, AIC_RT_PROC_REPORT) < 0) {
        _exit(127);
    }
    (void)fcntl(AIC_RT_PROC_REPORT, F_SETFD, FD_CLOEXEC);
    int reason = aic_rt_proc_become(program, place);
    ssize_t written = write(AIC_RT_PROC_REPORT, &reason, sizeof(reason));
    (void)written;
    _exit(127);
}

/* Waits until all children run their program. Returns 0, or the `errno` of the first
 * that has none: the end of the pipe that a child has goes away with its `exec`. */
static int aic_rt_proc_read_report(int fd) {
    int reason = 0;
    ssize_t len = 0;
    do {
        len = read(fd, &reason, sizeof(reason));
    } while (len < 0 && errno == EINTR);
    if (len < 0) {
        return errno;
    }
    return len == (ssize_t)sizeof(reason) ? reason : 0;
}

static void aic_rt_proc_stop_all(const pid_t* pids, size_t count) {
    for (size_t i = 0; i < count; ++i) {
        (void)kill(pids[i], SIGKILL);
    }
    for (size_t i = 0; i < count; ++i) {
        while (waitpid(pids[i], NULL, 0) < 0 && errno == EINTR) {
        }
    }
}

/* Starts the programs of `stages`, each with the output of the one before as its
 * input. Each stage is a list of words. Descriptors of -1 are the ones of this
 * process. When one of the programs does not start, none of them runs on. */
static int64_t aic_rt_proc_start(
    const AicString* stages,
    size_t count,
    const AicProgramOptions* options,
    int output,
    int errors,
    pid_t* pids
) {
    if (options->cwd == NULL) {
        return 3;
    }
    for (size_t i = 0; i < count; ++i) {
        if (!aic_rt_proc_words_are_valid((const AicString*)(const void*)stages[i].ptr, stages[i].len)) {
            return 3;
        }
    }
    int64_t env_valid = aic_rt_proc_validate_env_items(options->env, options->env_count);
    if (env_valid != 0) {
        return env_valid;
    }
    int input = -1;
    if (options->input != NULL) {
        input = aic_rt_proc_nameless_file();
        if (input < 0 || aic_rt_proc_fill_file(input, options->input, options->input_len) != 0) {
            aic_rt_proc_drop_fd(&input);
            return 4;
        }
    }
    AicProgram* programs = (AicProgram*)malloc(count * sizeof(AicProgram));
    char* path = aic_rt_proc_search_path(options);
    for (size_t i = 0; i < count; ++i) {
        const AicString* words = (const AicString*)(const void*)stages[i].ptr;
        programs[i] = aic_rt_proc_program(words, (size_t)stages[i].len, path);
    }
    aic_rt_sys_free(path);

    int report[2] = {-1, -1};
    int err = aic_rt_proc_pipe_pair(report);
    size_t started = 0;
    (void)pthread_mutex_lock(&aic_rt_env_lock);
    char** env = options->env_count > 0 ? aic_rt_proc_build_env(options->env, options->env_count) : NULL;
    while (err == 0 && started < count) {
        int link[2] = {-1, -1};
        if (started + 1 < count) {
            err = aic_rt_proc_pipe_pair(link);
        }
        if (err == 0) {
            AicProgramPlace place = {
                .input = input,
                .output = link[1] >= 0 ? link[1] : output,
                .errors = errors,
                .report = report[1],
                .cwd = options->cwd,
                .env = env,
            };
            pid_t pid = aic_rt_proc_fork_program(&programs[started], &place);
            if (pid < 0) {
                err = errno;
            } else {
                pids[started] = pid;
                started += 1;
            }
        }
        aic_rt_proc_drop_fd(&input);
        aic_rt_proc_drop_fd(&link[1]);
        input = link[0];
    }
    (void)pthread_mutex_unlock(&aic_rt_env_lock);
    aic_rt_sys_free(env);
    aic_rt_proc_drop_fd(&input);
    aic_rt_proc_drop_fd(&report[1]);
    if (err == 0) {
        err = aic_rt_proc_read_report(report[0]);
    }
    aic_rt_proc_drop_fd(&report[0]);
    for (size_t i = 0; i < count; ++i) {
        free(programs[i].args);
    }
    free(programs);
    if (err != 0) {
        aic_rt_proc_stop_all(pids, started);
        return aic_rt_proc_map_errno(err);
    }
    return 0;
}

/* Waits for all processes. The status is the one of the last, or 124 when
 * `timeout_ms` is not 0 and over: then the ones that still run are stopped. */
static int64_t aic_rt_proc_wait_all(
    const pid_t* pids, size_t count, int64_t timeout_ms, int64_t* out_status
) {
    int64_t start = aic_rt_clock_monotonic_ms();
    for (size_t i = 0; i < count; ++i) {
        int64_t left = 0;
        if (timeout_ms > 0) {
            left = timeout_ms - (aic_rt_clock_monotonic_ms() - start);
            left = left > 0 ? left : 1;
        }
        int status = 0;
        int timed_out = 0;
        int64_t waited = aic_rt_proc_wait_for_pid(pids[i], left, &status, &timed_out);
        if (waited != 0 || timed_out) {
            aic_rt_proc_stop_all(pids + i + 1, count - i - 1);
            *out_status = 124;
            return waited;
        }
        *out_status = aic_rt_proc_decode_wait_status(status);
    }
    return 0;
}

/* Runs the programs of `stages` to their end. */
static int64_t aic_rt_proc_run_stages(
    const AicString* stages,
    size_t count,
    const AicProgramOptions* options,
    int64_t timeout_ms,
    int64_t* out_status,
    char** out_stdout_ptr,
    int64_t* out_stdout_len,
    char** out_stderr_ptr,
    int64_t* out_stderr_len
) {
    *out_status = 0;
    *out_stdout_ptr = NULL;
    *out_stdout_len = 0;
    *out_stderr_ptr = NULL;
    *out_stderr_len = 0;
    if (stages == NULL || count == 0 || timeout_ms < 0) {
        return 3;
    }
    int64_t result = 4;
    int output = aic_rt_proc_nameless_file();
    int errors = aic_rt_proc_nameless_file();
    if (output >= 0 && errors >= 0) {
        pid_t* pids = (pid_t*)malloc(count * sizeof(pid_t));
        result = aic_rt_proc_start(stages, count, options, output, errors, pids);
        if (result == 0) {
            result = aic_rt_proc_wait_all(pids, count, timeout_ms, out_status);
        }
        free(pids);
    }
    if (result == 0) {
        result = aic_rt_proc_take_file(output, out_stdout_ptr, out_stdout_len);
    }
    if (result == 0) {
        result = aic_rt_proc_take_file(errors, out_stderr_ptr, out_stderr_len);
        if (result != 0) {
            free(*out_stdout_ptr);
            *out_stdout_ptr = NULL;
            *out_stdout_len = 0;
        }
    }
    aic_rt_proc_drop_fd(&output);
    aic_rt_proc_drop_fd(&errors);
    return result;
}

/* Not from PATH, because the caller can have given the child another one. */
#define AIC_RT_PROC_SHELL_FOLDER "/bin"

/* The shell with `command`. The result points to `words`. */
static AicString aic_rt_proc_shell_stage(AicString words[3], AicString command) {
    words[0] = (AicString){"sh", 2, 2};
    words[1] = (AicString){"-c", 2, 2};
    words[2] = command;
    return (AicString){(const char*)(const void*)words, 3, 3};
}

static int64_t aic_rt_proc_run_shell_with_options(
    const char* command,
    const char* stdin_text,
    size_t stdin_len,
    const char* cwd,
    const AicString* env_items,
    int64_t env_count,
    int64_t timeout_ms,
    int64_t* out_status,
    char** out_stdout_ptr,
    int64_t* out_stdout_len,
    char** out_stderr_ptr,
    int64_t* out_stderr_len
) {
    int64_t len = (int64_t)strlen(command);
    AicString words[3];
    AicString stage = aic_rt_proc_shell_stage(words, (AicString){command, len, len});
    AicProgramOptions options = {
        .search = AIC_RT_PROC_SHELL_FOLDER,
        .input = stdin_text,
        .input_len = stdin_len,
        .cwd = cwd,
        .env = env_items,
        .env_count = env_count,
    };
    return aic_rt_proc_run_stages(
        &stage,
        1,
        &options,
        timeout_ms,
        out_status,
        out_stdout_ptr,
        out_stdout_len,
        out_stderr_ptr,
        out_stderr_len
    );
}

/* Runs `commands`, each with a shell of its own, so all output of one is the input of
 * the next. `input` is NULL for the input of this process. */
static int64_t aic_rt_proc_run_shells(
    const AicString* commands,
    size_t count,
    const char* input,
    int64_t* out_status,
    char** out_stdout_ptr,
    int64_t* out_stdout_len,
    char** out_stderr_ptr,
    int64_t* out_stderr_len
) {
    AicString* stages = (AicString*)malloc(count * 4 * sizeof(AicString));
    AicString* words = stages + count;
    int64_t result = 0;
    for (size_t i = 0; i < count; ++i) {
        stages[i] = aic_rt_proc_shell_stage(words + i * 3, commands[i]);
        result = commands[i].len <= 0 ? 3 : result;
    }
    if (result == 0) {
        AicProgramOptions options = {.search = AIC_RT_PROC_SHELL_FOLDER, .input = input, .cwd = ""};
        result = aic_rt_proc_run_stages(
            stages, count, &options, 0,
            out_status, out_stdout_ptr, out_stdout_len, out_stderr_ptr, out_stderr_len
        );
    }
    free(stages);
    return result;
}

/* The command reads the input of this process. */
static int64_t aic_rt_proc_run_shell(
    const char* command,
    int64_t* out_status,
    char** out_stdout_ptr,
    int64_t* out_stdout_len,
    char** out_stderr_ptr,
    int64_t* out_stderr_len
) {
    return aic_rt_proc_run_shell_with_options(
        command,
        NULL,
        0,
        "",
        NULL,
        0,
        0,
        out_status,
        out_stdout_ptr,
        out_stdout_len,
        out_stderr_ptr,
        out_stderr_len
    );
}
#endif

/* A child process. Threads that wait for it hold no lock. The process is reaped
 * by the last thread that leaves the closed slot, so its id cannot belong to
 * another process while a thread uses it. */
typedef struct {
    AicSlotHeader header;
    atomic_int waited; /* 1 after a `wait` got the exit status */
#ifdef _WIN32
    HANDLE process;
#else
    pid_t pid;
#endif
} AicProcSlot;
static AicSlotTable aic_rt_procs = AIC_RT_SLOT_TABLE_INIT(AicProcSlot);
static int64_t aic_rt_proc_table_limit = AIC_RT_SLOT_MAX;
static pthread_once_t aic_rt_proc_limits_once = PTHREAD_ONCE_INIT;

static void aic_rt_proc_limits_init(void) {
    aic_rt_proc_table_limit = aic_rt_env_parse_bounded_long(
        "LIYANA_RT_LIMIT_PROC_HANDLES",
        AIC_RT_SLOT_MAX,
        1,
        AIC_RT_SLOT_MAX
    );
}

static void aic_rt_proc_limits_ensure(void) {
    (void)pthread_once(&aic_rt_proc_limits_once, aic_rt_proc_limits_init);
}

static AicProcSlot* aic_rt_proc_enter(int64_t handle) {
    return (AicProcSlot*)aic_rt_slot_enter(&aic_rt_procs, handle);
}

#ifndef _WIN32
/* The processes that run on after their handle was closed. Each spawn and each
 * close reaps those that ended, so they do not pile up in the system. */
static pthread_mutex_t aic_rt_proc_left_mutex = PTHREAD_MUTEX_INITIALIZER;
static pid_t* aic_rt_proc_left = NULL;
static size_t aic_rt_proc_left_len = 0;
static size_t aic_rt_proc_left_cap = 0;

/* Returns 1 when the process does not run any more. */
static int aic_rt_proc_reap(pid_t pid) {
    pid_t rc = 0;
    do {
        rc = waitpid(pid, NULL, WNOHANG);
    } while (rc < 0 && errno == EINTR);
    return rc != 0;
}

static void aic_rt_proc_reap_left(void) {
    (void)pthread_mutex_lock(&aic_rt_proc_left_mutex);
    size_t kept = 0;
    for (size_t i = 0; i < aic_rt_proc_left_len; ++i) {
        if (!aic_rt_proc_reap(aic_rt_proc_left[i])) {
            aic_rt_proc_left[kept] = aic_rt_proc_left[i];
            kept += 1;
        }
    }
    aic_rt_proc_left_len = kept;
    if (kept == 0) {
        free(aic_rt_proc_left);
        aic_rt_proc_left = NULL;
        aic_rt_proc_left_cap = 0;
    }
    (void)pthread_mutex_unlock(&aic_rt_proc_left_mutex);
}

#ifdef AIC_RT_CHECK_LEAKS
/* Before the leak report: a process can run longer than the program. */
static void aic_rt_proc_forget_left(void) {
    (void)pthread_mutex_lock(&aic_rt_proc_left_mutex);
    free(aic_rt_proc_left);
    aic_rt_proc_left = NULL;
    aic_rt_proc_left_len = 0;
    aic_rt_proc_left_cap = 0;
    (void)pthread_mutex_unlock(&aic_rt_proc_left_mutex);
}
#endif

static void aic_rt_proc_leave_running(pid_t pid) {
    (void)pthread_mutex_lock(&aic_rt_proc_left_mutex);
    if (aic_rt_proc_left_len == aic_rt_proc_left_cap) {
        aic_rt_proc_left_cap = aic_rt_proc_left_cap == 0 ? 8 : aic_rt_proc_left_cap * 2;
        aic_rt_proc_left =
            (pid_t*)realloc(aic_rt_proc_left, aic_rt_proc_left_cap * sizeof(pid_t));
    }
    aic_rt_proc_left[aic_rt_proc_left_len] = pid;
    aic_rt_proc_left_len += 1;
    (void)pthread_mutex_unlock(&aic_rt_proc_left_mutex);
}
#endif

static void aic_rt_proc_leave(AicProcSlot* slot) {
    if (!aic_rt_slot_leave(slot)) {
        return;
    }
#ifdef _WIN32
    CloseHandle(slot->process);
    slot->process = NULL;
#else
    if (!aic_rt_proc_reap(slot->pid)) {
        aic_rt_proc_leave_running(slot->pid);
    }
    slot->pid = 0;
#endif
    aic_rt_slot_put(&aic_rt_procs, slot);
}

/* The owner of the handle goes away. The process runs on, and nobody asks for its
 * status. */
int64_t aic_rt_proc_close(int64_t handle) {
    AicProcSlot* slot = aic_rt_proc_enter(handle);
    if (slot == NULL) {
        return 5;
    }
    (void)aic_rt_slot_end(slot);
    aic_rt_proc_leave(slot);
#ifndef _WIN32
    aic_rt_proc_reap_left();
#endif
    return 0;
}

#ifndef _WIN32
/* Waits for the end of the process and leaves it to `aic_rt_proc_leave` to reap
 * it. Returns 0 with `si_pid` 0 in `out_info` when WNOHANG is set and the
 * process still runs, and an `errno` on failure. */
static int aic_rt_proc_wait_exit(pid_t pid, int options, siginfo_t* out_info) {
    int rc = 0;
    do {
        memset(out_info, 0, sizeof(*out_info));
        rc = waitid(P_PID, (id_t)pid, out_info, WEXITED | WNOWAIT | options);
    } while (rc != 0 && errno == EINTR);
    return rc == 0 ? 0 : errno;
}
#endif

#ifdef _WIN32
int64_t aic_rt_proc_spawn(const char* command_ptr, int64_t command_len, int64_t command_cap, int64_t* out_handle) {
    (void)command_cap;
    AIC_RT_SANDBOX_BLOCK_PROC("spawn", 2);
    *out_handle = 0;
    char* command = aic_rt_fs_copy_name(command_ptr, command_len);
    if (command == NULL || command[0] == '\0') {
        free(command);
        return 3;
    }
    aic_rt_proc_limits_ensure();
    AicProcSlot* slot =
        (AicProcSlot*)aic_rt_slot_take(&aic_rt_procs, aic_rt_proc_table_limit);
    if (slot == NULL) {
        free(command);
        return 4;
    }
    size_t wrapped_n = strlen(command) + 12;
    char* wrapped = (char*)malloc(wrapped_n);
    snprintf(wrapped, wrapped_n, "cmd.exe /C %s", command);

    STARTUPINFOA startup;
    PROCESS_INFORMATION process_info;
    ZeroMemory(&startup, sizeof(startup));
    ZeroMemory(&process_info, sizeof(process_info));
    startup.cb = (DWORD)sizeof(startup);
    BOOL created = CreateProcessA(
        NULL,
        wrapped,
        NULL,
        NULL,
        FALSE,
        CREATE_NO_WINDOW,
        NULL,
        NULL,
        &startup,
        &process_info
    );
    DWORD create_error = created ? 0 : GetLastError();
    free(wrapped);
    free(command);
    if (!created) {
        aic_rt_slot_put(&aic_rt_procs, slot);
        return aic_rt_proc_map_win_error(create_error);
    }
    CloseHandle(process_info.hThread);
    slot->process = process_info.hProcess;
    atomic_store(&slot->waited, 0);
    *out_handle = aic_rt_slot_open(slot);
    return 0;
}

/* No program with a list of arguments on Windows: `Io`. */
int64_t aic_rt_proc_spawn_program(
    const char* words_ptr,
    int64_t words_len,
    int64_t words_cap,
    const char* stdin_ptr,
    int64_t stdin_len,
    int64_t stdin_cap,
    const char* cwd_ptr,
    int64_t cwd_len,
    int64_t cwd_cap,
    const char* env_ptr,
    int64_t env_len,
    int64_t env_cap,
    int64_t timeout_ms,
    int64_t reads_input,
    int64_t* out_handle
) {
    (void)words_ptr, (void)words_len, (void)words_cap;
    (void)stdin_ptr, (void)stdin_len, (void)stdin_cap;
    (void)cwd_ptr, (void)cwd_len, (void)cwd_cap;
    (void)env_ptr, (void)env_len, (void)env_cap;
    (void)timeout_ms, (void)reads_input;
    AIC_RT_SANDBOX_BLOCK_PROC("spawn_program", 2);
    *out_handle = 0;
    return 4;
}
#else
static int64_t aic_rt_proc_spawn_stage(
    const AicString* stage, const AicProgramOptions* options, int64_t* out_handle
) {
    aic_rt_proc_limits_ensure();
    aic_rt_proc_reap_left();
    AicProcSlot* slot =
        (AicProcSlot*)aic_rt_slot_take(&aic_rt_procs, aic_rt_proc_table_limit);
    if (slot == NULL) {
        return 4;
    }
    int64_t result = aic_rt_proc_start(stage, 1, options, -1, -1, &slot->pid);
    if (result != 0) {
        aic_rt_slot_put(&aic_rt_procs, slot);
        return result;
    }
    atomic_store(&slot->waited, 0);
    *out_handle = aic_rt_slot_open(slot);
    return 0;
}

int64_t aic_rt_proc_spawn(const char* command_ptr, int64_t command_len, int64_t command_cap, int64_t* out_handle) {
    AIC_RT_SANDBOX_BLOCK_PROC("spawn", 2);
    *out_handle = 0;
    if (command_len <= 0) {
        return 3;
    }
    AicString words[3];
    AicString stage = aic_rt_proc_shell_stage(words, (AicString){command_ptr, command_len, command_cap});
    AicProgramOptions options = {.search = AIC_RT_PROC_SHELL_FOLDER, .cwd = ""};
    return aic_rt_proc_spawn_stage(&stage, &options, out_handle);
}

/* A process in the background has no time limit: nobody waits for it. */
int64_t aic_rt_proc_spawn_program(
    const char* words_ptr,
    int64_t words_len,
    int64_t words_cap,
    const char* stdin_ptr,
    int64_t stdin_len,
    int64_t stdin_cap,
    const char* cwd_ptr,
    int64_t cwd_len,
    int64_t cwd_cap,
    const char* env_ptr,
    int64_t env_len,
    int64_t env_cap,
    int64_t timeout_ms,
    int64_t reads_input,
    int64_t* out_handle
) {
    (void)stdin_cap, (void)cwd_cap, (void)env_cap;
    AIC_RT_SANDBOX_BLOCK_PROC("spawn_program", 2);
    *out_handle = 0;
    if (timeout_ms != 0) {
        return 3;
    }
    char* cwd = aic_rt_fs_copy_name(cwd_ptr, cwd_len);
    AicString stage = {words_ptr, words_len, words_cap};
    AicProgramOptions options = {
        .input = reads_input ? NULL : stdin_len > 0 ? stdin_ptr : "",
        .input_len = (size_t)stdin_len,
        .cwd = cwd,
        .env = (const AicString*)(const void*)env_ptr,
        .env_count = env_len,
    };
    int64_t result = aic_rt_proc_spawn_stage(&stage, &options, out_handle);
    free(cwd);
    return result;
}
#endif

int64_t aic_rt_proc_wait(int64_t handle, int64_t* out_status) {
    AIC_RT_SANDBOX_BLOCK_PROC("wait", 2);
    if (out_status != NULL) {
        *out_status = 0;
    }
    AicProcSlot* slot = aic_rt_proc_enter(handle);
    if (slot == NULL) {
        return 5;
    }
    int64_t result = 0;
    int64_t status = 0;
#ifdef _WIN32
    DWORD exit_code = 0;
    if (WaitForSingleObject(slot->process, INFINITE) == WAIT_FAILED ||
        !GetExitCodeProcess(slot->process, &exit_code)) {
        result = aic_rt_proc_map_win_error(GetLastError());
    }
    status = (int64_t)exit_code;
#else
    siginfo_t info;
    int err = aic_rt_proc_wait_exit(slot->pid, 0, &info);
    if (err != 0) {
        result = aic_rt_proc_map_errno(err);
    } else if (info.si_code == CLD_EXITED) {
        status = (int64_t)(info.si_status & 0xff);
    } else {
        status = 128 + (int64_t)info.si_status;
    }
#endif
    if (result == 0) {
        /* The handle can be closed already: the owner went away during the wait. */
        (void)aic_rt_slot_end(slot);
        if (atomic_exchange(&slot->waited, 1) != 0) {
            /* Another thread waited for the process too and was first. */
            result = 5;
        } else if (out_status != NULL) {
            *out_status = status;
        }
    }
    aic_rt_proc_leave(slot);
    return result;
}

/* A process that ended keeps its slot, so `wait` can still give the status. The slot goes
 * with `wait`, `kill` or the owner of the handle. */
int64_t aic_rt_proc_is_running(int64_t handle, int64_t* out_running) {
    AIC_RT_SANDBOX_BLOCK_PROC("is_running", 2);
    if (out_running != NULL) {
        *out_running = 0;
    }
    AicProcSlot* slot = aic_rt_proc_enter(handle);
    if (slot == NULL) {
        return 5;
    }
    int64_t result = 0;
    int running = 0;
#ifdef _WIN32
    DWORD wait_rc = WaitForSingleObject(slot->process, 0);
    if (wait_rc == WAIT_TIMEOUT) {
        running = 1;
    } else if (wait_rc != WAIT_OBJECT_0) {
        result = aic_rt_proc_map_win_error(GetLastError());
    }
#else
    siginfo_t info;
    int err = aic_rt_proc_wait_exit(slot->pid, WNOHANG, &info);
    if (err == 0) {
        running = info.si_pid == 0;
    } else if (err == ECHILD || err == ESRCH) {
        /* The status is lost: C code of the program took it. Another process can get the
         * number, so `kill` must not use it. */
        (void)aic_rt_slot_end(slot);
    } else {
        result = aic_rt_proc_map_errno(err);
    }
#endif
    aic_rt_proc_leave(slot);
    if (result == 0 && running && out_running != NULL) {
        *out_running = 1;
    }
    return result;
}

int64_t aic_rt_proc_current_pid(int64_t* out_pid) {
    AIC_RT_SANDBOX_BLOCK_PROC("current_pid", 2);
    if (out_pid != NULL) {
        *out_pid = 0;
    }
#ifdef _WIN32
    if (out_pid != NULL) {
        *out_pid = (int64_t)GetCurrentProcessId();
    }
#else
    if (out_pid != NULL) {
        *out_pid = (int64_t)getpid();
    }
#endif
    return 0;
}

int64_t aic_rt_proc_kill(int64_t handle) {
    AIC_RT_SANDBOX_BLOCK_PROC("kill", 2);
    AicProcSlot* slot = aic_rt_proc_enter(handle);
    if (slot == NULL) {
        return 5;
    }
    int64_t result = 0;
#ifdef _WIN32
    if (!TerminateProcess(slot->process, 143)) {
        DWORD err = GetLastError();
        if (err != ERROR_ACCESS_DENIED) {
            result = aic_rt_proc_map_win_error(err);
        }
    }
    if (result == 0 && WaitForSingleObject(slot->process, INFINITE) == WAIT_FAILED) {
        result = aic_rt_proc_map_win_error(GetLastError());
    }
#else
    if (kill(slot->pid, SIGTERM) != 0) {
        result = aic_rt_proc_map_errno(errno);
    } else {
        siginfo_t info;
        (void)aic_rt_proc_wait_exit(slot->pid, 0, &info);
    }
#endif
    if (result == 0) {
        (void)aic_rt_slot_end(slot);
    }
    aic_rt_proc_leave(slot);
    return result;
}

int64_t aic_rt_proc_run(
    const char* command_ptr,
    int64_t command_len,
    int64_t command_cap,
    int64_t* out_status,
    char** out_stdout_ptr,
    int64_t* out_stdout_len,
    char** out_stderr_ptr,
    int64_t* out_stderr_len
) {
    (void)command_cap;
    AIC_RT_CLEAR_OUT(out_stdout_ptr);
    AIC_RT_CLEAR_OUT(out_stderr_ptr);
    AIC_RT_SANDBOX_BLOCK_PROC("run", 2);
    char* command = aic_rt_fs_copy_name(command_ptr, command_len);
    if (command == NULL || command[0] == '\0') {
        free(command);
        return 3;
    }
    int64_t result = aic_rt_proc_run_shell(
        command,
        out_status,
        out_stdout_ptr,
        out_stdout_len,
        out_stderr_ptr,
        out_stderr_len
    );
    free(command);
    return result;
}

int64_t aic_rt_proc_pipe(
    const char* left_ptr,
    int64_t left_len,
    int64_t left_cap,
    const char* right_ptr,
    int64_t right_len,
    int64_t right_cap,
    int64_t* out_status,
    char** out_stdout_ptr,
    int64_t* out_stdout_len,
    char** out_stderr_ptr,
    int64_t* out_stderr_len
) {
    (void)left_cap;
    (void)right_cap;
    AIC_RT_CLEAR_OUT(out_stdout_ptr);
    AIC_RT_CLEAR_OUT(out_stderr_ptr);
    AIC_RT_SANDBOX_BLOCK_PROC("pipe", 2);
#ifndef _WIN32
    AicString commands[2] = {{left_ptr, left_len, left_len}, {right_ptr, right_len, right_len}};
    return aic_rt_proc_run_shells(
        commands, 2, NULL, out_status, out_stdout_ptr, out_stdout_len, out_stderr_ptr, out_stderr_len
    );
#else
    char* left = aic_rt_fs_copy_name(left_ptr, left_len);
    char* right = aic_rt_fs_copy_name(right_ptr, right_len);
    if (left == NULL || right == NULL || left[0] == '\0' || right[0] == '\0') {
        free(left);
        free(right);
        return 3;
    }
    size_t command_n = strlen(left) + strlen(right) + 8;
    char* command = (char*)malloc(command_n);
    snprintf(command, command_n, "%s | %s", left, right);
    free(left);
    free(right);
    int64_t result = aic_rt_proc_run_shell(
        command,
        out_status,
        out_stdout_ptr,
        out_stdout_len,
        out_stderr_ptr,
        out_stderr_len
    );
    free(command);
    return result;
#endif
}

int64_t aic_rt_proc_run_with(
    const char* command_ptr,
    int64_t command_len,
    int64_t command_cap,
    const char* stdin_ptr,
    int64_t stdin_len,
    int64_t stdin_cap,
    const char* cwd_ptr,
    int64_t cwd_len,
    int64_t cwd_cap,
    const char* env_ptr,
    int64_t env_len,
    int64_t env_cap,
    int64_t timeout_ms,
    int64_t* out_status,
    char** out_stdout_ptr,
    int64_t* out_stdout_len,
    char** out_stderr_ptr,
    int64_t* out_stderr_len
) {
    (void)command_cap;
    (void)stdin_cap;
    (void)cwd_cap;
    (void)env_cap;
    AIC_RT_CLEAR_OUT(out_stdout_ptr);
    AIC_RT_CLEAR_OUT(out_stderr_ptr);
    AIC_RT_SANDBOX_BLOCK_PROC("run_with", 2);
    char* command = aic_rt_fs_copy_name(command_ptr, command_len);
    char* stdin_text = aic_rt_fs_copy_slice(stdin_ptr, stdin_len);
    char* cwd = aic_rt_fs_copy_name(cwd_ptr, cwd_len);
    if (command == NULL || stdin_text == NULL || cwd == NULL || command[0] == '\0' || env_len < 0) {
        free(command);
        free(stdin_text);
        free(cwd);
        return 3;
    }

    const AicString* env_items = NULL;
    if (env_len > 0) {
        if (env_ptr == NULL) {
            free(command);
            free(stdin_text);
            free(cwd);
            return 3;
        }
        env_items = (const AicString*)(const void*)env_ptr;
    }

    int64_t result = aic_rt_proc_run_shell_with_options(
        command,
        stdin_text,
        (size_t)stdin_len,
        cwd,
        env_items,
        env_len,
        timeout_ms,
        out_status,
        out_stdout_ptr,
        out_stdout_len,
        out_stderr_ptr,
        out_stderr_len
    );
    free(command);
    free(stdin_text);
    free(cwd);
    return result;
}

int64_t aic_rt_proc_run_timeout(
    const char* command_ptr,
    int64_t command_len,
    int64_t command_cap,
    int64_t timeout_ms,
    int64_t* out_status,
    char** out_stdout_ptr,
    int64_t* out_stdout_len,
    char** out_stderr_ptr,
    int64_t* out_stderr_len
) {
    (void)command_cap;
    AIC_RT_CLEAR_OUT(out_stdout_ptr);
    AIC_RT_CLEAR_OUT(out_stderr_ptr);
    AIC_RT_SANDBOX_BLOCK_PROC("run_timeout", 2);
    char* command = aic_rt_fs_copy_name(command_ptr, command_len);
    if (command == NULL || command[0] == '\0') {
        free(command);
        return 3;
    }
    int64_t result = aic_rt_proc_run_shell_with_options(
        command,
        "",
        0,
        "",
        NULL,
        0,
        timeout_ms,
        out_status,
        out_stdout_ptr,
        out_stdout_len,
        out_stderr_ptr,
        out_stderr_len
    );
    free(command);
    return result;
}

int64_t aic_rt_proc_pipe_chain(
    const char* stages_ptr,
    int64_t stages_len,
    int64_t stages_cap,
    int64_t* out_status,
    char** out_stdout_ptr,
    int64_t* out_stdout_len,
    char** out_stderr_ptr,
    int64_t* out_stderr_len
) {
    (void)stages_cap;
    AIC_RT_CLEAR_OUT(out_stdout_ptr);
    AIC_RT_CLEAR_OUT(out_stderr_ptr);
    AIC_RT_SANDBOX_BLOCK_PROC("pipe_chain", 2);
    if (stages_len <= 0 || stages_ptr == NULL) {
        return 3;
    }
    const AicString* stages = (const AicString*)(const void*)stages_ptr;
    size_t count = (size_t)stages_len;
#ifndef _WIN32
    return aic_rt_proc_run_shells(
        stages, count, "", out_status, out_stdout_ptr, out_stdout_len, out_stderr_ptr, out_stderr_len
    );
#else
    size_t total = 0;
    for (size_t i = 0; i < count; ++i) {
        int64_t stage_len_long = stages[i].len;
        const char* stage_ptr = stages[i].ptr;
        if (stage_len_long <= 0 || stage_ptr == NULL) {
            return 3;
        }
        size_t stage_len = (size_t)stage_len_long;
        if (total > SIZE_MAX - stage_len) {
            return 4;
        }
        total += stage_len;
        if (i + 1 < count) {
            if (total > SIZE_MAX - 3) {
                return 4;
            }
            total += 3;
        }
    }
    char* command = (char*)malloc(total + 1);
    size_t pos = 0;
    for (size_t i = 0; i < count; ++i) {
        size_t stage_len = (size_t)stages[i].len;
        memcpy(command + pos, stages[i].ptr, stage_len);
        pos += stage_len;
        if (i + 1 < count) {
            memcpy(command + pos, " | ", 3);
            pos += 3;
        }
    }
    command[pos] = '\0';
    int64_t result = aic_rt_proc_run_shell_with_options(
        command,
        "",
        0,
        "",
        NULL,
        0,
        0,
        out_status,
        out_stdout_ptr,
        out_stdout_len,
        out_stderr_ptr,
        out_stderr_len
    );
    free(command);
    return result;
#endif
}

/* Each of the `stages` is a list of words: a program and its arguments. */
int64_t aic_rt_proc_run_programs(
    const char* stages_ptr,
    int64_t stages_len,
    int64_t stages_cap,
    const char* stdin_ptr,
    int64_t stdin_len,
    int64_t stdin_cap,
    const char* cwd_ptr,
    int64_t cwd_len,
    int64_t cwd_cap,
    const char* env_ptr,
    int64_t env_len,
    int64_t env_cap,
    int64_t timeout_ms,
    int64_t* out_status,
    char** out_stdout_ptr,
    int64_t* out_stdout_len,
    char** out_stderr_ptr,
    int64_t* out_stderr_len
) {
    (void)stages_cap, (void)stdin_cap, (void)cwd_cap, (void)env_cap;
    AIC_RT_CLEAR_OUT(out_stdout_ptr);
    AIC_RT_CLEAR_OUT(out_stderr_ptr);
    AIC_RT_SANDBOX_BLOCK_PROC("run_program", 2);
#ifdef _WIN32
    /* No program with a list of arguments on Windows: `Io`. */
    (void)stages_ptr, (void)stages_len, (void)stdin_ptr, (void)stdin_len;
    (void)cwd_ptr, (void)cwd_len, (void)env_ptr, (void)env_len, (void)timeout_ms;
    (void)out_status, (void)out_stdout_len, (void)out_stderr_len;
    return 4;
#else
    char* cwd = aic_rt_fs_copy_name(cwd_ptr, cwd_len);
    AicProgramOptions options = {
        .input = stdin_len > 0 ? stdin_ptr : "",
        .input_len = (size_t)stdin_len,
        .cwd = cwd,
        .env = (const AicString*)(const void*)env_ptr,
        .env_count = env_len,
    };
    int64_t result = aic_rt_proc_run_stages(
        (const AicString*)(const void*)stages_ptr,
        (size_t)stages_len,
        &options,
        timeout_ms,
        out_status,
        out_stdout_ptr,
        out_stdout_len,
        out_stderr_ptr,
        out_stderr_len
    );
    free(cwd);
    return result;
#endif
}

#if defined(_WIN32) && !defined(AIC_RT_WINDOWS_SHARED_RUNTIME)
#error "AIC runtime Windows support requires AIC_RT_WINDOWS_SHARED_RUNTIME before part03 concurrency runtime"
#else
/* How many operations of `async_read_text_submit` and its family run at the same
 * time, unless LIYANA_RT_LIMIT_FS_ASYNC_OPS says something else. Each one has a
 * thread. */
#define AIC_RT_FS_ASYNC_OPS 128

typedef int64_t (*AicConcEntryFn)(void*);

/* The start of the slot of an object that any number of values own. Generated code
 * adds one to `owners` for each copy, and ends the object with the last one. */
typedef struct {
    AicSlotHeader header;
    _Atomic int64_t owners;
} AicOwnedSlot;

typedef struct AicConcScopeSlot AicConcScopeSlot;

/*
 * Tasks.
 *
 * Every `Task` value is an owner. A task without owners runs to its end, and then
 * nobody can ask for its result, so its thread releases it.
 *
 * Whoever sets `taken` releases the result. For a dedicated thread this also
 * joins or detaches it. For a file worker only the work on this slot must end.
 * The first waiter, the last owner of an exited task or the worker itself
 * when nobody else is left can set `taken`.
 * After that the task is `over`. The slot is free again when no owner is left, and
 * the last thread has left the slot. The thread of the task has entered it too.
 */
typedef struct AicConcTaskSlot {
    AicOwnedSlot owned_slot;
    int dropped;  /* there is no owner any more */
    int finished; /* there is a result */
    int exited;   /* the thread does not run code of the program any more */
    int taken;
    int over; /* the result and the thread are gone */
    int64_t waiting; /* threads that wait for the end of the task */
    atomic_int cancelled;
    int panic;
    int is_fs_operation; /* an "fs." name also counts towards file pressure */
    int file_worker; /* submitted through std.fs.async_*_submit */
    uint64_t worker_generation;
#ifdef AIC_RT_COUNT_MEMORY
    int32_t place;
#endif
    AicConcScopeSlot* scope;
    struct AicConcTaskSlot* previous_in_scope;
    struct AicConcTaskSlot* next_in_scope;
    int64_t result; /* a box */
    AicConcEntryFn entry_fn;
    void* entry_env;
    size_t stack_bytes; /* 0 for the size of a normal task */
    char thread_name[64];
    pthread_t thread;
    pthread_mutex_t mutex;
    pthread_cond_t cond;
} AicConcTaskSlot;

/* A scope has a list of its tasks that are not over, and each of them has entered
 * the slot of the scope. The mutex is made once and stays with the slot. */
struct AicConcScopeSlot {
    AicSlotHeader header;
    int ready;
    int closed;
    atomic_int cancelled;
    int64_t error; /* of a task without owners, for the next join of the scope */
    AicConcTaskSlot* first;
    AicConcTaskSlot* last;
    pthread_mutex_t mutex;
};

/* A condition, and how many threads wait for it. The mutex of its slot guards both. A thread
 * that changes the slot wakes somebody only when there is one. */
typedef struct {
    pthread_cond_t cond;
    int64_t waiting;
} AicConcSignal;

/* A value up to this size lies where a table or a channel keeps it. A larger one has a
 * box, so that nobody copies it while a lock is held. */
#define AIC_RT_CONC_VALUE_BYTES 64

/*
 * The messages in a channel, in a ring. They all have one type, so `size` and `ops` are
 * there once, and a place has only the bytes of the value, or the pointer to its box.
 *
 * The ring starts without places and grows when a message finds none. So a channel with
 * room for a million values needs memory only for the ones that wait in it.
 */
typedef struct {
    _Atomic int64_t len; /* changes under the lock, and `aic_rt_conc_channel_find` reads it without */
    int64_t head;
    int64_t count;      /* places */
    unsigned char* places;
    const AicRtBoxOps* ops;
    int64_t size;       /* of a value */
    int64_t place_size; /* the same, or the size of a pointer */
} AicConcMessages;

/*
 * Channels and locks.
 *
 * Any number of values can own one object: `senders` and `receivers` count the
 * `Sender` and `Receiver` values of a channel, `owners` the `Mutex` or `RwLock`
 * values of a lock. Generated code calls a `retain` function for each copy
 * and an `end` function when one goes away. The last one to go closes the object
 * and releases what is in it. `IntMutex` and `IntRwLock` have one owner, as a file
 * has, and the generic locks of `std` are made of them (see aic_rt_handle_detach).
 *
 * A thread that works with an object has entered its slot. The slot is free
 * again when the object is closed, has no owner left, and the last thread has
 * left it. Its mutex and its conditions are made once and stay with the slot.
 *
 * The order of the fields matters: what each `send` and `recv` writes comes first and
 * fits into one line of the cache, up to `places` in `messages`. When it lies in two
 * lines, a sender and a receiver on two cores take both from each other all the time,
 * and a message needs three to five times as long when many are in flight.
 */
typedef struct {
    _Alignas(AIC_RT_CACHE_LINE) AicSlotHeader header;
    pthread_mutex_t mutex;
    int ready;
    _Atomic int closed; /* like `len` in `messages` */
    AicConcMessages messages;
    int64_t cap;
    _Atomic int64_t senders;
    _Atomic int64_t receivers;
    AicConcSignal not_empty;
    struct AicConcWatch* selectors; /* read with not_empty.waiting under mutex */
    AicConcSignal not_full;
} AicConcChannelSlot;

_Static_assert(
    offsetof(AicConcChannelSlot, messages) + offsetof(AicConcMessages, ops) <= AIC_RT_CACHE_LINE,
    "what each message changes is in one line of the cache"
);

/* A mutex or a reader-writer lock. A reader gets a second owner of the value, so
 * it does not hold the lock, and only a writer sets `locked`. `has_panic` is the
 * mark of a value that a panic can have left half changed: the panic ended the
 * guard. A guard from a `drop` method that runs because of the panic
 * (`is_from_cleanup`) sets no mark. */
typedef struct {
    _Alignas(AIC_RT_CACHE_LINE) AicOwnedSlot owned_slot;
    int ready;
    int closed;
    int counted;
    int locked;
    int has_panic;
    int is_from_cleanup;
    int64_t value;
    pthread_mutex_t mutex;
    AicConcSignal unlocked;
} AicConcLockSlot;

/* A value of a program that a table owns. It lies in `bytes`, so that storing it
 * allocates nothing, or in `box` when it is too large for that. `ops` is NULL
 * for a value without counted blocks and handles, and for `()`, whose size is
 * 0. */
typedef struct {
    const AicRtBoxOps* ops;
    void* box;
    int64_t size;
    _Alignas(16) unsigned char bytes[AIC_RT_CONC_VALUE_BYTES];
} AicConcValue;

/* What a mutex or a reader-writer lock protects. */
typedef struct {
    AicSlotHeader header;
    AicConcValue value;
} AicConcPayloadSlot;

typedef struct {
    AicSlotHeader header;
    int64_t ref_count;
    AicConcValue value;
} AicConcArcSlot;

typedef struct {
    AicOwnedSlot owned_slot;
    _Atomic int64_t value;
} AicConcAtomicIntSlot;

typedef struct {
    AicOwnedSlot owned_slot;
    atomic_int value;
} AicConcAtomicBoolSlot;

typedef struct {
    AicOwnedSlot owned_slot;
    int64_t value_size;
    AicConcEntryFn init_fn;
    void* init_env;
} AicConcThreadLocalSlot;

/* The value of one thread-local in one thread. `handle` is 0 without a value.
 * `block` is a box that owns the value, NULL for `()`. */
typedef struct {
    int64_t handle;
    void* block;
} AicConcThreadLocalValue;

/* The values of one thread, at the index of the slot of their thread-local. When a
 * thread-local ends, only the threads themselves can release their values, because
 * most counts belong to one thread. A thread does that when a new thread-local
 * needs the place, and at its end. */
typedef struct {
    int64_t len;
    AicConcThreadLocalValue* values;
} AicConcThreadLocals;

/* The threads that use a task, a scope, a channel, a lock or an atomic enter its
 * slot. The slot of a payload or an `Arc` is locked for each use. */
static AicSlotTable aic_rt_conc_tasks = AIC_RT_ID_TABLE_INIT(AicConcTaskSlot);
static AicSlotTable aic_rt_conc_channels = AIC_RT_ID_TABLE_INIT(AicConcChannelSlot);
static AicSlotTable aic_rt_conc_mutexes = AIC_RT_SLOT_TABLE_INIT(AicConcLockSlot);
static AicSlotTable aic_rt_conc_rwlocks = AIC_RT_SLOT_TABLE_INIT(AicConcLockSlot);
static AicSlotTable aic_rt_conc_scopes = AIC_RT_ID_TABLE_INIT(AicConcScopeSlot);
static AicSlotTable aic_rt_conc_payloads = AIC_RT_ID_TABLE_INIT(AicConcPayloadSlot);
static _Thread_local AicSlotSpares aic_rt_conc_payload_spares;
static AicSlotTable aic_rt_conc_arcs = AIC_RT_ID_TABLE_INIT(AicConcArcSlot);
static AicSlotTable aic_rt_conc_atomic_ints = AIC_RT_SLOT_TABLE_INIT(AicConcAtomicIntSlot);
static AicSlotTable aic_rt_conc_atomic_bools = AIC_RT_SLOT_TABLE_INIT(AicConcAtomicBoolSlot);
static AicSlotTable aic_rt_conc_tls = AIC_RT_SLOT_TABLE_INIT(AicConcThreadLocalSlot);
static pthread_key_t aic_rt_conc_tl_key; /* the AicConcThreadLocals of a thread */
static int aic_rt_conc_tl_key_error = 0;
static pthread_once_t aic_rt_conc_tl_once = PTHREAD_ONCE_INIT;
static int64_t aic_rt_conc_task_limit = AIC_RT_SLOT_MAX;
static _Atomic int64_t aic_rt_conc_task_count = 0; /* tasks that are not over */
static _Atomic int64_t aic_rt_conc_thread_count = 0;
static _Atomic int64_t aic_rt_fs_async_count = 0;
static int64_t aic_rt_conc_channel_limit = AIC_RT_SLOT_MAX;
static int64_t aic_rt_conc_mutex_limit = AIC_RT_SLOT_MAX;
static int64_t aic_rt_conc_arc_limit = AIC_RT_SLOT_MAX;
static int64_t aic_rt_fs_async_op_limit = AIC_RT_FS_ASYNC_OPS;
static atomic_int aic_rt_fs_async_shutdown_requested = 0;
static pthread_once_t aic_rt_conc_limits_once = PTHREAD_ONCE_INIT;

static void aic_rt_conc_limits_init(void) {
    aic_rt_conc_task_limit = aic_rt_env_parse_bounded_long(
        "LIYANA_RT_LIMIT_CONC_TASKS",
        AIC_RT_SLOT_MAX,
        1,
        AIC_RT_SLOT_MAX
    );
    aic_rt_conc_channel_limit = aic_rt_env_parse_bounded_long(
        "LIYANA_RT_LIMIT_CONC_CHANNELS",
        AIC_RT_SLOT_MAX,
        1,
        AIC_RT_SLOT_MAX
    );
    aic_rt_conc_mutex_limit = aic_rt_env_parse_bounded_long(
        "LIYANA_RT_LIMIT_CONC_MUTEXES",
        AIC_RT_SLOT_MAX,
        1,
        AIC_RT_SLOT_MAX
    );
    aic_rt_conc_arc_limit = aic_rt_env_parse_bounded_long(
        "LIYANA_RT_LIMIT_CONC_ARCS",
        AIC_RT_SLOT_MAX,
        1,
        AIC_RT_SLOT_MAX
    );
    aic_rt_fs_async_op_limit = aic_rt_env_parse_bounded_long(
        "LIYANA_RT_LIMIT_FS_ASYNC_OPS",
        aic_rt_conc_task_limit < AIC_RT_FS_ASYNC_OPS ? aic_rt_conc_task_limit : AIC_RT_FS_ASYNC_OPS,
        1,
        aic_rt_conc_task_limit
    );
}

static void aic_rt_conc_limits_ensure(void) {
    (void)pthread_once(&aic_rt_conc_limits_once, aic_rt_conc_limits_init);
}

/* A copy of a value that owns the object. */
static void aic_rt_owner_added(AicSlotTable* table, int64_t handle) {
    AicOwnedSlot* slot = (AicOwnedSlot*)aic_rt_slot_get(table, handle);
    if (slot != NULL) {
        aic_rt_count(AIC_RT_OP_RETAIN_OWNER, 1);
        (void)atomic_fetch_add_explicit(&slot->owners, 1, memory_order_relaxed);
    }
}

/* An owner goes away. Returns 1 for the last one, which has to end the object. */
static int aic_rt_owner_is_last(AicSlotTable* table, int64_t handle) {
    AicOwnedSlot* slot = (AicOwnedSlot*)aic_rt_slot_get(table, handle);
    return slot != NULL && atomic_fetch_sub(&slot->owners, 1) == 1;
}

static void aic_rt_conc_task_leave(AicConcTaskSlot** slot) {
    if (*slot != NULL && aic_rt_slot_leave(*slot)) {
        pthread_cond_destroy(&(*slot)->cond);
        pthread_mutex_destroy(&(*slot)->mutex);
        aic_rt_slot_put(&aic_rt_conc_tasks, *slot);
    }
    *slot = NULL;
}

/* Declares `slot` as the entered task of `handle` until the end of the scope, or
 * NULL when that task is over and has no owner. */
#define AIC_RT_USE_TASK(slot, handle) \
    AicConcTaskSlot* slot AIC_RT_ON_EXIT(aic_rt_conc_task_leave) = \
        (AicConcTaskSlot*)aic_rt_slot_enter(&aic_rt_conc_tasks, aic_rt_handle_of_id(handle))

static void aic_rt_conc_scope_leave(AicConcScopeSlot** slot) {
    if (*slot != NULL && aic_rt_slot_leave(*slot)) {
        aic_rt_slot_put(&aic_rt_conc_scopes, *slot);
    }
    *slot = NULL;
}

/* The same for a scope that is open. */
#define AIC_RT_USE_SCOPE(slot, handle) \
    AicConcScopeSlot* slot AIC_RT_ON_EXIT(aic_rt_conc_scope_leave) = \
        (AicConcScopeSlot*)aic_rt_slot_enter(&aic_rt_conc_scopes, aic_rt_handle_of_id(handle))

static int64_t aic_rt_conc_map_errno(int err) {
    switch (err) {
#ifdef ETIMEDOUT
        case ETIMEDOUT:
            return 2;  // Timeout
#endif
#ifdef ECANCELED
        case ECANCELED:
            return 3;  // Cancelled
#endif
        case EINVAL:
            return 4;  // InvalidInput
        default:
            return 7;  // Io
    }
}

static int aic_rt_conc_make_deadline(int64_t timeout_ms, struct timespec* out_deadline) {
    if (timeout_ms < 0 || out_deadline == NULL) {
        return EINVAL;
    }
    if (clock_gettime(CLOCK_REALTIME, out_deadline) != 0) {
        return errno;
    }
    out_deadline->tv_sec += (time_t)(timeout_ms / 1000);
    out_deadline->tv_nsec += (int64_t)((timeout_ms % 1000) * 1000000L);
    if (out_deadline->tv_nsec >= 1000000000L) {
        out_deadline->tv_sec += out_deadline->tv_nsec / 1000000000L;
        out_deadline->tv_nsec = out_deadline->tv_nsec % 1000000000L;
    }
    return 0;
}

/* What an operation returns when no open object has `handle`: 6 (`Closed`) for an
 * object that is gone, and 1 (`NotFound`) for a number that none ever had. */
static int64_t aic_rt_conc_gone_status(AicSlotTable* table, int64_t handle) {
    return aic_rt_slot_was_used(table, handle) ? 6 : 1;
}

/* Both need the mutex of the slot. */
static void aic_rt_conc_wake_one(AicConcSignal* signal) {
    if (signal->waiting > 0) {
        pthread_cond_signal(&signal->cond);
    }
}

static void aic_rt_conc_wake_all(AicConcSignal* signal) {
    if (signal->waiting > 0) {
        pthread_cond_broadcast(&signal->cond);
    }
}

static int aic_rt_conc_channel_prepare(AicConcChannelSlot* slot) {
    if (slot->ready) {
        return 1;
    }
    if (pthread_mutex_init(&slot->mutex, NULL) != 0) {
        return 0;
    }
    if (pthread_cond_init(&slot->not_empty.cond, NULL) != 0) {
        pthread_mutex_destroy(&slot->mutex);
        return 0;
    }
    if (pthread_cond_init(&slot->not_full.cond, NULL) != 0) {
        pthread_cond_destroy(&slot->not_empty.cond);
        pthread_mutex_destroy(&slot->mutex);
        return 0;
    }
    slot->ready = 1;
    return 1;
}

/* Enters the slot of a channel and locks it. Every call that does not return
 * NULL needs one `aic_rt_conc_channel_leave`. */
static AicConcChannelSlot* aic_rt_conc_channel_find(int64_t id, int64_t* out_status) {
    int64_t handle = aic_rt_handle_of_id(id);
    AicConcChannelSlot* slot =
        (AicConcChannelSlot*)aic_rt_slot_enter(&aic_rt_conc_channels, handle);
    if (slot == NULL) {
        *out_status = aic_rt_conc_gone_status(&aic_rt_conc_channels, handle);
    }
    return slot;
}

static AicConcChannelSlot* aic_rt_conc_channel_enter(int64_t id, int64_t* out_status) {
    AicConcChannelSlot* slot = aic_rt_conc_channel_find(id, out_status);
    if (slot != NULL) {
        (void)pthread_mutex_lock(&slot->mutex);
    }
    return slot;
}

static int64_t aic_rt_conc_messages_len(const AicConcMessages* messages) {
    return atomic_load_explicit(&messages->len, memory_order_relaxed);
}

static int aic_rt_conc_channel_is_closed(const AicConcChannelSlot* slot) {
    return atomic_load_explicit(&slot->closed, memory_order_relaxed);
}

/* The caller has locked the slot, or no other thread can reach it. */
static AicConcMessages aic_rt_conc_channel_empty(AicConcChannelSlot* slot) {
    AicConcMessages messages = slot->messages;
    memset(&slot->messages, 0, sizeof(slot->messages));
    return messages;
}

/* Makes room for more messages in a ring whose places are all in use. */
static AIC_RT_NOINLINE void aic_rt_conc_messages_grow(AicConcMessages* messages, int64_t cap) {
    int64_t count = messages->count > 0 ? messages->count * 2 : 4;
    count = count < cap ? count : cap;
    if (messages->place_size > 0) {
        size_t before_head = (size_t)(messages->head * messages->place_size);
        size_t from_head = (size_t)(messages->count * messages->place_size) - before_head;
        unsigned char* places =
            (unsigned char*)malloc((size_t)count * (size_t)messages->place_size);
        if (messages->count > 0) {
            memcpy(places, messages->places + before_head, from_head);
            memcpy(places + from_head, messages->places, before_head);
        }
        free(messages->places);
        messages->places = places;
    }
    messages->head = 0;
    messages->count = count;
}

/* The place of message `index`, counted from the next one that goes out. */
static void* aic_rt_conc_message_place(const AicConcMessages* messages, int64_t index) {
    int64_t place = messages->head + index;
    if (place >= messages->count) {
        place -= messages->count;
    }
    return messages->places + place * messages->place_size;
}

/* Takes the next message out of the ring. Its value goes to `out`, or the pointer to its
 * box, which has `place_size` bytes too. */
static void aic_rt_conc_message_take(AicConcMessages* messages, void* out) {
    if (messages->place_size > 0) {
        void* place = aic_rt_conc_message_place(messages, 0);
        aic_rt_copy_value(out, place, (size_t)messages->place_size);
    }
    messages->head = messages->head + 1 == messages->count ? 0 : messages->head + 1;
    int64_t len = aic_rt_conc_messages_len(messages);
    atomic_store_explicit(&messages->len, len - 1, memory_order_relaxed);
}

static void aic_rt_conc_message_places_free(unsigned char** places) {
    free(*places);
}

/* Ends a value that did not get through a channel. This can run a `drop` method: no lock
 * may be held. */
static void aic_rt_conc_message_release(void* value, void* box, const AicRtBoxOps* ops) {
    if (box != NULL) {
        aic_rt_box_release(box);
    } else if (ops != NULL && ops->release != NULL) {
        ops->release(value);
    }
}

/* A panic in a `drop` method ends this. The caller runs it again on its way out. */
static void aic_rt_conc_messages_left_drop(AicConcMessages* left) {
    while (aic_rt_conc_messages_len(left) > 0) {
        union {
            void* box;
            _Alignas(16) unsigned char bytes[AIC_RT_CONC_VALUE_BYTES];
        } message;
        aic_rt_conc_message_take(left, &message);
        aic_rt_conc_message_release(
            &message,
            left->size > AIC_RT_CONC_VALUE_BYTES ? message.box : NULL,
            left->ops
        );
    }
}

/* This can run `drop` methods, which can use channels, so the caller holds no
 * lock and has left the slot. */
static void aic_rt_conc_messages_drop(AicConcMessages messages) {
    unsigned char* places AIC_RT_ON_EXIT(aic_rt_conc_message_places_free) = messages.places;
    AicConcMessages left AIC_RT_ON_EXIT(aic_rt_conc_messages_left_drop) = messages;
    aic_rt_conc_messages_left_drop(&left);
}

/* Leaves the slot, which this thread has not locked. The last one in a channel that has
 * ended releases what is left in it. */
static void aic_rt_conc_channel_leave_unlocked(AicConcChannelSlot* slot) {
    if (aic_rt_slot_leave(slot)) {
        AicConcMessages messages = aic_rt_conc_channel_empty(slot);
        aic_rt_slot_put(&aic_rt_conc_channels, slot);
        aic_rt_conc_messages_drop(messages);
    }
}

/* Unlocks and leaves the slot, and ends the channel once it is closed and nobody
 * can use it, because no value owns it. The last sender can end it when the last
 * receiver has counted down and has not entered the slot yet, so there can be
 * messages left. */
static void aic_rt_conc_channel_leave(AicConcChannelSlot* slot) {
    int is_over = aic_rt_conc_channel_is_closed(slot) && atomic_load(&slot->senders) == 0 &&
        atomic_load(&slot->receivers) == 0;
    pthread_mutex_unlock(&slot->mutex);
    if (is_over) {
        (void)aic_rt_slot_end(slot);
    }
    aic_rt_conc_channel_leave_unlocked(slot);
}

/* The time limit of an operation. The clock is read before the first wait, because most
 * operations do not wait. */
typedef struct {
    int64_t timeout_ms;
    int has_deadline;
    struct timespec deadline;
} AicConcLimit;

/* Waits for `signal`, which `mutex` guards. Returns 0 or the status of the operation that
 * has to stop. The caller looks at the slot once more before it stops: when the time ends
 * together with a signal, nobody else gets that signal. */
static int64_t aic_rt_conc_wait(
    AicConcSignal* signal,
    pthread_mutex_t* mutex,
    AicConcLimit* limit
) {
    if (!limit->has_deadline) {
        int error = aic_rt_conc_make_deadline(limit->timeout_ms, &limit->deadline);
        if (error != 0) {
            return aic_rt_conc_map_errno(error);
        }
        limit->has_deadline = 1;
    }
    signal->waiting += 1;
    int rc = pthread_cond_timedwait(&signal->cond, mutex, &limit->deadline);
    signal->waiting -= 1;
#ifdef ETIMEDOUT
    if (rc == ETIMEDOUT) {
        return 2;
    }
#endif
    return rc == 0 ? 0 : aic_rt_conc_map_errno(rc);
}

static void aic_rt_conc_atomic_int_leave(AicConcAtomicIntSlot** slot) {
    if (*slot != NULL && aic_rt_slot_leave(*slot)) {
        aic_rt_slot_put(&aic_rt_conc_atomic_ints, *slot);
    }
}

static void aic_rt_conc_atomic_bool_leave(AicConcAtomicBoolSlot** slot) {
    if (*slot != NULL && aic_rt_slot_leave(*slot)) {
        aic_rt_slot_put(&aic_rt_conc_atomic_bools, *slot);
    }
}

#define AIC_RT_USE_ATOMIC_INT(slot, handle) \
    AicConcAtomicIntSlot* slot AIC_RT_ON_EXIT(aic_rt_conc_atomic_int_leave) = \
        (AicConcAtomicIntSlot*)aic_rt_slot_enter(&aic_rt_conc_atomic_ints, handle)
#define AIC_RT_USE_ATOMIC_BOOL(slot, handle) \
    AicConcAtomicBoolSlot* slot AIC_RT_ON_EXIT(aic_rt_conc_atomic_bool_leave) = \
        (AicConcAtomicBoolSlot*)aic_rt_slot_enter(&aic_rt_conc_atomic_bools, handle)

static void aic_rt_conc_tl_leave(AicConcThreadLocalSlot** slot) {
    if (*slot != NULL && aic_rt_slot_leave(*slot)) {
        void* init_env = (*slot)->init_env;
        (*slot)->init_env = NULL;
        aic_rt_slot_put(&aic_rt_conc_tls, *slot);
        /* This can run a `drop` method. */
        aic_rt_box_release(init_env);
    }
    *slot = NULL;
}

#define AIC_RT_USE_TL(slot, handle) \
    AicConcThreadLocalSlot* slot AIC_RT_ON_EXIT(aic_rt_conc_tl_leave) = \
        (AicConcThreadLocalSlot*)aic_rt_slot_enter(&aic_rt_conc_tls, handle)

/* Every thread that runs Liyana code calls this at its end. */
static void aic_rt_conc_slots_thread_ends(void) {
    aic_rt_slots_thread_ends();
    aic_rt_slot_give_back(&aic_rt_conc_payloads, &aic_rt_conc_payload_spares);
}

/* Releases the values of the thread that ends. A `drop` method can use a
 * thread-local again, so this takes a few rounds, as many as POSIX gives to the
 * destructors of a thread. A panic in a `drop` method ends only that method: the
 * thread has nothing left that could go on with it. */
static void aic_rt_conc_tl_thread_ends(void* raw) {
    AicConcThreadLocals* locals = (AicConcThreadLocals*)raw;
    if (locals == NULL || pthread_setspecific(aic_rt_conc_tl_key, locals) != 0) {
        return;
    }
    int found = 1;
    for (int round = 0; found && round < 4; ++round) {
        found = 0;
        for (int64_t i = 0; i < locals->len; ++i) {
            AicConcThreadLocalValue value = locals->values[i];
            if (value.handle != 0) {
                locals->values[i] = (AicConcThreadLocalValue){0, NULL};
                found = 1;
                (void)aic_rt_catch(aic_rt_box_release, value.block);
            }
        }
    }
    (void)pthread_setspecific(aic_rt_conc_tl_key, NULL);
    free(locals->values);
    free(locals);
    aic_rt_conc_slots_thread_ends();
}

static void aic_rt_conc_tl_key_init(void) {
    /* The key only helps threads that are not tasks. The thread of a task releases
     * its values before anybody learns that the task is over. */
    aic_rt_conc_tl_key_error =
        pthread_key_create(&aic_rt_conc_tl_key, aic_rt_conc_tl_thread_ends);
}

static AicConcThreadLocals* aic_rt_conc_tl_values(void) {
    (void)pthread_once(&aic_rt_conc_tl_once, aic_rt_conc_tl_key_init);
    return aic_rt_conc_tl_key_error != 0
        ? NULL
        : (AicConcThreadLocals*)pthread_getspecific(aic_rt_conc_tl_key);
}

/* Releases what the runtime keeps for this thread. */
static void aic_rt_conc_thread_values_end(void) {
    aic_rt_conc_tl_thread_ends(aic_rt_conc_tl_values());
    aic_rt_conc_slots_thread_ends();
}

static int64_t aic_rt_conc_tl_index(int64_t handle) {
    return (int64_t)((uint64_t)handle & UINT32_MAX) - 1;
}

/* The value of this thread, or NULL. It stays there until the thread sets another
 * one or uses a new thread-local. */
static AicConcThreadLocalValue* aic_rt_conc_tl_find(int64_t handle) {
    AicConcThreadLocals* locals = aic_rt_conc_tl_values();
    int64_t index = aic_rt_conc_tl_index(handle);
    if (locals == NULL || index < 0 || index >= locals->len ||
        locals->values[index].handle != handle) {
        return NULL;
    }
    return &locals->values[index];
}

/* Takes over `block` as the value of this thread. */
static int64_t aic_rt_conc_tl_put(int64_t handle, void* block) {
    AicConcThreadLocals* locals = aic_rt_conc_tl_values();
    if (locals == NULL) {
        locals = (AicConcThreadLocals*)calloc(1, sizeof(AicConcThreadLocals));
        int error = pthread_setspecific(aic_rt_conc_tl_key, locals);
        if (error != 0) {
            free(locals);
            aic_rt_box_release(block);
            return aic_rt_conc_map_errno(error);
        }
    }
    int64_t index = aic_rt_conc_tl_index(handle);
    if (index >= locals->len) {
        int64_t len = locals->len * 2 > index + 4 ? locals->len * 2 : index + 4;
        size_t added = (size_t)(len - locals->len) * sizeof(AicConcThreadLocalValue);
        locals->values = (AicConcThreadLocalValue*)
            realloc(locals->values, (size_t)len * sizeof(AicConcThreadLocalValue));
        memset(locals->values + locals->len, 0, added);
        locals->len = len;
    }
    /* A fork can share the entries of a map. Give their blocks shared counts
     * before a reader can send the fork to another thread. */
    const AicRtBoxOps* ops = block == NULL ? NULL : aic_rt_block_of(block)->meta.ops;
    if (ops != NULL && (ops->parts & AIC_RT_PART_MAP) != 0) {
        aic_rt_box_contents_hand_over(block, AIC_RT_SHARE);
    }
    void* before = locals->values[index].block;
    locals->values[index] = (AicConcThreadLocalValue){handle, block};
    /* This can run a `drop` method that uses thread-locals, so it comes last. */
    aic_rt_box_release(before);
    return 0;
}

static void* aic_rt_conc_value_ptr(AicConcValue* value) {
    return value->box != NULL ? value->box : value->bytes;
}

/* Runs no code of the program, so a slot lock may be held. */
static void aic_rt_conc_value_alloc(AicConcValue* out, int64_t size, const AicRtBoxOps* ops) {
    out->ops = ops;
    out->box = size > AIC_RT_CONC_VALUE_BYTES ? aic_rt_box_alloc(size, ops) : NULL;
    out->size = size;
}

/* This can run a `drop` method: no lock may be held. */
static void aic_rt_conc_value_release(AicConcValue* value) {
    if (value->box != NULL) {
        aic_rt_box_release(value->box);
    } else if (value->ops != NULL && value->ops->release != NULL) {
        value->ops->release(value->bytes);
    }
    value->ops = NULL;
    value->box = NULL;
    value->size = 0;
}

/* Takes over the value at `src`, and hands its blocks over. */
static void aic_rt_conc_value_take(
    AicConcValue* out,
    void* src,
    int64_t size,
    const AicRtBoxOps* ops,
    int64_t mode
) {
    aic_rt_conc_value_alloc(out, size, ops);
    if (size > 0) {
        void* value = aic_rt_conc_value_ptr(out);
        aic_rt_copy_value(value, src, (size_t)size);
        aic_rt_contents_hand_over(value, ops, mode);
    }
}

/* The caller holds the lock or owns the thread-local slot. Retain the value
 * before forking the maps inside it, including those in boxes and vectors. */
static void aic_rt_conc_snapshot(void* out, void* src, int64_t size, const AicRtBoxOps* ops) {
    if (ops != NULL && ops->share != NULL) {
        ops->share(out, src);
        if ((ops->parts & AIC_RT_PART_MAP) != 0) {
            aic_rt_contents_hand_over(out, ops, AIC_RT_FORK);
        }
    } else if (size > 0) {
        aic_rt_copy_value(out, src, (size_t)size);
    }
}

static void aic_rt_conc_value_share(AicConcValue* value, void* out) {
    aic_rt_conc_snapshot(out, aic_rt_conc_value_ptr(value), value->size, value->ops);
}

/* Moves the value to `out`, which has room for `size` bytes. */
static int64_t aic_rt_conc_value_move(AicConcValue* value, void* out, int64_t size) {
    if (value->size != size) {
        aic_rt_conc_value_release(value);
        return 4;
    }
    if (size > 0) {
        aic_rt_copy_value(out, aic_rt_conc_value_ptr(value), (size_t)size);
        aic_rt_contents_arrive(out, value->ops);
    }
    if (value->box != NULL) {
        aic_rt_heap_free(value->box);
    }
    return 0;
}

/* Puts `value` into a slot of the table, or releases it when that is full. */
static int64_t aic_rt_conc_payload_put(AicConcValue* value, int64_t* out_payload_id) {
    AicConcPayloadSlot* slot =
        (AicConcPayloadSlot*)
            aic_rt_slot_take_spare(&aic_rt_conc_payloads, &aic_rt_conc_payload_spares);
    if (slot == NULL) {
        aic_rt_conc_value_release(value);
        return 7;
    }
    slot->value = *value;
    int64_t payload_id = aic_rt_id_of_handle(aic_rt_slot_open(slot));
    if (out_payload_id != NULL) {
        *out_payload_id = payload_id;
    }
    return 0;
}

/* Takes over the value at `value`, whatever the result is. */
static int64_t aic_rt_conc_payload_store_as(
    void* value,
    int64_t size,
    const AicRtBoxOps* ops,
    int64_t mode,
    int64_t* out_payload_id
) {
    if (out_payload_id != NULL) {
        *out_payload_id = 0;
    }
    if (size < 0 || (size > 0 && value == NULL)) {
        return 4;
    }
    AicConcValue stored;
    aic_rt_conc_value_take(&stored, value, size, ops, mode);
    return aic_rt_conc_payload_put(&stored, out_payload_id);
}

int64_t aic_rt_conc_payload_store_value(
    void* value,
    int64_t size,
    const AicRtBoxOps* ops,
    int64_t* out_payload_id
) {
    return aic_rt_conc_payload_store_as(value, size, ops, AIC_RT_SEND, out_payload_id);
}

/* A second owner of a stored value, under an id of its own. */
static int64_t aic_rt_conc_payload_share_internal(int64_t payload_id, int64_t* out_payload_id) {
    if (out_payload_id != NULL) {
        *out_payload_id = 0;
    }
    AicConcPayloadSlot* src =
        (AicConcPayloadSlot*)
            aic_rt_slot_lock(&aic_rt_conc_payloads, aic_rt_handle_of_id(payload_id));
    if (src == NULL) {
        return 1;
    }
    AicConcValue copy;
    aic_rt_conc_value_alloc(&copy, src->value.size, src->value.ops);
    aic_rt_contents_hand_over(
        aic_rt_conc_value_ptr(&src->value),
        src->value.ops,
        AIC_RT_SHARE
    );
    aic_rt_conc_value_share(&src->value, aic_rt_conc_value_ptr(&copy));
    aic_rt_slot_unlock(src);
    return aic_rt_conc_payload_put(&copy, out_payload_id);
}

static void aic_rt_conc_task_set_name(
    AicConcTaskSlot* slot,
    const char* name_ptr,
    int64_t name_len
) {
    if (slot == NULL) {
        return;
    }
    slot->thread_name[0] = '\0';
    if (name_ptr == NULL || name_len <= 0) {
        return;
    }
    size_t copy_len = (size_t)name_len;
    if (copy_len >= sizeof(slot->thread_name)) {
        copy_len = sizeof(slot->thread_name) - 1;
    }
    memcpy(slot->thread_name, name_ptr, copy_len);
    slot->thread_name[copy_len] = '\0';
}

static void aic_rt_conc_set_thread_name(const char* name) {
    if (name == NULL || name[0] == '\0') {
        return;
    }
#if defined(__APPLE__)
    (void)pthread_setname_np(name);
#elif defined(__linux__)
    /* Linux refuses a name of more than 15 bytes. The cut is in front of a whole character. */
    char part[16];
    size_t len = strlen(name);
    if (len > sizeof(part) - 1) {
        len = sizeof(part) - 1;
        while (len > 0 && ((unsigned char)name[len] & 0xC0u) == 0x80u) {
            len -= 1;
        }
    }
    memcpy(part, name, len);
    part[len] = '\0';
    (void)pthread_setname_np(pthread_self(), part);
#endif
}

static int aic_rt_conc_task_is_cancelled(AicConcTaskSlot* slot) {
    return atomic_load(&slot->cancelled) ||
        (slot->scope != NULL && atomic_load(&slot->scope->cancelled));
}

static int64_t aic_rt_conc_task_error(AicConcTaskSlot* slot) {
    return atomic_load(&slot->cancelled) ? 3 : slot->panic ? 5 : 0;
}

/* The result and the thread of the task are gone. `error` is what nobody saw. */
static void aic_rt_conc_task_set_over(AicConcTaskSlot* slot, int64_t error) {
    AicConcScopeSlot* scope AIC_RT_ON_EXIT(aic_rt_conc_scope_leave) = slot->scope;
    if (scope != NULL) {
        slot->scope = NULL;
        pthread_mutex_lock(&scope->mutex);
        AicConcTaskSlot* previous = slot->previous_in_scope;
        AicConcTaskSlot* next = slot->next_in_scope;
        *(previous == NULL ? &scope->first : &previous->next_in_scope) = next;
        *(next == NULL ? &scope->last : &next->previous_in_scope) = previous;
        if (scope->error == 0) {
            scope->error = error;
        }
        pthread_mutex_unlock(&scope->mutex);
    }
    (void)atomic_fetch_sub(&aic_rt_conc_task_count, 1);
    (void)atomic_fetch_sub(&aic_rt_fs_async_count, slot->is_fs_operation);
    pthread_mutex_lock(&slot->mutex);
    slot->over = 1;
    int has_owner = !slot->dropped;
    pthread_cond_broadcast(&slot->cond);
    pthread_mutex_unlock(&slot->mutex);
    if (!has_owner) {
        (void)aic_rt_slot_end(slot);
    }
}

/* Nobody takes the result of the task. This can run a `drop` method, so the task is
 * not locked. A panic there counts as a panic of the task. */
static void aic_rt_conc_task_release_result(AicConcTaskSlot* slot) {
    if (aic_rt_catch(aic_rt_box_release, (void*)(intptr_t)slot->result)) {
        slot->panic = 1;
    }
    slot->result = 0;
}

/* `result` is a box. */
static void aic_rt_conc_task_finish(AicConcTaskSlot* slot, int64_t result, int panic) {
    void* unused = NULL;
    pthread_mutex_lock(&slot->mutex);
    if (aic_rt_conc_task_is_cancelled(slot)) {
        atomic_store(&slot->cancelled, 1);
        unused = (void*)(intptr_t)result;
    } else {
        slot->result = result;
        slot->panic = panic;
    }
    slot->finished = 1;
    pthread_cond_broadcast(&slot->cond);
    pthread_mutex_unlock(&slot->mutex);
    (void)aic_rt_catch(aic_rt_box_release, unused);
}

/*
 * Files and TLS can block on an unrelated operation indefinitely. Keep separate
 * sets of idle threads. A submission takes one immediately or starts a thread,
 * with the same limit on operations and no queue behind a slow peer or file.
 * Only idle threads are cached. Excess ones exit, as do those idle for a second.
 *
 * Each entry lives on its worker's stack. The pool mutex protects the array
 * and the handoff. A shutdown retires the idle workers and prevents operations
 * already in progress from putting their threads back.
 */
typedef struct {
    pthread_cond_t wake;
    void* next;
} AicIdleWorker;

typedef struct {
    pthread_mutex_t mutex;
    AicIdleWorker* idle[4];
    size_t count;
    uint64_t generation;
} AicWorkers;

static AicWorkers aic_rt_fs_workers = {.mutex = PTHREAD_MUTEX_INITIALIZER};

/* The caller has entered the slot for the worker. On a miss it starts a
 * thread with the same slot and generation. */
static int aic_rt_worker_reuse(AicWorkers* workers, void* slot, uint64_t* generation) {
    pthread_mutex_lock(&workers->mutex);
    *generation = workers->generation;
    int found = workers->count != 0;
    if (found) {
        AicIdleWorker* worker = workers->idle[--workers->count];
        worker->next = slot;
        pthread_cond_signal(&worker->wake);
    }
    pthread_mutex_unlock(&workers->mutex);
    return found;
}

/* Offer the thread before waking a waiter. A waiter that immediately submits
 * again can then find the thread that did its last operation. */
static int aic_rt_worker_offer(AicWorkers* workers, AicIdleWorker* worker, uint64_t generation) {
    pthread_mutex_lock(&workers->mutex);
    int keep = generation == workers->generation &&
        workers->count < sizeof(workers->idle) / sizeof(workers->idle[0]);
    if (keep) {
        worker->next = NULL;
        workers->idle[workers->count++] = worker;
    }
    pthread_mutex_unlock(&workers->mutex);
    return keep;
}

static void* aic_rt_worker_next(AicWorkers* workers, AicIdleWorker* worker, uint64_t generation) {
    struct timespec deadline;
    int error = aic_rt_conc_make_deadline(1000, &deadline);
    pthread_mutex_lock(&workers->mutex);
    while (worker->next == NULL && generation == workers->generation) {
        if (error != 0) {
            /* No submission or shutdown took the entry before the deadline. */
            for (size_t i = 0; i < workers->count; ++i) {
                if (workers->idle[i] == worker) {
                    workers->idle[i] = workers->idle[--workers->count];
                    break;
                }
            }
            break;
        }
        error = pthread_cond_timedwait(&worker->wake, &workers->mutex, &deadline);
    }
    pthread_mutex_unlock(&workers->mutex);
    return worker->next;
}

static void aic_rt_workers_retire(AicWorkers* workers) {
    pthread_mutex_lock(&workers->mutex);
    workers->generation += 1;
    while (workers->count != 0) {
        pthread_cond_signal(&workers->idle[--workers->count]->wake);
    }
    pthread_mutex_unlock(&workers->mutex);
}

/* The last step of the thread. When nobody can ask for the result, the thread
 * clears up behind itself. */
static void aic_rt_conc_task_exit(AicConcTaskSlot* slot) {
    pthread_mutex_lock(&slot->mutex);
    slot->exited = 1;
    if (slot->file_worker) {
        pthread_cond_broadcast(&slot->cond);
    }
    int is_unwanted = slot->dropped && !slot->taken && slot->waiting == 0;
    slot->taken |= is_unwanted;
    pthread_mutex_unlock(&slot->mutex);
    if (!is_unwanted) {
        return;
    }
    aic_rt_conc_task_release_result(slot);
    aic_rt_conc_thread_values_end();
    /* The last owner was a value, so the start of the thread is complete, and
     * `thread` is set. */
    if (!slot->file_worker) {
        (void)pthread_detach(slot->thread);
    }
    aic_rt_conc_task_set_over(slot, aic_rt_conc_task_error(slot));
}

/* A call of the closure of a task. */
typedef struct {
    AicConcEntryFn entry_fn;
    void* entry_env;
    int64_t result; /* 0 until the call returns */
} AicConcEntry;

static void aic_rt_conc_entry_run(void* raw) {
    AicConcEntry* entry = (AicConcEntry*)raw;
    entry->result = entry->entry_fn(entry->entry_env);
}

/* A panic ends the task and not the program. */
static void aic_rt_conc_task_run(AicConcTaskSlot* slot) {
    AicConcEntry entry = {slot->entry_fn, slot->entry_env, 0};
    int has_panic = 0;
    slot->entry_env = NULL;
    if (aic_rt_conc_task_is_cancelled(slot)) {
        atomic_store(&slot->cancelled, 1);
    } else {
        has_panic = aic_rt_catch(aic_rt_conc_entry_run, &entry);
    }
    /* What the closure captured is gone when a join returns. */
    has_panic |= aic_rt_catch(aic_rt_box_release, entry.entry_env);
    if (has_panic) {
        (void)aic_rt_catch(aic_rt_box_release, (void*)(intptr_t)entry.result);
        entry.result = 0;
    }
    aic_rt_conc_task_finish(slot, entry.result, has_panic);
}

/* The thread has entered the slot of its task. */
static void* aic_rt_conc_task_main(void* raw_slot) {
    AicConcTaskSlot* slot = (AicConcTaskSlot*)raw_slot;
    aic_rt_conc_set_thread_name(slot->thread_name);
    aic_rt_conc_task_run(slot);
    aic_rt_conc_thread_values_end();
    aic_rt_conc_task_exit(slot);
    aic_rt_conc_task_leave(&slot);
    (void)atomic_fetch_sub(&aic_rt_conc_thread_count, 1);
    return NULL;
}

/* Only the six async file operations use these workers. Explicitly spawned
 * tasks have their own threads, including those with an "fs." name. */
static void* aic_rt_fs_async_work(void* raw) {
    AicIdleWorker worker = {.wake = PTHREAD_COND_INITIALIZER};
    AicConcTaskSlot* slot = (AicConcTaskSlot*)raw;
    while (slot != NULL) {
        uint64_t generation = slot->worker_generation;
#ifdef AIC_RT_COUNT_MEMORY
        aic_rt_count_at(slot->place);
#endif
        aic_rt_conc_set_thread_name(slot->thread_name);
        aic_rt_conc_task_run(slot);
        aic_rt_conc_thread_values_end();
        int keep = !atomic_load(&aic_rt_fs_async_shutdown_requested) &&
            aic_rt_worker_offer(&aic_rt_fs_workers, &worker, generation);
        aic_rt_conc_task_exit(slot);
        aic_rt_conc_task_leave(&slot);
        (void)atomic_fetch_sub(&aic_rt_conc_thread_count, 1);
        if (!keep) {
            break;
        }
        slot = (AicConcTaskSlot*)aic_rt_worker_next(&aic_rt_fs_workers, &worker, generation);
    }
    pthread_cond_destroy(&worker.wake);
    return NULL;
}

static int aic_rt_fs_async_start(AicConcTaskSlot* slot) {
#ifdef AIC_RT_COUNT_MEMORY
    slot->place = aic_rt_count_place();
#endif
    if (aic_rt_worker_reuse(&aic_rt_fs_workers, slot, &slot->worker_generation)) {
        return 0;
    }
    pthread_t thread;
    size_t stack = 0;
#ifndef _WIN32
    /* The file operations have no recursive calls or user callbacks. */
    stack = AIC_RT_STACK_MIN_BYTES;
#endif
    int error = aic_rt_task_thread_create(&thread, aic_rt_fs_async_work, slot, stack);
    if (error == 0) {
        (void)pthread_detach(thread);
    }
    return error;
}

/* A simultaneous submission may have consumed the last place since the
 * preflight check in std.fs. Reserve it before starting any work. */
static int64_t aic_rt_fs_async_reserve(void) {
    if (atomic_load(&aic_rt_fs_async_shutdown_requested)) {
        return 3;
    }
    int64_t count = atomic_load(&aic_rt_fs_async_count);
    while (count < aic_rt_fs_async_op_limit) {
        if (atomic_compare_exchange_weak(&aic_rt_fs_async_count, &count, count + 1)) {
            return 0;
        }
    }
    return 2;
}

/* Takes a slot for a task that is not started yet. */
static AicConcTaskSlot* aic_rt_conc_task_take(void) {
    aic_rt_conc_limits_ensure();
    AicConcTaskSlot* slot = NULL;
    if (atomic_fetch_add(&aic_rt_conc_task_count, 1) < aic_rt_conc_task_limit) {
        slot = (AicConcTaskSlot*)aic_rt_slot_take(&aic_rt_conc_tasks, AIC_RT_SLOT_MAX);
    }
    int has_mutex = slot != NULL && pthread_mutex_init(&slot->mutex, NULL) == 0;
    if (!has_mutex || pthread_cond_init(&slot->cond, NULL) != 0) {
        if (has_mutex) {
            pthread_mutex_destroy(&slot->mutex);
        }
        if (slot != NULL) {
            aic_rt_slot_put(&aic_rt_conc_tasks, slot);
        }
        (void)atomic_fetch_sub(&aic_rt_conc_task_count, 1);
        return NULL;
    }
    atomic_store(&slot->owned_slot.owners, 1);
    slot->dropped = 0;
    slot->finished = 0;
    slot->exited = 0;
    slot->taken = 0;
    slot->over = 0;
    slot->waiting = 0;
    atomic_store(&slot->cancelled, 0);
    slot->panic = 0;
    slot->is_fs_operation = 0;
    slot->file_worker = 0;
    slot->scope = NULL;
    slot->previous_in_scope = NULL;
    slot->next_in_scope = NULL;
    slot->result = 0;
    slot->entry_fn = NULL;
    slot->entry_env = NULL;
    slot->stack_bytes = 0;
    slot->thread_name[0] = '\0';
    return slot;
}

/* Starts the thread of a task without a scope, or in a scope whose mutex the caller
 * has locked. */
static int64_t aic_rt_conc_task_start(
    AicConcTaskSlot* new_task,
    AicConcScopeSlot* scope,
    int64_t* out_handle
) {
    new_task->is_fs_operation = new_task->file_worker ||
        strncmp(new_task->thread_name, "fs.", 3) == 0;
    if (!new_task->file_worker && new_task->is_fs_operation) {
        (void)atomic_fetch_add(&aic_rt_fs_async_count, 1);
    }
    (void)atomic_fetch_add(&aic_rt_conc_thread_count, 1);
    if (scope != NULL) {
        /* The scope cannot end, because the caller has entered it. */
        new_task->scope = (AicConcScopeSlot*)aic_rt_slot_enter(
            &aic_rt_conc_scopes,
            aic_rt_slot_handle_at(&aic_rt_conc_scopes, (int64_t)scope->header.index)
        );
    }
    int64_t slot_handle = aic_rt_slot_open(new_task);
    int64_t handle = aic_rt_id_of_handle(slot_handle);
    AicConcTaskSlot* for_thread =
        (AicConcTaskSlot*)aic_rt_slot_enter(&aic_rt_conc_tasks, slot_handle);
    int error = new_task->file_worker
        ? aic_rt_fs_async_start(for_thread)
        : aic_rt_task_thread_create(
            &new_task->thread, aic_rt_conc_task_main, for_thread, new_task->stack_bytes
        );
    if (error != 0) {
        (void)atomic_fetch_sub(&aic_rt_conc_thread_count, 1);
        (void)atomic_fetch_sub(&aic_rt_fs_async_count, new_task->is_fs_operation);
        (void)atomic_fetch_sub(&aic_rt_conc_task_count, 1);
        aic_rt_conc_scope_leave(&new_task->scope);
        (void)aic_rt_slot_end(for_thread);
        aic_rt_conc_task_leave(&for_thread);
        return 7;
    }
    if (scope != NULL) {
        new_task->previous_in_scope = scope->last;
        *(scope->last == NULL ? &scope->first : &scope->last->next_in_scope) = new_task;
        scope->last = new_task;
    }
    if (out_handle != NULL) {
        *out_handle = handle;
    }
    return 0;
}

/* The same, with a check of the scope that `scope_id` names. 0 is no scope. */
static int64_t aic_rt_conc_task_start_in(
    AicConcTaskSlot* new_task,
    int64_t scope_id,
    int64_t* out_handle
) {
    int64_t status = 4;
    if (scope_id == 0) {
        status = new_task->file_worker ? aic_rt_fs_async_reserve() : 0;
        if (status == 0) {
            return aic_rt_conc_task_start(new_task, NULL, out_handle);
        }
    } else {
        AIC_RT_USE_SCOPE(scope, scope_id);
        if (scope != NULL && pthread_mutex_lock(&scope->mutex) == 0) {
            status = scope->closed ? 4 : atomic_load(&scope->cancelled) ? 3 : 0;
            if (status == 0) {
                status = aic_rt_conc_task_start(new_task, scope, out_handle);
                new_task = NULL;
            }
            pthread_mutex_unlock(&scope->mutex);
        }
    }
    if (new_task != NULL) {
        (void)atomic_fetch_sub(&aic_rt_conc_task_count, 1);
        pthread_cond_destroy(&new_task->cond);
        pthread_mutex_destroy(&new_task->mutex);
        aic_rt_slot_put(&aic_rt_conc_tasks, new_task);
    }
    return status;
}

/* A task that a `Task` owns, or one of which the caller only keeps the id. */
static int64_t aic_rt_conc_start_thread(
    int64_t entry_fn,
    int64_t entry_env,
    int64_t scope_id,
    const char* name_ptr,
    int64_t name_len,
    int64_t stack_bytes,
    int file_worker,
    int64_t* out_handle
) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    if (entry_fn == 0) {
        return 4;
    }
    if (name_len < 0) {
        return 4;
    }
    AicConcTaskSlot* slot = aic_rt_conc_task_take();
    if (slot == NULL) {
        return 7;
    }
    slot->entry_fn = (AicConcEntryFn)(intptr_t)entry_fn;
    slot->entry_env = (void*)(intptr_t)entry_env;
    slot->stack_bytes = (size_t)stack_bytes;
    slot->file_worker = file_worker;
    aic_rt_conc_task_set_name(slot, name_ptr, name_len);
    return aic_rt_conc_task_start_in(slot, scope_id, out_handle);
}

/* `entry_env` is a box with the closure to run. It belongs to the thread, or
 * is released here when no thread starts. */
static int64_t aic_rt_conc_spawn_fn_with_scope(
    int64_t entry_fn,
    int64_t entry_env,
    int64_t scope_id,
    const char* name_ptr,
    int64_t name_len,
    int64_t stack_bytes,
    int file_worker,
    int64_t* out_handle
) {
    int64_t rc = aic_rt_conc_start_thread(
        entry_fn,
        entry_env,
        scope_id,
        name_ptr,
        name_len,
        stack_bytes,
        file_worker,
        out_handle
    );
    if (rc != 0) {
        aic_rt_box_release((void*)(intptr_t)entry_env);
    }
    return rc;
}

int64_t aic_rt_conc_spawn_fn(int64_t entry_fn, int64_t entry_env, int64_t* out_handle) {
    return aic_rt_conc_spawn_fn_with_scope(entry_fn, entry_env, 0, NULL, 0, 0, 0, out_handle);
}

/* `std` has checked that `stack_bytes` is above zero. */
int64_t aic_rt_conc_spawn_fn_stack(
    int64_t entry_fn,
    int64_t entry_env,
    int64_t stack_bytes,
    int64_t* out_handle
) {
    return aic_rt_conc_spawn_fn_with_scope(
        entry_fn,
        entry_env,
        0,
        NULL,
        0,
        stack_bytes,
        0,
        out_handle
    );
}

int64_t aic_rt_conc_spawn_fn_named(
    int64_t entry_fn,
    int64_t entry_env,
    const char* name_ptr,
    int64_t name_len,
    int64_t name_cap,
    int64_t* out_handle
) {
    (void)name_cap;
    return aic_rt_conc_spawn_fn_with_scope(
        entry_fn,
        entry_env,
        0,
        name_ptr,
        name_len,
        0,
        0,
        out_handle
    );
}

int64_t aic_rt_fs_async_spawn(
    int64_t entry_fn,
    int64_t entry_env,
    const char* name_ptr,
    int64_t name_len,
    int64_t name_cap,
    int64_t* out_handle
) {
    (void)name_cap;
    return aic_rt_conc_spawn_fn_with_scope(
        entry_fn, entry_env, 0, name_ptr, name_len, 0, 1, out_handle
    );
}

int64_t aic_rt_conc_scope_new(int64_t* out_scope) {
    if (out_scope != NULL) {
        *out_scope = 0;
    }
    AicConcScopeSlot* slot =
        (AicConcScopeSlot*)aic_rt_slot_take(&aic_rt_conc_scopes, AIC_RT_SLOT_MAX);
    if (slot == NULL) {
        return 7;
    }
    if (!slot->ready) {
        int error = pthread_mutex_init(&slot->mutex, NULL);
        if (error != 0) {
            aic_rt_slot_put(&aic_rt_conc_scopes, slot);
            return aic_rt_conc_map_errno(error);
        }
        slot->ready = 1;
    }
    slot->closed = 0;
    atomic_store(&slot->cancelled, 0);
    slot->error = 0;
    slot->first = NULL;
    slot->last = NULL;
    int64_t scope_id = aic_rt_id_of_handle(aic_rt_slot_open(slot));
    if (out_scope != NULL) {
        *out_scope = scope_id;
    }
    return 0;
}

int64_t aic_rt_conc_scope_spawn_fn(int64_t scope_id, int64_t entry_fn, int64_t entry_env, int64_t* out_handle) {
    if (scope_id == 0) {
        if (out_handle != NULL) {
            *out_handle = 0;
        }
        aic_rt_box_release((void*)(intptr_t)entry_env);
        return 4;
    }
    return aic_rt_conc_spawn_fn_with_scope(entry_fn, entry_env, scope_id, NULL, 0, 0, 0, out_handle);
}

/* What a join does with the result of the task, which is in a box. */
typedef enum {
    AIC_CONC_RESULT_INT,
    AIC_CONC_RESULT_BOX,
    AIC_CONC_RESULT_DISCARD
} AicConcResultUse;

static void aic_rt_conc_deliver_result(
    AicConcTaskSlot* slot,
    AicConcResultUse use,
    int64_t* out_value
) {
    if (use == AIC_CONC_RESULT_DISCARD || out_value == NULL) {
        aic_rt_conc_task_release_result(slot);
        return;
    }
    if (use == AIC_CONC_RESULT_INT) {
        *out_value = *(const int64_t*)(intptr_t)slot->result;
        aic_rt_conc_task_release_result(slot);
        return;
    }
    *out_value = slot->result;
}

static int64_t aic_rt_conc_join_internal(
    int64_t handle,
    int64_t timeout_ms,
    int use_timeout,
    AicConcResultUse use,
    int64_t* out_value
) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    AIC_RT_USE_TASK(slot, handle);
    if (slot == NULL) {
        return 1;
    }
    struct timespec deadline;
    int error = use_timeout ? aic_rt_conc_make_deadline(timeout_ms, &deadline) : 0;
    if (error == 0) {
        error = pthread_mutex_lock(&slot->mutex);
    }
    if (error != 0) {
        return aic_rt_conc_map_errno(error);
    }
    if (slot->dropped && use != AIC_CONC_RESULT_DISCARD) {
        /* No owner is left, so the thread of the task releases the result. Whether the
         * task is over already must make no difference. */
        pthread_mutex_unlock(&slot->mutex);
        return 1;
    }
    /* The scope of a task waits until another thread has released the result, and
     * not only until the task is finished. */
    slot->waiting += 1;
    while (error == 0 &&
           (use == AIC_CONC_RESULT_DISCARD && slot->taken ? !slot->over : !slot->finished)) {
        error = use_timeout
            ? pthread_cond_timedwait(&slot->cond, &slot->mutex, &deadline)
            : pthread_cond_wait(&slot->cond, &slot->mutex);
    }
    slot->waiting -= 1;
    if (!slot->finished || slot->taken) {
        /* When it is taken, another thread was faster. */
        int64_t status = slot->finished ? 1 : aic_rt_conc_map_errno(error);
        pthread_mutex_unlock(&slot->mutex);
        return status;
    }
    slot->taken = 1;
    /* A worker can already have another job. Wait only for the cleanup of
     * this task, just as joining its own thread would have done. */
    while (slot->file_worker && !slot->exited) {
        pthread_cond_wait(&slot->cond, &slot->mutex);
    }
    pthread_mutex_unlock(&slot->mutex);

    if (!slot->file_worker) {
        (void)pthread_join(slot->thread, NULL);
    }
    int64_t status = aic_rt_conc_task_error(slot);
    if (status == 0) {
        aic_rt_conc_deliver_result(slot, use, out_value);
        status = aic_rt_conc_task_error(slot);
    }
    aic_rt_conc_task_set_over(slot, 0);
    return status;
}

/* A copy of a `Task`. */
void aic_rt_conc_task_retain(int64_t handle) {
    aic_rt_owner_added(&aic_rt_conc_tasks, aic_rt_handle_of_id(handle));
}

/* A `Task` goes away. The task runs on without the last one. */
int64_t aic_rt_conc_task_end(int64_t handle) {
    if (!aic_rt_owner_is_last(&aic_rt_conc_tasks, aic_rt_handle_of_id(handle))) {
        return 0;
    }
    AIC_RT_USE_TASK(slot, handle);
    if (slot == NULL) {
        return 0;
    }
    pthread_mutex_lock(&slot->mutex);
    slot->dropped = 1;
    int is_over = slot->over;
    int is_unwanted = slot->dropped && slot->exited && !slot->taken && slot->waiting == 0;
    slot->taken |= is_unwanted;
    pthread_mutex_unlock(&slot->mutex);
    if (is_unwanted) {
        if (!slot->file_worker) {
            (void)pthread_join(slot->thread, NULL);
        }
        aic_rt_conc_task_release_result(slot);
        aic_rt_conc_task_set_over(slot, aic_rt_conc_task_error(slot));
    } else if (is_over) {
        (void)aic_rt_slot_end(slot);
    }
    return 0;
}

int64_t aic_rt_conc_join(int64_t handle, int64_t* out_value) {
    return aic_rt_conc_join_internal(handle, 0, 0, AIC_CONC_RESULT_INT, out_value);
}

int64_t aic_rt_conc_join_value(int64_t handle, int64_t* out_value) {
    return aic_rt_conc_join_internal(handle, 0, 0, AIC_CONC_RESULT_BOX, out_value);
}

int64_t aic_rt_conc_join_poll(int64_t handle, int64_t* out_value) {
    return aic_rt_conc_join_internal(handle, 0, 1, AIC_CONC_RESULT_BOX, out_value);
}

static int64_t aic_rt_conc_join_discard(int64_t handle) {
    return aic_rt_conc_join_internal(handle, 0, 0, AIC_CONC_RESULT_DISCARD, NULL);
}

typedef int64_t (*AicAsyncPollFn)(void* frame, void* out_value);
typedef void (*AicAsyncDropFn)(void* frame);

int64_t aic_rt_async_poll_once(void* frame, void* poll_fn_raw, void* out_value) {
    if (poll_fn_raw == NULL) {
        return 4;
    }
    AicAsyncPollFn poll_fn = (AicAsyncPollFn)poll_fn_raw;
    return poll_fn(frame, out_value);
}

int64_t aic_rt_async_drive(void* frame, void* poll_fn_raw, void* out_value) {
    for (;;) {
        int64_t rc = aic_rt_async_poll_once(frame, poll_fn_raw, out_value);
        if (rc != 1) {
            return rc;
        }
        aic_rt_time_sleep_ms(1);
    }
}

static void aic_rt_release_frame_now(void* frame, AicRtReleaseFn drop_fn) {
    if (!aic_rt_shared_owner_drop((int64_t)(intptr_t)frame, drop_fn)) {
        ((AicAsyncDropFn)drop_fn)(frame);
    }
}

void aic_rt_async_drop(void* frame, void* drop_fn_raw) {
    if (frame == NULL || drop_fn_raw == NULL) {
        return;
    }
    AicRtReleaseFn drop_fn = (AicRtReleaseFn)(AicAsyncDropFn)drop_fn_raw;
    AicRtReleaseWork work = {AIC_RT_DROP_FRAME, frame, 0, drop_fn, NULL, 0};
    aic_rt_release_perform(&work, 1);
}

/* `frame` belongs to a future that leaves its thread. Values in the frame can
 * point to blocks that another value of the frame owns, so no block may be
 * replaced by a copy: all of them get a shared count, whatever the mode is. */
void aic_rt_async_hand_over(void* frame) {
    aic_rt_box_contents_hand_over(frame, AIC_RT_SHARE);
}

/* A second owner for the frame of a future, see aic_rt_handle_share. */
void aic_rt_async_share(void* frame, void* drop_fn_raw) {
    if (frame != NULL && drop_fn_raw != NULL) {
        aic_rt_shared_owner_add(
            (int64_t)(intptr_t)frame,
            (AicRtOwnedFn)(AicAsyncDropFn)drop_fn_raw
        );
    }
}

int64_t aic_rt_conc_cancel(int64_t handle, int64_t* out_cancelled);

int64_t aic_rt_conc_join_timeout(int64_t handle, int64_t timeout_ms, int64_t* out_value) {
    if (timeout_ms < 0) {
        if (out_value != NULL) {
            *out_value = 0;
        }
        return 4;
    }
    int64_t rc = aic_rt_conc_join_internal(handle, timeout_ms, 1, AIC_CONC_RESULT_INT, out_value);
    if (rc != 2) {
        return rc;
    }

    int64_t cancelled = 0;
    int64_t cancel_rc = aic_rt_conc_cancel(handle, &cancelled);
    if (cancel_rc != 0 && cancel_rc != 1) {
        return cancel_rc;
    }
    int64_t join_rc = aic_rt_conc_join_discard(handle);
    if (join_rc != 0 && join_rc != 1 && join_rc != 3 && join_rc != 5) {
        return join_rc;
    }
    if (out_value != NULL) {
        *out_value = 0;
    }
    return 2;
}

/* Cancelling a task of a scope cancels the scope. */
int64_t aic_rt_conc_cancel(int64_t handle, int64_t* out_cancelled) {
    if (out_cancelled != NULL) {
        *out_cancelled = 0;
    }
    AIC_RT_USE_TASK(slot, handle);
    if (slot == NULL) {
        return 1;
    }
    int lock_rc = pthread_mutex_lock(&slot->mutex);
    if (lock_rc != 0) {
        return aic_rt_conc_map_errno(lock_rc);
    }
    int is_taken = slot->taken;
    if (!slot->finished) {
        atomic_store(&slot->cancelled, 1);
        if (slot->scope != NULL) {
            atomic_store(&slot->scope->cancelled, 1);
        }
        if (out_cancelled != NULL) {
            *out_cancelled = 1;
        }
    }
    pthread_mutex_unlock(&slot->mutex);
    return is_taken ? 1 : 0;
}

int64_t aic_rt_fs_async_submit_allowed(int64_t* out_allowed) {
    aic_rt_conc_limits_ensure();
    if (out_allowed != NULL) {
        *out_allowed = 0;
    }
    if (atomic_load(&aic_rt_fs_async_shutdown_requested) != 0) {
        return 0;
    }
    if (atomic_load(&aic_rt_fs_async_count) >= aic_rt_fs_async_op_limit) {
        return 2;
    }
    if (out_allowed != NULL) {
        *out_allowed = 1;
    }
    return 0;
}

int64_t aic_rt_fs_async_shutdown(int64_t* out_ok) {
    atomic_store(&aic_rt_fs_async_shutdown_requested, 1);
    aic_rt_workers_retire(&aic_rt_fs_workers);
    if (out_ok != NULL) {
        *out_ok = 1;
    }
    return 0;
}

int64_t aic_rt_fs_async_pressure(
    int64_t* out_active,
    int64_t* out_queue_depth,
    int64_t* out_op_limit,
    int64_t* out_queue_limit
) {
    aic_rt_conc_limits_ensure();
    if (out_queue_depth != NULL) {
        *out_queue_depth = 0;
    }
    if (out_op_limit != NULL) {
        *out_op_limit = aic_rt_fs_async_op_limit;
    }
    if (out_queue_limit != NULL) {
        *out_queue_limit = 0;
    }

    if (out_active != NULL) {
        *out_active = atomic_load(&aic_rt_fs_async_count);
    }
    return 0;
}

/* Waits for the tasks of the scope, also for those that start in the meantime. */
static int64_t aic_rt_conc_scope_wait(AicConcScopeSlot* scope) {
    int64_t first_error = 0;
    for (;;) {
        pthread_mutex_lock(&scope->mutex);
        first_error = first_error == 0 ? scope->error : first_error;
        scope->error = 0;
        /* A task in the list is not over, so its handle is open. */
        int64_t handle = scope->first == NULL ? 0 : aic_rt_slot_handle_at(
            &aic_rt_conc_tasks,
            (int64_t)scope->first->owned_slot.header.index
        );
        pthread_mutex_unlock(&scope->mutex);
        if (handle == 0) {
            return first_error;
        }
        int64_t status = aic_rt_conc_join_discard(aic_rt_id_of_handle(handle));
        if (status != 0 && status != 1 && first_error == 0) {
            first_error = status;
        }
    }
}

int64_t aic_rt_conc_scope_join_all(int64_t scope_id) {
    AIC_RT_USE_SCOPE(scope, scope_id);
    return scope == NULL ? 4 : aic_rt_conc_scope_wait(scope);
}

/* The tasks of the scope read the flag of the scope. */
int64_t aic_rt_conc_scope_cancel(int64_t scope_id) {
    AIC_RT_USE_SCOPE(scope, scope_id);
    if (scope == NULL) {
        return 4;
    }
    atomic_store(&scope->cancelled, 1);
    return 0;
}

int64_t aic_rt_conc_scope_close(int64_t scope_id) {
    AIC_RT_USE_SCOPE(scope, scope_id);
    if (scope == NULL) {
        return 4;
    }
    pthread_mutex_lock(&scope->mutex);
    scope->closed = 1;
    pthread_mutex_unlock(&scope->mutex);
    /* A thread that is not in the scope can have started a task after the last
     * join. */
    (void)aic_rt_conc_scope_wait(scope);
    return aic_rt_slot_end(scope) ? 0 : 4;
}

/* A channel with one `Sender` and one `Receiver`, which get its id. */
int64_t aic_rt_conc_channel_int(int64_t capacity, int64_t* out_handle) {
    aic_rt_conc_limits_ensure();
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    if (capacity <= 0 || capacity > 1048576) {
        return 4;
    }

    AicConcChannelSlot* slot = (AicConcChannelSlot*)
        aic_rt_slot_take(&aic_rt_conc_channels, aic_rt_conc_channel_limit);
    if (slot == NULL) {
        return 7;
    }
    if (!aic_rt_conc_channel_prepare(slot)) {
        aic_rt_slot_put(&aic_rt_conc_channels, slot);
        return 7;
    }
    slot->closed = 0;
    atomic_store(&slot->senders, 1);
    atomic_store(&slot->receivers, 1);
    slot->cap = capacity;
    int64_t handle = aic_rt_id_of_handle(aic_rt_slot_open(slot));
    if (out_handle != NULL) {
        *out_handle = handle;
    }
    return 0;
}

/*
 * A select waits on one condition for all its receivers. Each link pins its
 * channel slot. Its list belongs to the channel mutex, including when the
 * same receiver occurs twice. The selector never takes a channel mutex while
 * holding its own mutex. A sender can therefore safely take them in that order.
 */
typedef struct AicConcSelect AicConcSelect;
typedef struct AicConcWatch {
    AicConcChannelSlot* channel;
    AicConcSelect* select;
    struct AicConcWatch* next;
    struct AicConcWatch** previous;
} AicConcWatch;

struct AicConcSelect {
    pthread_mutex_t mutex;
    pthread_cond_t cond;
    int notified;
    AicConcWatch* links;
    int64_t linked;
    AicConcWatch local[8];
};

/* The caller has the channel mutex. Wake every interested select, since
 * another receiver can take this value or a select can choose another one.
 * Only the usual receive operation ever takes a message. */
static void aic_rt_conc_notify_selectors(AicConcChannelSlot* channel) {
    for (AicConcWatch* link = channel->selectors; link != NULL; link = link->next) {
        AicConcSelect* wait = link->select;
        pthread_mutex_lock(&wait->mutex);
        if (!wait->notified) {
            wait->notified = 1;
            pthread_cond_signal(&wait->cond);
        }
        pthread_mutex_unlock(&wait->mutex);
    }
}

static int aic_rt_conc_select_cond(pthread_cond_t* cond) {
#if defined(__APPLE__) || defined(_WIN32)
    return pthread_cond_init(cond, NULL); /* relative waits below */
#else
    pthread_condattr_t attr;
    int error = pthread_condattr_init(&attr);
    if (error != 0) {
        return error;
    }
    error = pthread_condattr_setclock(&attr, CLOCK_MONOTONIC);
    if (error == 0) {
        error = pthread_cond_init(cond, &attr);
    }
    pthread_condattr_destroy(&attr);
    return error;
#endif
}

/* A very large timeout must also fit the platform's clock. Each wake uses
 * the same monotonic deadline, including a spurious wake or a partial close. */
static int aic_rt_conc_select_sleep(AicConcSelect* wait, int64_t now, int64_t deadline) {
    int64_t ms = deadline - now;
    if (ms > INT32_MAX) {
        ms = INT32_MAX;
    }
#ifdef _WIN32
    if (SleepConditionVariableSRW(&wait->cond, &wait->mutex, (DWORD)ms, 0)) {
        return 0;
    }
    return GetLastError() == ERROR_TIMEOUT ? ETIMEDOUT : EINVAL;
#else
#ifndef __APPLE__
    ms += now;
#endif
    struct timespec limit = {(time_t)(ms / 1000), (long)(ms % 1000) * 1000000L};
#ifdef __APPLE__
    return pthread_cond_timedwait_relative_np(&wait->cond, &wait->mutex, &limit);
#else
    return pthread_cond_timedwait(&wait->cond, &wait->mutex, &limit);
#endif
#endif
}

/* Leaving a channel can run a queued value's drop method. A panic while
 * registering, or halfway through removal, must leave no links behind.
 * Decrement linked before leaving, so cleanup resumes at the next link. */
static void aic_rt_conc_select_clear(AicConcSelect* wait) {
    if (wait->links == NULL) {
        return;
    }
    while (wait->linked > 0) {
        AicConcWatch* link = &wait->links[--wait->linked];
        AicConcChannelSlot* slot = link->channel;
        pthread_mutex_lock(&slot->mutex);
        *link->previous = link->next;
        if (link->next != NULL) {
            link->next->previous = link->previous;
        }
        aic_rt_conc_channel_leave(slot);
    }
    pthread_cond_destroy(&wait->cond);
    pthread_mutex_destroy(&wait->mutex);
    if (wait->links != wait->local) {
        free(wait->links);
    }
    wait->links = NULL;
}

/* Called with the select mutex, also on POSIX thread cancellation. */
static void aic_rt_conc_select_end(void* raw) {
    AicConcSelect* wait = (AicConcSelect*)raw;
    pthread_mutex_unlock(&wait->mutex);
    aic_rt_conc_select_clear(wait);
}

/* Borrow the ids of the receivers. Return 0 to look again, including at the
 * deadline. std.concurrent owns the probe order and the result of the call. */
int64_t aic_rt_conc_wait_any(const int64_t* ids, int64_t count, int64_t deadline) {
    if (ids == NULL || count <= 0 || (uint64_t)count > SIZE_MAX / sizeof(AicConcWatch)) {
        return 4;
    }
    AicConcSelect wait AIC_RT_ON_EXIT(aic_rt_conc_select_clear) = {0};
    int error = pthread_mutex_init(&wait.mutex, NULL);
    if (error != 0) {
        return aic_rt_conc_map_errno(error);
    }
    error = aic_rt_conc_select_cond(&wait.cond);
    if (error != 0) {
        pthread_mutex_destroy(&wait.mutex);
        return aic_rt_conc_map_errno(error);
    }
    wait.links = (size_t)count <= sizeof(wait.local) / sizeof(wait.local[0])
        ? wait.local
        : (AicConcWatch*)malloc((size_t)count * sizeof(AicConcWatch));
    int ready = 0;
    for (int64_t i = 0; i < count; ++i) {
        int64_t status = 0;
        /* A borrowed vector can contain a second name for an owner. */
        int64_t id = ids[i] & ~AIC_RT_HANDLE_ALIAS;
        AicConcChannelSlot* slot = aic_rt_conc_channel_enter(id, &status);
        if (slot == NULL) {
            continue;
        }
        /* Recheck under the same lock as send and close, before publishing the
         * link. A message between the probe and registration is already here. */
        if (aic_rt_conc_messages_len(&slot->messages) > 0) {
            ready = 1;
            aic_rt_conc_channel_leave(slot);
            break;
        }
        if (aic_rt_conc_channel_is_closed(slot)) {
            aic_rt_conc_channel_leave(slot);
            continue;
        }
        AicConcWatch* link = &wait.links[wait.linked++];
        *link = (AicConcWatch){slot, &wait, slot->selectors, &slot->selectors};
        if (link->next != NULL) {
            link->next->previous = &link->next;
        }
        slot->selectors = link;
        pthread_mutex_unlock(&slot->mutex); /* stay entered until select_end */
    }

    int64_t status = 0;
    pthread_mutex_lock(&wait.mutex);
#ifndef _WIN32
    pthread_cleanup_push(aic_rt_conc_select_end, &wait);
#ifdef __APPLE__
    pthread_testcancel();
#endif
#endif
    while (!ready && wait.linked > 0 && !wait.notified) {
        int64_t now = aic_rt_clock_monotonic_ms();
        if (now >= deadline) {
            break;
        }
        int error = aic_rt_conc_select_sleep(&wait, now, deadline);
#ifdef __APPLE__
        /* The relative wait itself is not a POSIX cancellation point. */
        pthread_testcancel();
#endif
        if (error != 0 && error != ETIMEDOUT && error != EINTR) {
            status = aic_rt_conc_map_errno(error);
            break;
        }
    }
#ifdef _WIN32
    aic_rt_conc_select_end(&wait);
#else
    pthread_cleanup_pop(1);
#endif
    return status;
}

int64_t aic_rt_conc_wait_pair(int64_t first, int64_t second, int64_t deadline) {
    const int64_t ids[] = {first, second};
    return aic_rt_conc_wait_any(ids, 2, deadline);
}

/* Puts a message into the channel, whose slot is locked and has room. `place` has the
 * value, or the pointer to its box. Returns 0, or 4 for a value of another type. */
static int64_t aic_rt_conc_channel_put(
    AicConcChannelSlot* slot,
    const void* place,
    int64_t size,
    const AicRtBoxOps* ops
) {
    AicConcMessages* messages = &slot->messages;
    int64_t len = aic_rt_conc_messages_len(messages);
    if (messages->count == 0) {
        messages->ops = ops;
        messages->size = size;
        messages->place_size =
            size > AIC_RT_CONC_VALUE_BYTES ? (int64_t)sizeof(void*) : size;
    } else if (messages->size != size) {
        return 4;
    }
    if (len == messages->count) {
        aic_rt_conc_messages_grow(messages, slot->cap);
    }
    if (messages->place_size > 0) {
        aic_rt_copy_value(
            aic_rt_conc_message_place(messages, len),
            place,
            (size_t)messages->place_size
        );
    }
    atomic_store_explicit(&messages->len, len + 1, memory_order_relaxed);
    aic_rt_conc_wake_one(&slot->not_empty);
    aic_rt_conc_notify_selectors(slot);
    return 0;
}

/*
 * `try_send` and `try_recv` do not lock a channel that is full or empty. A loop that asks
 * again and again would have the lock nearly all the time, and the thread that it waits for
 * would have to sleep for it. What they read without the lock was true at that moment, and
 * the next call sees a later change.
 */

/* Sends the value at `value`, and takes it over, whatever the result is. It waits for room
 * for at most `timeout_ms`, and with 0 not at all: then a full channel gives 8 instead of 2.
 * What the value owns goes over before the channel is locked, because that can copy blocks. */
int64_t aic_rt_conc_send_value(
    int64_t handle,
    void* value,
    int64_t size,
    const AicRtBoxOps* ops,
    int64_t timeout_ms
) {
    void* box = NULL;
    aic_rt_contents_hand_over(value, ops, AIC_RT_SEND);
    if (size > AIC_RT_CONC_VALUE_BYTES) {
        box = aic_rt_box_alloc(size, ops);
        aic_rt_copy_value(box, value, (size_t)size);
    }
    int64_t status = timeout_ms < 0 ? 4 : 0;
    AicConcChannelSlot* slot = status == 0 ? aic_rt_conc_channel_find(handle, &status) : NULL;
    if (slot != NULL && timeout_ms == 0 && !aic_rt_conc_channel_is_closed(slot) &&
        aic_rt_conc_messages_len(&slot->messages) >= slot->cap) {
        status = 8; // Full
        aic_rt_conc_channel_leave_unlocked(slot);
    } else if (slot != NULL) {
        (void)pthread_mutex_lock(&slot->mutex);
        AicConcLimit limit = {timeout_ms, 0, {0, 0}};
        while (status == 0 && !aic_rt_conc_channel_is_closed(slot) &&
               aic_rt_conc_messages_len(&slot->messages) >= slot->cap) {
            status = timeout_ms == 0
                ? 8 // Full
                : aic_rt_conc_wait(&slot->not_full, &slot->mutex, &limit);
        }
        if (aic_rt_conc_channel_is_closed(slot)) {
            status = status == 0 ? 6 : status;
        } else if (aic_rt_conc_messages_len(&slot->messages) < slot->cap) {
            status = aic_rt_conc_channel_put(slot, box != NULL ? &box : value, size, ops);
        }
        aic_rt_conc_channel_leave(slot);
    }
    if (status != 0) {
        aic_rt_conc_message_release(value, box, ops);
    }
    return status;
}

/* Moves the next value to `out`, which has room for `size` bytes. It waits for one for at
 * most `timeout_ms`, and with 0 not at all: then an empty channel gives 9 instead of 2. */
int64_t aic_rt_conc_recv_value(int64_t handle, int64_t timeout_ms, void* out, int64_t size) {
    const AicRtBoxOps* ops = NULL;
    void* box = NULL;
    int64_t status = timeout_ms < 0 ? 4 : 0;
    AicConcChannelSlot* slot = status == 0 ? aic_rt_conc_channel_find(handle, &status) : NULL;
    if (slot == NULL) {
        return status;
    }
    AicConcMessages* messages = &slot->messages;
    if (timeout_ms == 0 && !aic_rt_conc_channel_is_closed(slot) &&
        aic_rt_conc_messages_len(messages) == 0) {
        aic_rt_conc_channel_leave_unlocked(slot);
        return 9; // Empty
    }
    (void)pthread_mutex_lock(&slot->mutex);
    AicConcLimit limit = {timeout_ms, 0, {0, 0}};
    while (status == 0 && !aic_rt_conc_channel_is_closed(slot) &&
           aic_rt_conc_messages_len(messages) == 0) {
        status = timeout_ms == 0
            ? 9 // Empty
            : aic_rt_conc_wait(&slot->not_empty, &slot->mutex, &limit);
    }
    /* A closed channel first gives out what is still in it. */
    if (aic_rt_conc_messages_len(messages) == 0) {
        status = status == 0 ? 6 : status;
    } else if (messages->size != size) {
        status = 4;
    } else {
        ops = messages->ops;
        aic_rt_conc_message_take(messages, size > AIC_RT_CONC_VALUE_BYTES ? &box : out);
        aic_rt_conc_wake_one(&slot->not_full);
        status = 0;
    }
    aic_rt_conc_channel_leave(slot);
    if (box != NULL) {
        aic_rt_copy_value(out, box, (size_t)size);
        aic_rt_heap_free(box);
    }
    if (status == 0) {
        aic_rt_contents_arrive(out, ops);
    }
    return status;
}

/* The clock for a time limit in `std.concurrent`. A sandbox without the clock of `std.time`
 * does not stop it, like the time limits of the other functions here. */
int64_t aic_rt_conc_clock_ms(void) {
    return aic_rt_clock_monotonic_ms();
}

static void aic_rt_conc_channel_set_closed(AicConcChannelSlot* slot) {
    slot->closed = 1;
    aic_rt_conc_wake_all(&slot->not_empty);
    aic_rt_conc_notify_selectors(slot);
    aic_rt_conc_wake_all(&slot->not_full);
}

int64_t aic_rt_conc_close_channel(int64_t handle) {
    int64_t status = 0;
    AicConcChannelSlot* slot = aic_rt_conc_channel_enter(handle, &status);
    if (slot == NULL) {
        return status == 6 ? 0 : status;
    }
    aic_rt_conc_channel_set_closed(slot);
    aic_rt_conc_channel_leave(slot);
    return 0;
}

/* The channel of a `Sender` or `Receiver` that counts, so it stays open during the
 * call. */
static AicConcChannelSlot* aic_rt_conc_owned_channel(int64_t id) {
    return (AicConcChannelSlot*)
        aic_rt_slot_get(&aic_rt_conc_channels, aic_rt_handle_of_id(id));
}

void aic_rt_conc_sender_retain(int64_t handle) {
    AicConcChannelSlot* slot = aic_rt_conc_owned_channel(handle);
    if (slot != NULL) {
        aic_rt_count(AIC_RT_OP_RETAIN_OWNER, 1);
        (void)atomic_fetch_add_explicit(&slot->senders, 1, memory_order_relaxed);
    }
}

void aic_rt_conc_receiver_retain(int64_t handle) {
    AicConcChannelSlot* slot = aic_rt_conc_owned_channel(handle);
    if (slot != NULL) {
        aic_rt_count(AIC_RT_OP_RETAIN_OWNER, 1);
        (void)atomic_fetch_add_explicit(&slot->receivers, 1, memory_order_relaxed);
    }
}

/* With the last sender, the receivers get what is still in the channel and then
 * `Closed`. */
int64_t aic_rt_conc_sender_end(int64_t handle) {
    AicConcChannelSlot* slot = aic_rt_conc_owned_channel(handle);
    if (slot != NULL && atomic_fetch_sub(&slot->senders, 1) == 1) {
        (void)aic_rt_conc_close_channel(handle);
    }
    return 0;
}

/* With the last receiver, the messages in the channel go too. */
int64_t aic_rt_conc_receiver_end(int64_t handle) {
    AicConcChannelSlot* slot = aic_rt_conc_owned_channel(handle);
    if (slot == NULL || atomic_fetch_sub(&slot->receivers, 1) != 1) {
        return 0;
    }
    int64_t status = 0;
    slot = aic_rt_conc_channel_enter(handle, &status);
    if (slot == NULL) {
        return 0;
    }
    AicConcMessages messages = aic_rt_conc_channel_empty(slot);
    aic_rt_conc_channel_set_closed(slot);
    aic_rt_conc_channel_leave(slot);
    aic_rt_conc_messages_drop(messages);
    return 0;
}

static int64_t aic_rt_conc_lock_new(
    AicSlotTable* table,
    int64_t limit,
    int64_t initial,
    int64_t* out_handle
) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    AicConcLockSlot* slot = (AicConcLockSlot*)aic_rt_slot_take(table, limit);
    if (slot == NULL) {
        return 7;
    }
    if (!slot->ready) {
        if (pthread_mutex_init(&slot->mutex, NULL) != 0) {
            aic_rt_slot_put(table, slot);
            return 7;
        }
        if (pthread_cond_init(&slot->unlocked.cond, NULL) != 0) {
            pthread_mutex_destroy(&slot->mutex);
            aic_rt_slot_put(table, slot);
            return 7;
        }
        slot->ready = 1;
    }
    slot->closed = 0;
    slot->counted = 0;
    slot->locked = 0;
    slot->has_panic = 0;
    slot->value = initial;
    int64_t handle = aic_rt_slot_open(slot);
    if (out_handle != NULL) {
        *out_handle = handle;
    }
    return 0;
}

/* Enters the slot of a lock and locks the slot, but not what it stands for. Every
 * call that does not return NULL needs one `aic_rt_conc_lock_leave`. */
static AicConcLockSlot* aic_rt_conc_lock_enter(
    AicSlotTable* table,
    int64_t handle,
    int64_t* out_status
) {
    AicConcLockSlot* slot = (AicConcLockSlot*)aic_rt_slot_enter(table, handle);
    if (slot == NULL) {
        *out_status = aic_rt_conc_gone_status(table, handle);
        return NULL;
    }
    (void)pthread_mutex_lock(&slot->mutex);
    return slot;
}

static void aic_rt_conc_lock_leave(AicSlotTable* table, AicConcLockSlot* slot) {
    int is_over = slot->closed && (!slot->counted || atomic_load(&slot->owned_slot.owners) == 0);
    pthread_mutex_unlock(&slot->mutex);
    if (is_over) {
        (void)aic_rt_slot_end(slot);
    }
    if (aic_rt_slot_leave(slot)) {
        aic_rt_slot_put(table, slot);
    }
}

/* Waits until nobody holds the lock. Whoever takes it then (`exclusive`) has the
 * value until the unlock. A reader gets a second owner of the value. */
static int64_t aic_rt_conc_lock_wait(
    AicSlotTable* table,
    int64_t handle,
    int64_t timeout_ms,
    int exclusive,
    int64_t* out_value
) {
    int64_t value = 0;
    int64_t status = 0;
    AicConcLockSlot* slot = NULL;
    if (timeout_ms < 0) {
        status = 4;
    } else {
        slot = aic_rt_conc_lock_enter(table, handle, &status);
    }
    if (slot != NULL) {
        AicConcLimit limit = {timeout_ms, 0, {0, 0}};
        while (status == 0 && slot->locked && !slot->closed) {
            status = aic_rt_conc_wait(&slot->unlocked, &slot->mutex, &limit);
        }
        if (!slot->locked) {
            status = 0;
            if (slot->closed) {
                status = 6;
            } else if (slot->has_panic) {
                status = 5;
            } else if (exclusive) {
                slot->locked = 1;
                slot->is_from_cleanup = aic_rt_is_unwinding();
                value = slot->value;
                slot->value = 0;
            } else {
                status = aic_rt_conc_payload_share_internal(slot->value, &value);
            }
        }
        aic_rt_conc_lock_leave(table, slot);
    }
    if (out_value != NULL) {
        *out_value = value;
    }
    return status;
}

/* Gives the lock its value back. The lock takes `value` over when this returns
 * 0. */
static int64_t aic_rt_conc_lock_give_back(AicSlotTable* table, int64_t handle, int64_t value) {
    int64_t status = 0;
    AicConcLockSlot* slot = aic_rt_conc_lock_enter(table, handle, &status);
    if (slot == NULL) {
        return status;
    }
    if (slot->closed) {
        status = 6;
    } else if (!slot->locked) {
        status = 4;
    } else {
        slot->value = value;
        slot->locked = 0;
        /* Without `counted` it is an `IntMutex`, which has no guard. */
        slot->has_panic = slot->counted && !slot->is_from_cleanup && aic_rt_is_unwinding();
        if (table == &aic_rt_conc_mutexes && !slot->has_panic) {
            /* The next owner wakes the one after it. */
            aic_rt_conc_wake_one(&slot->unlocked);
        } else {
            /* Readers and writers wait for the same signal, and nobody takes a value that a
             * panic left half changed. */
            aic_rt_conc_wake_all(&slot->unlocked);
        }
    }
    aic_rt_conc_lock_leave(table, slot);
    return status;
}

/* Removes the mark of a panic. `out_had_panic` says whether there was one. */
int64_t aic_rt_conc_lock_clear_panic(int64_t handle, int64_t is_rwlock, int64_t* out_had_panic) {
    AicSlotTable* table = is_rwlock ? &aic_rt_conc_rwlocks : &aic_rt_conc_mutexes;
    int64_t status = 0;
    *out_had_panic = 0;
    AicConcLockSlot* slot = aic_rt_conc_lock_enter(table, handle, &status);
    if (slot == NULL) {
        return status;
    }
    if (slot->closed) {
        status = 6;
    } else {
        *out_had_panic = slot->has_panic;
        slot->has_panic = 0;
    }
    aic_rt_conc_lock_leave(table, slot);
    return status;
}

int64_t aic_rt_conc_payload_drop(int64_t payload_id, int64_t* out_dropped);

/* Closes the lock. The value of a `Mutex` or `RwLock` goes with it, unless a guard
 * has it. */
static int64_t aic_rt_conc_lock_close(AicSlotTable* table, int64_t handle) {
    int64_t status = 0;
    AicConcLockSlot* slot = aic_rt_conc_lock_enter(table, handle, &status);
    if (slot == NULL) {
        return status == 6 ? 0 : status;
    }
    int64_t payload_id = slot->counted ? slot->value : 0;
    slot->value = 0;
    slot->closed = 1;
    slot->locked = 0;
    aic_rt_conc_wake_all(&slot->unlocked);
    aic_rt_conc_lock_leave(table, slot);
    if (payload_id != 0) {
        /* This can run a `drop` method, so the slot is not locked any more. */
        (void)aic_rt_conc_payload_drop(payload_id, NULL);
    }
    return 0;
}

static int64_t aic_rt_conc_lock_owner_ends(AicSlotTable* table, int64_t handle) {
    if (aic_rt_owner_is_last(table, handle)) {
        (void)aic_rt_conc_lock_close(table, handle);
    }
    return 0;
}

int64_t aic_rt_conc_mutex_int(int64_t initial, int64_t* out_handle) {
    aic_rt_conc_limits_ensure();
    return aic_rt_conc_lock_new(
        &aic_rt_conc_mutexes,
        aic_rt_conc_mutex_limit,
        initial,
        out_handle
    );
}

int64_t aic_rt_conc_mutex_lock(int64_t handle, int64_t timeout_ms, int64_t* out_value) {
    return aic_rt_conc_lock_wait(&aic_rt_conc_mutexes, handle, timeout_ms, 1, out_value);
}

int64_t aic_rt_conc_mutex_unlock(int64_t handle, int64_t value) {
    return aic_rt_conc_lock_give_back(&aic_rt_conc_mutexes, handle, value);
}

int64_t aic_rt_conc_mutex_close(int64_t handle) {
    return aic_rt_conc_lock_close(&aic_rt_conc_mutexes, handle);
}

void aic_rt_conc_mutex_retain(int64_t handle) {
    aic_rt_owner_added(&aic_rt_conc_mutexes, handle);
}

int64_t aic_rt_conc_mutex_end(int64_t handle) {
    return aic_rt_conc_lock_owner_ends(&aic_rt_conc_mutexes, handle);
}

/* `Dir` and `ReadDir` of `std.fs`: an open directory that finds names below itself.
 *
 * The system checks each step of a name. So neither `..` nor a link leads out of the
 * directory, also when another program changes a link at the same time. No path is kept.
 * A system without this check gives an error, and never a weaker check. See ADR 0003. */

#ifdef _WIN32

/* Windows has no such check for `_open`, so there is no way to get a directory here. The
 * functions that take one have no handle to work with. */
#define AIC_RT_DIR_UNSUPPORTED 5

int64_t aic_rt_fs_dir_open(const char* path_ptr, int64_t path_len, int64_t path_cap, int64_t* out_handle) {
    (void)path_ptr;
    (void)path_len;
    (void)path_cap;
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    AIC_RT_SANDBOX_BLOCK_FS("open_dir", 2);
    return AIC_RT_DIR_UNSUPPORTED;
}

int64_t aic_rt_fs_dir_scratch(int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    return AIC_RT_DIR_UNSUPPORTED;
}

int64_t aic_rt_fs_dir_share(int64_t handle, int64_t* out_handle) {
    (void)handle;
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    return AIC_RT_DIR_UNSUPPORTED;
}

int64_t aic_rt_fs_open_with(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    int64_t access,
    int64_t create,
    int64_t is_private,
    int64_t* out_handle
) {
    (void)path_ptr;
    (void)path_len;
    (void)path_cap;
    (void)access;
    (void)create;
    (void)is_private;
    *out_handle = 0;
    AIC_RT_SANDBOX_BLOCK_FS("open_with", 2);
    return AIC_RT_DIR_UNSUPPORTED;
}

int64_t aic_rt_fs_dir_open_with(
    int64_t handle,
    const char* name_ptr,
    int64_t name_len,
    int64_t name_cap,
    int64_t access,
    int64_t create,
    int64_t is_private,
    int64_t* out_handle
) {
    (void)name_ptr;
    (void)name_len;
    (void)name_cap;
    (void)access;
    (void)create;
    (void)is_private;
    return aic_rt_fs_dir_share(handle, out_handle);
}

int64_t aic_rt_fs_mkdir_private(const char* path_ptr, int64_t path_len, int64_t path_cap) {
    (void)path_ptr;
    (void)path_len;
    (void)path_cap;
    AIC_RT_SANDBOX_BLOCK_FS("mkdir_private", 2);
    return AIC_RT_DIR_UNSUPPORTED;
}

int64_t aic_rt_fs_dir_create_private(
    int64_t handle, const char* name_ptr, int64_t name_len, int64_t name_cap
) {
    (void)handle;
    (void)name_ptr;
    (void)name_len;
    (void)name_cap;
    return AIC_RT_DIR_UNSUPPORTED;
}

int64_t aic_rt_fs_dir_open_at(
    int64_t handle,
    const char* name_ptr,
    int64_t name_len,
    int64_t name_cap,
    int64_t kind,
    int64_t* out_handle
) {
    (void)name_ptr;
    (void)name_len;
    (void)name_cap;
    (void)kind;
    return aic_rt_fs_dir_share(handle, out_handle);
}

int64_t aic_rt_fs_dir_read_text(
    int64_t handle,
    const char* name_ptr,
    int64_t name_len,
    int64_t name_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)handle;
    (void)name_ptr;
    (void)name_len;
    (void)name_cap;
    AIC_RT_CLEAR_OUT(out_ptr);
    if (out_len != NULL) {
        *out_len = 0;
    }
    return AIC_RT_DIR_UNSUPPORTED;
}

int64_t aic_rt_fs_dir_write_text(
    int64_t handle,
    const char* name_ptr,
    int64_t name_len,
    int64_t name_cap,
    const char* content_ptr,
    int64_t content_len,
    int64_t content_cap,
    int64_t append
) {
    (void)handle;
    (void)name_ptr;
    (void)name_len;
    (void)name_cap;
    (void)content_ptr;
    (void)content_len;
    (void)content_cap;
    (void)append;
    return AIC_RT_DIR_UNSUPPORTED;
}

int64_t aic_rt_fs_dir_exists(int64_t handle, const char* name_ptr, int64_t name_len, int64_t name_cap) {
    (void)handle;
    (void)name_ptr;
    (void)name_len;
    (void)name_cap;
    return 0;
}

int64_t aic_rt_fs_dir_list(
    int64_t handle,
    const char* name_ptr,
    int64_t name_len,
    int64_t name_cap,
    char** out_ptr,
    int64_t* out_count
) {
    return aic_rt_fs_dir_read_text(handle, name_ptr, name_len, name_cap, out_ptr, out_count);
}

int64_t aic_rt_fs_dir_create(int64_t handle, const char* name_ptr, int64_t name_len, int64_t name_cap) {
    (void)aic_rt_fs_dir_exists(handle, name_ptr, name_len, name_cap);
    return AIC_RT_DIR_UNSUPPORTED;
}

int64_t aic_rt_fs_dir_delete(int64_t handle, const char* name_ptr, int64_t name_len, int64_t name_cap) {
    (void)aic_rt_fs_dir_exists(handle, name_ptr, name_len, name_cap);
    return AIC_RT_DIR_UNSUPPORTED;
}

int64_t aic_rt_fs_dir_sync(int64_t handle, const char* name_ptr, int64_t name_len, int64_t name_cap) {
    (void)aic_rt_fs_dir_exists(handle, name_ptr, name_len, name_cap);
    return AIC_RT_DIR_UNSUPPORTED;
}

static void aic_rt_scratch_remove(AicScratchDir* scratch, int dir) {
    (void)scratch;
    (void)dir;
}

#else

#ifdef __linux__
/* These are part of the interface of the kernel. <linux/openat2.h> is missing on
 * systems with older headers. */
#ifndef SYS_openat2
#define SYS_openat2 437
#endif
#define AIC_RT_RESOLVE_NO_MAGICLINKS UINT64_C(0x02)
#define AIC_RT_RESOLVE_BENEATH UINT64_C(0x08)
typedef struct {
    uint64_t flags;
    uint64_t mode;
    uint64_t resolve;
} AicOpenHow;
#endif

#ifdef __APPLE__
/* Older headers do not have them. `aic_rt_dir_is_guarded` asks the running system. */
#ifndef O_RESOLVE_BENEATH
#define O_RESOLVE_BENEATH 0x00001000
#endif
#ifndef AT_RESOLVE_BENEATH
#define AT_RESOLVE_BENEATH 0x2000
#endif
#ifndef ENOTCAPABLE
#define ENOTCAPABLE 107
#endif
#endif

/* Whether the system refused a name because it leads out of the directory. */
static int aic_rt_dir_is_refusal(int err) {
#if defined(__linux__)
    return err == EXDEV;
#elif defined(ENOTCAPABLE)
    return err == ENOTCAPABLE;
#else
    (void)err;
    return 0;
#endif
}

static int64_t aic_rt_dir_map_errno(int err) {
    return aic_rt_dir_is_refusal(err) ? 2 : aic_rt_fs_map_errno(err);
}

/* `openat` that never leaves `dir`. Returns -1 and sets `errno` when it fails. */
static int aic_rt_dir_openat(int dir, const char* name, int flags, mode_t mode) {
#if defined(__linux__)
    AicOpenHow how = {
        .flags = (uint64_t)(flags | O_CLOEXEC),
        .mode = (flags & O_CREAT) != 0 ? (uint64_t)mode : 0,
        .resolve = AIC_RT_RESOLVE_BENEATH | AIC_RT_RESOLVE_NO_MAGICLINKS,
    };
    /* The kernel says EAGAIN when something in the tree moved while it looked at a `..`. */
    int fd = -1;
    for (int attempt = 0; attempt < 1000; ++attempt) {
        fd = (int)syscall(SYS_openat2, dir, name, &how, sizeof(how));
        if (fd >= 0 || errno != EAGAIN) {
            break;
        }
    }
    return fd;
#elif defined(O_RESOLVE_BENEATH)
    return openat(dir, name, flags | O_RESOLVE_BENEATH | O_CLOEXEC, mode);
#else
    (void)dir;
    (void)name;
    (void)flags;
    (void)mode;
    errno = ENOSYS;
    return -1;
#endif
}

/* Whether something has this name. Needs no right to read it. */
static int aic_rt_dir_has(int dir, const char* name) {
#if defined(__linux__)
    int fd = aic_rt_dir_openat(dir, name, O_PATH, 0);
    if (fd >= 0) {
        close(fd);
    }
    return fd >= 0;
#elif defined(AT_RESOLVE_BENEATH)
    struct stat info;
    return fstatat(dir, name, &info, AT_RESOLVE_BENEATH) == 0;
#else
    (void)dir;
    (void)name;
    errno = ENOSYS;
    return 0;
#endif
}

/* An older system can ignore the flags without an error. So each new directory first
 * tries the name `/`, which leads out of every directory. */
static int aic_rt_dir_is_guarded(int dir) {
    int fd = aic_rt_dir_openat(dir, "/", O_RDONLY | O_DIRECTORY, 0);
    if (fd >= 0) {
        close(fd);
        return 0;
    }
    return aic_rt_dir_is_refusal(errno) && !aic_rt_dir_has(dir, "/") && aic_rt_dir_is_refusal(errno);
}

/* The name as a C string, or NULL for one that no file can have. */
static char* aic_rt_dir_name(const char* ptr, int64_t len) {
    return len > 0 ? aic_rt_fs_copy_name(ptr, len) : NULL;
}

/* Starts an operation in a directory: the caller leaves `out_slot` and frees `out_name`
 * when the result is 0. */
static int64_t aic_rt_dir_begin(
    int64_t handle,
    const char* name_ptr,
    int64_t name_len,
    const char* operation,
    AicFsFileSlot** out_slot,
    char** out_name
) {
    int64_t refused = aic_rt_fs_file_refused(handle, operation);
    if (refused != 0) {
        return refused;
    }
    char* name = aic_rt_dir_name(name_ptr, name_len);
    if (name == NULL) {
        return 4;
    }
    AicFsFileSlot* slot = aic_rt_fs_file_enter(handle);
    if (slot == NULL) {
        free(name);
        return 4;
    }
    *out_slot = slot;
    *out_name = name;
    return 0;
}

static void aic_rt_dir_end(AicFsFileSlot* slot, char* name) {
    free(name);
    (void)aic_rt_fs_file_leave(slot);
}

/* Gives the open file or directory `fd` a handle. */
static int64_t aic_rt_dir_store(int fd, const char* mode, int in_scratch, int64_t* out_handle) {
    FILE* file = fdopen(fd, mode);
    if (file == NULL) {
        int err = errno;
        close(fd);
        return aic_rt_fs_map_errno(err);
    }
    return aic_rt_fs_store_file(file, in_scratch, NULL, out_handle);
}

int64_t aic_rt_fs_dir_open(const char* path_ptr, int64_t path_len, int64_t path_cap, int64_t* out_handle) {
    (void)path_cap;
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    AIC_RT_SANDBOX_BLOCK_FS("open_dir", 2);
    char* path = aic_rt_dir_name(path_ptr, path_len);
    if (path == NULL) {
        return 4;
    }
    int fd = open(path, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    int err = errno;
    free(path);
    if (fd < 0) {
        return aic_rt_fs_map_errno(err);
    }
    if (!aic_rt_dir_is_guarded(fd)) {
        close(fd);
        return 5;
    }
    return aic_rt_dir_store(fd, "rb", 0, out_handle);
}

/* A second handle of the same directory. */
int64_t aic_rt_fs_dir_share(int64_t handle, int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    int64_t refused = aic_rt_fs_file_refused(handle, "read_only");
    if (refused != 0) {
        return refused;
    }
    AicFsFileSlot* slot = aic_rt_fs_file_enter(handle);
    if (slot == NULL) {
        return 4;
    }
    int in_scratch = slot->in_scratch;
    int fd = fcntl(fileno(slot->file), F_DUPFD_CLOEXEC, 0);
    int err = errno;
    (void)aic_rt_fs_file_leave(slot);
    return fd < 0 ? aic_rt_fs_map_errno(err) : aic_rt_dir_store(fd, "rb", in_scratch, out_handle);
}

/* The ways to open a name. `src/codegen/generator_fs_dir.rs` has the same numbers. */
#define AIC_RT_DIR_READ 1
#define AIC_RT_DIR_WRITE 2
#define AIC_RT_DIR_APPEND 3
static const struct {
    const char* operation;
    const char* mode;
    int flags;
} aic_rt_dir_ways[] = {
    {"dir_subdir", "rb", O_RDONLY | O_DIRECTORY},
    {"dir_open_read", "rb", O_RDONLY},
    {"dir_open_write", "wb", O_WRONLY | O_CREAT | O_TRUNC},
    {"dir_open_append", "ab", O_WRONLY | O_CREAT | O_APPEND},
};
#define AIC_RT_DIR_WAYS ((int64_t)(sizeof(aic_rt_dir_ways) / sizeof(aic_rt_dir_ways[0])))

static FILE* aic_rt_dir_open_file(int dir, const char* name, int64_t way) {
    int fd = aic_rt_dir_openat(dir, name, aic_rt_dir_ways[way].flags, 0666);
    if (fd < 0) {
        return NULL;
    }
    FILE* file = fdopen(fd, aic_rt_dir_ways[way].mode);
    if (file == NULL) {
        int err = errno;
        close(fd);
        errno = err;
    }
    return file;
}

int64_t aic_rt_fs_dir_open_at(
    int64_t handle,
    const char* name_ptr,
    int64_t name_len,
    int64_t name_cap,
    int64_t way,
    int64_t* out_handle
) {
    (void)name_cap;
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    if (way < 0 || way >= AIC_RT_DIR_WAYS) {
        return 4;
    }
    AicFsFileSlot* slot = NULL;
    char* name = NULL;
    const char* operation = aic_rt_dir_ways[way].operation;
    int64_t result = aic_rt_dir_begin(handle, name_ptr, name_len, operation, &slot, &name);
    if (result != 0) {
        return result;
    }
    int in_scratch = slot->in_scratch;
    FILE* file = aic_rt_dir_open_file(fileno(slot->file), name, way);
    int err = errno;
    aic_rt_dir_end(slot, name);
    if (file == NULL) {
        return aic_rt_dir_map_errno(err);
    }
    return aic_rt_fs_store_file(file, in_scratch, NULL, out_handle);
}

/*
 * `open_with`: a file for reading and writing, and a file that only its owner can open.
 */

/* What the handle can do. The numbers are those of `std.fs`. */
#define AIC_RT_OPEN_READ_ONLY 0
#define AIC_RT_OPEN_READ_WRITE 1
#define AIC_RT_OPEN_APPEND_ONLY 2

/* What happens with a missing file and an old one. */
#define AIC_RT_OPEN_EXISTING 0
#define AIC_RT_OPEN_CREATE_MISSING 1
#define AIC_RT_OPEN_CREATE_NEW 2
#define AIC_RT_OPEN_CREATE_EMPTY 3

/* `name` is a path when `dir` is negative. */
static int aic_rt_fs_open_name(int dir, const char* name, int flags, mode_t mode) {
    return dir < 0 ? open(name, flags | O_CLOEXEC, mode) : aic_rt_dir_openat(dir, name, flags, mode);
}

static int aic_rt_fs_close_with(int fd, int err) {
    close(fd);
    errno = err;
    return -1;
}

/* A file that is there can be open in another program already, so its permissions are not
 * changed: it has to be private, or it is refused. */
static int aic_rt_fs_open_private(int dir, const char* name, int flags, int64_t create) {
    /* The file can come and go between the two calls. A link to nothing never works. */
    for (int tries = 0; tries < 16; ++tries) {
        if (create != AIC_RT_OPEN_EXISTING) {
            int fd = aic_rt_fs_open_name(dir, name, flags | O_CREAT | O_EXCL, 0600);
            if (fd >= 0) {
                /* A umask can take rights away from the owner too. */
                return fchmod(fd, 0600) == 0 ? fd : aic_rt_fs_close_with(fd, errno);
            }
            if (errno != EEXIST || create == AIC_RT_OPEN_CREATE_NEW) {
                return -1;
            }
        }
        int fd = aic_rt_fs_open_name(dir, name, flags, 0);
        if (fd >= 0) {
            struct stat info;
            if (fstat(fd, &info) != 0) {
                return aic_rt_fs_close_with(fd, errno);
            }
            if (!S_ISREG(info.st_mode) || info.st_uid != geteuid() || (info.st_mode & 077) != 0) {
                return aic_rt_fs_close_with(fd, EACCES);
            }
            if (create == AIC_RT_OPEN_CREATE_EMPTY && ftruncate(fd, 0) != 0) {
                return aic_rt_fs_close_with(fd, errno);
            }
            return fd;
        }
        if (errno != ENOENT || create == AIC_RT_OPEN_EXISTING) {
            return -1;
        }
    }
    return -1;
}

/* Returns -1 and sets `errno` when it fails. */
static int aic_rt_fs_open_way(
    int dir, const char* name, int64_t access, int64_t create, int64_t is_private
) {
    static const int access_flags[] = {O_RDONLY, O_RDWR, O_WRONLY | O_APPEND};
    static const int create_flags[] = {0, O_CREAT, O_CREAT | O_EXCL, O_CREAT | O_TRUNC};
    if (access < AIC_RT_OPEN_READ_ONLY || access > AIC_RT_OPEN_APPEND_ONLY ||
        create < AIC_RT_OPEN_EXISTING || create > AIC_RT_OPEN_CREATE_EMPTY ||
        (access == AIC_RT_OPEN_READ_ONLY && create == AIC_RT_OPEN_CREATE_EMPTY)) {
        errno = EINVAL;
        return -1;
    }
    if (is_private != 0) {
        return aic_rt_fs_open_private(dir, name, access_flags[access], create);
    }
    return aic_rt_fs_open_name(dir, name, access_flags[access] | create_flags[create], 0666);
}

static const char* aic_rt_fs_open_mode(int64_t access) {
    if (access == AIC_RT_OPEN_READ_WRITE) {
        return "r+b";
    }
    return access == AIC_RT_OPEN_APPEND_ONLY ? "ab" : "rb";
}

int64_t aic_rt_fs_open_with(
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    int64_t access,
    int64_t create,
    int64_t is_private,
    int64_t* out_handle
) {
    (void)path_cap;
    *out_handle = 0;
    AIC_RT_SANDBOX_BLOCK_FS("open_with", 2);
    char* path = aic_rt_dir_name(path_ptr, path_len);
    if (path == NULL) {
        return 4;
    }
    int fd = aic_rt_fs_open_way(-1, path, access, create, is_private);
    int err = errno;
    free(path);
    if (fd < 0) {
        return aic_rt_fs_map_errno(err);
    }
    return aic_rt_dir_store(fd, aic_rt_fs_open_mode(access), 0, out_handle);
}

int64_t aic_rt_fs_dir_open_with(
    int64_t handle,
    const char* name_ptr,
    int64_t name_len,
    int64_t name_cap,
    int64_t access,
    int64_t create,
    int64_t is_private,
    int64_t* out_handle
) {
    (void)name_cap;
    *out_handle = 0;
    AicFsFileSlot* slot = NULL;
    char* name = NULL;
    int64_t result = aic_rt_dir_begin(handle, name_ptr, name_len, "dir_open_with", &slot, &name);
    if (result != 0) {
        return result;
    }
    int in_scratch = slot->in_scratch;
    int fd = aic_rt_fs_open_way(fileno(slot->file), name, access, create, is_private);
    int err = errno;
    aic_rt_dir_end(slot, name);
    if (fd < 0) {
        return aic_rt_dir_map_errno(err);
    }
    return aic_rt_dir_store(fd, aic_rt_fs_open_mode(access), in_scratch, out_handle);
}

int64_t aic_rt_fs_dir_read_text(
    int64_t handle,
    const char* name_ptr,
    int64_t name_len,
    int64_t name_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)name_cap;
    AIC_RT_CLEAR_OUT(out_ptr);
    if (out_len != NULL) {
        *out_len = 0;
    }
    AicFsFileSlot* slot = NULL;
    char* name = NULL;
    int64_t result = aic_rt_dir_begin(handle, name_ptr, name_len, "dir_read_text", &slot, &name);
    if (result != 0) {
        return result;
    }
    FILE* file = aic_rt_dir_open_file(fileno(slot->file), name, AIC_RT_DIR_READ);
    int err = errno;
    aic_rt_dir_end(slot, name);
    return file == NULL ? aic_rt_dir_map_errno(err) : aic_rt_fs_read_all(file, out_ptr, out_len);
}

int64_t aic_rt_fs_dir_write_text(
    int64_t handle,
    const char* name_ptr,
    int64_t name_len,
    int64_t name_cap,
    const char* content_ptr,
    int64_t content_len,
    int64_t content_cap,
    int64_t append
) {
    (void)name_cap;
    (void)content_cap;
    if (content_len < 0 || (content_len > 0 && content_ptr == NULL)) {
        return 4;
    }
    AicFsFileSlot* slot = NULL;
    char* name = NULL;
    const char* operation = append != 0 ? "dir_append_text" : "dir_write_text";
    int64_t result = aic_rt_dir_begin(handle, name_ptr, name_len, operation, &slot, &name);
    if (result != 0) {
        return result;
    }
    int64_t way = append != 0 ? AIC_RT_DIR_APPEND : AIC_RT_DIR_WRITE;
    FILE* file = aic_rt_dir_open_file(fileno(slot->file), name, way);
    int err = errno;
    aic_rt_dir_end(slot, name);
    return file == NULL ? aic_rt_dir_map_errno(err) : aic_rt_fs_write_all(file, content_ptr, content_len);
}

int64_t aic_rt_fs_dir_exists(int64_t handle, const char* name_ptr, int64_t name_len, int64_t name_cap) {
    (void)name_cap;
    AicFsFileSlot* slot = NULL;
    char* name = NULL;
    if (aic_rt_dir_begin(handle, name_ptr, name_len, "dir_exists", &slot, &name) != 0) {
        return 0;
    }
    int found = aic_rt_dir_has(fileno(slot->file), name);
    aic_rt_dir_end(slot, name);
    return found;
}

/* A new list of what is in the directory `name`. A shared one would have one position
 * for all threads. */
static DIR* aic_rt_dir_entries(int dir, const char* name) {
    int fd = aic_rt_dir_openat(dir, name, O_RDONLY | O_DIRECTORY, 0);
    if (fd < 0) {
        return NULL;
    }
    DIR* entries = fdopendir(fd);
    if (entries == NULL) {
        int err = errno;
        close(fd);
        errno = err;
    }
    return entries;
}

int64_t aic_rt_fs_dir_list(
    int64_t handle,
    const char* name_ptr,
    int64_t name_len,
    int64_t name_cap,
    char** out_ptr,
    int64_t* out_count
) {
    (void)name_cap;
    AIC_RT_CLEAR_OUT(out_ptr);
    if (out_count != NULL) {
        *out_count = 0;
    }
    AicFsFileSlot* slot = NULL;
    char* name = NULL;
    int64_t result = aic_rt_dir_begin(handle, name_ptr, name_len, "dir_list", &slot, &name);
    if (result != 0) {
        return result;
    }
    DIR* entries = aic_rt_dir_entries(fileno(slot->file), name);
    int err = errno;
    aic_rt_dir_end(slot, name);
    return entries == NULL ? aic_rt_dir_map_errno(err) : aic_rt_fs_list_entries(entries, out_ptr, out_count);
}

/* Opens the directory that has the last part of `name`, and returns this part. It is a
 * plain name there, so a call that has no flag against leaving `dir` cannot leave it.
 * Returns -1 and sets `errno` when it fails. */
static int aic_rt_dir_open_parent(int dir, char* name, const char** out_last) {
    size_t len = strlen(name);
    while (len > 1 && name[len - 1] == '/') {
        name[--len] = '\0';
    }
    const char* parent = ".";
    const char* last = name;
    char* slash = strrchr(name, '/');
    if (slash != NULL) {
        parent = slash == name ? "/" : name;
        last = slash + 1;
        *slash = '\0';
    }
    if (last[0] == '\0' || strcmp(last, ".") == 0 || strcmp(last, "..") == 0) {
        errno = EINVAL;
        return -1;
    }
    *out_last = last;
    return aic_rt_dir_openat(dir, parent, O_RDONLY | O_DIRECTORY, 0);
}

/* Deletes a file, a link or an empty directory, and does not follow a link. */
static int aic_rt_dir_delete_entry(int parent, const char* name) {
    struct stat info;
    if (fstatat(parent, name, &info, AT_SYMLINK_NOFOLLOW) != 0) {
        return -1;
    }
    return unlinkat(parent, name, S_ISDIR(info.st_mode) ? AT_REMOVEDIR : 0);
}

static int aic_rt_dir_create_entry(int parent, const char* name) {
    return mkdirat(parent, name, 0777);
}

/* Makes a directory that only its owner can use. */
static int aic_rt_dir_create_private_entry(int parent, const char* name) {
    if (mkdirat(parent, name, 0700) != 0) {
        return -1;
    }
    struct stat info;
    if (fstatat(parent, name, &info, AT_SYMLINK_NOFOLLOW) == 0 && (info.st_mode & 0777) == 0700) {
        return 0;
    }
    /* A umask can take rights away from the owner too. */
    if (fchmodat(parent, name, 0700, AT_SYMLINK_NOFOLLOW) == 0) {
        return 0;
    }
    int err = errno;
    (void)unlinkat(parent, name, AT_REMOVEDIR);
    errno = err;
    return -1;
}

int64_t aic_rt_fs_mkdir_private(const char* path_ptr, int64_t path_len, int64_t path_cap) {
    (void)path_cap;
    AIC_RT_SANDBOX_BLOCK_FS("mkdir_private", 2);
    char* path = aic_rt_dir_name(path_ptr, path_len);
    if (path == NULL) {
        return 4;
    }
    int err = aic_rt_dir_create_private_entry(AT_FDCWD, path) == 0 ? 0 : errno;
    free(path);
    return err == 0 ? 0 : aic_rt_fs_map_errno(err);
}

static int64_t aic_rt_dir_change(
    int64_t handle,
    const char* name_ptr,
    int64_t name_len,
    const char* operation,
    int (*change)(int parent, const char* name)
) {
    AicFsFileSlot* slot = NULL;
    char* name = NULL;
    int64_t result = aic_rt_dir_begin(handle, name_ptr, name_len, operation, &slot, &name);
    if (result != 0) {
        return result;
    }
    const char* last = NULL;
    int parent = aic_rt_dir_open_parent(fileno(slot->file), name, &last);
    if (parent < 0 || change(parent, last) != 0) {
        result = aic_rt_dir_map_errno(errno);
    }
    if (parent >= 0) {
        close(parent);
    }
    aic_rt_dir_end(slot, name);
    return result;
}

int64_t aic_rt_fs_dir_create(int64_t handle, const char* name_ptr, int64_t name_len, int64_t name_cap) {
    (void)name_cap;
    return aic_rt_dir_change(handle, name_ptr, name_len, "dir_create_dir", aic_rt_dir_create_entry);
}

int64_t aic_rt_fs_dir_create_private(
    int64_t handle, const char* name_ptr, int64_t name_len, int64_t name_cap
) {
    (void)name_cap;
    return aic_rt_dir_change(
        handle, name_ptr, name_len, "dir_create_private_dir", aic_rt_dir_create_private_entry
    );
}

int64_t aic_rt_fs_dir_delete(int64_t handle, const char* name_ptr, int64_t name_len, int64_t name_cap) {
    (void)name_cap;
    return aic_rt_dir_change(handle, name_ptr, name_len, "dir_delete", aic_rt_dir_delete_entry);
}

/* Forces the names in the directory `name` to disk, see aic_rt_fs_sync_dir. */
int64_t aic_rt_fs_dir_sync(int64_t handle, const char* name_ptr, int64_t name_len, int64_t name_cap) {
    (void)name_cap;
    AicFsFileSlot* slot = NULL;
    char* name = NULL;
    int64_t result = aic_rt_dir_begin(handle, name_ptr, name_len, "dir_sync_dir", &slot, &name);
    if (result != 0) {
        return result;
    }
    int fd = aic_rt_dir_openat(fileno(slot->file), name, O_RDONLY | O_DIRECTORY, 0);
    int err = errno;
    aic_rt_dir_end(slot, name);
    if (fd < 0) {
        return aic_rt_dir_map_errno(err);
    }
    err = aic_rt_fs_sync_dir_fd(fd);
    return err == 0 ? 0 : aic_rt_fs_map_errno(err);
}

/* Makes a new, empty directory for temporary files. It goes away with its handle. */
int64_t aic_rt_fs_dir_scratch(int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    /* A test may use it: nothing else is in it. */
    if (!aic_rt_sandbox_allow_fs()) {
        return aic_rt_sandbox_violation("fs", "scratch_dir", 2);
    }
    char* tmp = aic_rt_env_copy_or("TMPDIR", "/tmp");
    const char* pattern = "/aic_scratch_XXXXXX";
    size_t size = strlen(tmp) + strlen(pattern) + 1;
    char* path = (char*)malloc(size);
    snprintf(path, size, "%s%s", tmp, pattern);
    int parent = open(tmp, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    int err = errno;
    aic_rt_sys_free(tmp);
    if (parent < 0) {
        free(path);
        return aic_rt_fs_map_errno(err);
    }
    if (mkdtemp(path) == NULL) {
        err = errno;
        free(path);
        close(parent);
        return aic_rt_fs_map_errno(err);
    }
    AicScratchDir* scratch = (AicScratchDir*)malloc(sizeof(AicScratchDir));
    scratch->parent = parent;
    scratch->name = aic_rt_dir_name(strrchr(path, '/') + 1, (int64_t)strlen(strrchr(path, '/') + 1));
    free(path);

    int fd = openat(parent, scratch->name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    FILE* file = fd >= 0 && aic_rt_dir_is_guarded(fd) ? fdopen(fd, "rb") : NULL;
    if (file == NULL) {
        aic_rt_scratch_remove(scratch, fd);
        if (fd >= 0) {
            close(fd);
        }
        return 5;
    }
    return aic_rt_fs_store_file(file, 1, scratch, out_handle);
}

static int aic_rt_dir_is_dot(const char* name) {
    return strcmp(name, ".") == 0 || strcmp(name, "..") == 0;
}

/* Deletes what is in the directory `name` of `dir`, and moves the directories there that
 * are not empty up into `dir`. Returns whether something changed. */
static int aic_rt_scratch_lift(int dir, const char* name, uint64_t* counter) {
    int fd = openat(dir, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    DIR* entries = fd < 0 ? NULL : fdopendir(fd);
    if (entries == NULL) {
        if (fd >= 0) {
            close(fd);
        }
        return 0;
    }
    int changed = 0;
    struct dirent* entry = NULL;
    while ((entry = readdir(entries)) != NULL) {
        if (aic_rt_dir_is_dot(entry->d_name)) {
            continue;
        }
        if (aic_rt_dir_delete_entry(fd, entry->d_name) == 0) {
            changed = 1;
            continue;
        }
        char lifted[40];
        snprintf(lifted, sizeof(lifted), "aic_lifted_%" PRIu64, (*counter)++);
        if (renameat(fd, entry->d_name, dir, lifted) == 0) {
            changed = 1;
        }
    }
    closedir(entries);
    return changed;
}

/* Deletes the directory with all that is in it. The tree can be deep, and this needs
 * neither a deep stack nor an open file for each level. */
static void aic_rt_scratch_remove(AicScratchDir* scratch, int dir) {
    uint64_t counter = 0;
    int changed = dir >= 0;
    /* The limit is for a thread that writes into the directory without an end. */
    for (int round = 0; changed && round < 100000; ++round) {
        changed = 0;
        DIR* entries = aic_rt_dir_entries(dir, ".");
        struct dirent* entry = NULL;
        while (entries != NULL && (entry = readdir(entries)) != NULL) {
            if (aic_rt_dir_is_dot(entry->d_name)) {
                continue;
            }
            if (aic_rt_dir_delete_entry(dir, entry->d_name) == 0 ||
                aic_rt_scratch_lift(dir, entry->d_name, &counter)) {
                changed = 1;
            }
        }
        if (entries != NULL) {
            closedir(entries);
        }
    }
    (void)unlinkat(scratch->parent, scratch->name, AT_REMOVEDIR);
    close(scratch->parent);
    free(scratch->name);
    free(scratch);
}

#endif
