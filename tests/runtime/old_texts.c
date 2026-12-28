/* The width of the character at the start, or 0 when the bytes begin with none. It reads the
 * number of the character and compares it, and the runtime compares the bytes. */
static size_t old_string_valid_width(const char* ptr, size_t len, uint32_t* codepoint) {
    static const uint32_t least[] = { 0, 0, 0x80, 0x800, 0x10000 };
    unsigned char first = (unsigned char)ptr[0];
    size_t width = first < 0x80 ? 1 : first < 0xC0 ? 0 : first < 0xE0 ? 2 : first < 0xF0 ? 3
        : first < 0xF8 ? 4 : 0;
    if (width == 0 || width > len) {
        return 0;
    }
    uint32_t number = width == 1 ? first : first & (0x7Fu >> width);
    for (size_t i = 1; i < width; ++i) {
        if (((unsigned char)ptr[i] & 0xC0) != 0x80) {
            return 0;
        }
        number = number << 6 | ((unsigned char)ptr[i] & 0x3F);
    }
    if (number < least[width] || number > 0x10FFFF || (number >= 0xD800 && number <= 0xDFFF)) {
        return 0;
    }
    *codepoint = number;
    return width;
}

static int old_string_utf8_is_valid(const char* ptr, size_t len) {
    size_t cursor = 0;
    while (cursor < len) {
        uint32_t codepoint = 0;
        size_t width = old_string_valid_width(ptr + cursor, len - cursor, &codepoint);
        if (width == 0) {
            return 0;
        }
        cursor += width;
    }
    return 1;
}

static int old_string_is_ascii(const char* ptr, size_t len) {
    for (size_t i = 0; i < len; ++i) {
        if (((unsigned char)ptr[i]) > 0x7F) {
            return 0;
        }
    }
    return 1;
}

static int64_t old_string_find_first_raw(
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
    for (size_t i = start; i + needle_len <= haystack_len; ++i) {
        if (memcmp(haystack + i, needle, needle_len) == 0) {
            return (int64_t)i;
        }
    }
    return -1;
}

static int64_t old_string_find_last_raw(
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
    for (size_t i = haystack_len - needle_len + 1; i > 0; --i) {
        size_t idx = i - 1;
        if (memcmp(haystack + idx, needle, needle_len) == 0) {
            return (int64_t)idx;
        }
    }
    return -1;
}

static void old_string_change_case(TestText text, int is_upper, char** out, int64_t* out_len) {
    size_t new_len = aic_rt_string_write_case(text.ptr, text.len, is_upper, NULL);
    *out = (char*)malloc(new_len + 1);
    aic_rt_string_write_case(text.ptr, text.len, is_upper, *out);
    (*out)[new_len] = '\0';
    *out_len = (int64_t)new_len;
}

/* Splits the text, or puts `with` in the place of each `delimiter`. */
static size_t old_string_split(TestText text, TestText delimiter, AicString* parts) {
    size_t count = 0;
    size_t cursor = 0;
    while (cursor <= text.len) {
        int64_t pos = old_string_find_first_raw(text.ptr, text.len, delimiter.ptr, delimiter.len, cursor);
        size_t end = pos < 0 ? text.len : (size_t)pos;
        /* C does not allow `NULL + 0`. */
        char* part = text.ptr == NULL ? NULL : text.ptr + cursor;
        parts[count++] = (AicString) { part, (int64_t)(end - cursor), 0 };
        if (pos < 0) {
            break;
        }
        cursor = (size_t)pos + delimiter.len;
    }
    return count;
}

