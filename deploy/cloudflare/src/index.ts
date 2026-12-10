import { Container, getContainer } from "@cloudflare/containers";

export interface Env {
  WPRS: DurableObjectNamespace<WprsContainer>;
  // Optional standby container binding for zero-token staging blue/green update tests.
  WPRS_NEXT?: DurableObjectNamespace<WprsContainerNext>;
  // Leave DATABASE_URL unset to run 100% on Cloudflare (embedded SQLite + Litestream -> R2).
  // Set DATABASE_URL to use external PostgreSQL (e.g. Neon, Supabase).
  DATABASE_URL?: string;
  CLOUDFLARE_ACCOUNT_ID?: string;
  R2_BUCKET?: string;
  R2_ENDPOINT?: string;
  R2_REGION?: string;
  R2_ACCESS_KEY_ID?: string;
  R2_SECRET_ACCESS_KEY?: string;
  R2_PUBLIC_URL?: string;
  BLOB_READ_WRITE_TOKEN?: string;
  WPRS_STORAGE_DRIVER?: string;
  WPRS_LITESTREAM?: string;
  WPRS_LITESTREAM_PATH?: string;
  WPRS_SECRET_SEED?: string;
  WPRS_SITE_URL?: string;
  WPRS_SITE_TITLE?: string;
  WPRS_ADMIN_USER?: string;
  WPRS_ADMIN_EMAIL?: string;
  WPRS_ADMIN_PASSWORD?: string;
  WPRS_CACHE_SHARED?: string;
  WPRS_PAGE_CACHE?: string;
  WPRS_INSTANCE_NAME?: string;
  WPRS_LOCATION_HINT?: string;
  WPRS_TRUST_CLOUDFLARE?: string;
  WPRS_TRUSTED_PROXIES?: string;
  WPRS_UPDATE_FEED?: string;
  WPRS_UPDATE_CHANNEL?: string;
  WPRS_UPDATE_DEPLOY_HOOK?: string;
  WPRS_UPDATE_DEPLOY_HOOK_TOKEN?: string;
  WPRS_UPDATE_DEPLOY_HOOK_REF?: string;
  // Optional signed update feed JSON served directly by the Worker at
  // `/__wprs/staging-feed/{channel}.json` for staging update tests.
  WPRS_STAGING_FEED_JSON?: string;
  // Edge page cache invalidation (see "Edge page cache" below). Without this
  // KV binding the Worker falls back to a 60-second page cache.
  WPRS_EDGE?: KVNamespace;
  // How long a page stays in each Cloudflare location's cache while the site
  // content is unchanged, in seconds (default 7 days).
  WPRS_EDGE_TTL?: string;
}

export class WprsContainer extends Container<Env> {
  defaultPort = 8080;
  sleepAfter = "15m";
  private envSynced = false;

