<?php
/**
 * WPRS WordPress compatibility adapter for PHP-in-WASM guests (opt-in).
 *
 * Lets a small, unmodified WordPress plugin or classic theme run as a WPRS
 * drop-in extension inside `php-cgi-8.x-slim.wasm`. Every WordPress function
 * defined here either maps to a native `wprs_v1::host_call` operation, runs
 * locally inside the guest, or throws `WprsCompatUnsupported` with a reason.
 * Nothing fails silently. See `docs/php-compat.md` for the full contract.
 *
 * Usage (the generated entry file; plugin code must load at global scope):
 *
 *     require __DIR__ . '/wp-compat.php';
 *     WprsCompat::begin('plugin', __DIR__ . '/my-plugin.php');
 *     require __DIR__ . '/my-plugin.php';
 *     WprsCompat::run();
 *
 * This file deliberately does not declare strict_types: WordPress code relies
 * on PHP's weak scalar coercion when it calls these functions.
 */

require_once __DIR__ . '/wprs.php';

if (!defined('ABSPATH')) {
    define('ABSPATH', '/wprs/');
}
if (!defined('WPINC')) {
    define('WPINC', 'wp-includes');
}
if (!defined('WPRS_COMPAT')) {
    define('WPRS_COMPAT', '0.1.0');
}

/** Thrown by every WordPress API this adapter does not support. */
final class WprsCompatUnsupported extends RuntimeException
{
}

final class WprsCompat
{
    public const VERSION = '0.1.0';

    private static string $kind = 'plugin';
    private static string $mainFile = '';
    private static string $baseDir = '';
    /** @var array<string, string> */
    private static array $headers = [];
    private static bool $frozen = false;
    private static ?WprsApp $app = null;

    /** @var list<array{type:string, hook:string, priority:int, fn:callable, accepted:int, id:string}|null> */
    private static array $hooks = [];
    /** @var array<string, callable> */
    private static array $shortcodes = [];
    /** @var list<array{ns:string, route:string, regex:string, defs:list<array<string, mixed>>}> */
    private static array $restRoutes = [];
    /** @var callable|null */
    private static $activate = null;
    /** @var callable|null */
    private static $deactivate = null;

    /** @var list<string> */
    private static array $filterStack = [];
    /** @var array<string, int> */
    private static array $didActions = [];
    /** @var array<string, array<string, mixed>> */
    private static array $registeredScripts = [];
    /** @var array<string, array<string, mixed>> */
    private static array $registeredStyles = [];

    /** @var array<string, mixed> Template context for the current theme render. */
    public static array $context = [];
    /** @var list<array<string, mixed>> */
    private static array $loopPosts = [];
    private static int $loopIndex = -1;
    /** @var array<string, bool> */
    private static array $loadedTemplates = [];

    /**
     * Start loading an extension. `$main` is the plugin's main PHP file, or the
     * theme's `style.css` (or directory) for themes.
     */
    public static function begin(string $kind, string $main): void
    {
        if ($kind !== 'plugin' && $kind !== 'theme') {
            throw new InvalidArgumentException("WprsCompat::begin: kind must be 'plugin' or 'theme', got '{$kind}'");
        }
        self::reset();
        self::$kind = $kind;
        if ($kind === 'theme' && is_dir($main)) {
            $main = rtrim($main, '/') . '/style.css';
        }
        self::$mainFile = $main;
        self::$baseDir = dirname($main);
        self::$headers = self::readHeaders($main, $kind);
    }

    /** Clear all registrations (used by `begin()` and by tests). */
    public static function reset(): void
    {
        self::$frozen = false;
        self::$app = null;
        self::$hooks = [];
        self::$shortcodes = [];
        self::$restRoutes = [];
        self::$activate = null;
        self::$deactivate = null;
        self::$filterStack = [];
        self::$didActions = [];
        self::$registeredScripts = [];
        self::$registeredStyles = [];
        self::$context = [];
        self::$loopPosts = [];
        self::$loopIndex = -1;
        self::$loadedTemplates = [];
        self::$headers = [];
    }

    /** Clear per-dispatch runtime state without dropping static hook/route registrations. */
    public static function resetDispatch(): void
    {
        self::$filterStack = [];
        self::$didActions = [];
        self::$context = [];
        self::$loopPosts = [];
        self::$loopIndex = -1;
        self::$loadedTemplates = [];
        unset($GLOBALS['post']);
    }

    /** Record a `load_template(..., $load_once = true)` path for the current dispatch. */
    public static function markTemplateLoaded(string $file): bool
    {
        if (isset(self::$loadedTemplates[$file])) {
            return false;
        }
        self::$loadedTemplates[$file] = true;
        return true;
    }

    public static function kind(): string
    {
        return self::$kind;
    }

    public static function mainFile(): string
    {
        return self::$mainFile;
    }

    public static function baseDir(): string
    {
        return self::$baseDir;
    }

    public static function slug(): string
    {
        return defined('WPRS_HOOKS_SLUG') ? WPRS_HOOKS_SLUG : basename(self::$baseDir);
    }

    /** @return array<string, string> */
    public static function headers(): array
    {
        return self::$headers;
    }

    /** Freeze registrations and build the `WprsApp` manifest. */
    public static function app(): WprsApp
    {
        if (self::$app !== null) {
            return self::$app;
        }
        // WordPress plugins usually call register_rest_route() inside a
        // 'rest_api_init' callback. The host route table is fixed by the
        // manifest, so run this extension's own 'rest_api_init' callbacks now,
        // in priority order, instead of registering them as host hooks.
        $restInit = [];
        foreach (self::$hooks as $i => $h) {
            if ($h !== null && $h['hook'] === 'rest_api_init') {
                $restInit[] = $h;
                self::$hooks[$i] = null;
            }
        }
        usort($restInit, static fn (array $x, array $y) => $x['priority'] <=> $y['priority']);
        foreach ($restInit as $h) {
            $args = $h['accepted'] === 0 ? [] : array_slice([new WP_REST_Server()], 0, $h['accepted']);
            ($h['fn'])(...$args);
        }

        self::$frozen = true;
        $slug = self::slug();
        $nameKey = self::$kind === 'theme' ? 'Theme Name' : 'Plugin Name';
        $name = self::$headers[$nameKey] ?? '';
        $version = self::$headers['Version'] ?? '';
        $app = self::$kind === 'theme'
            ? WprsApp::theme($slug, $name !== '' ? $name : $slug, $version !== '' ? $version : '0.0.0')
            : WprsApp::plugin($slug, $name !== '' ? $name : $slug, $version !== '' ? $version : '0.0.0');

        if (self::$activate !== null) {
            $fn = self::$activate;
            $app->onActivate(static function (array $p) use ($fn) {
                $fn(false);
                return null;
            });
        }
        if (self::$deactivate !== null) {
            $fn = self::$deactivate;
            $app->onDeactivate(static function (array $p) use ($fn) {
                $fn(false);
                return null;
            });
        }

        foreach (self::$hooks as $idx => $h) {
            if ($h === null) {
                continue;
            }
            $dispatch = static fn (array $payload) => self::dispatchHook($idx, $payload);
            if ($h['type'] === 'action') {
                $app->addAction($h['hook'], $h['priority'], $dispatch);
            } else {
                $builtin = $h['accepted'] === 1 && is_string($h['fn']) ? strtolower($h['fn']) : null;
                $app->addFilter($h['hook'], $h['priority'], $dispatch, $builtin);
            }
        }

        foreach (self::$shortcodes as $tag => $_fn) {
            $app->addShortcode($tag, static fn (array $payload) => self::dispatchShortcode($tag, $payload));
        }

        // The host matches a REST route by exact path or path prefix, and keeps
        // one registration per path. Group WordPress routes by their literal
        // prefix and let the guest do WordPress-style regex and method matching.
        $groups = [];
        foreach (self::$restRoutes as $r) {
            $prefix = self::restLiteralPrefix($r['ns'], $r['route']);
            foreach ($r['defs'] as $def) {
                foreach ($def['methods'] as $m) {
                    $groups[$prefix][$m] = true;
                }
            }
        }
        foreach ($groups as $prefix => $methods) {
            $parts = explode('/', ltrim($prefix, '/'), 2);
            $app->addRestRoute(
                $parts[0],
                '/' . ($parts[1] ?? ''),
                array_keys($methods),
                static fn (array $payload) => self::dispatchRest($payload)
            );
        }

        if (self::$kind === 'theme') {
            $templates = defined('WPRS_THEME_TEMPLATES') ? WPRS_THEME_TEMPLATES : self::themeTemplates();
            foreach ($templates as $template) {
                $app->addTemplateRenderer($template, static fn (array $payload) => self::renderTemplate($payload));
            }
        }

        $app->onDispatchReset([self::class, 'resetDispatch']);
        self::$app = $app;
        return $app;
    }

