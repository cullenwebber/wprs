<p align="center"><img src="docs/logo.png" width="440" alt="WPRS Logo"></p>

<p align="center">
  <strong>WordPress, reimplemented in Rust as a single standalone binary.</strong><br>
  No PHP. No PHP-FPM. Drop-in plugins &amp; themes in 12 languages.
</p>

## What's Included

- **WordPress 7.2 Core**: Full WP-Admin, Block Editor, Site Editor, Media Library, multisite, cron, RSS/Atom feeds, XML sitemaps, WXR import/export, and bundled themes (**Ipsum**, Twenty Twenty-Five, Twenty Twenty-Four, Twenty Twenty-Three, Twenty Twenty-One).
- **APIs & CLI**: 260+ REST API routes, Interactivity API 7.2, Application Passwords, 77 XML-RPC methods, and a built-in WP-CLI (`wprs wp`).
- **Flexible Storage**: Embedded SQLite (zero setup), MySQL/MariaDB, or PostgreSQL/Neon; media on local disk, S3/R2, or Vercel Blob.
- **Built-in Signed Self-Updater**: Ed25519-verified updates (`stable` / `beta`) with automatic backups, health-checked restarts, and rollback via **Dashboard → Updates** or `wprs update`.

## Plugins & Themes

### Built-in Native Plugins

Compiled directly into the binary — zero external dependencies, enable from **WP-Admin → Plugins**:

| Plugin | What it provides |
| --- | --- |
| **`wprs-commerce`** | WooCommerce-compatible store (SSR, Store API, REST v3, Stripe/Square/BTCPay/PayPal/BACS/COD, digital downloads, coupons, CSV import/export) |
| **`wprs-cf`** | Secure Custom Fields / ACF Pro parity (field groups, meta boxes, block bindings, shortcodes, local JSON, REST fields) |
| **`wprs-smtp`** | WP Mail SMTP parity (Cloudflare Email, Resend, SES, Postmark, Brevo, Mailgun, SendGrid, Gmail/M365 OAuth, failover, smart routing, encrypted secrets, email logs) |
| **`wprs-security`** | Custom login URL, XML-RPC toggle, user enumeration blocking, security headers, and IPv4/IPv6 brute-force lockouts |

### Write Plugins & Themes in 12 Languages

Build sandboxed WASM drop-in plugins and themes in **12 languages** — **TypeScript, JavaScript, Python, PHP 8.x, Ruby, Lua, Go, Rust, C#, C/C++, Zig, or AssemblyScript** — with full access to WordPress hooks, filters, REST routes, shortcodes, blocks, SCF, and Commerce:

```bash
# Create, live-reload, and package a plugin or theme in any of 12 languages
wprs create plugin my-plugin --lang ts
wprs create theme  my-theme  --lang ts   # omit --lang for a zero-code HTML/CSS theme

wprs dev     wp-content/plugins/my-plugin
wprs package wp-content/plugins/my-plugin
```

Standard WordPress **block themes** (`theme.json` + HTML templates/parts) also work out of the box, and packaged plugins/themes can be uploaded directly as ZIPs in WP-Admin.

Use `wprs dev <directory>` to rebuild on save and `wprs package <directory>` to make the upload ZIP. For existing PHP code, see [WordPress compatibility and limits](docs/php-compat.md). No PHP interpreter is required on the server.

- 👉 [**Writing Plugins Guide**](docs/writing-plugins.md)
- 👉 [**Writing Themes Guide**](docs/writing-themes.md)
- 👉 [**Extensions & `wp-content/` Reference**](docs/EXTENSIONS.md)

## Quick Start

Requires stable Rust. Uses embedded SQLite by default — no database server needed:

```bash
git clone https://github.com/cullenwebber/wprs.git
cd wprs
cargo build --release --locked -p wprs --bin wprs

cp deploy/wprs.toml.sqlite.example wprs.toml
./target/release/wprs install --config wprs.toml --url http://127.0.0.1:8080 \
  --title "My Site" --admin-user admin --admin-email you@example.test
./target/release/wprs serve --config wprs.toml --listen 127.0.0.1:8080
```

