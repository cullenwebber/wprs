# Security Policy

## Reporting a Vulnerability

If you discover a security vulnerability in WPRS (`wprs`), please do **not** open a public GitHub issue.

Instead, report it privately using GitHub Security Advisories for this repository (Security -> Advisories -> Report a vulnerability), or email the maintainer directly with:

- A clear description of the issue and affected component (for example `wprs-auth`, `wprs-rest`, `wprs-db`, or `wprs-media`).
- Minimal reproduction steps or a proof-of-concept request.
- Any suggested remediation.

We aim to acknowledge reports within 72 hours and publish a fix before public disclosure.

## Hardening Notes

- Keep `wprs.toml` readable only by the service user (`chmod 600`) and use 8 unique 64-hex authentication keys/salts (or a strong `WPRS_SECRET_SEED` on container hosts).
- Behind a reverse proxy, set `[server] client_ip_header` to the header that proxy sets (`"x-real-ip"` for the bundled nginx and Caddy configs, `"cf-connecting-ip"` behind Cloudflare). Login lockout and comment flood control key on the client address; without the setting, a client can name its own address in a header the proxy passes through.
- Never expose `/__wprs/health` publicly if you do not want health checks externally reachable (both [deploy/Caddyfile](deploy/Caddyfile) and [deploy/nginx.conf](deploy/nginx.conf) block it by default).
- When running SQLite, keep the database file outside `wp-content/uploads/` (for example `wp-content/database/site.sqlite`). `wprs` also blocks `.sqlite*`, `.db*`, `.toml`, and `.env` files from static asset serving.