    /** Answer the current `/wprs/request` and write `/wprs/response`. */
    public static function run(): void
    {
        self::app()->run();
    }

    // ---------------------------------------------------------------------
    // Errors
    // ---------------------------------------------------------------------

    public static function unsupported(string $function, string $why): never
    {
        throw new WprsCompatUnsupported(
            "{$function}() is not supported by the WPRS PHP compat layer: {$why} See docs/php-compat.md."
        );
    }

    /** Report a load-time problem without aborting the rest of the extension. */
    public static function warn(string $message): void
    {
        try {
            WprsHost::log('warn', '[wp-compat] ' . $message);
        } catch (Throwable $e) {
            error_log('[wp-compat] ' . $message);
        }
    }

    public static function frozen(): bool
    {
        return self::$frozen;
    }

    // ---------------------------------------------------------------------
    // Hooks
    // ---------------------------------------------------------------------

    /** Port of `_wp_filter_build_unique_id()`. */
    public static function callbackId(mixed $callback): string
    {
        if (is_string($callback)) {
            return $callback;
        }
        if (is_object($callback)) {
            return spl_object_hash($callback);
        }
        if (is_array($callback) && isset($callback[0], $callback[1])) {
            if (is_object($callback[0])) {
                return spl_object_hash($callback[0]) . $callback[1];
            }
            if (is_string($callback[0])) {
                return $callback[0] . '::' . $callback[1];
            }
        }
        return '';
    }

    public static function addHook(string $type, string $hook, mixed $callback, int $priority, int $accepted): bool
    {
        if (self::$frozen) {
            self::unsupported(
                $type === 'action' ? 'add_action' : 'add_filter',
                "hooks must be registered while the plugin or theme loads (top level, or in a callback for 'plugins_loaded'/'after_setup_theme' run at load), not inside another hook callback."
            );
        }
        if (!is_callable($callback)) {
            self::warn("add_{$type}('{$hook}'): callback is not callable; ignored.");
            return true;
        }
        self::$hooks[] = [
            'type' => $type,
            'hook' => $hook,
            'priority' => $priority,
            'fn' => $callback,
            'accepted' => $accepted,
            'id' => self::callbackId($callback),
        ];
        return true;
    }

    public static function removeHook(string $hook, mixed $callback, int $priority): bool
    {
        if (self::$frozen) {
            self::unsupported(
                'remove_filter',
                'callbacks can only be removed while the extension loads; the host hook table is fixed after the manifest is built, and callbacks of WordPress core or other extensions cannot be removed from a guest.'
            );
        }
        $id = self::callbackId($callback);
        $removed = false;
        foreach (self::$hooks as $i => $h) {
            if ($h !== null && $h['hook'] === $hook && $h['priority'] === $priority && $h['id'] === $id) {
                self::$hooks[$i] = null;
                $removed = true;
            }
        }
        return $removed;
    }

    public static function removeAllHooks(string $hook, int|false $priority): bool
    {
        if (self::$frozen) {
            self::unsupported('remove_all_filters', 'callbacks can only be removed while the extension loads.');
        }
        foreach (self::$hooks as $i => $h) {
            if ($h !== null && $h['hook'] === $hook && ($priority === false || $h['priority'] === $priority)) {
                self::$hooks[$i] = null;
            }
        }
        return true;
    }

    /** Guest-local `has_filter()`: sees only this extension's callbacks. */
    public static function hasHook(string $hook, mixed $callback): bool|int
    {
        $id = $callback === false ? null : self::callbackId($callback);
        foreach (self::$hooks as $h) {
            if ($h === null || $h['hook'] !== $hook) {
                continue;
            }
            if ($id === null) {
                return true;
            }
            if ($h['id'] === $id) {
                return $h['priority'];
            }
        }
        return false;
    }

    /** @param array<string, mixed> $payload */
    private static function dispatchHook(int $idx, array $payload): mixed
    {
        $h = self::$hooks[$idx];
        $args = is_array($payload['args'] ?? null) ? array_values($payload['args']) : [];
        if ($h['type'] === 'filter') {
            array_unshift($args, $payload['value'] ?? null);
        } else {
            self::$didActions[$h['hook']] = (self::$didActions[$h['hook']] ?? 0) + 1;
        }
        // WP_Hook::apply_filters(): 0 passes no args, otherwise slice to accepted_args.
        $args = $h['accepted'] === 0 ? [] : array_slice($args, 0, max(0, $h['accepted']));
        self::$filterStack[] = $h['hook'];
        if ($h['type'] === 'filter') {
            try {
                return ($h['fn'])(...$args);
            } finally {
                array_pop(self::$filterStack);
            }
        }
        ob_start();
        try {
            ($h['fn'])(...$args);
            $echoed = (string)ob_get_clean();
        } catch (Throwable $e) {
            ob_end_clean();
            throw $e;
        } finally {
            array_pop(self::$filterStack);
        }
        return $echoed !== '' ? $echoed : null;
    }

    public static function currentFilter(): string|false
    {
        $top = end(self::$filterStack);
        return $top === false ? false : $top;
    }

    public static function doingFilter(?string $hook): bool
    {
        return $hook === null ? self::$filterStack !== [] : in_array($hook, self::$filterStack, true);
    }

    public static function didAction(string $hook): int
    {
        return self::$didActions[$hook] ?? 0;
    }

    public static function noteAction(string $hook): void
    {
        self::$didActions[$hook] = (self::$didActions[$hook] ?? 0) + 1;
    }

    // ---------------------------------------------------------------------
    // Lifecycle and shortcodes
    // ---------------------------------------------------------------------

    public static function setLifecycle(string $which, mixed $callback): void
    {
        if (self::$frozen) {
            self::unsupported("register_{$which}_hook", 'it must be called while the plugin loads.');
        }
        if ($which === 'activation') {
            self::$activate = $callback;
        } else {
            self::$deactivate = $callback;
        }
    }

    public static function addShortcode(string $tag, mixed $callback): void
    {
        if (self::$frozen) {
            self::unsupported('add_shortcode', 'shortcodes must be registered while the extension loads.');
        }
        if (trim($tag) === '' || preg_match('@[<>&/\[\]\x00-\x20=]@', $tag)) {
            self::warn("add_shortcode(): invalid shortcode name '{$tag}'; ignored.");
            return;
        }
        self::$shortcodes[$tag] = $callback;
    }

    public static function removeShortcode(string $tag): void
    {
        if (self::$frozen) {
            self::unsupported('remove_shortcode', 'shortcodes can only be removed while the extension loads.');
        }
        unset(self::$shortcodes[$tag]);
    }

    public static function shortcodeExists(string $tag): bool
    {
        return isset(self::$shortcodes[$tag]);
    }

    /** @param array<string, mixed> $payload */
    private static function dispatchShortcode(string $tag, array $payload): string
    {
        $attrs = $payload['attrs'] ?? [];
        // do_shortcode_tag() passes '' when the shortcode has no attributes.
        $atts = is_array($attrs) && $attrs !== [] ? $attrs : '';
        $content = (string)($payload['content'] ?? '');
        $out = (self::$shortcodes[$tag])($atts, $content === '' ? null : $content, $tag);
        return (string)$out;
    }

    // ---------------------------------------------------------------------
    // REST
    // ---------------------------------------------------------------------

    /** @param array<string, mixed>|list<array<string, mixed>> $args */
    public static function registerRestRoute(string $ns, string $route, array $args, bool $override): bool
    {
        if (self::$frozen) {
            self::unsupported(
                'register_rest_route',
                "routes must be registered while the extension loads (top level, or a 'rest_api_init' callback run at load)."
            );
        }
        $ns = trim($ns, '/');
        if ($ns === '') {
            self::warn('register_rest_route(): routes must be namespaced; ignored.');
            return false;
        }
        $route = '/' . trim($route, '/');
        // A single definition, or a list of definitions (as in core).
        $defs = isset($args['callback']) || isset($args['methods']) ? [$args] : array_values(array_filter($args, 'is_array'));
        $clean = [];
        foreach ($defs as $def) {
            if (!isset($def['callback']) || !is_callable($def['callback'])) {
                self::warn("register_rest_route('{$ns}', '{$route}'): definition without a callable 'callback'; ignored.");
                continue;
            }
            if (!array_key_exists('permission_callback', $def)) {
                self::warn("register_rest_route('{$ns}', '{$route}'): missing 'permission_callback'; treated as public, as WordPress does.");
            }
            $clean[] = [
                'methods' => self::restMethods($def['methods'] ?? 'GET'),
                'callback' => $def['callback'],
                'permission_callback' => $def['permission_callback'] ?? null,
                'args' => is_array($def['args'] ?? null) ? $def['args'] : [],
            ];
        }
        if ($clean === []) {
            return false;
        }
        $full = '/' . $ns . ($route === '/' ? '' : $route);
        foreach (self::$restRoutes as $i => $r) {
            if ($r['ns'] === $ns && $r['route'] === $route) {
                self::$restRoutes[$i]['defs'] = $override ? $clean : array_merge($r['defs'], $clean);
                return true;
            }
        }
        self::$restRoutes[] = [
            'ns' => $ns,
            'route' => $route,
            'regex' => '@^' . $full . '$@i',
            'defs' => $clean,
        ];
        return true;
    }

