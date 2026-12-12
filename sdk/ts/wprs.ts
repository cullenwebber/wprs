/// <reference path="./wprs-host.d.ts" />
// WPRS Guest SDK for TypeScript (WebAssembly Component Model / WASI 0.2).
//
// Bundle & compile against `wit/wprs.wit`:
//   npx --yes esbuild index.ts --bundle --format=esm --external:wprs:extension/host@1.0.0 --outfile=dist/bundle.js
//   npx componentize-js dist/bundle.js --wit ./wit --world-name plugin --disable http fetch-event -o plugin.wasm
import { hostCall as rawHostCall } from "wprs:extension/host@1.0.0";

export const ABI_VERSION = 1 as const;

export type JsonPrimitive = string | number | boolean | null;
export type JsonValue = JsonPrimitive | JsonObject | JsonArray;
export interface JsonObject {
  [key: string]: JsonValue;
}
export type JsonArray = JsonValue[];

export type PostMetaBatch = Record<string, Record<string, string>>;

export type ExtensionKind = "plugin" | "theme";

export interface FilterPayload<T = JsonValue> {
  hook: string;
  value: T;
  args: JsonValue[];
}

export interface ActionPayload {
  hook: string;
  args: JsonValue[];
}

export interface RestRequest {
  method: string;
  route?: string;
  params?: Record<string, JsonValue>;
  query?: Record<string, string>;
  body?: JsonValue;
  headers?: Record<string, string>;
}

export interface RestResponse<T = JsonValue> {
  status: number;
  body: T;
  headers?: Record<string, string>;
}

export interface ShortcodePayload {
  tag: string;
  attrs?: Record<string, string>;
  content?: string;
}

export interface AdminPagePayload {
  method: string;
  query?: Record<string, string>;
  post?: Record<string, JsonValue>;
}

export interface AdminPageResponse {
  title: string;
  html: string;
}

export interface TemplateContext {
  site?: { name?: string; url?: string; description?: string; [key: string]: JsonValue | undefined };
  post?: { id?: number; title?: string; content?: string; excerpt?: string; permalink?: string; [key: string]: JsonValue | undefined };
  posts?: Array<Record<string, JsonValue>>;
  body_class?: string;
  wp_head?: string;
  wp_footer?: string;
  [key: string]: unknown;
}

export interface TemplateControllerPayload {
  template: string;
  candidates?: string[];
  context?: TemplateContext;
}

export interface TemplateRendererPayload {
  template: string;
  candidates?: string[];
  context?: TemplateContext;
}

export interface TemplateRendererResponse {
  status: number;
  html: string;
  headers?: Record<string, string>;
}

export interface HostResponse<T = JsonValue> {
  ok: boolean;
  data?: T;
  error?: string;
}

export interface GuestManifest {
  abi_version: number;
  kind: ExtensionKind;
  slug: string;
  name: string;
  version: string;
  has_activate?: boolean;
  has_deactivate?: boolean;
  actions: Array<{ hook: string; priority: number; handler: string }>;
  filters: Array<{ hook: string; priority: number; handler: string }>;
  rest_routes: Array<{ namespace: string; route: string; methods: string[]; handler: string }>;
  ajax_actions: Array<{ action: string; nopriv: boolean; handler: string }>;
  admin_pages: Array<{
    slug: string;
    page_title: string;
    menu_title: string;
    capability: string;
    handler: string;
  }>;
  shortcodes: Array<{ tag: string; handler: string }>;
  cron_tasks: Array<{ hook: string; handler: string }>;
  frontend_routes: Array<{ path: string; handler: string }>;
  dynamic_blocks: Array<{ name: string; handler: string }>;
  block_bindings: Array<{ name: string; label: string; handler: string }>;
  cli_commands: Array<{ name: string; description: string; handler: string }>;
  template_controllers: Array<{ template: string; handler: string }>;
  template_renderers: Array<{ template: string; handler: string }>;
  product_types: Array<{ slug: string; label: string }>;
  payment_gateways: Array<{ id: string; title: string; handler: string }>;
}

