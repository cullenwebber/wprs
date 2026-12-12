import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const fixture = JSON.parse(
  fs.readFileSync(path.join(__dirname, "post_meta_batch_cases.json"), "utf8"),
);
const asSrc = fs.readFileSync(
  path.join(__dirname, "../assemblyscript/wprs.ts"),
  "utf8",
);

// Extract the pure batch request builder and hostCall wrapper from the actual
// AssemblyScript SDK file and strip AssemblyScript type annotations to verify
// exact runtime serialization behavior in Node when `asc` is not installed.
const startIdx = asSrc.indexOf("const HEX_DIGITS");
assert.ok(startIdx !== -1, "could not find HEX_DIGITS in sdk/assemblyscript/wprs.ts");
let slice = asSrc.slice(startIdx);
slice = slice
  .replace(/export function /g, "function ")
  .replace(/const HEX_DIGITS: string =/g, "const HEX_DIGITS =")
  .replace(/\(value: string\): string/g, "(value)")
  .replace(/let i: i32 = 0/g, "let i = 0")
  .replace(/const code: i32 =/g, "const code =")
  .replace(/postIds: Array<i64>,/g, "postIds,")
  .replace(/keys: Array<string> = \[\],/g, "keys = [],")
  .replace(/\): string \{/g, ") {");

let calls = [];
let nextResp = '{"ok":true,"data":{}}';

const ctx = {
  hostCall(payload) {
    calls.push(payload);
    return nextResp;
  },
};
vm.createContext(ctx);
vm.runInContext(slice, ctx);

for (const tc of fixture.cases) {
  calls = [];
  nextResp = JSON.stringify({ ok: true, data: tc.host_data });
  const resp = ctx.getPostMetaBatch(tc.post_ids, tc.keys);
  assert.equal(calls.length, 1, `${tc.name}: expected 1 hostCall`);
  assert.deepEqual(
    JSON.parse(calls[0]),
    { op: "get_post_meta_batch", post_ids: tc.post_ids, keys: tc.keys },
    `${tc.name}: wire payload mismatch`,
  );
  assert.equal(resp, nextResp, `${tc.name}: response envelope mismatch`);
}

// Default empty keys argument
calls = [];
nextResp = '{"ok":true,"data":{"10":{"_a":"1"}}}';
assert.equal(ctx.getPostMetaBatch([10]), nextResp);
assert.equal(calls[0], '{"op":"get_post_meta_batch","post_ids":[10],"keys":[]}');

// Full 64-bit signed integer bounds (BigInt mirrors AssemblyScript i64.toString())
const boundsReq = ctx.buildGetPostMetaBatchRequest(
  [-9223372036854775808n, -1n, 0n, 1n, 9223372036854775807n],
  ["_edge"],
);
assert.equal(
  boundsReq,
  '{"op":"get_post_meta_batch","post_ids":[-9223372036854775808,-1,0,1,9223372036854775807],"keys":["_edge"]}',
);

console.log(`assemblyscript (logic) conformance: PASS (${fixture.cases.length + 2} checks)`);