Open `http://127.0.0.1:8080/` or `http://127.0.0.1:8080/wp-admin/`.

<details>
<summary>Slimmer single-database builds</summary>

```bash
# Embedded SQLite + CLI only (no MySQL, Postgres, or XML-RPC)
cargo build --release --no-default-features --features sqlite,cli --locked -p wprs --bin wprs

# PostgreSQL only (smallest server binary)
cargo build --release --no-default-features --features postgres --locked -p wprs --bin wprs
```

</details>

## Benchmarks

Apple M1 Pro (10 cores, 16 GiB RAM), 10,000 posts, 50,000 comments, MySQL 8.0, Twenty Twenty-Five, 10 workers each (PHP 8.3.20 with OPcache + JIT). At 128 concurrent requests, `wprs` sustains **1,700+ dynamic pages/sec** or **120k+ cached pages/sec** in **64 MiB RAM** (10.7× less memory than PHP-FPM).

- **Uncached**: fresh MySQL queries and rendering on every request.
- **In-memory DB cache**: cached query results, fresh rendering on every request.
- **In-memory HTTP cache**: pre-rendered Brotli responses in RAM, invalidated automatically on writes.

![Dynamic rendering throughput: wprs vs PHP 8.3](docs/perf/charts/throughput-dynamic-vs-php.png)

![wprs in-memory HTTP cache throughput](docs/perf/charts/throughput-fullstack.png)

![Front page throughput and 99th-percentile latency at 128 concurrent requests](docs/perf/charts/scaling-and-latency.png)

<details>
<summary>Full 12-route benchmark numbers</summary>

| Route | SQL (uncached -> DB cache) | PHP 8.3 (10 concurrent, 1-req median) | `wprs` uncached (10 concurrent, 1-req median) | `wprs` in-memory DB cache (10 concurrent, 1-req median) | `wprs` in-memory HTTP cache |
| --- | ---: | ---: | ---: | ---: | ---: |
| Front page (`/`) | 15 -> 0 | 190.5/s (60.9 ms) | 798.4/s (9.5 ms) | 1,743/s (3.3 ms) | 155,943/s |
| Single post | 30 -> 0 | 182.8/s (67.3 ms) | 694.8/s (13.4 ms) | 1,661/s (3.1 ms) | 156,593/s |
| Category archive | 21 -> 0 | 196.8/s (52.2 ms) | 894.8/s (9.0 ms) | 1,591/s (3.5 ms) | 159,535/s |
| Search (`/?s=alpha`) | 21 -> 0 | 98.5/s (71.8 ms) | 173.9/s (39.4 ms) | 1,528/s (3.8 ms) | n/a |
| RSS 2.0 feed | 12 -> 0 | 320.7/s (26.4 ms) | 483.6/s (16.9 ms) | 2,830/s (2.7 ms) | 163,834/s |
| 404 page | 12 -> 0 | 242.3/s (40.1 ms) | 1,342/s (7.0 ms) | 2,232/s (2.2 ms) | n/a |
| REST `/wp/v2/posts` | 8 -> 0 | 322.2/s (34.1 ms) | 1,569/s (7.4 ms) | 5,720/s (1.1 ms) | 158,732/s |
| Login | 4 -> 0 | 694.8/s (9.0 ms) | 10,613/s (0.40 ms) | 44,055/s (0.10 ms) | n/a |
| Admin posts (`edit.php`) | 36 -> 0 | 40.2/s (188.5 ms) | 157.4/s (41.8 ms) | 803.3/s (7.5 ms) | n/a |
| Block editor (`post.php`) | 65 -> 0 | 44.6/s (109.2 ms) | 328.3/s (40.4 ms) | 2,365/s (2.9 ms) | n/a |
| Admin AJAX | 10 -> 0 | 893.9/s (7.3 ms) | 7,177/s (0.60 ms) | 68,227/s (0.07 ms) | n/a |
| Static JS (`jquery.min.js`) | 0 -> 0 | 34.4/s (0.53 ms) | 82,516/s (0.04 ms) | 133,461/s | 150,130/s |

