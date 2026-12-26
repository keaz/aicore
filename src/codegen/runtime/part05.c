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

static void aic_rt_json_limits_ensure(void) {
    (void)pthread_once(&aic_rt_json_limits_once, aic_rt_json_limits_init);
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
    int64_t column = 1;
    if (text != NULL) {
        for (size_t i = 0; i < offset; ++i) {
            if (text[i] == '\n') {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
        }
    }
    aic_rt_json_last_error_offset = (int64_t)offset;
    aic_rt_json_last_error_line = line;
    aic_rt_json_last_error_column = column;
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

static int64_t aic_rt_json_parse_string_token_strict(const char* text, size_t len, size_t* pos) {
    if (*pos >= len || text[*pos] != '"') {
        return AIC_RT_JSON_ERR_INVALID_STRING;
    }
    size_t i = *pos + 1;
    size_t segment_start = i;
    while (i < len) {
        unsigned char ch = (unsigned char)text[i];
        if (ch == '"') {
            if (i > segment_start &&
                !aic_rt_string_utf8_is_valid(text + segment_start, i - segment_start)) {
                return AIC_RT_JSON_ERR_INVALID_STRING;
            }
            *pos = i + 1;
            return 0;
        }
        if (ch < 0x20) {
            return AIC_RT_JSON_ERR_INVALID_STRING;
        }
        if (ch == '\\') {
            if (i > segment_start &&
                !aic_rt_string_utf8_is_valid(text + segment_start, i - segment_start)) {
                return AIC_RT_JSON_ERR_INVALID_STRING;
            }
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
                    segment_start = i;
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
                    segment_start = i;
                    continue;
                }
                default:
                    return AIC_RT_JSON_ERR_INVALID_STRING;
            }
        }
        i += 1;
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
    size_t validate_pos = *pos;
    int64_t validate_rc = aic_rt_json_parse_string_token_strict(text, len, &validate_pos);
    if (validate_rc != 0) {
        return AIC_RT_JSON_ERR_INVALID_STRING;
    }
    char* out = (char*)malloc(len + 1);
    size_t out_pos = 0;
    *pos += 1;
    while (*pos < len) {
        char ch = text[*pos];
        *pos += 1;
        if (ch == '"') {
            out[out_pos] = '\0';
            /* The rest of the text is often far longer than the string. */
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
                if (!aic_rt_json_append_utf8(out, len, &out_pos, codepoint)) {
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

static void aic_rt_json_escape_string(
    const char* src,
    size_t len,
    char** out_ptr,
    int64_t* out_len
) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    size_t needed = 2;
    for (size_t i = 0; i < len; ++i) {
        unsigned char ch = (unsigned char)src[i];
        switch (ch) {
            case '"':
            case '\\':
            case '\b':
            case '\f':
            case '\n':
            case '\r':
            case '\t':
                needed += 2;
                break;
            default:
                if (ch < 0x20) {
                    needed += 6;
                } else {
                    needed += 1;
                }
                break;
        }
    }
    char* out = (char*)malloc(needed + 1);
    size_t pos = 0;
    out[pos++] = '"';
    for (size_t i = 0; i < len; ++i) {
        unsigned char ch = (unsigned char)src[i];
        switch (ch) {
            case '"':
                out[pos++] = '\\';
                out[pos++] = '"';
                break;
            case '\\':
                out[pos++] = '\\';
                out[pos++] = '\\';
                break;
            case '\b':
                out[pos++] = '\\';
                out[pos++] = 'b';
                break;
            case '\f':
                out[pos++] = '\\';
                out[pos++] = 'f';
                break;
            case '\n':
                out[pos++] = '\\';
                out[pos++] = 'n';
                break;
            case '\r':
                out[pos++] = '\\';
                out[pos++] = 'r';
                break;
            case '\t':
                out[pos++] = '\\';
                out[pos++] = 't';
                break;
            default:
                if (ch < 0x20) {
                    static const char* hex = "0123456789abcdef";
                    out[pos++] = '\\';
                    out[pos++] = 'u';
                    out[pos++] = '0';
                    out[pos++] = '0';
                    out[pos++] = hex[(ch >> 4) & 0x0F];
                    out[pos++] = hex[ch & 0x0F];
                } else {
                    out[pos++] = (char)ch;
                }
                break;
        }
    }
    out[pos++] = '"';
    out[pos] = '\0';
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)pos;
    }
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
    char buf[64];
    int written = snprintf(buf, sizeof(buf), "%" PRId64, value);
    if (written < 0) {
        return 7;
    }
    char* out = aic_rt_copy_bytes(buf, (size_t)written);
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)written;
    }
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

void aic_rt_json_text_string(void* text, const char* ptr, int64_t len) {
    size_t n = aic_rt_string_slice_valid(ptr, len) ? (size_t)len : 0;
    char* quoted = NULL;
    int64_t quoted_len = 0;
    aic_rt_json_escape_string(ptr, n, &quoted, &quoted_len);
    aic_rt_text_add_owned(text, quoted, quoted_len);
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
    AicJsonObjectEntry* entries = NULL;
    size_t entry_count = 0;
    int64_t rc = aic_rt_json_collect_object_entries(text, (size_t)len, &entries, &entry_count);
    if (rc != 0) {
        return rc;
    }
    for (int64_t i = 0; i < count; ++i) {
        const AicJsonObjectEntry* entry =
            aic_rt_json_find_entry(entries, entry_count, names[i].ptr, (size_t)names[i].len);
        if (entry != NULL) {
            out_values[i].ptr = entry->value_ptr;
            out_values[i].len = (int64_t)entry->value_len;
        }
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

static int64_t aic_rt_json_next_value(
    const char* text,
    int64_t len,
    size_t pos,
    int64_t* cursor,
    const char** out_ptr,
    int64_t* out_len
) {
    size_t start = pos;
    int64_t kind = AIC_RT_JSON_KIND_NULL;
    int64_t rc = aic_rt_json_parse_value(text, (size_t)len, &pos, &kind, 1);
    if (rc == 0) {
        *out_ptr = text + start;
        *out_len = (int64_t)(pos - start);
        *cursor = (int64_t)pos;
    }
    return rc;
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
    return rc != 0 ? rc : aic_rt_json_next_value(text, len, pos, cursor, out_ptr, out_len);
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
    return aic_rt_json_next_value(text, len, pos, cursor, out_ptr, out_len);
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
    const unsigned __int128 all = ~(unsigned __int128)0;
    unsigned __int128 size = 0;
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
    int64_t rc = aic_rt_json_decode_float(text, len, len, &value);
    if (rc != 0) {
        return rc;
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
    size_t pos = 0;
    int64_t kind = AIC_RT_JSON_KIND_NULL;
    (void)aic_rt_json_parse_value(text, (size_t)len, &pos, &kind, 1);
    *out_kind = kind;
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

static int aic_rt_ascii_is_alpha(char ch) {
    return (ch >= 'A' && ch <= 'Z') || (ch >= 'a' && ch <= 'z');
}

static int aic_rt_ascii_is_alnum(char ch) {
    return aic_rt_ascii_is_alpha(ch) || (ch >= '0' && ch <= '9');
}

static int aic_rt_ascii_is_digit(char ch) {
    return ch >= '0' && ch <= '9';
}

static char aic_rt_ascii_lower(char ch) {
    if (ch >= 'A' && ch <= 'Z') {
        return (char)(ch + ('a' - 'A'));
    }
    return ch;
}

static int aic_rt_ascii_eq_lit_ci(const char* ptr, size_t len, const char* lit) {
    size_t lit_len = strlen(lit);
    if (len != lit_len) {
        return 0;
    }
    for (size_t i = 0; i < len; ++i) {
        if (aic_rt_ascii_lower(ptr[i]) != lit[i]) {
            return 0;
        }
    }
    return 1;
}

static int aic_rt_url_has_control_or_space(const char* ptr, size_t len) {
    for (size_t i = 0; i < len; ++i) {
        unsigned char ch = (unsigned char)ptr[i];
        if (ch <= 0x20 || ch == 0x7F) {
            return 1;
        }
    }
    return 0;
}

static int64_t aic_rt_url_validate_scheme(const char* ptr, size_t len) {
    if (ptr == NULL || len == 0) {
        return 2;
    }
    if (!aic_rt_ascii_is_alpha(ptr[0])) {
        return 2;
    }
    for (size_t i = 1; i < len; ++i) {
        char ch = ptr[i];
        if (!aic_rt_ascii_is_alnum(ch) && ch != '+' && ch != '-' && ch != '.') {
            return 2;
        }
    }
    return 0;
}

static int64_t aic_rt_url_parse_port(const char* ptr, size_t len, int64_t* out_port) {
    if (out_port != NULL) {
        *out_port = -1;
    }
    if (ptr == NULL || len == 0) {
        return 4;
    }
    unsigned long long value = 0;
    for (size_t i = 0; i < len; ++i) {
        if (!aic_rt_ascii_is_digit(ptr[i])) {
            return 4;
        }
        value = value * 10ULL + (unsigned long long)(ptr[i] - '0');
        if (value > 65535ULL) {
            return 4;
        }
    }
    if (out_port != NULL) {
        *out_port = (int64_t)value;
    }
    return 0;
}

static int aic_rt_url_host_needs_brackets(const char* host, size_t host_len) {
    for (size_t i = 0; i < host_len; ++i) {
        if (host[i] == ':') {
            return 1;
        }
    }
    return 0;
}

static void aic_rt_url_copy_out(
    const char* ptr,
    size_t len,
    char** out_ptr,
    int64_t* out_len
) {
    char* out = aic_rt_copy_bytes(ptr, len);
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)len;
    }
}

int64_t aic_rt_url_parse(
    const char* text_ptr,
    int64_t text_len,
    int64_t text_cap,
    char** out_scheme_ptr,
    int64_t* out_scheme_len,
    char** out_host_ptr,
    int64_t* out_host_len,
    int64_t* out_port,
    char** out_path_ptr,
    int64_t* out_path_len,
    char** out_query_ptr,
    int64_t* out_query_len,
    char** out_fragment_ptr,
    int64_t* out_fragment_len
) {
    (void)text_cap;
    if (out_scheme_ptr != NULL) {
        *out_scheme_ptr = NULL;
    }
    if (out_scheme_len != NULL) {
        *out_scheme_len = 0;
    }
    if (out_host_ptr != NULL) {
        *out_host_ptr = NULL;
    }
    if (out_host_len != NULL) {
        *out_host_len = 0;
    }
    if (out_port != NULL) {
        *out_port = -1;
    }
    if (out_path_ptr != NULL) {
        *out_path_ptr = NULL;
    }
    if (out_path_len != NULL) {
        *out_path_len = 0;
    }
    if (out_query_ptr != NULL) {
        *out_query_ptr = NULL;
    }
    if (out_query_len != NULL) {
        *out_query_len = 0;
    }
    if (out_fragment_ptr != NULL) {
        *out_fragment_ptr = NULL;
    }
    if (out_fragment_len != NULL) {
        *out_fragment_len = 0;
    }

    if (text_len < 0 || (text_len > 0 && text_ptr == NULL)) {
        return 6;
    }
    size_t len = (size_t)text_len;
    if (len == 0) {
        return 1;
    }
    if (aic_rt_url_has_control_or_space(text_ptr, len)) {
        return 6;
    }

    size_t scheme_end = 0;
    for (size_t i = 1; i + 2 < len; ++i) {
        if (text_ptr[i] == ':' && text_ptr[i + 1] == '/' && text_ptr[i + 2] == '/') {
            scheme_end = i;
            break;
        }
    }
    if (scheme_end == 0) {
        return 1;
    }
    int64_t scheme_check = aic_rt_url_validate_scheme(text_ptr, scheme_end);
    if (scheme_check != 0) {
        return scheme_check;
    }

    size_t authority_start = scheme_end + 3;
    if (authority_start >= len) {
        return 3;
    }
    size_t authority_end = len;
    for (size_t i = authority_start; i < len; ++i) {
        if (text_ptr[i] == '/' || text_ptr[i] == '?' || text_ptr[i] == '#') {
            authority_end = i;
            break;
        }
    }
    if (authority_end <= authority_start) {
        return 3;
    }

    size_t host_start = authority_start;
    size_t host_end = authority_end;
    int64_t parsed_port = -1;
    int bracketed = 0;
    if (text_ptr[authority_start] == '[') {
        bracketed = 1;
        size_t close = authority_start + 1;
        while (close < authority_end && text_ptr[close] != ']') {
            close += 1;
        }
        if (close >= authority_end || close <= authority_start + 1) {
            return 3;
        }
        host_start = authority_start + 1;
        host_end = close;
        if (close + 1 < authority_end) {
            if (text_ptr[close + 1] != ':') {
                return 3;
            }
            int64_t port_rc = aic_rt_url_parse_port(
                text_ptr + close + 2,
                authority_end - (close + 2),
                &parsed_port
            );
            if (port_rc != 0) {
                return port_rc;
            }
        }
    } else {
        size_t colon = authority_end;
        for (size_t i = authority_start; i < authority_end; ++i) {
            if (text_ptr[i] == ':') {
                colon = i;
            }
        }
        if (colon < authority_end) {
            host_end = colon;
            int64_t port_rc =
                aic_rt_url_parse_port(text_ptr + colon + 1, authority_end - (colon + 1), &parsed_port);
            if (port_rc != 0) {
                return port_rc;
            }
        }
    }
    if (host_end <= host_start) {
        return 3;
    }
    for (size_t i = host_start; i < host_end; ++i) {
        char ch = text_ptr[i];
        if (bracketed) {
            if (!aic_rt_ascii_is_alnum(ch) && ch != ':' && ch != '.') {
                return 3;
            }
        } else {
            if (ch == ':') {
                return 3;
            }
            if (!aic_rt_ascii_is_alnum(ch) && ch != '.' && ch != '-') {
                return 3;
            }
        }
    }

    size_t cursor = authority_end;
    size_t path_start = 0;
    size_t path_end = 0;
    int path_default = 0;
    if (cursor >= len) {
        path_default = 1;
    } else if (text_ptr[cursor] == '/') {
        path_start = cursor;
        cursor += 1;
        while (cursor < len && text_ptr[cursor] != '?' && text_ptr[cursor] != '#') {
            cursor += 1;
        }
        path_end = cursor;
    } else if (text_ptr[cursor] == '?' || text_ptr[cursor] == '#') {
        path_default = 1;
    } else {
        return 5;
    }

    size_t query_start = 0;
    size_t query_len_value = 0;
    if (cursor < len && text_ptr[cursor] == '?') {
        query_start = cursor + 1;
        cursor += 1;
        while (cursor < len && text_ptr[cursor] != '#') {
            cursor += 1;
        }
        query_len_value = cursor - query_start;
    }

    size_t fragment_start = 0;
    size_t fragment_len_value = 0;
    if (cursor < len && text_ptr[cursor] == '#') {
        fragment_start = cursor + 1;
        cursor += 1;
        fragment_len_value = len - fragment_start;
        cursor = len;
    }
    if (cursor != len) {
        return 1;
    }

    aic_rt_url_copy_out(text_ptr, scheme_end, out_scheme_ptr, out_scheme_len);
    aic_rt_url_copy_out(text_ptr + host_start, host_end - host_start, out_host_ptr, out_host_len);
    if (out_port != NULL) {
        *out_port = parsed_port;
    }
    if (path_default) {
        aic_rt_url_copy_out("/", 1, out_path_ptr, out_path_len);
    } else {
        aic_rt_url_copy_out(text_ptr + path_start, path_end - path_start, out_path_ptr, out_path_len);
    }
    aic_rt_url_copy_out(
        query_len_value > 0 ? text_ptr + query_start : "",
        query_len_value,
        out_query_ptr,
        out_query_len
    );
    aic_rt_url_copy_out(
        fragment_len_value > 0 ? text_ptr + fragment_start : "",
        fragment_len_value,
        out_fragment_ptr,
        out_fragment_len
    );
    return 0;
}

int64_t aic_rt_url_normalize(
    const char* scheme_ptr,
    int64_t scheme_len,
    int64_t scheme_cap,
    const char* host_ptr,
    int64_t host_len,
    int64_t host_cap,
    int64_t port,
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    const char* query_ptr,
    int64_t query_len,
    int64_t query_cap,
    const char* fragment_ptr,
    int64_t fragment_len,
    int64_t fragment_cap,
    char** out_ptr,
    int64_t* out_len
) {
    (void)scheme_cap;
    (void)host_cap;
    (void)path_cap;
    (void)query_cap;
    (void)fragment_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (scheme_len < 0 || host_len < 0 || path_len < 0 || query_len < 0 || fragment_len < 0) {
        return 6;
    }
    if ((scheme_len > 0 && scheme_ptr == NULL) || (host_len > 0 && host_ptr == NULL) ||
        (path_len > 0 && path_ptr == NULL) || (query_len > 0 && query_ptr == NULL) ||
        (fragment_len > 0 && fragment_ptr == NULL)) {
        return 6;
    }
    if (port < -1 || port > 65535) {
        return 4;
    }
    int64_t scheme_check = aic_rt_url_validate_scheme(scheme_ptr, (size_t)scheme_len);
    if (scheme_check != 0) {
        return scheme_check;
    }
    if (host_len == 0) {
        return 3;
    }
    int host_has_colon = 0;
    for (size_t i = 0; i < (size_t)host_len; ++i) {
        char ch = host_ptr[i];
        if (ch == ':') {
            host_has_colon = 1;
        }
        if (!aic_rt_ascii_is_alnum(ch) && ch != '.' && ch != '-' && ch != ':') {
            return 3;
        }
    }
    if (path_len > 0 && path_ptr[0] != '/') {
        return 5;
    }
    if ((path_len > 0 && aic_rt_url_has_control_or_space(path_ptr, (size_t)path_len)) ||
        (query_len > 0 && aic_rt_url_has_control_or_space(query_ptr, (size_t)query_len)) ||
        (fragment_len > 0 && aic_rt_url_has_control_or_space(fragment_ptr, (size_t)fragment_len))) {
        return 6;
    }

    char* scheme = aic_rt_copy_bytes(scheme_ptr, (size_t)scheme_len);
    char* host = aic_rt_copy_bytes(host_ptr, (size_t)host_len);
    for (size_t i = 0; i < (size_t)scheme_len; ++i) {
        scheme[i] = aic_rt_ascii_lower(scheme[i]);
    }
    for (size_t i = 0; i < (size_t)host_len; ++i) {
        host[i] = aic_rt_ascii_lower(host[i]);
    }

    int64_t normalized_port = port;
    if ((normalized_port == 80 && aic_rt_ascii_eq_lit_ci(scheme, (size_t)scheme_len, "http")) ||
        (normalized_port == 443 && aic_rt_ascii_eq_lit_ci(scheme, (size_t)scheme_len, "https"))) {
        normalized_port = -1;
    }

    char port_buf[32];
    size_t port_len = 0;
    if (normalized_port >= 0) {
        int written = snprintf(port_buf, sizeof(port_buf), "%" PRId64, normalized_port);
        if (written <= 0 || (size_t)written >= sizeof(port_buf)) {
            free(scheme);
            free(host);
            return 7;
        }
        port_len = (size_t)written;
    }

    int use_default_path = path_len == 0;
    const char* out_path_ptr = use_default_path ? "/" : path_ptr;
    size_t out_path_len = use_default_path ? 1U : (size_t)path_len;
    int bracket_host = host_has_colon || aic_rt_url_host_needs_brackets(host, (size_t)host_len);

    size_t total = (size_t)scheme_len + 3U + (size_t)host_len + out_path_len;
    if (bracket_host) {
        total += 2U;
    }
    if (normalized_port >= 0) {
        total += 1U + port_len;
    }
    if (query_len > 0) {
        total += 1U + (size_t)query_len;
    }
    if (fragment_len > 0) {
        total += 1U + (size_t)fragment_len;
    }

    char* out = (char*)malloc(total + 1U);
    size_t pos = 0;
    memcpy(out + pos, scheme, (size_t)scheme_len);
    pos += (size_t)scheme_len;
    memcpy(out + pos, "://", 3);
    pos += 3;
    if (bracket_host) {
        out[pos++] = '[';
    }
    memcpy(out + pos, host, (size_t)host_len);
    pos += (size_t)host_len;
    if (bracket_host) {
        out[pos++] = ']';
    }
    if (normalized_port >= 0) {
        out[pos++] = ':';
        memcpy(out + pos, port_buf, port_len);
        pos += port_len;
    }
    memcpy(out + pos, out_path_ptr, out_path_len);
    pos += out_path_len;
    if (query_len > 0) {
        out[pos++] = '?';
        memcpy(out + pos, query_ptr, (size_t)query_len);
        pos += (size_t)query_len;
    }
    if (fragment_len > 0) {
        out[pos++] = '#';
        memcpy(out + pos, fragment_ptr, (size_t)fragment_len);
        pos += (size_t)fragment_len;
    }
    out[pos] = '\0';
    free(scheme);
    free(host);
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)pos;
    }
    return 0;
}

int64_t aic_rt_url_net_addr(
    const char* scheme_ptr,
    int64_t scheme_len,
    int64_t scheme_cap,
    const char* host_ptr,
    int64_t host_len,
    int64_t host_cap,
    int64_t port,
    char** out_ptr,
    int64_t* out_len
) {
    (void)scheme_cap;
    (void)host_cap;
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (scheme_len < 0 || host_len < 0) {
        return 6;
    }
    if ((scheme_len > 0 && scheme_ptr == NULL) || (host_len > 0 && host_ptr == NULL)) {
        return 6;
    }
    if (host_len == 0) {
        return 3;
    }

    int64_t scheme_check = aic_rt_url_validate_scheme(scheme_ptr, (size_t)scheme_len);
    if (scheme_check != 0) {
        return scheme_check;
    }
    for (size_t i = 0; i < (size_t)host_len; ++i) {
        char ch = host_ptr[i];
        if (!aic_rt_ascii_is_alnum(ch) && ch != '.' && ch != '-' && ch != ':') {
            return 3;
        }
    }

    int64_t resolved_port = port;
    if (resolved_port < 0) {
        if (aic_rt_ascii_eq_lit_ci(scheme_ptr, (size_t)scheme_len, "http")) {
            resolved_port = 80;
        } else if (aic_rt_ascii_eq_lit_ci(scheme_ptr, (size_t)scheme_len, "https")) {
            resolved_port = 443;
        } else {
            return 4;
        }
    }
    if (resolved_port < 0 || resolved_port > 65535) {
        return 4;
    }

    int needs_brackets = aic_rt_url_host_needs_brackets(host_ptr, (size_t)host_len);
    char port_buf[32];
    int written = snprintf(port_buf, sizeof(port_buf), "%" PRId64, resolved_port);
    if (written <= 0 || (size_t)written >= sizeof(port_buf)) {
        return 7;
    }
    size_t total = (size_t)host_len + 1U + (size_t)written + (needs_brackets ? 2U : 0U);
    char* out = (char*)malloc(total + 1U);
    size_t pos = 0;
    if (needs_brackets) {
        out[pos++] = '[';
    }
    memcpy(out + pos, host_ptr, (size_t)host_len);
    pos += (size_t)host_len;
    if (needs_brackets) {
        out[pos++] = ']';
    }
    out[pos++] = ':';
    memcpy(out + pos, port_buf, (size_t)written);
    pos += (size_t)written;
    out[pos] = '\0';
    if (out_ptr != NULL) {
        *out_ptr = out;
    } else {
        free(out);
    }
    if (out_len != NULL) {
        *out_len = (int64_t)pos;
    }
    return 0;
}

static int aic_rt_http_is_token_char(char ch) {
    if (aic_rt_ascii_is_alnum(ch)) {
        return 1;
    }
    switch (ch) {
        case '!':
        case '#':
        case '$':
        case '%':
        case '&':
        case '\'':
        case '*':
        case '+':
        case '-':
        case '.':
        case '^':
        case '_':
        case '`':
        case '|':
        case '~':
            return 1;
        default:
            return 0;
    }
}

static int64_t aic_rt_http_copy_const(const char* text, char** out_ptr, int64_t* out_len) {
    size_t len = strlen(text);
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

int64_t aic_rt_http_parse_method(const char* text_ptr, int64_t text_len, int64_t text_cap, int64_t* out_tag) {
    (void)text_cap;
    if (out_tag != NULL) {
        *out_tag = 0;
    }
    if (text_len < 0 || (text_len > 0 && text_ptr == NULL)) {
        return 6;
    }
    if (text_len == 3 && memcmp(text_ptr, "GET", 3) == 0) {
        if (out_tag != NULL) {
            *out_tag = 0;
        }
        return 0;
    }
    if (text_len == 4 && memcmp(text_ptr, "HEAD", 4) == 0) {
        if (out_tag != NULL) {
            *out_tag = 1;
        }
        return 0;
    }
    if (text_len == 4 && memcmp(text_ptr, "POST", 4) == 0) {
        if (out_tag != NULL) {
            *out_tag = 2;
        }
        return 0;
    }
    if (text_len == 3 && memcmp(text_ptr, "PUT", 3) == 0) {
        if (out_tag != NULL) {
            *out_tag = 3;
        }
        return 0;
    }
    if (text_len == 5 && memcmp(text_ptr, "PATCH", 5) == 0) {
        if (out_tag != NULL) {
            *out_tag = 4;
        }
        return 0;
    }
    if (text_len == 6 && memcmp(text_ptr, "DELETE", 6) == 0) {
        if (out_tag != NULL) {
            *out_tag = 5;
        }
        return 0;
    }
    if (text_len == 7 && memcmp(text_ptr, "OPTIONS", 7) == 0) {
        if (out_tag != NULL) {
            *out_tag = 6;
        }
        return 0;
    }
    return 1;
}

int64_t aic_rt_http_method_name(int64_t method_tag, char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    switch (method_tag) {
        case 0:
            return aic_rt_http_copy_const("GET", out_ptr, out_len);
        case 1:
            return aic_rt_http_copy_const("HEAD", out_ptr, out_len);
        case 2:
            return aic_rt_http_copy_const("POST", out_ptr, out_len);
        case 3:
            return aic_rt_http_copy_const("PUT", out_ptr, out_len);
        case 4:
            return aic_rt_http_copy_const("PATCH", out_ptr, out_len);
        case 5:
            return aic_rt_http_copy_const("DELETE", out_ptr, out_len);
        case 6:
            return aic_rt_http_copy_const("OPTIONS", out_ptr, out_len);
        default:
            return 1;
    }
}

int64_t aic_rt_http_status_reason(int64_t status, char** out_ptr, int64_t* out_len) {
    if (out_ptr != NULL) {
        *out_ptr = NULL;
    }
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (status < 100 || status > 599) {
        return 2;
    }
    switch (status) {
        case 100:
            return aic_rt_http_copy_const("Continue", out_ptr, out_len);
        case 101:
            return aic_rt_http_copy_const("Switching Protocols", out_ptr, out_len);
        case 200:
            return aic_rt_http_copy_const("OK", out_ptr, out_len);
        case 201:
            return aic_rt_http_copy_const("Created", out_ptr, out_len);
        case 202:
            return aic_rt_http_copy_const("Accepted", out_ptr, out_len);
        case 204:
            return aic_rt_http_copy_const("No Content", out_ptr, out_len);
        case 301:
            return aic_rt_http_copy_const("Moved Permanently", out_ptr, out_len);
        case 302:
            return aic_rt_http_copy_const("Found", out_ptr, out_len);
        case 304:
            return aic_rt_http_copy_const("Not Modified", out_ptr, out_len);
        case 400:
            return aic_rt_http_copy_const("Bad Request", out_ptr, out_len);
        case 401:
            return aic_rt_http_copy_const("Unauthorized", out_ptr, out_len);
        case 403:
            return aic_rt_http_copy_const("Forbidden", out_ptr, out_len);
        case 404:
            return aic_rt_http_copy_const("Not Found", out_ptr, out_len);
        case 405:
            return aic_rt_http_copy_const("Method Not Allowed", out_ptr, out_len);
        case 409:
            return aic_rt_http_copy_const("Conflict", out_ptr, out_len);
        case 422:
            return aic_rt_http_copy_const("Unprocessable Entity", out_ptr, out_len);
        case 429:
            return aic_rt_http_copy_const("Too Many Requests", out_ptr, out_len);
        case 500:
            return aic_rt_http_copy_const("Internal Server Error", out_ptr, out_len);
        case 501:
            return aic_rt_http_copy_const("Not Implemented", out_ptr, out_len);
        case 502:
            return aic_rt_http_copy_const("Bad Gateway", out_ptr, out_len);
        case 503:
            return aic_rt_http_copy_const("Service Unavailable", out_ptr, out_len);
        default:
            return aic_rt_http_copy_const("Unknown", out_ptr, out_len);
    }
}

int64_t aic_rt_http_validate_header(
    const char* name_ptr,
    int64_t name_len,
    int64_t name_cap,
    const char* value_ptr,
    int64_t value_len,
    int64_t value_cap
) {
    (void)name_cap;
    (void)value_cap;
    if (name_len < 0 || value_len < 0) {
        return 6;
    }
    if ((name_len > 0 && name_ptr == NULL) || (value_len > 0 && value_ptr == NULL)) {
        return 6;
    }
    if (name_len == 0) {
        return 3;
    }
    for (size_t i = 0; i < (size_t)name_len; ++i) {
        if (!aic_rt_http_is_token_char(name_ptr[i])) {
            return 3;
        }
    }
    for (size_t i = 0; i < (size_t)value_len; ++i) {
        unsigned char ch = (unsigned char)value_ptr[i];
        if (ch == '\r' || ch == '\n' || ch == 0x7F) {
            return 4;
        }
        if (ch < 0x20 && ch != '\t') {
            return 4;
        }
    }
    return 0;
}

int64_t aic_rt_http_validate_target(const char* target_ptr, int64_t target_len, int64_t target_cap) {
    (void)target_cap;
    if (target_len < 0 || (target_len > 0 && target_ptr == NULL)) {
        return 6;
    }
    if (target_len == 0) {
        return 5;
    }
    if (aic_rt_url_has_control_or_space(target_ptr, (size_t)target_len)) {
        return 5;
    }
    if (target_ptr[0] == '/') {
        return 0;
    }
    int has_scheme = 0;
    for (size_t i = 1; i + 2 < (size_t)target_len; ++i) {
        if (target_ptr[i] == ':' && target_ptr[i + 1] == '/' && target_ptr[i + 2] == '/') {
            has_scheme = 1;
            break;
        }
    }
    if (!has_scheme) {
        return 5;
    }
    char* scheme = NULL;
    char* host = NULL;
    char* path = NULL;
    char* query = NULL;
    char* fragment = NULL;
    int64_t port = -1;
    int64_t rc = aic_rt_url_parse(
        target_ptr,
        target_len,
        target_cap,
        &scheme,
        NULL,
        &host,
        NULL,
        &port,
        &path,
        NULL,
        &query,
        NULL,
        &fragment,
        NULL
    );
    free(scheme);
    free(host);
    free(path);
    free(query);
    free(fragment);
    if (rc == 0) {
        return 0;
    }
    if (rc == 6) {
        return 6;
    }
    return 5;
}

static int64_t aic_rt_http_server_map_net_error(int64_t net_err) {
    if (net_err == 0) {
        return 0;
    }
    if (net_err == 4) {
        return 5;
    }
    return 8;
}

/* How long the wait for an operation goes on after the time of the operation. */
#define AIC_RT_HTTP_ASYNC_WAIT_MORE_MS 50

static int64_t aic_rt_http_server_async_recv(
    int64_t conn,
    int64_t max_bytes,
    int64_t timeout_ms,
    char** out_chunk,
    int64_t* out_chunk_len,
    int64_t* out_pos
) {
    int64_t op_handle = 0;
    int64_t rc = aic_rt_net_async_recv_submit(conn, max_bytes, timeout_ms, &op_handle);
    if (rc != 0) {
        return rc;
    }
    int64_t wait_ms = timeout_ms < INT64_MAX - AIC_RT_HTTP_ASYNC_WAIT_MORE_MS
        ? timeout_ms + AIC_RT_HTTP_ASYNC_WAIT_MORE_MS
        : INT64_MAX;
    rc = aic_rt_net_async_take_result(op_handle, 1, wait_ms, out_pos, out_chunk, out_chunk_len);
    (void)aic_rt_async_op_end(op_handle);
    return rc;
}

static int64_t aic_rt_http_server_async_send(
    int64_t conn,
    const char* payload_ptr,
    int64_t payload_len,
    int64_t* out_sent
) {
    int64_t sent = 0;
    int64_t op_handle = 0;
    int64_t rc =
        aic_rt_net_async_send_submit(conn, payload_ptr, payload_len, payload_len, &op_handle);
    if (rc == 0) {
        rc = aic_rt_net_async_wait_int(op_handle, 30000, &sent);
        if (rc == 4) {
            /* A send without an owner goes on. */
            int64_t cancelled = 0;
            (void)aic_rt_net_async_cancel(op_handle, &cancelled);
        }
        (void)aic_rt_async_op_end(op_handle);
    }
    if (out_sent != NULL) {
        *out_sent = rc == 0 ? sent : 0;
    }
    return rc;
}

#define AIC_RT_HTTP_REQUEST_LINE_BYTES_DEFAULT 8192L
#define AIC_RT_HTTP_REQUEST_LINE_BYTES_MAX (1024L * 1024L)
#define AIC_RT_HTTP_HEADER_BYTES_DEFAULT (32L * 1024L)
#define AIC_RT_HTTP_HEADER_BYTES_MAX (4L * 1024L * 1024L)
#define AIC_RT_HTTP_HEADER_COUNT_DEFAULT 128L
#define AIC_RT_HTTP_HEADER_COUNT_MAX 4096L
#define AIC_RT_HTTP_BODY_BYTES_DEFAULT (1024L * 1024L)
#define AIC_RT_HTTP_BODY_BYTES_MAX (256L * 1024L * 1024L)
#define AIC_RT_HTTP_READ_IDLE_MS_DEFAULT 1000L
#define AIC_RT_HTTP_READ_IDLE_MS_MAX (60L * 1000L)
#define AIC_RT_HTTP_READ_TOTAL_MS_DEFAULT (30L * 1000L)
#define AIC_RT_HTTP_READ_TOTAL_MS_MAX (5L * 60L * 1000L)

static int64_t aic_rt_http_request_line_bytes_limit = AIC_RT_HTTP_REQUEST_LINE_BYTES_DEFAULT;
static int64_t aic_rt_http_header_bytes_limit = AIC_RT_HTTP_HEADER_BYTES_DEFAULT;
static int64_t aic_rt_http_header_count_limit = AIC_RT_HTTP_HEADER_COUNT_DEFAULT;
static int64_t aic_rt_http_body_bytes_limit = AIC_RT_HTTP_BODY_BYTES_DEFAULT;
static int64_t aic_rt_http_read_idle_ms_limit = AIC_RT_HTTP_READ_IDLE_MS_DEFAULT;
static int64_t aic_rt_http_read_total_ms_limit = AIC_RT_HTTP_READ_TOTAL_MS_DEFAULT;
static pthread_once_t aic_rt_http_limits_once = PTHREAD_ONCE_INIT;

static void aic_rt_http_limits_init(void) {
    aic_rt_http_request_line_bytes_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_HTTP_REQUEST_LINE_BYTES",
        AIC_RT_HTTP_REQUEST_LINE_BYTES_DEFAULT,
        1,
        AIC_RT_HTTP_REQUEST_LINE_BYTES_MAX
    );
    aic_rt_http_header_bytes_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_HTTP_HEADER_BYTES",
        AIC_RT_HTTP_HEADER_BYTES_DEFAULT,
        1,
        AIC_RT_HTTP_HEADER_BYTES_MAX
    );
    aic_rt_http_header_count_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_HTTP_HEADER_COUNT",
        AIC_RT_HTTP_HEADER_COUNT_DEFAULT,
        1,
        AIC_RT_HTTP_HEADER_COUNT_MAX
    );
    aic_rt_http_body_bytes_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_HTTP_BODY_BYTES",
        AIC_RT_HTTP_BODY_BYTES_DEFAULT,
        1,
        AIC_RT_HTTP_BODY_BYTES_MAX
    );
    aic_rt_http_read_idle_ms_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_HTTP_READ_IDLE_MS",
        AIC_RT_HTTP_READ_IDLE_MS_DEFAULT,
        1,
        AIC_RT_HTTP_READ_IDLE_MS_MAX
    );
    aic_rt_http_read_total_ms_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_HTTP_READ_TOTAL_MS",
        AIC_RT_HTTP_READ_TOTAL_MS_DEFAULT,
        1,
        AIC_RT_HTTP_READ_TOTAL_MS_MAX
    );
}

