"""WPRS Guest SDK for Python (WASM Component Model / WASI 0.2).

Build with `componentize-py` against `wit/wprs.wit`:
    componentize-py -d ./wit -w plugin componentize app -o plugin.wasm
"""

from __future__ import annotations

import json
from typing import Any, Callable, Iterable

ABI_VERSION = 1

try:
    # Modern componentize-py (>= 0.19): package named after WIT dir (`wit/`)
    import wit as _wit_pkg  # type: ignore
    from wit.imports.wprs.extension_v1 import host as _wit_host  # type: ignore

    _wit_guest_decorator = _wit_pkg.guest
    _WitWorldBase = object
except ImportError:
    try:
        # Legacy componentize-py (<= 0.18)
        from wit_world import WitWorld as _WitWorldBase  # type: ignore
        from wit_world.imports import host as _wit_host  # type: ignore

        _wit_guest_decorator = None
    except ImportError:
        _WitWorldBase = object  # type: ignore
        _wit_host = None  # type: ignore
        _wit_guest_decorator = None


def call_host(payload: dict[str, Any]) -> Any:
    """Invoke any `wprs:extension/host@1.0.0::host-call` operation."""
    if _wit_host is None:
        raise RuntimeError("wprs host import is only available inside WPRS WASM")
    raw = _wit_host.host_call(json.dumps(payload))
    resp = json.loads(raw)
    if not resp.get("ok"):
        raise RuntimeError(resp.get("error") or "wprs host-call failed")
    return resp.get("data")


def log(level: str, message: str) -> None:
    call_host({"op": "log", "level": level, "message": message})


def site_url() -> str:
    return call_host({"op": "site_url"})


def do_action(hook: str, *args: Any) -> None:
    call_host({"op": "do_action", "hook": hook, "args": list(args)})


def apply_filters(hook: str, value: Any, *args: Any) -> Any:
    return call_host(
        {"op": "apply_filters", "hook": hook, "value": value, "args": list(args)}
    )


def get_option(name: str) -> str | None:
    return call_host({"op": "get_option", "name": name})


def update_option(name: str, value: str) -> None:
    call_host({"op": "update_option", "name": name, "value": value})


def delete_option(name: str) -> None:
    call_host({"op": "delete_option", "name": name})


def db_query(sql: str, params: list[Any] | None = None) -> list[dict[str, Any]]:
    return call_host({"op": "db_query", "sql": sql, "params": params or []})


def db_execute(sql: str, params: list[Any] | None = None) -> dict[str, Any]:
    return call_host({"op": "db_execute", "sql": sql, "params": params or []})


def get_post(post_id: int) -> dict[str, Any] | None:
    return call_host({"op": "get_post", "id": post_id})


def get_post_meta_batch(
    post_ids: Iterable[int],
    keys: Iterable[str] | None = None,
) -> dict[str, dict[str, str]]:
    """Fetch post metadata for multiple post IDs in a single host call.

    Pass ``keys=None`` or ``keys=[]`` to retrieve all meta keys for the given posts.
    Returns ``{str(post_id): {meta_key: meta_value}}``.
    """
    data = call_host(
        {
            "op": "get_post_meta_batch",
            "post_ids": [int(pid) for pid in post_ids],
            "keys": [str(k) for k in keys] if keys is not None else [],
        }
    )
    return data if isinstance(data, dict) else {}


def render_view(template: str, context: dict[str, Any] | None = None) -> str:
    return call_host({"op": "render_view", "template": template, "context": context or {}})


def scf_get_field(post_id: int, name: str) -> Any:
    return call_host({"op": "scf_get_field", "post_id": post_id, "name": name})


def commerce_get_product(product_id: int) -> dict[str, Any] | None:
    return call_host({"op": "commerce_get_product", "id": product_id})


def http_request(
    method: str,
    url: str,
    headers: dict[str, str] | None = None,
    body: str | None = None,
) -> dict[str, Any]:
    payload: dict[str, Any] = {
        "op": "http_request",
        "method": method,
        "url": url,
        "headers": headers or {},
    }
    if body is not None:
        payload["body"] = body
    return call_host(payload)