  constructor(ctx: ConstructorParameters<typeof Container<Env>>[0], env: Env) {
    super(ctx, env);
    const r2Endpoint =
      env.R2_ENDPOINT ||
      (env.CLOUDFLARE_ACCOUNT_ID
        ? `https://${env.CLOUDFLARE_ACCOUNT_ID}.r2.cloudflarestorage.com`
        : "");

    this.envVars = {
      PORT: "8080",
      DATABASE_URL: env.DATABASE_URL ?? "",
      WPRS_STORAGE_DRIVER:
        env.WPRS_STORAGE_DRIVER ??
        (env.BLOB_READ_WRITE_TOKEN ? "vercel_blob" : env.R2_BUCKET ? "s3" : "local"),
      R2_BUCKET: env.R2_BUCKET ?? "",
      R2_ENDPOINT: r2Endpoint,
      R2_REGION: env.R2_REGION ?? "auto",
      R2_ACCESS_KEY_ID: env.R2_ACCESS_KEY_ID ?? "",
      R2_SECRET_ACCESS_KEY: env.R2_SECRET_ACCESS_KEY ?? "",
      R2_PUBLIC_URL: env.R2_PUBLIC_URL ?? "",
      BLOB_READ_WRITE_TOKEN: env.BLOB_READ_WRITE_TOKEN ?? "",
      WPRS_LITESTREAM: env.WPRS_LITESTREAM ?? "auto",
      WPRS_LITESTREAM_PATH: env.WPRS_LITESTREAM_PATH ?? "db/site.sqlite",
      WPRS_SECRET_SEED: env.WPRS_SECRET_SEED ?? "",
      WPRS_SITE_URL: env.WPRS_SITE_URL ?? "",
      WPRS_SITE_TITLE: env.WPRS_SITE_TITLE ?? "",
      WPRS_ADMIN_USER: env.WPRS_ADMIN_USER ?? "",
      WPRS_ADMIN_EMAIL: env.WPRS_ADMIN_EMAIL ?? "",
      WPRS_ADMIN_PASSWORD: env.WPRS_ADMIN_PASSWORD ?? "",
      WPRS_CACHE_SHARED: env.WPRS_CACHE_SHARED ?? "true",
      WPRS_PAGE_CACHE: env.WPRS_PAGE_CACHE ?? "true",
      WPRS_CONTAINER: "1",
      WPRS_TRUST_CLOUDFLARE: env.WPRS_TRUST_CLOUDFLARE ?? "1",
      WPRS_TRUSTED_PROXIES: env.WPRS_TRUSTED_PROXIES ?? "*",
      WPRS_UPDATE_FEED: env.WPRS_UPDATE_FEED ?? "",
      WPRS_UPDATE_CHANNEL: env.WPRS_UPDATE_CHANNEL ?? "stable",
      WPRS_UPDATE_DEPLOY_HOOK: env.WPRS_UPDATE_DEPLOY_HOOK ?? "",
      WPRS_UPDATE_DEPLOY_HOOK_TOKEN: env.WPRS_UPDATE_DEPLOY_HOOK_TOKEN ?? "",
      WPRS_UPDATE_DEPLOY_HOOK_REF: env.WPRS_UPDATE_DEPLOY_HOOK_REF ?? "",
      // Report the database write counter on every response so the Worker
      // knows when cached pages became stale.
      WPRS_EMIT_WRITE_EPOCH: "1",
    };
  }

  private async envDigest(): Promise<string> {
    const entries = Object.entries(this.envVars ?? {}).sort(([a], [b]) => a.localeCompare(b));
    const data = new TextEncoder().encode(JSON.stringify(entries));
    const buf = await crypto.subtle.digest("SHA-256", data);
    return Array.from(new Uint8Array(buf), (b) => b.toString(16).padStart(2, "0")).join("");
  }

  async getActiveSlot(): Promise<"current" | "next"> {
    const slot = await this.ctx.storage.get<string>("__wprs_active_slot");
    return slot === "next" ? "next" : "current";
  }

  async setActiveSlot(slot: "current" | "next"): Promise<void> {
    await this.ctx.storage.put("__wprs_active_slot", slot);
  }

  async flushAndStop(): Promise<void> {
    if (this.ctx.container?.running) {
      await this.stop("SIGTERM").catch(() => {});
      await new Promise((resolve) => setTimeout(resolve, 2500));
      if (this.ctx.container?.running) {
        await this.destroy().catch(() => {});
        await new Promise((resolve) => setTimeout(resolve, 1500));
      }
    }
  }

  override async fetch(request: Request): Promise<Response> {
    if (!this.envSynced) {
      const current = await this.envDigest();
      const stored = await this.ctx.storage.get<string>("__wprs_env_hash_v4");
      if (stored !== current) {
        if (this.ctx.container?.running) {
          await this.stop("SIGTERM").catch(() => {});
          await new Promise((resolve) => setTimeout(resolve, 1000));
          if (this.ctx.container?.running) {
            await this.destroy().catch(() => {});
            await new Promise((resolve) => setTimeout(resolve, 2000));
          }
        }
        await this.ctx.storage.put("__wprs_env_hash_v4", current);
      }
      this.envSynced = true;
    }
    return super.fetch(request);
  }
}

export class WprsContainerNext extends WprsContainer {}

