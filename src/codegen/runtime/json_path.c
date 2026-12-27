/* The place of an error in a JSON text, such as `notes[2].title`. Only an error comes
 * here, so reading a text without one costs nothing more. */

/* The longest name in a path. A key of a map comes from outside. */
#define AIC_RT_JSON_PATH_NAME 64
/* The longest path, without the `...` for what is left out. */
#define AIC_RT_JSON_PATH_SHOWN 512

/* The part of `text` with at most `limit` bytes that has no half of a character. */
static int64_t aic_rt_json_path_cut(const char* text, int64_t len, int64_t limit) {
    if (len <= limit) {
        return len;
    }
    while (limit > 0 && ((unsigned char)text[limit] & 0xC0) == 0x80) {
        limit -= 1;
    }
    return limit;
}

/* Whether a terminal or a log can take the character for a command: a control character,
 * the end of a line, or a change of the direction of the text. */
static int aic_rt_json_path_is_unsafe(uint32_t code) {
    return code < 0x20 || (code >= 0x7F && code < 0xA0) || code == 0x061C ||
           code == 0x200E || code == 0x200F || (code >= 0x2028 && code <= 0x202E) ||
           (code >= 0x2066 && code <= 0x2069);
}

/* Adds `["name"]` with the escapes of JSON. */
static void aic_rt_json_path_quoted(AicRtText* path, const char* name, int64_t len) {
    int64_t shown = aic_rt_json_path_cut(name, len, AIC_RT_JSON_PATH_NAME);
    aic_rt_text_add(path, "[\"", 2);
    for (int64_t i = 0; i < shown;) {
        const unsigned char* at = (const unsigned char*)name + i;
        int64_t size = at[0] < 0x80 ? 1 : at[0] < 0xE0 ? 2 : at[0] < 0xF0 ? 3 : 4;
        size = size > shown - i ? shown - i : size;
        uint32_t code = at[0];
        if (size == 2) {
            code = ((code & 0x1Fu) << 6) | (at[1] & 0x3Fu);
        } else if (size == 3) {
            code = ((code & 0x0Fu) << 12) | ((at[1] & 0x3Fu) << 6) | (at[2] & 0x3Fu);
        }
        if (size < 4 && aic_rt_json_path_is_unsafe(code)) {
            const char* digits = "0123456789abcdef";
            char escape[6] = {
                '\\', 'u', digits[code >> 12], digits[(code >> 8) & 15],
                digits[(code >> 4) & 15], digits[code & 15]
            };
            aic_rt_text_add(path, escape, sizeof(escape));
        } else {
            if (code == '"' || code == '\\') {
                aic_rt_text_add(path, "\\", 1);
            }
            aic_rt_text_add(path, name + i, size);
        }
        i += size;
    }
    aic_rt_text_add(path, shown < len ? "...\"]" : "\"]", shown < len ? 5 : 2);
}

/* `out` gets the path for `rest` inside of the item `index`, or of the field `name` when
 * `index` is below 0. The caller owns it. */
void aic_rt_json_path(
    AicString* out,
    const char* name,
    int64_t len,
    int64_t index,
    const char* rest,
    int64_t rest_len
) {
    AicRtText path = {NULL, 0, 0};
    if (index >= 0) {
        aic_rt_text_add(&path, "[", 1);
        aic_rt_text_add_int(&path, index, 0);
        aic_rt_text_add(&path, "]", 1);
    } else {
        int is_plain = len > 0 && len <= AIC_RT_JSON_PATH_NAME;
        for (int64_t i = 0; is_plain && i < len; ++i) {
            unsigned char c = (unsigned char)name[i];
            is_plain = (c >= '0' && c <= '9') || (c >= 'A' && c <= 'Z') ||
                       (c >= 'a' && c <= 'z') || c == '_';
        }
        if (is_plain) {
            aic_rt_text_add(&path, name, len);
        } else {
            aic_rt_json_path_quoted(&path, name, len);
        }
    }
    if (rest_len > 0) {
        if (rest[0] != '[') {
            aic_rt_text_add(&path, ".", 1);
        }
        aic_rt_text_add(&path, rest, rest_len);
    }
    int64_t shown = aic_rt_json_path_cut(path.data, path.len, AIC_RT_JSON_PATH_SHOWN);
    if (shown < path.len) {
        path.len = shown;
        aic_rt_text_add(&path, "...", 3);
    }
    aic_rt_text_finish(&path);
    AicString result = {path.data, path.len, path.cap};
    *out = result;
}
