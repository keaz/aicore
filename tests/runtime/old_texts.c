static int old_string_utf8_is_valid(const char* ptr, size_t len) {
    size_t cursor = 0;
    while (cursor < len) {
        size_t width = aic_rt_string_utf8_valid_prefix((const unsigned char*)(ptr + cursor), len - cursor);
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
    int is_utf8 = old_string_utf8_is_valid(text.ptr, text.len);
    size_t new_len = aic_rt_string_write_case(text.ptr, text.len, is_utf8, is_upper, NULL);
    *out = (char*)malloc(new_len + 1);
    aic_rt_string_write_case(text.ptr, text.len, is_utf8, is_upper, *out);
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

static void test_one_text(TestText text) {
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
