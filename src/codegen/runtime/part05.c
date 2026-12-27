// Json runtime error codes are aligned with std.json JsonError variant mapping.
#define AIC_RT_JSON_ERR_INVALID_JSON 1L
#define AIC_RT_JSON_ERR_INVALID_TYPE 2L
#define AIC_RT_JSON_ERR_INVALID_NUMBER 4L
#define AIC_RT_JSON_ERR_INVALID_STRING 5L
#define AIC_RT_JSON_ERR_INVALID_INPUT 6L
#define AIC_RT_JSON_ERR_INTERNAL 7L
/* Only from the functions for the types of a program, next to a text. */
#define AIC_RT_JSON_ERR_UNKNOWN_VARIANT 8L

#define AIC_RT_JSON_DEPTH_DEFAULT 128L
#define AIC_RT_JSON_DEPTH_MAX 4096L
#define AIC_RT_JSON_BYTES_DEFAULT (16L * 1024L * 1024L)
#define AIC_RT_JSON_BYTES_MAX (256L * 1024L * 1024L)

static int64_t aic_rt_json_depth_limit = AIC_RT_JSON_DEPTH_DEFAULT;
static int64_t aic_rt_json_bytes_limit = AIC_RT_JSON_BYTES_DEFAULT;
static pthread_once_t aic_rt_json_limits_once = PTHREAD_ONCE_INIT;

static _Thread_local int64_t aic_rt_json_last_error_offset = 0;
static _Thread_local int64_t aic_rt_json_last_error_line = 1;
static _Thread_local int64_t aic_rt_json_last_error_column = 1;

static void aic_rt_json_limits_init(void) {
    aic_rt_json_depth_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_JSON_DEPTH",
        AIC_RT_JSON_DEPTH_DEFAULT,
        1,
        AIC_RT_JSON_DEPTH_MAX
    );
    aic_rt_json_bytes_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_JSON_BYTES",
        AIC_RT_JSON_BYTES_DEFAULT,
        1,
        AIC_RT_JSON_BYTES_MAX
    );
}

/* Each value of a text asks for the limits, and `pthread_once` is a call. */
static _Atomic int aic_rt_json_has_limits = 0;

static void aic_rt_json_limits_ensure(void) {
    if (atomic_load_explicit(&aic_rt_json_has_limits, memory_order_acquire) == 0) {
        (void)pthread_once(&aic_rt_json_limits_once, aic_rt_json_limits_init);
        atomic_store_explicit(&aic_rt_json_has_limits, 1, memory_order_release);
    }
}

/* The generated functions for JSON of recursive types call each other as deep as
 * the value goes, and an `impl Serialize` of the program can call `encode` again.
 * The JSON text has its own limit, which is exact. This one only keeps the calls
 * within the stack: a call for an `impl` does not add a level to the text. */
static _Thread_local int64_t aic_rt_json_calls = 0;

/* Returns the error code when the next call goes too deep. */
int64_t aic_rt_json_enter(void) {
    aic_rt_json_limits_ensure();
    if (aic_rt_json_calls > 2 * aic_rt_json_depth_limit) {
        return AIC_RT_JSON_ERR_INVALID_INPUT;
    }
    aic_rt_json_calls += 1;
    return 0;
}

void aic_rt_json_leave(void) {
    aic_rt_json_calls -= 1;
}

static void aic_rt_json_record_error_location(const char* text, size_t len, size_t offset) {
    if (offset > len) {
        offset = len;
    }
    int64_t line = 1;
    size_t line_start = 0;
    if (text != NULL) {
        const char* newline = NULL;
        while ((newline = memchr(text + line_start, '\n', offset - line_start)) != NULL) {
            line += 1;
            line_start = (size_t)(newline - text) + 1;
        }
    }
    aic_rt_json_last_error_offset = (int64_t)offset;
    aic_rt_json_last_error_line = line;
    aic_rt_json_last_error_column = text == NULL ? 1 : (int64_t)(offset - line_start) + 1;
}

static int aic_rt_json_is_number_continuation(char ch) {
    return ((ch >= '0' && ch <= '9') ||
            ch == '+' ||
            ch == '-' ||
            ch == '.' ||
            (ch >= 'a' && ch <= 'z') ||
            (ch >= 'A' && ch <= 'Z') ||
            ch == '_');
}

/* The first byte from `at` on that is not a plain part of a JSON string: a quote, a
 * backslash or a control byte, and with `only_ascii` also a byte that is not ASCII.
 * It takes 8 bytes at a time. A subtraction sets the highest bit of a byte that is
 * smaller, and only a byte that is found already can change the ones after it. */
static AIC_RT_INLINE size_t aic_rt_json_plain_end(const char* text, size_t len, size_t at, int only_ascii) {
    const uint64_t ones = UINT64_C(0x0101010101010101);
    const uint64_t highest = UINT64_C(0x8080808080808080);
    while (len - at >= sizeof(uint64_t)) {
        uint64_t eight;
        memcpy(&eight, text + at, sizeof(eight));
        uint64_t found = (eight - ones * 0x20) | ((eight ^ (ones * '"')) - ones) | ((eight ^ (ones * '\\')) - ones);
        found = (only_ascii ? found | eight : found & ~eight) & highest;
        if (found != 0) {
            return at + (size_t)(__builtin_ctzll(found) >> 3);
        }
        at += sizeof(eight);
    }
    while (at < len) {
        unsigned char ch = (unsigned char)text[at];
        if (ch == '"' || ch == '\\' || ch < 0x20 || (only_ascii && ch > 0x7F)) {
            break;
        }
        at += 1;
    }
    return at;
}

static int64_t aic_rt_json_parse_string_token_strict(const char* text, size_t len, size_t* pos) {
    if (*pos >= len || text[*pos] != '"') {
        return AIC_RT_JSON_ERR_INVALID_STRING;
    }
    size_t i = *pos + 1;
    while ((i = aic_rt_json_plain_end(text, len, i, 1)) < len) {
        unsigned char ch = (unsigned char)text[i];
        if (ch == '"') {
            *pos = i + 1;
            return 0;
        }
        if (ch < 0x20) {
            return AIC_RT_JSON_ERR_INVALID_STRING;
        }
        if (ch > 0x7F) {
            size_t width = aic_rt_string_utf8_valid_prefix((const unsigned char*)(text + i), len - i);
            if (width == 0) {
                return AIC_RT_JSON_ERR_INVALID_STRING;
            }
            i += width;
        } else {
            i += 1;
            if (i >= len) {
                return AIC_RT_JSON_ERR_INVALID_STRING;
            }
            char esc = text[i];
            switch (esc) {
                case '"':
                case '\\':
                case '/':
                case 'b':
                case 'f':
                case 'n':
                case 'r':
                case 't':
                    i += 1;
                    continue;
                case 'u': {
                    i += 1;
                    unsigned codepoint = 0;
                    for (int h = 0; h < 4; ++h) {
                        if (i >= len) {
                            return AIC_RT_JSON_ERR_INVALID_STRING;
                        }
                        int hv = aic_rt_json_hex_value(text[i]);
                        if (hv < 0) {
                            return AIC_RT_JSON_ERR_INVALID_STRING;
                        }
                        codepoint = (codepoint << 4) | (unsigned)hv;
                        i += 1;
                    }
                    if (codepoint >= 0xD800 && codepoint <= 0xDBFF) {
                        if (i + 6 > len || text[i] != '\\' || text[i + 1] != 'u') {
                            return AIC_RT_JSON_ERR_INVALID_STRING;
                        }
                        i += 2;
                        unsigned low = 0;
                        for (int h = 0; h < 4; ++h) {
                            if (i >= len) {
                                return AIC_RT_JSON_ERR_INVALID_STRING;
                            }
                            int hv = aic_rt_json_hex_value(text[i]);
                            if (hv < 0) {
                                return AIC_RT_JSON_ERR_INVALID_STRING;
                            }
                            low = (low << 4) | (unsigned)hv;
                            i += 1;
                        }
                        if (low < 0xDC00 || low > 0xDFFF) {
                            return AIC_RT_JSON_ERR_INVALID_STRING;
                        }
                    } else if (codepoint >= 0xDC00 && codepoint <= 0xDFFF) {
                        return AIC_RT_JSON_ERR_INVALID_STRING;
                    }
                    if (codepoint > 0x10FFFF) {
                        return AIC_RT_JSON_ERR_INVALID_STRING;
                    }
                    continue;
                }
                default:
                    return AIC_RT_JSON_ERR_INVALID_STRING;
            }
        }
    }
    return AIC_RT_JSON_ERR_INVALID_STRING;
}

static int64_t aic_rt_json_parse_number_token_typed(const char* text, size_t len, size_t* pos) {
    int64_t rc = aic_rt_json_parse_number_token(text, len, pos);
    if (rc != 0) {
        return AIC_RT_JSON_ERR_INVALID_NUMBER;
    }
    if (*pos < len && aic_rt_json_is_number_continuation(text[*pos])) {
        return AIC_RT_JSON_ERR_INVALID_NUMBER;
    }
    return 0;
}

static int64_t aic_rt_json_parse_array(
    const char* text,
    size_t len,
    size_t* pos,
    int depth
) {
    if (*pos >= len || text[*pos] != '[') {
        return AIC_RT_JSON_ERR_INVALID_JSON;
    }
    *pos += 1;
    aic_rt_json_skip_ws(text, len, pos);
    if (*pos < len && text[*pos] == ']') {
        *pos += 1;
        return 0;
    }
    while (*pos < len) {
        int64_t inner_kind = 0;
        int64_t rc = aic_rt_json_parse_value(text, len, pos, &inner_kind, depth + 1);
        if (rc != 0) {
            return rc;
        }
        aic_rt_json_skip_ws(text, len, pos);
        if (*pos >= len) {
            return AIC_RT_JSON_ERR_INVALID_JSON;
        }
        if (text[*pos] == ',') {
            *pos += 1;
            aic_rt_json_skip_ws(text, len, pos);
            continue;
        }
        if (text[*pos] == ']') {
            *pos += 1;
            return 0;
        }
        return AIC_RT_JSON_ERR_INVALID_JSON;
    }
    return AIC_RT_JSON_ERR_INVALID_JSON;
}

static int64_t aic_rt_json_parse_object(
    const char* text,
    size_t len,
    size_t* pos,
    int depth
) {
    if (*pos >= len || text[*pos] != '{') {
        return AIC_RT_JSON_ERR_INVALID_JSON;
    }
    *pos += 1;
    aic_rt_json_skip_ws(text, len, pos);
    if (*pos < len && text[*pos] == '}') {
        *pos += 1;
        return 0;
    }
    while (*pos < len) {
        int64_t key_rc = aic_rt_json_parse_string_token_strict(text, len, pos);
        if (key_rc != 0) {
            return key_rc;
        }
        aic_rt_json_skip_ws(text, len, pos);
        if (*pos >= len || text[*pos] != ':') {
            return AIC_RT_JSON_ERR_INVALID_JSON;
        }
        *pos += 1;
        aic_rt_json_skip_ws(text, len, pos);
        int64_t inner_kind = 0;
        int64_t value_rc = aic_rt_json_parse_value(text, len, pos, &inner_kind, depth + 1);
        if (value_rc != 0) {
            return value_rc;
        }
        aic_rt_json_skip_ws(text, len, pos);
        if (*pos >= len) {
            return AIC_RT_JSON_ERR_INVALID_JSON;
        }
        if (text[*pos] == ',') {
            *pos += 1;
            aic_rt_json_skip_ws(text, len, pos);
            continue;
        }
        if (text[*pos] == '}') {
            *pos += 1;
            return 0;
        }
        return AIC_RT_JSON_ERR_INVALID_JSON;
    }
    return AIC_RT_JSON_ERR_INVALID_JSON;
}