static void aic_rt_http_limits_ensure(void) {
    (void)pthread_once(&aic_rt_http_limits_once, aic_rt_http_limits_init);
}

static int64_t aic_rt_http_now_ms(void) {
#ifdef CLOCK_MONOTONIC
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) == 0) {
        int64_t sec_ms = (int64_t)now.tv_sec * 1000L;
        int64_t nsec_ms = (int64_t)(now.tv_nsec / 1000000L);
        return sec_ms + nsec_ms;
    }
#endif
    return -1;
}

static int aic_rt_http_server_parse_decimal(const char* ptr, size_t len, int64_t* out_value) {
    if (out_value != NULL) {
        *out_value = 0;
    }
    if (ptr == NULL || len == 0) {
        return 0;
    }
    int64_t value = 0;
    for (size_t i = 0; i < len; ++i) {
        if (!aic_rt_ascii_is_digit(ptr[i])) {
            return 0;
        }
        int digit = ptr[i] - '0';
        if (value > (INT64_MAX - digit) / 10) {
            return 0;
        }
        value = (value * 10) + digit;
    }
    if (out_value != NULL) {
        *out_value = value;
    }
    return 1;
}

static int aic_rt_http_server_hex_value(char ch) {
    if (ch >= '0' && ch <= '9') {
        return ch - '0';
    }
    if (ch >= 'a' && ch <= 'f') {
        return 10 + (ch - 'a');
    }
    if (ch >= 'A' && ch <= 'F') {
        return 10 + (ch - 'A');
    }
    return -1;
}

