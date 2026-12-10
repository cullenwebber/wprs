# Updating WPRS

WPRS ships core, its first-party plugins (**Commerce**, **Secure Custom Fields / WPRS-CF**, and **WPRS Security**), and its bundled themes inside a single release binary. Bundled plugins start **inactive** on a fresh install until you activate them in **Plugins**. Because everything ships together, updating WPRS updates core and every bundled first-party plugin in one atomic step.

WPRS **never** contacts `wordpress.org`. Update checks and downloads use WPRS's own Ed25519-signed release feed (see [ADR 0020](adr/0020-built-in-updater.md)).

---

## How updates work

1. **Daily check:** Once a day (and whenever you click **Check again** on **Dashboard → Updates**), WPRS fetches the signed JSON manifest for your configured channel (`stable` by default), verifies its Ed25519 signature, expiration timestamp, and monotonic timestamp, and caches the result in the `wprs_update_core` site transient.
2. **Notification:** When a newer release is available for your platform, WPRS shows a count bubble on **Dashboard → Updates** and an update notice at the top of `wp-admin`.
3. **Install:** When you click **Update to version X**, run `wprs update install`, or an automatic update triggers:
   - WPRS downloads the release bundle for your platform over HTTPS and verifies its exact byte size, SHA-256 digest, and Ed25519 artifact signature.
   - WPRS unpacks the bundle to a staging directory and checks that the new binary reports the expected version.
   - WPRS backs up your database before modifying anything:
     - **SQLite:** online backup via `VACUUM INTO` saved beside your database file.
     - **MySQL / MariaDB:** SQL dump saved under `wp-content/upgrade/wprs/backups/` via `wprs wp db export`.
     - **PostgreSQL / other engines:** back up the database yourself first, then run `wprs update install --skip-backup`.
   - If the release includes `wprs_db_version` schema migrations, WPRS enables `.maintenance` mode (HTTP 503 with `Retry-After: 600`) during the upgrade.
   - WPRS preserves the previous binary as `wprs.previous` and previous core/bundled assets under `wp-content/upgrade/wprs/previous/`, then atomically swaps the new files into place. Your `wp-content/uploads`, `languages`, `database`, `cache`, custom drop-in plugins/themes (`wp-content/plugins/<slug>`, `wp-content/themes/<slug>`), and `wprs.toml` are never touched.
   - WPRS runs any pending `wprs_db_version` migrations with the new binary, starts the new server with zero-downtime listener handoff (or signals systemd to restart), and polls `/__wprs/health`.
   - **Automatic rollback on failure:** If migrations fail or `/__wprs/health` does not report healthy on the new version before `health_timeout_secs` (default 60 s), WPRS stops the new process, restores `wprs.previous` and the previous assets, restores the database backup if the schema changed, ensures the old version is serving again, and displays a clear error notice in `wp-admin` (with full details in `wp-content/upgrade/wprs/update.log`).

---

## Updating from wp-admin

- **Single site:** Go to **Dashboard → Updates** (`wp-admin/update-core.php`) as an administrator (`update_core` capability) and click **Update to version X**. The page streams live progress until the new version answers `/__wprs/health`, then reloads.
- **Multisite:** Only Network Administrators can install updates, from **My Sites → Network Admin → Updates** (`wp-admin/network/update-core.php`).

---

## Updating from the CLI

```bash
# Check whether a newer signed release is available
wprs update check --config /srv/wprs/wprs.toml --root /srv/wprs

# Install the latest release on your configured channel
wprs update install --config /srv/wprs/wprs.toml --root /srv/wprs

# Install a specific newer version (downgrades are refused)
wprs update install --version 1.2.0 --config /srv/wprs/wprs.toml --root /srv/wprs

# Install after taking your own external database backup
wprs update install --skip-backup --config /srv/wprs/wprs.toml --root /srv/wprs
```

`--config` defaults to `wprs.toml` and `--root` defaults to `.` in the current working directory.

---

## Configuration (`wprs.toml`)

Add an `[updates]` section to `wprs.toml` to customize update behavior:

```toml
[updates]
# Default feed for official release builds:
# feed = "https://github.com/cullenwebber/wprs/releases/download/updates/{channel}.json"

# Release channel: "stable" (default) or "beta"
channel = "stable"

# Automatic updates:
#   "minor" (default) — maintenance and security releases on the current x.y line
#   "all"             — all new releases on the configured channel
#   "off"             — check only; never install automatically
auto = "minor"

# Update mode:
#   "self" (default)  — replace binary & assets in place when writable
#   "managed"         — show available updates, never swap files on disk
mode = "self"

# Seconds to wait for /__wprs/health after restarting (default 60)
health_timeout_secs = 60
```

### Turning automatic updates off

Set `auto = "off"` under `[updates]` in `wprs.toml` and restart WPRS. You will still see update notifications and can update manually from **Dashboard → Updates** or `wprs update install`.

To disable update checks completely (zero outbound update requests), set `feed = "off"` (or `feed = ""`) under `[updates]`.

You can also switch between maintenance/security-only (`minor`) and all releases (`all`) directly from the link on **Dashboard → Updates** unless `auto = "off"` is locked in `wprs.toml`.

