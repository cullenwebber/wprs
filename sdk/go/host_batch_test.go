//go:build wasip1 && wasm

package wprs

import (
	"math"
	"reflect"
	"strings"
	"testing"
)

func TestGetPostMetaBatchConformance(t *testing.T) {
	// 1. Multi-post filtered keys
	got, err := GetPostMetaBatch([]int64{10, 20, 30}, "_price", "_sku")
	if err != nil {
		t.Fatalf("multi_post_filtered_keys failed: %v", err)
	}
	want := map[string]map[string]string{
		"10": {"_price": "19.99", "_sku": "W-10"},
		"20": {"_price": "29.99"},
	}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("multi_post_filtered_keys got %#v, want %#v", got, want)
	}

	// 2. All keys (variadic keys omitted -> sends [] never null)
	got, err = GetPostMetaBatch([]int64{10, 20})
	if err != nil {
		t.Fatalf("all_keys_empty_list failed: %v", err)
	}
	wantAll := map[string]map[string]string{
		"10": {"_price": "19.99", "_stock": "5"},
		"20": {"_featured": "yes"},
	}
	if !reflect.DeepEqual(got, wantAll) {
		t.Fatalf("all_keys_empty_list got %#v, want %#v", got, wantAll)
	}

	// 3. Nil postIDs slice -> sends [] never null
	got, err = GetPostMetaBatch(nil, "_price")
	if err != nil {
		t.Fatalf("empty_post_ids_with_keys failed: %v", err)
	}
	if got == nil || len(got) != 0 {
		t.Fatalf("empty_post_ids_with_keys got %#v, want empty non-nil map", got)
	}

	// 4. Empty postIDs and empty keys
	got, err = GetPostMetaBatch([]int64{})
	if err != nil {
		t.Fatalf("empty_post_ids_and_keys failed: %v", err)
	}
	if got == nil || len(got) != 0 {
		t.Fatalf("empty_post_ids_and_keys got %#v, want empty non-nil map", got)
	}

	// 5. Special characters in keys (JSON escaping round-trip)
	specialKeys := []string{
		`quote"key`,
		`back\slash`,
		"line\nbreak\ttab\rcr",
		"ctrl\x01\x1fchar",
		"unicode_café_🚀",
	}
	got, err = GetPostMetaBatch([]int64{42}, specialKeys...)
	if err != nil {
		t.Fatalf("special_char_keys failed: %v", err)
	}
	wantSpecial := map[string]map[string]string{
		"42": {
			`quote"key`:           `val"1`,
			`back\slash`:          `a\b`,
			"line\nbreak\ttab\rcr": "ok",
			"ctrl\x01\x1fchar":    "escaped",
			"unicode_café_🚀":      "utf8",
		},
	}
	if !reflect.DeepEqual(got, wantSpecial) {
		t.Fatalf("special_char_keys got %#v, want %#v", got, wantSpecial)
	}

	// 6. Full int64 boundary values (MinInt64, 0, MaxInt64)
	got, err = GetPostMetaBatch([]int64{math.MinInt64, 0, math.MaxInt64}, "_edge")
	if err != nil {
		t.Fatalf("int64_bounds failed: %v", err)
	}
	if got["9223372036854775807"]["_edge"] != "max-i64" {
		t.Fatalf("int64_bounds got %#v", got)
	}

	// 7. Null data response normalizes to non-nil empty map
	got, err = GetPostMetaBatch([]int64{99}, "_missing")
	if err != nil {
		t.Fatalf("null_data_case failed: %v", err)
	}
	if got == nil || len(got) != 0 {
		t.Fatalf("null_data_case got %#v, want empty non-nil map", got)
	}

	// 8. Host error propagates
	_, err = GetPostMetaBatch([]int64{1, 2}, "_price")
	if err == nil || !strings.Contains(err.Error(), "database busy") {
		t.Fatalf("error_case got err=%v, want error containing 'database busy'", err)
	}
}
