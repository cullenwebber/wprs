#define WPRS_MOCK_HOST_CALL
#include "../c/wprs_guest.h"

#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static char *g_last_req = NULL;
static const char *g_next_resp = "{\"ok\":true,\"data\":{}}";
static int g_call_count = 0;

char *wprs_mock_host_call(const char *json_req) {
    g_call_count++;
    free(g_last_req);
    size_t n = strlen(json_req);
    g_last_req = (char *)malloc(n + 1);
    memcpy(g_last_req, json_req, n + 1);
    if (g_next_resp == NULL) {
        return NULL;
    }
    size_t rn = strlen(g_next_resp);
    char *copy = (char *)malloc(rn + 1);
    memcpy(copy, g_next_resp, rn + 1);
    return copy;
}

static void assert_str_eq(const char *actual, const char *expected, const char *label) {
    if (actual == NULL || strcmp(actual, expected) != 0) {
        fprintf(stderr, "FAIL [%s]\n  actual:   %s\n  expected: %s\n",
                label, actual ? actual : "(null)", expected);
        exit(1);
    }
}

int main(void) {
    /* 1. Multi-post filtered keys */
    {
        const int64_t ids[] = {10, 20, 30};
        const char *keys[] = {"_price", "_sku"};
        g_call_count = 0;
        g_next_resp = "{\"ok\":true,\"data\":{\"10\":{\"_price\":\"19.99\",\"_sku\":\"W-10\"},\"20\":{\"_price\":\"29.99\"}}}";
        char *resp = wprs_get_post_meta_batch(ids, 3, keys, 2);
        if (g_call_count != 1) {
            fprintf(stderr, "FAIL [multi_post_filtered_keys]: call count %d != 1\n", g_call_count);
            return 1;
        }
        assert_str_eq(
            g_last_req,
            "{\"op\":\"get_post_meta_batch\",\"post_ids\":[10,20,30],\"keys\":[\"_price\",\"_sku\"]}",
            "multi_post_filtered_keys req"
        );
        assert_str_eq(resp, g_next_resp, "multi_post_filtered_keys resp");
        free(resp);
    }

    /* 2. All keys (key_count == 0, keys == NULL) */
    {
        const int64_t ids[] = {10, 20};
        g_call_count = 0;
        g_next_resp = "{\"ok\":true,\"data\":{\"10\":{\"_price\":\"19.99\"}}}";
        char *resp = wprs_get_post_meta_batch(ids, 2, NULL, 0);
        assert_str_eq(
            g_last_req,
            "{\"op\":\"get_post_meta_batch\",\"post_ids\":[10,20],\"keys\":[]}",
            "all_keys_empty_list req"
        );
        assert_str_eq(resp, g_next_resp, "all_keys_empty_list resp");
        free(resp);
    }

    /* 3. Empty post_ids (NULL, 0) with keys */
    {
        const char *keys[] = {"_price"};
        g_call_count = 0;
        g_next_resp = "{\"ok\":true,\"data\":{}}";
        char *resp = wprs_get_post_meta_batch(NULL, 0, keys, 1);
        assert_str_eq(
            g_last_req,
            "{\"op\":\"get_post_meta_batch\",\"post_ids\":[],\"keys\":[\"_price\"]}",
            "empty_post_ids_with_keys req"
        );
        assert_str_eq(resp, g_next_resp, "empty_post_ids_with_keys resp");
        free(resp);
    }

    /* 4. Empty post_ids and empty keys */
    {
        g_call_count = 0;
        g_next_resp = "{\"ok\":true,\"data\":{}}";
        char *resp = wprs_get_post_meta_batch(NULL, 0, NULL, 0);
        assert_str_eq(
            g_last_req,
            "{\"op\":\"get_post_meta_batch\",\"post_ids\":[],\"keys\":[]}",
            "empty_both req"
        );
        free(resp);
    }

    /* 5. Special characters & RFC 8259 control escaping + UTF-8 passthrough */
    {
        const int64_t ids[] = {42};
        const char *keys[] = {
            "quote\"key",
            "back\\slash",
            "line\nbreak\ttab\rcr",
            ("ctrl\x01\x1f" "char"),
            "unicode_caf\xc3\xa9_\xf0\x9f\x9a\x80"
        };
        char *req = wprs_build_post_meta_batch_request(ids, 1, keys, 5);
        assert_str_eq(
            req,
            "{\"op\":\"get_post_meta_batch\",\"post_ids\":[42],\"keys\":["
            "\"quote\\\"key\","
            "\"back\\\\slash\","
            "\"line\\nbreak\\ttab\\rcr\","
            "\"ctrl\\u0001\\u001fchar\","
            "\"unicode_caf\xc3\xa9_\xf0\x9f\x9a\x80\""
            "]}",
            "special_char_keys req"
        );
        free(req);
    }

    /* 6. Full int64_t bounds including INT64_MIN and INT64_MAX */
    {
        const int64_t ids[] = {INT64_MIN, -1, 0, 1, INT64_MAX};
        const char *keys[] = {"_edge"};
        char *req = wprs_build_post_meta_batch_request(ids, 5, keys, 1);
        assert_str_eq(
            req,
            "{\"op\":\"get_post_meta_batch\",\"post_ids\":[-9223372036854775808,-1,0,1,9223372036854775807],\"keys\":[\"_edge\"]}",
            "int64_bounds req"
        );
        free(req);
    }

    /* 7. Invalid NULL pointer with non-zero count returns NULL */
    {
        if (wprs_build_post_meta_batch_request(NULL, 1, NULL, 0) != NULL) {
            fprintf(stderr, "FAIL [null_ids_nonzero]: expected NULL\n");
            return 1;
        }
        if (wprs_build_post_meta_batch_request(NULL, 0, NULL, 1) != NULL) {
            fprintf(stderr, "FAIL [null_keys_nonzero]: expected NULL\n");
            return 1;
        }
    }

    /* 8. Error envelope passthrough and transport NULL failure */
    {
        const int64_t ids[] = {1, 2};
        const char *keys[] = {"_price"};
        g_next_resp = "{\"ok\":false,\"error\":\"database busy\"}";
        char *resp = wprs_get_post_meta_batch(ids, 2, keys, 1);
        assert_str_eq(resp, g_next_resp, "error_envelope resp");
        free(resp);

        g_next_resp = NULL;
        resp = wprs_get_post_meta_batch(ids, 2, keys, 1);
        if (resp != NULL) {
            fprintf(stderr, "FAIL [transport_null]: expected NULL\n");
            free(resp);
            return 1;
        }
    }

    free(g_last_req);
#ifdef __cplusplus
    printf("c++ conformance: PASS (8 checks)\n");
#else
    printf("c conformance: PASS (8 checks)\n");
#endif
    return 0;
}