static void test_split_and_replace(TestText text, TestText delimiter, TestText with) {
    int64_t len = (int64_t)text.len;
    int64_t delimiter_len = (int64_t)delimiter.len;
    AicString* old = (AicString*)aic_rt_sys_malloc((text.len + 1) * sizeof(AicString));
    size_t old_count = 1;
    if (delimiter.len == 0) {
        old[0] = (AicString) { text.ptr, len, 0 };
    } else {
        old_count = old_string_split(text, delimiter, old);
    }
    AicString* new = NULL;
    int64_t new_count = 0;
    aic_rt_string_split(
        text.ptr, len, len, delimiter.ptr, delimiter_len, delimiter_len, (char**)&new, &new_count);
    if ((size_t)new_count != old_count) {
        test_fail("the number of parts", text);
    }
    size_t replaced_len = 0;
    for (size_t i = 0; i < old_count; ++i) {
        if (new[i].len != old[i].len || new[i].cap != old[i].len || new[i].ptr[new[i].len] != '\0'
            || (old[i].len > 0 && memcmp(new[i].ptr, old[i].ptr, (size_t)old[i].len) != 0)) {
            test_fail("a part", text);
        }
        free((void*)new[i].ptr);
        replaced_len += (size_t)old[i].len + (i > 0 ? with.len : 0);
    }
    free(new);

    /* A loop over the parts makes one after the other. */
    int64_t place = 0;
    AicString part;
    for (size_t i = 0; i < old_count; ++i) {
        if (aic_rt_string_next_part(
                text.ptr, len, delimiter.ptr, delimiter_len, &place, (char**)&part.ptr, &part.len)
                != 1
            || part.len != old[i].len || part.ptr[part.len] != '\0'
            || (part.len > 0 && memcmp(part.ptr, old[i].ptr, (size_t)part.len) != 0)) {
            test_fail("a part of a loop", text);
        }
        free((void*)part.ptr);
    }
    for (int turn = 0; turn < 2; ++turn) {
        if (aic_rt_string_next_part(
                text.ptr, len, delimiter.ptr, delimiter_len, &place, (char**)&part.ptr, &part.len)
                != 0
            || part.ptr != NULL || part.len != 0) {
            test_fail("the end of a loop over the parts", text);
        }
    }

    char* replaced = NULL;
    int64_t new_len = 0;
    aic_rt_string_replace(text.ptr, len, len, delimiter.ptr, delimiter_len, delimiter_len,
        with.ptr, (int64_t)with.len, (int64_t)with.len, &replaced, &new_len);
    if ((size_t)new_len != replaced_len || replaced[replaced_len] != '\0') {
        test_fail("the length after replace", text);
    }
    const char* at = replaced;
    for (size_t i = 0; i < old_count; ++i) {
        if (i > 0 && with.len > 0) {
            if (memcmp(at, with.ptr, with.len) != 0) {
                test_fail("replace", text);
            }
            at += with.len;
        }
        if (old[i].len > 0 && memcmp(at, old[i].ptr, (size_t)old[i].len) != 0) {
            test_fail("replace", text);
        }
        at += old[i].len;
    }
    free(replaced);
    aic_rt_sys_free(old);
}

static void test_copy(TestText text) {
    char* old = (char*)aic_rt_sys_malloc(text.len + 1);
    char* copy = (char*)aic_rt_sys_malloc(text.len + 1);
    /* The byte behind the copy stays. */
    old[text.len] = 'q';
    copy[text.len] = 'q';
    if (text.len > 0) {
        memcpy(old, text.ptr, text.len);
        aic_rt_copy_text(copy, text.ptr, text.len);
    }
    if (memcmp(old, copy, text.len + 1) != 0) {
        test_fail("a copy", text);
    }
    int is_same = aic_rt_is_same_text(copy, text.ptr, text.len);
    for (size_t at = 0; at < text.len; at += 1 + text.len / 64) {
        copy[at] ^= 1;
        is_same = is_same && !aic_rt_is_same_text(copy, text.ptr, text.len);
        copy[at] ^= 1;
    }
    if (!is_same) {
        test_fail("the comparison of two texts", text);
    }
    aic_rt_sys_free(old);
    aic_rt_sys_free(copy);
}

/* All functions see the same characters: the loop, `char.chars`, `char_at`, `substring` and
 * `bytes_to_string_lossy`. */
