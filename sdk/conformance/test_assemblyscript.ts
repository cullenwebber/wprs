// AssemblyScript conformance entry point for wprs/sdk/assemblyscript/wprs.ts.
// Build: npx -p assemblyscript asc test_assemblyscript.ts -O --outFile test_as.wasm
import {
  buildGetPostMetaBatchRequest,
  getPostMetaBatch,
  returnJson,
  wprs_alloc,
  wprs_free,
} from "../assemblyscript/wprs";

export { wprs_alloc, wprs_free };

export function test_multi_post_filtered(): u64 {
  const resp = getPostMetaBatch([10, 20, 30], ["_price", "_sku"]);
  return returnJson(resp);
}

export function test_all_keys(): u64 {
  const resp = getPostMetaBatch([10, 20]);
  return returnJson(resp);
}

export function test_empty(): u64 {
  const resp = getPostMetaBatch([], []);
  return returnJson(resp);
}

export function test_special_keys_req(): u64 {
  const req = buildGetPostMetaBatchRequest(
    [42],
    [
      'quote"key',
      "back\\slash",
      "line\nbreak\ttab\rcr",
      "ctrl\x01\x1fchar",
      "unicode_café_🚀",
    ],
  );
  return returnJson(req);
}

export function test_int64_bounds_req(): u64 {
  const req = buildGetPostMetaBatchRequest(
    [i64.MIN_VALUE, -1, 0, 1, i64.MAX_VALUE],
    ["_edge"],
  );
  return returnJson(req);
}