    /** @return list<string> */
    private static function restMethods(mixed $methods): array
    {
        if (is_string($methods)) {
            $methods = explode(',', $methods);
        }
        $out = [];
        foreach ((array)$methods as $m) {
            $m = strtoupper(trim((string)$m));
            if ($m !== '') {
                $out[$m] = true;
            }
        }
        return array_keys($out);
    }

    /** The literal path before the first regex construct, cut at a `/` boundary. */
    private static function restLiteralPrefix(string $ns, string $route): string
    {
        $full = '/' . $ns . ($route === '/' ? '' : $route);
        if (preg_match('/[\\\\(\[\]{}?*+.|^$]/', $full, $m, PREG_OFFSET_CAPTURE)) {
            $full = substr($full, 0, (int)$m[0][1]);
            $full = substr($full, 0, (int)strrpos($full, '/'));
        }
        $full = rtrim($full, '/');
        return $full === '' ? '/' . $ns : $full;
    }

    /**
     * @param array<string, mixed> $payload
     * @return array<string, mixed>
     */
    private static function dispatchRest(array $payload): array
    {
        $path = '/' . trim((string)($payload['route'] ?? ''), '/');
        $method = strtoupper((string)($payload['method'] ?? 'GET'));
        foreach (self::$restRoutes as $r) {
            if (!preg_match($r['regex'], $path, $matches)) {
                continue;
            }
            foreach ($r['defs'] as $def) {
                if (!in_array($method, $def['methods'], true)) {
                    continue;
                }
                $urlParams = [];
                foreach ($matches as $k => $v) {
                    if (is_string($k)) {
                        $urlParams[$k] = $v;
                    }
                }
                $request = WP_REST_Request::fromPayload($payload, $urlParams, $def['args']);
                return self::restRespond($def, $request);
            }
        }
        return self::restError(new WP_Error('rest_no_route', 'No route was found matching the URL and request method.', ['status' => 404]));
    }

    /**
     * @param array<string, mixed> $def
     * @return array<string, mixed>
     */
    private static function restRespond(array $def, WP_REST_Request $request): array
    {
        $missing = [];
        foreach ($def['args'] as $key => $spec) {
            if (is_array($spec) && !empty($spec['required']) && $request->get_param($key) === null) {
                $missing[] = $key;
            }
        }
        if ($missing !== []) {
            return self::restError(new WP_Error(
                'rest_missing_callback_param',
                sprintf('Missing parameter(s): %s', implode(', ', $missing)),
                ['status' => 400, 'params' => $missing]
            ));
        }
        $invalid = [];
        foreach ($def['args'] as $key => $spec) {
            $value = $request->get_param($key);
            if (!is_array($spec) || $value === null || !isset($spec['validate_callback'])) {
                continue;
            }
            $valid = ($spec['validate_callback'])($value, $request, $key);
            if ($valid === false) {
                $invalid[$key] = sprintf('Invalid parameter(s): %s', $key);
            } elseif ($valid instanceof WP_Error) {
                $invalid[$key] = $valid->get_error_message();
            }
        }
        if ($invalid !== []) {
            return self::restError(new WP_Error(
                'rest_invalid_param',
                sprintf('Invalid parameter(s): %s', implode(', ', array_keys($invalid))),
                ['status' => 400, 'params' => $invalid]
            ));
        }
        foreach ($def['args'] as $key => $spec) {
            if (is_array($spec) && isset($spec['sanitize_callback']) && $request->get_param($key) !== null) {
                $request->set_param($key, ($spec['sanitize_callback'])($request->get_param($key), $request, $key));
            }
        }
        if ($def['permission_callback'] !== null) {
            $allowed = ($def['permission_callback'])($request);
            if ($allowed instanceof WP_Error) {
                return self::restError($allowed);
            }
            if (!$allowed) {
                $code = get_current_user_id() > 0 ? 403 : 401;
                return self::restError(new WP_Error('rest_forbidden', 'Sorry, you are not allowed to do that.', ['status' => $code]));
            }
        }
        $result = ($def['callback'])($request);
        if ($result instanceof WP_Error) {
            return self::restError($result);
        }
        $response = rest_ensure_response($result);
        return [
            'status' => $response->get_status(),
            'body' => (string)wp_json_encode($response->get_data()),
            'headers' => (object)$response->get_headers(),
        ];
    }

    /** @return array<string, mixed> */
    private static function restError(WP_Error $error): array
    {
        $data = $error->get_error_data();
        $status = is_array($data) && isset($data['status']) ? (int)$data['status'] : 500;
        $body = [
            'code' => $error->get_error_code(),
            'message' => $error->get_error_message(),
            'data' => $data === '' ? null : $data,
        ];
        return ['status' => $status, 'body' => (string)wp_json_encode($body)];
    }

    // ---------------------------------------------------------------------
    // Themes
    // ---------------------------------------------------------------------

    /** Theme template files the host may select via the template hierarchy. */
    /** @return list<string> */
    private static function themeTemplates(): array
    {
        $partials = '/^(functions|header|footer|sidebar|comments|searchform)(-.*)?$/';
        $out = [];
        foreach (glob(self::$baseDir . '/*.php') ?: [] as $file) {
            $name = basename($file, '.php');
            if (!preg_match($partials, $name)) {
                $out[] = $name;
            }
        }
        sort($out);
        return $out;
    }

    public static function locateTemplate(string ...$names): string
    {
        foreach ($names as $name) {
            if ($name === '' || str_contains($name, '..')) {
                continue;
            }
            $file = self::$baseDir . '/' . ltrim($name, '/');
            if (is_file($file)) {
                return $file;
            }
        }
        return '';
    }

    /** @param array<string, mixed> $payload */
    private static function renderTemplate(array $payload): string
    {
        self::$context = is_array($payload['context'] ?? null) ? $payload['context'] : [];
        $posts = self::$context['posts'] ?? null;
        if (!is_array($posts) || $posts === []) {
            $post = self::$context['post'] ?? null;
            $posts = is_array($post) && $post !== [] ? [$post] : [];
        }
        self::$loopPosts = array_values(array_filter($posts, 'is_array'));
        self::$loopIndex = -1;
        $GLOBALS['post'] = null;

        $names = [];
        $template = (string)($payload['template'] ?? '');
        $candidates = is_array($payload['candidates'] ?? null) ? $payload['candidates'] : [];
        foreach (array_merge([$template], $candidates, ['index']) as $c) {
            $c = preg_replace('/\.(php|html)$/', '', (string)$c);
            if ($c !== '') {
                $names[] = $c . '.php';
            }
        }
        $file = self::locateTemplate(...$names);
        if ($file === '') {
            throw new RuntimeException("theme has no PHP template for '{$template}' (looked for " . implode(', ', $names) . ')');
        }
        ob_start();
        try {
            load_template($file, false);
            return (string)ob_get_clean();
        } catch (Throwable $e) {
            ob_end_clean();
            throw $e;
        }
    }

    public static function havePosts(): bool
    {
        return self::$loopIndex + 1 < count(self::$loopPosts);
    }

    public static function thePost(): void
    {
        self::$loopIndex++;
        $p = self::$loopPosts[self::$loopIndex] ?? null;
        $GLOBALS['post'] = $p === null ? null : self::toWpPost($p);
    }

    public static function rewindPosts(): void
    {
        self::$loopIndex = -1;
    }

    public static function inTheLoop(): bool
    {
        return self::$loopIndex >= 0 && self::$loopIndex < count(self::$loopPosts);
    }

