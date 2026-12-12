<?php
// Loads an unmodified WordPress plugin through the compat layer, the same way
// the generated WASM entry file does (plugin file required at global scope).
require __DIR__ . '/../wp-compat.php';
require __DIR__ . '/support.php';

$pluginFile = __DIR__ . '/fixtures/hello-plugin/hello-plugin.php';
WprsCompat::begin('plugin', $pluginFile);
require $pluginFile;
$host = new FakeHost(WprsCompat::app());
$m = $host->manifest;
T::eq(false, class_exists('WP_Post', false), 'manifest skips post implementation');
T::eq(false, class_exists('WP_REST_Request', false), 'route registration skips REST request implementation');

// Manifest.
T::eq('plugin', $m['kind'], 'manifest kind');
T::eq('hello-plugin', $m['slug'], 'slug from plugin directory');
T::eq('Hello Compat', $m['name'], 'name from Plugin Name header');
T::eq('1.2.3', $m['version'], 'version from header');
T::eq(true, $m['has_activate'] ?? false, 'activation hook in manifest');
T::eq(2, count($m['filters']), 'the_title x2 (removed callback dropped)');
T::eq([10, 20], array_column($m['filters'], 'priority'), 'filter priorities');
T::eq(['strtoupper'], array_column($m['filters'], 'php_builtin'), 'only the named built-in can bypass PHP');
T::eq(['wp_footer', 'hello_compat_ping'], array_column($m['actions'], 'hook'), 'actions (rest_api_init consumed at load)');
T::eq(['hello'], array_column($m['shortcodes'], 'tag'), 'shortcodes');
$routes = [];
foreach ($m['rest_routes'] as $r) {
    $routes[$r['namespace'] . $r['route']] = $r['methods'];
}
ksort($routes);
T::eq([
    'hello/v1/fail' => ['GET'],
    'hello/v1/greet' => ['GET'],
    'hello/v1/items' => ['GET', 'POST'],
], $routes, 'REST routes grouped by literal prefix with merged methods');
T::eq(false, json_encode($m) === false, 'manifest is JSON-encodable');
T::eq(['one'], get_post_meta(7, 'labels', true), 'single post meta through host');
T::eq('', get_post_meta(7, 'missing', true), 'missing single post meta');
T::eq(false, get_post_meta(0, 'labels', true), 'invalid post id');

// Activation: add_option/update_option through host ops.
$host->dispatch('activate', []);
T::eq('sfx', $host->options['hello_compat_suffix'] ?? null, 'add_option on activation');
T::eq('{"count":3,"on":true}', $host->options['hello_compat_settings'] ?? null, 'array option stored as JSON string');
T::eq(['count' => 3, 'on' => true], get_option('hello_compat_settings'), 'array option round-trips');
T::eq(false, add_option('hello_compat_suffix', 'other'), 'add_option refuses existing option');
T::eq(false, update_option('hello_compat_suffix', 'sfx'), 'update_option unchanged returns false');
T::eq('dflt', get_option('missing_option', 'dflt'), 'get_option default');
$host->options['legacy'] = serialize(['a' => 1]);
T::eq(['a' => 1], get_option('legacy'), 'serialized option decodes');
T::eq(true, delete_option('legacy'), 'delete_option existing');
T::eq(false, delete_option('legacy'), 'delete_option missing');

// Filters: priority order, accepted_args, builtin callable.
T::eq('HELLO [SFX#42]', $host->applyFilters('the_title', 'Hello', [42]), 'the_title chain with accepted_args=2');
T::eq('HELLO [SFX#42]', apply_filters('the_title', 'Hello', 42), 'guest apply_filters goes through host');

// Actions: accepted_args=0, nested do_action, current_action, did_action.
$host->doAction('wp_footer', ['ignored-arg']);
T::eq('from-footer:1:hello_compat_ping', $host->options['hello_compat_ping'] ?? null, 'nested action via host with args');
T::eq(1, did_action('wp_footer'), 'did_action counts guest dispatches');
T::eq(false, current_filter(), 'filter stack empty after dispatch');