static int64_t aic_rt_json_parse_value(
    const char* text,
    size_t len,
    size_t* pos,
    int64_t* out_kind,
    int depth
) {
    aic_rt_json_limits_ensure();
    if (depth > (int)aic_rt_json_depth_limit) {
        return AIC_RT_JSON_ERR_INVALID_INPUT;
    }
    aic_rt_json_skip_ws(text, len, pos);
    if (*pos >= len) {
        return AIC_RT_JSON_ERR_INVALID_JSON;
    }
    char ch = text[*pos];
    if (ch == 'n') {
        if (*pos + 4 <= len && memcmp(text + *pos, "null", 4) == 0) {
            *pos += 4;
            if (out_kind != NULL) {
                *out_kind = AIC_RT_JSON_KIND_NULL;
            }
            return 0;
        }
        return AIC_RT_JSON_ERR_INVALID_JSON;
    }
    if (ch == 't') {
        if (*pos + 4 <= len && memcmp(text + *pos, "true", 4) == 0) {
            *pos += 4;
            if (out_kind != NULL) {
                *out_kind = AIC_RT_JSON_KIND_BOOL;
            }
            return 0;
        }
        return AIC_RT_JSON_ERR_INVALID_JSON;
    }
    if (ch == 'f') {
        if (*pos + 5 <= len && memcmp(text + *pos, "false", 5) == 0) {
            *pos += 5;
            if (out_kind != NULL) {
                *out_kind = AIC_RT_JSON_KIND_BOOL;
            }
            return 0;
        }
        return AIC_RT_JSON_ERR_INVALID_JSON;
    }
    if (ch == '"') {
        int64_t rc = aic_rt_json_parse_string_token_strict(text, len, pos);
        if (rc != 0) {
            return rc;
        }
        if (out_kind != NULL) {
            *out_kind = AIC_RT_JSON_KIND_STRING;
        }
        return 0;
    }
    if (ch == '[') {
        int64_t rc = aic_rt_json_parse_array(text, len, pos, depth);
        if (rc != 0) {
            return rc;
        }
        if (out_kind != NULL) {
            *out_kind = AIC_RT_JSON_KIND_ARRAY;
        }
        return 0;
    }
    if (ch == '{') {
        int64_t rc = aic_rt_json_parse_object(text, len, pos, depth);
        if (rc != 0) {
            return rc;
        }
        if (out_kind != NULL) {
            *out_kind = AIC_RT_JSON_KIND_OBJECT;
        }
        return 0;
    }
    if (ch == '-' || (ch >= '0' && ch <= '9')) {
        int64_t rc = aic_rt_json_parse_number_token_typed(text, len, pos);
        if (rc != 0) {
            return rc;
        }
        if (out_kind != NULL) {
            *out_kind = AIC_RT_JSON_KIND_NUMBER;
        }
        return 0;
    }
    return AIC_RT_JSON_ERR_INVALID_JSON;
}

static int64_t aic_rt_json_validate_document(const char* text, size_t len, int64_t* out_kind) {
    aic_rt_json_limits_ensure();
    if (len > (size_t)aic_rt_json_bytes_limit) {
        aic_rt_json_record_error_location(text, len, len);
        return AIC_RT_JSON_ERR_INVALID_INPUT;
    }
    size_t pos = 0;
    int64_t kind = AIC_RT_JSON_KIND_NULL;
    int64_t rc = aic_rt_json_parse_value(text, len, &pos, &kind, 0);
    if (rc != 0) {
        aic_rt_json_record_error_location(text, len, pos);
        return rc;
    }
    size_t parse_end = pos;
    aic_rt_json_skip_ws(text, len, &pos);
    if (pos != len) {
        int64_t tail_rc = AIC_RT_JSON_ERR_INVALID_JSON;
        if (kind == AIC_RT_JSON_KIND_NUMBER &&
            parse_end < len &&
            !aic_rt_json_is_space(text[parse_end]) &&
            aic_rt_json_is_number_continuation(text[parse_end])) {
            tail_rc = AIC_RT_JSON_ERR_INVALID_NUMBER;
        }
        aic_rt_json_record_error_location(text, len, parse_end);
        return tail_rc;
    }
    if (out_kind != NULL) {
        *out_kind = kind;
    }
    aic_rt_json_record_error_location(text, len, pos);
    return 0;
}

static int64_t aic_rt_json_decode_string_token(
    const char* text,
    size_t len,
    size_t* pos,
    char** out_ptr,
    size_t* out_len
) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (*pos >= len || text[*pos] != '"') {
        return AIC_RT_JSON_ERR_INVALID_STRING;
    }
    size_t start = *pos + 1;
    size_t end = aic_rt_json_plain_end(text, len, start, 1);
    if (end < len && text[end] == '"') {
        /* Without an escape sequence it is a part of the text. */
        char* plain = aic_rt_copy_bytes(text + start, end - start);
        if (out_ptr != NULL) {
            *out_ptr = plain;
        } else {
            free(plain);
        }
        if (out_len != NULL) {
            *out_len = end - start;
        }
        *pos = end + 1;
        return 0;
    }
    end = *pos;
    int64_t validate_rc = aic_rt_json_parse_string_token_strict(text, len, &end);
    if (validate_rc != 0) {
        return AIC_RT_JSON_ERR_INVALID_STRING;
    }
    /* An escape sequence is longer than its character, so the token is long enough. */
    size_t room = end - start;
    char* out = (char*)malloc(room);
    size_t out_pos = 0;
    *pos += 1;
    while (*pos < len) {
        char ch = text[*pos];
        *pos += 1;
        if (ch == '"') {
            out[out_pos] = '\0';
            out = (char*)realloc(out, out_pos + 1);
            if (out_ptr != NULL) {
                *out_ptr = out;
            } else {
                free(out);
            }
            if (out_len != NULL) {
                *out_len = out_pos;
            }
            return 0;
        }
        if ((unsigned char)ch < 0x20) {
            free(out);
            return AIC_RT_JSON_ERR_INVALID_STRING;
        }
        if (ch != '\\') {
            out[out_pos++] = ch;
            continue;
        }
        if (*pos >= len) {
            free(out);
            return AIC_RT_JSON_ERR_INVALID_STRING;
        }
        char esc = text[*pos];
        *pos += 1;
        switch (esc) {
            case '"':
            case '\\':
            case '/':
                out[out_pos++] = esc;
                break;
            case 'b':
                out[out_pos++] = '\b';
                break;
            case 'f':
                out[out_pos++] = '\f';
                break;
            case 'n':
                out[out_pos++] = '\n';
                break;
            case 'r':
                out[out_pos++] = '\r';
                break;
            case 't':
                out[out_pos++] = '\t';
                break;
            case 'u': {
                unsigned codepoint = 0;
                for (int i = 0; i < 4; ++i) {
                    if (*pos >= len) {
                        free(out);
                        return AIC_RT_JSON_ERR_INVALID_STRING;
                    }
                    int hv = aic_rt_json_hex_value(text[*pos]);
                    if (hv < 0) {
                        free(out);
                        return AIC_RT_JSON_ERR_INVALID_STRING;
                    }
                    codepoint = (codepoint << 4) | (unsigned)hv;
                    *pos += 1;
                }
                if (codepoint >= 0xD800 && codepoint <= 0xDBFF) {
                    if (*pos + 6 > len || text[*pos] != '\\' || text[*pos + 1] != 'u') {
                        free(out);
                        return AIC_RT_JSON_ERR_INVALID_STRING;
                    }
                    *pos += 2;
                    unsigned low = 0;
                    for (int i = 0; i < 4; ++i) {
                        int hv = aic_rt_json_hex_value(text[*pos]);
                        if (hv < 0) {
                            free(out);
                            return AIC_RT_JSON_ERR_INVALID_STRING;
                        }
                        low = (low << 4) | (unsigned)hv;
                        *pos += 1;
                    }
                    if (low < 0xDC00 || low > 0xDFFF) {
                        free(out);
                        return AIC_RT_JSON_ERR_INVALID_STRING;
                    }
                    codepoint = 0x10000 + (((codepoint - 0xD800) << 10) | (low - 0xDC00));
                } else if (codepoint >= 0xDC00 && codepoint <= 0xDFFF) {
                    free(out);
                    return AIC_RT_JSON_ERR_INVALID_STRING;
                }
                if (!aic_rt_json_append_utf8(out, room, &out_pos, codepoint)) {
                    free(out);
                    return AIC_RT_JSON_ERR_INTERNAL;
                }
                break;
            }
            default:
                free(out);
                return AIC_RT_JSON_ERR_INVALID_STRING;
        }
    }
    free(out);
    return AIC_RT_JSON_ERR_INVALID_STRING;
}

/* Writes the escape sequence of a byte that a JSON string cannot have. Returns its length. */
static size_t aic_rt_json_escape_byte(unsigned char ch, char out[6]) {
    /* Without a zero byte at the end, see aic_rt_base64_digits. */
    static const char from[7] = "\"\\\b\f\n\r\t";
    static const char to[7] = "\"\\bfnrt";
    out[0] = '\\';
    const char* known = memchr(from, ch, sizeof(from));
    if (known != NULL) {
        out[1] = to[known - from];
        return 2;
    }
    memcpy(out + 1, "u00", 3);
    for (int at = 4; at < 6; at++) {
        int digit = at == 4 ? ch >> 4 : ch & 0x0F;
        out[at] = (char)(digit < 10 ? '0' + digit : 'a' + digit - 10);
    }
    return 6;
}

/* Writes a text as a JSON string into `out`, unless that is NULL. Returns the length. */
static size_t aic_rt_json_write_string(const char* src, size_t len, char* out) {
    char escape[6];
    size_t pos = 1;
    size_t start = 0;
    while (start < len) {
        size_t end = aic_rt_json_plain_end(src, len, start, 0);
        if (out != NULL && end > start) {
            memcpy(out + pos, src + start, end - start);
        }
        pos += end - start;
        if (end < len) {
            size_t width = aic_rt_json_escape_byte((unsigned char)src[end], escape);
            if (out != NULL) {
                memcpy(out + pos, escape, width);
            }
            pos += width;
        }
        start = end + 1;
    }
    if (out != NULL) {
        out[0] = '"';
        out[pos] = '"';
    }
    return pos + 1;
}

static void aic_rt_json_escape_string(
    const char* src,
    size_t len,
    char** out_ptr,
    int64_t* out_len
) {
    size_t total = aic_rt_json_write_string(src, len, NULL);
    char* out = (char*)malloc(total + 1);
    (void)aic_rt_json_write_string(src, len, out);
    out[total] = '\0';
    aic_rt_write_text_out(out_ptr, out_len, out, total);
}

static void aic_rt_json_free_entries(AicJsonObjectEntry* entries, size_t count) {
    if (entries == NULL) {
        return;
    }
    for (size_t i = 0; i < count; ++i) {
        free(entries[i].key);
        if (entries[i].value_owned && entries[i].value_ptr != NULL) {
            free((void*)entries[i].value_ptr);
        }
    }
    free(entries);
}

static int aic_rt_json_entry_cmp(const void* left, const void* right) {
    const AicJsonObjectEntry* a = (const AicJsonObjectEntry*)left;
    const AicJsonObjectEntry* b = (const AicJsonObjectEntry*)right;
    size_t shared = a->key_len < b->key_len ? a->key_len : b->key_len;
    int order = memcmp(a->key, b->key, shared);
    if (order != 0) {
        return order;
    }
    return a->key_len < b->key_len ? -1 : a->key_len > b->key_len;
}

static int aic_rt_json_entry_ptr_cmp(const void* left, const void* right) {
    return aic_rt_json_entry_cmp(
        *(const AicJsonObjectEntry* const*)left,
        *(const AicJsonObjectEntry* const*)right
    );
}

/* Whether two of the entries have the same key. */
static int aic_rt_json_has_repeated_key(const AicJsonObjectEntry* entries, size_t count) {
    if (count < 2) {
        return 0;
    }
    const AicJsonObjectEntry** sorted =
        (const AicJsonObjectEntry**)malloc(count * sizeof(AicJsonObjectEntry*));
    for (size_t i = 0; i < count; ++i) {
        sorted[i] = &entries[i];
    }
    qsort(sorted, count, sizeof(AicJsonObjectEntry*), aic_rt_json_entry_ptr_cmp);
    int is_repeated = 0;
    for (size_t i = 1; i < count && !is_repeated; ++i) {
        is_repeated = aic_rt_json_entry_cmp(sorted[i - 1], sorted[i]) == 0;
    }
    free(sorted);
    return is_repeated;
}

/* The entry with `key`, or NULL. */
static AicJsonObjectEntry* aic_rt_json_find_entry(
    AicJsonObjectEntry* entries,
    size_t count,
    const char* key,
    size_t key_len
) {
    for (size_t i = 0; i < count; ++i) {
        if (entries[i].key_len == key_len && memcmp(entries[i].key, key, key_len) == 0) {
            return &entries[i];
        }
    }
    return NULL;
}

