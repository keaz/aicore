/* Compares functions of the C runtime with the slower ones that they replaced.
 *
 * `tests/runtime_functions_tests.rs` puts the runtime next to this file as `runtime.c`
 * and builds both as one file, because the functions are `static`. The old functions
 * have the name `old_...` and exist only here. The input is random with a fixed start,
 * so each run does the same. Each input has a block of its exact size without a NUL
 * byte behind it: AddressSanitizer reports each read that goes too far. */
#include "runtime.c"

static uint64_t test_random_state = UINT64_C(0x9E3779B97F4A7C15);

static uint64_t test_random(void) {
    test_random_state ^= test_random_state << 13;
    test_random_state ^= test_random_state >> 7;
    test_random_state ^= test_random_state << 17;
    return test_random_state * UINT64_C(0x2545F4914F6CDD1D);
}

static size_t test_below(size_t limit) {
    return (size_t)(test_random() >> 16) % limit;
}

typedef struct {
    char* ptr;
    size_t len;
} TestText;

static TestText test_text(const char* bytes, size_t len) {
    TestText text = { len == 0 ? NULL : (char*)aic_rt_sys_malloc(len), len };
    if (len > 0) {
        memcpy(text.ptr, bytes, len);
    }
    return text;
}

static void test_free(TestText text) {
    aic_rt_sys_free(text.ptr);
}

static void test_fail(const char* what, TestText text) {
    fprintf(stderr, "%s differs for %zu bytes:", what, text.len);
    for (size_t i = 0; i < text.len; ++i) {
        fprintf(stderr, " %02x", (unsigned char)text.ptr[i]);
    }
    fprintf(stderr, "\n");
    exit(1);
}

/* Random text of `len` bytes. */
typedef enum {
    TEST_TWO_LETTERS,
    TEST_ASCII,
    TEST_UTF8,
    TEST_ONE_BYTE_BROKEN,
    TEST_BYTES,
    TEST_KINDS
} TestKind;

static TestText test_random_text(TestKind kind, size_t len) {
    char* bytes = (char*)aic_rt_sys_malloc(len + 4);
    size_t at = 0;
    while (at < len) {
        if (kind == TEST_TWO_LETTERS) {
            bytes[at++] = (char)('a' + test_below(2));
        } else if (kind == TEST_ASCII || (kind != TEST_BYTES && test_below(3) != 0)) {
            bytes[at++] = (char)test_below(128);
        } else if (kind == TEST_BYTES) {
            bytes[at++] = (char)test_below(256);
        } else {
            static const uint32_t ends[] = { 0x7F, 0x250, 0x7FF, 0xFFFF, 0x10FFFF };
            uint32_t codepoint = (uint32_t)test_below(ends[test_below(5)] + 1);
            at += aic_rt_char_encode_utf8(codepoint, (unsigned char*)bytes + at);
        }
    }
    /* The last character can be cut, so not each text of this kind is UTF-8. */
    TestText text = test_text(bytes, len);
    aic_rt_sys_free(bytes);
    if (kind == TEST_ONE_BYTE_BROKEN && len > 0) {
        text.ptr[test_below(len)] ^= (char)(1 << test_below(8));
    }
    return text;
}

#include "old_texts.c"
#include "old_numbers.c"
#include "old_json.c"

int main(void) {
    test_texts();
    test_numbers();
    test_json_texts();
    test_long_searches();
    printf("the same\n");
    return 0;
}
