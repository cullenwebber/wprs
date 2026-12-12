package wprs

import (
	"encoding/json"
	"errors"
	"unsafe"
)

//go:wasmimport wprs_v1 host_call
func rawHostCall(ptr, length uint32) uint64

type hostResponse struct {
	OK    bool            `json:"ok"`
	Data  json.RawMessage `json:"data"`
	Error string          `json:"error"`
}

// Call invokes any `wprs_v1::host_call` operation with a JSON-serializable map.
func Call(payload map[string]any) (json.RawMessage, error) {
	reqBytes, err := json.Marshal(payload)
	if err != nil {
		return nil, err
	}
	if len(reqBytes) == 0 {
		return nil, errors.New("empty host_call payload")
	}
	reqPtr := uint32(uintptr(unsafe.Pointer(&reqBytes[0])))
	packed := rawHostCall(reqPtr, uint32(len(reqBytes)))
	// Keep reqBytes alive across the host_call boundary.
	_ = reqBytes
	if packed == 0 {
		return nil, errors.New("host_call returned null (fuel/limit exceeded or unavailable)")
	}
	respPtr := uint32(packed >> 32)
	respLen := uint32(packed & 0xffffffff)
	defer wprsFree(respPtr, respLen)

	respSlice, ok := pinned[respPtr]
	if !ok || uint32(len(respSlice)) < respLen {
		return nil, errors.New("invalid host_call response buffer")
	}
	respSlice = respSlice[:respLen]
	var resp hostResponse
	if err := json.Unmarshal(respSlice, &resp); err != nil {
		return nil, err
	}
	if !resp.OK {
		if resp.Error == "" {
			return nil, errors.New("host_call failed")
		}
		return nil, errors.New(resp.Error)
	}
	return resp.Data, nil
}

// Log emits a structured log line into WPRS host tracing.
func Log(level, message string) error {
	_, err := Call(map[string]any{"op": "log", "level": level, "message": message})
	return err
}

// SiteURL returns the WordPress site URL.
func SiteURL() (string, error) {
	raw, err := Call(map[string]any{"op": "site_url"})
	if err != nil {
		return "", err
	}
	var s string
	return s, json.Unmarshal(raw, &s)
}

// DoAction fires a WordPress action hook across core, native Rust, and other WASM plugins.
func DoAction(hook string, args ...any) error {
	if args == nil {
		args = []any{}
	}
	_, err := Call(map[string]any{
		"op":   "do_action",
		"hook": hook,
		"args": args,
	})
	return err
}

// ApplyFilters runs a WordPress filter hook across core, native Rust, and other WASM plugins.
func ApplyFilters(hook string, value any, args ...any) (any, error) {
	if args == nil {
		args = []any{}
	}
	raw, err := Call(map[string]any{
		"op":    "apply_filters",
		"hook":  hook,
		"value": value,
		"args":  args,
	})
	if err != nil {
		return nil, err
	}
	var out any
	return out, json.Unmarshal(raw, &out)
}

// GetOption reads a WordPress option (unprefixed keys require `permissions.options = true`).
func GetOption(name string) (string, bool, error) {
	raw, err := Call(map[string]any{"op": "get_option", "name": name})
	if err != nil {
		return "", false, err
	}
	if string(raw) == "null" || len(raw) == 0 {
		return "", false, nil
	}
	var s string
	if err := json.Unmarshal(raw, &s); err != nil {
		return "", false, err
	}
	return s, true, nil
}

// UpdateOption writes a WordPress option.
func UpdateOption(name, value string) error {
	_, err := Call(map[string]any{"op": "update_option", "name": name, "value": value})
	return err
}

// DeleteOption deletes a WordPress option.
func DeleteOption(name string) error {
	_, err := Call(map[string]any{"op": "delete_option", "name": name})
	return err
}

// DbQuery executes a parameterized SELECT query (`{prefix}` is expanded to the WP table prefix).
func DbQuery(sql string, params ...any) ([]map[string]any, error) {
	if params == nil {
		params = []any{}
	}
	raw, err := Call(map[string]any{"op": "db_query", "sql": sql, "params": params})
	if err != nil {
		return nil, err
	}
	var rows []map[string]any
	return rows, json.Unmarshal(raw, &rows)
}

// DbExecute executes a parameterized DDL/DML statement.
func DbExecute(sql string, params ...any) (map[string]any, error) {
	if params == nil {
		params = []any{}
	}
	raw, err := Call(map[string]any{"op": "db_execute", "sql": sql, "params": params})
	if err != nil {
		return nil, err
	}
	var res map[string]any
	return res, json.Unmarshal(raw, &res)
}

// GetPost reads a WordPress post by ID.
func GetPost(id int64) (map[string]any, error) {
	raw, err := Call(map[string]any{"op": "get_post", "id": id})
	if err != nil {
		return nil, err
	}
	if string(raw) == "null" {
		return nil, nil
	}
	var post map[string]any
	return post, json.Unmarshal(raw, &post)
}

// GetPostMetaBatch fetches post metadata for multiple post IDs in a single host call.
// Pass zero keys to fetch all metadata keys for the requested posts.
func GetPostMetaBatch(postIDs []int64, keys ...string) (map[string]map[string]string, error) {
	if postIDs == nil {
		postIDs = []int64{}
	}
	if keys == nil {
		keys = []string{}
	}
	raw, err := Call(map[string]any{
		"op":       "get_post_meta_batch",
		"post_ids": postIDs,
		"keys":     keys,
	})
	if err != nil {
		return nil, err
	}
	if len(raw) == 0 || string(raw) == "null" {
		return map[string]map[string]string{}, nil
	}
	var out map[string]map[string]string
	if err := json.Unmarshal(raw, &out); err != nil {
		return nil, err
	}
	if out == nil {
		out = map[string]map[string]string{}
	}
	return out, nil
}

// RenderView renders a MiniJinja template from this extension's `views/` folder.
func RenderView(template string, context map[string]any) (string, error) {
	if context == nil {
		context = map[string]any{}
	}
	raw, err := Call(map[string]any{"op": "render_view", "template": template, "context": context})
	if err != nil {
		return "", err
	}
	var html string
	return html, json.Unmarshal(raw, &html)
}

// SseEmit emits an SSE event chunk during a streaming REST route.
func SseEmit(event, data string) error {
	payload := map[string]any{"op": "sse_emit", "data": data}
	if event != "" {
		payload["event"] = event
	}
	_, err := Call(payload)
	return err
}

// ScfGetField reads an SCF / ACF field for a post.
func ScfGetField(postID int64, name string) (any, error) {
	raw, err := Call(map[string]any{"op": "scf_get_field", "post_id": postID, "name": name})
	if err != nil {
		return nil, err
	}
	var val any
	return val, json.Unmarshal(raw, &val)
}

// CommerceGetProduct reads a Commerce product by ID.
func CommerceGetProduct(id int64) (map[string]any, error) {
	raw, err := Call(map[string]any{"op": "commerce_get_product", "id": id})
	if err != nil {
		return nil, err
	}
	var prod map[string]any
	return prod, json.Unmarshal(raw, &prod)
}

// HTTPRequest performs an outbound HTTPS request (host must be in `permissions.http_hosts`).
func HTTPRequest(method, url string, headers map[string]string, body string) (map[string]any, error) {
	payload := map[string]any{
		"op":      "http_request",
		"method":  method,
		"url":     url,
		"headers": headers,
	}
	if body != "" {
		payload["body"] = body
	}
	raw, err := Call(payload)
	if err != nil {
		return nil, err
	}
	var res map[string]any
	return res, json.Unmarshal(raw, &res)
}