- **Memory and startup**: 64.3 MiB peak RSS vs 686.1 MiB for 10 PHP workers (10.7x less RAM), 53 ms cold start.
- **CLI (single-request median)**: `option get` 8.4 ms vs 205 ms (23.4x faster); `post list` 15.8 ms vs 220 ms (15.0x faster).
- **Mixed reads + live writes (32 readers, REST updates every 80 ms)**: 66,053 req/s, 0.25 ms median, 4.62 ms p99, 0 errors, 0 stale reads.

</details>

## Deploy

### Linux VPS (one-line installer)

Installs `wprs`, `systemd`, and automatic HTTPS via Caddy (swap `--sqlite` for `--install-mariadb` or `--postgres-url`):

```bash
curl -fsSL https://raw.githubusercontent.com/cullenwebber/wprs/main/deploy/install.sh \
  | sudo bash -s -- --domain example.com --email you@example.com --sqlite --enable-caddy
```

### Vercel

Auto-provisions Neon Postgres and Vercel Blob with zero manual env vars:

[![Deploy with Vercel](https://vercel.com/button)](https://vercel.com/new/clone?repository-url=https%3A%2F%2Fgithub.com%2Fcullenwebber%2Fwprs&stores=%5B%7B%22type%22%3A%22blob%22%2C%22access%22%3A%22public%22%7D%2C%7B%22type%22%3A%22integration%22%2C%22integrationSlug%22%3A%22neon%22%2C%22productSlug%22%3A%22neon%22%2C%22protocol%22%3A%22storage%22%7D%5D)

### Cloudflare Containers

Runs on Cloudflare Containers with embedded SQLite replicated to R2 via Litestream and edge caching:

```bash
cd deploy/cloudflare && npm install
npx wrangler r2 bucket create wprs-site
# Set secrets: R2_BUCKET, CLOUDFLARE_ACCOUNT_ID, R2_ACCESS_KEY_ID, R2_SECRET_ACCESS_KEY
npm run deploy
```

### Laravel Cloud

Zero custom build commands, start commands, `Dockerfile`, or `wprs.toml`:

1. Connect the repo as a **Rust** app (keep the default build and `/var/www/bin/wprs` start command).
2. Attach **Laravel Serverless Postgres** and **Laravel Object Storage**.
3. Deploy and finish setup at `/wp-admin/install.php`.

See [Deployment](docs/DEPLOY.md) for full details (Docker, Caddy, Nginx, GitHub Actions deploys, multisite, and backups).

## Configuration

Settings live in [`wprs.toml`](deploy/wprs.toml.prod.example). For production, enable caching, compression, and admin script bundling:

```toml
[cache]
shared = true
page_cache = true

[server]
compression = true
bundle_admin_scripts = true
```

## Trade-offs

- **No legacy PHP-FPM runtime**: Legacy PHP plugins/themes that depend on direct WordPress PHP internals do not run natively. Use the built-in plugins, standard block themes, or write drop-in plugins/themes in any of the 12 supported WASM languages.
- **Standalone server**: `wprs` runs as a persistent HTTP server (VPS, Docker, Cloudflare, Vercel, Laravel Cloud), not on PHP-only shared hosting.

## Testing

Run the 12-suite live HTTP end-to-end test suite:

```bash
cargo build -p wprs --bin wprs
cargo test -p wprs-e2e --test e2e -- --nocapture
```

## Documentation

- [Writing Plugins (12 Languages)](docs/writing-plugins.md)
- [Writing Themes (12 Languages)](docs/writing-themes.md)
- [Extensions & `wp-content/` Layout](docs/EXTENSIONS.md)
- [Built-in Updates](docs/updates.md)
- [Deployment Guide](docs/DEPLOY.md)
- [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md)

## License

GPL-2.0-or-later. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