static void aic_rt_json_push_entry(
    AicJsonObjectEntry** entries,
    size_t* count,
    size_t* cap,
    AicJsonObjectEntry entry
) {
    if (*count == *cap) {
        size_t next_cap = *cap == 0 ? 4 : *cap * 2;
        *entries =
            (AicJsonObjectEntry*)realloc(*entries, next_cap * sizeof(AicJsonObjectEntry));
        *cap = next_cap;
    }
    (*entries)[*count] = entry;
    *count += 1;
}

/* The entries of the object in `text`, in the order of the text. Their values
 * point into `text`. Which value of a repeated key counts is not defined in
 * JSON, and other readers take the first or the last one, so an object with
 * such a key is an error (`InvalidInput`). */
static int64_t aic_rt_json_collect_object_entries(
    const char* text,
    size_t len,
    AicJsonObjectEntry** out_entries,
    size_t* out_count
) {
    if (out_entries != NULL) {
        *out_entries = NULL;
    }
    if (out_count != NULL) {
        *out_count = 0;
    }

    size_t pos = 0;
    aic_rt_json_skip_ws(text, len, &pos);
    if (pos >= len || text[pos] != '{') {
        return 1;
    }
    pos += 1;
    aic_rt_json_skip_ws(text, len, &pos);

    AicJsonObjectEntry* entries = NULL;
    size_t count = 0;
    size_t cap = 0;

    if (pos < len && text[pos] == '}') {
        pos += 1;
        aic_rt_json_skip_ws(text, len, &pos);
        if (pos != len) {
            return 1;
        }
        if (out_entries != NULL) {
            *out_entries = entries;
        }
        if (out_count != NULL) {
            *out_count = count;
        }
        return 0;
    }

    while (pos < len) {
        char* key = NULL;
        size_t key_len = 0;
        int64_t key_rc = aic_rt_json_decode_string_token(text, len, &pos, &key, &key_len);
        if (key_rc != 0) {
            free(key);
            aic_rt_json_free_entries(entries, count);
            return key_rc;
        }
        aic_rt_json_skip_ws(text, len, &pos);
        if (pos >= len || text[pos] != ':') {
            free(key);
            aic_rt_json_free_entries(entries, count);
            return 1;
        }
        pos += 1;
        aic_rt_json_skip_ws(text, len, &pos);

        size_t value_start = pos;
        int64_t value_kind = 0;
        int64_t value_rc = aic_rt_json_parse_value(text, len, &pos, &value_kind, 1);
        if (value_rc != 0) {
            free(key);
            aic_rt_json_free_entries(entries, count);
            return value_rc;
        }
        size_t value_end = pos;

        AicJsonObjectEntry entry = {
            key, key_len, text + value_start, value_end - value_start, value_kind, 0
        };
        aic_rt_json_push_entry(&entries, &count, &cap, entry);

        aic_rt_json_skip_ws(text, len, &pos);
        if (pos >= len) {
            aic_rt_json_free_entries(entries, count);
            return 1;
        }
        if (text[pos] == ',') {
            pos += 1;
            aic_rt_json_skip_ws(text, len, &pos);
            continue;
        }
        if (text[pos] == '}') {
            pos += 1;
            aic_rt_json_skip_ws(text, len, &pos);
            if (pos != len) {
                aic_rt_json_free_entries(entries, count);
                return 1;
            }
            if (aic_rt_json_has_repeated_key(entries, count)) {
                aic_rt_json_free_entries(entries, count);
                return AIC_RT_JSON_ERR_INVALID_INPUT;
            }
            if (out_entries != NULL) {
                *out_entries = entries;
            } else {
                aic_rt_json_free_entries(entries, count);
            }
            if (out_count != NULL) {
                *out_count = count;
            }
            return 0;
        }
        aic_rt_json_free_entries(entries, count);
        return 1;
    }

    aic_rt_json_free_entries(entries, count);
    return 1;
}

static int aic_rt_json_trim_bounds(const char* text, size_t len, size_t* out_start, size_t* out_end) {
    size_t start = 0;
    size_t end = len;
    while (start < end && aic_rt_json_is_space(text[start])) {
        start += 1;
    }
    while (end > start && aic_rt_json_is_space(text[end - 1])) {
        end -= 1;
    }
    if (out_start != NULL) {
        *out_start = start;
    }
    if (out_end != NULL) {
        *out_end = end;
    }
    return start < end;
}

int64_t aic_rt_json_parse(
    const char* text_ptr,
    int64_t text_len,
    int64_t text_cap,
    char** out_ptr,
    int64_t* out_len,
    int64_t* out_kind
) {
    (void)text_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (out_kind != NULL) {
        *out_kind = AIC_RT_JSON_KIND_NULL;
    }
    if (text_len < 0 || (text_len > 0 && text_ptr == NULL)) {
        return 6;
    }
    int64_t kind = AIC_RT_JSON_KIND_NULL;
    int64_t parse_rc = aic_rt_json_validate_document(text_ptr, (size_t)text_len, &kind);
    if (parse_rc != 0) {
        return parse_rc;
    }
    char* out = aic_rt_copy_bytes(text_ptr, (size_t)text_len);
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        *out_len = text_len;
    }
    if (out_kind != NULL) {
        *out_kind = kind;
    }
    return 0;
}

int64_t aic_rt_json_stringify(
    const char* raw_ptr,
    int64_t raw_len,
    int64_t raw_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)raw_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (raw_len < 0 || (raw_len > 0 && raw_ptr == NULL)) {
        return 6;
    }
    int64_t parse_rc = aic_rt_json_validate_document(raw_ptr, (size_t)raw_len, NULL);
    if (parse_rc != 0) {
        return parse_rc;
    }
    char* out = aic_rt_copy_bytes(raw_ptr, (size_t)raw_len);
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

int64_t aic_rt_json_encode_int(int64_t value, char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    aic_rt_string_i128_to_string(value, 0, out_ptr, out_len);
    return 0;
}

int64_t aic_rt_json_encode_float(double value, char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (!isfinite(value)) {
        return 4;
    }
    char text[AIC_RT_FLOAT_TEXT_MAX];
    size_t len = aic_rt_float_text(value, 0, text);
    char* out = aic_rt_copy_bytes(text, len);
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)len;
    }
    return 0;
}

int64_t aic_rt_json_encode_bool(int64_t value, char** out_ptr, int64_t* out_len) {
    if (value != 0) {
        char* out_true = aic_rt_copy_bytes("true", 4);
        if (out_ptr != NULL) {
            *out_ptr = out_true;
        } else {
            free(out_true);
        }
        if (out_len != NULL) {
            *out_len = 4;
        }
        return 0;
    }
    char* out_false = aic_rt_copy_bytes("false", 5);
    if (out_ptr != NULL) {
        *out_ptr = out_false;
    } else {
        free(out_false);
    }
    if (out_len != NULL) {
        *out_len = 5;
    }
    return 0;
}

int64_t aic_rt_json_encode_string(
    const char* value_ptr,
    int64_t value_len,
    int64_t value_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)value_cap;
    if (value_len < 0 || (value_len > 0 && value_ptr == NULL)) {
        if (out_ptr != NULL) {
            *out_ptr = NULL;
        }
        if (out_len != NULL) {
            *out_len = 0;
        }
        return 6;
    }
    aic_rt_json_escape_string(value_ptr, (size_t)value_len, out_ptr, out_len);
    return 0;
}

int64_t aic_rt_json_encode_null(char** out_ptr, int64_t* out_len) {
    char* out = aic_rt_copy_bytes("null", 4);
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        *out_len = 4;
    }
    return 0;
}

int64_t aic_rt_json_decode_int(
    const char* raw_ptr,
    int64_t raw_len,
    int64_t raw_cap,
    int64_t* out_value
) {
    (void)raw_cap;
    if (out_value != NULL) {
        *out_value = 0;
    }
    if (raw_len < 0 || (raw_len > 0 && raw_ptr == NULL)) {
        return 6;
    }
    int64_t kind = AIC_RT_JSON_KIND_NULL;
    int64_t parse_rc = aic_rt_json_validate_document(raw_ptr, (size_t)raw_len, &kind);
    if (parse_rc != 0) {
        return parse_rc;
    }
    if (kind != AIC_RT_JSON_KIND_NUMBER) {
        return 2;
    }
    size_t start = 0;
    size_t end = 0;
    if (!aic_rt_json_trim_bounds(raw_ptr, (size_t)raw_len, &start, &end)) {
        return 4;
    }
    for (size_t i = start; i < end; ++i) {
        char ch = raw_ptr[i];
        if (ch == '.' || ch == 'e' || ch == 'E') {
            return 4;
        }
    }
    char* number = aic_rt_copy_bytes(raw_ptr + start, end - start);
    errno = 0;
    char* tail = NULL;
    long long parsed = strtoll(number, &tail, 10);
    if (errno == ERANGE || tail == number || (tail != NULL && *tail != '\0')) {
        free(number);
        return 4;
    }
    if (parsed < INT64_MIN || parsed > INT64_MAX) {
        free(number);
        return 4;
    }
    if (out_value != NULL) {
        *out_value = (int64_t)parsed;
    }
    free(number);
    return 0;
}

int64_t aic_rt_json_decode_float(
    const char* raw_ptr,
    int64_t raw_len,
    int64_t raw_cap,
    double* out_value
) {
    (void)raw_cap;
    if (out_value != NULL) {
        *out_value = 0.0;
    }
    if (raw_len < 0 || (raw_len > 0 && raw_ptr == NULL)) {
        return 6;
    }
    int64_t kind = AIC_RT_JSON_KIND_NULL;
    int64_t parse_rc = aic_rt_json_validate_document(raw_ptr, (size_t)raw_len, &kind);
    if (parse_rc != 0) {
        return parse_rc;
    }
    if (kind != AIC_RT_JSON_KIND_NUMBER) {
        return 2;
    }
    size_t start = 0;
    size_t end = 0;
    if (!aic_rt_json_trim_bounds(raw_ptr, (size_t)raw_len, &start, &end)) {
        return 4;
    }
    char* number = aic_rt_copy_bytes(raw_ptr + start, end - start);
    char* tail = NULL;
    double parsed = strtod(number, &tail);
    if (tail == number || (tail != NULL && *tail != '\0')) {
        free(number);
        return 4;
    }
    /* A number that is too small for a normal one is still a number. */
    if (!isfinite(parsed)) {
        free(number);
        return 4;
    }
    if (out_value != NULL) {
        *out_value = parsed;
    }
    free(number);
    return 0;
}

int64_t aic_rt_json_decode_bool(
    const char* raw_ptr,
    int64_t raw_len,
    int64_t raw_cap,
    int64_t* out_value
) {
    (void)raw_cap;
    if (out_value != NULL) {
        *out_value = 0;
    }
    if (raw_len < 0 || (raw_len > 0 && raw_ptr == NULL)) {
        return 6;
    }
    int64_t kind = AIC_RT_JSON_KIND_NULL;
    int64_t parse_rc = aic_rt_json_validate_document(raw_ptr, (size_t)raw_len, &kind);
    if (parse_rc != 0) {
        return parse_rc;
    }
    if (kind != AIC_RT_JSON_KIND_BOOL) {
        return 2;
    }
    size_t start = 0;
    size_t end = 0;
    if (!aic_rt_json_trim_bounds(raw_ptr, (size_t)raw_len, &start, &end)) {
        return 1;
    }
    size_t n = end - start;
    if (n == 4 && memcmp(raw_ptr + start, "true", 4) == 0) {
        if (out_value != NULL) {
            *out_value = 1;
        }
        return 0;
    }
    if (n == 5 && memcmp(raw_ptr + start, "false", 5) == 0) {
        if (out_value != NULL) {
            *out_value = 0;
        }
        return 0;
    }
    return 1;
}

