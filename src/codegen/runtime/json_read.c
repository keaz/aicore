/*
 * Reads a JSON text into the types of a program, from the front to the back.
 *
 * The generated function of a type asks for its parts one after the other, and each
 * function here moves behind what it read. There are two ways through a text:
 *
 * - The quick way reads a text that nobody has checked, in one pass. It takes the fields
 *   of an object in the order of the text. It refuses each text that
 *   `aic_rt_json_document` or the checked way refuses, and some rare ones that they take.
 *   Then nothing is known about the reason, and the generated code starts again with the
 *   checked way.
 * - The checked way reads a text after `aic_rt_json_document`. It finds the values of an
 *   object before it reads one, and gives the fields in the order of the type. So of
 *   several errors it always finds the same one.
 */

/* The answer of the quick way for everything that it does not take. */
#define AIC_RT_JSON_READ_AGAIN 9L

typedef struct {
    const char* text;
    int64_t len;
    /* The start of the next value. */
    int64_t pos;
    /* The end of this value. Only the checked way knows it. */
    int64_t end;
    /* The level of this value in lists and objects. Only for the quick way: the check
     * of a text has the limit. */
    int64_t depth;
    int64_t is_checked;
} AicJsonReader;

/* The keys without a field that the quick way remembers, to find one that comes twice. */
#define AIC_RT_JSON_UNKNOWN_KEYS 4

typedef struct {
    /* The place of the next field in the names. */
    int64_t next;
    /* The end of the object. The quick way only needs a 0 before the first entry. */
    int64_t end;
    int64_t unknown_count;
    AicJsonSlice unknown[AIC_RT_JSON_UNKNOWN_KEYS];
    /* The value of each name, or NULL. */
    AicJsonSlice fields[];
} AicJsonObject;

/* `generator_json_read.rs` makes the room for both. */
_Static_assert(sizeof(AicJsonReader) <= 6 * sizeof(int64_t), "the size of a reader");
_Static_assert(sizeof(AicJsonObject) == 11 * sizeof(int64_t), "the size of an object without fields");

static AIC_RT_INLINE void aic_rt_json_read_space(AicJsonReader* json) {
    while (json->pos < json->len && aic_rt_json_is_space(json->text[json->pos])) {
        json->pos += 1;
    }
}

/* The next byte, or 0 at the end. */
static AIC_RT_INLINE char aic_rt_json_read_peek(const AicJsonReader* json) {
    return json->pos < json->len ? json->text[json->pos] : 0;
}

/* Goes behind `mark` and the space around it. */
static AIC_RT_INLINE int aic_rt_json_read_mark(AicJsonReader* json, char mark) {
    aic_rt_json_read_space(json);
    if (aic_rt_json_read_peek(json) != mark) {
        return 0;
    }
    json->pos += 1;
    aic_rt_json_read_space(json);
    return 1;
}

/* The next value of a checked text. The caller reads all of it. */
static const char* aic_rt_json_read_whole(AicJsonReader* json, int64_t* out_len) {
    const char* start = json->text + json->pos;
    *out_len = json->end - json->pos;
    json->pos = json->end;
    return start;
}

int64_t aic_rt_json_read_start(void* raw, const char* text, int64_t len, int64_t is_checked) {
    AicJsonReader* json = (AicJsonReader*)raw;
    memset(json, 0, sizeof(*json));
    json->text = text;
    json->len = len;
    json->is_checked = is_checked;
    if (is_checked) {
        int64_t rc = aic_rt_json_document(text, len, &json->text, &json->len);
        json->end = json->len;
        return rc;
    }
    aic_rt_json_limits_ensure();
    if (!aic_rt_string_slice_valid(text, len) || len > aic_rt_json_bytes_limit) {
        return AIC_RT_JSON_READ_AGAIN;
    }
    aic_rt_json_read_space(json);
    return 0;
}

/* After the whole value. */
int64_t aic_rt_json_read_end(void* raw) {
    AicJsonReader* json = (AicJsonReader*)raw;
    aic_rt_json_read_space(json);
    if (json->pos != json->len) {
        return AIC_RT_JSON_READ_AGAIN;
    }
    if (!json->is_checked) {
        /* `aic_rt_json_document` does the same. */
        aic_rt_json_record_error_location(json->text, (size_t)json->len, (size_t)json->len);
    }
    return 0;
}

