#!/usr/bin/env python3
"""Conformance tests for wprs/sdk/python/wprs.py get_post_meta_batch."""

from __future__ import annotations

import json
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str((ROOT / "../python").resolve()))

import wprs  # noqa: E402


class MockWitHost:
    def __init__(self) -> None:
        self.calls: list[dict] = []
        self.next_response: dict = {"ok": True, "data": {}}

    def host_call(self, raw_req: str) -> str:
        self.calls.append(json.loads(raw_req))
        return json.dumps(self.next_response)


def main() -> None:
    fixture = json.loads((ROOT / "post_meta_batch_cases.json").read_text(encoding="utf-8"))
    mock = MockWitHost()
    wprs._wit_host = mock

    for tc in fixture["cases"]:
        mock.calls = []
        mock.next_response = {"ok": True, "data": tc["host_data"]}
        result = wprs.get_post_meta_batch(tc["post_ids"], tc["keys"])
        assert len(mock.calls) == 1, f"{tc['name']}: expected 1 host call"
        assert mock.calls[0] == {
            "op": "get_post_meta_batch",
            "post_ids": tc["post_ids"],
            "keys": tc["keys"],
        }, f"{tc['name']}: wire payload mismatch: {mock.calls[0]}"
        assert result == tc["host_data"], f"{tc['name']}: decoded result mismatch"

    # Default keys=None sends empty list [].
    mock.calls = []
    mock.next_response = {"ok": True, "data": {"10": {"_a": "1"}}}
    assert wprs.get_post_meta_batch([10]) == {"10": {"_a": "1"}}
    assert mock.calls == [{"op": "get_post_meta_batch", "post_ids": [10], "keys": []}]

    # Generator and tuple inputs are accepted and serialized cleanly.
    mock.calls = []
    mock.next_response = {"ok": True, "data": {"7": {"_k": "v"}}}
    assert wprs.get_post_meta_batch((i for i in (7, 8)), ("_k",)) == {"7": {"_k": "v"}}
    assert mock.calls == [{"op": "get_post_meta_batch", "post_ids": [7, 8], "keys": ["_k"]}]

    # Null host data normalizes to {}.
    mock.calls = []
    mock.next_response = {"ok": True, "data": None}
    null_tc = fixture["null_data_case"]
    assert wprs.get_post_meta_batch(null_tc["post_ids"], null_tc["keys"]) == {}

    # Host error propagates as RuntimeError.
    err_tc = fixture["error_case"]
    mock.calls = []
    mock.next_response = {"ok": False, "error": err_tc["error"]}
    try:
        wprs.get_post_meta_batch(err_tc["post_ids"], err_tc["keys"])
    except RuntimeError as exc:
        assert err_tc["error"] in str(exc), f"unexpected error: {exc}"
    else:
        raise AssertionError("expected RuntimeError on host error")

    print(f"python conformance: PASS ({len(fixture['cases']) + 4} checks)")


if __name__ == "__main__":
    main()
