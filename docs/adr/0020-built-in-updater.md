# 0020 Built-in signed updater and bundled first-party plugins

Status accepted, 2026-12-06

## Context

In WPRS (`wprs`), plugins and classic themes are Rust crates compiled directly into the server binary (`SPEC.md` §2.1, §9.5). While that eliminates the PHP runtime and delivers single-binary performance, it meant every core or first-party plugin update required a manual rebuild or manual tarball swap.

Meanwhile, `SPEC.md` §2.3 and §6.21 forbid any outbound request to `wordpress.org`, `api.wordpress.org`, `downloads.wordpress.org`, or `s.w.org`. Site owners still expect a simple, safe upgrade experience comparable to WordPress's one-click and automatic updates—without needing a Rust toolchain on their server.

This ADR overrides the defaults in `SPEC.md` §2.2 (line 70), §2.3 (line 76), §6.21 (line 436), and §9.7.

## Decision

Adopt a two-layer update architecture:

### Layer 1: Bundle first-party plugins and themes in official release binaries

Official release binaries built by `.github/workflows/release.yml` compile in core plus all first-party plugins and bundled themes—specifically Commerce (`wp-content/plugins/wprs-commerce`), Secure Custom Fields (`wp-content/plugins/wprs-cf`), WPRS Security (`wp-content/plugins/wprs-security`), and the bundled block and classic themes.

All bundled plugins start **inactive** on a fresh install (`active_plugins` is empty) and remain inert until explicitly activated by an administrator. Because core and first-party extensions live in one binary, updating core and first-party plugins is a single atomic operation: replacing the `wprs` release bundle (binary + static assets).

### Layer 2: Built-in signed binary updater

Official release builds (`WPRS_RELEASE_BUILD=1`) check WPRS's own signed release feed rather than `wordpress.org`:

- **Default feed URL:** `https://github.com/cullenwebber/wprs/releases/download/updates/{channel}.json`, where `{channel}` is `stable` (default) or `beta`.
- **Configuration (`wprs.toml` `[updates]`):**
  - `feed`: feed URL template (`{channel}` substituted), or `""` / `"off"` to disable update checks entirely. Non-release builds (development, harness, custom plugin builds) only check a feed when explicitly configured here, keeping differential parity tests and custom binaries completely unaffected.
  - `channel`: `"stable"` (default) or `"beta"`. The `stable` channel never offers prerelease versions.
  - `auto`: `"minor"` (default—maintenance and security releases on the running `x.y` line, matching WordPress's default core auto-updates), `"all"`, or `"off"`.
  - `mode`: `"self"` (default) or `"managed"`.
  - `health_timeout_secs`: seconds to wait for `/__wprs/health` after restart (default `60`, clamped to `5..=900`).

### Wire protocol and cryptographic signing

Each channel manifest is served as a JSON envelope (`format: "wprs-update-feed/1"`):

```json
{
  "format": "wprs-update-feed/1",
  "key_id": "<16-hex-char SHA-256 prefix of public key>",
  "payload": "<base64-encoded UTF-8 JSON bytes of Feed>",
  "signature": "<base64-encoded Ed25519 signature>"
}
```

Signing operates directly over the exact `payload` bytes prefixed with a domain separator (`b"wprs-update-feed-v1\0"`), avoiding JSON canonicalisation ambiguity.

The decoded `Feed` object contains:

- `channel` (`"stable"` or `"beta"`),
- `generated_at` and `expires_at` (Unix timestamps; default 14-day validity, refreshed weekly by CI),
- `releases` (up to 20 recent releases, newest first), each carrying `version`, `released_at`, `notes_url`, `min_db_version`, `db_version`, `security`, and a `target -> Artifact` map keyed by Rust target triple (e.g. `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `aarch64-apple-darwin`).

Each `Artifact` carries `url`, `sha256` (lowercase hex), `size` (bytes), and its own Ed25519 `signature` over:

```text
b"wprs-update-artifact-v1\0" || version || "\0" || target || "\0" || sha256
```

- **Key management:** Ed25519 via `ring` (already in the dependency tree; `#![forbid(unsafe_code)]`). The public key (`crates/wprs-update/keys/release.pub`) is compiled into `wprs`. The private signing key is never committed; `.github/workflows/release.yml` reads it from the GitHub Actions secret `WPRS_RELEASE_SIGNING_KEY` and invokes `wprs-release sign-feed` / `refresh-feed` / `verify-feed`.

### Threat model and mitigations

| Threat | Mitigation |
| --- | --- |
| Compromised CDN, mirror, or MITM alters feed or binary | Feed envelope and every per-platform artifact are verified against the compiled-in Ed25519 public key before unpacking. Bundle size, SHA-256, and `wprs update version` self-report must all match the signed manifest. Only `https://` URLs are accepted (loopback `http://` is permitted only for local testing). |
| Artifact swap across platforms or versions | Artifact signature cryptographically binds `(version, target, sha256)`. |
| Downgrade attack (serving an older vulnerable signed release) | `policy::select` strictly refuses any release with `version <= current`. Only an explicit operator `wprs update rollback` installs the previously running binary. |
| Feed replay or freeze attack (re-serving an old valid manifest) | Every feed carries a signed `generated_at` and `expires_at` (default 14 days; CI refreshes weekly). Clients reject expired feeds, feeds signed more than 300 s in the future, feeds for the wrong channel, and any feed with `generated_at < wprs_update_feed_seen` (monotonic high-water mark stored in site options). |
| SSRF or `wordpress.org` leakage | All public feed and bundle downloads use WPRS's safe HTTP client (`reject_unsafe_urls: true`), which validates resolved IPs on every redirect and unconditionally blocks `wordpress.org` / `w.org`. |
| Malicious tarball (path traversal, symlink escape) | `wprs_update::archive::unpack` rejects absolute paths, `..` segments, symlinks, hardlinks, device nodes, and oversized archives (> 1 GiB). |
| Privilege escalation in `wp-admin` | Update triggers, progress polling, and auto-update toggles require the `update_core` capability and valid WordPress nonces (`upgrade-core`, `core-major-auto-updates-nonce`). On multisite, only the Network Admin (`wp-admin/network/update-core.php`) can install updates. |
| Destructive self-replacement in containers or custom builds | `settings::resolve_mode` automatically falls back to `managed` mode when `mode = "managed"`, when the binary is not an official release build (`!RELEASE_BUILD`), when inside a container (`/.dockerenv` or `WPRS_CONTAINER`), or when the binary or asset directories are read-only to the server process. |

### Update, zero-downtime restart, and rollback lifecycle

An update runs in a detached child process (`wprs update install`) so it outlives the server it replaces, serialized by a PID lockfile under `wp-content/upgrade/wprs/lock`:

1. Fetch and verify the signed feed; select the target release (refusing downgrades) and verify `min_db_version <= current_db_version <= db_version`.
2. Download the platform tarball, verify exact byte length, SHA-256, and Ed25519 artifact signature, unpack into staging, and verify `<staged>/bin/wprs update version` equals the manifest version.
3. Back up the database before modifying any files:
   - **SQLite:** online backup via `VACUUM INTO` to a timestamped sibling file; restore uses SQLite's online backup API (`rusqlite::backup::Backup`), safe with open connections.
   - **MySQL / MariaDB:** dump via `wprs wp db export` (`mysqldump`) into `wp-content/upgrade/wprs/backups/`; restore via `wprs wp db import`.
   - **Other engines (e.g. PostgreSQL without local `pg_dump`):** refuse to proceed unless the operator takes an external backup and passes `--skip-backup`.
4. Enable WordPress-compatible `.maintenance` mode (`ABSPATH/.maintenance`, answered HTTP 503 with `Retry-After: 600` before the page cache; auto-expires after 10 minutes) whenever `wprs_db_version` migrations are required.
5. Preserve the current binary as `wprs.previous` and current core/bundled asset directories under `wp-content/upgrade/wprs/previous/`, then atomically rename the new asset folders and staged binary into place (never touching `wp-content/uploads`, `languages`, `database`, `cache`, or third-party plugins). Record the swap in `journal.json`.
6. Run pending `wprs_db_version` migrations via the new binary (`wprs update migrate`).
7. Restart without dropping traffic:
   - **Handoff mode (direct process):** bind listeners with `SO_REUSEPORT`. Spawn the new binary with `WPRS_HANDOFF=1` on the same listen address, poll `/__wprs/health` until HTTP 200 reports the new `version` and child `pid`, then `SIGTERM` the old server to drain in-flight requests cleanly (old server drops its PID file only if it still owns it).
   - **Supervisor mode (`INVOCATION_ID` / systemd):** send `SIGHUP` to the running server, which drains gracefully and exits with `EXIT_RESTART` (`75`) so systemd (`Restart=on-failure`) launches the new binary on disk; poll `/__wprs/health` for the new version and new `pid`.
   - **Standalone mode (no server running):** start the new binary on an ephemeral loopback port, verify `/__wprs/health`, then stop it.
8. **Automatic rollback on failure:** if migration or health verification fails within `health_timeout_secs`, stop the spawned child (if any), restore `wprs.previous` and previous asset folders, restore the database backup if `wprs_db_version` changed, ensure the previous version is serving again, clear `.maintenance`, and persist a `RolledBack` status so `wp-admin` shows a clear error notice and `update.log` records the details.
9. **Manual rollback:** `wprs update rollback [--restore-database]` restores `wprs.previous`, previous assets, and (automatically on schema change, or on request via `--restore-database`) the pre-update database backup, then performs the same health-checked restart.

### WordPress UI and CLI parity

- **Daily check:** the in-process scheduler runs a daily update check (retrying failed checks after 1 hour), caches the result in site transient `wprs_update_core`, and triggers an automatic install when allowed by `[updates] auto` and the Updates screen toggle (`auto_update_core_major`).
- **Admin UI:** when an update feed is active, `wp-admin` displays the Dashboard > Updates count bubble, the standard `update-nag` admin notice, and `update-core.php` (`network/update-core.php` on multisite) with `Check again`, `Update to version X`, live JSON progress polling (`?action=wprs-update-status`), and post-update / rollback outcome notices. In managed mode, the Updates screen displays the available version and explains that updates come from the container image, package, or rebuild.
- **CLI:** `wprs update check`, `wprs update install [--version X] [--skip-backup]`, and `wprs update rollback [--restore-database]`.

## Alternatives considered

1. **GitHub Releases API polling without cryptographic signatures:** rejected because compromise of a GitHub account, CDN, or TLS proxy could serve arbitrary executables, and API rate limits break unattended fleets.
2. **External updater sidecar daemon:** rejected to preserve WPRS's single-binary operational simplicity.
3. **Full TUF (The Update Framework) multi-role key hierarchy:** overkill for v1; single offline Ed25519 signing key + key-ID lookup list (`trusted_keys()`) supports clean key rotation later without changing the wire format.

## Consequences

- Site owners on VPS or bare-metal servers get one-click and automatic updates for core and all first-party plugins with zero Rust toolchain and automatic rollback on broken releases.
- Containerized and read-only deployments still receive update notifications without ever attempting a failing self-swap.
- Parity harness runs and developer builds have `RELEASE_BUILD = false` and no default feed, so existing differential tests see zero behavior change.

## Future work (out of scope)

- **Third-party Rust plugin build service:** compiling custom combinations of third-party Rust plugins remotely and signing per-site binaries.
- **WebAssembly (WASM) plugins:** sandboxed runtime-loadable plugins that can update independently of the core binary.
- **Multi-key rotation / threshold signing:** shipping rotated public keys in `trusted_keys()` or adopting a TUF root/targets split.