static void test_characters(TestText text) {
    int64_t len = (int64_t)text.len;
    int32_t* all = NULL;
    int64_t count = -1;
    aic_rt_char_chars(text.ptr, len, len, (char**)&all, &count);
    char* shown = NULL;
    int64_t shown_len = -1;
    aic_rt_string_bytes_to_string_lossy(text.ptr, len, len, &shown, &shown_len);
    size_t cursor = 0;
    int64_t next = 0;
    size_t shown_at = 0;
    int64_t index = 0;
    for (; cursor < text.len; ++index) {
        uint32_t codepoint = 0;
        const char* bytes = text.ptr + cursor;
        size_t width = old_string_valid_width(bytes, text.len - cursor, &codepoint);
        const char* seen = bytes;
        size_t seen_len = width;
        if (width == 0) {
            codepoint = 0xFFFD;
            seen = "\xEF\xBF\xBD";
            seen_len = 3;
            width = 1;
        }
        if (aic_rt_char_next(text.ptr, len, &next) != (int32_t)codepoint
            || (size_t)next != cursor + width) {
            test_fail("a character of the loop", text);
        }
        if (index >= count || all[index] != (int32_t)codepoint) {
            test_fail("char.chars", text);
        }
        if (shown_at + seen_len > (size_t)shown_len || memcmp(shown + shown_at, seen, seen_len) != 0) {
            test_fail("bytes_to_string_lossy", text);
        }
        char* one = NULL;
        int64_t one_len = 0;
        if (aic_rt_string_char_at(text.ptr, len, len, index, &one, &one_len) != 1
            || (size_t)one_len != seen_len || memcmp(one, seen, seen_len) != 0) {
            test_fail("char_at", text);
        }
        free(one);
        aic_rt_string_substring(text.ptr, len, len, index, index + 1, &one, &one_len);
        if ((size_t)one_len != width || memcmp(one, bytes, width) != 0) {
            test_fail("substring", text);
        }
        free(one);
        shown_at += seen_len;
        cursor += width;
    }
    int64_t before = -1, after = len + 1;
    if (aic_rt_char_next(text.ptr, len, &next) != -1 || next != len
        || aic_rt_char_next(text.ptr, len, &before) != -1 || before != -1
        || aic_rt_char_next(text.ptr, len, &after) != -1 || after != len + 1) {
        test_fail("outside the text", text);
    }
    char* whole = NULL;
    int64_t whole_len = -1;
    aic_rt_string_substring(text.ptr, len, len, 0, count, &whole, &whole_len);
    char* none = NULL;
    int64_t none_len = 0;
    if (index != count || shown_at != (size_t)shown_len || whole_len != len
        || (len > 0 && memcmp(whole, text.ptr, text.len) != 0)
        || aic_rt_string_char_at(text.ptr, len, len, count, &none, &none_len) != 0) {
        test_fail("the number of characters", text);
    }
    free(whole);
    free(shown);
    free(all);
}

static void test_one_text(TestText text) {
    if (text.len <= 65) {
        test_characters(text);
    }
    test_copy(text);
    int64_t len = (int64_t)text.len;
    int is_utf8 = old_string_utf8_is_valid(text.ptr, text.len);
    if (aic_rt_string_utf8_is_valid(text.ptr, text.len) != is_utf8
        || aic_rt_string_is_valid_utf8(text.ptr, len, len) != is_utf8) {
        test_fail("the check of UTF-8", text);
    }
    if (aic_rt_string_is_ascii(text.ptr, len, len) != old_string_is_ascii(text.ptr, text.len)) {
        test_fail("is_ascii", text);
    }
    for (int is_upper = 0; is_upper < 2; ++is_upper) {
        char* old = NULL;
        char* new = NULL;
        int64_t old_len = 0;
        int64_t new_len = 0;
        old_string_change_case(text, is_upper, &old, &old_len);
        aic_rt_string_change_case(text.ptr, len, is_upper, &new, &new_len);
        /* With the NUL byte at the end. */
        if (new_len != old_len || memcmp(new, old, (size_t)old_len + 1) != 0) {
            test_fail(is_upper ? "to_upper" : "to_lower", text);
        }
        free(old);
        free(new);
    }
}

static void test_search(TestText text, TestText needle) {
    for (size_t start = 0; start <= text.len + 1; ++start) {
        if (aic_rt_string_find_first_raw(text.ptr, text.len, needle.ptr, needle.len, start)
            != old_string_find_first_raw(text.ptr, text.len, needle.ptr, needle.len, start)) {
            fprintf(stderr, "needle of %zu bytes, start %zu\n", needle.len, start);
            test_fail("the first place", text);
        }
    }
    if (aic_rt_string_find_last_raw(text.ptr, text.len, needle.ptr, needle.len)
        != old_string_find_last_raw(text.ptr, text.len, needle.ptr, needle.len)) {
        fprintf(stderr, "needle of %zu bytes\n", needle.len);
        test_fail("the last place", text);
    }
}