/* Reads `word`, or gives the error for another value. */
static int64_t aic_rt_json_read_word(AicJsonReader* json, const char* word, int64_t len) {
    if (json->len - json->pos < len || memcmp(json->text + json->pos, word, (size_t)len) != 0) {
        return AIC_RT_JSON_READ_AGAIN;
    }
    json->pos += len;
    return 0;
}

int64_t aic_rt_json_read_null(void* raw) {
    AicJsonReader* json = (AicJsonReader*)raw;
    if (!json->is_checked) {
        return aic_rt_json_read_word(json, "null", 4);
    }
    int64_t len = 0;
    const char* text = aic_rt_json_read_whole(json, &len);
    return len > 0 && text[0] == 'n' ? 0 : AIC_RT_JSON_ERR_INVALID_TYPE;
}

int64_t aic_rt_json_read_bool(void* raw, unsigned char* out) {
    AicJsonReader* json = (AicJsonReader*)raw;
    if (!json->is_checked) {
        *out = aic_rt_json_read_peek(json) == 't';
        return *out ? aic_rt_json_read_word(json, "true", 4) : aic_rt_json_read_word(json, "false", 5);
    }
    int64_t len = 0;
    const char* text = aic_rt_json_read_whole(json, &len);
    if (len <= 0 || (text[0] != 't' && text[0] != 'f')) {
        return AIC_RT_JSON_ERR_INVALID_TYPE;
    }
    *out = text[0] == 't';
    return 0;
}

/* The number at the start of the next value, after a check of its form. */
static const char* aic_rt_json_read_number(AicJsonReader* json, int64_t* out_len) {
    size_t end = (size_t)json->pos;
    if (aic_rt_json_parse_number_token_typed(json->text, (size_t)json->len, &end) != 0) {
        return NULL;
    }
    json->end = (int64_t)end;
    return aic_rt_json_read_whole(json, out_len);
}

/* Reads an integer of `bits` bits. */
int64_t aic_rt_json_read_int(void* raw, void* out, int64_t bits, int64_t is_unsigned) {
    AicJsonReader* json = (AicJsonReader*)raw;
    int64_t len = 0;
    if (!json->is_checked) {
        if (bits == 64 && !is_unsigned) {
            /* Up to 18 digits fit into 64 bits. */
            const char* text = json->text;
            int is_negative = aic_rt_json_read_peek(json) == '-';
            int64_t start = json->pos + is_negative;
            int64_t last = json->len - start > 18 ? start + 18 : json->len;
            int64_t at = start;
            int64_t size = 0;
            while (at < last && text[at] >= '0' && text[at] <= '9') {
                size = size * 10 + (text[at] - '0');
                at += 1;
            }
            int has_form = at > start && (text[start] != '0' || at == start + 1);
            if (has_form && (at == json->len || !aic_rt_json_is_number_continuation(text[at]))) {
                size = is_negative ? -size : size;
                memcpy(out, &size, sizeof(size));
                json->pos = at;
                return 0;
            }
        }
        const char* text = aic_rt_json_read_number(json, &len);
        int is_read = text != NULL && aic_rt_json_int_of(text, len, out, bits, is_unsigned) == 0;
        return is_read ? 0 : AIC_RT_JSON_READ_AGAIN;
    }
    const char* text = aic_rt_json_read_whole(json, &len);
    return aic_rt_json_int_of(text, len, out, bits, is_unsigned);
}

/* A `Char` is its code point. */
int64_t aic_rt_json_read_char(void* raw, int32_t* out) {
    int64_t code = 0;
    int64_t rc = aic_rt_json_read_int(raw, &code, 64, 0);
    if (rc != 0) {
        return rc;
    }
    int value = 0;
    if (!aic_rt_char_int_to_char(code, &value)) {
        return ((AicJsonReader*)raw)->is_checked ? AIC_RT_JSON_ERR_INVALID_TYPE : AIC_RT_JSON_READ_AGAIN;
    }
    *out = (int32_t)value;
    return 0;
}

int64_t aic_rt_json_read_float(void* raw, void* out, int64_t bits) {
    AicJsonReader* json = (AicJsonReader*)raw;
    int64_t len = 0;
    if (!json->is_checked) {
        const char* text = aic_rt_json_read_number(json, &len);
        int is_read = text != NULL && aic_rt_json_float_of(text, len, out, bits) == 0;
        return is_read ? 0 : AIC_RT_JSON_READ_AGAIN;
    }
    const char* text = aic_rt_json_read_whole(json, &len);
    return aic_rt_json_float_of(text, len, out, bits);
}