// Shortcodes.
$sc = $host->handler('shortcodes', 'tag', 'hello');
T::eq('<span class="hello">Hello, &lt;b&gt;Bob&lt;/b&gt; inner</span>', $host->dispatch($sc, ['tag' => 'hello', 'attrs' => ['name' => '<b>Bob</b>'], 'content' => 'inner']), 'shortcode with atts and content');
T::eq('<span>no-atts</span>', $host->dispatch($sc, ['tag' => 'hello', 'attrs' => [], 'content' => '']), 'shortcode with no atts gets empty string');

// REST.
$rest = function (string $prefix, array $req) use ($host) {
    $h = $host->handler('rest_routes', 'route', $prefix);
    $out = $host->dispatch($h, $req + ['query' => [], 'body' => '', 'json' => null, 'form' => null, 'content_type' => null, 'headers' => []]);
    return [$out['status'], json_decode($out['body'], true), (array)($out['headers'] ?? [])];
};
[$st, $body] = $rest('/v1/greet', ['method' => 'GET', 'route' => '/hello/v1/greet', 'query' => ['name' => " Ann\t<i>x</i> "]]);
T::eq([200, ['greeting' => 'Hello, Ann x']], [$st, $body], 'REST GET with sanitize_callback');
[$st, $body] = $rest('/v1/greet', ['method' => 'GET', 'route' => '/hello/v1/greet']);
T::eq([200, ['greeting' => 'Hello, World']], [$st, $body], 'REST arg default');
[$st, $body] = $rest('/v1/items', ['method' => 'GET', 'route' => '/hello/v1/items/77']);
T::eq([200, ['id' => 77, 'route' => '/hello/v1/items/77']], [$st, $body], 'REST URL regex param');
[$st, $body] = $rest('/v1/items', ['method' => 'GET', 'route' => '/hello/v1/items/abc']);
T::eq([404, 'rest_no_route'], [$st, $body['code']], 'REST regex mismatch 404');
[$st, $body] = $rest('/v1/items', ['method' => 'POST', 'route' => '/hello/v1/items/5', 'json' => ['title' => 'T']]);
T::eq([401, 'rest_forbidden'], [$st, $body['code']], 'REST permission denied logged-out 401');
$host->currentUser = ['id' => 9];
[$st, $body] = $rest('/v1/items', ['method' => 'POST', 'route' => '/hello/v1/items/5', 'json' => ['title' => 'T']]);
T::eq([403, 'rest_forbidden'], [$st, $body['code']], 'REST permission denied logged-in 403');
$host->caps = ['edit_posts'];
[$st, $body, $hdrs] = $rest('/v1/items', ['method' => 'POST', 'route' => '/hello/v1/items/5', 'json' => ['title' => 'T']]);
T::eq([201, ['saved' => 'T'], ['X-Hello' => 'yes']], [$st, $body, $hdrs], 'REST POST WP_REST_Response status+headers');
[$st, $body] = $rest('/v1/items', ['method' => 'POST', 'route' => '/hello/v1/items/5', 'json' => ['count' => 1]]);
T::eq([400, 'rest_missing_callback_param'], [$st, $body['code']], 'REST required param');
[$st, $body] = $rest('/v1/items', ['method' => 'POST', 'route' => '/hello/v1/items/5', 'form' => ['title' => 'F', 'count' => 'x']]);
T::eq([400, 'rest_invalid_param'], [$st, $body['code']], 'REST validate_callback');
[$st, $body] = $rest('/v1/items', ['method' => 'DELETE', 'route' => '/hello/v1/items/5']);
T::eq(404, $st, 'REST method without handler');
[$st, $body] = $rest('/v1/fail', ['method' => 'GET', 'route' => '/hello/v1/fail']);
T::eq([418, 'hello_nope', 'Nope.'], [$st, $body['code'], $body['message']], 'REST WP_Error status');
T::eq(true, class_exists('WP_REST_Request', false), 'REST dispatch loads request implementation');
T::eq(false, class_exists('WP_Post', false), 'REST dispatch without posts skips post implementation');