---

## Rolling back an update

If you notice a problem after an update succeeds, roll back to the previous version at any time:

```bash
wprs update rollback --config /srv/wprs/wprs.toml --root /srv/wprs
```

- WPRS restores `wprs.previous` and the previous asset folders, then restarts with the same health-check verification.
- If the rolled-back release changed `wprs_db_version`, WPRS automatically restores the pre-update database backup.
- To also restore the pre-update database backup even when the schema did not change, pass `--restore-database`:

```bash
wprs update rollback --restore-database --config /srv/wprs/wprs.toml --root /srv/wprs
```

> **Note:** `wprs update install --version <older>` deliberately refuses downgrades as a security protection. `wprs update rollback` is the only supported way to return to the previously installed version.

---

## Managed installs (Docker, Cloudflare Containers, Vercel, custom plugins)

WPRS automatically switches to **managed mode** whenever it detects any of the following:

- `[updates] mode = "managed"` in `wprs.toml`,
- running inside a container (`/.dockerenv` or `WPRS_CONTAINER=1`, including Docker, Vercel, and Cloudflare Containers),
- the `wprs` binary directory or `wp-admin/` / `wp-includes/` folders are read-only to the server user (such as `deploy/install.sh --managed-updates`),
- the binary is a local or custom-plugin build rather than an official release binary.

### 1-click WP-Admin updates on Vercel, Cloudflare Containers, and CI

Even in managed/container mode, you can enable the clickable **Update to version X** button right inside **Dashboard → Updates** by setting a deploy hook (no `wprs.toml` edit needed):

- **Vercel:** Create a Deploy Hook in **Project Settings → Git → Deploy Hooks** and add one environment variable:
  ```bash
  WPRS_UPDATE_DEPLOY_HOOK=https://api.vercel.com/v1/integrations/deploy/...
  ```
- **Cloudflare Containers (GitHub Actions):** Set two secrets pointing at your `deploy-cloudflare.yml` workflow:
  ```bash
  WPRS_UPDATE_DEPLOY_HOOK=https://api.github.com/repos/<owner>/<repo>/actions/workflows/deploy-cloudflare.yml/dispatches
  WPRS_UPDATE_DEPLOY_HOOK_TOKEN=<github-pat-with-actions-write>
  # Optional branch (defaults to "main"):
  WPRS_UPDATE_DEPLOY_HOOK_REF=main
  ```
- **Any other host (Railway, Render, Coolify, Fly, custom webhook):** Set `WPRS_UPDATE_DEPLOY_HOOK=https://...` (and optional `WPRS_UPDATE_DEPLOY_HOOK_TOKEN`). WPRS POSTs `{"event":"wprs_update","from":"...","to":"..."}` and automatically polls `/__wprs/health` until the new version comes online.

Without a deploy hook, **Dashboard → Updates** still notifies you when a newer release is available and tells you how to update (pulling the new container image, running `sudo wprs update install`, or running `wprs build --restart`).

### Persistent drop-in plugins & themes on ephemeral containers

Plugins and themes uploaded as `.zip` archives via **Plugins → Add New → Upload Plugin** or **Appearance → Themes → Add New → Upload Theme** are automatically persisted to the database (`{prefix}wprs_dropin_packages`) with SHA-256 verification. On container cold start (or across concurrent Vercel Fluid Compute replicas), WPRS hydrates them back into `wp-content/plugins/` and `wp-content/themes/` automatically with zero extra configuration.

---

## How releases are signed

Every release manifest and every platform archive is signed with an **Ed25519** key:

- **Compiled-in public key:** `crates/wprs-update/keys/release.pub` is embedded in every `wprs` binary.
- **Feed signature:** Covers the exact manifest JSON bytes (including channel, `generated_at`, and 14-day `expires_at` timestamp). Clients reject tampered, expired, or replayed manifests.
- **Artifact signature:** Each platform archive has an individual signature binding `(version, target_triple, sha256)` in addition to its SHA-256 digest and exact byte size.
- **Weekly signature refresh:** `.github/workflows/release.yml` runs a scheduled job every Monday to re-sign the rolling `updates` channel manifests before their 14-day expiry.

### Maintainer setup: GitHub Actions signing secret

The private signing key is never stored in the repository. To enable signed release feeds in GitHub Actions:

1. Generate (or reuse) a keypair outside the repository with `wprs-release keygen --out-dir ~/.wprs-release-keys` and commit **only** the public key (`release.pub`) to `crates/wprs-update/keys/release.pub`.
2. Add the single-line base64 seed from `~/.wprs-release-keys/release.key` (the non-comment line) as a repository Actions secret named **`WPRS_RELEASE_SIGNING_KEY`** in GitHub (**Settings → Secrets and variables → Actions → New repository secret**).
3. Tag a release (`git tag v1.0.1 && git push origin v1.0.1`) or run the **Release** workflow manually; CI builds all platform bundles, signs `stable.json` / `beta.json`, verifies them against `crates/wprs-update/keys/release.pub`, and publishes them to both the versioned release and the rolling `updates` release.
