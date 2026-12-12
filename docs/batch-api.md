# Batched Post Metadata API (`get_post_meta_batch`)

Reading post metadata inside a loop makes one guest-to-host call per lookup and can cause additional SQL queries on cache misses.

WPRS provides a single host operation — `get_post_meta_batch` — across all 12 plugin and theme SDKs. A nonempty batch makes one SQL query over the site's post metadata and returns a nested map keyed by post ID and meta key. Native Rust extensions can call `PluginHost::host_get_post_meta_batch` on the same host without crossing WASM.

---

## Host Wire Contract

All SDKs invoke the existing `wprs_v1::host_call` / `wprs:extension/host@1.0.0::host-call` (or `/wprs/host_call` for WASI script interpreters) operation with:

### Request

```json
{
  "op": "get_post_meta_batch",
  "post_ids": [10, 20, 30],
  "keys": ["_price", "_sku"]
}
```

| Field | Type | Description |
|---|---|---|
| `op` | `string` | Always `"get_post_meta_batch"`. |
| `post_ids` | `int64[]` | Post IDs to load metadata for. Must be a JSON array (`[]`, never `null`). |
| `keys` | `string[]` | Optional meta-key filter. Pass an empty array `[]` (or omit in high-level SDKs) to fetch **all** meta keys for the given posts. Must be a JSON array when present (`[]`, never `null`). |

### Response Envelope

```json
{
  "ok": true,
  "data": {
    "10": { "_price": "19.99", "_sku": "W-10" },
    "20": { "_price": "29.99" }
  }
}
```

On host error:

```json
{
  "ok": false,
  "error": "database busy"
}
```

### Runtime Semantics

- **Empty `post_ids`:** Returns `{}` immediately without issuing a database query.
- **Empty `keys`:** Returns all `meta_key` / `meta_value` pairs for each matching post ID.
- **Missing posts / keys:** Posts with no matching rows are omitted from the outer object; missing keys are omitted from the inner object.
- **Duplicate meta keys:** Rows are read in `meta_id ASC` order; if multiple rows share the same `(post_id, meta_key)`, the highest `meta_id` wins.
- **Permissions:** No extra `[permissions]` flag is required in `plugin.toml` / `theme.toml` (same access level as `get_post_meta`).

---

## Language SDK Matrix

High-level SDKs unwrap the `HostResponse` envelope, return an empty map/object if `data` is `null`, and raise/return an error when `ok` is `false`. Low-level linear-memory SDKs (C/C++, Zig, AssemblyScript) match their existing `hostCall` / `wprs_host_call` convention by providing a spec-compliant RFC 8259 request builder plus a `getPostMetaBatch` wrapper that returns the `HostResponse` JSON envelope.

| Language | SDK File | API | All-Keys Call | Return Shape |
|---|---|---|---|---|
| **JavaScript** | `sdk/js/wprs.js` (`wprs.d.ts`) | `host.getPostMetaBatch(postIds, keys = [])` | `host.getPostMetaBatch([10, 20])` | `Record<string, Record<string, string>>` |
| **TypeScript** | `sdk/ts/wprs.ts` | `host.getPostMetaBatch(postIds, keys = [])` | `host.getPostMetaBatch([10, 20])` | `PostMetaBatch` (`Record<string, Record<string, string>>`) |
| **Python** | `sdk/python/wprs.py` | `get_post_meta_batch(post_ids, keys=None)` | `get_post_meta_batch([10, 20])` | `dict[str, dict[str, str]]` |
| **Go** | `sdk/go/host.go` | `wprs.GetPostMetaBatch(postIDs, keys...)` | `wprs.GetPostMetaBatch([]int64{10, 20})` | `(map[string]map[string]string, error)` |
| **C# / .NET** | `sdk/csharp/Wprs.cs` | `WprsHost.GetPostMetaBatch(postIds, keys = null)` | `WprsHost.GetPostMetaBatch(new long[] { 10, 20 })` | `Dictionary<string, Dictionary<string, string>>` |
| **Lua 5.4** | `sdk/lua/wprs.lua` | `wprs.host.get_post_meta_batch(post_ids, keys)` | `wprs.host.get_post_meta_batch({ 10, 20 })` | Lua table `{ ["10"] = { ["_price"] = "19.99" } }` |
| **Ruby 3.2** | `sdk/ruby/wprs.rb` | `Wprs::Host.get_post_meta_batch(post_ids, keys = [])` | `Wprs::Host.get_post_meta_batch([10, 20])` | `Hash<String, Hash<String, String>>` |
| **C / C++** | `sdk/c/wprs_guest.h` | `wprs_get_post_meta_batch(ids, n_ids, keys, n_keys)` | `wprs_get_post_meta_batch(ids, 2, NULL, 0)` | `char *` JSON envelope (caller `free()`s) |
| **Zig** | `sdk/zig/wprs.zig` | `wprs.getPostMetaBatch(post_ids, keys)` | `try wprs.getPostMetaBatch(&.{ 10, 20 }, &.{})` | `![]u8` JSON envelope (caller frees) |
| **AssemblyScript** | `sdk/assemblyscript/wprs.ts` | `getPostMetaBatch(postIds, keys = [])` | `getPostMetaBatch([10, 20])` | `string` JSON envelope |
| **Rust** | `crates/wprs-guest/src/host.rs` | `host::posts::get_meta_batch(post_ids, keys)` | `host::posts::get_meta_batch(&[10, 20], &[])` | `Result<Value, String>` |
| **PHP 8.2** | `sdk/php/wprs.php` | `WprsHost::getPostMetaBatch($postIds, $keys = [])` | `WprsHost::getPostMetaBatch([10, 20])` | `array<string, array<string, string>>` |

