# Deploying WPRS (`wprs`)

WPRS (`wprs`) compiles a standalone native Rust CMS, block & classic themes, and Rust plugins into a **single native binary** paired with pure static web assets (`assets/`) and SQLite, PostgreSQL, or MySQL 8.0 / MariaDB.

> **Hosting note (SPEC §9.7):** `wprs` is a long-running HTTP server binary—not a folder of PHP files executed per request. It runs on any Linux VPS, dedicated server, macOS host, or container host (and uses ~48 MiB RAM with ~30 ms cold start), but **PHP-only shared hosting cannot run it**.

---

## Table of Contents

1. [Zero-Docker Linux VPS Install (`install.sh`)](#1-zero-docker-linux-vps-install-installsh)
2. [Building a Self-Contained Release Bundle (`dist.sh`)](#2-building-a-self-contained-release-bundle-distsh)
3. [One-Command Push Deploy over SSH (`deploy-vps.sh`)](#3-one-command-push-deploy-over-ssh-deploy-vpssh)
4. [Automatic HTTPS with Caddy or Nginx](#4-automatic-https-with-caddy-or-nginx)
5. [Docker & Docker Compose](#5-docker--docker-compose)
6. [Cloudflare CDN & Cloudflare Containers](#6-cloudflare-cdn--cloudflare-containers)
7. [Laravel Cloud (Native Rust + Serverless Postgres + Object Storage)](#7-laravel-cloud-native-rust--serverless-postgres--object-storage)
8. [WPRS Multisite Setup](#8-wprs-multisite-setup)
9. [Enabling Stock & Custom Plugins (`WPRS-CF`) and Themes](#9-enabling-stock--custom-plugins-wprs-cf-and-themes)
10. [Production Hardening (`wprs.toml` & `systemd`)](#10-production-hardening-wprstoml--systemd)
11. [Operations: Health Checks, Backups, Upgrades & Rollbacks](#11-operations-health-checks-backups-upgrades--rollbacks)

---

## 1. Zero-Docker Linux VPS Install (`install.sh`)

Works out of the box on Ubuntu, Debian, Rocky/AlmaLinux, Alpine, and macOS—no Rust toolchain and no Docker required on the server when installing from a prebuilt release tarball.

### Prerequisites on the VPS

- **MySQL 8.0+** or **MariaDB 10.6+**
- **Caddy** (recommended for automatic Let's Encrypt HTTPS) or **Nginx**
- `curl`, `tar`, `openssl`, and `sha256sum`

### Option A: Brand-New Blank Linux VPS (Zero Manual DB Setup)

Pass `--install-mariadb` to let `install.sh` automatically install & start MariaDB, generate a strong random database password (unless you pass `--db-pass`), create the UTF8MB4 database & user, write `/srv/wprs/wprs.toml` (`0600`), initialize WPRS, enable `systemd`, and configure Caddy auto-HTTPS in one command:

```bash
curl -fsSL https://raw.githubusercontent.com/cullenwebber/wprs/main/deploy/install.sh \
  | sudo bash -s -- \
      --domain example.com \
      --email you@example.com \
      --install-mariadb \
      --enable-caddy
```

### Option B: Bring Your Own MySQL 8.0+ / MariaDB 10.6+

#### Step 1: Create the MySQL Database & User

```sql
CREATE DATABASE wprs CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci;
CREATE USER 'wprs'@'127.0.0.1' IDENTIFIED BY 'CHANGE_ME_STRONG_DB_PASSWORD';
GRANT ALL PRIVILEGES ON wprs.* TO 'wprs'@'127.0.0.1';
FLUSH PRIVILEGES;
```

#### Step 2: Run the Installer

**From the latest GitHub Release (SHA-256 verified automatically):**

```bash
curl -fsSL https://raw.githubusercontent.com/cullenwebber/wprs/main/deploy/install.sh \
  | sudo bash -s -- \
      --domain example.com \
      --email you@example.com \
      --db-host 127.0.0.1 \
      --db-name wprs \
      --db-user wprs \
      --db-pass 'CHANGE_ME_STRONG_DB_PASSWORD' \
      --enable-caddy
```

**Or from a local tarball built with `deploy/dist.sh`:**

```bash
sudo ./deploy/install.sh \
  --tarball ./dist/wprs-0.1.0-linux-x86_64.tar.gz \
  --domain example.com \
  --email you@example.com \
  --db-pass 'CHANGE_ME_STRONG_DB_PASSWORD' \
  --enable-caddy
```

**Preview every step safely with `--dry-run`:**

```bash
./deploy/install.sh --dry-run --domain example.com --install-mariadb --enable-caddy
```

### What `install.sh` Does

1. Downloads (or reads) `wprs-<version>-<os>-<arch>.tar.gz` and verifies its SHA-256 checksum.
2. Creates the unprivileged `wprs` system user and group.
3. Installs `/usr/local/bin/wprs` (`0755`) and static web assets into `/srv/wprs/` (`wp-admin/`, `wp-includes/`, `wp-content/themes/`, `wp-content/plugins/`).
4. Creates writable runtime directories owned by `wprs:wprs`:
   - `/srv/wprs/wp-content/uploads`
   - `/srv/wprs/wp-content/languages`
   - `/srv/wprs/wp-content/cache`
   - `/var/log/wprs`
5. Generates a hardened `/srv/wprs/wprs.toml` (`0600`) with 8 cryptographically random 64-hex secrets (`openssl rand -hex 32`), `[cache] shared = true`, `page_cache = true`, and `[server] compression = true`.
6. Initializes the WPRS schema and initial admin account via `wprs install` (printing a generated 12-character password once unless `--admin-pass` was supplied).
7. Installs and enables the hardened `systemd` unit `/etc/systemd/system/wprs.service`, starts `wprs`, and checks `http://127.0.0.1:8080/__wprs/health`.
8. If `--enable-caddy` is set, writes `/etc/caddy/Caddyfile`, validates it, and reloads Caddy for automatic Let's Encrypt HTTPS.

---

## 2. Building a Self-Contained Release Bundle (`dist.sh`)

To build and package a self-contained zero-Docker tarball from source (for your own VPS, air-gapped server, or custom compiled Rust plugins):

```bash
# Build production binary (--no-default-features --locked) and package slim tarball
./deploy/dist.sh --slim
```

This creates:
- `dist/wprs-<version>-<os>-<arch>.tar.gz`
- `dist/wprs-<version>-<os>-<arch>.tar.gz.sha256`

### Useful `dist.sh` Flags

| Flag | Purpose |
| --- | --- |
| `--slim` | Removes `.map` files and unminified `.js`/`.css` files whenever a `.min.*` sibling exists (~43% smaller assets; keeps 100% of production assets). |
| `--binary <path>` | Packages an already-compiled `wprs` binary (skips `cargo build`). |
| `--no-build` | Reuses `target/[<target>/]release/wprs` without compiling. |
| `--target <triple>` | Cross-compile / tag a specific Rust target (`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `aarch64-apple-darwin`). |
| `--version <ver>` | Override the version string in the output filename. |
| `--out-dir <dir>` | Write artifacts to a custom directory (default: `./dist`). |
| `--dry-run` | Print the packaging plan without compiling or writing files. |

### Tarball Contents

```text
wprs-<version>-<os>-<arch>/
├── bin/wprs                      # Stripped production binary
├── assets/                       # Static runtime assets (wp-admin, wp-includes, wp-content)
├── deploy/
│   ├── Caddyfile
│   ├── install.sh
│   ├── nginx.conf
│   ├── wprs.service
│   └── wprs.toml.prod.example
├── wprs.toml.example
└── VERSION
```

---

## 3. One-Command Push Deploy over SSH (`deploy-vps.sh`)

Push directly from your development machine to a Linux VPS with **zero Docker** and **zero-downtime atomic swaps**:

```bash
# Build & package locally (slim by default) and deploy over SSH
./deploy/deploy-vps.sh user@my-server.com --domain example.com

# Or push a prebuilt Linux release tarball (ideal when deploying from macOS to Linux)
./deploy/deploy-vps.sh user@my-server.com \
  --tarball dist/wprs-0.1.0-linux-x86_64.tar.gz \
  --domain example.com

# Preview every local and remote step first
./deploy/deploy-vps.sh user@my-server.com --domain example.com --dry-run
```

### Zero-Downtime Upgrade Sequence

1. Uploads the tarball and `.sha256` file via `scp` to an isolated `/tmp/wprs-deploy.*` folder.
2. Verifies the SHA-256 checksum on the server before unpacking.
3. Stages the candidate binary at `/usr/local/bin/wprs.new` and runs:
   ```bash
   wprs.new restart --dry-run --pid-file /run/wprs/wprs.pid \
     --config /srv/wprs/wprs.toml --root /srv/wprs --listen 127.0.0.1:8080
   ```
   This starts the candidate binary on an ephemeral loopback port against your real `wprs.toml` and MySQL database and verifies `/__wprs/health`. If anything fails, the deploy aborts without touching the running site.
4. Atomically swaps static assets (`wp-admin/`, `wp-includes/`, `wp-content/themes/`, `wp-content/plugins/`) while **never touching** `/srv/wprs/wprs.toml`, `wp-content/uploads/`, `wp-content/languages/`, `wp-content/cache/`, or `/var/log/wprs/`.
5. Backs up `/usr/local/bin/wprs` to `/usr/local/bin/wprs.prev`, atomically moves `wprs.new` into place, and triggers `systemctl reload wprs` (or `wprs restart`).
6. Polls `http://127.0.0.1:8080/__wprs/health` for HTTP 200—and **automatically rolls back** to `wprs.prev` if the health check fails.

---

## 4. Automatic HTTPS with Caddy or Nginx

`wprs` listens on loopback (`127.0.0.1:8080`) behind a TLS reverse proxy.

### Caddy (Recommended — Automatic Let's Encrypt)

Copy [deploy/Caddyfile](../deploy/Caddyfile) to `/etc/caddy/Caddyfile`, replace `example.com` with your domain, and reload:

```bash
sudo cp deploy/Caddyfile /etc/caddy/Caddyfile
sudo sed -i 's/example.com/yourdomain.com/g' /etc/caddy/Caddyfile
sudo caddy validate --config /etc/caddy/Caddyfile
sudo systemctl enable --now caddy
sudo systemctl reload caddy
```

The template automatically:
- Obtains and renews Let's Encrypt TLS certificates
- Enables `zstd` and `gzip`
- Sets `Cache-Control: public, max-age=31536000, immutable` on static core/theme/plugin assets
- Blocks `/__wprs/health` from the public internet while still using it for internal upstream health checks
- Forwards `Host`, `X-Real-IP`, `X-Forwarded-For`, and `X-Forwarded-Proto`

### Nginx + Certbot

Copy [deploy/nginx.conf](../deploy/nginx.conf) to `/etc/nginx/sites-available/wprs.conf`, update `example.com` and certificate paths, enable, and reload:

```bash
sudo cp deploy/nginx.conf /etc/nginx/sites-available/wprs.conf
sudo ln -sf /etc/nginx/sites-available/wprs.conf /etc/nginx/sites-enabled/wprs.conf
sudo nginx -t && sudo systemctl reload nginx
```

Keep `client_max_body_size` in sync with `[server].max_body_bytes` in `wprs.toml` (both default to `16 MiB`).

---

## 5. Docker & Docker Compose

Docker is completely optional, and cleanly supported via [deploy/Dockerfile](../deploy/Dockerfile) and [deploy/docker-compose.yml](../deploy/docker-compose.yml).

```bash
# 1. Create your production wprs.toml from the template
cp deploy/wprs.toml.prod.example wprs.toml
# Edit wprs.toml: set database.host = "mysql", strong DB password, and 8 unique 64-hex salts

# 2. Set MySQL passwords in .env
cat > .env <<'EOF'
MYSQL_ROOT_PASSWORD=CHANGE_ME_ROOT_PASSWORD
MYSQL_DATABASE=wprs
MYSQL_USER=wprs
MYSQL_PASSWORD=CHANGE_ME_STRONG_DB_PASSWORD
EOF
chmod 600 .env wprs.toml

# 3. Build and start MySQL + wprs
docker compose -f deploy/docker-compose.yml up -d --build

# 4. Run initial WPRS install (first boot only)
docker compose -f deploy/docker-compose.yml exec wprs \
  wprs install --config /srv/wprs/wprs.toml \
  --url https://example.com \
  --title "My WPRS Site" \
  --admin-user admin \
  --admin-email you@example.com
```

The container runs as the unprivileged `wprs` user (UID 1000), exposes port `8080`, persists uploads/languages/cache/logs in named volumes, and includes a built-in `HEALTHCHECK` against `/__wprs/health`.

---

## 6. Cloudflare CDN & Cloudflare Containers

### Fronting a VPS with Cloudflare CDN

1. Point your DNS `A`/`AAAA` record to your VPS with **Proxy status: Proxied** (orange cloud).
2. Under **SSL/TLS**, set encryption mode to **Full (strict)** (with Caddy or Certbot on your origin).
3. Add a **Cache Rule** to cache static assets at the edge (`/wp-includes/*`, `/wp-content/themes/*`, `/wp-content/plugins/*`, `/wp-content/uploads/*`) while bypassing edge HTML caching whenever the request path starts with `/wp-admin`, `/wp-login.php`, `/wp-json`, or carries a `wordpress_logged_in_` or `comment_author_` cookie.
4. Keep `FORCE_SSL_ADMIN = true` and `WP_HOME` / `WP_SITEURL` set to `https://yourdomain.com` in `wprs.toml`.

### Deploying 100% on Cloudflare (Containers + SQLite + Litestream -> R2, Zero External DB)

The root [Dockerfile](../Dockerfile) bundles `wprs` + [Litestream](https://litestream.io/) (`v0.5.19`) in a Debian slim image listening on `0.0.0.0:${PORT:-8080}` with `GET /__wprs/health`. When `DATABASE_URL` is left unset and Cloudflare R2 credentials are provided, [deploy/entrypoint.sh](../deploy/entrypoint.sh) automatically:

1. Restores `site.sqlite` from `s3://<R2_BUCKET>/db/site.sqlite` on container wake (`litestream restore -if-replica-exists`).
2. Runs `wprs` against local embedded SQLite (microsecond SQL latency, full in-memory caching enabled) while Litestream continuously streams every WAL write to R2 (`sync-interval: 1s`) and flushes cleanly on container sleep/shutdown.
3. Mirrors all WPRS media uploads and generated thumbnails into the same R2 bucket.

A ready-to-deploy Cloudflare Containers project lives in [deploy/cloudflare/](../deploy/cloudflare/) (`package.json`, `wrangler.jsonc`, and `src/index.ts`, pinned to a single-writer Durable Object container):

```bash
# 1. Create one R2 bucket (stores both SQLite WAL backups and media uploads)
cd deploy/cloudflare
npm install
npx wrangler r2 bucket create wprs-site

# 2. Set your Cloudflare secrets (no external DB needed!)
npx wrangler secret put R2_BUCKET             # e.g. wprs-site
npx wrangler secret put CLOUDFLARE_ACCOUNT_ID # auto-builds https://<id>.r2.cloudflarestorage.com
npx wrangler secret put R2_ACCESS_KEY_ID      # R2 API token (Object Read & Write)
npx wrangler secret put R2_SECRET_ACCESS_KEY
# Optional: npx wrangler secret put WPRS_SECRET_SEED (auto-derived from platform secrets if unset)
# Optional: npx wrangler secret put R2_PUBLIC_URL (custom domain / r2.dev URL for direct media CDN redirects)

# 3. Deploy (or run the `Deploy to Cloudflare Containers` GitHub Actions workflow if you don't have local Docker)
npm run deploy
```

Want external PostgreSQL (Neon / Supabase) instead of Litestream + SQLite? Just set `DATABASE_URL` (`npx wrangler secret put DATABASE_URL`), and [deploy/entrypoint.sh](../deploy/entrypoint.sh) automatically switches to PostgreSQL and skips Litestream.

On first visit to an empty database, `wprs` serves the built-in web installer at `/wp-admin/install.php`. To skip the browser installer, also set `WPRS_SITE_URL`, `WPRS_ADMIN_EMAIL`, and `WPRS_ADMIN_PASSWORD` (and optional `WPRS_SITE_TITLE` / `WPRS_ADMIN_USER`) so `entrypoint.sh` runs `wprs install` automatically on first boot.

### Deploying to Vercel (Container Runtime + Neon Postgres + Vercel Blob)

The repository includes a root [Dockerfile](../Dockerfile), [.dockerignore](../.dockerignore), and [vercel.json](../vercel.json) (`{ "framework": "container" }`) ready for Vercel's Container Runtime on Fluid Compute:

1. Import the repository in Vercel (or click **Deploy with Vercel** in the README).
2. Attach **Neon Postgres** (`DATABASE_URL` / `POSTGRES_URL`) and **Vercel Blob** (`BLOB_READ_WRITE_TOKEN`) in the Storage tab (or during the Deploy button wizard). Auth salts are derived automatically from those secrets (`WPRS_SECRET_SEED` is optional).
3. In Vercel **Settings -> Functions -> Function Region**, pick the region closest to your Neon database (for example `syd1` for Neon `ap-southeast-2` or `iad1` for `us-east-1`) so Postgres queries stay under a few milliseconds.
4. Deploy. Open your Vercel URL to finish setup at `/wp-admin/install.php`, or set `WPRS_ADMIN_EMAIL` and `WPRS_ADMIN_PASSWORD` (the site URL is inferred automatically from `VERCEL_PROJECT_PRODUCTION_URL`) for zero-click first-boot install.

When `VERCEL=1` is detected, [deploy/entrypoint.sh](../deploy/entrypoint.sh) automatically selects `driver = "vercel_blob"` for uploads, enables `FORCE_SSL_ADMIN = true`, and disables process-local caching by default so multiple Fluid Compute replicas never serve stale writes to each other (override with `WPRS_CACHE_SHARED=true` / `WPRS_PAGE_CACHE=true` if desired).

### Database Backends (MySQL, SQLite, PostgreSQL / Neon)

`wprs` supports three database engines out of the box through `[database]` in `wprs.toml` (or `DATABASE_URL` / `POSTGRES_URL` / `WPRS_DATABASE_URL`):

- **MySQL 8.0+ / MariaDB 10.6+** (default): see [deploy/wprs.toml.prod.example](../deploy/wprs.toml.prod.example).
- **SQLite (single-file, zero external DB server)**: see [deploy/wprs.toml.sqlite.example](../deploy/wprs.toml.sqlite.example). Set `driver = "sqlite"` and `path = "wp-content/site.sqlite"`. Ideal for local development, small single-node sites, or embedded deploys.
- **PostgreSQL 14+ (Neon, Vercel Postgres, Supabase, RDS)**: see [deploy/wprs.toml.postgres.example](../deploy/wprs.toml.postgres.example). TLS (`rustls` + `webpki-roots`) is built in and enabled automatically for `sslmode=require` and managed hosts like `*.neon.tech` and `*.supabase.co`.

```toml
[database]
driver = "postgres"
url = "postgresql://neondb_owner:PASSWORD@ep-xxx.us-east-2.aws.neon.tech/neondb?sslmode=require"
prefix = "wp_"
```

### Remote Uploads Storage (S3, Cloudflare R2, Vercel Blob)

For stateless container deployments, configure `[storage]` so uploaded media and generated thumbnails mirror automatically to object storage, and `/wp-content/uploads/*` redirects to your public CDN URL (or proxies directly from private buckets):

```toml
[storage]
driver = "s3"                                              # "local", "s3", or "vercel_blob"
bucket = "my-wp-uploads"
region = "auto"                                            # "auto" for R2, or AWS region
endpoint = "https://<account-id>.r2.cloudflarestorage.com" # omit for AWS S3
public_url = "https://media.example.com"                   # optional CDN / R2 custom domain
```

Credentials can be passed via environment variables (`R2_ACCESS_KEY_ID`, `R2_SECRET_ACCESS_KEY`, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, or `BLOB_READ_WRITE_TOKEN` for `driver = "vercel_blob"`).

> **Multi-replica note:** Set `[cache] shared = true` and `page_cache = true` for single-writer replicas; if running multiple concurrent write replicas behind a load balancer, set `shared = false` and `page_cache = false` (or purge via your edge CDN) so replicas never serve stale writes to each other.

---

## 7. Laravel Cloud (Native Rust + Serverless Postgres + Object Storage)

Laravel Cloud natively detects and builds Rust repositories from `Cargo.toml` with cached Cargo dependencies—no `Dockerfile`, no `wprs.toml`, and **no custom build or start commands** required.

### 1. Connect the Repository & Attach Services

1. Create a new **Rust** application in Laravel Cloud pointing at your repository and keep Laravel Cloud's default build (`cargo build --release`) and start (`/var/www/bin/wprs`) commands.
   - *(Optional, for faster compiles & a smaller Postgres-only binary)* set the Build Command to:
     ```bash
     cargo build --release --no-default-features --features postgres --locked -p wprs --bin wprs
     ```
2. On the Laravel Cloud canvas, attach:
   - **Laravel Serverless Postgres** (or managed MySQL): `wprs` reads `DATABASE_URL` directly or automatically assembles one from `DB_CONNECTION`, `DB_HOST`, `DB_PORT`, `DB_DATABASE`, `DB_USERNAME`, `DB_PASSWORD`, and `DB_SSLMODE`.
   - **Laravel Object Storage** (S3-compatible): `wprs` automatically detects `AWS_BUCKET`, `AWS_ENDPOINT`, `AWS_URL`, `AWS_DEFAULT_REGION`, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, and `AWS_USE_PATH_STYLE_ENDPOINT` and stores all uploads & thumbnails in the bucket.
3. Click **Deploy**, then open your Laravel Cloud URL to finish the standard WordPress setup wizard at `/wp-admin/install.php`.

### What `wprs` Does Automatically on Laravel Cloud

When launched with no arguments (e.g. `/var/www/bin/wprs`) and `LARAVEL_CLOUD` / `PORT` / database env vars are present:

- Synthesizes a `0600` runtime config from your attached Postgres and Object Storage variables (deriving deterministic auth salts from `WPRS_SECRET_SEED` or `APP_KEY` + service credentials).
- Binds dual-stack `[::]:$PORT` (with automatic fallback to `0.0.0.0:$PORT`, overridable via `WPRS_LISTEN_HOST`) and handles `SIGTERM` graceful shutdown.
- Exposes `GET /up` (Laravel Cloud's default readiness/liveness probe) alongside `GET /__wprs/health`, returning `200 OK` both while awaiting `/wp-admin/install.php` and once installed.
- Enables `FORCE_SSL_ADMIN = true` and defaults process-local caches off so multi-replica instances never serve stale writes.

### Optional Environment Variables

| Variable | Purpose |
| --- | --- |
| `WPRS_SITE_URL` (or `APP_URL`) | Canonical HTTPS URL (e.g. `https://example.com`). |
| `WPRS_SECRET_SEED` | Explicit random seed for WordPress auth keys/salts (auto-derived from `APP_KEY` + attached service secrets if omitted). |
| `WPRS_ADMIN_EMAIL` & `WPRS_ADMIN_PASSWORD` | Runs zero-click first-boot install on an empty database (safe no-op once installed; optional `WPRS_SITE_TITLE` / `WPRS_ADMIN_USER`). |
| `WPRS_CACHE_SHARED` / `WPRS_PAGE_CACHE` | Default to `false` on `LARAVEL_CLOUD` for multi-replica safety; set both to `true` if pinned to a single replica. |

---

## 8. WPRS Multisite Setup

`wprs` supports both **subdirectory** (`/site-a/`) and **subdomain** (`site-a.example.com`) Multisite networks.

### Fresh Multisite Install

With `install.sh`:

```bash
# Subdirectory network
sudo ./deploy/install.sh --domain example.com --db-pass 'SECRET' --multisite --enable-caddy

# Subdomain network
sudo ./deploy/install.sh --domain example.com --db-pass 'SECRET' --multisite --subdomains --enable-caddy
```

Or manually via CLI:

```bash
wprs install \
  --config /srv/wprs/wprs.toml \
  --url https://example.com \
  --title "My Network" \
  --admin-user admin \
  --admin-email you@example.com \
  --multisite \
  --subdomains \
  --network-title "My Network Sites"
```

Ensure `[wordpress]` in `/srv/wprs/wprs.toml` includes:

```toml
[wordpress]
MULTISITE = true
SUBDOMAIN_INSTALL = true          # false for subdirectory networks
DOMAIN_CURRENT_SITE = "example.com"
PATH_CURRENT_SITE = "/"
SITE_ID_CURRENT_SITE = 1
BLOG_ID_CURRENT_SITE = 1
```

For **subdomain networks**, add a wildcard DNS record (`*.example.com`) pointing to your server and configure wildcard TLS in Caddy (with a DNS-01 provider plugin) or Nginx (`ssl_certificate` covering `*.example.com`).

---

## 9. Enabling Stock & Custom Plugins (`WPRS-CF`) and Themes

All plugins and classic themes in `wprs` are **compiled native Rust crates** registered via `wprs-sdk`—no PHP is ever executed at runtime.

### Bundled Stock Plugins

Every production `wprs` build ships with a compiled-in plugin under `wp-content/plugins/`:

- **WPRS Custom Fields (`WPRS-CF`)** (`wp-content/plugins/wprs-cf/`) — SCF/ACF-compatible Custom Fields with Block Bindings, Shortcodes, REST API, ACF JSON sync (`wprs-cf-json/` & `acf-json/`), and a `wp-admin` Field Group Builder.

Activate it in **wp-admin -> Plugins -> Installed Plugins**, or via the built-in WP-CLI compatible command:

```bash
wprs wp --config=/srv/wprs/wprs.toml --path=/srv/wprs plugin list
wprs wp --config=/srv/wprs/wprs.toml --path=/srv/wprs plugin activate wprs-cf
```

### Bundled Block & Classic Themes

- **Block Themes** (`wp-content/themes/twentytwentyfive`, `twentytwentyfour`, `twentytwentythree`) are always installed and ready in **Appearance -> Themes** and the **Site Editor**.
- **Classic Themes** (e.g., Twenty Twenty-One in `wp-content/themes/twentytwentyone`) are enabled by listing them in `wprs.toml`:

```toml
[themes]
installed = ["twentytwentyone"]
```

### Adding Your Own Rust Plugin or Theme

See [docs/EXTENSIONS.md](EXTENSIONS.md) for the complete guide to adding block themes, classic themes, and plugins under `wp-content/`.

```bash
wprs new theme my-theme
wprs new plugin my-plugin
# Wire into Cargo.toml, then rebuild & deploy:
./deploy/dist.sh --slim
./deploy/deploy-vps.sh user@my-server.com --domain example.com
```

---

## 10. Production Hardening (`wprs.toml` & `systemd`)

### Configuration (`deploy/wprs.toml.prod.example`)

- Keep `/srv/wprs/wprs.toml` owned by `wprs:wprs` with permissions `0600` (`chmod 600 /srv/wprs/wprs.toml`).
- Use 8 independent 256-bit secrets (`openssl rand -hex 32`) for `AUTH_KEY`, `SECURE_AUTH_KEY`, `LOGGED_IN_KEY`, `NONCE_KEY`, and the 4 `*_SALT` constants.
- Keep `DISALLOW_FILE_EDIT = true`, `DISALLOW_FILE_MODS = true`, `WP_DEBUG = false`, and `FORCE_SSL_ADMIN = true`.
- Enable production caching and compression:
  ```toml
  [cache]
  shared = true
  max_entries = 10000
  ttl_secs = 60
  page_cache = true
  page_cache_max_entries = 1000
  page_cache_ttl_secs = 60

  [server]
  max_body_bytes = 16777216
  request_timeout_secs = 120
  compression = true
  client_ip_header = "x-real-ip"   # the header your reverse proxy sets; "cf-connecting-ip" behind Cloudflare
  ```
- Configure `[mail]` with `transport = "smtp"` (with `tls = "starttls"` on port 587 or `tls = "tls"` on port 465) so password-reset and admin notification emails deliver reliably.

### `systemd` Sandboxing (`deploy/wprs.service`)

The bundled `wprs.service` runs `wprs` with strict kernel and filesystem isolation:
- `ProtectSystem=strict` & `ProtectHome=yes` — the entire filesystem is read-only to `wprs` except `ReadWritePaths=/srv/wprs/wp-content/uploads /srv/wprs/wp-content/languages /srv/wprs/wp-content/cache /var/log/wprs /run/wprs`.
- `NoNewPrivileges=yes`, `CapabilityBoundingSet=`, `AmbientCapabilities=`, `PrivateTmp=yes`, `PrivateDevices=yes`, `RestrictNamespaces=yes`, `LockPersonality=yes`.
- `KillSignal=SIGTERM` + `TimeoutStopSec=30` for graceful in-flight request draining.

---

## 11. Operations: Health Checks, Backups, Upgrades & Rollbacks

### Diagnostics & Health Check

```bash
# Check DB connectivity, schema version, permissions, themes, and extensions
sudo -u wprs wprs doctor --config /srv/wprs/wprs.toml --root /srv/wprs

# Loopback health endpoint
curl -fsS http://127.0.0.1:8080/__wprs/health

# Live service logs
journalctl -u wprs -f

# Built-in benchmark against your running instance
wprs bench --url http://127.0.0.1:8080 --paths /,/wp-json/wp/v2/posts
```

### Backups

Only three things hold site state:

1. **MySQL database:**
   ```bash
   mysqldump --single-transaction --quick --routines --triggers -u wprs -p wprs \
     | gzip > "backup-wprs-db-$(date +%F).sql.gz"
   ```
2. **Uploads & languages:**
   ```bash
   tar -czf "backup-wprs-content-$(date +%F).tar.gz" \
     -C /srv/wprs wp-content/uploads wp-content/languages
   ```
3. **Configuration (encrypt before off-site storage!):** `/srv/wprs/wprs.toml`.

### Upgrades & Manual Rollback

- **Upgrade from laptop:** `./deploy/deploy-vps.sh user@my-server.com --domain example.com`
- **Upgrade on server from a new tarball:**
  ```bash
  sudo ./deploy/install.sh --tarball ./wprs-0.2.0-linux-x86_64.tar.gz --skip-db-install
  sudo systemctl restart wprs
  ```
  (`install.sh` never overwrites an existing `wprs.toml` unless `--force-config` is passed.)
- **Manual rollback:** `deploy-vps.sh` automatically rolls back if `/__wprs/health` fails. If you need to roll back later, re-run `deploy-vps.sh --tarball <previous-tarball>` or restore your previous binary and run `sudo systemctl restart wprs`.