static int aic_rt_http_server_parse_transfer_encoding(
    const char* value_ptr,
    size_t value_len,
    int* out_chunked
) {
    if (out_chunked != NULL) {
        *out_chunked = 0;
    }
    if (value_ptr == NULL || value_len == 0) {
        return 0;
    }

    size_t cursor = 0;
    int token_count = 0;
    while (cursor < value_len) {
        while (cursor < value_len && (value_ptr[cursor] == ' ' || value_ptr[cursor] == '\t')) {
            cursor++;
        }
        size_t token_start = cursor;
        while (cursor < value_len && value_ptr[cursor] != ',') {
            cursor++;
        }
        size_t token_end = cursor;
        while (token_end > token_start &&
               (value_ptr[token_end - 1] == ' ' || value_ptr[token_end - 1] == '\t')) {
            token_end--;
        }
        if (token_end == token_start) {
            return 0;
        }
        token_count++;
        if (token_count != 1 ||
            !aic_rt_ascii_eq_lit_ci(value_ptr + token_start, token_end - token_start, "chunked")) {
            return 0;
        }
        if (cursor < value_len && value_ptr[cursor] == ',') {
            cursor++;
        }
    }

    if (token_count != 1) {
        return 0;
    }
    if (out_chunked != NULL) {
        *out_chunked = 1;
    }
    return 1;
}

/* Whether `token`, in lower case, is an item of a list with commas. The case of the
 * list does not matter. */
static int aic_rt_http_server_list_has(const char* list, size_t len, const char* token) {
    size_t start = 0;
    while (start < len) {
        size_t end = start;
        while (end < len && list[end] != ',') {
            end++;
        }
        size_t next = end + 1;
        while (start < end && (list[start] == ' ' || list[start] == '\t')) {
            start++;
        }
        while (end > start && (list[end - 1] == ' ' || list[end - 1] == '\t')) {
            end--;
        }
        if (aic_rt_ascii_eq_lit_ci(list + start, end - start, token)) {
            return 1;
        }
        start = next;
    }
    return 0;
}