const STATIC_PREFIXES = [
  "/wp-includes/",
  "/wp-admin/css/",
  "/wp-admin/js/",
  "/wp-admin/images/",
  "/wp-admin/load-styles.php",
  "/wp-admin/load-scripts.php",
  "/wp-content/themes/",
  "/wp-content/plugins/",
  "/wp-content/uploads/",
  "/__wprs/bundle/",
];

function isStaticAsset(pathname: string): boolean {
  return STATIC_PREFIXES.some((p) => pathname.startsWith(p));
}

function isCacheablePublicPage(request: Request, url: URL): boolean {
  if (request.method !== "GET" && request.method !== "HEAD") return false;
  const p = url.pathname;
  if (
    p.startsWith("/wp-admin") ||
    p.startsWith("/wp-login.php") ||
    p.startsWith("/wp-cron.php") ||
    p.startsWith("/xmlrpc.php") ||
    p.startsWith("/__wprs/") ||
    url.searchParams.has("preview") ||
    url.searchParams.has("s")
  ) {
    return false;
  }
  const cookie = request.headers.get("cookie") ?? "";
  if (
    cookie.includes("wordpress_logged_in_") ||
    cookie.includes("comment_author_") ||
    cookie.includes("wp-postpass_")
  ) {
    return false;
  }
  return true;
}

// ---------------------------------------------------------------------------
// Edge page cache
//
// Anonymous pages are cached in each Cloudflare location for days, under a key
// that includes the site's content version. wprs reports its database write
// counter in `x-wprs-write-epoch`; when that changes, the Worker stores the new
// value in KV, and every location starts using new keys within ~30 s (the KV
// edge read cache). Visitors never wait for the container on a content change:
// a location without a copy for the new version serves its last copy (STALE)
// and refreshes it in the background.
// ---------------------------------------------------------------------------

const VERSION_KEY = "content-version";
const STALE_TTL_SECONDS = 30 * 24 * 60 * 60;
let lastVersionWritten = "";
const refreshing = new Set<string>();

async function contentVersion(env: Env): Promise<string | null> {
  if (!env.WPRS_EDGE) return null;
  try {
    // No version yet means the container has never reported a write epoch
    // (for example an image older than this Worker): keep the 60 s cache.
    return (await env.WPRS_EDGE.get(VERSION_KEY, { cacheTtl: 30 })) ?? null;
  } catch {
    return null;
  }
}

/** Record a newer content version reported by the container. */
function noteWriteEpoch(env: Env, ctx: ExecutionContext, response: Response, known: string | null) {
  const epoch = response.headers.get("x-wprs-write-epoch");
  if (!env.WPRS_EDGE || !epoch || epoch === known || epoch === lastVersionWritten) return;
  lastVersionWritten = epoch;
  ctx.waitUntil(env.WPRS_EDGE.put(VERSION_KEY, epoch).catch(() => {}));
}

function cacheKeyFor(url: URL, tag: string): Request {
  const key = new URL(url.toString());
  key.searchParams.set("__wprs_edge", tag);
  return new Request(key.toString(), { method: "GET" });
}

function withHeaders(response: Response, set: Record<string, string>, body?: BodyInit | null): Response {
  const h = new Headers(response.headers);
  h.delete("x-wprs-write-epoch");
  for (const [k, v] of Object.entries(set)) h.set(k, v);
  return new Response(body === undefined ? response.body : body, {
    status: response.status,
    statusText: response.statusText,
    headers: h,
  });
}

function stubForNamespace<T extends WprsContainer>(
  ns: DurableObjectNamespace<T>,
  env: Env,
) {
  const instanceName = env.WPRS_INSTANCE_NAME || "primary";
  const id = ns.idFromName(instanceName);
  return env.WPRS_LOCATION_HINT
    ? ns.get(id, { locationHint: env.WPRS_LOCATION_HINT as DurableObjectLocationHint })
    : getContainer(ns, instanceName);
}

async function containerFor(env: Env) {
  const primary = stubForNamespace(env.WPRS, env);
  if (!env.WPRS_NEXT) return primary;
  const slot = await primary.getActiveSlot();
  return slot === "next" ? stubForNamespace(env.WPRS_NEXT, env) : primary;
}