/* Texts that are the first or the last of their kind, and broken ones. */
static const char* const test_sequences[] = {
    "\x7F", "\x80", "\xBF", "\xC0\x80", "\xC1\xBF", "\xC2\x80", "\xDF\xBF", "\xDF", "\xE0\x9F\xBF",
    "\xE0\xA0\x80", "\xE1\x80\x80", "\xED\x9F\xBF", "\xED\xA0\x80", "\xEF\xBF\xBF", "\xEF\xBF",
    "\xF0\x8F\xBF\xBF", "\xF0\x90\x80\x80", "\xF4\x8F\xBF\xBF", "\xF4\x90\x80\x80", "\xF4\x8F\xBF",
    "\xF5\x80\x80\x80", "\xFF", "\xC3\xBF", "\xC5\xB8", "\xCF\x82", "\xD1\x9F", "@", "[", "`", "{",
};

/* These functions are not new, but they add an offset to the address of the text too. */
static void test_empty_text(const char* ptr) {
    char* out[2] = { NULL, NULL };
    int64_t len[2] = { 1, 1 };
    aic_rt_string_trim(ptr, 0, 0, &out[0], &len[0]);
    aic_rt_string_trim_start(ptr, 0, 0, &out[1], &len[1]);
    AicRtText text = { 0 };
    aic_rt_text_add_quoted(&text, ptr, 0, 0);
    if (len[0] != 0 || len[1] != 0 || text.len != 2 || memcmp(text.data, "\"\"", 2) != 0) {
        test_fail("an empty text", (TestText) { NULL, 0 });
    }
    free(out[0]);
    free(out[1]);
    free(text.data);
}

/* Every start, including those inside a matching run. Try both a periodic
 * needle and one with the same ends but a difference inside the period. */
static void test_long_searches(void) {
    const size_t lengths[] = { 31, 32, 33, 64, 65, 127 };
    for (size_t round = 0; round < 240; ++round) {
        size_t len = lengths[round % (sizeof(lengths) / sizeof(lengths[0]))];
        TestText text = test_random_text(TEST_BYTES, len + 128 + test_below(64));
        size_t period = 1 + test_below(12);
        for (size_t i = period; i < text.len; ++i) {
            text.ptr[i] = text.ptr[i - period];
        }
        TestText needle = test_text(text.ptr + test_below(period), len);
        test_search(text, needle);
        needle.ptr[1 + test_below(len - 2)] ^= 1;
        test_search(text, needle);
        memcpy(text.ptr + test_below(text.len - len + 1), needle.ptr, len);
        test_search(text, needle);
        test_free(needle);
        test_free(text);
    }
}

static void test_texts(void) {
    test_empty_text(NULL);
    test_empty_text("");
    /* Each sequence behind and before 0 to 17 letters. */
    for (size_t i = 0; i < sizeof(test_sequences) / sizeof(test_sequences[0]); ++i) {
        for (size_t before = 0; before < 18; ++before) {
            for (size_t after = 0; after < 18; ++after) {
                char bytes[64];
                size_t len = strlen(test_sequences[i]);
                memset(bytes, 'm', sizeof(bytes));
                memcpy(bytes + before, test_sequences[i], len);
                TestText text = test_text(bytes, before + len + after);
                test_one_text(text);
                test_free(text);
            }
        }
    }
    for (size_t round = 0; round < 60; ++round) {
        for (size_t len = 0; len <= 65; ++len) {
            size_t size = len == 65 ? 66 + test_below(3000) : len;
            for (int kind = 0; kind < TEST_KINDS; ++kind) {
                TestText text = test_random_text((TestKind)kind, size);
                test_one_text(text);
                TestText delimiter = test_random_text((TestKind)kind, test_below(4));
                TestText with = test_random_text((TestKind)kind, test_below(5));
                test_split_and_replace(text, delimiter, with);
                test_free(delimiter);
                test_free(with);
                if (size <= 64) {
                    /* A part of the text, and one that is there only by chance. */
                    size_t part_len = test_below(size + 1);
                    size_t from = test_below(size - part_len + 1);
                    TestText part = test_text(part_len == 0 ? "" : text.ptr + from, part_len);
                    test_search(text, part);
                    test_free(part);
                    TestText other = test_random_text((TestKind)kind, 1 + test_below(5));
                    test_search(text, other);
                    test_free(other);
                }
                test_free(text);
            }
        }
    }
}