int64_t aic_rt_json_decode_string(
    const char* raw_ptr,
    int64_t raw_len,
    int64_t raw_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)raw_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (raw_len < 0 || (raw_len > 0 && raw_ptr == NULL)) {
        return 6;
    }
    int64_t kind = AIC_RT_JSON_KIND_NULL;
    int64_t parse_rc = aic_rt_json_validate_document(raw_ptr, (size_t)raw_len, &kind);
    if (parse_rc != 0) {
        return parse_rc;
    }
    if (kind != AIC_RT_JSON_KIND_STRING) {
        return 2;
    }
    size_t start = 0;
    size_t end = 0;
    if (!aic_rt_json_trim_bounds(raw_ptr, (size_t)raw_len, &start, &end)) {
        return 5;
    }
    size_t pos = start;
    char* decoded = NULL;
    size_t decoded_len = 0;
    int64_t decode_rc =
        aic_rt_json_decode_string_token(raw_ptr, end, &pos, &decoded, &decoded_len);
    if (decode_rc != 0 || pos != end) {
        free(decoded);
        return decode_rc == 7 ? 7 : 5;
    }
    if (out_ptr != NULL) {
        *out_ptr = decoded;
    } else {
        free(decoded);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)decoded_len;
    }
    return 0;
}

int64_t aic_rt_json_object_empty(char** out_ptr, int64_t* out_len) {
    char* out = aic_rt_copy_bytes("{}", 2);
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        *out_len = 2;
    }
    return 0;
}

int64_t aic_rt_json_object_set(
    const char* object_ptr,
    int64_t object_len,
    int64_t object_cap,
    const char* key_ptr,
    int64_t key_len,
    int64_t key_cap,
    const char* value_ptr,
    int64_t value_len,
    int64_t value_cap,
    char** out_ptr,
    int64_t* out_len,
    int64_t* out_kind
) {
    (void)object_cap;
    (void)key_cap;
    (void)value_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (out_kind != NULL) {
        *out_kind = AIC_RT_JSON_KIND_NULL;
    }
    if (object_len < 0 || (object_len > 0 && object_ptr == NULL) ||
        key_len < 0 || (key_len > 0 && key_ptr == NULL) ||
        value_len < 0 || (value_len > 0 && value_ptr == NULL)) {
        return 6;
    }

    int64_t object_kind = AIC_RT_JSON_KIND_NULL;
    int64_t object_rc = aic_rt_json_validate_document(object_ptr, (size_t)object_len, &object_kind);
    if (object_rc != 0) {
        return object_rc;
    }
    if (object_kind != AIC_RT_JSON_KIND_OBJECT) {
        return 2;
    }
    int64_t value_kind = AIC_RT_JSON_KIND_NULL;
    int64_t value_rc = aic_rt_json_validate_document(value_ptr, (size_t)value_len, &value_kind);
    if (value_rc != 0) {
        return value_rc;
    }

    char* object_copy = aic_rt_copy_bytes(object_ptr, (size_t)object_len);
    char* key_copy = aic_rt_copy_bytes(key_ptr, (size_t)key_len);
    char* value_copy = aic_rt_copy_bytes(value_ptr, (size_t)value_len);

    AicJsonObjectEntry* entries = NULL;
    size_t count = 0;
    int64_t collect_rc =
        aic_rt_json_collect_object_entries(object_copy, (size_t)object_len, &entries, &count);
    if (collect_rc != 0) {
        free(object_copy);
        free(key_copy);
        free(value_copy);
        aic_rt_json_free_entries(entries, count);
        return collect_rc;
    }

    size_t cap = count;
    AicJsonObjectEntry entry = {
        key_copy, (size_t)key_len, value_copy, (size_t)value_len, value_kind, 1
    };
    AicJsonObjectEntry* existing =
        aic_rt_json_find_entry(entries, count, key_copy, (size_t)key_len);
    if (existing != NULL) {
        /* Its value is a part of `object_copy`. */
        free(existing->key);
        *existing = entry;
    } else {
        aic_rt_json_push_entry(&entries, &count, &cap, entry);
    }

    qsort(entries, count, sizeof(AicJsonObjectEntry), aic_rt_json_entry_cmp);

    char** key_json = NULL;
    int64_t* key_json_len = NULL;
    if (count > 0) {
        key_json = (char**)calloc(count, sizeof(char*));
        key_json_len = (int64_t*)calloc(count, sizeof(int64_t));
    }

    size_t total_len = 2;
    for (size_t i = 0; i < count; ++i) {
        aic_rt_json_escape_string(
            entries[i].key,
            entries[i].key_len,
            &key_json[i],
            &key_json_len[i]
        );
        if (count > 0) {
            total_len += (size_t)key_json_len[i] + 1 + entries[i].value_len;
            if (i + 1 < count) {
                total_len += 1;
            }
        }
    }

    char* out = (char*)malloc(total_len + 1);

    size_t pos = 0;
    out[pos++] = '{';
    for (size_t i = 0; i < count; ++i) {
        if (i > 0) {
            out[pos++] = ',';
        }
        memcpy(out + pos, key_json[i], (size_t)key_json_len[i]);
        pos += (size_t)key_json_len[i];
        out[pos++] = ':';
        if (entries[i].value_len > 0) {
            memcpy(out + pos, entries[i].value_ptr, entries[i].value_len);
            pos += entries[i].value_len;
        }
    }
    out[pos++] = '}';
    out[pos] = '\0';

    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)pos;
    }
    if (out_kind != NULL) {
        *out_kind = AIC_RT_JSON_KIND_OBJECT;
    }

    free(object_copy);
    for (size_t i = 0; i < count; ++i) {
        free(key_json[i]);
    }
    free(key_json);
    free(key_json_len);
    aic_rt_json_free_entries(entries, count);
    return 0;
}

int64_t aic_rt_json_object_get(
    const char* object_ptr,
    int64_t object_len,
    int64_t object_cap,
    const char* key_ptr,
    int64_t key_len,
    int64_t key_cap,
    char** out_ptr,
    int64_t* out_len,
    int64_t* out_kind,
    int64_t* out_found
) {
    (void)object_cap;
    (void)key_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (out_kind != NULL) {
        *out_kind = AIC_RT_JSON_KIND_NULL;
    }
    if (out_found != NULL) {
        *out_found = 0;
    }
    if (object_len < 0 || (object_len > 0 && object_ptr == NULL) ||
        key_len < 0 || (key_len > 0 && key_ptr == NULL)) {
        return 6;
    }

    int64_t object_kind = AIC_RT_JSON_KIND_NULL;
    int64_t object_rc = aic_rt_json_validate_document(object_ptr, (size_t)object_len, &object_kind);
    if (object_rc != 0) {
        return object_rc;
    }
    if (object_kind != AIC_RT_JSON_KIND_OBJECT) {
        return 2;
    }

    char* object_copy = aic_rt_copy_bytes(object_ptr, (size_t)object_len);
    char* key_copy = aic_rt_copy_bytes(key_ptr, (size_t)key_len);

    AicJsonObjectEntry* entries = NULL;
    size_t count = 0;
    int64_t collect_rc =
        aic_rt_json_collect_object_entries(object_copy, (size_t)object_len, &entries, &count);
    if (collect_rc != 0) {
        free(object_copy);
        free(key_copy);
        aic_rt_json_free_entries(entries, count);
        return collect_rc;
    }

    AicJsonObjectEntry* entry =
        aic_rt_json_find_entry(entries, count, key_copy, (size_t)key_len);
    if (entry != NULL) {
        char* out = aic_rt_copy_bytes(entry->value_ptr, entry->value_len);
        if (out_ptr != NULL) {
            *out_ptr = out;
        } else {
            free(out);
        }
        if (out_len != NULL) {
            *out_len = (int64_t)entry->value_len;
        }
        if (out_kind != NULL) {
            *out_kind = entry->value_kind;
        }
        if (out_found != NULL) {
            *out_found = 1;
        }
    }

    free(object_copy);
    free(key_copy);
    aic_rt_json_free_entries(entries, count);
    return 0;
}

/* The keys of an object, or the JSON texts of its values, in the order of the
 * text, as the elements of a `Vec[String]`. */
static int64_t aic_rt_json_object_parts(
    const char* object_ptr,
    int64_t object_len,
    int wants_values,
    char** out_items,
    int64_t* out_count
) {
    *out_items = NULL;
    *out_count = 0;
    if (object_len < 0 || (object_len > 0 && object_ptr == NULL)) {
        return AIC_RT_JSON_ERR_INVALID_INPUT;
    }
    int64_t kind = AIC_RT_JSON_KIND_NULL;
    int64_t rc = aic_rt_json_validate_document(object_ptr, (size_t)object_len, &kind);
    if (rc != 0) {
        return rc;
    }
    if (kind != AIC_RT_JSON_KIND_OBJECT) {
        return AIC_RT_JSON_ERR_INVALID_TYPE;
    }
    AicJsonObjectEntry* entries = NULL;
    size_t count = 0;
    rc = aic_rt_json_collect_object_entries(object_ptr, (size_t)object_len, &entries, &count);
    if (rc != 0) {
        return rc;
    }
    if (count > 0) {
        AicString* items = (AicString*)malloc(count * sizeof(AicString));
        for (size_t i = 0; i < count; ++i) {
            AicJsonObjectEntry* entry = &entries[i];
            if (wants_values) {
                items[i].ptr = aic_rt_copy_bytes(entry->value_ptr, entry->value_len);
                items[i].len = (int64_t)entry->value_len;
            } else {
                items[i].ptr = entry->key;
                items[i].len = (int64_t)entry->key_len;
                entry->key = NULL;
            }
            items[i].cap = items[i].len;
        }
        *out_items = (char*)items;
        *out_count = (int64_t)count;
    }
    aic_rt_json_free_entries(entries, count);
    return 0;
}

int64_t aic_rt_json_object_keys(
    const char* object_ptr,
    int64_t object_len,
    int64_t object_cap,
    char** out_items,
    int64_t* out_count
) {
    (void)object_cap;
    return aic_rt_json_object_parts(object_ptr, object_len, 0, out_items, out_count);
}

int64_t aic_rt_json_object_value_texts(
    const char* object_ptr,
    int64_t object_len,
    int64_t object_cap,
    char** out_items,
    int64_t* out_count
) {
    (void)object_cap;
    return aic_rt_json_object_parts(object_ptr, object_len, 1, out_items, out_count);
}

/*
 * JSON of the types of a program. The generated code knows the parts of a type. To
 * write a value, it adds them to one text (`AicRtText`). To read one, it has the
 * whole text checked first, and then asks for the parts, which point into it.
 */

typedef struct {
    const char* ptr;
    int64_t len;
} AicJsonSlice;

/* After the last item of an array or the last entry of an object. */
#define AIC_RT_JSON_END (-1L)

int64_t aic_rt_json_text_float(void* text, double value, int64_t is_single) {
    if (!isfinite(value)) {
        return AIC_RT_JSON_ERR_INVALID_NUMBER;
    }
    aic_rt_text_add_float(text, value, is_single);
    return 0;
}

void aic_rt_json_text_string(void* raw, const char* ptr, int64_t len) {
    AicRtText* text = (AicRtText*)raw;
    size_t n = aic_rt_string_slice_valid(ptr, len) ? (size_t)len : 0;
    size_t total = n + 2;
    if (aic_rt_json_plain_end(ptr, n, 0, 0) < n) {
        total = aic_rt_json_write_string(ptr, n, NULL);
    }
    char* out = aic_rt_text_room(text, (int64_t)total);
    if (total == n + 2) {
        out[0] = '"';
        if (n > 0) {
            memcpy(out + 1, ptr, n);
        }
        out[n + 1] = '"';
    } else {
        (void)aic_rt_json_write_string(ptr, n, out);
    }
    text->len += (int64_t)total;
}

/* Adds the text of a `JsonValue`. A program can put any text into one. */
int64_t aic_rt_json_text_value(void* text, const char* ptr, int64_t len) {
    if (!aic_rt_string_slice_valid(ptr, len)) {
        return AIC_RT_JSON_ERR_INVALID_INPUT;
    }
    int64_t kind = AIC_RT_JSON_KIND_NULL;
    int64_t rc = aic_rt_json_validate_document(ptr, (size_t)len, &kind);
    if (rc == 0) {
        aic_rt_text_add(text, ptr, len);
    }
    return rc;
}

/* Leaves the text as a `String`, if it is within the limits for JSON. */
int64_t aic_rt_json_text_finish(void* raw, int64_t* out_kind) {
    AicRtText* text = (AicRtText*)raw;
    int64_t rc = aic_rt_json_validate_document(text->data, (size_t)text->len, out_kind);
    if (rc == 0) {
        aic_rt_text_finish(raw);
    }
    return rc;
}