/** Invoke any `wprs:extension/host@1.0.0::host-call` operation. */
export function callHost<T = JsonValue>(payload: Record<string, unknown>): T {
  const raw = rawHostCall(JSON.stringify(payload));
  const resp = JSON.parse(raw) as HostResponse<T>;
  if (!resp.ok) {
    throw new Error(resp.error || "wprs host-call failed");
  }
  return resp.data as T;
}

export const host = {
  log: (level: "trace" | "debug" | "info" | "warn" | "error", message: string): void => {
    callHost({ op: "log", level, message });
  },
  siteUrl: (): string => callHost<string>({ op: "site_url" }),
  doAction: (hook: string, ...args: JsonValue[]): void => {
    callHost({ op: "do_action", hook, args });
  },
  applyFilters: <T = JsonValue>(hook: string, value: T, ...args: JsonValue[]): T =>
    callHost<T>({ op: "apply_filters", hook, value, args }),
  getOption: (name: string): string | null =>
    callHost<string | null>({ op: "get_option", name }),
  updateOption: (name: string, value: string): void => {
    callHost({ op: "update_option", name, value });
  },
  deleteOption: (name: string): void => {
    callHost({ op: "delete_option", name });
  },
  dbQuery: <Row = Record<string, JsonValue>>(sql: string, params: JsonValue[] = []): Row[] =>
    callHost<Row[]>({ op: "db_query", sql, params }),
  dbExecute: (sql: string, params: JsonValue[] = []): number =>
    callHost<number>({ op: "db_execute", sql, params }),
  getPost: (id: number): Record<string, JsonValue> | null =>
    callHost<Record<string, JsonValue> | null>({ op: "get_post", id }),
  queryPosts: (args: Record<string, JsonValue> = {}): Array<Record<string, JsonValue>> =>
    callHost<Array<Record<string, JsonValue>>>({ op: "query_posts", args }),
  getPostMetaBatch: (
    postIds: readonly number[],
    keys: readonly string[] = [],
  ): PostMetaBatch => {
    const data = callHost<PostMetaBatch | null>({
      op: "get_post_meta_batch",
      post_ids: Array.from(postIds),
      keys: Array.from(keys),
    });
    return data && typeof data === "object" && !Array.isArray(data) ? data : {};
  },
  renderView: (template: string, context: Record<string, unknown> = {}): string =>
    callHost<string>({ op: "render_view", template, context }),
  sseEmit: (event: string | null, data: string): void => {
    callHost(event ? { op: "sse_emit", event, data } : { op: "sse_emit", data });
  },
  scfGetField: <T = JsonValue>(postId: number, name: string): T =>
    callHost<T>({ op: "scf_get_field", post_id: postId, name }),
  scfUpdateField: (postId: number, name: string, value: JsonValue): void => {
    callHost({ op: "scf_update_field", post_id: postId, name, value });
  },
  commerceGetProduct: (id: number): Record<string, JsonValue> | null =>
    callHost<Record<string, JsonValue> | null>({ op: "commerce_get_product", id }),
  commerceListProducts: (args: Record<string, JsonValue> = {}): Array<Record<string, JsonValue>> =>
    callHost<Array<Record<string, JsonValue>>>({ op: "commerce_list_products", args }),
  httpRequest: (
    method: string,
    url: string,
    headers: Record<string, string> = {},
    body: string | null = null,
  ): Record<string, JsonValue> =>
    callHost<Record<string, JsonValue>>({ op: "http_request", method, url, headers, body }),
};

export function restJson<T = JsonValue>(
  status: number,
  body: T,
  headers?: Record<string, string>,
): RestResponse<T> {
  return headers ? { status, body, headers } : { status, body };
}

export function adminHtml(title: string, html: string): AdminPageResponse {
  return { title, html };
}

export function themeHtml(
  html: string | SafeHtml,
  status = 200,
  headers: Record<string, string> = {},
): TemplateRendererResponse {
  return { status, html: String(html), headers };
}

// =========================================================================
// Ergonomic HTML Templates, JSX/TSX Components & Page Shell
// =========================================================================