/* The length of the empty lines before a request. They do not count as a part of
 * it: some clients send one after a body (RFC 9112, 2.2). */
static size_t aic_rt_http_server_empty_lines(const char* bytes, size_t len) {
    size_t skipped = 0;
    while (skipped < len && (bytes[skipped] == '\r' || bytes[skipped] == '\n')) {
        skipped++;
    }
    return skipped;
}

/* What a request says about its answer: the connection stays open afterwards, the
 * answer has to say so (HTTP/1.0), the answer has no body (HEAD). */
#define AIC_RT_HTTP_ANSWER_STAYS_OPEN 1
#define AIC_RT_HTTP_ANSWER_SAYS_OPEN 2
#define AIC_RT_HTTP_ANSWER_NO_BODY 4

/* What the headers of a request say about the connection. */
#define AIC_RT_HTTP_SAYS_CLOSE 1
#define AIC_RT_HTTP_SAYS_KEEP_ALIVE 2
#define AIC_RT_HTTP_SAYS_WAIT 4

/*
 * Returns:
 *   0 => complete and valid chunked body
 *   1 => syntactically valid prefix but incomplete payload
 *   2 => malformed chunk framing
 *   3 => decoded body exceeds configured body limit
 */
static int aic_rt_http_server_chunked_parse(
    const char* body_ptr,
    size_t body_len,
    char* decoded_out,
    size_t decoded_cap,
    size_t max_decoded,
    size_t* out_wire_len,
    size_t* out_decoded_len
) {
    if (out_wire_len != NULL) {
        *out_wire_len = 0;
    }
    if (out_decoded_len != NULL) {
        *out_decoded_len = 0;
    }
    if (body_len > 0 && body_ptr == NULL) {
        return 2;
    }

    size_t cursor = 0;
    size_t decoded_written = 0;
    while (1) {
        size_t size_start = cursor;
        while (cursor < body_len && body_ptr[cursor] != '\r') {
            if (body_ptr[cursor] == '\n') {
                return 2;
            }
            cursor++;
        }
        if (cursor >= body_len || cursor + 1 >= body_len) {
            return 1;
        }
        if (body_ptr[cursor + 1] != '\n') {
            return 2;
        }

        size_t line_end = cursor;
        size_t ext_start = size_start;
        while (ext_start < line_end && body_ptr[ext_start] != ';') {
            ext_start++;
        }
        if (ext_start == size_start) {
            return 2;
        }

        size_t chunk_size = 0;
        for (size_t i = size_start; i < ext_start; ++i) {
            int hv = aic_rt_http_server_hex_value(body_ptr[i]);
            if (hv < 0) {
                return 2;
            }
            if (chunk_size > (SIZE_MAX - (size_t)hv) / 16) {
                return 2;
            }
            chunk_size = (chunk_size * 16) + (size_t)hv;
        }

        cursor += 2; /* consume CRLF after the chunk-size line */

        if (chunk_size == 0) {
            while (1) {
                size_t trailer_start = cursor;
                while (cursor < body_len && body_ptr[cursor] != '\r') {
                    if (body_ptr[cursor] == '\n') {
                        return 2;
                    }
                    cursor++;
                }
                if (cursor >= body_len || cursor + 1 >= body_len) {
                    return 1;
                }
                if (body_ptr[cursor + 1] != '\n') {
                    return 2;
                }
                if (cursor == trailer_start) {
                    cursor += 2;
                    if (out_wire_len != NULL) {
                        *out_wire_len = cursor;
                    }
                    if (out_decoded_len != NULL) {
                        *out_decoded_len = decoded_written;
                    }
                    return 0;
                }
                size_t colon = trailer_start;
                while (colon < cursor && body_ptr[colon] != ':') {
                    colon++;
                }
                if (colon == trailer_start || colon >= cursor) {
                    return 2;
                }
                cursor += 2;
            }
        }

        if (chunk_size > (SIZE_MAX - decoded_written)) {
            return 2;
        }
        if (decoded_written + chunk_size > max_decoded) {
            return 3;
        }
        if (cursor + chunk_size > body_len) {
            return 1;
        }
        if (decoded_out != NULL) {
            if (decoded_written + chunk_size > decoded_cap) {
                return 2;
            }
            memcpy(decoded_out + decoded_written, body_ptr + cursor, chunk_size);
        }
        cursor += chunk_size;
        if (cursor + 1 >= body_len) {
            return 1;
        }
        if (body_ptr[cursor] != '\r' || body_ptr[cursor + 1] != '\n') {
            return 2;
        }
        cursor += 2;
        decoded_written += chunk_size;
    }
}

static int aic_rt_http_server_find_header_delimiter(
    const char* payload,
    size_t payload_len,
    size_t* out_marker,
    size_t* out_delimiter_len
) {
    if (out_marker != NULL) {
        *out_marker = SIZE_MAX;
    }
    if (out_delimiter_len != NULL) {
        *out_delimiter_len = 0;
    }
    if (payload == NULL || payload_len == 0) {
        return 0;
    }
    for (size_t i = 0; i < payload_len; ++i) {
        if (i + 3 < payload_len &&
            payload[i] == '\r' &&
            payload[i + 1] == '\n' &&
            payload[i + 2] == '\r' &&
            payload[i + 3] == '\n') {
            if (out_marker != NULL) {
                *out_marker = i;
            }
            if (out_delimiter_len != NULL) {
                *out_delimiter_len = 4;
            }
            return 1;
        }
        if (i + 1 < payload_len && payload[i] == '\n' && payload[i + 1] == '\n') {
            if (out_marker != NULL) {
                *out_marker = i;
            }
            if (out_delimiter_len != NULL) {
                *out_delimiter_len = 2;
            }
            return 1;
        }
    }
    return 0;
}

static int64_t aic_rt_http_server_query_to_map(const char* query_ptr, size_t query_len, int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    int64_t handle = 0;
    if (aic_rt_map_new(&aic_rt_map_strings, &handle) != 0) {
        return 9;
    }
    if (out_handle != NULL) {
        *out_handle = handle;
    }
    if (query_len == 0) {
        return 0;
    }
    if (query_ptr == NULL) {
        return 1;
    }
    size_t cursor = 0;
    while (cursor <= query_len) {
        size_t segment_end = cursor;
        while (segment_end < query_len && query_ptr[segment_end] != '&') {
            segment_end++;
        }
        if (segment_end > cursor) {
            size_t eq = cursor;
            while (eq < segment_end && query_ptr[eq] != '=') {
                eq++;
            }
            const char* key_ptr = query_ptr + cursor;
            size_t key_len = eq - cursor;
            const char* value_ptr = eq < segment_end ? query_ptr + eq + 1 : query_ptr + segment_end;
            size_t value_len = eq < segment_end ? segment_end - (eq + 1) : 0;
            if (key_len > 0) {
                int64_t rc = aic_rt_map_insert_string(
                    handle,
                    key_ptr,
                    (int64_t)key_len,
                    (int64_t)key_len,
                    value_ptr,
                    (int64_t)value_len,
                    (int64_t)value_len
                );
                if (rc != 0) {
                    return 9;
                }
            }
        }
        if (segment_end >= query_len) {
            break;
        }
        cursor = segment_end + 1;
    }
    return 0;
}

static int64_t aic_rt_http_server_headers_to_map(
    const char* headers_ptr,
    size_t headers_len,
    int64_t* out_handle,
    int64_t* out_content_length,
    int* out_has_content_length,
    int* out_has_chunked_transfer,
    int* out_says,
    int64_t header_count_limit
) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    if (out_content_length != NULL) {
        *out_content_length = 0;
    }
    if (out_has_content_length != NULL) {
        *out_has_content_length = 0;
    }
    if (out_has_chunked_transfer != NULL) {
        *out_has_chunked_transfer = 0;
    }
    int64_t handle = 0;
    if (aic_rt_map_new(&aic_rt_map_strings, &handle) != 0) {
        return 9;
    }
    if (out_handle != NULL) {
        *out_handle = handle;
    }
    if (headers_len == 0) {
        return 0;
    }
    if (headers_ptr == NULL) {
        return 1;
    }

    int seen_content_length = 0;
    int64_t seen_content_length_value = 0;
    int seen_transfer_encoding = 0;
    int seen_chunked_transfer = 0;
    int64_t header_count = 0;
    size_t cursor = 0;
    while (cursor < headers_len) {
        size_t line_end = cursor;
        while (line_end < headers_len && headers_ptr[line_end] != '\n') {
            line_end++;
        }
        size_t next_cursor = line_end < headers_len ? (line_end + 1) : headers_len;
        size_t logical_end = line_end;
        if (logical_end > cursor && headers_ptr[logical_end - 1] == '\r') {
            logical_end--;
        }
        if (logical_end == cursor) {
            cursor = next_cursor;
            continue;
        }
        header_count += 1;
        if (header_count > header_count_limit) {
            return 3;
        }

        size_t colon = cursor;
        while (colon < logical_end && headers_ptr[colon] != ':') {
            colon++;
        }
        if (colon == cursor || colon >= logical_end) {
            return 3;
        }

        const char* raw_name_ptr = headers_ptr + cursor;
        size_t raw_name_len = colon - cursor;
        size_t value_start = colon + 1;
        while (value_start < logical_end &&
               (headers_ptr[value_start] == ' ' || headers_ptr[value_start] == '\t')) {
            value_start++;
        }
        size_t value_end = logical_end;
        while (value_end > value_start &&
               (headers_ptr[value_end - 1] == ' ' || headers_ptr[value_end - 1] == '\t')) {
            value_end--;
        }
        const char* value_ptr = headers_ptr + value_start;
        size_t value_len = value_end - value_start;

        int64_t valid = aic_rt_http_validate_header(
            raw_name_ptr,
            (int64_t)raw_name_len,
            (int64_t)raw_name_len,
            value_ptr,
            (int64_t)value_len,
            (int64_t)value_len
        );
        if (valid != 0) {
            return 3;
        }

        char* lower_name = aic_rt_copy_bytes(raw_name_ptr, raw_name_len);
        for (size_t i = 0; i < raw_name_len; ++i) {
            lower_name[i] = aic_rt_ascii_lower(lower_name[i]);
        }

        int64_t insert_rc = aic_rt_map_insert_string(
            handle,
            lower_name,
            (int64_t)raw_name_len,
            (int64_t)raw_name_len,
            value_ptr,
            (int64_t)value_len,
            (int64_t)value_len
        );
        if (insert_rc != 0) {
            free(lower_name);
            return 9;
        }

        if (aic_rt_ascii_eq_lit_ci(lower_name, raw_name_len, "content-length")) {
            int64_t parsed = 0;
            int parsed_ok = aic_rt_http_server_parse_decimal(value_ptr, value_len, &parsed);
            if (!parsed_ok) {
                free(lower_name);
                return 3;
            }
            if (seen_content_length && parsed != seen_content_length_value) {
                free(lower_name);
                return 3;
            }
            seen_content_length = 1;
            seen_content_length_value = parsed;
            if (out_content_length != NULL) {
                *out_content_length = parsed;
            }
            if (out_has_content_length != NULL) {
                *out_has_content_length = 1;
            }
        } else if (aic_rt_ascii_eq_lit_ci(lower_name, raw_name_len, "transfer-encoding")) {
            int parsed_chunked = 0;
            int parsed_ok =
                aic_rt_http_server_parse_transfer_encoding(value_ptr, value_len, &parsed_chunked);
            if (!parsed_ok || !parsed_chunked || seen_transfer_encoding) {
                free(lower_name);
                return 3;
            }
            seen_transfer_encoding = 1;
            seen_chunked_transfer = 1;
            if (out_has_chunked_transfer != NULL) {
                *out_has_chunked_transfer = 1;
            }
        } else if (aic_rt_ascii_eq_lit_ci(lower_name, raw_name_len, "connection")) {
            if (aic_rt_http_server_list_has(value_ptr, value_len, "close")) {
                *out_says |= AIC_RT_HTTP_SAYS_CLOSE;
            }
            if (aic_rt_http_server_list_has(value_ptr, value_len, "keep-alive")) {
                *out_says |= AIC_RT_HTTP_SAYS_KEEP_ALIVE;
            }
        } else if (aic_rt_ascii_eq_lit_ci(lower_name, raw_name_len, "expect")) {
            if (aic_rt_http_server_list_has(value_ptr, value_len, "100-continue")) {
                *out_says |= AIC_RT_HTTP_SAYS_WAIT;
            }
        }

        free(lower_name);
        cursor = next_cursor;
    }

    if (seen_chunked_transfer && seen_content_length) {
        return 3;
    }

    return 0;
}

int64_t aic_rt_http_server_listen(const char* addr_ptr, int64_t addr_len, int64_t addr_cap, int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    int64_t rc = aic_rt_net_tcp_listen(addr_ptr, addr_len, addr_cap, out_handle);
    return aic_rt_http_server_map_net_error(rc);
}

int64_t aic_rt_http_server_accept(int64_t listener, int64_t timeout_ms, int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    int64_t rc = aic_rt_net_tcp_accept(listener, timeout_ms, out_handle);
    return aic_rt_http_server_map_net_error(rc);
}

/* Notes what a request says about its answer, and gives the bytes after it back.
 * `rest_pos` is their position in the stream. */