def rest_json(status: int, body: Any) -> dict[str, Any]:
    return {"status": status, "body": body}


def admin_html(title: str, html: str) -> dict[str, Any]:
    return {"title": title, "html": html}


def theme_html(
    html: str, status: int = 200, headers: dict[str, str] | None = None
) -> dict[str, Any]:
    return {"status": status, "html": html, "headers": headers or {}}


class App:
    """Ergonomic decorator-based WPRS plugin/theme registration builder."""

    def __init__(self, kind: str, slug: str, name: str, version: str) -> None:
        self._next_id = 0
        self._handlers: dict[str, Callable[[dict[str, Any]], Any]] = {}
        self._manifest: dict[str, Any] = {
            "abi_version": ABI_VERSION,
            "kind": kind,
            "slug": slug,
            "name": name,
            "version": version,
            "actions": [],
            "filters": [],
            "rest_routes": [],
            "shortcodes": [],
            "admin_pages": [],
            "template_controllers": [],
            "template_renderers": [],
        }

    @classmethod
    def plugin(cls, slug: str, name: str, version: str) -> "App":
        return cls("plugin", slug, name, version)

    @classmethod
    def theme(cls, slug: str, name: str, version: str) -> "App":
        return cls("theme", slug, name, version)

    def _register(self, prefix: str, fn: Callable[[dict[str, Any]], Any]) -> str:
        self._next_id += 1
        handler = f"{prefix}_{self._next_id}"
        self._handlers[handler] = fn
        return handler

    def action(self, hook: str, priority: int = 10):
        def decorator(fn: Callable[[dict[str, Any]], Any]):
            handler = self._register("action", fn)
            self._manifest["actions"].append(
                {"hook": hook, "priority": priority, "handler": handler}
            )
            return fn

        return decorator

    def filter(self, hook: str, priority: int = 10):
        def decorator(fn: Callable[[dict[str, Any]], Any]):
            handler = self._register("filter", fn)
            self._manifest["filters"].append(
                {"hook": hook, "priority": priority, "handler": handler}
            )
            return fn

        return decorator

    def rest_route(self, namespace: str, route: str, methods: list[str] | None = None):
        def decorator(fn: Callable[[dict[str, Any]], Any]):
            handler = self._register("rest", fn)
            self._manifest["rest_routes"].append(
                {
                    "namespace": namespace,
                    "route": route,
                    "methods": methods or ["GET"],
                    "handler": handler,
                }
            )
            return fn

        return decorator

    def shortcode(self, tag: str):
        def decorator(fn: Callable[[dict[str, Any]], Any]):
            handler = self._register("shortcode", fn)
            self._manifest["shortcodes"].append({"tag": tag, "handler": handler})
            return fn

        return decorator

    def template_controller(self, template: str = "*"):
        def decorator(fn: Callable[[dict[str, Any]], Any]):
            handler = self._register("ctrl", fn)
            self._manifest["template_controllers"].append(
                {"template": template, "handler": handler}
            )
            return fn

        return decorator

    def template_renderer(self, template: str = "*"):
        def decorator(fn: Callable[[dict[str, Any]], Any]):
            handler = self._register("render", fn)
            self._manifest["template_renderers"].append(
                {"template": template, "handler": handler}
            )
            return fn

        return decorator

    def to_wit_world(self) -> type:
        """Create and register a `componentize-py` guest class for `wit/wprs.wit`."""
        app = self

        class _WprsWorld(_WitWorldBase):  # type: ignore[misc,valid-type]
            def manifest(self) -> str:
                return json.dumps(app._manifest)

            def dispatch(self, request_json: str) -> str:
                try:
                    req = json.loads(request_json)
                    handler = req.get("handler", "")
                    fn = app._handlers.get(handler)
                    if fn is None:
                        return json.dumps(
                            {"ok": False, "error": f"unknown handler: {handler}"}
                        )
                    data = fn(req.get("payload") or {})
                    if isinstance(data, SafeHtml):
                        data = str(data)
                    return json.dumps({"ok": True, "data": data})
                except Exception as exc:  # noqa: BLE001
                    return json.dumps({"ok": False, "error": str(exc)})

        if _wit_guest_decorator is not None:
            return _wit_guest_decorator(_WprsWorld)
        return _WprsWorld