// Native host mappings.
$host->httpResponse = ['status' => 200, 'headers' => ['Content-Type' => 'text/plain'], 'body' => 'pong'];
$res = wp_remote_post('https://api.example.test/x', ['body' => ['a' => 'b'], 'timeout' => 2]);
T::eq(['pong', 200, 'text/plain'], [wp_remote_retrieve_body($res), wp_remote_retrieve_response_code($res), wp_remote_retrieve_header($res, 'content-type')], 'wp_remote_post maps to http_request');
$last = $host->callsOf('http_request')[0];
T::eq(['POST', 'a=b', 2000], [$last['method'], $last['body'], $last['timeout_ms']], 'http_request payload');
$host->httpResponse = null;
T::ok(is_wp_error(wp_remote_get('https://denied.test')), 'denied http_request becomes WP_Error');
T::eq(1, wp_verify_nonce(wp_create_nonce('save'), 'save'), 'nonce round trip');
T::eq(false, wp_verify_nonce('bad', 'save'), 'bad nonce');
T::eq('https://example.test/wp-content/plugins/hello-plugin/js/app.js', plugins_url('js/app.js', $pluginFile), 'plugins_url');
T::eq('https://example.test/wp-json/hello/v1/greet', rest_url('hello/v1/greet'), 'rest_url');
wp_register_script('hello-js', plugins_url('js/app.js', $pluginFile), ['jquery'], '1.0', ['in_footer' => true]);
wp_enqueue_script('hello-js');
$enq = $host->callsOf('enqueue_script')[0];
T::eq(['hello-js', 'https://example.test/wp-content/plugins/hello-plugin/js/app.js?ver=1.0', ['jquery'], true], [$enq['handle'], $enq['src'], $enq['deps'], $enq['in_footer']], 'wp_enqueue_script registered handle');
T::eq(true, wp_mail('a@example.test, b@example.test', 'S', 'M'), 'wp_mail maps to mail_send');
T::eq(['a@example.test', 'b@example.test'], $host->callsOf('mail_send')[0]['to'], 'wp_mail recipients');

// Pure helpers.
T::eq('a &amp; b &lt;c&gt; &quot;d&quot; &#039;e&#039; &amp;', esc_html('a & b <c> "d" \'e\' &amp;'), 'esc_html no double encode');
T::eq('https://x.test/?a=1&#038;b=2', esc_url('https://x.test/?a=1&b=2'), 'esc_url display');
T::eq('', esc_url('javascript:alert(1)'), 'esc_url rejects javascript:');
T::eq('mykey_1-2', sanitize_key('My Key_1-2!'), 'sanitize_key');
T::eq(5, absint('-5'), 'absint');
T::eq(10, has_filter('the_title', 'hello_compat_title'), 'has_filter priority');
T::eq(false, has_filter('the_title', 'hello_compat_never'), 'has_filter removed');

// Explicitly unsupported.
T::throws(WprsCompatUnsupported::class, fn () => add_action('init', '__return_true'), 'add_action after manifest is frozen', 'add_action');
T::throws(WprsCompatUnsupported::class, fn () => remove_filter('the_title', 'strtoupper', 20), 'remove_filter after freeze');
T::throws(WprsCompatUnsupported::class, fn () => is_admin(), 'is_admin unsupported', 'is_admin');
T::throws(WprsCompatUnsupported::class, fn () => $GLOBALS['wpdb']->get_results('SELECT 1'), '$wpdb unsupported', 'dbQuery');
T::throws(WprsCompatUnsupported::class, fn () => new WP_Query(['post_type' => 'post']), 'WP_Query unsupported');
T::throws(WprsCompatUnsupported::class, fn () => do_shortcode('[x]'), 'do_shortcode unsupported');
T::throws(WprsCompatUnsupported::class, fn () => current_user_can('edit_post', 5), 'meta caps unsupported');
T::throws(WprsCompatUnsupported::class, fn () => register_post_type('book'), 'register_post_type unsupported');

// A guest exception becomes an {ok:false} dispatch response, not a crash.
$resp = $host->app->handle(['handler' => 'nope', 'payload' => []]);
T::eq(false, $resp['ok'], 'unknown handler');

T::finish('plugin');
