/* Count POSIX calls without putting test counters in a program. Fail the third
 * search to exercise the path that releases a partially built vector. */
#if defined(__linux__) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE 1
#endif
#include <assert.h>
#include <regex.h>
#include <stddef.h>

#ifdef TEST_WITHOUT_STARTEND
#undef REG_STARTEND
#endif

static int test_compiled, test_executions, test_disposed, test_fail_at, test_released;
static regmatch_t* test_scratch;

static int search(const regex_t* re, const char* text, size_t count, regmatch_t* matches, int flags) {
    if (++test_executions == 1) {
        test_scratch = matches;
    }
    assert(test_scratch == matches);
    if (test_executions == test_fail_at) {
        return REG_ESPACE;
    }
    return regexec(re, text, count, matches, flags);
}

#define regcomp(...) (++test_compiled, regcomp(__VA_ARGS__))
#define regexec(...) search(__VA_ARGS__)
#define regfree(...) (++test_disposed, regfree(__VA_ARGS__))
#include "runtime.c"

#ifdef AIC_RT_REGEX_NO_POSIX
int main(void) {
    AicVec result = {(unsigned char*)"old", 3, 3};
    int64_t err = aic_rt_regex_find_all(
        ".", 1, 1, 0, "x", 1, 1, NULL, &result.ptr, &result.len, &result.cap);
    assert(err == 4 && result.ptr == NULL && result.len == 0 && result.cap == 0);
    assert(test_compiled == 0 && test_executions == 0 && test_disposed == 0);
    puts("unsupported");
}
#else
static void release_match(void* slot) {
    AicRtRegexMatch* item = slot;
    ++test_released;
    free((void*)item->full.ptr);
    aic_rt_string_free_parts((AicString*)(uintptr_t)item->groups_ptr, (size_t)item->group_count);
}

static const AicRtElemOps ops = {.release = release_match};

static void scan(const char* pattern, const char* text, int64_t flags, int64_t count, int fail) {
    test_compiled = test_executions = test_disposed = test_released = 0;
    test_fail_at = fail;
    AicVec result = {0};
    int64_t err = aic_rt_regex_find_all(
        pattern, strlen(pattern), strlen(pattern), flags, text, strlen(text), strlen(text),
        &ops, &result.ptr, &result.len, &result.cap);
    assert(test_compiled == 1 && test_disposed == 1);
    if (fail != 0) {
        assert(err == 5 && test_executions == fail && test_released == fail - 1);
        assert(result.ptr == NULL && result.len == 0 && result.cap == 0);
        return;
    }
    assert(err == 0 && result.len == count);
    AicRtRegexMatch* items = (AicRtRegexMatch*)result.ptr;
    for (int64_t i = 0; i < count; ++i) {
        AicRtRegexMatch item = items[i];
        assert(item.start >= 0 && item.end <= (int64_t)strlen(text));
        assert(item.end - item.start == item.full.len);
        assert(memcmp(text + item.start, item.full.ptr, item.full.len) == 0);
        if (i != 0) {
            assert(item.start >= items[i - 1].end && item.end > items[i - 1].end);
        }
        if (item.group_count != 0) {
            AicString* groups = (AicString*)(uintptr_t)item.groups_ptr;
            assert(item.group_count == 2);
            assert(groups[0].len == 1 && groups[0].ptr[0] == 'a');
            assert(groups[1].len == item.full.len - 1);
            assert(memcmp(groups[1].ptr, item.full.ptr + 1, groups[1].len) == 0);
        }
    }
    aic_rt_vec_release(result.ptr, result.cap, sizeof(AicRtRegexMatch), &ops);
    assert(test_released == count);
}

int main(void) {
    scan("(a)(b)?", "ab a ab ab a a ab", 0, 7, 0);
    scan("(a)(b)?", "ab a ab ab a a ab", 0, 0, 3);
    scan("z+", "ab ab ab", 0, 0, 0);
    scan("x*", "", 0, 1, 0);
    scan("x*", "é😀", 0, 3, 0);
    scan("b*", "abba", 0, 3, 0);
    scan("^", "a\n\nb", AIC_RT_REGEX_FLAG_MULTILINE, 3, 0);
    scan("^a", "aaa", 0, 1, 0);
    scan("b$", "ab\nb", AIC_RT_REGEX_FLAG_MULTILINE, 2, 0);
    puts("one scan");
}
#endif