static int64_t aic_rt_http_server_end_read(
    int64_t conn,
    int answer,
    int64_t rest_pos,
    const char* rest,
    size_t rest_len
) {
    AIC_RT_USE_SOCKET(slot, conn);
    if (slot == NULL) {
        return 8;
    }
    atomic_store(&slot->http_answer, answer);
    return aic_rt_net_keep(conn, rest_pos, rest, rest_len);
}

static int aic_rt_http_server_answer_of(int64_t conn) {
    AIC_RT_USE_SOCKET(slot, conn);
    return slot == NULL ? 0 : atomic_load(&slot->http_answer);
}

/* What the last request says about the connection: 0 the answer is the last one, 1
 * the connection stays open, 2 it stays open and the answer has to say so. */
int64_t aic_rt_http_server_persistence(int64_t conn, int64_t* out_mode) {
    int answer = aic_rt_http_server_answer_of(conn);
    if ((answer & AIC_RT_HTTP_ANSWER_STAYS_OPEN) == 0) {
        *out_mode = 0;
    } else {
        *out_mode = (answer & AIC_RT_HTTP_ANSWER_SAYS_OPEN) == 0 ? 1 : 2;
    }
    return 0;
}

/* Waits for the first byte of the next request, which stays for the read of the
 * request. `*out_ready` is 0 when the connection ended or no request began in time.
 * The time between two requests is not idle time inside of a request, so the limit
 * AIC_RT_LIMIT_HTTP_READ_IDLE_MS does not count here. */
int64_t aic_rt_http_server_wait_request(int64_t conn, int64_t timeout_ms, int64_t* out_ready) {
    *out_ready = 0;
    if (timeout_ms < 0) {
        return 8;
    }
    aic_rt_http_limits_ensure();
    int64_t deadline_ms =
        aic_rt_net_deadline(timeout_ms > 0 ? timeout_ms : aic_rt_http_read_total_ms_limit);
    for (;;) {
        char* chunk = NULL;
        int64_t chunk_len = 0;
        int64_t pos = 0;
        int64_t rc = aic_rt_net_tcp_recv_at(
            conn, 8192, aic_rt_net_time_left(deadline_ms), &chunk, &chunk_len, &pos
        );
        if (rc != 0) {
            return rc == 4 || rc == 8 ? 0 : aic_rt_http_server_map_net_error(rc);
        }
        size_t skipped = aic_rt_http_server_empty_lines(chunk, (size_t)chunk_len);
        size_t rest = (size_t)chunk_len - skipped;
        rc = aic_rt_net_keep(conn, pos + (int64_t)skipped, chunk + skipped, rest);
        free(chunk);
        if (rest > 0) {
            *out_ready = rc == 0;
            return 0;
        }
    }
}

static int64_t aic_rt_http_server_send(
    int is_async,
    int64_t conn,
    const char* wire,
    size_t wire_len,
    int64_t* out_sent
) {
    int64_t len = (int64_t)wire_len;
    return is_async ? aic_rt_http_server_async_send(conn, wire, len, out_sent)
                    : aic_rt_net_tcp_send(conn, wire, len, len, out_sent);
}

static int64_t aic_rt_http_server_read_request_parts(
    int is_async,
    int64_t conn,
    int64_t max_bytes,
    int64_t timeout_ms,
    char** out_method_ptr,
    int64_t* out_method_len,
    char** out_path_ptr,
    int64_t* out_path_len,
    int64_t* out_query_handle,
    int64_t* out_headers_handle,
    char** out_body_ptr,
    int64_t* out_body_len
) {
    if (out_method_ptr != NULL) {
        *out_method_ptr = NULL;
    }
    if (out_method_len != NULL) {
        *out_method_len = 0;
    }
    if (out_path_ptr != NULL) {
        *out_path_ptr = NULL;
    }
    if (out_path_len != NULL) {
        *out_path_len = 0;
    }
    if (out_body_ptr != NULL) {
        *out_body_ptr = NULL;
    }
    if (out_body_len != NULL) {
        *out_body_len = 0;
    }
    if (max_bytes <= 0) {
        return 7;
    }
    if (timeout_ms < 0) {
        return 8;
    }
    aic_rt_http_limits_ensure();

    size_t request_line_limit = (size_t)aic_rt_http_request_line_bytes_limit;
    size_t header_bytes_limit = (size_t)aic_rt_http_header_bytes_limit;
    int64_t header_count_limit = aic_rt_http_header_count_limit;
    size_t body_bytes_limit = (size_t)aic_rt_http_body_bytes_limit;
    int64_t read_idle_ms_limit = aic_rt_http_read_idle_ms_limit;
    int64_t effective_total_timeout_ms =
        timeout_ms > 0 ? timeout_ms : aic_rt_http_read_total_ms_limit;
    int64_t deadline_ms = -1;
    if (effective_total_timeout_ms > 0) {
        int64_t now_ms = aic_rt_http_now_ms();
        if (now_ms >= 0) {
            if (effective_total_timeout_ms > INT64_MAX - now_ms) {
                deadline_ms = INT64_MAX;
            } else {
                deadline_ms = now_ms + effective_total_timeout_ms;
            }
        }
    }

    size_t max_payload = (size_t)max_bytes;
    char* payload = (char*)malloc(max_payload + 1);
    size_t payload_n = 0;
    int64_t end_pos = 0; /* the position after the payload in the stream */
    payload[0] = '\0';

    size_t header_marker = SIZE_MAX;
    size_t delimiter_len = 0;
    size_t line_end = SIZE_MAX;
    int64_t content_length = 0;
    int has_content_length = 0;
    int has_chunked_transfer = 0;
    int says = 0;
    int headers_parsed = 0;

    while (1) {
        if (header_marker != SIZE_MAX) {
            if (!headers_parsed) {
                line_end = 0;
                while (line_end < header_marker && payload[line_end] != '\n') {
                    line_end++;
                }
                size_t request_line_len = line_end;
                if (request_line_len > 0 && payload[request_line_len - 1] == '\r') {
                    request_line_len--;
                }
                if (request_line_len > request_line_limit) {
                    free(payload);
                    return 1;
                }

                /* A request can have no headers. */
                size_t headers_start = line_end < header_marker ? line_end + 1 : header_marker;
                size_t headers_len = header_marker - headers_start;
                if (headers_len > header_bytes_limit) {
                    free(payload);
                    return 3;
                }
                int64_t headers_rc = aic_rt_http_server_headers_to_map(
                    payload + headers_start,
                    headers_len,
                    out_headers_handle,
                    &content_length,
                    &has_content_length,
                    &has_chunked_transfer,
                    &says,
                    header_count_limit
                );
                if (headers_rc != 0) {
                    free(payload);
                    return headers_rc;
                }
                headers_parsed = 1;

                if (has_content_length) {
                    size_t body_start = header_marker + delimiter_len;
                    if (content_length < 0 ||
                        (size_t)content_length > body_bytes_limit ||
                        body_start > max_payload ||
                        (size_t)content_length > (max_payload - body_start)) {
                        free(payload);
                        return 7;
                    }
                }
            }

            size_t body_start = header_marker + delimiter_len;
            size_t available_body = body_start <= payload_n ? (payload_n - body_start) : 0;
            if (has_chunked_transfer) {
                size_t wire_len = 0;
                size_t decoded_len = 0;
                int chunk_rc = aic_rt_http_server_chunked_parse(
                    payload + body_start,
                    available_body,
                    NULL,
                    0,
                    body_bytes_limit,
                    &wire_len,
                    &decoded_len
                );
                if (chunk_rc == 0) {
                    break;
                }
                if (chunk_rc == 2) {
                    free(payload);
                    return 1;
                }
                if (chunk_rc == 3) {
                    free(payload);
                    return 7;
                }
            } else if (has_content_length && available_body >= (size_t)content_length) {
                break;
            } else if (!has_content_length) {
                break;
            }
        }

        if (payload_n >= max_payload) {
            free(payload);
            return 7;
        }

        if (line_end == SIZE_MAX) {
            for (size_t i = 0; i < payload_n; ++i) {
                if (payload[i] == '\n') {
                    line_end = i;
                    break;
                }
            }
            if (line_end == SIZE_MAX) {
                if (payload_n > request_line_limit) {
                    free(payload);
                    return 1;
                }
            } else {
                size_t request_line_len = line_end;
                if (request_line_len > 0 && payload[request_line_len - 1] == '\r') {
                    request_line_len--;
                }
                if (request_line_len > request_line_limit) {
                    free(payload);
                    return 1;
                }
            }
        }
        if (header_marker == SIZE_MAX && line_end != SIZE_MAX && line_end + 1 <= payload_n) {
            size_t header_prefix_len = payload_n - (line_end + 1);
            if (header_prefix_len > header_bytes_limit + 4) {
                free(payload);
                return 3;
            }
        }

        /* The client keeps the body back until the server wants it. HTTP/1.0 does not
         * know this answer. */
        if ((says & AIC_RT_HTTP_SAYS_WAIT) != 0) {
            says &= ~AIC_RT_HTTP_SAYS_WAIT;
            size_t version_end = line_end > 0 && payload[line_end - 1] == '\r' ? line_end - 1 : line_end;
            int is_new = version_end >= 8 && memcmp(payload + version_end - 8, "HTTP/1.1", 8) == 0;
            if (is_new && payload_n == header_marker + delimiter_len) {
                static const char go_on[] = "HTTP/1.1 100 Continue\r\n\r\n";
                int64_t send_rc =
                    aic_rt_http_server_send(is_async, conn, go_on, sizeof(go_on) - 1, NULL);
                if (send_rc != 0) {
                    free(payload);
                    return aic_rt_http_server_map_net_error(send_rc);
                }
            }
        }

        int64_t recv_timeout_ms = read_idle_ms_limit;
        if (deadline_ms >= 0) {
            int64_t now_ms = aic_rt_http_now_ms();
            if (now_ms >= 0) {
                if (now_ms >= deadline_ms) {
                    free(payload);
                    return 5;
                }
                int64_t remaining_deadline = deadline_ms - now_ms;
                if (recv_timeout_ms > remaining_deadline) {
                    recv_timeout_ms = remaining_deadline;
                }
            }
        }
        if (recv_timeout_ms <= 0) {
            free(payload);
            return 5;
        }

        int64_t remaining = (int64_t)(max_payload - payload_n);
        char* chunk = NULL;
        int64_t chunk_len = 0;
        int64_t chunk_pos = 0;
        int64_t recv_rc = (is_async ? aic_rt_http_server_async_recv : aic_rt_net_tcp_recv_at)(
            conn, remaining, recv_timeout_ms, &chunk, &chunk_len, &chunk_pos
        );
        if (recv_rc != 0) {
            free(chunk);
            free(payload);
            if (recv_rc == 4) {
                return 5;
            }
            if (recv_rc == 8) {
                return 6;
            }
            return 8;
        }
        if (chunk == NULL || chunk_len <= 0) {
            free(chunk);
            free(payload);
            return 6;
        }

        size_t chunk_n = (size_t)chunk_len;
        if (chunk_n > (max_payload - payload_n)) {
            free(chunk);
            free(payload);
            return 7;
        }
        size_t skipped = payload_n == 0 ? aic_rt_http_server_empty_lines(chunk, chunk_n) : 0;
        memcpy(payload + payload_n, chunk + skipped, chunk_n - skipped);
        payload_n += chunk_n - skipped;
        payload[payload_n] = '\0';
        end_pos = chunk_pos + (int64_t)chunk_n;
        free(chunk);

        if (header_marker == SIZE_MAX) {
            size_t found_marker = SIZE_MAX;
            size_t found_delim = 0;
            if (aic_rt_http_server_find_header_delimiter(payload, payload_n, &found_marker, &found_delim)) {
                header_marker = found_marker;
                delimiter_len = found_delim;
            }
        }

        if (line_end != SIZE_MAX) {
            size_t request_line_len = line_end;
            if (request_line_len > 0 && payload[request_line_len - 1] == '\r') {
                request_line_len--;
            }
            if (request_line_len > request_line_limit) {
                free(payload);
                return 1;
            }
        }
        if (header_marker == SIZE_MAX && line_end != SIZE_MAX && line_end + 1 <= payload_n) {
            size_t header_prefix_len = payload_n - (line_end + 1);
            if (header_prefix_len > header_bytes_limit + 4) {
                free(payload);
                return 3;
            }
        }
    }

    if (header_marker == SIZE_MAX || line_end == SIZE_MAX) {
        free(payload);
        return 1;
    }

    size_t request_line_end = line_end;
    if (request_line_end > 0 && payload[request_line_end - 1] == '\r') {
        request_line_end--;
    }

    size_t sp1 = 0;
    while (sp1 < request_line_end && payload[sp1] != ' ') {
        sp1++;
    }
    if (sp1 == 0 || sp1 >= request_line_end) {
        free(payload);
        return 1;
    }
    size_t sp2 = sp1 + 1;
    while (sp2 < request_line_end && payload[sp2] != ' ') {
        sp2++;
    }
    if (sp2 <= sp1 + 1 || sp2 >= request_line_end) {
        free(payload);
        return 1;
    }

    const char* method_ptr = payload;
    size_t method_len = sp1;
    const char* target_ptr = payload + sp1 + 1;
    size_t target_len = sp2 - (sp1 + 1);
    const char* version_ptr = payload + sp2 + 1;
    size_t version_len = request_line_end - (sp2 + 1);
    if (!((version_len == 8 && memcmp(version_ptr, "HTTP/1.1", 8) == 0) ||
          (version_len == 8 && memcmp(version_ptr, "HTTP/1.0", 8) == 0))) {
        free(payload);
        return 1;
    }
    if (has_chunked_transfer && memcmp(version_ptr, "HTTP/1.1", 8) != 0) {
        free(payload);
        return 3;
    }
    /* HTTP/1.1 stays open and HTTP/1.0 ends, when the request does not say it. */
    int is_old = memcmp(version_ptr, "HTTP/1.0", 8) == 0;
    int answer = 0;
    if ((says & AIC_RT_HTTP_SAYS_CLOSE) == 0 &&
        (!is_old || (says & AIC_RT_HTTP_SAYS_KEEP_ALIVE) != 0)) {
        answer |= AIC_RT_HTTP_ANSWER_STAYS_OPEN;
        answer |= is_old ? AIC_RT_HTTP_ANSWER_SAYS_OPEN : 0;
    }

    int64_t method_tag = 0;
    if (aic_rt_http_parse_method(method_ptr, (int64_t)method_len, (int64_t)method_len, &method_tag) != 0) {
        free(payload);
        return 2;
    }
    if (aic_rt_http_validate_target(target_ptr, (int64_t)target_len, (int64_t)target_len) != 0) {
        free(payload);
        return 4;
    }

    if (method_len == 4 && memcmp(method_ptr, "HEAD", 4) == 0) {
        answer |= AIC_RT_HTTP_ANSWER_NO_BODY;
    }

    char* method_owned = aic_rt_copy_bytes(method_ptr, method_len);

    char* path_owned = NULL;
    const char* query_src = NULL;
    size_t query_len = 0;
    char* query_owned = NULL;

    if (target_len > 0 && target_ptr[0] == '/') {
        size_t qmark = 0;
        while (qmark < target_len && target_ptr[qmark] != '?') {
            qmark++;
        }
        size_t path_len = qmark;
        if (path_len == 0) {
            path_owned = aic_rt_copy_bytes("/", 1);
        } else {
            path_owned = aic_rt_copy_bytes(target_ptr, path_len);
        }
        if (qmark < target_len) {
            query_src = target_ptr + qmark + 1;
            query_len = target_len - (qmark + 1);
        }
    } else {
        char* scheme = NULL;
        char* host = NULL;
        char* fragment = NULL;
        int64_t path_len_long = 0;
        int64_t query_len_long = 0;
        int64_t parse_rc = aic_rt_url_parse(
            target_ptr,
            (int64_t)target_len,
            (int64_t)target_len,
            &scheme,
            NULL,
            &host,
            NULL,
            NULL,
            &path_owned,
            &path_len_long,
            &query_owned,
            &query_len_long,
            &fragment,
            NULL
        );
        free(scheme);
        free(host);
        free(fragment);
        if (parse_rc != 0) {
            free(path_owned);
            free(query_owned);
            free(method_owned);
            free(payload);
            return 4;
        }
        if (path_len_long <= 0) {
            free(path_owned);
            path_owned = aic_rt_copy_bytes("/", 1);
        }
        query_src = query_owned;
        query_len = query_len_long > 0 ? (size_t)query_len_long : 0;
    }

    int64_t query_rc = aic_rt_http_server_query_to_map(query_src, query_len, out_query_handle);
    if (query_rc != 0) {
        free(query_owned);
        free(path_owned);
        free(method_owned);
        free(payload);
        return query_rc;
    }
    free(query_owned);

    size_t body_start = header_marker + delimiter_len;
    size_t available_body = body_start <= payload_n ? (payload_n - body_start) : 0;
    size_t body_len = 0;
    size_t request_end = body_start;
    char* body_owned = NULL;
    if (has_chunked_transfer) {
        size_t wire_len = 0;
        size_t decoded_len = 0;
        int chunk_rc = aic_rt_http_server_chunked_parse(
            payload + body_start,
            available_body,
            NULL,
            0,
            body_bytes_limit,
            &wire_len,
            &decoded_len
        );
        if (chunk_rc == 1) {
            free(path_owned);
            free(method_owned);
            free(payload);
            return 6;
        }
        if (chunk_rc == 2) {
            free(path_owned);
            free(method_owned);
            free(payload);
            return 1;
        }
        if (chunk_rc == 3) {
            free(path_owned);
            free(method_owned);
            free(payload);
            return 7;
        }
        body_owned = (char*)malloc(decoded_len + 1);
        int copy_rc = aic_rt_http_server_chunked_parse(
            payload + body_start,
            available_body,
            body_owned,
            decoded_len,
            body_bytes_limit,
            &wire_len,
            &decoded_len
        );
        if (copy_rc != 0) {
            free(body_owned);
            free(path_owned);
            free(method_owned);
            free(payload);
            if (copy_rc == 1) {
                return 6;
            }
            if (copy_rc == 3) {
                return 7;
            }
            return 1;
        }
        body_len = decoded_len;
        body_owned[body_len] = '\0';
        request_end += wire_len;
    } else {
        if (has_content_length) {
            body_len = (size_t)content_length;
            if (available_body < body_len) {
                free(path_owned);
                free(method_owned);
                free(payload);
                return 6;
            }
        }
        if (body_len > body_bytes_limit) {
            free(path_owned);
            free(method_owned);
            free(payload);
            return 7;
        }
        body_owned = aic_rt_copy_bytes(payload + body_start, body_len);
        request_end += body_len;
    }
    /* What follows belongs to the next read, for example the next request. */
    int64_t keep_rc = aic_rt_http_server_end_read(
        conn,
        answer,
        end_pos - (int64_t)(payload_n - request_end),
        payload + request_end,
        payload_n - request_end
    );
    free(payload);
    if (keep_rc != 0) {
        free(body_owned);
        free(path_owned);
        free(method_owned);
        return 6;
    }

    if (out_method_ptr != NULL) {
        *out_method_ptr = method_owned;
    } else {
        free(method_owned);
    }
    if (out_method_len != NULL) {
        *out_method_len = (int64_t)method_len;
    }
    int64_t path_len_out = (int64_t)strlen(path_owned);
    if (out_path_ptr != NULL) {
        *out_path_ptr = path_owned;
    } else {
        free(path_owned);
    }
    if (out_path_len != NULL) {
        *out_path_len = path_len_out;
    }
    if (out_body_ptr != NULL) {
        *out_body_ptr = body_owned;
    } else {
        free(body_owned);
    }
    if (out_body_len != NULL) {
        *out_body_len = (int64_t)body_len;
    }
    return 0;
}