/* Checks a whole text. The other functions below expect a part of such a text. */
int64_t aic_rt_json_document(
    const char* text,
    int64_t len,
    const char** out_ptr,
    int64_t* out_len
) {
    *out_ptr = NULL;
    *out_len = 0;
    if (!aic_rt_string_slice_valid(text, len)) {
        return AIC_RT_JSON_ERR_INVALID_INPUT;
    }
    int64_t rc = aic_rt_json_validate_document(text, (size_t)len, NULL);
    if (rc != 0) {
        return rc;
    }
    size_t start = 0;
    size_t end = 0;
    if (!aic_rt_json_trim_bounds(text, (size_t)len, &start, &end)) {
        return AIC_RT_JSON_ERR_INVALID_JSON;
    }
    *out_ptr = text + start;
    *out_len = (int64_t)(end - start);
    return 0;
}

/* The end of the string whose first quote is at `pos`, in a text that was checked before. */
static AIC_RT_INLINE size_t aic_rt_json_string_end(const char* text, size_t len, size_t pos) {
    pos = aic_rt_json_plain_end(text, len, pos + 1, 0);
    while (pos < len && text[pos] != '"') {
        /* A backslash and the byte after it, which can be a quote. */
        pos = len - pos > 2 ? aic_rt_json_plain_end(text, len, pos + 2, 0) : len;
    }
    return pos < len ? pos + 1 : len;
}

/* The end of the value at `pos`, in a text that was checked before. */
static size_t aic_rt_json_value_end(const char* text, size_t len, size_t pos) {
    if (pos >= len) {
        return len;
    }
    if (text[pos] == '"') {
        return aic_rt_json_string_end(text, len, pos);
    }
    if (text[pos] != '{' && text[pos] != '[') {
        while (pos < len && text[pos] != ',' && text[pos] != '}' && text[pos] != ']'
            && !aic_rt_json_is_space(text[pos])) {
            pos += 1;
        }
        return pos;
    }
    size_t depth = 0;
    while (pos < len) {
        char ch = text[pos];
        if (ch == '"') {
            pos = aic_rt_json_string_end(text, len, pos);
            continue;
        }
        pos += 1;
        /* `[` and `{` differ in this bit only, and so do `]` and `}`. */
        ch |= 0x20;
        if (ch == '{') {
            depth += 1;
        } else if (ch == '}') {
            depth -= 1;
            if (depth == 0) {
                return pos;
            }
        }
    }
    return len;
}

static int64_t aic_rt_json_kind_of(char first) {
    switch (first) {
        case '{':
            return AIC_RT_JSON_KIND_OBJECT;
        case '[':
            return AIC_RT_JSON_KIND_ARRAY;
        case '"':
            return AIC_RT_JSON_KIND_STRING;
        case 't':
        case 'f':
            return AIC_RT_JSON_KIND_BOOL;
        case 'n':
            return AIC_RT_JSON_KIND_NULL;
        default:
            return AIC_RT_JSON_KIND_NUMBER;
    }
}

/* Finds the values for `names` in one walk over the object, and returns 1. Returns 0 when
 * a key has an escape sequence or a letter that is not ASCII, when a name occurs twice, or
 * when two keys are not in `names`: these two can be equal, and that is an error. */
static int aic_rt_json_fields_in_order(
    const char* text,
    size_t len,
    const AicJsonSlice* names,
    int64_t count,
    AicJsonSlice* out_values
) {
    int64_t next = 0;
    int has_unknown = 0;
    size_t pos = 1;
    aic_rt_json_skip_ws(text, len, &pos);
    while (pos < len && text[pos] == '"') {
        const char* key = text + pos + 1;
        size_t key_end = aic_rt_json_plain_end(text, len, pos + 1, 1);
        if (key_end >= len || text[key_end] != '"') {
            return 0;
        }
        size_t key_len = key_end - pos - 1;
        pos = key_end + 1;
        aic_rt_json_skip_ws(text, len, &pos);
        pos += 1;
        aic_rt_json_skip_ws(text, len, &pos);
        size_t start = pos;
        pos = aic_rt_json_value_end(text, len, pos);

        /* Most texts have the order of the type. */
        int64_t tries = 0;
        while (tries < count
            && ((size_t)names[next].len != key_len || memcmp(names[next].ptr, key, key_len) != 0)) {
            next = next + 1 == count ? 0 : next + 1;
            tries += 1;
        }
        if (tries == count) {
            if (has_unknown) {
                return 0;
            }
            has_unknown = 1;
        } else {
            if (out_values[next].ptr != NULL) {
                return 0;
            }
            out_values[next].ptr = text + start;
            out_values[next].len = (int64_t)(pos - start);
            next = next + 1 == count ? 0 : next + 1;
        }

        aic_rt_json_skip_ws(text, len, &pos);
        if (pos >= len || text[pos] != ',') {
            break;
        }
        pos += 1;
        aic_rt_json_skip_ws(text, len, &pos);
    }
    return 1;
}

/* Finds the values for `names` in an object. A name that is not there gets NULL. */
int64_t aic_rt_json_fields(
    const char* text,
    int64_t len,
    const AicJsonSlice* names,
    int64_t count,
    AicJsonSlice* out_values
) {
    for (int64_t i = 0; i < count; ++i) {
        out_values[i].ptr = NULL;
        out_values[i].len = 0;
    }
    if (len <= 0 || text[0] != '{') {
        return AIC_RT_JSON_ERR_INVALID_TYPE;
    }
    if (aic_rt_json_fields_in_order(text, (size_t)len, names, count, out_values)) {
        return 0;
    }
    AicJsonObjectEntry* entries = NULL;
    size_t entry_count = 0;
    int64_t rc = aic_rt_json_collect_object_entries(text, (size_t)len, &entries, &entry_count);
    if (rc != 0) {
        return rc;
    }
    for (int64_t i = 0; i < count; ++i) {
        const AicJsonObjectEntry* entry =
            aic_rt_json_find_entry(entries, entry_count, names[i].ptr, (size_t)names[i].len);
        out_values[i].ptr = entry == NULL ? NULL : entry->value_ptr;
        out_values[i].len = entry == NULL ? 0 : (int64_t)entry->value_len;
    }
    aic_rt_json_free_entries(entries, entry_count);
    return 0;
}

/* Moves from the start of a list, or from the end of an item, to the next item. */
static int64_t aic_rt_json_next_start(const char* text, int64_t len, char open, size_t* pos) {
    size_t n = len < 0 ? 0 : (size_t)len;
    if (*pos == 0 && (n == 0 || text[0] != open)) {
        return AIC_RT_JSON_ERR_INVALID_TYPE;
    }
    int is_first = *pos == 0;
    *pos += is_first ? 1 : 0;
    aic_rt_json_skip_ws(text, n, pos);
    if (*pos >= n || text[*pos] == (open == '[' ? ']' : '}')) {
        return AIC_RT_JSON_END;
    }
    if (!is_first) {
        *pos += 1;
        aic_rt_json_skip_ws(text, n, pos);
    }
    return 0;
}

static void aic_rt_json_next_value(
    const char* text,
    int64_t len,
    size_t pos,
    int64_t* cursor,
    const char** out_ptr,
    int64_t* out_len
) {
    size_t end = aic_rt_json_value_end(text, (size_t)len, pos);
    *out_ptr = text + pos;
    *out_len = (int64_t)(end - pos);
    *cursor = (int64_t)end;
}

/* The next item of an array. `cursor` starts as 0. */
int64_t aic_rt_json_next_item(
    const char* text,
    int64_t len,
    int64_t* cursor,
    const char** out_ptr,
    int64_t* out_len
) {
    size_t pos = (size_t)*cursor;
    int64_t rc = aic_rt_json_next_start(text, len, '[', &pos);
    if (rc == 0) {
        aic_rt_json_next_value(text, len, pos, cursor, out_ptr, out_len);
    }
    return rc;
}

/* The next entry of an object. The caller owns the key. */
int64_t aic_rt_json_next_entry(
    const char* text,
    int64_t len,
    int64_t* cursor,
    AicString* out_key,
    const char** out_ptr,
    int64_t* out_len
) {
    size_t pos = (size_t)*cursor;
    int64_t rc = aic_rt_json_next_start(text, len, '{', &pos);
    if (rc != 0) {
        return rc;
    }
    char* key = NULL;
    size_t key_len = 0;
    rc = aic_rt_json_decode_string_token(text, (size_t)len, &pos, &key, &key_len);
    if (rc != 0) {
        free(key);
        return rc;
    }
    out_key->ptr = key;
    out_key->len = (int64_t)key_len;
    out_key->cap = (int64_t)key_len;
    aic_rt_json_skip_ws(text, (size_t)len, &pos);
    pos += 1;
    aic_rt_json_skip_ws(text, (size_t)len, &pos);
    aic_rt_json_next_value(text, len, pos, cursor, out_ptr, out_len);
    return 0;
}

int64_t aic_rt_json_read_null(const char* text, int64_t len) {
    return len > 0 && text[0] == 'n' ? 0 : AIC_RT_JSON_ERR_INVALID_TYPE;
}

int64_t aic_rt_json_read_bool(const char* text, int64_t len, unsigned char* out) {
    if (len <= 0 || (text[0] != 't' && text[0] != 'f')) {
        return AIC_RT_JSON_ERR_INVALID_TYPE;
    }
    *out = text[0] == 't';
    return 0;
}

/* Reads an integer of `bits` bits. */
int64_t aic_rt_json_read_int(
    const char* text,
    int64_t len,
    void* out,
    int64_t bits,
    int64_t is_unsigned
) {
    int64_t at = len > 0 && text[0] == '-' ? 1 : 0;
    int is_negative = at == 1;
    if (at >= len || text[at] < '0' || text[at] > '9') {
        return AIC_RT_JSON_ERR_INVALID_TYPE;
    }
    /* 18 digits fit into 64 bits, and a division of 128 bits for each digit is slow. */
    uint64_t start = 0;
    for (int64_t end = len - at > 18 ? at + 18 : len; at < end; ++at) {
        if (text[at] < '0' || text[at] > '9') {
            return AIC_RT_JSON_ERR_INVALID_NUMBER;
        }
        start = start * 10 + (uint64_t)(text[at] - '0');
    }
    const unsigned __int128 all = ~(unsigned __int128)0;
    unsigned __int128 size = start;
    int is_large = 0;
    for (; at < len; ++at) {
        if (text[at] < '0' || text[at] > '9') {
            return AIC_RT_JSON_ERR_INVALID_NUMBER;
        }
        unsigned digit = (unsigned)(text[at] - '0');
        is_large = is_large || size > (all - digit) / 10;
        size = size * 10 + digit;
    }
    unsigned __int128 half = (unsigned __int128)1 << (bits - 1);
    unsigned __int128 max = is_unsigned ? (is_negative ? 0 : half - 1 + half)
                                        : (is_negative ? half : half - 1);
    if (is_large || size > max) {
        /* An `Int` that does not fit into a smaller type has the wrong type. */
        unsigned __int128 int_max = ((unsigned __int128)1 << 63) - (is_negative ? 0 : 1);
        return is_large || size > int_max ? AIC_RT_JSON_ERR_INVALID_NUMBER
                                          : AIC_RT_JSON_ERR_INVALID_TYPE;
    }
    unsigned __int128 value = is_negative ? (unsigned __int128)0 - size : size;
    memcpy(out, &value, (size_t)(bits / 8));
    return 0;
}

/* A `Char` is its code point. */
int64_t aic_rt_json_read_char(const char* text, int64_t len, int32_t* out) {
    int64_t code = 0;
    int64_t rc = aic_rt_json_read_int(text, len, &code, 64, 0);
    if (rc != 0) {
        return rc;
    }
    int value = 0;
    if (!aic_rt_char_int_to_char(code, &value)) {
        return AIC_RT_JSON_ERR_INVALID_TYPE;
    }
    *out = (int32_t)value;
    return 0;
}

int64_t aic_rt_json_read_float(const char* text, int64_t len, void* out, int64_t bits) {
    double value = 0.0;
    if (len <= 0 || !aic_rt_float_from_short(text, (size_t)len, &value)) {
        int64_t rc = aic_rt_json_decode_float(text, len, len, &value);
        if (rc != 0) {
            return rc;
        }
    }
    if (bits == 64) {
        memcpy(out, &value, sizeof(value));
        return 0;
    }
    float narrow = (float)value;
    if (!isfinite(narrow)) {
        return AIC_RT_JSON_ERR_INVALID_NUMBER;
    }
    memcpy(out, &narrow, sizeof(narrow));
    return 0;
}