    /** @return array<string, mixed>|null The context row for the current (or given) post. */
    public static function postRow(mixed $post = null): ?array
    {
        if ($post === null || $post === 0) {
            $row = self::$loopPosts[self::$loopIndex] ?? null;
            if ($row === null && is_array(self::$context['post'] ?? null)) {
                $row = self::$context['post'];
            }
            return $row;
        }
        $id = is_object($post) ? (int)($post->ID ?? 0) : (int)$post;
        foreach (self::$loopPosts as $row) {
            if ((int)($row['id'] ?? 0) === $id) {
                return $row;
            }
        }
        if (is_array(self::$context['post'] ?? null) && (int)(self::$context['post']['id'] ?? 0) === $id) {
            return self::$context['post'];
        }
        return null;
    }

    /** @param array<string, mixed> $p A host post row (context `post`/`posts`). */
    public static function toWpPost(array $p): object
    {
        return WP_Post::fromHost($p);
    }

    public static function themeUri(): string
    {
        $uri = self::$context['theme']['uri'] ?? null;
        if (is_string($uri) && $uri !== '') {
            return rtrim($uri, '/');
        }
        return rtrim(home_url(), '/') . '/wp-content/themes/' . self::slug();
    }

    // ---------------------------------------------------------------------
    // Scripts and styles
    // ---------------------------------------------------------------------

    /** @param array<string, mixed> $spec */
    public static function registerAsset(string $type, string $handle, array $spec): bool
    {
        if ($type === 'script') {
            if (isset(self::$registeredScripts[$handle])) {
                return false;
            }
            self::$registeredScripts[$handle] = $spec;
        } else {
            if (isset(self::$registeredStyles[$handle])) {
                return false;
            }
            self::$registeredStyles[$handle] = $spec;
        }
        return true;
    }

    /** @return array<string, mixed>|null */
    public static function registeredAsset(string $type, string $handle): ?array
    {
        return $type === 'script' ? (self::$registeredScripts[$handle] ?? null) : (self::$registeredStyles[$handle] ?? null);
    }

    public static function assetSrc(string $src, mixed $ver): string
    {
        if ($src === '' || $ver === false || $ver === null || $ver === '') {
            return $src;
        }
        return $src . (str_contains($src, '?') ? '&' : '?') . 'ver=' . rawurlencode((string)$ver);
    }

    // ---------------------------------------------------------------------
    // Options
    // ---------------------------------------------------------------------

    public static function encodeOption(mixed $value): string
    {
        if (is_array($value) || is_object($value)) {
            return (string)json_encode($value, JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE);
        }
        if (is_bool($value)) {
            return $value ? '1' : '';
        }
        return (string)$value;
    }

    public static function decodeOption(string $raw): mixed
    {
        if (is_serialized($raw)) {
            return @unserialize(trim($raw), ['allowed_classes' => false]);
        }
        $first = $raw[0] ?? '';
        if ($first === '{' || $first === '[') {
            $decoded = json_decode($raw, true);
            if (is_array($decoded)) {
                return $decoded;
            }
        }
        return $raw;
    }

    // ---------------------------------------------------------------------
    // Headers
    // ---------------------------------------------------------------------

    /** Port of `get_file_data()` for the headers WPRS needs. */
    /** @return array<string, string> */
    private static function readHeaders(string $file, string $kind): array
    {
        $data = is_file($file) ? (string)file_get_contents($file, false, null, 0, 8 * 1024) : '';
        $data = str_replace("\r", "\n", $data);
        $keys = $kind === 'theme'
            ? ['Theme Name', 'Version', 'Text Domain', 'Template']
            : ['Plugin Name', 'Version', 'Text Domain'];
        $out = [];
        foreach ($keys as $key) {
            if ($data !== '' && preg_match('/^(?:[ \t]*<\?php)?[ \t\/*#@]*' . preg_quote($key, '/') . ':(.*)$/mi', $data, $m) && $m[1] !== '') {
                $out[$key] = trim((string)preg_replace('/\s*(?:\*\/|\?>).*/', '', $m[1]));
            } else {
                $out[$key] = '';
            }
        }
        return $out;
    }
}

// =========================================================================
// Core classes
// =========================================================================

spl_autoload_register(static function (string $name): void {
    switch (strtolower($name)) {
        case 'wp_error':
        case 'wp_rest_request':
        case 'wp_rest_response':
            require_once __DIR__ . '/wp-compat-rest.php';
            break;
        case 'wp_post':
            require_once __DIR__ . '/wp-compat-posts.php';
            break;
    }
});

if (!class_exists('WP_REST_Server')) {
    class WP_REST_Server
    {
        public const READABLE = 'GET';
        public const CREATABLE = 'POST';
        public const EDITABLE = 'POST, PUT, PATCH';
        public const DELETABLE = 'DELETE';
        public const ALLMETHODS = 'GET, POST, PUT, PATCH, DELETE';
    }
}

/** `$wpdb` stand-in: every use fails explicitly. */
final class WprsCompatWpdb
{
    public $prefix = 'wp_';

    public function __call($name, $args)
    {
        WprsCompat::unsupported('$wpdb->' . $name, 'direct SQL through $wpdb is not available. Use WprsHost::dbQuery()/dbExecute() with the "sql" permission ({prefix} is replaced with the table prefix).');
    }

    public function __get($name)
    {
        WprsCompat::unsupported('$wpdb->' . $name, 'direct SQL through $wpdb is not available. Use WprsHost::dbQuery()/dbExecute().');
    }
}
$GLOBALS['wpdb'] = new WprsCompatWpdb();

if (!class_exists('WP_Query')) {
    class WP_Query
    {
        public function __construct($query = '')
        {
            WprsCompat::unsupported('WP_Query', 'secondary queries are not bridged; themes render the main query from the host context (have_posts()/the_post()). For simple lists use get_posts().');
        }
    }
}

// =========================================================================
// Plugin API (wp-includes/plugin.php)
// =========================================================================

function add_filter($hook_name, $callback, $priority = 10, $accepted_args = 1)
{
    return WprsCompat::addHook('filter', (string)$hook_name, $callback, (int)$priority, (int)$accepted_args);
}

function add_action($hook_name, $callback, $priority = 10, $accepted_args = 1)
{
    return WprsCompat::addHook('action', (string)$hook_name, $callback, (int)$priority, (int)$accepted_args);
}

function remove_filter($hook_name, $callback, $priority = 10)
{
    return WprsCompat::removeHook((string)$hook_name, $callback, (int)$priority);
}

function remove_action($hook_name, $callback, $priority = 10)
{
    return WprsCompat::removeHook((string)$hook_name, $callback, (int)$priority);
}

function remove_all_filters($hook_name, $priority = false)
{
    return WprsCompat::removeAllHooks((string)$hook_name, $priority === false ? false : (int)$priority);
}

function remove_all_actions($hook_name, $priority = false)
{
    return remove_all_filters($hook_name, $priority);
}

function has_filter($hook_name, $callback = false)
{
    return WprsCompat::hasHook((string)$hook_name, $callback);
}

function has_action($hook_name, $callback = false)
{
    return WprsCompat::hasHook((string)$hook_name, $callback);
}

function apply_filters($hook_name, $value, ...$args)
{
    return WprsHost::applyFilters((string)$hook_name, $value, ...$args);
}

function apply_filters_ref_array($hook_name, $args)
{
    $args = array_values((array)$args);
    $value = array_shift($args);
    return WprsHost::applyFilters((string)$hook_name, $value, ...$args);
}

function do_action($hook_name, ...$arg)
{
    WprsCompat::noteAction((string)$hook_name);
    WprsHost::doAction((string)$hook_name, ...$arg);
}

function do_action_ref_array($hook_name, $args)
{
    WprsCompat::noteAction((string)$hook_name);
    WprsHost::doAction((string)$hook_name, ...array_values((array)$args));
}

function did_action($hook_name)
{
    return WprsCompat::didAction((string)$hook_name);
}

function current_filter()
{
    return WprsCompat::currentFilter();
}

function current_action()
{
    return WprsCompat::currentFilter();
}

function doing_filter($hook_name = null)
{
    return WprsCompat::doingFilter($hook_name === null ? null : (string)$hook_name);
}

function doing_action($hook_name = null)
{
    return doing_filter($hook_name);
}

function register_activation_hook($file, $callback)
{
    WprsCompat::setLifecycle('activation', $callback);
}

function register_deactivation_hook($file, $callback)
{
    WprsCompat::setLifecycle('deactivation', $callback);
}

function plugin_basename($file)
{
    return WprsCompat::slug() . '/' . basename((string)$file);
}

function plugin_dir_path($file)
{
    return rtrim(dirname((string)$file), '/') . '/';
}

