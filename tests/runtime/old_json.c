static void old_json_record_error_location(const char* text, size_t len, size_t offset, int64_t place[3]) {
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
    place[0] = (int64_t)offset;
    place[1] = line;
    place[2] = column;
}

static int64_t old_json_parse_string_token(const char* text, size_t len, size_t* pos) {
    if (*pos >= len || text[*pos] != '"') {
        return AIC_RT_JSON_ERR_INVALID_STRING;
    }
    size_t i = *pos + 1;
    size_t segment_start = i;
    while (i < len) {
        unsigned char ch = (unsigned char)text[i];
        if (ch == '"') {
            if (i > segment_start &&
                !old_string_utf8_is_valid(text + segment_start, i - segment_start)) {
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
                !old_string_utf8_is_valid(text + segment_start, i - segment_start)) {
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

static int64_t old_json_decode_string_token(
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
    int64_t validate_rc = old_json_parse_string_token(text, len, &validate_pos);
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

static void old_json_escape_string(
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

/* Each key becomes an entry. The entries still have their function in the runtime. */
static int64_t old_json_fields(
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

static int64_t old_json_read_int(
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

static int64_t old_json_read_float(const char* text, int64_t len, void* out, int64_t bits) {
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

static void test_one_token(TestText text) {
    size_t old_pos = 0;
    size_t new_pos = 0;
    int64_t old_rc = old_json_parse_string_token(text.ptr, text.len, &old_pos);
    if (aic_rt_json_parse_string_token_strict(text.ptr, text.len, &new_pos) != old_rc || new_pos != old_pos) {
        test_fail("the check of a JSON string", text);
    }
    char* old = NULL;
    char* new = NULL;
    size_t old_len = 0;
    size_t new_len = 0;
    old_pos = 0;
    new_pos = 0;
    old_rc = old_json_decode_string_token(text.ptr, text.len, &old_pos, &old, &old_len);
    int64_t new_rc = aic_rt_json_decode_string_token(text.ptr, text.len, &new_pos, &new, &new_len);
    if (new_rc != old_rc || new_pos != old_pos || new_len != old_len
        || (old_rc == 0 && memcmp(new, old, old_len + 1) != 0)) {
        test_fail("the value of a JSON string", text);
    }
    if (old_rc == 0 && aic_rt_json_value_end(text.ptr, text.len, 0) != old_pos) {
        test_fail("the end of a JSON string", text);
    }
    free(old);
    free(new);
}

static void test_write_string(TestText text) {
    char* old = NULL;
    char* new = NULL;
    int64_t old_len = 0;
    int64_t new_len = 0;
    old_json_escape_string(text.ptr, text.len, &old, &old_len);
    aic_rt_json_escape_string(text.ptr, text.len, &new, &new_len);
    AicRtText built = { NULL, 0, 0 };
    aic_rt_text_add(&built, "[", 1);
    aic_rt_json_text_string(&built, text.ptr, (int64_t)text.len);
    if (new_len != old_len || memcmp(new, old, (size_t)old_len + 1) != 0
        || built.len != old_len + 1 || memcmp(built.data + 1, old, (size_t)old_len) != 0) {
        test_fail("a text as a JSON string", text);
    }
    /* What is written reads back, if it is UTF-8. */
    size_t pos = 0;
    char* back = NULL;
    size_t back_len = 0;
    int64_t rc = aic_rt_json_decode_string_token(old, (size_t)old_len, &pos, &back, &back_len);
    if ((rc == 0) != old_string_utf8_is_valid(text.ptr, text.len)
        || (rc == 0 && (back_len != text.len || (text.len > 0 && memcmp(back, text.ptr, text.len) != 0)))) {
        test_fail("reading back a JSON string", text);
    }
    free(back);
    free(built.data);
    free(old);
    free(new);

    int64_t place[3];
    for (size_t offset = 0; offset <= text.len + 1; offset += 1 + text.len / 8) {
        old_json_record_error_location(text.ptr, text.len, offset, place);
        aic_rt_json_record_error_location(text.ptr, text.len, offset);
        if (aic_rt_json_last_error_offset != place[0] || aic_rt_json_last_error_line != place[1]
            || aic_rt_json_last_error_column != place[2]) {
            test_fail("the place of an error", text);
        }
    }
}

static char test_json[1 << 16];
static size_t test_json_len;

static void test_put(const char* text) {
    size_t len = strlen(text);
    memcpy(test_json + test_json_len, text, len);
    test_json_len += len;
}

static void test_put_space(void) {
    static const char* const spaces[] = { "", "", "", " ", "\n", "\t ", "\r\n  " };
    test_put(spaces[test_below(7)]);
}

static const char* const test_names[] = {
    "id", "name", "tags", "a longer name", "x", "", "\xC3\xA9", "i\\u0064", "x\\\"", "\\\\", "}", "[",
};

/* Writes a random value. The names of an object are often from the start of `test_names`. */
static void test_put_value(int depth) {
    static const char* const values[] = {
        "null", "true", "false", "0", "-1", "12.5e3", "\"\"", "\"text\"", "\"a \\\" ] } , [ {\"",
        "\"\\\\\"", "\"\\u00e9\\ud83d\\ude00\"", "\"\xF0\x9F\x98\x80 and more than 8 bytes\"", "[]", "{}",
    };
    size_t kind = test_below(depth > 3 ? 14 : 24);
    if (kind < 14) {
        test_put(values[kind]);
        return;
    }
    int is_object = kind >= 18;
    size_t count = test_below(6);
    size_t name = test_below(3);
    test_put(is_object ? "{" : "[");
    test_put_space();
    for (size_t i = 0; i < count; ++i) {
        if (is_object) {
            /* In order, or any name, which can come twice. */
            name = test_below(3) == 0 ? test_below(12) : (name + 1) % 5;
            test_put("\"");
            test_put(test_names[name]);
            test_put("\"");
            test_put_space();
            test_put(":");
            test_put_space();
        }
        test_put_value(depth + 1);
        test_put_space();
        if (i + 1 < count) {
            test_put(",");
            test_put_space();
        }
    }
    test_put(is_object ? "}" : "]");
}

static size_t test_quick_objects;

/* When the quick way takes an object, it has the same values, in any order. `fields` is
 * NULL for a value that is no object, or one with a key that is there twice. */
static void test_quick_fields(TestText text, const AicJsonSlice* names, int64_t count, const AicJsonSlice* fields) {
    int64_t room[11 + 2 * 8];
    AicJsonReader json;
    int64_t rc = aic_rt_json_read_start(&json, text.ptr, (int64_t)text.len, 0);
    int64_t field = -1;
    int64_t read = 0;
    if (rc == 0 && aic_rt_json_read_object(&json, names, count, room) == 0) {
        while ((field = aic_rt_json_read_field(&json, names, count, room)) >= 0 && field < count) {
            AicString value = { NULL, 0, 0 };
            int64_t kind = 0;
            int64_t start = json.pos;
            if (aic_rt_json_read_value(&json, &value, &kind) != 0) {
                test_fail("a value of the quick way", text);
            }
            free((void*)value.ptr);
            if (fields != NULL && (fields[field].ptr != text.ptr + start || fields[field].len != value.len)) {
                test_fail("a field of the quick way", text);
            }
            read += 1;
        }
    }
    if (field == count) {
        if (fields == NULL || read != count || aic_rt_json_read_end(&json) != 0) {
            test_fail("an object of the quick way", text);
        }
        test_quick_objects += 1;
    }
}

/* Goes through a checked value like the generated code. */
static void test_read_value(const char* ptr, size_t len) {
    TestText text = { (char*)ptr, len };
    size_t end = 0;
    int64_t kind = 0;
    if (aic_rt_json_parse_value(ptr, len, &end, &kind, 1) != 0 || end != len
        || aic_rt_json_value_end(ptr, len, 0) != len || aic_rt_json_kind_of(ptr[0]) != kind) {
        test_fail("the end or the kind of a JSON value", text);
    }
    /* Both ways find the same items. Without a map, the quick way has no entries. */
    int64_t counts[2] = { 0, 0 };
    for (int64_t is_checked = ptr[0] == '{'; is_checked < 2 && (ptr[0] == '{' || ptr[0] == '['); ++is_checked) {
        AicJsonReader json;
        int64_t rc = aic_rt_json_read_start(&json, ptr, (int64_t)len, is_checked);
        while (rc == 0) {
            AicString key = { NULL, 0, 0 };
            AicString item = { NULL, 0, 0 };
            rc = ptr[0] == '[' ? aic_rt_json_read_item(&json, &counts[is_checked])
                               : aic_rt_json_read_entry(&json, &counts[is_checked], 0, &key);
            free((void*)key.ptr);
            if (rc == 0) {
                rc = aic_rt_json_read_value(&json, &item, &kind);
                if (is_checked && rc == 0) {
                    test_read_value(item.ptr, (size_t)item.len);
                }
                free((void*)item.ptr);
            }
        }
        if (rc != AIC_RT_JSON_END || aic_rt_json_read_end(&json) != 0) {
            test_fail("the items of a JSON value", text);
        }
    }
    if (ptr[0] == '[' && counts[0] != counts[1]) {
        test_fail("the number of items of a JSON value", text);
    }
    /* All names, some, or none, in the order of the list. The last two are no names of the text. */
    AicJsonSlice names[8];
    AicJsonSlice old[8];
    AicJsonSlice new[8];
    int64_t count = (int64_t)test_below(9);
    size_t from = test_below(3);
    for (int64_t i = 0; i < count; ++i) {
        names[i].ptr = test_names[(size_t)i + from];
        names[i].len = (int64_t)strlen(names[i].ptr);
    }
    int64_t old_rc = old_json_fields(ptr, (int64_t)len, names, count, old);
    if (aic_rt_json_fields(ptr, (int64_t)len, names, count, new) != old_rc) {
        test_fail("the result for the fields of an object", text);
    }
    for (int64_t i = 0; i < count && old_rc == 0; ++i) {
        if (new[i].ptr != old[i].ptr || new[i].len != old[i].len) {
            fprintf(stderr, "%s\n", names[i].ptr);
            test_fail("a field of an object", text);
        }
    }
    test_quick_fields(text, names, count, old_rc == 0 ? old : NULL);
}

static void test_json_number(const char* bytes, size_t len) {
    TestText text = test_text(bytes, len);
    static const int64_t sizes[] = { 8, 16, 32, 64, 128 };
    for (size_t i = 0; i < 10; ++i) {
        unsigned char old[16] = { 0 };
        unsigned char new[16] = { 0 };
        int64_t old_rc = old_json_read_int(text.ptr, (int64_t)len, old, sizes[i / 2], (int64_t)(i % 2));
        int64_t new_rc = aic_rt_json_int_of(text.ptr, (int64_t)len, new, sizes[i / 2], (int64_t)(i % 2));
        if (new_rc != old_rc || memcmp(new, old, sizeof(old)) != 0) {
            test_fail("an integer of a JSON text", text);
        }
        /* The quick way also checks the form. */
        size_t end = 0;
        int is_number = aic_rt_json_parse_number_token_typed(text.ptr, len, &end) == 0 && end == len;
        AicJsonReader json;
        memset(new, 0, sizeof(new));
        int is_read = aic_rt_json_read_start(&json, text.ptr, (int64_t)len, 0) == 0
            && aic_rt_json_read_int(&json, new, sizes[i / 2], (int64_t)(i % 2)) == 0
            && aic_rt_json_read_end(&json) == 0;
        if (is_read != (is_number && old_rc == 0) || (is_read && memcmp(new, old, sizeof(old)) != 0)) {
            test_fail("an integer of the quick way", text);
        }
    }
    /* The functions for the types of a program only get values of a checked text. */
    size_t end = 0;
    int64_t kind = 0;
    int is_value = aic_rt_json_parse_value(text.ptr, len, &end, &kind, 0) == 0 && end == len;
    for (int64_t bits = 32; is_value && bits <= 64; bits += 32) {
        unsigned char old[8] = { 0 };
        unsigned char new[8] = { 0 };
        int64_t old_rc = old_json_read_float(text.ptr, (int64_t)len, old, bits);
        int64_t new_rc = aic_rt_json_float_of(text.ptr, (int64_t)len, new, bits);
        if (new_rc != old_rc || memcmp(new, old, sizeof(old)) != 0) {
            test_fail("a float of a JSON text", text);
        }
    }
    test_free(text);
}

/* Finding or replacing "x" must still check the rest of the object. An error
 * in the new value belongs to that text, even when the object also repeats a key. */
static void test_object_error_location(void) {
    const char object[] = "{\"x\":1,\n\"b\":}";
    TestText bad = test_text(object, sizeof(object) - 1);
    char* out;
    int64_t len, kind, found;
    int64_t rc = aic_rt_json_object_get(
        bad.ptr, bad.len, bad.len, "x", 1, 1, &out, &len, &kind, &found);
    if (rc != AIC_RT_JSON_ERR_INVALID_JSON || out != NULL || found != 0 ||
        aic_rt_json_last_error_offset != (int64_t)bad.len - 1 ||
        aic_rt_json_last_error_line != 2 || aic_rt_json_last_error_column != 5) {
        test_fail("a JSON error after the key", bad);
    }
    rc = aic_rt_json_object_set(
        bad.ptr, bad.len, bad.len, "x", 1, 1, "0", 1, 1, &out, &len, &kind);
    if (rc != AIC_RT_JSON_ERR_INVALID_JSON || out != NULL ||
        aic_rt_json_last_error_offset != (int64_t)bad.len - 1 ||
        aic_rt_json_last_error_line != 2 || aic_rt_json_last_error_column != 5) {
        test_fail("a JSON error after the replaced key", bad);
    }
    test_free(bad);
    const char repeated[] = "{\"x\":0,\"x\":1}";
    bad = test_text("[1,\n ]", 6);
    rc = aic_rt_json_object_set(
        repeated, sizeof(repeated) - 1, 0, "x", 1, 1,
        bad.ptr, bad.len, bad.len, &out, &len, &kind);
    if (rc != AIC_RT_JSON_ERR_INVALID_JSON || out != NULL ||
        aic_rt_json_last_error_offset != 5 ||
        aic_rt_json_last_error_line != 2 || aic_rt_json_last_error_column != 2) {
        test_fail("a JSON error in the new value", bad);
    }
    test_free(bad);
}

static void test_json_texts(void) {
    test_object_error_location();
    /* Strings: random bytes, and pieces that are right or wrong. */
    static const char* const pieces[] = {
        "\\n", "\\\"", "\\\\", "\\/", "\\u0041", "\\u00e9", "\\u20AC", "\\ud83d\\ude00", "\\ud83d",
        "\\ude00", "\\ud83d\\u0041", "\\u12", "\\x", "\\", "\"", "\x1F", "\n", "\xC3\xA9", "\xC3",
        "\xE2\x82\xAC", "\xED\xA0\x80", "\x7F", "plain text of more than 8 bytes", "a", "bc", "def",
    };
    for (int i = 0; i < 200000; ++i) {
        char bytes[256];
        size_t len = 0;
        bytes[len++] = test_below(50) == 0 ? 'x' : '"';
        /* Most of them only have right pieces. */
        int is_right = test_below(4) != 0;
        for (size_t count = test_below(7); count > 0; --count) {
            size_t piece = is_right ? (size_t[]) { 0, 1, 2, 3, 4, 5, 6, 7, 17, 19, 21, 22, 23, 24, 25 }[test_below(15)]
                                    : test_below(26);
            size_t width = strlen(pieces[piece]);
            memcpy(bytes + len, pieces[piece], width);
            len += width;
        }
        if (test_below(10) != 0) {
            bytes[len++] = '"';
        }
        if (test_below(3) == 0) {
            bytes[len++] = ',';
        }
        TestText text = test_text(bytes, len);
        test_one_token(text);
        test_free(text);
    }
    for (size_t round = 0; round < 60; ++round) {
        for (size_t len = 0; len <= 65; ++len) {
            for (int kind = 0; kind < TEST_KINDS; ++kind) {
                TestText text = test_random_text((TestKind)kind, len == 65 ? 66 + test_below(500) : len);
                test_write_string(text);
                test_free(text);
            }
        }
    }
    for (int byte = 0; byte < 256; ++byte) {
        for (size_t at = 0; at < 17; ++at) {
            char bytes[17];
            memset(bytes, 'm', sizeof(bytes));
            bytes[at] = (char)byte;
            TestText text = test_text(bytes, sizeof(bytes));
            test_write_string(text);
            test_free(text);
        }
    }

    for (int i = 0; i < 40000; ++i) {
        test_json_len = 0;
        test_put_value(0);
        TestText text = test_text(test_json, test_json_len);
        test_read_value(text.ptr, text.len);
        test_free(text);
    }
    if (test_quick_objects < 5000) {
        test_fail("the number of objects of the quick way", test_text("", 0));
    }

    static const char* const numbers[] = {
        "0", "-0", "127", "128", "-128", "-129", "255", "256", "32767", "32768", "-32769", "65536",
        "2147483647", "2147483648", "-2147483649", "4294967296", "999999999999999999",
        "1000000000000000000", "9223372036854775807", "9223372036854775808", "-9223372036854775808",
        "-9223372036854775809", "18446744073709551615", "18446744073709551616",
        "170141183460469231731687303715884105727", "170141183460469231731687303715884105728",
        "-170141183460469231731687303715884105728", "-170141183460469231731687303715884105729",
        "340282366920938463463374607431768211455", "340282366920938463463374607431768211456",
        "9999999999999999999999999999999999999999999", "1.5", "1e3", "123456789012345678.5", "3.4e38",
        "3.5e38", "1e400", "-1e-400", "null", "\"1\"", "[", "", "-", "1234567890123456789x",
    };
    for (size_t i = 0; i < sizeof(numbers) / sizeof(numbers[0]); ++i) {
        test_json_number(numbers[i], strlen(numbers[i]));
    }
    for (int i = 0; i < 60000; ++i) {
        char bytes[44];
        size_t len = 1 + test_below(sizeof(bytes) - 1);
        for (size_t at = 0; at < len; ++at) {
            bytes[at] = (char)('0' + test_below(10));
        }
        if (test_below(2) == 0) {
            bytes[0] = '-';
        }
        if (len > 2 && test_below(3) == 0) {
            bytes[1 + test_below(len - 2)] = '.';
        }
        test_json_number(bytes, len);
    }
}