int64_t aic_rt_json_read_string(void* raw, AicString* out) {
    AicJsonReader* json = (AicJsonReader*)raw;
    if (aic_rt_json_read_peek(json) != '"') {
        return json->is_checked ? AIC_RT_JSON_ERR_INVALID_TYPE : AIC_RT_JSON_READ_AGAIN;
    }
    size_t pos = (size_t)json->pos;
    char* bytes = NULL;
    size_t len = 0;
    int64_t rc = aic_rt_json_decode_string_token(json->text, (size_t)json->len, &pos, &bytes, &len);
    if (rc != 0) {
        return json->is_checked ? rc : AIC_RT_JSON_READ_AGAIN;
    }
    json->pos = (int64_t)pos;
    out->ptr = bytes;
    out->len = (int64_t)len;
    out->cap = (int64_t)len;
    return 0;
}

/* The parts of a `JsonValue` with the next value. */
int64_t aic_rt_json_read_value(void* raw, AicString* out_raw, int64_t* out_kind) {
    AicJsonReader* json = (AicJsonReader*)raw;
    out_raw->ptr = NULL;
    out_raw->len = 0;
    out_raw->cap = 0;
    *out_kind = AIC_RT_JSON_KIND_NULL;
    if (!json->is_checked) {
        size_t end = (size_t)json->pos;
        if (aic_rt_json_parse_value(json->text, (size_t)json->len, &end, NULL, (int)json->depth) != 0) {
            return AIC_RT_JSON_READ_AGAIN;
        }
        json->end = (int64_t)end;
    }
    int64_t len = 0;
    const char* text = aic_rt_json_read_whole(json, &len);
    if (len > 0) {
        *out_kind = aic_rt_json_kind_of(text[0]);
    }
    out_raw->ptr = aic_rt_copy_bytes(text, (size_t)len);
    out_raw->len = len;
    out_raw->cap = len;
    return 0;
}

/* Goes into a list or an object of the quick way. */
static int aic_rt_json_read_open(AicJsonReader* json, char open) {
    if (aic_rt_json_read_peek(json) != open) {
        return 0;
    }
    json->pos += 1;
    json->depth += 1;
    aic_rt_json_read_space(json);
    return json->is_checked || json->depth <= aic_rt_json_depth_limit;
}

/* Goes behind the last mark of a list or an object. */
static void aic_rt_json_read_close(AicJsonReader* json) {
    json->pos += 1;
    json->depth -= 1;
}

/* Starts an object of a type with the fields `names`. */
int64_t aic_rt_json_read_object(void* raw, const AicJsonSlice* names, int64_t count, void* raw_object) {
    AicJsonReader* json = (AicJsonReader*)raw;
    AicJsonObject* object = (AicJsonObject*)raw_object;
    object->next = 0;
    object->end = json->end;
    if (json->is_checked) {
        return aic_rt_json_fields(json->text + json->pos, json->end - json->pos, names, count, object->fields);
    }
    object->end = 0;
    object->unknown_count = 0;
    for (int64_t i = 0; i < count; ++i) {
        object->fields[i].ptr = NULL;
    }
    return aic_rt_json_read_open(json, '{') ? 0 : AIC_RT_JSON_READ_AGAIN;
}

/* Remembers a key without a field and goes behind its value. Returns 0 when the key is
 * there twice, for too many keys, and for a value that is no JSON. */
static int aic_rt_json_read_unknown(AicJsonReader* json, AicJsonObject* object, AicJsonSlice key) {
    for (int64_t i = 0; i < object->unknown_count; ++i) {
        const AicJsonSlice* other = &object->unknown[i];
        if (other->len == key.len && memcmp(other->ptr, key.ptr, (size_t)key.len) == 0) {
            return 0;
        }
    }
    if (object->unknown_count == AIC_RT_JSON_UNKNOWN_KEYS) {
        return 0;
    }
    object->unknown[object->unknown_count] = key;
    object->unknown_count += 1;
    size_t end = (size_t)json->pos;
    int64_t rc = aic_rt_json_parse_value(json->text, (size_t)json->len, &end, NULL, (int)json->depth);
    json->pos = (int64_t)end;
    return rc == 0;
}

