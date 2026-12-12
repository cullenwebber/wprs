/*
 * wprs_guest.h — Header-only C/C++ SDK for drop-in WPRS WASM plugins and themes.
 *
 * Build with clang + wasi-sdk:
 *   clang --target=wasm32-wasi -O2 -mexec-model=reactor -o plugin.wasm plugin.c
 */
#ifndef WPRS_GUEST_H
#define WPRS_GUEST_H

#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#define WPRS_ABI_VERSION 1

#ifdef __wasm__
#define WPRS_EXPORT(name) __attribute__((export_name(name)))
#define WPRS_IMPORT(mod, name) __attribute__((import_module(mod), import_name(name)))
#else
#define WPRS_EXPORT(name)
#define WPRS_IMPORT(mod, name)
#endif

#ifdef __cplusplus
extern "C" {
#endif

WPRS_IMPORT("wprs_v1", "host_call")
extern uint64_t wprs_raw_host_call(uint32_t ptr, uint32_t len);

WPRS_EXPORT("wprs_alloc")
uint32_t wprs_alloc(uint32_t len) {
    if (len == 0) {
        return 0;
    }
    void *p = malloc((size_t)len);
    return (uint32_t)(uintptr_t)p;
}

WPRS_EXPORT("wprs_free")
void wprs_free(uint32_t ptr, uint32_t len) {
    (void)len;
    if (ptr != 0) {
        free((void *)(uintptr_t)ptr);
    }
}

static inline uint64_t wprs_pack(uint32_t ptr, uint32_t len) {
    return (((uint64_t)ptr) << 32) | (uint64_t)len;
}

static inline uint32_t wprs_unpack_ptr(uint64_t packed) {
    return (uint32_t)(packed >> 32);
}

static inline uint32_t wprs_unpack_len(uint64_t packed) {
    return (uint32_t)(packed & 0xffffffffu);
}

/* Allocate a host-owned copy of `bytes[0..len]` and return packed `(ptr << 32) | len`. */
static inline uint64_t wprs_return_bytes(const char *bytes, uint32_t len) {
    if (len == 0) {
        return 0;
    }
    uint32_t ptr = wprs_alloc(len);
    if (ptr == 0) {
        return 0;
    }
    memcpy((void *)(uintptr_t)ptr, bytes, (size_t)len);
    return wprs_pack(ptr, len);
}

static inline uint64_t wprs_return_str(const char *s) {
    return wprs_return_bytes(s, (uint32_t)strlen(s));
}

#ifdef WPRS_MOCK_HOST_CALL
extern char *wprs_mock_host_call(const char *json_req);
#endif

/*
 * Call `wprs_v1::host_call` with a JSON request string (e.g. `{"op":"do_action",...}`).
 * Returns a newly allocated null-terminated JSON response string (caller must `free()`),
 * or NULL on failure.
 */
static inline char *wprs_host_call(const char *json_req) {
#ifdef WPRS_MOCK_HOST_CALL
    return wprs_mock_host_call(json_req);
#else
    uint32_t req_len = (uint32_t)strlen(json_req);
    uint64_t packed = wprs_raw_host_call((uint32_t)(uintptr_t)json_req, req_len);
    if (packed == 0) {
        return NULL;
    }
    uint32_t resp_ptr = wprs_unpack_ptr(packed);
    uint32_t resp_len = wprs_unpack_len(packed);
    char *out = (char *)malloc((size_t)resp_len + 1);
    if (out != NULL) {
        memcpy(out, (const void *)(uintptr_t)resp_ptr, (size_t)resp_len);
        out[resp_len] = '\0';
    }
    wprs_free(resp_ptr, resp_len);
    return out;
#endif
}

static inline size_t wprs_format_i64(char buf[24], int64_t val) {
    uint64_t mag;
    size_t len = 0;
    char tmp[24];
    size_t n = 0;
    if (val < 0) {
        buf[len++] = '-';
        /* Avoid signed overflow on INT64_MIN. */
        mag = (uint64_t)(-(val + 1)) + 1u;
    } else {
        mag = (uint64_t)val;
    }
    do {
        tmp[n++] = (char)('0' + (mag % 10u));
        mag /= 10u;
    } while (mag > 0u);
    while (n > 0u) {
        buf[len++] = tmp[--n];
    }
    return len;
}

static inline size_t wprs_json_escaped_len(const char *s) {
    size_t total = 2; /* opening and closing quotes */
    const unsigned char *p = (const unsigned char *)(s != NULL ? s : "");
    while (*p != '\0') {
        unsigned char c = *p++;
        if (c == '"' || c == '\\' || c == '\b' || c == '\f' ||
            c == '\n' || c == '\r' || c == '\t') {
            total += 2;
        } else if (c < 0x20u) {
            total += 6;
        } else {
            total += 1;
        }
    }
    return total;
}

static inline char *wprs_json_write_escaped(char *dst, const char *s) {
    static const char hex[] = "0123456789abcdef";
    const unsigned char *p = (const unsigned char *)(s != NULL ? s : "");
    *dst++ = '"';
    while (*p != '\0') {
        unsigned char c = *p++;
        switch (c) {
            case '"':  *dst++ = '\\'; *dst++ = '"';  break;
            case '\\': *dst++ = '\\'; *dst++ = '\\'; break;
            case '\b': *dst++ = '\\'; *dst++ = 'b';  break;
            case '\f': *dst++ = '\\'; *dst++ = 'f';  break;
            case '\n': *dst++ = '\\'; *dst++ = 'n';  break;
            case '\r': *dst++ = '\\'; *dst++ = 'r';  break;
            case '\t': *dst++ = '\\'; *dst++ = 't';  break;
            default:
                if (c < 0x20u) {
                    *dst++ = '\\';
                    *dst++ = 'u';
                    *dst++ = '0';
                    *dst++ = '0';
                    *dst++ = hex[(c >> 4) & 0x0fu];
                    *dst++ = hex[c & 0x0fu];
                } else {
                    *dst++ = (char)c;
                }
                break;
        }
    }
    *dst++ = '"';
    return dst;
}

/*
 * Build the UTF-8 JSON request payload for `get_post_meta_batch`.
 * Pass `key_count == 0` (and optionally `keys == NULL`) to fetch all meta keys.
 * Returns a newly allocated null-terminated string (caller must `free()`), or NULL on error.
 */
static inline char *wprs_build_post_meta_batch_request(
    const int64_t *post_ids,
    size_t post_id_count,
    const char *const *keys,
    size_t key_count
) {
    static const char prefix[] = "{\"op\":\"get_post_meta_batch\",\"post_ids\":[";
    static const char middle[] = "],\"keys\":[";
    static const char suffix[] = "]}";
    const size_t prefix_len = sizeof(prefix) - 1;
    const size_t middle_len = sizeof(middle) - 1;
    const size_t suffix_len = sizeof(suffix) - 1;

    if ((post_id_count > 0 && post_ids == NULL) || (key_count > 0 && keys == NULL)) {
        return NULL;
    }

    size_t total = prefix_len + middle_len + suffix_len;
    char num_buf[24];
    for (size_t i = 0; i < post_id_count; i++) {
        size_t add = wprs_format_i64(num_buf, post_ids[i]) + (i > 0 ? 1u : 0u);
        if (add > SIZE_MAX - total - 1u) {
            return NULL;
        }
        total += add;
    }
    for (size_t i = 0; i < key_count; i++) {
        size_t add = wprs_json_escaped_len(keys[i]) + (i > 0 ? 1u : 0u);
        if (add > SIZE_MAX - total - 1u) {
            return NULL;
        }
        total += add;
    }

    char *out = (char *)malloc(total + 1u);
    if (out == NULL) {
        return NULL;
    }
    char *cur = out;
    memcpy(cur, prefix, prefix_len);
    cur += prefix_len;

    for (size_t i = 0; i < post_id_count; i++) {
        if (i > 0) {
            *cur++ = ',';
        }
        size_t n = wprs_format_i64(num_buf, post_ids[i]);
        memcpy(cur, num_buf, n);
        cur += n;
    }

    memcpy(cur, middle, middle_len);
    cur += middle_len;

    for (size_t i = 0; i < key_count; i++) {
        if (i > 0) {
            *cur++ = ',';
        }
        cur = wprs_json_write_escaped(cur, keys[i]);
    }

    memcpy(cur, suffix, suffix_len);
    cur += suffix_len;
    *cur = '\0';
    return out;
}

/*
 * Fetch post metadata for multiple post IDs in a single `wprs_v1::host_call`.
 * Pass `key_count == 0` (and optionally `keys == NULL`) to fetch all meta keys.
 * Returns a newly allocated null-terminated JSON response string (`{"ok":true,"data":{...}}`),
 * or NULL on failure. Caller must `free()` the returned pointer.
 */
static inline char *wprs_get_post_meta_batch(
    const int64_t *post_ids,
    size_t post_id_count,
    const char *const *keys,
    size_t key_count
) {
    char *req = wprs_build_post_meta_batch_request(post_ids, post_id_count, keys, key_count);
    if (req == NULL) {
        return NULL;
    }
    char *resp = wprs_host_call(req);
    free(req);
    return resp;
}

#ifdef __cplusplus
}
#endif

#endif /* WPRS_GUEST_H */
