import assert from "node:assert/strict";
import fs from "node:fs";
import module from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const fixture = JSON.parse(
  fs.readFileSync(path.join(__dirname, "post_meta_batch_cases.json"), "utf8"),
);

let calls = [];
let nextResponse = { ok: true, data: {} };

globalThis.__wprsMockHostCall = (rawReq) => {
  const parsed = JSON.parse(rawReq);
  calls.push(parsed);
  return JSON.stringify(nextResponse);
};

module.registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier === "wprs:extension/host@1.0.0") {
      return { url: "wprs-mock://host", shortCircuit: true };
    }
    return nextResolve(specifier, context);
  },
  load(url, context, nextLoad) {
    if (url === "wprs-mock://host") {
      return {
        format: "module",
        shortCircuit: true,
        source: "export function hostCall(req) { return globalThis.__wprsMockHostCall(req); }",
      };
    }
    return nextLoad(url, context);
  },
});

const { host } = await import(path.join(__dirname, "../js/wprs.js"));

for (const tc of fixture.cases) {
  calls = [];
  nextResponse = { ok: true, data: tc.host_data };
  const result = host.getPostMetaBatch(tc.post_ids, tc.keys);
  assert.equal(calls.length, 1, `${tc.name}: expected 1 host call`);
  assert.deepEqual(
    calls[0],
    { op: "get_post_meta_batch", post_ids: tc.post_ids, keys: tc.keys },
    `${tc.name}: wire payload mismatch`,
  );
  assert.deepEqual(result, tc.host_data, `${tc.name}: decoded result mismatch`);
}

// Default (omitted) keys argument sends empty array.
calls = [];
nextResponse = { ok: true, data: { "10": { _a: "1" } } };
assert.deepEqual(host.getPostMetaBatch([10]), { "10": { _a: "1" } });
assert.deepEqual(calls, [{ op: "get_post_meta_batch", post_ids: [10], keys: [] }]);

// Iterable (Set) and null keys normalize to JSON arrays.
calls = [];
nextResponse = { ok: true, data: {} };
assert.deepEqual(host.getPostMetaBatch(new Set([5, 6]), null), {});
assert.deepEqual(calls, [{ op: "get_post_meta_batch", post_ids: [5, 6], keys: [] }]);

// Null host data normalizes to {}.
calls = [];
nextResponse = { ok: true, data: null };
assert.deepEqual(
  host.getPostMetaBatch(fixture.null_data_case.post_ids, fixture.null_data_case.keys),
  {},
);

// Host error propagates as Error.
calls = [];
nextResponse = { ok: false, error: fixture.error_case.error };
assert.throws(
  () => host.getPostMetaBatch(fixture.error_case.post_ids, fixture.error_case.keys),
  (err) => err instanceof Error && err.message.includes(fixture.error_case.error),
);

console.log(`js conformance: PASS (${fixture.cases.length + 4} checks)`);