/* Goes to the value of the next field and returns its place in `names`. Returns `count`
 * behind the object, and -1 when the quick way does not take it. The checked way returns
 * -2 for the first field when it is not there, -3 for the second one, and so on. */
int64_t aic_rt_json_read_field(void* raw, const AicJsonSlice* names, int64_t count, void* raw_object) {
    AicJsonReader* json = (AicJsonReader*)raw;
    AicJsonObject* object = (AicJsonObject*)raw_object;
    if (json->is_checked) {
        int64_t field = object->next;
        if (field == count) {
            json->pos = object->end;
            json->end = object->end;
            return count;
        }
        const AicJsonSlice* value = &object->fields[field];
        if (value->ptr == NULL) {
            return -2 - field;
        }
        json->pos = value->ptr - json->text;
        json->end = json->pos + value->len;
        object->next = field + 1;
        return field;
    }
    for (;;) {
        int is_first = object->end == 0;
        object->end = 1;
        if (!is_first) {
            aic_rt_json_read_space(json);
        }
        if (aic_rt_json_read_peek(json) == '}') {
            break;
        }
        if (!is_first && !aic_rt_json_read_mark(json, ',')) {
            return -1;
        }
        if (aic_rt_json_read_peek(json) != '"') {
            return -1;
        }
        size_t start = (size_t)json->pos + 1;
        size_t end = aic_rt_json_plain_end(json->text, (size_t)json->len, start, 1);
        if (end >= (size_t)json->len || json->text[end] != '"') {
            return -1;
        }
        AicJsonSlice key = { json->text + start, (int64_t)(end - start) };
        json->pos = (int64_t)end + 1;
        if (!aic_rt_json_read_mark(json, ':')) {
            return -1;
        }
        /* Most texts have the order of the type. */
        int64_t field = object->next;
        int64_t tries = 0;
        while (tries < count
            && (names[field].len != key.len || !aic_rt_is_same_text(names[field].ptr, key.ptr, (size_t)key.len))) {
            field = field + 1 == count ? 0 : field + 1;
            tries += 1;
        }
        if (tries < count) {
            if (object->fields[field].ptr != NULL) {
                return -1;
            }
            object->fields[field].ptr = key.ptr;
            object->next = field + 1 == count ? 0 : field + 1;
            return field;
        }
        if (!aic_rt_json_read_unknown(json, object, key)) {
            return -1;
        }
    }
    aic_rt_json_read_close(json);
    for (int64_t i = 0; i < count; ++i) {
        if (object->fields[i].ptr == NULL) {
            return -1;
        }
    }
    return count;
}

/* Starts an enum: an object with `tag` and `value`. The checked way finds both, and NULL
 * for one that is not there. The quick way only takes them in this order, as `to_json()`
 * writes them, and gives no NULL. */
int64_t aic_rt_json_read_enum(void* raw, void* raw_object) {
    static const AicJsonSlice names[2] = { { "tag", 3 }, { "value", 5 } };
    AicJsonReader* json = (AicJsonReader*)raw;
    AicJsonObject* object = (AicJsonObject*)raw_object;
    int64_t rc = aic_rt_json_read_object(raw, names, 2, raw_object);
    if (rc != 0 || json->is_checked) {
        return rc;
    }
    object->fields[0].ptr = json->text;
    object->fields[1].ptr = json->text;
    return aic_rt_json_read_word(json, "\"tag\"", 5) == 0 && aic_rt_json_read_mark(json, ':')
        ? 0
        : AIC_RT_JSON_READ_AGAIN;
}

/* The number of the variant that the tag names, see `aic_rt_json_variant_of`. After that
 * the value is next. */