function timingSafeEquals(a: string, b: string): boolean {
  const enc = new TextEncoder();
  const ab = enc.encode(a);
  const bb = enc.encode(b);
  if (ab.length !== bb.length) return false;
  let diff = 0;
  for (let i = 0; i < ab.length; i++) diff |= ab[i] ^ bb[i];
  return diff === 0;
}

/** Forward a request to the wprs container and rewrite http:// origin links. */
async function fromContainer(request: Request, env: Env, url: URL): Promise<Response> {
  const headers = new Headers(request.headers);
  headers.set("X-Forwarded-Proto", url.protocol.replace(":", ""));
  headers.set("X-Forwarded-Host", url.host);
  // Let Cloudflare's edge handle Brotli/Gzip compression so the Worker can
  // inspect/upgrade any http:// origin links in text responses cleanly.
  headers.set("Accept-Encoding", "identity");
  const forwarded = new Request(request, { headers });
  const instanceName = env.WPRS_INSTANCE_NAME || "primary";
  const container = await containerFor(env);
  let response = await container.fetch(forwarded);
  if (
    response.status === 500 &&
    instanceName !== "primary" &&
    (request.method === "GET" || request.method === "HEAD")
  ) {
    const errBody = await response.clone().text();
    if (errBody.includes("Maximum number of running container instances exceeded")) {
      // When migrating regions on a max_instances=1 single-writer deployment,
      // gracefully SIGTERM the default "primary" container so Litestream
      // flushes WAL to R2 and releases the slot.
      await env.WPRS.get(env.WPRS.idFromName("primary"))
        .stop("SIGTERM")
        .catch(() => {});
      await new Promise((resolve) => setTimeout(resolve, 4000));
      response = await container.fetch(
        new Request(url.toString(), { method: request.method, headers }),
      );
    }
  }

  if (url.protocol !== "https:") return response;
  const httpOrigin = `http://${url.host}`;
  const httpsOrigin = `https://${url.host}`;
  const resHeaders = new Headers(response.headers);
  let headersChanged = false;
  const loc = resHeaders.get("location");
  if (loc && loc.startsWith(httpOrigin)) {
    resHeaders.set("location", `${httpsOrigin}${loc.slice(httpOrigin.length)}`);
    headersChanged = true;
  }
  const ct = (resHeaders.get("content-type") ?? "").toLowerCase();
  const isTextPayload =
    ct.startsWith("text/html") ||
    ct.startsWith("text/css") ||
    ct.startsWith("application/javascript") ||
    ct.startsWith("application/json") ||
    ct.startsWith("application/xml") ||
    ct.startsWith("application/rss+xml");
  if (isTextPayload && !resHeaders.has("content-encoding")) {
    const bodyText = await response.text();
    const upgraded = bodyText.includes(httpOrigin)
      ? bodyText.replaceAll(httpOrigin, httpsOrigin)
      : bodyText;
    resHeaders.delete("content-length");
    return new Response(upgraded, {
      status: response.status,
      statusText: response.statusText,
      headers: resHeaders,
    });
  }
  if (headersChanged) {
    return new Response(response.body, {
      status: response.status,
      statusText: response.statusText,
      headers: resHeaders,
    });
  }
  return response;
}

function edgeCacheable(response: Response): boolean {
  const cc = (response.headers.get("cache-control") ?? "").toLowerCase();
  return (
    response.status === 200 &&
    !response.headers.has("set-cookie") &&
    !cc.includes("no-store") &&
    !cc.includes("private")
  );
}

/**
 * Fetch a public page from the container and store it in this location's
 * cache under its content version and as the location's last copy.
 */