---

## Usage Examples

### JavaScript / TypeScript

```ts
import { host } from "./wprs";

const meta = host.getPostMetaBatch([10, 20, 30], ["_price", "_sku"]);
const price10 = meta["10"]?.["_price"]; // "19.99"

// Omit keys (or pass []) to fetch all meta keys for those posts:
const allMeta = host.getPostMetaBatch([10, 20]);
```

### Python

```python
import wprs

meta = wprs.get_post_meta_batch([10, 20, 30], ["_price", "_sku"])
price_10 = meta.get("10", {}).get("_price")

# Fetch all meta keys:
all_meta = wprs.get_post_meta_batch([10, 20])
```

### Go

```go
meta, err := wprs.GetPostMetaBatch([]int64{10, 20, 30}, "_price", "_sku")
if err != nil {
    return nil, err
}
price10 := meta["10"]["_price"]

// Fetch all meta keys:
allMeta, err := wprs.GetPostMetaBatch([]int64{10, 20})
```

### C# / .NET

```csharp
var meta = WprsHost.GetPostMetaBatch(new long[] { 10, 20, 30 }, new[] { "_price", "_sku" });
var price10 = meta.TryGetValue("10", out var m) && m.TryGetValue("_price", out var p) ? p : null;

// Fetch all meta keys:
var allMeta = WprsHost.GetPostMetaBatch(new long[] { 10, 20 });
```

### Lua

```lua
local wprs = require("wprs")

local meta = wprs.host.get_post_meta_batch({ 10, 20, 30 }, { "_price", "_sku" })
local price_10 = meta["10"] and meta["10"]["_price"]

-- Fetch all meta keys:
local all_meta = wprs.host.get_post_meta_batch({ 10, 20 })
```

### Ruby

```ruby
meta = Wprs::Host.get_post_meta_batch([10, 20, 30], ['_price', '_sku'])
price_10 = meta.dig('10', '_price')

# Fetch all meta keys:
all_meta = Wprs::Host.get_post_meta_batch([10, 20])
```

### C / C++

```c
#include "wprs_guest.h"

const int64_t ids[] = {10, 20, 30};
const char *keys[] = {"_price", "_sku"};
char *resp_json = wprs_get_post_meta_batch(ids, 3, keys, 2);
/* resp_json holds {"ok":true,"data":{"10":{"_price":"19.99","_sku":"W-10"},...}} */
free(resp_json);

/* Fetch all meta keys: */
char *all_json = wprs_get_post_meta_batch(ids, 3, NULL, 0);
free(all_json);
```

`wprs_build_post_meta_batch_request(ids, n_ids, keys, n_keys)` is also exposed if you only need the RFC 8259 JSON request payload.

### Zig

```zig
const wprs = @import("wprs.zig");

const resp = try wprs.getPostMetaBatch(&.{ 10, 20, 30 }, &.{ "_price", "_sku" });
defer std.heap.wasm_allocator.free(resp);

// Fetch all meta keys:
const all_resp = try wprs.getPostMetaBatch(&.{ 10, 20 }, &.{});
defer std.heap.wasm_allocator.free(all_resp);
```

`wprs.buildGetPostMetaBatchRequest(alloc, post_ids, keys)` is also exported for custom allocators and unit testing.

### AssemblyScript

```ts
import { getPostMetaBatch } from "./wprs";

const respJson = getPostMetaBatch([10, 20, 30], ["_price", "_sku"]);

// Fetch all meta keys:
const allRespJson = getPostMetaBatch([10, 20]);
```

`buildGetPostMetaBatchRequest(postIds, keys)` is also exported for direct request construction.

---

## Conformance Tests

Cross-SDK wire-format and behavior conformance tests live under `sdk/conformance/` and share a canonical test fixture (`sdk/conformance/post_meta_batch_cases.json`) covering:

- Multi-post filtered key batches (including posts omitted from the host response)
- All-keys queries (empty or omitted `keys` — verifying JSON `[]`, never `null` or `{}`)
- Empty `post_ids` (verifying JSON `[]`, never `null` or `{}`)
- Full RFC 8259 JSON string escaping (quotes, backslashes, control characters, UTF-8 / emoji)
- 64-bit integer post ID boundaries (including `INT64_MIN` / `INT64_MAX` in typed 64-bit SDKs)
- `null` host `data` normalization to an empty map in high-level SDKs
- Host error propagation (`ok: false`)

Run all available SDK conformance suites locally:

```bash
python3 sdk/conformance/run.py
```

The runner automatically executes every suite whose toolchain is present on `PATH` (including compiling the Go SDK to `wasip1/wasm` and executing it inside Node's WASI runtime against a mocked `wprs_v1.host_call` host import, and compiling the C SDK as both C11 and C++17 with `-Wall -Wextra -Werror`).