# =========================================================================
# Clean Declarative HTML Builder & Page Wrapper (`h = wprs.html`)
#
# Example:
#   h = wprs.html
#   return h.page(ctx, h.main(
#       h.article({"class": "post"},
#           h.h1(post["title"]),
#           h.div({"class": "content"}, h.raw(post["content"])),
#       )
#   ))
# =========================================================================

import html as _stdlib_html

_VOID_TAGS = frozenset({
    "area", "base", "br", "col", "embed", "hr", "img", "input",
    "link", "meta", "param", "source", "track", "wbr",
})


class SafeHtml:
    __slots__ = ("_html",)

    def __init__(self, value: str):
        self._html = value

    def __str__(self) -> str:
        return self._html


def _render_html_child(child: Any) -> str:
    if child is None or child is False or child is True:
        return ""
    if isinstance(child, SafeHtml):
        return child._html
    if isinstance(child, (list, tuple)):
        return "".join(_render_html_child(c) for c in child)
    return _stdlib_html.escape(str(child), quote=True)


class _HtmlBuilder:
    @staticmethod
    def e(val: Any) -> str:
        return _stdlib_html.escape("" if val is None else str(val), quote=True)

    @staticmethod
    def raw(val: Any) -> SafeHtml:
        return SafeHtml("" if val is None else str(val))

    @staticmethod
    def tag(name: str, *children: Any, **kw_attrs: Any) -> SafeHtml:
        attrs: dict[str, Any] = {}
        start = 0
        if children and isinstance(children[0], dict):
            attrs.update(children[0])
            start = 1
        attrs.update(kw_attrs)
        attr_parts: list[str] = []
        for k, v in attrs.items():
            if v is None or v is False:
                continue
            attr_name = "class" if k in ("class_", "cls") else k.replace("_", "-")
            if v is True:
                attr_parts.append(f" {attr_name}")
            else:
                attr_parts.append(f' {attr_name}="{_stdlib_html.escape(str(v), quote=True)}"')
        attr_str = "".join(attr_parts)
        if name.lower() in _VOID_TAGS:
            return SafeHtml(f"<{name}{attr_str} />")
        inner = "".join(_render_html_child(c) for c in children[start:])
        return SafeHtml(f"<{name}{attr_str}>{inner}</{name}>")

    def __getattr__(self, name: str):
        return lambda *children, **attrs: self.tag(name, *children, **attrs)

    @staticmethod
    def page(
        context: dict[str, Any] | None,
        body: Any,
        *,
        title: str | None = None,
        lang: str = "en",
        head: Any = None,
        body_class: str | None = None,
    ) -> str:
        ctx = context or {}
        post = ctx.get("post") or {}
        site = ctx.get("site") or {}
        if title is None:
            pt = str(post.get("title") or "")
            sn = str(site.get("name") or "")
            title = f"{pt} — {sn}" if (pt and sn) else (pt or sn)
        bc = body_class if body_class is not None else str(ctx.get("body_class") or "")
        wp_head = str(ctx.get("wp_head") or "")
        wp_footer = str(ctx.get("wp_footer") or "")
        extra_head = _render_html_child(head)
        return (
            f'<!doctype html><html lang="{_stdlib_html.escape(lang, quote=True)}">'
            f'<head><meta charset="utf-8" /><meta name="viewport" content="width=device-width, initial-scale=1" />'
            f"<title>{_stdlib_html.escape(title, quote=True)}</title>{extra_head}{wp_head}</head>"
            f'<body class="{_stdlib_html.escape(bc, quote=True)}">{_render_html_child(body)}{wp_footer}</body></html>'
        )


html = _HtmlBuilder()