async function renderAndStore(
  request: Request,
  env: Env,
  ctx: ExecutionContext,
  url: URL,
  known: string | null,
): Promise<Response> {
  const response = await fromContainer(request, env, url);
  noteWriteEpoch(env, ctx, response, known);
  const clientCc = "public, max-age=0, must-revalidate";
  if (!edgeCacheable(response)) return withHeaders(response, {});
  const cache = caches.default;
  const body = await response.arrayBuffer();
  // Long-lived copies only when the container reports its write epoch;
  // otherwise nothing would ever invalidate them.
  const version = response.headers.get("x-wprs-write-epoch");
  const ttl = Number(env.WPRS_EDGE_TTL) > 0 ? Number(env.WPRS_EDGE_TTL) : 7 * 24 * 60 * 60;
  if (version && env.WPRS_EDGE) {
    ctx.waitUntil(
      Promise.all([
        cache.put(
          cacheKeyFor(url, `v:${version}`),
          withHeaders(response, { "Cache-Control": `public, max-age=${ttl}`, "X-WPRS-Edge-Cache": "HIT" }, body.slice(0)),
        ),
        cache.put(
          cacheKeyFor(url, "last"),
          withHeaders(response, { "Cache-Control": `public, max-age=${STALE_TTL_SECONDS}`, "X-WPRS-Edge-Cache": "STALE" }, body.slice(0)),
        ),
      ]).catch(() => {}),
    );
  } else {
    // No KV binding: short-lived cache, as before.
    ctx.waitUntil(
      cache
        .put(cacheKeyFor(url, "60s"), withHeaders(response, { "Cache-Control": "public, max-age=60" }, body.slice(0)))
        .catch(() => {}),
    );
  }
  return withHeaders(response, { "Cache-Control": clientCc, "X-WPRS-Edge-Cache": "MISS" }, body);
}

async function servePublicPage(request: Request, env: Env, ctx: ExecutionContext, url: URL): Promise<Response> {
  const cache = caches.default;
  const head = request.method === "HEAD";
  const version = await contentVersion(env);
  const fresh = await cache.match(cacheKeyFor(url, version !== null ? `v:${version}` : "60s"));
  if (fresh) return withHeaders(fresh, { "Cache-Control": "public, max-age=0, must-revalidate" }, head ? null : undefined);

  if (version !== null) {
    const stale = await cache.match(cacheKeyFor(url, "last"));
    if (stale) {
      // Serve the last copy now; refresh this location in the background.
      const key = url.toString();
      if (!refreshing.has(key)) {
        refreshing.add(key);
        const getRequest = new Request(request.url, { method: "GET", headers: request.headers });
        ctx.waitUntil(
          renderAndStore(getRequest, env, ctx, url, version)
            .catch(() => {})
            .finally(() => refreshing.delete(key)),
        );
      }
      return withHeaders(stale, { "Cache-Control": "public, max-age=0, must-revalidate" }, head ? null : undefined);
    }
  }
  const response = await renderAndStore(request, env, ctx, url, version);
  return head ? withHeaders(response, {}, null) : response;
}

async function serveStatic(request: Request, env: Env, ctx: ExecutionContext, url: URL): Promise<Response> {
  const cache = caches.default;
  const key = new Request(url.toString(), { method: "GET" });
  const hit = await cache.match(key);
  if (hit) {
    return withHeaders(hit, { "X-WPRS-Edge-Cache": "HIT" }, request.method === "HEAD" ? null : undefined);
  }
  const response = await fromContainer(request, env, url);
  noteWriteEpoch(env, ctx, response, await contentVersion(env));
  if (!edgeCacheable(response)) return withHeaders(response, {});
  const hasVersion = url.searchParams.has("ver") || url.pathname.startsWith("/__wprs/bundle/");
  const cc = hasVersion ? "public, max-age=31536000, immutable" : "public, max-age=86400";
  const body = await response.arrayBuffer();
  ctx.waitUntil(
    cache
      .put(key, withHeaders(response, { "Cache-Control": cc, "X-WPRS-Edge-Cache": "HIT" }, body.slice(0)))
      .catch(() => {}),
  );
  return withHeaders(response, { "Cache-Control": cc, "X-WPRS-Edge-Cache": "MISS" }, body);
}

