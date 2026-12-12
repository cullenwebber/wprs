#!/usr/bin/env python3
"""Cross-SDK conformance runner for WPRS batched post metadata (`get_post_meta_batch`).

Runs every language SDK conformance test whose toolchain is installed locally
(JS, TS, Python, Go wasip1/wasm, Lua, Ruby, C, C++, C#, Zig, AssemblyScript).
"""

from __future__ import annotations

import pathlib
import shutil
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent
SDK_DIR = ROOT.parent


def run_cmd(cmd: list[str], cwd: pathlib.Path | None = None) -> tuple[bool, str]:
    proc = subprocess.run(
        cmd,
        cwd=str(cwd or ROOT),
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    return proc.returncode == 0, proc.stdout.strip()


def check_static_contract(name: str, rel_path: str, required_tokens: list[str]) -> tuple[bool, str]:
    text = (SDK_DIR / rel_path).read_text(encoding="utf-8")
    missing = [tok for tok in required_tokens if tok not in text]
    if missing:
        return False, f"{name} static check FAIL: missing tokens {missing}"
    return True, f"{name} static contract: PASS ({len(required_tokens)} tokens verified)"


def main() -> int:
    results: list[tuple[str, str, str]] = []  # (suite, status, output)

    # 1. JavaScript
    if shutil.which("node"):
        ok, out = run_cmd(["node", str(ROOT / "test_js.mjs")])
        results.append(("js", "PASS" if ok else "FAIL", out))
    else:
        results.append(("js", "SKIP", "node not found"))

    # 2. TypeScript runtime + strict typecheck (also checks sdk/js/wprs.d.ts)
    if shutil.which("node"):
        ok, out = run_cmd(["node", str(ROOT / "test_ts.mjs")])
        results.append(("ts-runtime", "PASS" if ok else "FAIL", out))
    else:
        results.append(("ts-runtime", "SKIP", "node not found"))

    if shutil.which("tsc"):
        ok, out = run_cmd(
            [
                "tsc",
                "--noEmit",
                "--strict",
                "--target",
                "ES2022",
                "--module",
                "ESNext",
                "--moduleResolution",
                "bundler",
                "--skipLibCheck",
                str(ROOT / "test_ts_types.ts"),
            ]
        )
        results.append(("ts-types+js-dts", "PASS" if ok else "FAIL", out or "tsc --noEmit --strict: PASS"))
    else:
        results.append(("ts-types+js-dts", "SKIP", "tsc not found"))

    # 3. Python
    ok, out = run_cmd([sys.executable, "-B", str(ROOT / "test_python.py")])
    results.append(("python", "PASS" if ok else "FAIL", out))

    # 4. Go (real wasip1/wasm compiled binary executed in Node WASI with wprs_v1.host_call mock)
    if shutil.which("go") and shutil.which("node"):
        ok, out = run_cmd(["node", str(ROOT / "test_go_wasm.mjs")])
        results.append(("go-wasip1-wasm", "PASS" if ok else "FAIL", out))
    else:
        results.append(("go-wasip1-wasm", "SKIP", "go or node not found"))

    # 5. Lua
    if shutil.which("lua"):
        ok, out = run_cmd(["lua", str(ROOT / "test_lua.lua")])
        results.append(("lua", "PASS" if ok else "FAIL", out))
    else:
        results.append(("lua", "SKIP", "lua not found"))

    # 6. Ruby (stdlib JSON + pure-Ruby fallback codec)
    if shutil.which("ruby"):
        ok, out = run_cmd(["ruby", str(ROOT / "test_ruby.rb")])
        results.append(("ruby", "PASS" if ok else "FAIL", out))
    else:
        results.append(("ruby", "SKIP", "ruby not found"))

    # 7. C & C++
    cc = shutil.which("clang") or shutil.which("cc") or shutil.which("gcc")
    cxx = shutil.which("clang++") or shutil.which("c++") or shutil.which("g++")
    if cc:
        with tempfile.TemporaryDirectory(prefix="wprs-c-batch-") as tmp:
            bin_c = pathlib.Path(tmp) / "test_c"
            ok, out = run_cmd([cc, "-std=c11", "-Wall", "-Wextra", "-Werror", str(ROOT / "test_c.c"), "-o", str(bin_c)])
            if ok:
                ok, out = run_cmd([str(bin_c)])
            results.append(("c11", "PASS" if ok else "FAIL", out))
    else:
        results.append(("c11", "SKIP", "C compiler not found"))

    if cxx:
        with tempfile.TemporaryDirectory(prefix="wprs-cxx-batch-") as tmp:
            bin_cxx = pathlib.Path(tmp) / "test_cxx"
            ok, out = run_cmd([cxx, "-x", "c++", "-std=c++17", "-Wall", "-Wextra", "-Werror", str(ROOT / "test_c.c"), "-o", str(bin_cxx)])
            if ok:
                ok, out = run_cmd([str(bin_cxx)])
            results.append(("c++17", "PASS" if ok else "FAIL", out))
    else:
        results.append(("c++17", "SKIP", "C++ compiler not found"))

    # 8. C#
    if shutil.which("dotnet"):
        ok, out = run_cmd(["dotnet", "run", "--project", str(ROOT / "test_csharp/WprsBatchConformance.csproj")])
        results.append(("csharp", "PASS" if ok else "FAIL", out))
    else:
        ok, out = check_static_contract(
            "csharp",
            "csharp/Wprs.cs",
            [
                "public static Dictionary<string, Dictionary<string, string>> GetPostMetaBatch(",
                '["op"] = "get_post_meta_batch"',
                '["post_ids"] = idsArr',
                '["keys"] = keysArr',
            ],
        )
        results.append(("csharp", "PASS (static; dotnet missing)" if ok else "FAIL", out))

    # 9. Zig
    if shutil.which("zig"):
        ok, out = run_cmd(["zig", "test", str(ROOT / "test_zig.zig")])
        results.append(("zig", "PASS" if ok else "FAIL", out or "zig test: PASS"))
    else:
        ok, out = check_static_contract(
            "zig",
            "zig/wprs.zig",
            [
                "pub fn buildGetPostMetaBatchRequest(",
                "pub fn getPostMetaBatch(",
                r'\"op\":\"get_post_meta_batch\"',
                r'\"post_ids\":[',
                r'\"keys\":[',
            ],
        )
        results.append(("zig", "PASS (static; zig missing)" if ok else "FAIL", out))

    # 10. AssemblyScript (logic executed in Node + optional `asc` compile)
    if shutil.which("node"):
        ok, out = run_cmd(["node", str(ROOT / "test_assemblyscript_logic.mjs")])
        results.append(("assemblyscript-logic", "PASS" if ok else "FAIL", out))
    else:
        results.append(("assemblyscript-logic", "SKIP", "node not found"))

    if shutil.which("asc"):
        with tempfile.TemporaryDirectory(prefix="wprs-as-batch-") as tmp:
            wasm_out = pathlib.Path(tmp) / "test_as.wasm"
            ok, out = run_cmd(["asc", str(ROOT / "test_assemblyscript.ts"), "-O", "--outFile", str(wasm_out)])
            results.append(("assemblyscript-asc", "PASS" if ok else "FAIL", out or "asc compile: PASS"))
    else:
        results.append(("assemblyscript-asc", "SKIP", "asc not found"))

    if shutil.which("php"):
        ok, out = run_cmd(["php", str(ROOT / "test_php.php")])
        results.append(("php", "PASS" if ok else "FAIL", out))
    else:
        results.append(("php", "SKIP", "php not found"))

    failed = 0
    for suite, status, output in results:
        print(f"[{status}] {suite}: {output}")
        if status == "FAIL":
            failed += 1

    passed = sum(status == "PASS" for _, status, _ in results)
    static = sum(status.startswith("PASS (static") for _, status, _ in results)
    print(f"\nSummary: {passed} passed, {static} static only, {len(results) - passed - static - failed} skipped, {failed} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