static int64_t aic_rt_http_server_read_request_with(
    int is_async,
    int64_t conn,
    int64_t max_bytes,
    int64_t timeout_ms,
    char** out_method_ptr,
    int64_t* out_method_len,
    char** out_path_ptr,
    int64_t* out_path_len,
    int64_t* out_query_handle,
    int64_t* out_headers_handle,
    char** out_body_ptr,
    int64_t* out_body_len
) {
    int64_t query_handle = 0;
    int64_t headers_handle = 0;
    int64_t rc = aic_rt_http_server_read_request_parts(
        is_async,
        conn,
        max_bytes,
        timeout_ms,
        out_method_ptr,
        out_method_len,
        out_path_ptr,
        out_path_len,
        &query_handle,
        &headers_handle,
        out_body_ptr,
        out_body_len
    );
    if (rc != 0) {
        /* A refused request reaches nobody who could close its maps. */
        if (query_handle != 0) {
            (void)aic_rt_map_close(query_handle);
            query_handle = 0;
        }
        if (headers_handle != 0) {
            (void)aic_rt_map_close(headers_handle);
            headers_handle = 0;
        }
    }
    if (out_query_handle != NULL) {
        *out_query_handle = query_handle;
    }
    if (out_headers_handle != NULL) {
        *out_headers_handle = headers_handle;
    }
    return rc;
}

int64_t aic_rt_http_server_read_request(
    int64_t conn,
    int64_t max_bytes,
    int64_t timeout_ms,
    char** out_method_ptr,
    int64_t* out_method_len,
    char** out_path_ptr,
    int64_t* out_path_len,
    int64_t* out_query_handle,
    int64_t* out_headers_handle,
    char** out_body_ptr,
    int64_t* out_body_len
) {
    return aic_rt_http_server_read_request_with(
        0,
        conn,
        max_bytes,
        timeout_ms,
        out_method_ptr,
        out_method_len,
        out_path_ptr,
        out_path_len,
        out_query_handle,
        out_headers_handle,
        out_body_ptr,
        out_body_len
    );
}

int64_t aic_rt_http_server_async_read_request(
    int64_t conn,
    int64_t max_bytes,
    int64_t timeout_ms,
    char** out_method_ptr,
    int64_t* out_method_len,
    char** out_path_ptr,
    int64_t* out_path_len,
    int64_t* out_query_handle,
    int64_t* out_headers_handle,
    char** out_body_ptr,
    int64_t* out_body_len
) {
    return aic_rt_http_server_read_request_with(
        1,
        conn,
        max_bytes,
        timeout_ms,
        out_method_ptr,
        out_method_len,
        out_path_ptr,
        out_path_len,
        out_query_handle,
        out_headers_handle,
        out_body_ptr,
        out_body_len
    );
}

static int64_t aic_rt_http_server_write_response_with(
    int is_async,
    int64_t conn,
    int64_t status,
    int64_t headers_handle,
    const char* body_ptr,
    int64_t body_len,
    int64_t* out_sent
) {
    if (out_sent != NULL) {
        *out_sent = 0;
    }
    if (status < 100 || status > 599) {
        return 1;
    }
    if (body_len < 0 || (body_len > 0 && body_ptr == NULL)) {
        return 1;
    }
    /* These answers end with their headers: a client takes a body for the start of
     * the next answer (RFC 9110, 6.4.1). The answer to HEAD still has the length. */
    int has_length = status >= 200 && status != 204 && status != 304;
    int has_body =
        has_length && (aic_rt_http_server_answer_of(conn) & AIC_RT_HTTP_ANSWER_NO_BODY) == 0;

    AIC_RT_USE_MAP(headers_slot, headers_handle);
    if (headers_slot == NULL || headers_slot->type != &aic_rt_map_strings) {
        return 3;
    }

    char* reason = NULL;
    int64_t reason_len = 0;
    int64_t reason_rc = aic_rt_http_status_reason(status, &reason, &reason_len);
    if (reason_rc != 0) {
        return 1;
    }

    uint32_t* order = aic_rt_map_sorted_order(headers_slot);

    size_t headers_bytes = 0;
    for (size_t i = 0; i < headers_slot->len; ++i) {
        const AicMapEntryString* entry = aic_rt_map_string_entry(headers_slot, order[i]);
        const char* key_ptr = entry->key_ptr;
        const char* value_ptr = entry->value_ptr;
        if ((entry->key_len > 0 && key_ptr == NULL) ||
            (entry->value_len > 0 && value_ptr == NULL)) {
            continue;
        }
        if (aic_rt_ascii_eq_lit_ci(key_ptr, (size_t)entry->key_len, "content-length")) {
            continue;
        }
        int64_t valid = aic_rt_http_validate_header(
            key_ptr,
            entry->key_len,
            entry->key_len,
            value_ptr,
            entry->value_len,
            entry->value_len
        );
        if (valid != 0) {
            free(order);
            free(reason);
            return 3;
        }
        headers_bytes += (size_t)entry->key_len + 2 + (size_t)entry->value_len + 2;
    }

    char status_buf[32];
    int status_len = snprintf(status_buf, sizeof(status_buf), "%" PRId64, status);
    if (status_len <= 0 || (size_t)status_len >= sizeof(status_buf)) {
        free(order);
        free(reason);
        return 9;
    }
    char content_len_buf[32];
    int content_len_len = snprintf(content_len_buf, sizeof(content_len_buf), "%" PRId64, body_len);
    if (content_len_len <= 0 || (size_t)content_len_len >= sizeof(content_len_buf)) {
        free(order);
        free(reason);
        return 9;
    }

    size_t total = 0;
    total += 9 + (size_t)status_len + 1 + (size_t)reason_len + 2;
    total += headers_bytes;
    total += has_length ? 16 + (size_t)content_len_len + 2 : 0;
    total += 2;
    total += has_body ? (size_t)body_len : 0;
    if (total > (size_t)INT64_MAX) {
        free(order);
        free(reason);
        return 9;
    }

    char* wire = (char*)malloc(total + 1);

    size_t pos = 0;
    memcpy(wire + pos, "HTTP/1.1 ", 9);
    pos += 9;
    memcpy(wire + pos, status_buf, (size_t)status_len);
    pos += (size_t)status_len;
    wire[pos++] = ' ';
    memcpy(wire + pos, reason, (size_t)reason_len);
    pos += (size_t)reason_len;
    wire[pos++] = '\r';
    wire[pos++] = '\n';

    for (size_t i = 0; i < headers_slot->len; ++i) {
        const AicMapEntryString* entry = aic_rt_map_string_entry(headers_slot, order[i]);
        const char* key_ptr = entry->key_ptr;
        const char* value_ptr = entry->value_ptr;
        if ((entry->key_len > 0 && key_ptr == NULL) ||
            (entry->value_len > 0 && value_ptr == NULL)) {
            continue;
        }
        if (aic_rt_ascii_eq_lit_ci(key_ptr, (size_t)entry->key_len, "content-length")) {
            continue;
        }
        memcpy(wire + pos, key_ptr, (size_t)entry->key_len);
        pos += (size_t)entry->key_len;
        wire[pos++] = ':';
        wire[pos++] = ' ';
        memcpy(wire + pos, value_ptr, (size_t)entry->value_len);
        pos += (size_t)entry->value_len;
        wire[pos++] = '\r';
        wire[pos++] = '\n';
    }

    if (has_length) {
        memcpy(wire + pos, "content-length: ", 16);
        pos += 16;
        memcpy(wire + pos, content_len_buf, (size_t)content_len_len);
        pos += (size_t)content_len_len;
        wire[pos++] = '\r';
        wire[pos++] = '\n';
    }
    wire[pos++] = '\r';
    wire[pos++] = '\n';

    if (has_body && body_len > 0) {
        memcpy(wire + pos, body_ptr, (size_t)body_len);
        pos += (size_t)body_len;
    }
    wire[pos] = '\0';

    /* Nothing may wait for the headers while the response is sent. */
    aic_rt_map_leave(&headers_slot);
    int64_t sent = 0;
    int64_t send_rc = aic_rt_http_server_send(is_async, conn, wire, pos, &sent);
    free(wire);
    free(order);
    free(reason);

    if (send_rc != 0) {
        return aic_rt_http_server_map_net_error(send_rc);
    }
    if (out_sent != NULL) {
        *out_sent = sent;
    }
    return 0;
}

