static size_t old_int_text(__int128 value, int64_t is_unsigned, char out[48]) {
    char buffer[48];
    size_t pos = sizeof(buffer);
    buffer[--pos] = '\0';
    unsigned __int128 magnitude;
    int negative = 0;
    if (is_unsigned) {
        magnitude = (unsigned __int128)value;
    } else if (value < 0) {
        negative = 1;
        magnitude = (unsigned __int128)0 - (unsigned __int128)value;
    } else {
        magnitude = (unsigned __int128)value;
    }
    do {
        buffer[--pos] = (char)('0' + (int)(magnitude % 10));
        magnitude /= 10;
    } while (magnitude != 0);
    if (negative) {
        buffer[--pos] = '-';
    }
    memcpy(out, buffer + pos, sizeof(buffer) - pos);
    return sizeof(buffer) - 1 - pos;
}

/* Without the fast ways for a number with few digits. */
static size_t old_float_text(double value, int is_single, char out[AIC_RT_FLOAT_TEXT_MAX]) {
    if (isnan(value)) {
        memcpy(out, "NaN", 4);
        return 3;
    }
    size_t len = 0;
    if (signbit(value)) {
        out[len++] = '-';
        value = -value;
    }
    if (isinf(value)) {
        memcpy(out + len, "inf", 4);
        return len + 3;
    }
    if (value <= (is_single ? 16777216.0 : 9007199254740992.0) && value == floor(value)) {
        int written = snprintf(
            out + len, AIC_RT_FLOAT_TEXT_MAX - len, "%" PRId64 ".0", (int64_t)value);
        return len + (size_t)written;
    }
    char digits[AIC_RT_FLOAT_TEXT_MAX];
    int exponent = aic_rt_float_shortest(value, is_single, digits);
    int count = (int)strlen(digits);
    if (exponent < -4 || exponent >= 16) {
        int written = snprintf(
            out + len,
            AIC_RT_FLOAT_TEXT_MAX - len,
            "%c%s%se%c%02d",
            digits[0],
            count > 1 ? "." : "",
            digits + 1,
            exponent < 0 ? '-' : '+',
            exponent < 0 ? -exponent : exponent);
        return len + (size_t)written;
    }
    if (exponent < 0) {
        out[len++] = '0';
        out[len++] = '.';
        for (int zeros = exponent + 1; zeros < 0; ++zeros) {
            out[len++] = '0';
        }
        memcpy(out + len, digits, (size_t)count + 1);
        return len + (size_t)count;
    }
    for (int i = 0; i <= exponent || i < count; ++i) {
        if (i == exponent + 1) {
            out[len++] = '.';
        }
        out[len++] = i < count ? digits[i] : '0';
    }
    if (count <= exponent + 1) {
        out[len++] = '.';
        out[len++] = '0';
    }
    out[len] = '\0';
    return len;
}

/* The numbers that `parse_float` took, without its texts of errors. */
static int old_parse_float(const char* ptr, size_t len, double* out) {
    size_t start = 0;
    size_t end = 0;
    aic_rt_string_trim_bounds(ptr, len, &start, &end);
    if (start >= end) {
        return 0;
    }
    char* text = aic_rt_copy_bytes(ptr + start, end - start);
    char* tail = NULL;
    double parsed = strtod(text, &tail);
    free(text);
    if (!aic_rt_string_is_decimal_float(ptr + start, end - start) || !isfinite(parsed)) {
        return 0;
    }
    *out = parsed;
    return 1;
}

static size_t old_string_format_into(
    const char* template_ptr,
    size_t template_n,
    const AicString* args,
    size_t arg_count,
    char* out
) {
    size_t total = 0;
    size_t in_pos = 0;
    while (in_pos < template_n) {
        size_t next = in_pos + 1;
        if (template_ptr[in_pos] == '{') {
            size_t index = 0;
            int has_digits = 0;
            int overflow = 0;
            size_t cursor = next;
            while (cursor < template_n && template_ptr[cursor] >= '0' && template_ptr[cursor] <= '9') {
                size_t digit = (size_t)(template_ptr[cursor] - '0');
                has_digits = 1;
                if (index > (SIZE_MAX - digit) / 10) {
                    overflow = 1;
                    break;
                }
                index = index * 10 + digit;
                cursor += 1;
            }
            if (!overflow && has_digits && cursor < template_n && template_ptr[cursor] == '}') {
                next = cursor + 1;
                if (index < arg_count) {
                    size_t arg_len = (size_t)args[index].len;
                    if (out != NULL && arg_len > 0) {
                        memcpy(out + total, args[index].ptr, arg_len);
                    }
                    total += arg_len;
                    in_pos = next;
                    continue;
                }
            }
        }
        while (in_pos < next) {
            if (out != NULL) {
                out[total] = template_ptr[in_pos];
            }
            total += 1;
            in_pos += 1;
        }
    }
    return total;
}

/* The room for a number in an f-string, between bytes that nobody may change. */
typedef struct { char before[8]; char bytes[AIC_RT_NUMBER_ROOM]; char behind[8]; } TestRoom;