function plugins_url($path = '', $plugin = '')
{
    $url = rtrim(home_url(), '/') . '/wp-content/plugins';
    if ($plugin !== '' && $plugin !== null) {
        $url .= '/' . WprsCompat::slug();
    }
    if ($path !== '' && $path !== null && !str_contains((string)$path, '..')) {
        $url .= '/' . ltrim((string)$path, '/');
    }
    return $url;
}

function plugin_dir_url($file)
{
    return rtrim(plugins_url('', $file), '/') . '/';
}

function __return_true()
{
    return true;
}

function __return_false()
{
    return false;
}

function __return_empty_string()
{
    return '';
}

function __return_empty_array()
{
    return [];
}

function __return_null()
{
    return null;
}

function __return_zero()
{
    return 0;
}

// =========================================================================
// Shortcodes (wp-includes/shortcodes.php)
// =========================================================================

function add_shortcode($tag, $callback)
{
    WprsCompat::addShortcode((string)$tag, $callback);
}

function remove_shortcode($tag)
{
    WprsCompat::removeShortcode((string)$tag);
}

function shortcode_exists($tag)
{
    return WprsCompat::shortcodeExists((string)$tag);
}

function shortcode_atts($pairs, $atts, $shortcode = '')
{
    $atts = (array)$atts;
    $out = [];
    foreach ($pairs as $name => $default) {
        $out[$name] = array_key_exists($name, $atts) ? $atts[$name] : $default;
    }
    if ($shortcode) {
        $out = apply_filters("shortcode_atts_{$shortcode}", $out, $pairs, $atts, $shortcode);
    }
    return $out;
}

function do_shortcode($content, $ignore_html = false)
{
    WprsCompat::unsupported('do_shortcode', 'shortcode expansion runs in the host; return the content unexpanded, or let it pass through the_content.');
}

// =========================================================================
// REST API
// =========================================================================

function register_rest_route($route_namespace, $route, $args = [], $override = false)
{
    return WprsCompat::registerRestRoute((string)$route_namespace, (string)$route, (array)$args, (bool)$override);
}

function rest_ensure_response($response)
{
    if ($response instanceof WP_Error) {
        return $response;
    }
    if ($response instanceof WP_REST_Response) {
        return $response;
    }
    return new WP_REST_Response($response);
}

function rest_url($path = '')
{
    return rtrim(home_url(), '/') . '/wp-json/' . ltrim((string)$path, '/');
}

function get_rest_url($blog_id = null, $path = '/')
{
    return rest_url($path);
}

function is_wp_error($thing)
{
    return $thing instanceof WP_Error;
}

// =========================================================================
// Options and transients
// =========================================================================

function get_option($option, $default_value = false)
{
    $option = trim((string)$option);
    if ($option === '') {
        return false;
    }
    $raw = WprsHost::getOption($option);
    return $raw === null ? $default_value : WprsCompat::decodeOption($raw);
}

function update_option($option, $value, $autoload = null)
{
    $option = trim((string)$option);
    if ($option === '') {
        return false;
    }
    $new = WprsCompat::encodeOption($value);
    if (WprsHost::getOption($option) === $new) {
        return false;
    }
    WprsHost::updateOption($option, $new);
    return true;
}

function add_option($option, $value = '', $deprecated = '', $autoload = null)
{
    $option = trim((string)$option);
    if ($option === '' || WprsHost::getOption($option) !== null) {
        return false;
    }
    WprsHost::updateOption($option, WprsCompat::encodeOption($value));
    return true;
}

function delete_option($option)
{
    $option = trim((string)$option);
    if ($option === '' || WprsHost::getOption($option) === null) {
        return false;
    }
    WprsHost::deleteOption($option);
    return true;
}

function get_transient($transient)
{
    $raw = WprsHost::call(['op' => 'get_transient', 'name' => (string)$transient]);
    return $raw === null ? false : WprsCompat::decodeOption((string)$raw);
}

function set_transient($transient, $value, $expiration = 0)
{
    WprsHost::call([
        'op' => 'set_transient',
        'name' => (string)$transient,
        'value' => WprsCompat::encodeOption($value),
        'ttl_secs' => max(0, (int)$expiration),
    ]);
    return true;
}

function delete_transient($transient)
{
    WprsHost::call(['op' => 'delete_transient', 'name' => (string)$transient]);
    return true;
}

function is_serialized($data, $strict = true)
{
    if (!is_string($data)) {
        return false;
    }
    $data = trim($data);
    if ($data === 'N;') {
        return true;
    }
    if (strlen($data) < 4 || $data[1] !== ':') {
        return false;
    }
    if ($strict) {
        $last = substr($data, -1);
        if ($last !== ';' && $last !== '}') {
            return false;
        }
    } else {
        $semicolon = strpos($data, ';');
        $brace = strpos($data, '}');
        if ($semicolon === false && $brace === false) {
            return false;
        }
        if ($semicolon !== false && $semicolon < 3) {
            return false;
        }
        if ($brace !== false && $brace < 4) {
            return false;
        }
    }
    $token = $data[0];
    switch ($token) {
        case 's':
            if ($strict) {
                if (substr($data, -2, 1) !== '"') {
                    return false;
                }
            } elseif (!str_contains($data, '"')) {
                return false;
            }
            // Fall through.
        case 'a':
        case 'O':
        case 'E':
            return (bool)preg_match("/^{$token}:[0-9]+:/s", $data);
        case 'b':
        case 'i':
        case 'd':
            $end = $strict ? '$' : '';
            return (bool)preg_match("/^{$token}:[0-9.E+-]+;$end/", $data);
    }
    return false;
}

function maybe_unserialize($data)
{
    return is_serialized($data) ? @unserialize(trim($data), ['allowed_classes' => false]) : $data;
}

// =========================================================================
// Users, nonces, URLs
// =========================================================================

function get_current_user_id()
{
    $user = WprsHost::call(['op' => 'current_user']);
    if (!is_array($user)) {
        return 0;
    }
    return (int)($user['id'] ?? $user['ID'] ?? 0);
}

function is_user_logged_in()
{
    return get_current_user_id() > 0;
}

function current_user_can($capability, ...$args)
{
    if ($args !== []) {
        WprsCompat::unsupported('current_user_can', 'object capability checks (extra arguments) are not bridged; only plain capabilities are.');
    }
    return (bool)WprsHost::call(['op' => 'current_user_can', 'capability' => (string)$capability]);
}

function wp_create_nonce($action = -1)
{
    return (string)WprsHost::call(['op' => 'create_nonce', 'action' => (string)$action]);
}

function wp_verify_nonce($nonce, $action = -1)
{
    if (!is_string($nonce) || $nonce === '') {
        return false;
    }
    return WprsHost::call(['op' => 'verify_nonce', 'nonce' => $nonce, 'action' => (string)$action]) ? 1 : false;
}

function home_url($path = '', $scheme = null)
{
    $url = WprsCompat::$context['site']['url'] ?? null;
    if (!is_string($url) || $url === '') {
        $url = WprsHost::siteUrl();
    }
    $url = rtrim($url, '/');
    if (is_string($path) && $path !== '' && !str_contains($path, '..')) {
        $url .= '/' . ltrim($path, '/');
    }
    return $url;
}

function site_url($path = '', $scheme = null)
{
    return home_url($path, $scheme);
}

function admin_url($path = '', $scheme = 'admin')
{
    return (string)WprsHost::call(['op' => 'admin_url', 'path' => ltrim((string)$path, '/')]);
}

// =========================================================================
// Scripts and styles
// =========================================================================

function wp_register_script($handle, $src, $deps = [], $ver = false, $args = [])
{
    return WprsCompat::registerAsset('script', (string)$handle, ['src' => (string)$src, 'deps' => (array)$deps, 'ver' => $ver, 'args' => $args]);
}

function wp_register_style($handle, $src, $deps = [], $ver = false, $media = 'all')
{
    return WprsCompat::registerAsset('style', (string)$handle, ['src' => (string)$src, 'deps' => (array)$deps, 'ver' => $ver]);
}

function wp_enqueue_script($handle, $src = '', $deps = [], $ver = false, $args = [])
{
    $reg = $src === '' ? WprsCompat::registeredAsset('script', (string)$handle) : null;
    if ($reg !== null) {
        ['src' => $src, 'deps' => $deps, 'ver' => $ver, 'args' => $args] = $reg;
    }
    if ($src === '') {
        WprsCompat::unsupported('wp_enqueue_script', "handle '{$handle}' has no source here; core script handles (jquery, wp-*) are not bridged.");
    }
    $inFooter = is_array($args) ? !empty($args['in_footer']) : (bool)$args;
    WprsHost::call([
        'op' => 'enqueue_script',
        'handle' => (string)$handle,
        'src' => WprsCompat::assetSrc((string)$src, $ver),
        'deps' => array_values(array_map('strval', (array)$deps)),
        'in_footer' => $inFooter,
    ]);
}