const VOID_TAGS = new Set([
  "area", "base", "br", "col", "embed", "hr", "img", "input",
  "link", "meta", "param", "source", "track", "wbr",
]);

export class SafeHtml {
  readonly __html: string;
  constructor(value: string) {
    this.__html = value;
  }
  toString(): string {
    return this.__html;
  }
  toJSON(): string {
    return this.__html;
  }
}

export type HtmlChild =
  | SafeHtml
  | string
  | number
  | boolean
  | null
  | undefined
  | HtmlChild[];

/** Mark trusted HTML (such as `wp_head`, `wp_footer`, or `post.content`) so it is not escaped. */
export function raw(value: string | null | undefined): SafeHtml {
  return new SafeHtml(value ?? "");
}

/** Escape plain text for safe HTML interpolation. */
export function escapeHtml(value: unknown): string {
  return String(value ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function renderChild(child: HtmlChild): string {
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

/**
 * Auto-escaping tagged HTML template literal:
 * ```ts
 * html`<article><h1>${post.title}</h1><div>${raw(post.content)}</div></article>`
 * ```
 */
export function html(strings: TemplateStringsArray, ...values: HtmlChild[]): SafeHtml {
  let out = "";
  for (let i = 0; i < strings.length; i++) {
    out += strings[i];
    if (i < values.length) {
      out += renderChild(values[i]);
    }
  }
  return new SafeHtml(out);
}

export type JsxProps = Record<string, unknown> & {
  children?: HtmlChild;
  innerHTML?: string;
  dangerouslySetInnerHTML?: { __html: string };
};

export type JsxComponent<P = JsxProps> = (props: P) => SafeHtml;

/** Fragment component for JSX/TSX (`<>...</>`). */
export function Fragment(props: { children?: HtmlChild }): SafeHtml {
  return new SafeHtml(renderChild(props.children));
}

/**
 * Lightweight JSX/TSX factory (configure `esbuild --jsx-factory=h --jsx-fragment=Fragment`).
 * Supports function components, auto-escaped children, `class`/`className`, boolean attrs,
 * and `innerHTML` / `dangerouslySetInnerHTML` for trusted WordPress HTML.
 */
export function h(
  tag: string | JsxComponent,
  props: JsxProps | null,
  ...children: HtmlChild[]
): SafeHtml {
  if (typeof tag === "function") {
    const merged: JsxProps = { ...(props ?? {}) };
    if (children.length === 1) {
      merged.children = children[0];
    } else if (children.length > 1) {
      merged.children = children;
    }
    return tag(merged);
  }
  let attrs = "";
  let rawInner: string | undefined;
  if (props) {
    for (const [k, v] of Object.entries(props)) {
      if (k === "children" || v === null || v === undefined || v === false) continue;
      if (k === "innerHTML") {
        rawInner = String(v);
        continue;
      }
      if (k === "dangerouslySetInnerHTML" && typeof v === "object" && v !== null && "__html" in v) {
        rawInner = String((v as { __html: unknown }).__html ?? "");
        continue;
      }
      const attrName = k === "className" ? "class" : k;
      if (v === true) {
        attrs += ` ${attrName}`;
      } else {
        attrs += ` ${attrName}="${escapeHtml(v)}"`;
      }
    }
  }
  if (VOID_TAGS.has(tag.toLowerCase())) {
    return new SafeHtml(`<${tag}${attrs} />`);
  }
  const inner = rawInner !== undefined ? rawInner : children.map(renderChild).join("");
  return new SafeHtml(`<${tag}${attrs}>${inner}</${tag}>`);
}

export interface PageOptions {
  title?: string;
  lang?: string;
  head?: HtmlChild;
  bodyClass?: string;
}

/**
 * Wrap body markup in a complete HTML5 WordPress document with `<title>`, `wp_head`,
 * `body_class`, and `wp_footer` wired automatically.
 */
export function page(
  context: TemplateContext | undefined,
  body: HtmlChild,
  opts: PageOptions = {},
): string {
  const ctx = context ?? {};
  const title =
    opts.title ??
    (ctx.post?.title ? `${ctx.post.title} — ${ctx.site?.name ?? ""}`.replace(/ — $/, "") : ctx.site?.name ?? "");
  const lang = opts.lang ?? "en";
  const bodyClass = opts.bodyClass ?? ctx.body_class ?? "";
  return String(
    html`<!doctype html><html lang="${lang}"><head><meta charset="utf-8" /><meta name="viewport" content="width=device-width, initial-scale=1" /><title>${title}</title>${opts.head ?? null}${raw(ctx.wp_head)}</head><body class="${bodyClass}">${body}${raw(ctx.wp_footer)}</body></html>`,
  );
}

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type AnyHandler = (payload: any) => unknown;

export class App {
  private _nextId = 0;
  private readonly _handlers = new Map<string, AnyHandler>();
  private readonly _manifest: GuestManifest;

  constructor(kind: ExtensionKind, slug: string, name: string, version: string) {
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

  static plugin(slug: string, name: string, version: string): App {
    return new App("plugin", slug, name, version);
  }

  static theme(slug: string, name: string, version: string): App {
    return new App("theme", slug, name, version);
  }

  private _reg(prefix: string, fn: AnyHandler): string {
    this._nextId += 1;
    const id = `${prefix}_${this._nextId}`;
    this._handlers.set(id, fn);
    return id;
  }

  onActivate(fn: (payload: Record<string, JsonValue>) => unknown): this {
    this._manifest.has_activate = true;
    this._handlers.set("activate", fn);
    return this;
  }

  onDeactivate(fn: (payload: Record<string, JsonValue>) => unknown): this {
    this._manifest.has_deactivate = true;
    this._handlers.set("deactivate", fn);
    return this;
  }

  addAction(hook: string, priority: number, fn: (req: ActionPayload) => void | unknown): this {
    const handler = this._reg("action", fn);
    this._manifest.actions.push({ hook, priority, handler });
    return this;
  }

  addFilter<T = JsonValue>(
    hook: string,
    priority: number,
    fn: (req: FilterPayload<T>) => T,
  ): this {
    const handler = this._reg("filter", fn);
    this._manifest.filters.push({ hook, priority, handler });
    return this;
  }

  addRestRoute<T = JsonValue>(
    namespace: string,
    route: string,
    methods: string[],
    fn: (req: RestRequest) => RestResponse<T>,
  ): this {
    const handler = this._reg("rest", fn);
    this._manifest.rest_routes.push({ namespace, route, methods, handler });
    return this;
  }

  addShortcode(tag: string, fn: (req: ShortcodePayload) => string): this {
    const handler = this._reg("shortcode", fn);
    this._manifest.shortcodes.push({ tag, handler });
    return this;
  }

  addAdminPage(
    slug: string,
    pageTitle: string,
    menuTitle: string,
    capability: string,
    fn: (req: AdminPagePayload) => AdminPageResponse,
  ): this {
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

  addTemplateController(
    template: string,
    fn: (req: TemplateControllerPayload) => Record<string, JsonValue>,
  ): this {
    const handler = this._reg("ctrl", fn);
    this._manifest.template_controllers.push({ template, handler });
    return this;
  }

  addTemplateRenderer(
    template: string,
    fn: (req: TemplateRendererPayload) => string | SafeHtml | TemplateRendererResponse,
  ): this {
    const handler = this._reg("render", fn);
    this._manifest.template_renderers.push({ template, handler });
    return this;
  }

  /** Export `manifest` and `dispatch` functions matching `wit/wprs.wit`. */
  exports(): { manifest: () => string; dispatch: (requestJson: string) => string } {
    return {
      manifest: () => JSON.stringify(this._manifest),
      dispatch: (requestJson: string) => {
        try {
          const req = JSON.parse(requestJson) as { handler?: string; payload?: unknown };
          const fn = req.handler ? this._handlers.get(req.handler) : undefined;
          if (!fn) {
            return JSON.stringify({
              ok: false,
              error: `unknown handler: ${req.handler ?? ""}`,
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
