/*
 * wprs_guest.h — Header-only C/C++ SDK for drop-in WPRS WASM plugins and themes.
 *
 * Build with clang + wasi-sdk:
 *   clang --target=wasm32-wasi -O2 -mexec-model=reactor -o plugin.wasm plugin.c
 */
#ifndef WPRS_GUEST_H
#define WPRS_GUEST_H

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

/*
 * Call `wprs_v1::host_call` with a JSON request string (e.g. `{"op":"do_action",...}`).
 * Returns a newly allocated null-terminated JSON response string (caller must `free()`),
 * or NULL on failure.
 */
static inline char *wprs_host_call(const char *json_req) {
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
}

#ifdef __cplusplus
}
#endif

#endif /* WPRS_GUEST_H */