static TestRoom test_room(void) {
    TestRoom room;
    memset(&room, '#', sizeof(room));
    return room;
}

static void test_room_edges(const TestRoom* room, TestText expected) {
    if (memcmp(room->before, "########", 8) != 0 || memcmp(room->behind, "########", 8) != 0) {
        test_fail("a number outside of its room", expected);
    }
}

static void test_one_int(__int128 value) {
    for (int64_t is_unsigned = 0; is_unsigned < 2; ++is_unsigned) {
        char old[48];
        size_t old_len = old_int_text(value, is_unsigned, old);
        TestText expected = { old, old_len };
        char* text = NULL;
        int64_t len = 0;
        aic_rt_string_i128_to_string(value, is_unsigned, &text, &len);
        /* With the NUL byte at the end. */
        if ((size_t)len != old_len || memcmp(text, old, old_len + 1) != 0) {
            test_fail("the text of an integer", expected);
        }
        free(text);
        TestRoom room = test_room();
        len = aic_rt_int_text_to(value, is_unsigned, room.bytes);
        if ((size_t)len != old_len
            || memcmp(room.bytes + AIC_RT_NUMBER_ROOM - len, old, old_len) != 0) {
            test_fail("the text of an integer in a room", expected);
        }
        test_room_edges(&room, expected);
        AicRtText built = { NULL, 0, 0 };
        aic_rt_text_add_int(&built, value, is_unsigned);
        if ((size_t)built.len != old_len || memcmp(built.data, old, old_len) != 0) {
            test_fail("an integer in a text", expected);
        }
        free(built.data);
        if (is_unsigned || value < INT64_MIN || value > INT64_MAX) {
            continue;
        }
        aic_rt_string_int_to_string((int64_t)value, &text, &len);
        if ((size_t)len != old_len || memcmp(text, old, old_len + 1) != 0) {
            test_fail("int_to_string", expected);
        }
        free(text);
    }
}

static void test_one_float(double value) {
    for (int is_single = 0; is_single < 2; ++is_single) {
        double shown = is_single ? (double)(float)value : value;
        char old[AIC_RT_FLOAT_TEXT_MAX];
        size_t old_len = old_float_text(shown, is_single, old);
        char* text = NULL;
        int64_t len = 0;
        aic_rt_string_float_to_string(shown, is_single, &text, &len);
        if ((size_t)len != old_len || memcmp(text, old, old_len + 1) != 0) {
            fprintf(stderr, "%s\n", text);
            test_fail("the text of a float", (TestText) { old, old_len });
        }
        free(text);
        TestRoom room = test_room();
        len = aic_rt_float_text_to(shown, is_single, room.bytes);
        /* The sign, 17 digits, the point and `e-308`. */
        if ((size_t)len != old_len || len > 24 || memcmp(room.bytes, old, old_len) != 0) {
            test_fail("the text of a float in a room", (TestText) { old, old_len });
        }
        test_room_edges(&room, (TestText) { old, old_len });
    }
}

static void test_one_float_text(TestText text) {
    double old = 0.0;
    double new = 0.0;
    char* error = NULL;
    int64_t error_len = 0;
    int is_number = old_parse_float(text.ptr, text.len, &old);
    int64_t failed = aic_rt_string_parse_float(
        text.ptr, (int64_t)text.len, (int64_t)text.len, &new, &error, &error_len);
    free(error);
    /* The same bits, so -0.0 is not 0.0. */
    if ((failed == 0) != is_number || (is_number && memcmp(&old, &new, sizeof(old)) != 0)) {
        test_fail("parse_float", text);
    }
}

static void test_one_format(TestText template, const AicString* args, size_t count) {
    size_t old_len = old_string_format_into(template.ptr, template.len, args, count, NULL);
    char* old = (char*)aic_rt_sys_malloc(old_len + 1);
    old_string_format_into(template.ptr, template.len, args, count, old);
    old[old_len] = '\0';
    char* new = NULL;
    int64_t new_len = 0;
    aic_rt_string_format(template.ptr, (int64_t)template.len, (int64_t)template.len,
        (const char*)args, (int64_t)count, (int64_t)count, &new, &new_len);
    if ((size_t)new_len != old_len || memcmp(new, old, old_len + 1) != 0) {
        test_fail("format", template);
    }
    free(new);
    AicString text = { aic_rt_copy_bytes("ab", 2), 2, 0 };
    aic_rt_string_append_format(&text, template.ptr, (int64_t)template.len, args, (int64_t)count, 0);
    if ((size_t)text.len != 2 + old_len || memcmp(text.ptr, "ab", 2) != 0
        || memcmp(text.ptr + 2, old, old_len) != 0) {
        test_fail("append_format", template);
    }
    free((void*)text.ptr);
    aic_rt_sys_free(old);
}

