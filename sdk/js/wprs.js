// WPRS Guest SDK for JavaScript / TypeScript (WASM Component Model / WASI 0.2).
//
// Build with componentize-js against `wit/wprs.wit`:
//   npx componentize-js index.js --wit ./wit --world-name plugin --disable http fetch-event -o plugin.wasm
import { hostCall as rawHostCall } from "wprs:extension/host@1.0.0";

export const ABI_VERSION = 1;

/**
 * Invoke any `wprs:extension/host@1.0.0::host-call` operation.
 * @param {Record<string, unknown>} payload
 */
export function callHost(payload) {
  const raw = rawHostCall(JSON.stringify(payload));
  const resp = JSON.parse(raw);
  if (!resp.ok) {
    throw new Error(resp.error || "wprs host-call failed");
  }
  return resp.data;
}

export const host = {
  log: (level, message) => callHost({ op: "log", level, message }),
  siteUrl: () => callHost({ op: "site_url" }),
  doAction: (hook, ...args) => callHost({ op: "do_action", hook, args }),
  applyFilters: (hook, value, ...args) =>
    callHost({ op: "apply_filters", hook, value, args }),
  getOption: (name) => callHost({ op: "get_option", name }),
  updateOption: (name, value) => callHost({ op: "update_option", name, value }),
  deleteOption: (name) => callHost({ op: "delete_option", name }),
  dbQuery: (sql, params = []) => callHost({ op: "db_query", sql, params }),
  dbExecute: (sql, params = []) => callHost({ op: "db_execute", sql, params }),
  getPost: (id) => callHost({ op: "get_post", id }),
  queryPosts: (args = {}) => callHost({ op: "query_posts", args }),
  getPostMetaBatch: (postIds, keys = []) => {
    const data = callHost({
      op: "get_post_meta_batch",
      post_ids: Array.isArray(postIds) ? postIds : Array.from(postIds ?? []),
      keys: Array.isArray(keys) ? keys : Array.from(keys ?? []),
    });
    return data && typeof data === "object" && !Array.isArray(data) ? data : {};
  },
  renderView: (template, context = {}) =>
    callHost({ op: "render_view", template, context }),
  sseEmit: (event, data) =>
    callHost(event ? { op: "sse_emit", event, data } : { op: "sse_emit", data }),
  scfGetField: (postId, name) =>
    callHost({ op: "scf_get_field", post_id: postId, name }),
  commerceGetProduct: (id) => callHost({ op: "commerce_get_product", id }),
  httpRequest: (method, url, headers = {}, body = null) =>
    callHost({ op: "http_request", method, url, headers, body }),
};

export function restJson(status, body) {
  return { status, body };
}

export function adminHtml(title, html) {
  return { title, html };
}

export function themeHtml(html, status = 200, headers = {}) {
  return { status, html: String(html), headers };
}

const VOID_TAGS = new Set([
  "area", "base", "br", "col", "embed", "hr", "img", "input",
  "link", "meta", "param", "source", "track", "wbr",
]);

export class SafeHtml {
  constructor(value) {
    this.__html = value;
  }
  toString() {
    return this.__html;
  }
  toJSON() {
    return this.__html;
  }
}

export function raw(value) {
  return new SafeHtml(value ?? "");
}