function wp_enqueue_style($handle, $src = '', $deps = [], $ver = false, $media = 'all')
{
    $reg = $src === '' ? WprsCompat::registeredAsset('style', (string)$handle) : null;
    if ($reg !== null) {
        ['src' => $src, 'deps' => $deps, 'ver' => $ver] = $reg;
    }
    if ($src === '') {
        WprsCompat::unsupported('wp_enqueue_style', "handle '{$handle}' has no source here; core style handles are not bridged.");
    }
    WprsHost::call([
        'op' => 'enqueue_style',
        'handle' => (string)$handle,
        'src' => WprsCompat::assetSrc((string)$src, $ver),
        'deps' => array_values(array_map('strval', (array)$deps)),
    ]);
}

function wp_localize_script($handle, $object_name, $l10n)
{
    $json = wp_json_encode($l10n);
    $name = preg_replace('/[^A-Za-z0-9_$]/', '', (string)$object_name);
    WprsHost::call([
        'op' => 'add_head_html',
        'html' => "<script id=\"" . esc_attr($handle) . "-js-extra\">\nvar {$name} = {$json};\n</script>\n",
    ]);
    return true;
}

function get_stylesheet_directory_uri()
{
    return WprsCompat::themeUri();
}

function get_template_directory_uri()
{
    return WprsCompat::themeUri();
}

function get_stylesheet_uri()
{
    return WprsCompat::themeUri() . '/style.css';
}

function get_stylesheet_directory()
{
    return WprsCompat::baseDir();
}

function get_template_directory()
{
    return WprsCompat::baseDir();
}

// =========================================================================
// HTTP and mail
// =========================================================================

function wp_remote_request($url, $args = [])
{
    $args = (array)$args;
    $headers = [];
    foreach ((array)($args['headers'] ?? []) as $k => $v) {
        $headers[(string)$k] = (string)$v;
    }
    $body = $args['body'] ?? null;
    if (is_array($body)) {
        $body = http_build_query($body);
        $headers['Content-Type'] ??= 'application/x-www-form-urlencoded; charset=' . get_bloginfo('charset');
    }
    $payload = [
        'op' => 'http_request',
        'method' => strtoupper((string)($args['method'] ?? 'GET')),
        'url' => (string)$url,
        'headers' => (object)$headers,
    ];
    if ($body !== null) {
        $payload['body'] = (string)$body;
    }
    if (isset($args['timeout'])) {
        $payload['timeout_ms'] = (int)round((float)$args['timeout'] * 1000);
    }
    try {
        $res = WprsHost::call($payload);
    } catch (WprsCompatUnsupported $e) {
        throw $e;
    } catch (Throwable $e) {
        return new WP_Error('http_request_failed', $e->getMessage());
    }
    $res = is_array($res) ? $res : [];
    $hdrs = [];
    foreach ((array)($res['headers'] ?? []) as $k => $v) {
        $hdrs[strtolower((string)$k)] = $v;
    }
    return [
        'headers' => $hdrs,
        'body' => (string)($res['body'] ?? ''),
        'response' => ['code' => (int)($res['status'] ?? 0), 'message' => ''],
        'cookies' => [],
        'filename' => null,
    ];
}

function wp_remote_get($url, $args = [])
{
    return wp_remote_request($url, ['method' => 'GET'] + (array)$args);
}

function wp_remote_post($url, $args = [])
{
    return wp_remote_request($url, ['method' => 'POST'] + (array)$args);
}

function wp_remote_head($url, $args = [])
{
    return wp_remote_request($url, ['method' => 'HEAD'] + (array)$args);
}

function wp_remote_retrieve_body($response)
{
    return is_wp_error($response) || !isset($response['body']) ? '' : $response['body'];
}

function wp_remote_retrieve_response_code($response)
{
    return is_wp_error($response) || !isset($response['response']['code']) ? '' : $response['response']['code'];
}

function wp_remote_retrieve_headers($response)
{
    return is_wp_error($response) || !isset($response['headers']) ? [] : $response['headers'];
}

function wp_remote_retrieve_header($response, $header)
{
    $headers = wp_remote_retrieve_headers($response);
    return $headers[strtolower((string)$header)] ?? '';
}

function wp_mail($to, $subject, $message, $headers = '', $attachments = [])
{
    if (!empty($attachments)) {
        WprsCompat::unsupported('wp_mail', 'attachments are not bridged.');
    }
    $to = is_array($to) ? $to : explode(',', (string)$to);
    $headers = is_array($headers) ? $headers : array_filter(explode("\n", str_replace("\r\n", "\n", (string)$headers)));
    try {
        WprsHost::call([
            'op' => 'mail_send',
            'to' => array_values(array_filter(array_map('trim', $to))),
            'subject' => (string)$subject,
            'message' => (string)$message,
            'headers' => array_values(array_map('strval', $headers)),
        ]);
        return true;
    } catch (RuntimeException $e) {
        return false;
    }
}

// =========================================================================
// Formatting and escaping (wp-includes/formatting.php subset)
// =========================================================================

function esc_html($text)
{
    return htmlspecialchars((string)$text, ENT_QUOTES | ENT_SUBSTITUTE, 'UTF-8', false);
}

function esc_attr($text)
{
    return htmlspecialchars((string)$text, ENT_QUOTES | ENT_SUBSTITUTE, 'UTF-8', false);
}

function esc_textarea($text)
{
    return htmlspecialchars((string)$text, ENT_QUOTES, 'UTF-8');
}

function esc_url($url, $protocols = null, $_context = 'display')
{
    $url = str_replace(' ', '%20', ltrim((string)$url));
    $url = (string)preg_replace('|[^a-z0-9-~+_.?#=!&;,/:%@$\|*\'()\[\]\\x80-\\xff]|i', '', $url);
    if ($url === '') {
        return '';
    }
    if (!str_contains($url, ':') && !in_array($url[0], ['/', '#', '?'], true) && !preg_match('/^[a-z0-9-]+?\.php/i', $url)) {
        $url = 'http://' . $url;
    }
    $protocols ??= ['http', 'https', 'ftp', 'ftps', 'mailto', 'news', 'irc', 'irc6', 'ircs', 'gopher', 'nntp', 'feed', 'telnet', 'mms', 'rtsp', 'sms', 'svn', 'tel', 'fax', 'xmpp', 'webcal', 'urn'];
    if (preg_match('/^([^:\/?#]+):/', $url, $m) && !in_array(strtolower($m[1]), $protocols, true)) {
        return '';
    }
    if ($_context === 'display') {
        $url = str_replace(['&amp;', "'"], ['&#038;', '&#039;'], str_replace('&', '&#038;', str_replace('&amp;', '&', $url)));
    }
    return $url;
}

function esc_url_raw($url, $protocols = null)
{
    return esc_url($url, $protocols, 'db');
}

function esc_js($text)
{
    $safe = htmlspecialchars((string)$text, ENT_COMPAT, 'UTF-8', false);
    $safe = (string)preg_replace('/&#(x)?0*(?(1)27|39);?/i', "'", stripslashes($safe));
    $safe = str_replace("\r", '', $safe);
    return str_replace("\n", '\\n', addslashes($safe));
}

function absint($maybeint)
{
    return abs((int)$maybeint);
}

function sanitize_key($key)
{
    return (string)preg_replace('/[^a-z0-9_\-]/', '', strtolower((string)$key));
}

function sanitize_text_field($str)
{
    if (is_object($str) || is_array($str)) {
        return '';
    }
    $str = (string)$str;
    // php-cgi slim WASM builds may lack mbstring; '//u' rejects invalid UTF-8 the same way.
    if (preg_match('//u', $str) !== 1) {
        return '';
    }
    if (str_contains($str, '<')) {
        $str = (string)preg_replace('@<(script|style)[^>]*?>.*?</\\1>@si', '', $str);
        $str = strip_tags($str);
        $str = str_replace("<\n", "&lt;\n", $str);
    }
    $str = (string)preg_replace('/[\r\n\t ]+/', ' ', $str);
    $str = trim($str);
    $found = false;
    while (preg_match('/%[a-f0-9]{2}/i', $str, $match)) {
        $str = str_replace($match[0], '', $str);
        $found = true;
    }
    if ($found) {
        $str = trim((string)preg_replace('/ +/', ' ', $str));
    }
    return $str;
}