static void test_numbers(void) {
    /* The limits of each number of digits and of bits. */
    unsigned __int128 power = 1;
    for (int digits = 0; digits < 39; ++digits, power *= 10) {
        for (int step = -2; step <= 2; ++step) {
            test_one_int((__int128)(power + (unsigned __int128)step));
            test_one_int(-(__int128)(power + (unsigned __int128)step));
            test_one_int((__int128)(power * 3 + (unsigned __int128)step));
        }
    }
    for (int bit = 0; bit < 128; ++bit) {
        for (int step = -1; step <= 1; ++step) {
            test_one_int((__int128)(((unsigned __int128)1 << bit) + (unsigned __int128)step));
        }
    }
    for (int i = 0; i < 20000; ++i) {
        unsigned __int128 bits = ((unsigned __int128)test_random() << 64) | test_random();
        test_one_int((__int128)(bits >> test_below(128)));
        test_one_int(-(__int128)(bits >> (1 + test_below(127))));
    }

    static const double floats[] = {
        0.0, 0.1, 0.5, 0.001, 0.0009999999999999998, 0.0010000000000000002, 0.002, 0.007, 0.999,
        0.9999, 1.005, 1.015, 999999999999.999, 999999999999.9999, 1e12, 1000000000000.001,
        1e15, 1e16, 9007199254740991.0, 9007199254740992.0, 9007199254740994.0, 16777216.0,
        16777217.0, 131072.125, 8388607.5, 0.30000000000000004, 1e-4, 1e-5, 1e22, 1e23, 5e-324,
        2.2250738585072014e-308, 1.7976931348623157e308, 1.1754943508222875e-38,
        3.4028234663852886e38, INFINITY, NAN,
    };
    for (size_t i = 0; i < sizeof(floats) / sizeof(floats[0]); ++i) {
        test_one_float(floats[i]);
        test_one_float(-floats[i]);
    }
    for (int i = 0; i < 40000; ++i) {
        uint64_t bits = test_random();
        double value = 0.0;
        memcpy(&value, &bits, sizeof(value));
        test_one_float(value);
        /* Few digits, and the numbers next to them. */
        value = (double)(test_random() >> (14 + test_below(50))) / 1000.0;
        test_one_float(value);
        test_one_float(nextafter(value, INFINITY));
        test_one_float(nextafter(value, 0.0));
        test_one_float((double)(test_random() >> (1 + test_below(63))) / 1e6);
    }

    static const char* const texts[] = {
        "", "0", "-0", "+0", "-0.0", ".5", "5.", ".", "-", "+", "-.", "1.2.3", "..1", "1-2", "--1",
        " 1.5 ", "1.5\n", "1 5", "1e3", "1.e3", "e3", "0x10", "inf", "nan", "NaN", "1e400", "-1e400",
        "1e-400", "999999999999999", "9999999999999999", "99999999999999999", "9007199254740993",
        "0.000000000000001", "0.00000000000001", "00000000000000.1", "000000000000000.1",
        "123456789012.345", "1234567890123.456", "0.1234567890123456", "4.35", "0.3", "2.675",
        "1.7976931348623157e308", "1.7976931348623159e308", "5e-324", "2e-324", "1,5", "1.5f",
    };
    for (size_t i = 0; i < sizeof(texts) / sizeof(texts[0]); ++i) {
        TestText text = test_text(texts[i], strlen(texts[i]));
        test_one_float_text(text);
        test_free(text);
    }
    for (int i = 0; i < 100000; ++i) {
        char bytes[24];
        size_t len = 1 + test_below(sizeof(bytes) - 1);
        size_t kinds = 10 + test_below(4);
        for (size_t at = 0; at < len; ++at) {
            bytes[at] = "0123456789.-+e"[test_below(at == 0 ? 14 : kinds)];
        }
        /* One point at most, so most of the texts are numbers. */
        for (size_t at = 1; at < len; ++at) {
            bytes[at] = bytes[at] == '.' ? '7' : bytes[at];
        }
        bytes[test_below(len)] = '.';
        TestText text = test_text(bytes, len);
        test_one_float_text(text);
        test_free(text);
    }

    for (int i = 0; i < 20000; ++i) {
        AicString args[12];
        size_t count = test_below(13);
        for (size_t at = 0; at < count; ++at) {
            /* Some long ones, because a long text is not written in one walk. */
            size_t len = test_below(3) == 0 ? 0 : test_below(test_below(50) == 0 ? 5000 : 12);
            args[at] = (AicString) { test_random_text(TEST_ASCII, len).ptr, (int64_t)len, (int64_t)len };
        }
        char bytes[256];
        size_t len = 0;
        /* Each argument once and in order like an f-string, or in any way. */
        int in_order = i % 2;
        size_t holes = in_order ? count : test_below(13);
        for (size_t hole = 0; hole <= holes; ++hole) {
            for (size_t letters = test_below(4); letters > 0; --letters) {
                bytes[len++] = "ab{}0"[test_below(in_order ? 2 : 5)];
            }
            if (hole < holes) {
                size_t index = in_order ? hole : test_below(14);
                len += (size_t)snprintf(bytes + len, 8, index == 13 ? "{0%zu}" : "{%zu}", index);
            }
        }
        TestText template = test_text(bytes, len);
        test_one_format(template, args, count);
        test_free(template);
        for (size_t at = 0; at < count; ++at) {
            aic_rt_sys_free((void*)args[at].ptr);
        }
    }
}