int64_t aic_rt_json_read_string(const char* text, int64_t len, AicString* out) {
    if (len <= 0 || text[0] != '"') {
        return AIC_RT_JSON_ERR_INVALID_TYPE;
    }
    size_t pos = 0;
    char* decoded = NULL;
    size_t decoded_len = 0;
    int64_t rc = aic_rt_json_decode_string_token(text, (size_t)len, &pos, &decoded, &decoded_len);
    if (rc != 0) {
        free(decoded);
        return rc;
    }
    out->ptr = decoded;
    out->len = (int64_t)decoded_len;
    out->cap = (int64_t)decoded_len;
    return 0;
}

/* The parts of a `JsonValue` for this part of the text. */
void aic_rt_json_read_value(const char* text, int64_t len, AicString* out_raw, int64_t* out_kind) {
    *out_kind = len > 0 ? aic_rt_json_kind_of(text[0]) : AIC_RT_JSON_KIND_NULL;
    out_raw->ptr = aic_rt_copy_bytes(text, (size_t)len);
    out_raw->len = len;
    out_raw->cap = len;
}

/* The longest part of an unknown name that goes into the text of the error. */
#define AIC_RT_JSON_NAME_SHOWN 64

/* `unknown variant 'Cirle', expected 'Circle' or 'Square'` */
static AicString aic_rt_json_unknown_variant(
    const char* name,
    size_t len,
    const AicJsonSlice* names,
    int64_t count
) {
    AicRtText text = {NULL, 0, 0};
    size_t shown = len;
    if (len > AIC_RT_JSON_NAME_SHOWN) {
        shown = AIC_RT_JSON_NAME_SHOWN;
        while (shown > 0 && ((unsigned char)name[shown] & 0xC0) == 0x80) {
            shown -= 1;
        }
    }
    const char* parts[2] = {"unknown variant '", shown < len ? "...'" : "'"};
    aic_rt_text_add(&text, parts[0], (int64_t)strlen(parts[0]));
    aic_rt_text_add(&text, name, (int64_t)shown);
    aic_rt_text_add(&text, parts[1], (int64_t)strlen(parts[1]));
    for (int64_t i = 0; i < count; ++i) {
        const char* before = i > 0 ? (count == 2 ? " or '" : ", '")
                                   : (count > 2 ? ", expected one of '" : ", expected '");
        aic_rt_text_add(&text, before, (int64_t)strlen(before));
        aic_rt_text_add(&text, names[i].ptr, names[i].len);
        aic_rt_text_add(&text, "'", 1);
    }
    aic_rt_text_finish(&text);
    AicString result = {text.data, text.len, text.cap};
    return result;
}

/* The number of the variant that a tag names. A tag can be the number too, which
 * is what older programs wrote. For an unknown name the caller gets the text of
 * the error, which it owns. */
int64_t aic_rt_json_read_variant(
    const char* text,
    int64_t len,
    const AicJsonSlice* names,
    int64_t count,
    int64_t* out_index,
    AicString* out_unknown
) {
    if (len <= 0 || text[0] != '"') {
        int64_t rc = aic_rt_json_read_int(text, len, out_index, 64, 0);
        if (rc == 0 && (*out_index < 0 || *out_index >= count)) {
            *out_index = 0;
            return AIC_RT_JSON_ERR_INVALID_TYPE;
        }
        return rc;
    }
    AicString name = {NULL, 0, 0};
    int64_t rc = aic_rt_json_read_string(text, len, &name);
    if (rc != 0) {
        return rc;
    }
    rc = AIC_RT_JSON_ERR_UNKNOWN_VARIANT;
    for (int64_t i = 0; i < count && rc != 0; ++i) {
        if (names[i].len == name.len && memcmp(names[i].ptr, name.ptr, (size_t)name.len) == 0) {
            *out_index = i;
            rc = 0;
        }
    }
    if (rc != 0) {
        *out_unknown = aic_rt_json_unknown_variant(name.ptr, (size_t)name.len, names, count);
    }
    free((void*)(uintptr_t)name.ptr);
    return rc;
}

#define AIC_RT_REGEX_FLAG_CASE_INSENSITIVE 1L
#define AIC_RT_REGEX_FLAG_MULTILINE 2L
#define AIC_RT_REGEX_FLAG_DOT_MATCHES_NEWLINE 4L
#define AIC_RT_REGEX_SUPPORTED_FLAGS \
    (AIC_RT_REGEX_FLAG_CASE_INSENSITIVE | AIC_RT_REGEX_FLAG_MULTILINE | AIC_RT_REGEX_FLAG_DOT_MATCHES_NEWLINE)

static int64_t aic_rt_regex_validate_flags(int64_t flags) {
    if (flags < 0) {
        return 2;  // InvalidInput
    }
    if ((flags & ~AIC_RT_REGEX_SUPPORTED_FLAGS) != 0) {
        return 2;  // InvalidInput
    }
    if ((flags & AIC_RT_REGEX_FLAG_MULTILINE) != 0 &&
        (flags & AIC_RT_REGEX_FLAG_DOT_MATCHES_NEWLINE) != 0) {
        return 4;  // UnsupportedFeature
    }
    return 0;
}

#ifdef _WIN32
int64_t aic_rt_regex_compile(const char* pattern_ptr, int64_t pattern_len, int64_t pattern_cap, int64_t flags) {
    (void)pattern_ptr;
    (void)pattern_len;
    (void)pattern_cap;
    (void)flags;
    return 4;
}

int64_t aic_rt_regex_is_match(
    const char* pattern_ptr,
    int64_t pattern_len,
    int64_t pattern_cap,
    int64_t flags,
    const char* text_ptr,
    int64_t text_len,
    int64_t text_cap,
    int64_t* out_is_match
) {
    (void)pattern_ptr;
    (void)pattern_len;
    (void)pattern_cap;
    (void)flags;
    (void)text_ptr;
    (void)text_len;
    (void)text_cap;
    if (out_is_match != NULL) {
        *out_is_match = 0;
    }
    return 4;
}

int64_t aic_rt_regex_find(
    const char* pattern_ptr,
    int64_t pattern_len,
    int64_t pattern_cap,
    int64_t flags,
    const char* text_ptr,
    int64_t text_len,
    int64_t text_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)pattern_ptr;
    (void)pattern_len;
    (void)pattern_cap;
    (void)flags;
    (void)text_ptr;
    (void)text_len;
    (void)text_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    return 4;
}

int64_t aic_rt_regex_captures(
    const char* pattern_ptr,
    int64_t pattern_len,
    int64_t pattern_cap,
    int64_t flags,
    const char* text_ptr,
    int64_t text_len,
    int64_t text_cap,
    int64_t after,
    char** out_full_ptr,
    int64_t* out_full_len,
    char** out_groups_ptr,
    int64_t* out_group_count,
    int64_t* out_start,
    int64_t* out_end,
    int64_t* out_found
) {
    (void)pattern_ptr;
    (void)pattern_len;
    (void)pattern_cap;
    (void)flags;
    (void)text_ptr;
    (void)text_len;
    (void)text_cap;
    (void)after;
    if (out_full_ptr != NULL) {
        *out_full_ptr = NULL;
    }
    if (out_full_len != NULL) {
        *out_full_len = 0;
    }
    if (out_groups_ptr != NULL) {
        *out_groups_ptr = NULL;
    }
    if (out_group_count != NULL) {
        *out_group_count = 0;
    }
    if (out_start != NULL) {
        *out_start = 0;
    }
    if (out_end != NULL) {
        *out_end = 0;
    }
    if (out_found != NULL) {
        *out_found = 0;
    }
    return 4;
}

int64_t aic_rt_regex_replace(
    const char* pattern_ptr,
    int64_t pattern_len,
    int64_t pattern_cap,
    int64_t flags,
    const char* text_ptr,
    int64_t text_len,
    int64_t text_cap,
    const char* replacement_ptr,
    int64_t replacement_len,
    int64_t replacement_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)pattern_ptr;
    (void)pattern_len;
    (void)pattern_cap;
    (void)flags;
    (void)text_ptr;
    (void)text_len;
    (void)text_cap;
    (void)replacement_ptr;
    (void)replacement_len;
    (void)replacement_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    return 4;
}
#else
/* A pattern or a text as a C string. NULL for one with a zero byte: `regcomp` stops there, and
 * on macOS `$` matches in front of it also when `regexec` knows the length. */
static char* aic_rt_regex_copy(const char* ptr, int64_t len) {
    return aic_rt_fs_copy_name(ptr, len);
}

/* The functions of the system take a text as single bytes in the locale "C", which a program
 * starts with. Then `.` is a part of a character, and `[é]` is one of two bytes. */
static locale_t aic_rt_regex_utf8 = (locale_t)0;
static pthread_once_t aic_rt_regex_utf8_once = PTHREAD_ONCE_INIT;

static void aic_rt_regex_utf8_init(void) {
    static const char* const names[] = {"C.UTF-8", "UTF-8", "en_US.UTF-8"};
    for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); ++i) {
        aic_rt_regex_utf8 = newlocale(LC_CTYPE_MASK, names[i], (locale_t)0);
        if (aic_rt_regex_utf8 != (locale_t)0) {
            return;
        }
    }
}

/* Selects UTF-8 for this thread and returns the locale to go back to. */
static locale_t aic_rt_regex_use_utf8(void) {
    pthread_once(&aic_rt_regex_utf8_once, aic_rt_regex_utf8_init);
    /* Without such a locale nothing changes: (locale_t)0 only asks for the present one. */
    return uselocale(aic_rt_regex_utf8);
}

static int aic_rt_regex_compile_utf8(regex_t* compiled, const char* pattern, int options) {
    locale_t before = aic_rt_regex_use_utf8();
    int rc = regcomp(compiled, pattern, options);
    uselocale(before);
    return rc;
}

static int aic_rt_regex_exec_utf8(
    const regex_t* compiled,
    const char* text,
    size_t match_count,
    regmatch_t* matches,
    int options
) {
    locale_t before = aic_rt_regex_use_utf8();
    int rc = regexec(compiled, text, match_count, matches, options);
    uselocale(before);
    return rc;
}

static int64_t aic_rt_regex_map_compile_error(int err) {
    switch (err) {
#ifdef REG_ESPACE
        case REG_ESPACE:
            return 5;  // TooComplex
#endif
        default:
            return 1;  // InvalidPattern
    }
}

static int64_t aic_rt_regex_map_exec_error(int err) {
    switch (err) {
#ifdef REG_NOMATCH
        case REG_NOMATCH:
            return 3;  // NoMatch
#endif
#ifdef REG_ESPACE
        case REG_ESPACE:
            return 5;  // TooComplex
#endif
#ifdef REG_ILLSEQ
        case REG_ILLSEQ:
            return 2;  // InvalidInput
#endif
        default:
            return 6;  // Internal
    }
}

static int64_t aic_rt_regex_compile_pattern(
    const char* pattern_ptr,
    int64_t pattern_len,
    int64_t pattern_cap,
    int64_t flags,
    regex_t* out_regex
) {
    (void)pattern_cap;
    if (out_regex == NULL) {
        return 6;
    }
    int64_t flag_check = aic_rt_regex_validate_flags(flags);
    if (flag_check != 0) {
        return flag_check;
    }
    if (pattern_len < 0 || (pattern_len > 0 && pattern_ptr == NULL)) {
        return 2;
    }
    char* pattern = aic_rt_regex_copy(pattern_ptr, pattern_len);
    if (pattern == NULL) {
        return 2;
    }

    int cflags = REG_EXTENDED;
    if ((flags & AIC_RT_REGEX_FLAG_CASE_INSENSITIVE) != 0) {
        cflags |= REG_ICASE;
    }
    if ((flags & AIC_RT_REGEX_FLAG_MULTILINE) != 0) {
        cflags |= REG_NEWLINE;
    }

    int rc = aic_rt_regex_compile_utf8(out_regex, pattern, cflags);
    free(pattern);
    if (rc != 0) {
        return aic_rt_regex_map_compile_error(rc);
    }
    return 0;
}

int64_t aic_rt_regex_compile(const char* pattern_ptr, int64_t pattern_len, int64_t pattern_cap, int64_t flags) {
    regex_t compiled;
    int64_t err = aic_rt_regex_compile_pattern(pattern_ptr, pattern_len, pattern_cap, flags, &compiled);
    if (err != 0) {
        return err;
    }
    regfree(&compiled);
    return 0;
}