function wp_json_encode($value, $flags = 0, $depth = 512)
{
    return json_encode($value, $flags, $depth);
}

function wp_send_json($response, $status_code = null, $flags = 0)
{
    WprsCompat::unsupported('wp_send_json', 'admin-ajax responses are not bridged; register a REST route and return data from its callback.');
}

function wp_kses_post($data)
{
    WprsCompat::unsupported('wp_kses_post', 'KSES runs in the host and is not bridged; escape output with esc_html()/esc_attr()/esc_url().');
}

function wp_kses($content, $allowed_html, $allowed_protocols = [])
{
    WprsCompat::unsupported('wp_kses', 'KSES runs in the host and is not bridged; escape output with esc_html()/esc_attr()/esc_url().');
}

// Translations are deferred: strings are returned untranslated.
function get_locale()
{
    try {
        $lang = get_option('WPLANG', '');
        return is_string($lang) && $lang !== '' ? $lang : 'en_US';
    } catch (Throwable) {
        return 'en_US';
    }
}

function get_user_locale($user = 0)
{
    return get_locale();
}

function wptexturize($text, $reset = false)
{
    $s = (string)$text;
    // Basic WordPress typographic substitutions outside HTML tags.
    return str_replace(['---', '--', '...'], ['&#8212;', '&#8211;', '&#8230;'], $s);
}

function __($text, $domain = 'default')
{
    return $text;
}

function _x($text, $context, $domain = 'default')
{
    return $text;
}

function _n($single, $plural, $number, $domain = 'default')
{
    return (int)$number === 1 ? $single : $plural;
}

function _e($text, $domain = 'default')
{
    echo $text;
}

function esc_html__($text, $domain = 'default')
{
    return esc_html($text);
}

function esc_attr__($text, $domain = 'default')
{
    return esc_attr($text);
}

function esc_html_e($text, $domain = 'default')
{
    echo esc_html($text);
}

function esc_attr_e($text, $domain = 'default')
{
    echo esc_attr($text);
}

function load_plugin_textdomain($domain, $deprecated = false, $plugin_rel_path = false)
{
    return false;
}

function load_theme_textdomain($domain, $path = false)
{
    return false;
}

// =========================================================================
// Theme template tags (classic themes)
// =========================================================================

function add_theme_support($feature, ...$args)
{
    // Accepted with no effect: the host decides theme features.
    return null;
}

function load_template($_template_file, $load_once = true, $args = [])
{
    global $post;
    if ($load_once && !WprsCompat::markTemplateLoaded((string)$_template_file)) {
        return;
    }
    require $_template_file;
}

function locate_template($template_names, $load = false, $load_once = true, $args = [])
{
    $located = WprsCompat::locateTemplate(...array_map('strval', (array)$template_names));
    if ($load && $located !== '') {
        load_template($located, $load_once, $args);
    }
    return $located;
}

function get_header($name = null, $args = [])
{
    do_action('get_header', $name, $args);
    $templates = $name !== null && $name !== '' ? ["header-{$name}.php", 'header.php'] : ['header.php'];
    return locate_template($templates, true, true, $args) === '' ? false : null;
}

function get_footer($name = null, $args = [])
{
    do_action('get_footer', $name, $args);
    $templates = $name !== null && $name !== '' ? ["footer-{$name}.php", 'footer.php'] : ['footer.php'];
    return locate_template($templates, true, true, $args) === '' ? false : null;
}

function get_sidebar($name = null, $args = [])
{
    do_action('get_sidebar', $name, $args);
    $templates = $name !== null && $name !== '' ? ["sidebar-{$name}.php", 'sidebar.php'] : ['sidebar.php'];
    return locate_template($templates, true, true, $args) === '' ? false : null;
}

function get_template_part($slug, $name = null, $args = [])
{
    do_action("get_template_part_{$slug}", $slug, $name, $args);
    $templates = [];
    if ($name !== null && $name !== '') {
        $templates[] = "{$slug}-{$name}.php";
    }
    $templates[] = "{$slug}.php";
    return locate_template($templates, true, false, $args) === '' ? false : null;
}

function wp_head()
{
    echo (string)(WprsCompat::$context['wp_head'] ?? '');
}

function wp_footer()
{
    echo (string)(WprsCompat::$context['wp_footer'] ?? '');
}

function wp_body_open()
{
}

function get_body_class($css_class = '')
{
    $classes = WprsCompat::$context['body_class'] ?? [];
    $classes = is_array($classes) ? array_values($classes) : preg_split('/\s+/', trim((string)$classes), -1, PREG_SPLIT_NO_EMPTY);
    if ($css_class !== '' && $css_class !== []) {
        $extra = is_array($css_class) ? $css_class : preg_split('/\s+/', trim((string)$css_class), -1, PREG_SPLIT_NO_EMPTY);
        $classes = array_merge($classes, $extra);
    }
    return array_values(array_unique(array_map('esc_attr', array_map('strval', $classes))));
}

function body_class($css_class = '')
{
    echo 'class="' . esc_attr(implode(' ', get_body_class($css_class))) . '"';
}

function language_attributes($doctype = 'html')
{
    echo (string)(WprsCompat::$context['site']['language_attributes'] ?? 'lang="en-US"');
}

function get_bloginfo($show = '', $filter = 'raw')
{
    $site = is_array(WprsCompat::$context['site'] ?? null) ? WprsCompat::$context['site'] : [];
    switch ($show) {
        case 'url':
        case 'wpurl':
            return home_url();
        case 'description':
            return (string)($site['description'] ?? get_option('blogdescription', ''));
        case 'charset':
            return 'UTF-8';
        case 'html_type':
            return 'text/html';
        case 'language':
            return 'en-US';
        case 'stylesheet_url':
            return get_stylesheet_uri();
        case 'stylesheet_directory':
        case 'template_directory':
        case 'template_url':
            return WprsCompat::themeUri();
        case 'name':
        default:
            return (string)($site['name'] ?? get_option('blogname', ''));
    }
}

function bloginfo($show = '')
{
    echo get_bloginfo($show, 'display');
}

function wp_get_document_title()
{
    return (string)(WprsCompat::$context['document_title'] ?? get_bloginfo('name'));
}

function have_posts()
{
    return WprsCompat::havePosts();
}

function the_post()
{
    WprsCompat::thePost();
}

function rewind_posts()
{
    WprsCompat::rewindPosts();
}

function in_the_loop()
{
    return WprsCompat::inTheLoop();
}

function get_the_ID()
{
    $row = WprsCompat::postRow();
    return $row === null ? false : (int)($row['id'] ?? 0);
}

function the_ID()
{
    echo get_the_ID();
}

function get_the_title($post = 0)
{
    $row = WprsCompat::postRow($post);
    // The host already applied 'the_title' when it built the context.
    return $row === null ? '' : (string)($row['title'] ?? '');
}

function the_title($before = '', $after = '', $display = true)
{
    $title = get_the_title();
    if ($title === '') {
        return null;
    }
    $title = $before . $title . $after;
    if ($display) {
        echo $title;
        return null;
    }
    return $title;
}

function the_title_attribute($args = '')
{
    echo esc_attr(strip_tags(get_the_title()));
}

function get_the_content($more_link_text = null, $strip_teaser = false, $post = null)
{
    $row = WprsCompat::postRow($post);
    return $row === null ? '' : (string)($row['content'] ?? '');
}

function the_content($more_link_text = null, $strip_teaser = false)
{
    // The host already applied 'the_content' when it built the context.
    echo get_the_content($more_link_text, $strip_teaser);
}

function get_the_excerpt($post = null)
{
    $row = WprsCompat::postRow($post);
    return $row === null ? '' : (string)($row['excerpt'] ?? '');
}

function the_excerpt()
{
    echo get_the_excerpt();
}

function get_permalink($post = 0, $leavename = false)
{
    $row = WprsCompat::postRow($post);
    return $row === null ? false : (string)($row['permalink'] ?? $row['link'] ?? '');
}

function get_the_permalink($post = 0, $leavename = false)
{
    return get_permalink($post, $leavename);
}

function the_permalink($post = 0)
{
    echo esc_url(get_permalink($post));
}

function get_post_type($post = null)
{
    $row = WprsCompat::postRow($post);
    return $row === null ? false : (string)($row['post_type'] ?? 'post');
}