int64_t aic_rt_http_server_write_response(
    int64_t conn,
    int64_t status,
    int64_t headers_handle,
    const char* body_ptr,
    int64_t body_len,
    int64_t body_cap,
    int64_t* out_sent
) {
    (void)body_cap;
    return aic_rt_http_server_write_response_with(
        0,
        conn,
        status,
        headers_handle,
        body_ptr,
        body_len,
        out_sent
    );
}

int64_t aic_rt_http_server_async_write_response(
    int64_t conn,
    int64_t status,
    int64_t headers_handle,
    const char* body_ptr,
    int64_t body_len,
    int64_t body_cap,
    int64_t* out_sent
) {
    (void)body_cap;
    return aic_rt_http_server_write_response_with(
        1,
        conn,
        status,
        headers_handle,
        body_ptr,
        body_len,
        out_sent
    );
}


typedef struct {
    int active;
    char* method_ptr;
    int64_t method_len;
    char* pattern_ptr;
    int64_t pattern_len;
    int64_t route_id;
} AicRtRouterRoute;

/* `lock` guards the routes. */
typedef struct {
    AicSlotHeader header;
    pthread_mutex_t lock;
    int64_t len;
    int64_t cap;
    AicRtRouterRoute* routes;
} AicRtRouterSlot;

static AicSlotTable aic_rt_routers = AIC_RT_SLOT_TABLE_INIT(AicRtRouterSlot);
static int64_t aic_rt_router_route_limit = AIC_RT_SLOT_MAX;
static pthread_once_t aic_rt_router_limits_once = PTHREAD_ONCE_INIT;

static void aic_rt_router_limits_init(void) {
    aic_rt_router_route_limit = aic_rt_env_parse_bounded_long(
        "AIC_RT_LIMIT_ROUTER_ROUTES",
        AIC_RT_SLOT_MAX,
        1,
        AIC_RT_SLOT_MAX
    );
}

static void aic_rt_router_limits_ensure(void) {
    (void)pthread_once(&aic_rt_router_limits_once, aic_rt_router_limits_init);
}

static char aic_rt_router_ascii_upper(char ch) {
    if (ch >= 'a' && ch <= 'z') {
        return (char)(ch - ('a' - 'A'));
    }
    return ch;
}

static void aic_rt_router_next_segment(
    const char* text_ptr,
    size_t text_len,
    size_t* cursor,
    const char** out_ptr,
    size_t* out_len,
    int* out_done
);

static int aic_rt_router_method_is_wildcard(const char* method_ptr, size_t method_len) {
    return method_ptr != NULL && method_len == 1 && method_ptr[0] == '*';
}

static int aic_rt_router_method_overlaps(
    const AicRtRouterRoute* route,
    const char* method_ptr,
    size_t method_len
) {
    if (route == NULL || route->method_ptr == NULL || method_ptr == NULL) {
        return 0;
    }
    if (aic_rt_router_method_is_wildcard(route->method_ptr, (size_t)route->method_len) ||
        aic_rt_router_method_is_wildcard(method_ptr, method_len)) {
        return 1;
    }
    if ((size_t)route->method_len != method_len) {
        return 0;
    }
    for (size_t i = 0; i < method_len; ++i) {
        if (aic_rt_router_ascii_upper(route->method_ptr[i]) !=
            aic_rt_router_ascii_upper(method_ptr[i])) {
            return 0;
        }
    }
    return 1;
}

static int aic_rt_router_method_precedence_compare(
    const AicRtRouterRoute* existing,
    const char* method_ptr,
    size_t method_len
) {
    if (existing == NULL || existing->method_ptr == NULL || method_ptr == NULL) {
        return 0;
    }
    int existing_rank =
        aic_rt_router_method_is_wildcard(existing->method_ptr, (size_t)existing->method_len)
            ? 0
            : 1;
    int new_rank = aic_rt_router_method_is_wildcard(method_ptr, method_len) ? 0 : 1;
    if (new_rank > existing_rank) {
        return 1;
    }
    if (new_rank < existing_rank) {
        return -1;
    }
    return 0;
}

static int aic_rt_router_segment_type(const char* segment_ptr, size_t segment_len) {
    if (segment_ptr == NULL || segment_len == 0) {
        return 0;
    }
    if (segment_len == 1 && segment_ptr[0] == '*') {
        return 3; /* wildcard */
    }
    if (segment_ptr[0] == ':') {
        return 2; /* param */
    }
    return 1; /* static */
}

static int aic_rt_router_segment_rank_for_precedence(int segment_type) {
    switch (segment_type) {
        case 3:
            return 1; /* wildcard */
        case 2:
            return 2; /* param */
        case 1:
            return 3; /* static */
        default:
            return 0;
    }
}

static int aic_rt_router_patterns_overlap(
    const char* existing_ptr,
    size_t existing_len,
    const char* new_ptr,
    size_t new_len
) {
    size_t existing_cursor = 0;
    size_t new_cursor = 0;

    while (1) {
        const char* existing_seg_ptr = NULL;
        size_t existing_seg_len = 0;
        int existing_done = 0;
        const char* new_seg_ptr = NULL;
        size_t new_seg_len = 0;
        int new_done = 0;

        aic_rt_router_next_segment(
            existing_ptr,
            existing_len,
            &existing_cursor,
            &existing_seg_ptr,
            &existing_seg_len,
            &existing_done
        );
        aic_rt_router_next_segment(
            new_ptr,
            new_len,
            &new_cursor,
            &new_seg_ptr,
            &new_seg_len,
            &new_done
        );

        if (existing_done && new_done) {
            return 1;
        }

        if (existing_done) {
            int new_type = aic_rt_router_segment_type(new_seg_ptr, new_seg_len);
            return new_type == 3 ? 1 : 0;
        }
        if (new_done) {
            int existing_type = aic_rt_router_segment_type(existing_seg_ptr, existing_seg_len);
            return existing_type == 3 ? 1 : 0;
        }

        int existing_type = aic_rt_router_segment_type(existing_seg_ptr, existing_seg_len);
        int new_type = aic_rt_router_segment_type(new_seg_ptr, new_seg_len);
        if (existing_type == 3 || new_type == 3) {
            return 1;
        }

        if (existing_type == 1 && new_type == 1) {
            if (existing_seg_len != new_seg_len ||
                memcmp(existing_seg_ptr, new_seg_ptr, existing_seg_len) != 0) {
                return 0;
            }
        }
    }
}

/*
 * Compares path precedence between an existing route and a new route.
 * Returns:
 *   1  => new pattern has higher precedence
 *  -1  => existing pattern has higher precedence
 *   0  => equal precedence (or no decisive precedence)
 */
static int aic_rt_router_pattern_precedence_compare(
    const char* existing_ptr,
    size_t existing_len,
    const char* new_ptr,
    size_t new_len
) {
    size_t existing_cursor = 0;
    size_t new_cursor = 0;

    while (1) {
        const char* existing_seg_ptr = NULL;
        size_t existing_seg_len = 0;
        int existing_done = 0;
        const char* new_seg_ptr = NULL;
        size_t new_seg_len = 0;
        int new_done = 0;

        aic_rt_router_next_segment(
            existing_ptr,
            existing_len,
            &existing_cursor,
            &existing_seg_ptr,
            &existing_seg_len,
            &existing_done
        );
        aic_rt_router_next_segment(
            new_ptr,
            new_len,
            &new_cursor,
            &new_seg_ptr,
            &new_seg_len,
            &new_done
        );

        if (existing_done && new_done) {
            return 0;
        }
        if (existing_done) {
            int new_type = aic_rt_router_segment_type(new_seg_ptr, new_seg_len);
            if (new_type == 3) {
                return -1;
            }
            return 0;
        }
        if (new_done) {
            int existing_type = aic_rt_router_segment_type(existing_seg_ptr, existing_seg_len);
            if (existing_type == 3) {
                return 1;
            }
            return 0;
        }

        int existing_type = aic_rt_router_segment_type(existing_seg_ptr, existing_seg_len);
        int new_type = aic_rt_router_segment_type(new_seg_ptr, new_seg_len);
        int existing_rank = aic_rt_router_segment_rank_for_precedence(existing_type);
        int new_rank = aic_rt_router_segment_rank_for_precedence(new_type);
        if (new_rank > existing_rank) {
            return 1;
        }
        if (new_rank < existing_rank) {
            return -1;
        }

        if (existing_type == 1 && new_type == 1) {
            if (existing_seg_len != new_seg_len ||
                memcmp(existing_seg_ptr, new_seg_ptr, existing_seg_len) != 0) {
                return 0;
            }
        } else if (existing_type == 3 && new_type == 3) {
            return 0;
        }
    }
}

/*
 * Enforces deterministic precedence and ambiguity rules for overlapping routes.
 * Returns 0 when registration is allowed.
 * Returns 1 (InvalidPattern) when overlapping definitions are ambiguous or
 * violate required registration precedence.
 */
static int64_t aic_rt_router_check_route_conflicts(
    const AicRtRouterSlot* slot,
    const char* method_ptr,
    size_t method_len,
    const char* pattern_ptr,
    size_t pattern_len
) {
    if (slot == NULL || method_ptr == NULL || pattern_ptr == NULL) {
        return 4;
    }

    for (int64_t i = 0; i < slot->len; ++i) {
        const AicRtRouterRoute* existing = &slot->routes[i];
        if (!existing->active) {
            continue;
        }
        if (!aic_rt_router_method_overlaps(existing, method_ptr, method_len)) {
            continue;
        }
        if (!aic_rt_router_patterns_overlap(
                existing->pattern_ptr,
                (size_t)existing->pattern_len,
                pattern_ptr,
                pattern_len)) {
            continue;
        }

        int method_cmp = aic_rt_router_method_precedence_compare(existing, method_ptr, method_len);
        int path_cmp = aic_rt_router_pattern_precedence_compare(
            existing->pattern_ptr,
            (size_t)existing->pattern_len,
            pattern_ptr,
            pattern_len
        );

        int new_higher = (method_cmp > 0) || (method_cmp == 0 && path_cmp > 0);
        int equal_precedence = (method_cmp == 0 && path_cmp == 0);
        if (new_higher || equal_precedence) {
            return 1;
        }
    }

    return 0;
}

static int aic_rt_router_validate_method(const char* method_ptr, size_t method_len) {
    if (method_ptr == NULL || method_len == 0) {
        return 0;
    }
    if (method_len == 1 && method_ptr[0] == '*') {
        return 1;
    }
    for (size_t i = 0; i < method_len; ++i) {
        char c = aic_rt_router_ascii_upper(method_ptr[i]);
        if (!((c >= 'A' && c <= 'Z') || c == '-')) {
            return 0;
        }
    }
    return 1;
}

static int aic_rt_router_validate_path_pattern(const char* pattern_ptr, size_t pattern_len) {
    if (pattern_ptr == NULL || pattern_len == 0 || pattern_ptr[0] != '/') {
        return 0;
    }
    int wildcard_seen = 0;
    size_t i = 1;
    while (i <= pattern_len) {
        size_t segment_start = i;
        while (i < pattern_len && pattern_ptr[i] != '/') {
            i++;
        }
        size_t segment_len = i - segment_start;
        if (segment_len > 0) {
            const char* segment_ptr = pattern_ptr + segment_start;
            if (wildcard_seen) {
                return 0;
            }
            if (segment_len == 1 && segment_ptr[0] == '*') {
                wildcard_seen = 1;
                if (i < pattern_len) {
                    return 0;
                }
            } else if (segment_ptr[0] == ':') {
                if (segment_len == 1) {
                    return 0;
                }
                for (size_t j = 1; j < segment_len; ++j) {
                    char c = segment_ptr[j];
                    if (!((c >= 'a' && c <= 'z') ||
                          (c >= 'A' && c <= 'Z') ||
                          (c >= '0' && c <= '9') ||
                          c == '_')) {
                        return 0;
                    }
                }
            } else {
                for (size_t j = 0; j < segment_len; ++j) {
                    char c = segment_ptr[j];
                    if (c == ' ' || c == '\t' || c == '\r' || c == '\n') {
                        return 0;
                    }
                }
            }
        }
        if (i < pattern_len) {
            i++;
        } else {
            break;
        }
    }
    return 1;
}