export default {
  async fetch(request: Request, env: Env, ctx: ExecutionContext): Promise<Response> {
    const url = new URL(request.url);
    // Keep internal health metadata private (matches deploy/nginx.conf and deploy/Caddyfile).
    if (url.pathname === "/__wprs/health") {
      return new Response("Not Found", { status: 404 });
    }
    if (
      (request.method === "GET" || request.method === "HEAD") &&
      env.WPRS_STAGING_FEED_JSON &&
      (url.pathname === "/__wprs/staging-feed/stable.json" ||
        url.pathname === "/__wprs/staging-feed/beta.json")
    ) {
      return new Response(request.method === "HEAD" ? null : env.WPRS_STAGING_FEED_JSON, {
        status: 200,
        headers: {
          "Content-Type": "application/json; charset=UTF-8",
          "Cache-Control": "no-store",
        },
      });
    }
    if (
      request.method === "POST" &&
      url.pathname === "/__wprs/staging-deploy-hook" &&
      env.WPRS_NEXT &&
      env.WPRS_UPDATE_DEPLOY_HOOK_TOKEN
    ) {
      const auth = request.headers.get("authorization") ?? "";
      const expected = `Bearer ${env.WPRS_UPDATE_DEPLOY_HOOK_TOKEN}`;
      if (!timingSafeEquals(auth, expected)) {
        return new Response(JSON.stringify({ error: "unauthorized" }), {
          status: 401,
          headers: { "Content-Type": "application/json" },
        });
      }
      let targetVersion = "1.0.1";
      try {
        const body = (await request.json()) as { to?: string };
        if (body && typeof body.to === "string" && body.to.trim()) {
          targetVersion = body.to.trim();
        }
      } catch {
        // Default to 1.0.1 on empty/non-JSON body
      }
      const targetSlot: "current" | "next" = targetVersion === "1.0.0" ? "current" : "next";
      const primary = stubForNamespace(env.WPRS, env);
      const next = stubForNamespace(env.WPRS_NEXT, env);
      ctx.waitUntil(
        (async () => {
          // Wait briefly so the current container finishes returning the WP-Admin
          // progress page before Litestream flushes WAL to R2 and stops.
          await new Promise((resolve) => setTimeout(resolve, 1500));
          const currentSlot = await primary.getActiveSlot();
          if (currentSlot !== targetSlot) {
            const oldStub = currentSlot === "next" ? next : primary;
            await oldStub.flushAndStop();
            await primary.setActiveSlot(targetSlot);
          }
          const newStub = targetSlot === "next" ? next : primary;
          await newStub
            .fetch(new Request("http://localhost/__wprs/health", { method: "GET" }))
            .then((r) => r.body?.cancel())
            .catch(() => {});
        })(),
      );
      return new Response(
        JSON.stringify({ ok: true, rolling_out: targetVersion, slot: targetSlot }),
        {
          status: 202,
          headers: { "Content-Type": "application/json", "Cache-Control": "no-store" },
        },
      );
    }
    const readOnly = request.method === "GET" || request.method === "HEAD";
    if (readOnly && isStaticAsset(url.pathname)) return serveStatic(request, env, ctx, url);
    if (isCacheablePublicPage(request, url)) return servePublicPage(request, env, ctx, url);

    // Everything else (admin, logins, search, POSTs, logged-in visitors) goes
    // straight to the container; any write it makes bumps the content version.
    const response = await fromContainer(request, env, url);
    noteWriteEpoch(env, ctx, response, await contentVersion(env));
    return withHeaders(response, {});
  },

  /**
   * Cron Trigger (wrangler.jsonc `triggers.crons`): runs WP-Cron so scheduled
   * posts publish even when every visitor is served from the edge cache, and
   * keeps the container from sleeping. Anything cron publishes changes the
   * write epoch, which invalidates the edge cache.
   */
  async scheduled(_event: ScheduledController, env: Env, ctx: ExecutionContext): Promise<void> {
    const site = env.WPRS_SITE_URL;
    if (!site) return;
    const url = new URL("/wp-cron.php?doing_wp_cron", site);
    const response = await fromContainer(new Request(url.toString(), { method: "GET" }), env, url);
    noteWriteEpoch(env, ctx, response, await contentVersion(env));
    await response.body?.cancel();
  },
};