int64_t aic_rt_json_read_variant(
    void* raw,
    void* raw_object,
    const AicJsonSlice* names,
    int64_t count,
    int64_t* out_index,
    AicString* out_unknown
) {
    AicJsonReader* json = (AicJsonReader*)raw;
    if (json->is_checked) {
        const AicJsonSlice* parts = ((AicJsonObject*)raw_object)->fields;
        json->pos = parts[1].ptr - json->text;
        json->end = json->pos + parts[1].len;
        return aic_rt_json_variant_of(parts[0].ptr, parts[0].len, names, count, out_index, out_unknown);
    }
    if (aic_rt_json_read_peek(json) != '"') {
        return AIC_RT_JSON_READ_AGAIN;
    }
    size_t start = (size_t)json->pos + 1;
    size_t end = aic_rt_json_plain_end(json->text, (size_t)json->len, start, 1);
    if (end >= (size_t)json->len || json->text[end] != '"') {
        return AIC_RT_JSON_READ_AGAIN;
    }
    int64_t index = 0;
    int64_t len = (int64_t)(end - start);
    while (index < count
        && (names[index].len != len || memcmp(names[index].ptr, json->text + start, (size_t)len) != 0)) {
        index += 1;
    }
    *out_index = index < count ? index : 0;
    json->pos = (int64_t)end + 1;
    int is_read = index < count && aic_rt_json_read_mark(json, ',')
        && aic_rt_json_read_word(json, "\"value\"", 7) == 0 && aic_rt_json_read_mark(json, ':');
    return is_read ? 0 : AIC_RT_JSON_READ_AGAIN;
}

/* Goes behind an enum. */
int64_t aic_rt_json_read_enum_end(void* raw, void* raw_object) {
    AicJsonReader* json = (AicJsonReader*)raw;
    if (json->is_checked) {
        json->end = ((AicJsonObject*)raw_object)->end;
        json->pos = json->end;
        return 0;
    }
    aic_rt_json_read_space(json);
    if (aic_rt_json_read_peek(json) != '}') {
        return AIC_RT_JSON_READ_AGAIN;
    }
    aic_rt_json_read_close(json);
    return 0;
}

/* Moves from the start of a list, or from the end of an item, to the next item. */
static int64_t aic_rt_json_read_next(AicJsonReader* json, int is_first, char open) {
    if (is_first) {
        if (!aic_rt_json_read_open(json, open)) {
            return json->is_checked ? AIC_RT_JSON_ERR_INVALID_TYPE : AIC_RT_JSON_READ_AGAIN;
        }
    } else {
        aic_rt_json_read_space(json);
    }
    if (aic_rt_json_read_peek(json) == (open == '[' ? ']' : '}')) {
        aic_rt_json_read_close(json);
        return AIC_RT_JSON_END;
    }
    return is_first || aic_rt_json_read_mark(json, ',') ? 0 : AIC_RT_JSON_READ_AGAIN;
}

static AIC_RT_INLINE void aic_rt_json_read_find_end(AicJsonReader* json) {
    if (json->is_checked) {
        json->end = (int64_t)aic_rt_json_value_end(json->text, (size_t)json->len, (size_t)json->pos);
    }
}

/* Goes to the next item of an array, or behind it. `count` starts as 0. */
int64_t aic_rt_json_read_item(void* raw, int64_t* count) {
    AicJsonReader* json = (AicJsonReader*)raw;
    int64_t rc = aic_rt_json_read_next(json, *count == 0, '[');
    if (rc == 0) {
        *count += 1;
        aic_rt_json_read_find_end(json);
    }
    return rc;
}

/* Before a map: the checked way refuses a key that comes twice here, and the quick way
 * at the end. */
int64_t aic_rt_json_read_map(void* raw) {
    AicJsonReader* json = (AicJsonReader*)raw;
    return json->is_checked
        ? aic_rt_json_fields(json->text + json->pos, json->end - json->pos, NULL, 0, NULL)
        : 0;
}

/* Goes to the value of the next entry, or behind the object. `count` starts as 0. The
 * caller owns the key, and puts the entry into the map `handle`. */
int64_t aic_rt_json_read_entry(void* raw, int64_t* count, int64_t handle, AicString* out_key) {
    AicJsonReader* json = (AicJsonReader*)raw;
    int64_t rc = aic_rt_json_read_next(json, *count == 0, '{');
    if (rc == AIC_RT_JSON_END && !json->is_checked) {
        int64_t size = 0;
        if (aic_rt_map_size(handle, &size) != 0 || size != *count) {
            return AIC_RT_JSON_READ_AGAIN;
        }
    }
    if (rc != 0) {
        return rc;
    }
    *count += 1;
    rc = aic_rt_json_read_string(raw, out_key);
    if (rc != 0) {
        return rc;
    }
    if (!aic_rt_json_read_mark(json, ':')) {
        return AIC_RT_JSON_READ_AGAIN;
    }
    aic_rt_json_read_find_end(json);
    return 0;
}
