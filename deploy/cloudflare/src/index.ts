import { Container, getContainer } from "@cloudflare/containers";

export interface Env {
  WPRS: DurableObjectNamespace<WprsContainer>;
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
}

export class WprsContainer extends Container<Env> {
  defaultPort = 8080;
  sleepAfter = "15m";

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
    };
  }
}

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

const EDGE_CACHE_REV = "wprs3";

export default {
  async fetch(request: Request, env: Env, ctx: ExecutionContext): Promise<Response> {
    const url = new URL(request.url);
    // Keep internal health metadata private (matches deploy/nginx.conf and deploy/Caddyfile).
    if (url.pathname === "/__wprs/health") {
      return new Response("Not Found", { status: 404 });
    }
    const cache = caches.default;
    const isStatic =
      (request.method === "GET" || request.method === "HEAD") &&
      isStaticAsset(url.pathname);
    const isPublicHtml = !isStatic && isCacheablePublicPage(request, url);
    const cacheUrl = new URL(url.toString());
    cacheUrl.searchParams.set("__wprs_edge_rev", EDGE_CACHE_REV);
    const cacheKey = new Request(cacheUrl.toString(), { method: "GET" });

    // Serve static assets and anonymous public pages straight from the nearest
    // Cloudflare edge PoP instead of crossing regions to the Durable Object container.
    if (isStatic || isPublicHtml) {
      const hit = await cache.match(cacheKey);
      if (hit) {
        const res = new Response(request.method === "HEAD" ? null : hit.body, hit);
        const h = new Headers(res.headers);
        h.set("X-WPRS-Edge-Cache", "HIT");
        return new Response(res.body, {
          status: res.status,
          statusText: res.statusText,
          headers: h,
        });
      }
    }

    const headers = new Headers(request.headers);
    headers.set("X-Forwarded-Proto", url.protocol.replace(":", ""));
    headers.set("X-Forwarded-Host", url.host);
    // Let Cloudflare's edge handle Brotli/Gzip compression so the Worker can
    // inspect/upgrade any http:// origin links in text responses cleanly.
    headers.set("Accept-Encoding", "identity");
    const forwarded = new Request(request, { headers });
    const instanceName = env.WPRS_INSTANCE_NAME || "primary";
    const id = env.WPRS.idFromName(instanceName);
    const container = env.WPRS_LOCATION_HINT
      ? env.WPRS.get(id, {
          locationHint: env.WPRS_LOCATION_HINT as DurableObjectLocationHint,
        })
      : getContainer(env.WPRS, instanceName);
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

    let finalResponse = response;
    if (url.protocol === "https:") {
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
        let bodyText = await response.text();
        if (bodyText.includes(httpOrigin)) {
          bodyText = bodyText.replaceAll(httpOrigin, httpsOrigin);
        }
        if (ct.startsWith("text/html")) {
          bodyText = bodyText
            .replaceAll("admin-bar.min.css?ver=7.1.4", `admin-bar.min.css?ver=7.1.4-${EDGE_CACHE_REV}`)
            .replaceAll("admin-bar.css?ver=7.1.4", `admin-bar.css?ver=7.1.4-${EDGE_CACHE_REV}`)
            .replaceAll("wprs-icon.svg", `wprs-icon.svg?v=${EDGE_CACHE_REV}`);
        }
        resHeaders.delete("content-length");
        finalResponse = new Response(bodyText, {
          status: response.status,
          statusText: response.statusText,
          headers: resHeaders,
        });
      } else if (headersChanged) {
        finalResponse = new Response(response.body, {
          status: response.status,
          statusText: response.statusText,
          headers: resHeaders,
        });
      }
    }

    // Populate Cloudflare edge cache for 200 static assets and anonymous public pages.
    const originCc = (finalResponse.headers.get("cache-control") ?? "").toLowerCase();
    const originAllowsEdgeCache =
      !originCc.includes("no-store") && !originCc.includes("private");
    if (
      request.method === "GET" &&
      finalResponse.status === 200 &&
      !finalResponse.headers.has("set-cookie") &&
      originAllowsEdgeCache &&
      (isStatic || isPublicHtml)
    ) {
      const edgeHeaders = new Headers(finalResponse.headers);
      const clientHeaders = new Headers(finalResponse.headers);
      if (isStatic) {
        const hasVersion = url.searchParams.has("ver") || url.pathname.startsWith("/__wprs/bundle/");
        const cc = hasVersion
          ? "public, max-age=31536000, immutable"
          : "public, max-age=86400";
        edgeHeaders.set("Cache-Control", cc);
        clientHeaders.set("Cache-Control", cc);
      } else {
        // Cloudflare caches.default requires max-age to store entries; browsers
        // still revalidate quickly while the nearest PoP serves cached HTML for 60s.
        edgeHeaders.set("Cache-Control", "public, max-age=60, s-maxage=60");
        clientHeaders.set("Cache-Control", "public, max-age=0, s-maxage=60, stale-while-revalidate=300");
      }
      edgeHeaders.set("X-WPRS-Edge-Cache", "MISS");
      clientHeaders.set("X-WPRS-Edge-Cache", "MISS");
      const toCache = new Response(finalResponse.clone().body, {
        status: finalResponse.status,
        statusText: finalResponse.statusText,
        headers: edgeHeaders,
      });
      ctx.waitUntil(cache.put(cacheKey, toCache));
      return new Response(finalResponse.body, {
        status: finalResponse.status,
        statusText: finalResponse.statusText,
        headers: clientHeaders,
      });
    }

    return finalResponse;
  },
};
