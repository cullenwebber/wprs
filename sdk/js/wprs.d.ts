export type Handler = (payload: Record<string, any>) => any;
export type PostMetaBatch = Record<string, Record<string, string>>;

export const ABI_VERSION: number;
export function callHost(payload: Record<string, unknown>): any;
export function restJson(status: number, body: unknown): { status: number; body: unknown };
export function adminHtml(title: string, html: string): { title: string; html: string };
export function themeHtml(
  html: string,
  status?: number,
  headers?: Record<string, string>
): { status: number; html: string; headers: Record<string, string> };

export const host: {
  log(level: string, message: string): void;
  siteUrl(): string;
  doAction(hook: string, ...args: unknown[]): void;
  applyFilters<T = unknown>(hook: string, value: T, ...args: unknown[]): T;
  getOption(name: string): string | null;
  updateOption(name: string, value: string): void;
  deleteOption(name: string): void;
  dbQuery(sql: string, params?: unknown[]): Record<string, unknown>[];
  dbExecute(sql: string, params?: unknown[]): Record<string, unknown>;
  getPost(id: number): Record<string, unknown> | null;
  queryPosts(args?: Record<string, unknown>): Record<string, unknown>[];
  getPostMetaBatch(
    postIds: readonly number[],
    keys?: readonly string[]
  ): PostMetaBatch;
  renderView(template: string, context?: Record<string, unknown>): string;
  sseEmit(event: string | null, data: string): void;
  scfGetField(postId: number, name: string): unknown;
  commerceGetProduct(id: number): Record<string, unknown> | null;
  httpRequest(
    method: string,
    url: string,
    headers?: Record<string, string>,
    body?: string | null
  ): Record<string, unknown>;
};

export class App {
  static plugin(slug: string, name: string, version: string): App;
  static theme(slug: string, name: string, version: string): App;
  onActivate(fn: Handler): this;
  onDeactivate(fn: Handler): this;
  addAction(hook: string, priority: number, fn: Handler): this;
  addFilter(hook: string, priority: number, fn: Handler): this;
  addRestRoute(namespace: string, route: string, methods: string[], fn: Handler): this;
  addShortcode(tag: string, fn: Handler): this;
  addAdminPage(
    slug: string,
    pageTitle: string,
    menuTitle: string,
    capability: string,
    fn: Handler
  ): this;
  addTemplateController(template: string, fn: Handler): this;
  addTemplateRenderer(template: string, fn: Handler): this;
  exports(): {
    manifest: () => string;
    dispatch: (requestJson: string) => string;
  };
}
