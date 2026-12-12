# WordPress compatibility layer for PHP-WASM extensions

`sdk/php/wp-compat.php` is an opt-in adapter that runs a small, unmodified
WordPress plugin or classic theme as a WPRS drop-in extension inside the
sandboxed PHP 8.x WASI runtime (`php-cgi-8.2.6-slim.wasm`).

It is not a copy of WordPress. Each WordPress function it defines does one of
three things:

1. **Native host call.** It maps to a permission-checked `wprs_v1::host_call`
   operation (`get_option`, `apply_filters`, `enqueue_style`, `http_request`
   and others).
2. **Guest-local.** It runs inside the guest, ported from WordPress
   (`shortcode_atts`, `esc_html`, `sanitize_text_field`, `WP_Error`, template
   tags that read the host's template context).
3. **Explicitly unsupported.** It throws `WprsCompatUnsupported` with the
   reason and the alternative. Nothing is silently ignored, apart from the few
   "accepted, no effect" functions listed below.

Plain `WprsApp` / `WprsHost` code (see `writing-plugins.md`) keeps working. You
can mix it with compat code.

## Import a trusted extension

From a development site root, choose the matching pair of commands:

```sh
wprs create plugin my-plugin --wordpress ./my-plugin.zip
wprs package wp-content/plugins/my-plugin

wprs create theme my-theme --wordpress ./my-theme.zip
wprs package wp-content/themes/my-theme
```

Imports package as `<slug>-wprs.zip`; use `-o dist-name.zip` to choose a different
output path. Upload the resulting **WPRS** ZIP,
not the original archive. For a single PHP file pass `--wordpress ./plugin.php`
or `--wordpress ./functions.php` instead. Single-file themes use native MiniJinja
views plus the imported hooks. No guest code runs during source import.

The importer accepts one top-level plugin PHP file with a `Plugin Name:` header,
or a classic theme with `style.css` and `index.php`. It preserves PHP paths under
`original/`, indexes theme templates at import, and keeps static assets at the
extension root. Single-file imports use `hooks.php`. Reimport into a new directory
if the list of top-level PHP templates changes. The generated entry requires the
source at global scope, so top-level variables are visible to callbacks. The slug
is the one passed to `create`; review display metadata and permissions in the
resulting TOML before publishing. No broad options or SQL permission is granted.

Only small extensions are supported: 512 archive entries, 32 MiB input and
expanded ZIP limits, 64 PHP files and 4 MiB of PHP including the SDK and entry.
Unsupported file types, ambiguous entry points and unsafe paths are rejected.
Runtime PHP files are read-only. Static CSS, JS and images are not readable as
PHP files. Only use code and browser assets you trust.

The first build downloads a checksum-pinned PHP WASI executable with `curl`, or
uses the local executable specified by `WPRS_PHP_WASM`. No system PHP is needed.
The importer bundles the REST and post implementations as separate PHP files.
Ordinary callbacks skip parsing them until they need their classes or `get_posts()`.
When updating an older import by hand, copy `wprs.php`, `wp-compat.php`,
`wp-compat-rest.php`, and `wp-compat-posts.php` together from `sdk/php/`.
Repackaging alone does not replace the SDK already in your extension.
`wprs ext build <directory>` checks the generated manifest and shows registration
counts. ZIP staging checks the manifest again without running build commands.
This does **not** prove every callback or dependency works. Exercise the routes,
hooks and templates on a development site before enabling the package in production.

## How it runs

WPRS skips script interpreters during startup prewarming. Checking, installing
or activating a package can load its interpreter to validate registrations.
The runtime shares compiled interpreter code by digest and reuses immutable
script bytes. Each dispatch still gets a fresh WASM instance and PHP globals;
there is no PHP process, shared mutable interpreter, or persistent PHP state.
The entry file
loads the extension, which registers its hooks. Then `WprsCompat::run()`
freezes the registrations into a `WprsApp` manifest and either returns that
manifest or dispatches one handler.

- Each `add_action` / `add_filter` call becomes one manifest hook entry with the
  same hook, priority and order. On dispatch, the callback gets the host's
  arguments sliced to `$accepted_args`, as `WP_Hook::apply_filters()` does.
- For either extension kind, a named filter accepting exactly one argument
  can run in Rust at its original priority. This covers `strtoupper`,
  `strtolower` and `trim` on valid UTF-8 strings, plus the `__return_true`,
  `__return_false`, `__return_zero`, `__return_null`, `__return_empty_string`
  and `__return_empty_array` helpers. Other inputs to the string functions,
  closures and custom callbacks keep the WASM path. Keep top-level code for
  registration: a native filter does not rerun the PHP entry file.
- `do_action()` and `apply_filters()` call the host. The host runs every
  callback (core, Rust, other extensions, and this guest through a fresh
  dispatch).
- Callbacks on `rest_api_init` run locally while the manifest is built, so that
  `register_rest_route()` inside them works. They are not registered as host
  hooks.
- `register_activation_hook` / `register_deactivation_hook` map to the
  manifest `has_activate` / `has_deactivate` handlers.

## Supported

| Area | Functions | Notes |
| --- | --- | --- |
| Hooks | `add_action`, `add_filter`, `remove_action`, `remove_filter`, `remove_all_actions`, `remove_all_filters`, `has_action`, `has_filter`, `do_action`, `do_action_ref_array`, `apply_filters`, `apply_filters_ref_array`, `did_action`, `current_filter`, `current_action`, `doing_filter`, `doing_action`, `__return_*` | `has_*`, `remove_*` and `did_action` only see this extension's callbacks in the current process. `remove_*` works only while the extension loads. |
| Lifecycle | `register_activation_hook`, `register_deactivation_hook` | The callback gets `$network_wide = false`. |
| Shortcodes | `add_shortcode`, `remove_shortcode`, `shortcode_exists`, `shortcode_atts` | The callback gets `''` for `$atts` when there are no attributes, and `null` for empty content. |
| REST | `register_rest_route`, `WP_REST_Request`, `WP_REST_Response`, `WP_REST_Server` constants, `rest_ensure_response`, `rest_url`, `WP_Error`, `is_wp_error` | Regex routes with named groups (`(?P<id>\d+)`), several method definitions per route, `permission_callback` (401/403 `rest_forbidden`), argument `default`, `required`, `validate_callback` and `sanitize_callback`, response status and headers. |
| Options | `get_option`, `update_option`, `add_option`, `delete_option`, `get_transient`, `set_transient`, `delete_transient`, `is_serialized`, `maybe_unserialize` | See "Values" below. |
| Users | `get_current_user_id`, `is_user_logged_in`, `current_user_can($cap)`, `wp_create_nonce`, `wp_verify_nonce` | Primitive capabilities only. |
| URLs | `home_url`, `site_url`, `admin_url`, `plugins_url`, `plugin_dir_url`, `plugin_dir_path`, `plugin_basename`, `get_stylesheet_uri`, `get_stylesheet_directory(_uri)`, `get_template_directory(_uri)` | |
| Assets | `wp_register_script`, `wp_register_style`, `wp_enqueue_script`, `wp_enqueue_style`, `wp_localize_script` | `$ver` is appended as `?ver=`. `wp_localize_script` prints its `var` into `<head>`. |
| HTTP, mail | `wp_remote_request`, `wp_remote_get`, `wp_remote_post`, `wp_remote_head`, `wp_remote_retrieve_body`, `wp_remote_retrieve_response_code`, `wp_remote_retrieve_header(s)`, `wp_mail` | Gated by the extension's `http` / mail permissions. A denied request returns `WP_Error('http_request_failed')`. |
| Posts | `get_post`, `get_posts`, `WP_Post`, `wp_parse_args`, `wp_parse_str` | See "Posts" below. |
| Formatting | `esc_html`, `esc_attr`, `esc_textarea`, `esc_url`, `esc_url_raw`, `esc_js`, `absint`, `sanitize_key`, `sanitize_text_field`, `wp_json_encode` | |
| i18n | `__`, `_e`, `_x`, `_n`, `esc_html__`, `esc_attr__`, `esc_html_e`, `esc_attr_e` | Strings are returned untranslated. |
| Theme templates | `get_header`, `get_footer`, `get_sidebar`, `get_template_part` (with `$args`), `locate_template`, `load_template`, `wp_head`, `wp_footer`, `wp_body_open`, `body_class`, `get_body_class`, `language_attributes`, `bloginfo`, `get_bloginfo`, `wp_get_document_title`, `have_posts`, `the_post`, `rewind_posts`, `in_the_loop`, `the_ID`, `get_the_ID`, `the_title`, `get_the_title`, `the_title_attribute`, `the_content`, `get_the_content`, `the_excerpt`, `get_the_excerpt`, `the_permalink`, `get_permalink`, `get_post_type`, `the_date`, `get_the_date`, `is_home`, `is_singular`, `is_single`, `is_page`, `is_archive`, `is_search`, `is_404` | See "Themes". |
| Accepted, no effect | `add_theme_support`, `load_plugin_textdomain`, `load_theme_textdomain` | The host owns theme features and translations. |

### Themes

Every top-level `*.php` file in the theme directory becomes a manifest
`template_renderers` entry, except `functions`, `header*`, `footer*`,
`sidebar*`, `comments` and `searchform`. The host chooses the template through
the WordPress template hierarchy. The adapter loads the first existing file
among the chosen template, the hierarchy candidates and `index.php`.

The loop iterates the host context's `posts`, or `post` for singular views.
`the_post()` sets `global $post` to a `WP_Post`-shaped object (`ID`,
`post_title`, `post_content`, `post_name`, `post_type` and so on). The host
has already applied `the_title` and `the_content` when it built the context.
The template tags do not apply them again.

`get_header()`, `get_footer()` and `get_template_part()` fire their actions
(`get_header`, `get_template_part_{$slug}` and so on) through the host, as
WordPress does.

### Posts

`get_post()` and `get_posts()` are ports of the WordPress 7.1 functions over
the native `get_post` and `query_posts` host operations. They need no extra
permission. Both return `WP_Post` objects, and the theme loop's global `$post`
is a `WP_Post` too.

The host post row carries `ID`, `post_author`, `post_date`, `post_title`,
`post_content`, `post_excerpt`, `post_status`, `post_name` and `post_type`.
Reading any other `wp_posts` column (`post_parent`, `guid`, `menu_order`,
`post_modified`, `comment_count` and the like) throws; it never returns a
made-up default. A theme context row that lacks a column throws the same way.
Other property names read post meta as in WordPress (`$post->my_key` is
`get_post_meta($post->ID, 'my_key', true)`), and `$post->page_template` reads
`_wp_page_template`.

`get_post()` accepts a post ID, a `WP_Post`, a post object, or nothing (the
global `$post`). It supports `$output = OBJECT` and `$filter = 'raw'`. `ARRAY_A`
and `ARRAY_N` throw, because `WP_Post::to_array()` needs the post ancestors
and terms.

`get_posts()` keeps the WordPress defaults (5 published posts of type `post`,
newest first) and supports:

- one `post_type` (a string or a one-element array);
- one `post_status`, from the core statuses except `private` (default
  `publish`, or `inherit` for attachments);
- `numberposts` / `posts_per_page` from 1 to 200 (an empty value reads the
  `posts_per_page` option, as in WordPress), `offset` and `paged`;
- `orderby` `date` / `post_date` with `order` `DESC`;
- `fields` `ids`.

Anything else throws: `numberposts => -1` and `nopaging`, `order => 'ASC'`,
other `orderby` values, `post_type => 'any'`, several types or statuses,
`private` and `any` status, `include`, `exclude`, `category`, meta, taxonomy
and date queries, `post_parent`, `suppress_filters => false`,
`fields => 'id=>parent'`, and any other non-empty argument. `get_posts()` also
throws when the extension hooks `pre_get_posts`. Hooks on `pre_get_posts` in
other extensions do not run for these queries. `WP_Query` and `query_posts()`
stay unsupported.

### Values

Hook arguments and return values cross the host boundary as JSON. PHP objects
arrive as associative arrays, and references are not preserved
(`do_action_ref_array` passes copies).

Options are stored as strings on the host:

- Scalars are stored as strings. `true` is stored as `'1'` and `false` as `''`.
- Arrays and objects are stored as JSON.
- On read, JSON objects and arrays, and PHP-serialized strings, are decoded.
  Serialized strings are decoded with `allowed_classes => false`.
- As a result, a plain string option whose value is itself a JSON object or
  array reads back as an array.

## Explicitly unsupported

These throw `WprsCompatUnsupported`. A throw inside a dispatch becomes an
`{ok:false}` response, which the host logs. The rest of the extension keeps
working.

- **Registration after load.** `add_action`, `add_filter`, `remove_*`,
  `add_shortcode` and `register_rest_route` called from a hook callback that
  the host fires (for example shortcodes added inside an `init` callback). The
  host hook table is fixed by the manifest. Register at the top level, or in
  `rest_api_init` for routes.
- **Conditional registration.** `is_admin()` throws. The manifest is built
  outside any request, so registration cannot depend on the request.
- **Database and queries.** `$wpdb->*`, `WP_Query`, `query_posts`,
  `get_posts` arguments outside the subset in "Posts", multi-value
  `get_post_meta` and `update_post_meta`. The single value form
  `get_post_meta($id, 'key', true)` uses the native host. For other reads use
  `WprsHost::dbQuery()` with the `sql` permission.
- **Content model.** `register_post_type`, `register_taxonomy`, `add_rewrite_rule`.
- **Admin UI.** `add_menu_page`, `add_submenu_page`, `add_options_page`, the
  Settings API, `add_meta_box`. Use `WprsApp::addAdminPage()`.
- **Blocks and cron.** `register_block_type`, `wp_schedule_event`,
  `wp_schedule_single_event`.
- **Output processing.** `do_shortcode`, `wp_kses`, `wp_kses_post`,
  `wp_send_json`, `wp_add_inline_script`, `wp_add_inline_style`.
- **Theme features.** `wp_nav_menu`, `register_nav_menus`, `dynamic_sidebar`,
  `register_sidebar`, `comments_template`, `is_front_page`.
- **Other limits.** Core script and style handles with no source (such as
  `jquery`), `current_user_can()` with object arguments, and `wp_mail()`
  attachments.

Any other WordPress function is undefined, and PHP reports a fatal error for
the dispatch.

## Testing

```
php sdk/php/tests/run.php
```

The tests load an unmodified sample plugin and a sample classic theme
(`sdk/php/tests/fixtures/`) through the adapter. A stand-in host re-dispatches
hooks into the guest the way the WPRS host does. The tests need PHP 8.1 or
later, and pass on 8.1, 8.2 and 8.4. A PHP notice or warning counts as a
failure.

For an end-to-end check without system PHP, run from the project root:

```sh
cargo build -p wprs --bin wprs --no-default-features --features sqlite,cli --locked
WPRS_PHP_WASM=/path/to/php-cgi-8.2.6-slim.wasm python3 -B sdk/conformance/test_site.py target/debug/wprs
```

This creates a temporary SQLite site, imports and packages both fixtures, and
installs the contents of the resulting ZIPs. It signs in over loopback and
uses the actual admin links to activate the plugin and theme. It checks REST
post reads, title filtering, nested template parts, both rows under **Tools →
WASM Performance**, and the plugin deactivation callback. The server stops
and the temporary site is removed when the test exits.

### Concurrent requests

Append `--requests 256 --workers 16` to the Python command for a load test.
It sends anonymous loopback requests with the page cache disabled, in five
separate runs: default site, plugin only, plugin plus theme, REST with both
active, and theme only. Each run warms up once per client before timing.
The default site has the packages on disk but neither is active. The plugin-only
and combined cases render different themes and may invoke different hooks.

Pass `--page-cache` to repeat the same workload with page caching enabled.
The test checks the same post URL after plugin activation, theme switching and
plugin deactivation. REST clients use distinct query parameters in both modes.

Each workload reports completed requests per second and p50/p95/p99 wall
time in milliseconds, including connection setup and reading the full body.
Per-extension lines use dashboard counter deltas, including warmups, to show
WASM calls and cumulative dispatch milliseconds per request. Nested calls
overlap, so dispatch time is not the same as elapsed page time.
An unexpected status, missing or unexpected extension output, or a REST response
with another request's identifier fails the test. The script times warm traffic,
not interpreter compilation or server startup. Compare the same build profile,
worker count and machine load; debug-build numbers are not production estimates.

If you copied an earlier SDK into an existing project, update it and rebuild
before testing lifecycle callbacks. The host dispatches `activate` and
`deactivate`, not `__activate` and `__deactivate`.
