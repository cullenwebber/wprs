import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { WASI } from "node:wasi";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const goDir = path.resolve(__dirname, "../go");
const fixture = JSON.parse(
  fs.readFileSync(path.join(__dirname, "post_meta_batch_cases.json"), "utf8"),
);

const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "wprs-go-batch-"));
const wasmPath = path.join(tmpDir, "go.test.wasm");

try {
  execFileSync("go", ["test", "-c", "-o", wasmPath, "."], {
    cwd: goDir,
    env: { ...process.env, GOOS: "wasip1", GOARCH: "wasm" },
    stdio: "pipe",
  });

  const wasmBytes = fs.readFileSync(wasmPath);
  const wasi = new WASI({
    version: "preview1",
    args: ["go.test.wasm", "-test.v", "-test.run", "TestGetPostMetaBatchConformance"],
    env: {},
  });

  const expectedRequests = [
    {
      rawCheck: null,
      expected: {
        op: "get_post_meta_batch",
        post_ids: [10, 20, 30],
        keys: ["_price", "_sku"],
      },
      response: { ok: true, data: fixture.cases[0].host_data },
    },
    {
      rawCheck: null,
      expected: {
        op: "get_post_meta_batch",
        post_ids: [10, 20],
        keys: [],
      },
      response: { ok: true, data: fixture.cases[1].host_data },
    },
    {
      rawCheck: null,
      expected: {
        op: "get_post_meta_batch",
        post_ids: [],
        keys: ["_price"],
      },
      response: { ok: true, data: {} },
    },
    {
      rawCheck: null,
      expected: {
        op: "get_post_meta_batch",
        post_ids: [],
        keys: [],
      },
      response: { ok: true, data: {} },
    },
    {
      rawCheck: null,
      expected: {
        op: "get_post_meta_batch",
        post_ids: [42],
        keys: fixture.cases[4].keys,
      },
      response: { ok: true, data: fixture.cases[4].host_data },
    },
    {
      // Check raw text because JS Number loses precision on int64 min/max.
      rawCheck: (raw) => {
        assert.ok(
          raw.includes("-9223372036854775808,0,9223372036854775807"),
          `expected exact int64 bounds in wire JSON: ${raw}`,
        );
      },
      expected: null,
      response: { ok: true, data: { "9223372036854775807": { _edge: "max-i64" } } },
    },
    {
      rawCheck: null,
      expected: {
        op: "get_post_meta_batch",
        post_ids: [99],
        keys: ["_missing"],
      },
      response: { ok: true, data: null },
    },
    {
      rawCheck: null,
      expected: {
        op: "get_post_meta_batch",
        post_ids: [1, 2],
        keys: ["_price"],
      },
      response: { ok: false, error: fixture.error_case.error },
    },
  ];

  let callIndex = 0;
  let instance;

  const imports = {
    ...wasi.getImportObject(),
    wprs_v1: {
      host_call(ptr, len) {
        const mem = new Uint8Array(instance.exports.memory.buffer);
        const reqStr = new TextDecoder().decode(mem.subarray(ptr, ptr + len));
        const spec = expectedRequests[callIndex];
        assert.ok(spec, `unexpected extra host_call #${callIndex}: ${reqStr}`);
        callIndex += 1;

        if (spec.rawCheck) {
          spec.rawCheck(reqStr);
        } else {
          assert.deepEqual(JSON.parse(reqStr), spec.expected);
        }

        const respBytes = new TextEncoder().encode(JSON.stringify(spec.response));
        const outPtr = instance.exports.wprs_alloc(respBytes.length) >>> 0;
        assert.ok(outPtr !== 0, "wprs_alloc returned 0");
        new Uint8Array(instance.exports.memory.buffer).set(respBytes, outPtr);
        return (BigInt(outPtr) << 32n) | BigInt(respBytes.length);
      },
    },
  };

  const { instance: inst } = await WebAssembly.instantiate(wasmBytes, imports);
  instance = inst;
  wasi.start(instance);

  assert.equal(callIndex, expectedRequests.length, "not all expected host calls ran");
  console.log(`go (wasip1/wasm) conformance: PASS (${callIndex} checks)`);
} finally {
  fs.rmSync(tmpDir, { recursive: true, force: true });
}