int64_t aic_rt_regex_is_match(
    const char* pattern_ptr,
    int64_t pattern_len,
    int64_t pattern_cap,
    int64_t flags,
    const char* text_ptr,
    int64_t text_len,
    int64_t text_cap,
    int64_t* out_is_match
) {
    (void)text_cap;
    if (out_is_match != NULL) {
        *out_is_match = 0;
    }
    if (text_len < 0 || (text_len > 0 && text_ptr == NULL)) {
        return 2;
    }
    regex_t compiled;
    int64_t err = aic_rt_regex_compile_pattern(pattern_ptr, pattern_len, pattern_cap, flags, &compiled);
    if (err != 0) {
        return err;
    }

    char* text = aic_rt_regex_copy(text_ptr, text_len);
    if (text == NULL) {
        regfree(&compiled);
        return 2;
    }
    int rc = aic_rt_regex_exec_utf8(&compiled, text, 0, NULL, 0);
    free(text);
    regfree(&compiled);
#ifdef REG_NOMATCH
    if (rc == REG_NOMATCH) {
        if (out_is_match != NULL) {
            *out_is_match = 0;
        }
        return 0;
    }
#endif
    if (rc != 0) {
        return aic_rt_regex_map_exec_error(rc);
    }
    if (out_is_match != NULL) {
        *out_is_match = 1;
    }
    return 0;
}

int64_t aic_rt_regex_find(
    const char* pattern_ptr,
    int64_t pattern_len,
    int64_t pattern_cap,
    int64_t flags,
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
    if (text_len < 0 || (text_len > 0 && text_ptr == NULL)) {
        return 2;
    }
    regex_t compiled;
    int64_t err = aic_rt_regex_compile_pattern(pattern_ptr, pattern_len, pattern_cap, flags, &compiled);
    if (err != 0) {
        return err;
    }

    char* text = aic_rt_regex_copy(text_ptr, text_len);
    if (text == NULL) {
        regfree(&compiled);
        return 2;
    }
    regmatch_t match;
    int rc = aic_rt_regex_exec_utf8(&compiled, text, 1, &match, 0);
    if (rc != 0) {
        free(text);
        regfree(&compiled);
        return aic_rt_regex_map_exec_error(rc);
    }
    if (match.rm_so < 0 || match.rm_eo < match.rm_so) {
        free(text);
        regfree(&compiled);
        return 6;
    }

    size_t start = (size_t)match.rm_so;
    size_t end = (size_t)match.rm_eo;
    char* out = aic_rt_copy_bytes(text + start, end - start);
    free(text);
    regfree(&compiled);
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)(end - start);
    }
    return 0;
}

/* The first match in `text` from the byte `start`. The offsets count from the start of the text,
 * and `^` does not match at `start` only because the search begins there. */
static int aic_rt_regex_search(
    const regex_t* compiled,
    int64_t flags,
    const char* text,
    size_t text_len,
    size_t start,
    size_t match_count,
    regmatch_t* matches
) {
    int after_line_end =
        (flags & AIC_RT_REGEX_FLAG_MULTILINE) != 0 && start > 0 && text[start - 1] == '\n';
    int options = start > 0 && !after_line_end ? REG_NOTBOL : 0;
#ifdef REG_STARTEND
    /* The system can look at the bytes in front of `start`, for example for `\b`. */
    matches[0].rm_so = (regoff_t)start;
    matches[0].rm_eo = (regoff_t)text_len;
    return aic_rt_regex_exec_utf8(compiled, text, match_count, matches, options | REG_STARTEND);
#else
    (void)text_len;
    int rc = aic_rt_regex_exec_utf8(compiled, text + start, match_count, matches, options);
    for (size_t i = 0; rc == 0 && i < match_count; ++i) {
        if (matches[i].rm_so >= 0) {
            matches[i].rm_so += (regoff_t)start;
            matches[i].rm_eo += (regoff_t)start;
        }
    }
    return rc;
#endif
}

/* The first match, or with `after` >= 0 the next one after a match that ended at this byte. */
int64_t aic_rt_regex_captures(
    const char* pattern_ptr,
    int64_t pattern_len,
    int64_t pattern_cap,
    int64_t flags,
    const char* text_ptr,
    int64_t text_len,
    int64_t text_cap,
    int64_t after,
    char** out_full_ptr,
    int64_t* out_full_len,
    char** out_groups_ptr,
    int64_t* out_group_count,
    int64_t* out_start,
    int64_t* out_end,
    int64_t* out_found
) {
    (void)text_cap;
    if (out_full_ptr != NULL) {
        *out_full_ptr = NULL;
    }
    if (out_full_len != NULL) {
        *out_full_len = 0;
    }
    if (out_groups_ptr != NULL) {
        *out_groups_ptr = NULL;
    }
    if (out_group_count != NULL) {
        *out_group_count = 0;
    }
    if (out_start != NULL) {
        *out_start = 0;
    }
    if (out_end != NULL) {
        *out_end = 0;
    }
    if (out_found != NULL) {
        *out_found = 0;
    }
    if (text_len < 0 || (text_len > 0 && text_ptr == NULL) || after > text_len) {
        return 2;
    }

    regex_t compiled;
    int64_t err = aic_rt_regex_compile_pattern(pattern_ptr, pattern_len, pattern_cap, flags, &compiled);
    if (err != 0) {
        return err;
    }

    char* text = aic_rt_regex_copy(text_ptr, text_len);
    if (text == NULL) {
        regfree(&compiled);
        return 2;
    }

    size_t raw_match_count = (size_t)compiled.re_nsub + 1;
    if (raw_match_count == 0 || raw_match_count > (size_t)INT64_MAX) {
        free(text);
        regfree(&compiled);
        return 5;
    }
    regmatch_t* matches = (regmatch_t*)calloc(raw_match_count, sizeof(regmatch_t));

    size_t start = after > 0 ? (size_t)after : 0;
    int rc = aic_rt_regex_search(
        &compiled, flags, text, (size_t)text_len, start, raw_match_count, matches);
    if (rc == 0 && matches[0].rm_so == matches[0].rm_eo && (int64_t)matches[0].rm_eo == after) {
        /* An empty match directly after the last match is not a match of its own. */
        rc = REG_NOMATCH;
        if (start < (size_t)text_len) {
            do {
                start += 1;
            } while (((unsigned char)text[start] & 0xC0u) == 0x80u);
            rc = aic_rt_regex_search(
                &compiled, flags, text, (size_t)text_len, start, raw_match_count, matches);
        }
    }
#ifdef REG_NOMATCH
    if (rc == REG_NOMATCH) {
        free(matches);
        free(text);
        regfree(&compiled);
        return 0;
    }
#endif
    if (rc != 0) {
        free(matches);
        free(text);
        regfree(&compiled);
        return aic_rt_regex_map_exec_error(rc);
    }
    if (matches[0].rm_so < 0 || matches[0].rm_eo < matches[0].rm_so) {
        free(matches);
        free(text);
        regfree(&compiled);
        return 6;
    }

    size_t full_start = (size_t)matches[0].rm_so;
    size_t full_end = (size_t)matches[0].rm_eo;
    char* full = aic_rt_copy_bytes(text + full_start, full_end - full_start);

    size_t group_count = raw_match_count - 1;
    if (group_count > (size_t)INT64_MAX) {
        free(full);
        free(matches);
        free(text);
        regfree(&compiled);
        return 5;
    }
    AicString* groups = NULL;
    if (group_count > 0) {
        groups = (AicString*)calloc(group_count, sizeof(AicString));
    }

    for (size_t i = 0; i < group_count; ++i) {
        regmatch_t group = matches[i + 1];
        size_t part_start = 0;
        size_t part_end = 0;
        if (group.rm_so >= 0 && group.rm_eo >= group.rm_so) {
            part_start = (size_t)group.rm_so;
            part_end = (size_t)group.rm_eo;
        }
        char* part = aic_rt_copy_bytes(text + part_start, part_end - part_start);
        groups[i].ptr = part;
        groups[i].len = (int64_t)(part_end - part_start);
        groups[i].cap = (int64_t)(part_end - part_start);
    }

    free(matches);
    free(text);
    regfree(&compiled);
    if (out_full_ptr != NULL) {
        *out_full_ptr = full;
    } else {
        free(full);
    }
    if (out_full_len != NULL) {
        *out_full_len = (int64_t)(full_end - full_start);
    }
    if (out_groups_ptr != NULL) {
        *out_groups_ptr = (char*)groups;
    } else {
        aic_rt_string_free_parts(groups, group_count);
    }
    if (out_group_count != NULL) {
        *out_group_count = (int64_t)group_count;
    }
    if (out_start != NULL) {
        *out_start = (int64_t)full_start;
    }
    if (out_end != NULL) {
        *out_end = (int64_t)full_end;
    }
    if (out_found != NULL) {
        *out_found = 1;
    }
    return 0;
}

int64_t aic_rt_regex_replace(
    const char* pattern_ptr,
    int64_t pattern_len,
    int64_t pattern_cap,
    int64_t flags,
    const char* text_ptr,
    int64_t text_len,
    int64_t text_cap,
    const char* replacement_ptr,
    int64_t replacement_len,
    int64_t replacement_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)text_cap;
    (void)replacement_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (text_len < 0 || (text_len > 0 && text_ptr == NULL)) {
        return 2;
    }
    if (replacement_len < 0 || (replacement_len > 0 && replacement_ptr == NULL)) {
        return 2;
    }

    regex_t compiled;
    int64_t err = aic_rt_regex_compile_pattern(pattern_ptr, pattern_len, pattern_cap, flags, &compiled);
    if (err != 0) {
        return err;
    }

    char* text = aic_rt_regex_copy(text_ptr, text_len);
    char* replacement = aic_rt_fs_copy_slice(replacement_ptr, replacement_len);
    if (text == NULL || replacement == NULL) {
        free(text);
        free(replacement);
        regfree(&compiled);
        return 2;
    }

    regmatch_t match;
    int rc = aic_rt_regex_exec_utf8(&compiled, text, 1, &match, 0);
    if (rc != 0) {
#ifdef REG_NOMATCH
        if (rc == REG_NOMATCH) {
            size_t text_bytes = strlen(text);
            char* out_copy = aic_rt_copy_bytes(text, text_bytes);
            free(text);
            free(replacement);
            regfree(&compiled);
            if (out_ptr != NULL) {
                *out_ptr = out_copy;
            } else {
                free(out_copy);
            }
            if (out_len != NULL) {
                *out_len = (int64_t)text_bytes;
            }
            return 0;
        }
#endif
        free(text);
        free(replacement);
        regfree(&compiled);
        return aic_rt_regex_map_exec_error(rc);
    }
    if (match.rm_so < 0 || match.rm_eo < match.rm_so) {
        free(text);
        free(replacement);
        regfree(&compiled);
        return 6;
    }

    size_t text_bytes = strlen(text);
    size_t repl_bytes = (size_t)replacement_len;
    size_t prefix = (size_t)match.rm_so;
    size_t suffix_start = (size_t)match.rm_eo;
    if (suffix_start > text_bytes || prefix > suffix_start) {
        free(text);
        free(replacement);
        regfree(&compiled);
        return 6;
    }
    size_t suffix = text_bytes - suffix_start;
    if (prefix > (size_t)INT64_MAX || repl_bytes > (size_t)INT64_MAX || suffix > (size_t)INT64_MAX) {
        free(text);
        free(replacement);
        regfree(&compiled);
        return 5;
    }
    if (prefix > SIZE_MAX - repl_bytes || prefix + repl_bytes > SIZE_MAX - suffix) {
        free(text);
        free(replacement);
        regfree(&compiled);
        return 5;
    }
    size_t out_bytes = prefix + repl_bytes + suffix;
    if (out_bytes > (size_t)INT64_MAX) {
        free(text);
        free(replacement);
        regfree(&compiled);
        return 5;
    }

    char* out = (char*)malloc(out_bytes + 1);
    if (prefix > 0) {
        memcpy(out, text, prefix);
    }
    if (repl_bytes > 0) {
        memcpy(out + prefix, replacement, repl_bytes);
    }
    if (suffix > 0) {
        memcpy(out + prefix + repl_bytes, text + suffix_start, suffix);
    }
    out[out_bytes] = '\0';

    free(text);
    free(replacement);
    regfree(&compiled);
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)out_bytes;
    }
    return 0;
}
#endif