function get_the_date($format = '', $post = null)
{
    $row = WprsCompat::postRow($post);
    if ($row === null) {
        return false;
    }
    $raw = (string)($row['date'] ?? '');
    if ($format === '' || $raw === '') {
        return $raw;
    }
    $ts = strtotime($raw . ' UTC');
    return $ts === false ? $raw : gmdate((string)$format, $ts);
}

function the_date($format = '', $before = '', $after = '', $display = true)
{
    $out = $before . get_the_date($format) . $after;
    if ($display) {
        echo $out;
        return null;
    }
    return $out;
}

function wprs_compat_query_flag(string $flag): bool
{
    return !empty(WprsCompat::$context['query'][$flag]);
}

function is_home()
{
    return wprs_compat_query_flag('is_home');
}

function is_singular($post_types = '')
{
    if ($post_types !== '' && $post_types !== []) {
        return wprs_compat_query_flag('is_singular') && in_array(get_post_type(), (array)$post_types, true);
    }
    return wprs_compat_query_flag('is_singular');
}

function is_single($post = '')
{
    return wprs_compat_query_flag('is_singular') && !wprs_compat_query_flag('is_page') && ($post === '' || $post === []);
}

function is_page($page = '')
{
    return wprs_compat_query_flag('is_page') && ($page === '' || $page === []);
}

function is_archive()
{
    return wprs_compat_query_flag('is_archive');
}

function is_search()
{
    return wprs_compat_query_flag('is_search');
}

function is_404()
{
    return wprs_compat_query_flag('is_404');
}

// =========================================================================
// Explicitly unsupported APIs
// =========================================================================

function is_admin()
{
    WprsCompat::unsupported('is_admin', 'the guest manifest is built once, outside any request, so hooks must not be registered conditionally. Register admin behaviour on admin_* hooks unconditionally.');
}

function is_front_page()
{
    WprsCompat::unsupported('is_front_page', 'the host template context does not carry the front-page flag yet.');
}

/** Port of wp_parse_args() (wp-includes/functions.php). */
function wp_parse_args($args, $defaults = [])
{
    if (is_object($args)) {
        $parsed_args = get_object_vars($args);
    } elseif (is_array($args)) {
        $parsed_args = &$args;
    } else {
        wp_parse_str((string)$args, $parsed_args);
    }
    if (is_array($defaults) && $defaults) {
        return array_merge($defaults, $parsed_args);
    }
    return $parsed_args;
}

/** Port of wp_parse_str() (wp-includes/formatting.php). */
function wp_parse_str($input_string, &$result)
{
    parse_str((string)$input_string, $result);
    $result = apply_filters('wp_parse_str', $result);
}

/**
 * Port of get_post() (wp-includes/post.php) over the host `get_post` op.
 * Only the 'raw' filter is bridged. ARRAY_A/ARRAY_N go through
 * WP_Post::to_array(), which needs post ancestors and terms, so they throw.
 */
function get_post($post = null, $output = OBJECT, $filter = 'raw')
{
    if (empty($post) && isset($GLOBALS['post'])) {
        $post = $GLOBALS['post'];
    }

    if ($post instanceof WP_Post) {
        $_post = $post;
    } elseif (is_object($post)) {
        if (empty($post->filter)) {
            // sanitize_post($post, 'raw'): casts the int fields, sets filter.
            $raw = clone $post;
            foreach (['ID', 'post_parent', 'menu_order'] as $field) {
                if (isset($raw->$field)) {
                    $raw->$field = (int)$raw->$field;
                }
            }
            $raw->filter = 'raw';
            $_post = new WP_Post($raw);
        } elseif ('raw' === $post->filter) {
            $_post = new WP_Post($post);
        } elseif (isset($post->ID)) {
            $_post = WP_Post::get_instance((int)$post->ID);
        } else {
            $_post = null;
        }
    } elseif (is_numeric($post)) {
        $_post = WP_Post::get_instance((int)$post);
    } else {
        $_post = null;
    }

    if (!$_post) {
        return null;
    }

    $_post = $_post->filter($filter);
    if (!$_post) {
        return null;
    }

    if (ARRAY_A === $output) {
        return $_post->to_array();
    } elseif (ARRAY_N === $output) {
        return array_values($_post->to_array());
    }

    return $_post;
}

function get_posts($args = null)
{
    require_once __DIR__ . '/wp-compat-posts.php';
    return wprs_compat_get_posts($args);
}

function query_posts($query)
{
    WprsCompat::unsupported('query_posts', 'replacing the main query is not supported.');
}

function get_post_meta($post_id, $key = '', $single = false)
{
    if (!is_numeric($post_id) || (int)$post_id === 0) {
        return false;
    }
    if (!$single || $key === '') {
        WprsCompat::unsupported('get_post_meta', 'only a named key with $single = true is supported; multi-value reads require all metadata rows.');
    }
    $value = WprsHost::call(['op' => 'get_post_meta', 'post_id' => abs((int)$post_id), 'key' => (string)$key]);
    return $value === null ? '' : maybe_unserialize($value);
}

function update_post_meta($post_id, $meta_key, $meta_value, $prev_value = '')
{
    WprsCompat::unsupported('update_post_meta', 'post meta is not mapped yet; use WprsHost::call([\'op\' => \'update_post_meta\', ...]).');
}

function register_post_type($post_type, $args = [])
{
    WprsCompat::unsupported('register_post_type', 'content types are registered by the host, not by PHP guests.');
}

function register_taxonomy($taxonomy, $object_type, $args = [])
{
    WprsCompat::unsupported('register_taxonomy', 'taxonomies are registered by the host, not by PHP guests.');
}

function add_menu_page(...$args)
{
    WprsCompat::unsupported('add_menu_page', 'admin pages are declared in the manifest at load time; use WprsApp::addAdminPage().');
}

function add_submenu_page(...$args)
{
    WprsCompat::unsupported('add_submenu_page', 'admin pages are declared in the manifest at load time; use WprsApp::addAdminPage().');
}

function add_options_page(...$args)
{
    WprsCompat::unsupported('add_options_page', 'admin pages are declared in the manifest at load time; use WprsApp::addAdminPage().');
}

function register_setting(...$args)
{
    WprsCompat::unsupported('register_setting', 'the Settings API is not bridged.');
}

function add_settings_section(...$args)
{
    WprsCompat::unsupported('add_settings_section', 'the Settings API is not bridged.');
}

function add_settings_field(...$args)
{
    WprsCompat::unsupported('add_settings_field', 'the Settings API is not bridged.');
}

function add_meta_box(...$args)
{
    WprsCompat::unsupported('add_meta_box', 'meta boxes are declared in the manifest; the PHP SDK does not expose them yet.');
}

function register_block_type($block_type, $args = [])
{
    WprsCompat::unsupported('register_block_type', 'blocks are declared in the manifest; the PHP SDK does not expose dynamic blocks yet.');
}

function wp_schedule_event(...$args)
{
    WprsCompat::unsupported('wp_schedule_event', 'cron tasks are declared in the manifest; the PHP SDK does not expose them yet.');
}

function wp_schedule_single_event(...$args)
{
    WprsCompat::unsupported('wp_schedule_single_event', 'cron tasks are declared in the manifest; the PHP SDK does not expose them yet.');
}

function wp_add_inline_script(...$args)
{
    WprsCompat::unsupported('wp_add_inline_script', 'inline script attachment is not bridged; enqueue a file instead.');
}

function wp_add_inline_style(...$args)
{
    WprsCompat::unsupported('wp_add_inline_style', 'inline style attachment is not bridged; enqueue a file instead.');
}

function add_rewrite_rule(...$args)
{
    WprsCompat::unsupported('add_rewrite_rule', 'rewrite rules are owned by the host.');
}

function wp_nav_menu($args = [])
{
    WprsCompat::unsupported('wp_nav_menu', 'menus are not in the theme template context yet.');
}

function dynamic_sidebar($index = 1)
{
    WprsCompat::unsupported('dynamic_sidebar', 'widgets are not bridged.');
}

function register_sidebar($args = [])
{
    WprsCompat::unsupported('register_sidebar', 'widgets are not bridged.');
}

function register_nav_menus($locations = [])
{
    WprsCompat::unsupported('register_nav_menus', 'menus are not bridged.');
}

function comments_template($file = '/comments.php', $separate_comments = false)
{
    WprsCompat::unsupported('comments_template', 'comments are not in the theme template context yet.');
}

if (!defined('OBJECT')) {
    define('OBJECT', 'OBJECT');
}
if (!defined('ARRAY_A')) {
    define('ARRAY_A', 'ARRAY_A');
}
if (!defined('ARRAY_N')) {
    define('ARRAY_N', 'ARRAY_N');
}