static int aic_rt_router_validate_path_input(const char* path_ptr, size_t path_len) {
    if (path_ptr == NULL || path_len == 0 || path_ptr[0] != '/') {
        return 0;
    }
    for (size_t i = 0; i < path_len; ++i) {
        char c = path_ptr[i];
        if (c == '\r' || c == '\n') {
            return 0;
        }
    }
    return 1;
}

static void aic_rt_router_next_segment(
    const char* text_ptr,
    size_t text_len,
    size_t* cursor,
    const char** out_ptr,
    size_t* out_len,
    int* out_done
) {
    while (*cursor < text_len && text_ptr[*cursor] == '/') {
        (*cursor)++;
    }
    if (*cursor >= text_len) {
        *out_done = 1;
        *out_ptr = NULL;
        *out_len = 0;
        return;
    }
    size_t start = *cursor;
    while (*cursor < text_len && text_ptr[*cursor] != '/') {
        (*cursor)++;
    }
    *out_done = 0;
    *out_ptr = text_ptr + start;
    *out_len = *cursor - start;
}

static int aic_rt_router_method_matches(
    const AicRtRouterRoute* route,
    const char* method_ptr,
    size_t method_len
) {
    if (route == NULL || route->method_ptr == NULL || method_ptr == NULL) {
        return 0;
    }
    if (route->method_len == 1 && route->method_ptr[0] == '*') {
        return 1;
    }
    if ((size_t)route->method_len != method_len) {
        return 0;
    }
    for (size_t i = 0; i < method_len; ++i) {
        if (aic_rt_router_ascii_upper(route->method_ptr[i]) !=
            aic_rt_router_ascii_upper(method_ptr[i])) {
            return 0;
        }
    }
    return 1;
}

static int64_t aic_rt_router_pattern_match(
    const char* pattern_ptr,
    size_t pattern_len,
    const char* path_ptr,
    size_t path_len,
    int64_t params_handle,
    int* out_match
) {
    if (out_match != NULL) {
        *out_match = 0;
    }
    if (pattern_ptr == NULL || path_ptr == NULL) {
        return 4;
    }

    size_t pattern_cursor = 0;
    size_t path_cursor = 0;
    while (1) {
        const char* pattern_segment_ptr = NULL;
        size_t pattern_segment_len = 0;
        int pattern_done = 0;
        const char* path_segment_ptr = NULL;
        size_t path_segment_len = 0;
        int path_done = 0;

        aic_rt_router_next_segment(
            pattern_ptr,
            pattern_len,
            &pattern_cursor,
            &pattern_segment_ptr,
            &pattern_segment_len,
            &pattern_done
        );
        aic_rt_router_next_segment(
            path_ptr,
            path_len,
            &path_cursor,
            &path_segment_ptr,
            &path_segment_len,
            &path_done
        );

        if (pattern_done && path_done) {
            if (out_match != NULL) {
                *out_match = 1;
            }
            return 0;
        }
        if (!pattern_done && pattern_segment_len == 1 && pattern_segment_ptr[0] == '*') {
            if (out_match != NULL) {
                *out_match = 1;
            }
            return 0;
        }
        if (pattern_done || path_done) {
            return 0;
        }

        if (pattern_segment_ptr[0] == ':') {
            if (params_handle > 0) {
                int64_t insert_rc = aic_rt_map_insert_string(
                    params_handle,
                    pattern_segment_ptr + 1,
                    (int64_t)(pattern_segment_len - 1),
                    (int64_t)(pattern_segment_len - 1),
                    path_segment_ptr,
                    (int64_t)path_segment_len,
                    (int64_t)path_segment_len
                );
                if (insert_rc != 0) {
                    return 4;
                }
            }
            continue;
        }

        if (pattern_segment_len != path_segment_len ||
            memcmp(pattern_segment_ptr, path_segment_ptr, pattern_segment_len) != 0) {
            return 0;
        }
    }
}

/* Leaves a router. The last thread that leaves a closed router frees it. */
static void aic_rt_router_exit(AicRtRouterSlot** slot_ptr) {
    AicRtRouterSlot* slot = *slot_ptr;
    *slot_ptr = NULL;
    if (slot == NULL || !aic_rt_slot_leave(slot)) {
        return;
    }
    for (int64_t i = 0; i < slot->len; ++i) {
        free(slot->routes[i].method_ptr);
        free(slot->routes[i].pattern_ptr);
    }
    free(slot->routes);
    slot->routes = NULL;
    pthread_mutex_destroy(&slot->lock);
    aic_rt_slot_put(&aic_rt_routers, slot);
}

#define AIC_RT_USE_ROUTER(slot, handle) \
    AicRtRouterSlot* slot AIC_RT_ON_EXIT(aic_rt_router_exit) = \
        (AicRtRouterSlot*)aic_rt_slot_enter(&aic_rt_routers, handle)

int64_t aic_rt_router_close(int64_t handle) {
    AIC_RT_USE_ROUTER(slot, handle);
    return slot != NULL && aic_rt_slot_end(slot) ? 0 : 4;
}

int64_t aic_rt_router_new(int64_t* out_handle) {
    if (out_handle != NULL) {
        *out_handle = 0;
    }
    aic_rt_router_limits_ensure();
    AicRtRouterSlot* slot =
        (AicRtRouterSlot*)aic_rt_slot_take(&aic_rt_routers, AIC_RT_SLOT_MAX);
    if (slot == NULL) {
        return 3;
    }
    if (pthread_mutex_init(&slot->lock, NULL) != 0) {
        aic_rt_slot_put(&aic_rt_routers, slot);
        return 4;
    }
    slot->routes = NULL;
    slot->len = 0;
    slot->cap = 0;
    int64_t handle = aic_rt_slot_open(slot);
    if (out_handle != NULL) {
        *out_handle = handle;
    }
    return 0;
}

static int64_t aic_rt_router_add_locked(
    AicRtRouterSlot* slot,
    const char* method_ptr,
    int64_t method_len,
    const char* pattern_ptr,
    int64_t pattern_len,
    int64_t route_id
) {
    if (slot->len >= aic_rt_router_route_limit) {
        return 3;
    }
    int64_t conflict_rc = aic_rt_router_check_route_conflicts(
        slot,
        method_ptr,
        (size_t)method_len,
        pattern_ptr,
        (size_t)pattern_len
    );
    if (conflict_rc != 0) {
        return conflict_rc;
    }

    char* method_owned = aic_rt_copy_bytes(method_ptr, (size_t)method_len);
    for (int64_t i = 0; i < method_len; ++i) {
        method_owned[i] = aic_rt_router_ascii_upper(method_owned[i]);
    }
    char* pattern_owned = aic_rt_copy_bytes(pattern_ptr, (size_t)pattern_len);

    if (slot->len == slot->cap) {
        slot->cap = slot->cap == 0 ? 8 : slot->cap * 2;
        slot->routes = (AicRtRouterRoute*)realloc(
            slot->routes,
            (size_t)slot->cap * sizeof(AicRtRouterRoute)
        );
    }
    AicRtRouterRoute* route = &slot->routes[slot->len];
    route->active = 1;
    route->method_ptr = method_owned;
    route->method_len = method_len;
    route->pattern_ptr = pattern_owned;
    route->pattern_len = pattern_len;
    route->route_id = route_id;
    slot->len += 1;
    return 0;
}

int64_t aic_rt_router_add(
    int64_t handle,
    const char* method_ptr,
    int64_t method_len,
    int64_t method_cap,
    const char* pattern_ptr,
    int64_t pattern_len,
    int64_t pattern_cap,
    int64_t route_id
) {
    (void)method_cap;
    (void)pattern_cap;
    if (method_len <= 0 || pattern_len <= 0) {
        return 1;
    }
    AIC_RT_USE_ROUTER(slot, handle);
    if (slot == NULL) {
        return 4;
    }
    if (!aic_rt_router_validate_method(method_ptr, (size_t)method_len)) {
        return 2;
    }
    if (!aic_rt_router_validate_path_pattern(pattern_ptr, (size_t)pattern_len)) {
        return 1;
    }
    if (pthread_mutex_lock(&slot->lock) != 0) {
        return 4;
    }
    int64_t rc =
        aic_rt_router_add_locked(slot, method_ptr, method_len, pattern_ptr, pattern_len, route_id);
    pthread_mutex_unlock(&slot->lock);
    return rc;
}

static int64_t aic_rt_router_match_locked(
    AicRtRouterSlot* slot,
    const char* method_ptr,
    int64_t method_len,
    const char* path_ptr,
    int64_t path_len,
    int64_t* out_route_id,
    int64_t* out_params_handle,
    int64_t* out_found
) {
    for (int64_t i = 0; i < slot->len; ++i) {
        AicRtRouterRoute* route = &slot->routes[i];
        if (!route->active) {
            continue;
        }
        if (!aic_rt_router_method_matches(route, method_ptr, (size_t)method_len)) {
            continue;
        }
        int first_match = 0;
        int64_t first_rc = aic_rt_router_pattern_match(
            route->pattern_ptr,
            (size_t)route->pattern_len,
            path_ptr,
            (size_t)path_len,
            0,
            &first_match
        );
        if (first_rc != 0) {
            return 4;
        }
        if (!first_match) {
            continue;
        }

        int64_t params_handle = 0;
        if (aic_rt_map_new(&aic_rt_map_strings, &params_handle) != 0) {
            return 4;
        }
        int second_match = 0;
        int64_t second_rc = aic_rt_router_pattern_match(
            route->pattern_ptr,
            (size_t)route->pattern_len,
            path_ptr,
            (size_t)path_len,
            params_handle,
            &second_match
        );
        if (second_rc != 0 || !second_match) {
            (void)aic_rt_map_close(params_handle);
            return 4;
        }

        if (out_route_id != NULL) {
            *out_route_id = route->route_id;
        }
        if (out_params_handle != NULL) {
            *out_params_handle = params_handle;
        }
        if (out_found != NULL) {
            *out_found = 1;
        }
        return 0;
    }

    /* No route: the caller builds `None` and never sees a parameter map. */
    return 0;
}

int64_t aic_rt_router_match(
    int64_t handle,
    const char* method_ptr,
    int64_t method_len,
    int64_t method_cap,
    const char* path_ptr,
    int64_t path_len,
    int64_t path_cap,
    int64_t* out_route_id,
    int64_t* out_params_handle,
    int64_t* out_found
) {
    (void)method_cap;
    (void)path_cap;
    if (out_route_id != NULL) {
        *out_route_id = 0;
    }
    if (out_params_handle != NULL) {
        *out_params_handle = 0;
    }
    if (out_found != NULL) {
        *out_found = 0;
    }
    if (method_len <= 0 || path_len <= 0) {
        return 1;
    }
    if (!aic_rt_router_validate_method(method_ptr, (size_t)method_len)) {
        return 2;
    }
    if (!aic_rt_router_validate_path_input(path_ptr, (size_t)path_len)) {
        return 1;
    }

    AIC_RT_USE_ROUTER(slot, handle);
    if (slot == NULL) {
        return 4;
    }
    if (pthread_mutex_lock(&slot->lock) != 0) {
        return 4;
    }
    int64_t rc = aic_rt_router_match_locked(
        slot,
        method_ptr,
        method_len,
        path_ptr,
        path_len,
        out_route_id,
        out_params_handle,
        out_found
    );
    pthread_mutex_unlock(&slot->lock);
    return rc;
}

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
    char** symbols = backtrace_symbols(frames, frame_count);
    if (symbols == NULL) {
        fprintf(stderr, "stack backtrace: unavailable\n");
        return;
    }
    fprintf(stderr, "stack backtrace:\n");
    for (int i = 0; i < frame_count; ++i) {
        fprintf(stderr, "  %d: %s\n", i, symbols[i] == NULL ? "<unknown>" : symbols[i]);
    }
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
    info->message.ptr = aic_rt_string_clone(ptr, len);
    info->message.len = len;
    info->message.cap = len;
    len = (int64_t)strlen(file);
    info->file.ptr = aic_rt_string_clone(file, len);
    info->file.len = len;
    info->file.cap = len;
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
        {"Router", 0},
        {"Channel", 0},
        {"IntChannel", 0},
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
    open[8].count = aic_rt_slot_open_count(&aic_rt_routers);
    for (int64_t i = 0; i < aic_rt_slot_table_len(&aic_rt_conc_channels); ++i) {
        int64_t status = 0;
        AicConcChannelSlot* slot = aic_rt_conc_channel_enter(
            aic_rt_id_of_handle(aic_rt_slot_handle_at(&aic_rt_conc_channels, i)),
            &status
        );
        if (slot != NULL) {
            open[9].count += slot->counted;
            open[10].count += !slot->counted && !slot->closed;
            aic_rt_conc_channel_leave(slot);
        }
    }
    aic_rt_count_open_locks(&aic_rt_conc_mutexes, &open[11].count, &open[12].count);
    aic_rt_count_open_locks(&aic_rt_conc_rwlocks, &open[13].count, &open[14].count);
    open[15].count = aic_rt_slot_open_count(&aic_rt_conc_arcs);
    open[16].count = aic_rt_slot_open_count(&aic_rt_conc_tasks);
    open[17].count = aic_rt_slot_open_count(&aic_rt_conc_scopes);
    open[18].count = aic_rt_slot_open_count(&aic_rt_conc_atomic_ints);
    open[19].count = aic_rt_slot_open_count(&aic_rt_conc_atomic_bools);
    open[20].count = aic_rt_slot_open_count(&aic_rt_conc_tls);
    open[21].count = aic_rt_slot_open_count(&aic_rt_net_async_ops) +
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