static int aic_rt_backtrace_enabled(void) {
    char value[16];
    if (aic_rt_env_read("AIC_BACKTRACE", value, sizeof(value)) == 0 &&
        aic_rt_env_read("RUST_BACKTRACE", value, sizeof(value)) == 0) {
        return 0;
    }
    if (strcmp(value, "0") == 0 || strcmp(value, "false") == 0 || strcmp(value, "FALSE") == 0) {
        return 0;
    }
    return 1;
}

static void aic_rt_print_backtrace(void) {
#ifdef _WIN32
    fprintf(stderr, "stack backtrace: unavailable on this platform\n");
#else
    void* frames[64];
    int frame_count = backtrace(frames, 64);
    if (frame_count <= 0) {
        fprintf(stderr, "stack backtrace: unavailable\n");
        return;
    }
    /* A call of a function that never returns can be the last instruction of its caller.
     * The address after it is in another function, so the names come from the byte before. */
    void* calls[64];
    for (int i = 0; i < frame_count; ++i) {
        calls[i] = (void*)((uintptr_t)frames[i] - 1);
    }
    char** symbols = backtrace_symbols(calls, frame_count);
    if (symbols == NULL) {
        fprintf(stderr, "stack backtrace: unavailable\n");
        return;
    }
    fprintf(stderr, "stack backtrace:\n");
#ifdef AIC_RT_TRACE_READER
    AicRtTraceFrame* traced = aic_rt_trace_of(frames, frame_count);
#endif
    for (int i = 0; i < frame_count; ++i) {
#ifdef AIC_RT_TRACE_READER
        if (traced != NULL) {
            const char* symbol = symbols[i] == NULL ? "<unknown>" : symbols[i];
            fprintf(stderr, "  %d: %s%s\n", i, symbol, traced[i].name);
            if (traced[i].path[0] != '\0') {
                fprintf(stderr, "      at %s\n", traced[i].path);
            }
            continue;
        }
#endif
        fprintf(stderr, "  %d: %s\n", i, symbols[i] == NULL ? "<unknown>" : symbols[i]);
    }
#ifdef AIC_RT_TRACE_READER
    aic_rt_sys_free(traced);
#endif
    aic_rt_sys_free(symbols);
#endif
}

/* Keeps what the panic says for `catch` of std.panic. The function that owns the
 * text is about to go away, so this is a copy. */
static void aic_rt_panic_note(
    const char* ptr, int64_t len, int64_t line, int64_t column, const char* file
) {
    AicRtPanicInfo* info = aic_rt_boundary == NULL ? NULL : aic_rt_boundary->info;
    if (info == NULL || aic_rt_is_unwinding()) {
        return;
    }
#ifdef AIC_RT_COUNT_MEMORY
    /* The texts are for `catch`, so they belong to its place. */
    int32_t place = aic_rt_count_place();
    aic_rt_count_at(aic_rt_boundary->place);
#endif
    info->message.ptr = aic_rt_string_clone(ptr, len);
    info->message.len = len;
    info->message.cap = len;
    len = (int64_t)strlen(file);
    info->file.ptr = aic_rt_string_clone(file, len);
    info->file.len = len;
    info->file.cap = len;
#ifdef AIC_RT_COUNT_MEMORY
    aic_rt_count_at(place);
#endif
    info->line = line;
    info->column = column;
}

/* `file` is NULL, and `line` and `column` are 0, when the place is not known. */
void aic_rt_panic(
    const char* ptr, int64_t len, int64_t cap, int64_t line, int64_t column, const char* file
) {
    (void)cap;
    if (file == NULL) {
        file = "";
    }
    if (ptr == NULL || len <= 0) {
        ptr = "panic without a message";
        len = (int64_t)strlen(ptr);
    }
    aic_rt_file_lock(stderr);
    if (line > 0 && column > 0) {
        const char* colon = file[0] == '\0' ? "" : ":";
        fprintf(stderr, "AICore panic at %s%s%" PRId64 ":%" PRId64 ": ", file, colon, line, column);
    } else {
        fputs("AICore panic: ", stderr);
    }
    fwrite(ptr, 1, (size_t)len, stderr);
    fputc('\n', stderr);
    aic_rt_file_unlock(stderr);
    if (aic_rt_backtrace_enabled()) {
        aic_rt_print_backtrace();
    }
    fflush(stderr);
    aic_rt_panic_note(ptr, len, line, column, file);
    aic_rt_unwind();
    aic_rt_leak_report_disable();
    exit(1);
}

#ifdef AIC_RT_CHECK_PROOFS
/* A panic of a build with AIC_CHECK_PROOFS. `source` and `source_line` say where the check
 * is, also in `std`. When the compiler has proved the place, `proved` is not 0. Then the
 * fault is in the compiler, and no `catch` can hide it. */
void aic_rt_checked_panic(
    const char* ptr, int64_t len, int64_t cap, int64_t line, int64_t column, const char* file,
    const char* source, int64_t source_line, int64_t proved
) {
    if (proved == 0) {
        aic_rt_panic(ptr, len, cap, line, column, file);
        return;
    }
    if (ptr == NULL || len <= 0) {
        ptr = "panic without a message";
        len = (int64_t)strlen(ptr);
    }
    aic_rt_file_lock(stderr);
    fprintf(
        stderr,
        "AICore compiler error: a proof is wrong at %s:%" PRId64 ": %.*s\n",
        source == NULL ? "an unknown place" : source, source_line, (int)len, ptr
    );
    aic_rt_file_unlock(stderr);
    fflush(stderr);
    abort();
}
#endif

/* `catch` of std.panic: runs `body(record)`. Returns 1 when it panicked, else 0.
 * `info` is a `PanicInfo`, which is empty without a panic. */
int64_t aic_rt_panic_catch(void (*body)(void*), void* record, void* info) {
    memset(info, 0, sizeof(AicRtPanicInfo));
    return aic_rt_catch_info(body, record, (AicRtPanicInfo*)info);
}

typedef struct {
    int32_t (*run)(int32_t argc, char** argv);
    int32_t argc;
    char** argv;
    int32_t status;
} AicRtProgram;

static void aic_rt_program_run(void* raw) {
    AicRtProgram* program = (AicRtProgram*)raw;
    program->status = program->run(program->argc, program->argv);
}

/* Runs the program. A panic that nothing catches in the main thread runs the
 * `drop` methods of the values there, and then the program ends with status 1. */
int32_t aic_rt_run_program(
    int32_t (*run)(int32_t argc, char** argv),
    int32_t argc,
    char** argv
) {
    AicRtProgram program = {run, argc, argv, 0};
    if (aic_rt_catch(aic_rt_program_run, &program)) {
        /* The tasks that still run keep their memory. */
        if (atomic_load(&aic_rt_conc_thread_count) > 0) {
            aic_rt_leak_report_disable();
        }
        return 1;
    }
    return program.status;
}

#ifdef AIC_RT_CHECK_LEAKS
#if !defined(_WIN32) || defined(AIC_RT_WINDOWS_SHARED_RUNTIME)
static void aic_rt_count_open_locks(AicSlotTable* table, size_t* counted, size_t* single) {
    for (int64_t i = 0; i < aic_rt_slot_table_len(table); ++i) {
        int64_t status = 0;
        AicConcLockSlot* slot =
            aic_rt_conc_lock_enter(table, aic_rt_slot_handle_at(table, i), &status);
        if (slot != NULL) {
            *(slot->counted ? counted : single) += 1;
            aic_rt_conc_lock_leave(table, slot);
        }
    }
}
#endif

/* The thread of a cancelled TLS operation sees the cancel a moment later. Until then
 * it has memory that is no leak. Gives up after two seconds. */
static void aic_rt_wait_for_cancelled_threads(void) {
#if !defined(_WIN32) || defined(AIC_RT_WINDOWS_SHARED_RUNTIME)
    for (int waited_ms = 0; waited_ms < 2000; ++waited_ms) {
        if (atomic_load(&aic_rt_tls_async_threads) == 0) {
            return;
        }
        int64_t active = 0;
        (void)aic_rt_tls_async_pressure(&active, NULL, NULL, NULL);
        if (atomic_load(&aic_rt_tls_async_threads) <= active) {
            return;
        }
        aic_rt_time_sleep_ms(1);
    }
#endif
}

/* Reports the resources that nothing closed: the owner is a leak itself, or a
 * program made an id without an owner, such as the result of an asynchronous
 * accept. A channel or a lock that an owner of its own keeps open, for example a
 * `Mutex` inside of the value that it protects, is in the report too. */
static int aic_rt_report_open_handles(void) {
    struct {
        const char* kind;
        size_t count;
    } open[] = {
        {"Map", 0},
        {"ByteBuffer", 0},
        {"FileHandle", 0},
        {"TcpListener", 0},
        {"TcpStream", 0},
        {"UdpSocket", 0},
        {"TlsStream", 0},
        {"ProcHandle", 0},
        {"Channel", 0},
        {"Mutex", 0},
        {"IntMutex", 0},
        {"RwLock", 0},
        {"IntRwLock", 0},
        {"Arc", 0},
        {"Task", 0},
        {"Scope", 0},
        {"AtomicInt", 0},
        {"AtomicBool", 0},
        {"ThreadLocal", 0},
        {"AsyncOp", 0}, /* of std.net or std.tls; one of std.fs is a Task */
    };
    const size_t kinds = sizeof(open) / sizeof(open[0]);
    open[0].count = aic_rt_slot_open_count(&aic_rt_maps);
    open[1].count = aic_rt_slot_open_count(&aic_rt_buffers);
    open[2].count = aic_rt_slot_open_count(&aic_rt_fs_files);
#if !defined(_WIN32) || defined(AIC_RT_WINDOWS_SHARED_RUNTIME)
    for (int64_t i = 0; i < aic_rt_slot_table_len(&aic_rt_net_sockets); ++i) {
        AIC_RT_USE_SOCKET(slot, aic_rt_slot_handle_at(&aic_rt_net_sockets, i));
        if (slot != NULL) {
            /* AIC_RT_NET_KIND_TCP_LISTENER is 1, and the others follow. */
            open[2 + slot->kind].count += 1;
        }
    }
    open[6].count = aic_rt_slot_open_count(&aic_rt_tls_streams);
    open[7].count = aic_rt_slot_open_count(&aic_rt_procs);
    for (int64_t i = 0; i < aic_rt_slot_table_len(&aic_rt_conc_channels); ++i) {
        int64_t status = 0;
        AicConcChannelSlot* slot = aic_rt_conc_channel_enter(
            aic_rt_id_of_handle(aic_rt_slot_handle_at(&aic_rt_conc_channels, i)),
            &status
        );
        if (slot != NULL) {
            open[8].count += 1;
            aic_rt_conc_channel_leave(slot);
        }
    }
    aic_rt_count_open_locks(&aic_rt_conc_mutexes, &open[9].count, &open[10].count);
    aic_rt_count_open_locks(&aic_rt_conc_rwlocks, &open[11].count, &open[12].count);
    open[13].count = aic_rt_slot_open_count(&aic_rt_conc_arcs);
    open[14].count = aic_rt_slot_open_count(&aic_rt_conc_tasks);
    open[15].count = aic_rt_slot_open_count(&aic_rt_conc_scopes);
    open[16].count = aic_rt_slot_open_count(&aic_rt_conc_atomic_ints);
    open[17].count = aic_rt_slot_open_count(&aic_rt_conc_atomic_bools);
    open[18].count = aic_rt_slot_open_count(&aic_rt_conc_tls);
    open[19].count = aic_rt_slot_open_count(&aic_rt_net_async_ops) +
        aic_rt_slot_open_count(&aic_rt_tls_async_ops);
#endif
    size_t total = 0;
    for (size_t i = 0; i < kinds; ++i) {
        total += open[i].count;
    }
    if (total == 0) {
        return 0;
    }
    fprintf(stderr, "{\"code\":\"open_handle_detected\",\"count\":%zu,\"handles\":{", total);
    const char* separator = "";
    for (size_t i = 0; i < kinds; ++i) {
        if (open[i].count > 0) {
            fprintf(stderr, "%s\"%s\":%zu", separator, open[i].kind, open[i].count);
            separator = ",";
        }
    }
    fputs("}}\n", stderr);
    return 1;
}
#endif
