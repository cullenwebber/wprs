# Contributing to WPRS (`wprs`)

Contributions, bug reports, and pull requests are welcome.

## Development Setup

Requirements:

- Stable Rust toolchain (`rustup`)
- SQLite works out of the box (bundled via `rusqlite`); MySQL 8.0+ or PostgreSQL 14+ are optional for live database testing.

```bash
git clone https://github.com/cullenwebber/wprs.git
cd wprs
cargo test --workspace
```

## Running Locally (SQLite)

```bash
cp deploy/wprs.toml.sqlite.example wprs.toml
cargo run -p wprs --bin wprs -- install --config wprs.toml \
  --url http://127.0.0.1:8080 --title "Dev Site" \
  --admin-user admin --admin-email admin@example.test
cargo run -p wprs --bin wprs -- serve --config wprs.toml --listen 127.0.0.1:8080
```

## Before Opening a Pull Request

Run formatting, lints, and tests:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

For database adapter changes, also run the end-to-end smoke suite:

```bash
cargo build -p wprs --bin wprs
python3 deploy/ci_db_e2e.py --binary target/debug/wprs --driver sqlite
```

To run the same suite against an empty PostgreSQL or MySQL database, pass `--driver postgres --postgres-url <url>` or `--driver mysql --mysql-url mysql://user:pass@127.0.0.1:3306/db`.

## Writing Plugins and Themes

See [docs/EXTENSIONS.md](docs/EXTENSIONS.md) for the `wprs-sdk` guide covering Rust plugins, classic themes, and block themes.