export function escapeHtml(value) {
  return String(value ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function renderChild(child) {
  if (child === null || child === undefined || child === false || child === true) {
    return "";
  }
  if (child instanceof SafeHtml) {
    return child.__html;
  }
  if (Array.isArray(child)) {
    return child.map(renderChild).join("");
  }
  return escapeHtml(child);
}

/** Auto-escaping tagged HTML template: html`<h1>${title}</h1>${raw(content)}` */
export function html(strings, ...values) {
  let out = "";
  for (let i = 0; i < strings.length; i++) {
    out += strings[i];
    if (i < values.length) out += renderChild(values[i]);
  }
  return new SafeHtml(out);
}

export function Fragment(props) {
  return new SafeHtml(renderChild(props?.children));
}

export function h(tag, props, ...children) {
  if (typeof tag === "function") {
    const merged = { ...(props || {}) };
    if (children.length === 1) merged.children = children[0];
    else if (children.length > 1) merged.children = children;
    return tag(merged);
  }
  let attrs = "";
  let rawInner;
  if (props) {
    for (const [k, v] of Object.entries(props)) {
      if (k === "children" || v === null || v === undefined || v === false) continue;
      if (k === "innerHTML") {
        rawInner = String(v);
        continue;
      }
      if (k === "dangerouslySetInnerHTML" && v && typeof v === "object") {
        rawInner = String(v.__html ?? "");
        continue;
      }
      const attrName = k === "className" ? "class" : k;
      attrs += v === true ? ` ${attrName}` : ` ${attrName}="${escapeHtml(v)}"`;
    }
  }
  if (VOID_TAGS.has(tag.toLowerCase())) {
    return new SafeHtml(`<${tag}${attrs} />`);
  }
  const inner = rawInner !== undefined ? rawInner : children.map(renderChild).join("");
  return new SafeHtml(`<${tag}${attrs}>${inner}</${tag}>`);
}

/** Wrap body markup in a full HTML5 WordPress document with wp_head / wp_footer. */
export function page(context, body, opts = {}) {
  const ctx = context || {};
  const title =
    opts.title ??
    (ctx.post?.title ? `${ctx.post.title} — ${ctx.site?.name ?? ""}`.replace(/ — $/, "") : ctx.site?.name ?? "");
  const lang = opts.lang ?? "en";
  const bodyClass = opts.bodyClass ?? ctx.body_class ?? "";
  return String(
    html`<!doctype html><html lang="${lang}"><head><meta charset="utf-8" /><meta name="viewport" content="width=device-width, initial-scale=1" /><title>${title}</title>${opts.head ?? null}${raw(ctx.wp_head)}</head><body class="${bodyClass}">${body}${raw(ctx.wp_footer)}</body></html>`,
  );
}

export class App {
  constructor(kind, slug, name, version) {
    this._nextId = 0;
    this._handlers = new Map();
    this._manifest = {
      abi_version: ABI_VERSION,
      kind,
      slug,
      name,
      version,
      actions: [],
      filters: [],
      rest_routes: [],
      ajax_actions: [],
      admin_pages: [],
      shortcodes: [],
      cron_tasks: [],
      frontend_routes: [],
      dynamic_blocks: [],
      block_bindings: [],
      cli_commands: [],
      template_controllers: [],
      template_renderers: [],
      product_types: [],
      payment_gateways: [],
    };
  }

  static plugin(slug, name, version) {
    return new App("plugin", slug, name, version);
  }

  static theme(slug, name, version) {
    return new App("theme", slug, name, version);
  }

  _reg(prefix, fn) {
    this._nextId += 1;
    const id = `${prefix}_${this._nextId}`;
    this._handlers.set(id, fn);
    return id;
  }

  onActivate(fn) {
    this._manifest.has_activate = true;
    this._handlers.set("activate", fn);
    return this;
  }

  onDeactivate(fn) {
    this._manifest.has_deactivate = true;
    this._handlers.set("deactivate", fn);
    return this;
  }

  addAction(hook, priority, fn) {
    const handler = this._reg("action", fn);
    this._manifest.actions.push({ hook, priority, handler });
    return this;
  }

  addFilter(hook, priority, fn) {
    const handler = this._reg("filter", fn);
    this._manifest.filters.push({ hook, priority, handler });
    return this;
  }

  addRestRoute(namespace, route, methods, fn) {
    const handler = this._reg("rest", fn);
    this._manifest.rest_routes.push({ namespace, route, methods, handler });
    return this;
  }

  addShortcode(tag, fn) {
    const handler = this._reg("shortcode", fn);
    this._manifest.shortcodes.push({ tag, handler });
    return this;
  }

  addAdminPage(slug, pageTitle, menuTitle, capability, fn) {
    const handler = this._reg("admin", fn);
    this._manifest.admin_pages.push({
      slug,
      page_title: pageTitle,
      menu_title: menuTitle,
      capability,
      handler,
    });
    return this;
  }

  addTemplateController(template, fn) {
    const handler = this._reg("ctrl", fn);
    this._manifest.template_controllers.push({ template, handler });
    return this;
  }

  addTemplateRenderer(template, fn) {
    const handler = this._reg("render", fn);
    this._manifest.template_renderers.push({ template, handler });
    return this;
  }

  /** Export `manifest` and `dispatch` functions matching `wit/wprs.wit`. */
  exports() {
    return {
      manifest: () => JSON.stringify(this._manifest),
      dispatch: (requestJson) => {
        try {
          const req = JSON.parse(requestJson);
          const fn = this._handlers.get(req.handler);
          if (!fn) {
            return JSON.stringify({
              ok: false,
              error: `unknown handler: ${req.handler}`,
            });
          }
          const data = fn(req.payload ?? {});
          return JSON.stringify({ ok: true, data: data ?? null });
        } catch (err) {
          return JSON.stringify({
            ok: false,
            error: err instanceof Error ? err.message : String(err),
          });
        }
      },
    };
  }
}
