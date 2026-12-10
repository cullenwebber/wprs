# SCF parity harness

Every SCF port in `wprs-cf` is checked against the real Secure Custom Fields
6.9.10 plugin running in PHP WordPress 7.1.4 (the wprs pin).

## Reference site (once per machine)

- SCF 6.9.10: `~/developer/scf-ref/secure-custom-fields` (unzipped from
  `https://downloads.wordpress.org/plugin/secure-custom-fields.6.9.10.zip`).
- Site: `~/developer/scf-ref/site`, a copy of the pinned WordPress
  (`reference/wordpress` of the main checkout) with SCF in
  `wp-content/plugins/secure-custom-fields`, MySQL database `scf_php_ref`
  (user `scf_ref`) on the harness MySQL at 127.0.0.1:3307, admin
  `admin` / `admin1234`. `~/developer/scf-ref/install.php <site>` installs WP
  and activates SCF.
- Serve it for HTTP checks:
  `cd ~/developer/scf-ref/site && php -S 127.0.0.1:8093 router.php`.
  The call harness does not need the server; it runs PHP from the CLI.

## Call cases (the main check)

A case is `parity/cases/<area>/<name>.json`:

```json
{"id": "core/values-post", "user": 1, "steps": [
  {"call": "acf_update_field_group", "args": [{"key": "group_x", "title": "X"}], "as": "g"},
  {"call": "acf_update_field", "args": [{"key": "field_x", "name": "x", "parent": "@g.ID"}]},
  {"call": "type:text->validate_value", "args": [true, "abc", {"maxlength": 2}, "x"]},
  {"call": "get_field", "args": ["x", 1], "record": false}
], "snapshot_options": ["my_prefix_"]}
```

- `call` is a PHP function, `type:<field type>-><method>` (a method on
  `acf_get_field_type()`), or `Class::method`. `args` are JSON; `"@name"` and
  `"@name.key"` refer to an earlier step's result bound with `"as"`.
- `user` is the current user (default 1, the administrator; 0 is logged out).

`python3 parity/tools/record.py [id-prefix]` runs each case in the PHP site
(`php/run-case.php`) inside a rolled-back transaction after resetting the
AUTO_INCREMENT counters, so IDs are stable, and writes
`parity/golden/<same path>`: each step's `serialize()`d return value and
echoed output, plus a snapshot of new posts, changed posts (content hash),
new post/term/user/comment meta, new terms and `options_*` /
`_options_*` (plus `snapshot_options` prefixes) options.
`record.py --base` refreshes `fixtures/base.json`, the starting database.

`cargo test -p wprs-plugin-cf parity` (`SCF_CASE=<id prefix>` to narrow)
replays every case against the Rust port on a SQLite copy of the same base
database, with the runtime's own request context (`wprs_runtime::Ctx`) as
the host, and fails on any difference or on a host call that reached
unported core behaviour. Seeding converts the fixture's PHP-serialized
option and meta values to the SPEC §5.3 JSON form. A call needs an
entry in a `src/vectors/<area>.rs` table; each lane owns its own table file
and adds one line to `src/vectors/mod.rs::tables`.

Goldens are recorded, never edited. When PHP and Rust disagree, Rust is
wrong.

### Normalisation (the complete list)

1. **Stored form (SPEC §5.3).** wprs stores structured option and meta values
   as JSON where WordPress stores PHP serialization. A PHP-serialized string
   and a Rust string compare equal when the PHP side unserializes to an
   array/object that equals the Rust side decoded with wprs's stored-form
   reader. This applies to string leaves of return values and to
   `meta_value` / `option_value` snapshot columns; everything else is exact.
2. **Option row order** in the snapshot is sorted by name (it is the
   database collation's order, not SCF behaviour).
3. Dates and `guid` are not in the snapshot (they depend on the clock and the
   host name).

## HTTP checks

`python3 parity/tools/http_diff.py <requests.json> --php http://127.0.0.1:8093
--rust http://127.0.0.1:<wprs port>` sends the same requests to both and
diffs status and body (host name and nonces normalised; JSON keys listed in a
request's `ignore_keys` dropped). Use it for admin screens, AJAX and REST.

## Ledger

`python3 parity/tools/status_scan.py <lane> <rust paths>` writes
`parity/status/<lane>.json` from the lane's Rust files and the cases, then
`python3 parity/tools/ledger.py` renders `docs/scf-parity.md`
(`--check` fails when it is stale). `tools/ledger.py --extract <scf>`
refreshes `surface.json` from the SCF source.
