<?php
/**
 * WPRS Guest SDK for PHP 8.x running inside sandboxed WASI (`php-cgi-8.x-slim.wasm`).
 *
 * Communicates strictly through the in-memory `/wprs/` virtual mount:
 *   - `/wprs/request`   (read-only): incoming JSON manifest/dispatch request
 *   - `/wprs/response`  (write-only): outgoing JSON response (isolated from stdout/echo)
 *   - `/wprs/host_call` (read-write RPC): permission-checked `wprs_v1::host_call`
 */
declare(strict_types=1);

final class WprsHost
{
    /**
     * Invoke any `wprs_v1::host_call` operation (`do_action`, `apply_filters`,
     * `get_option`, `update_option`, `db_query`, `get_post`, `render_view`, etc.).
     *
     * @param array<string, mixed> $payload
     * @return mixed
     */
    public static function call(array $payload): mixed
    {
        $fh = @fopen('/wprs/host_call', 'r+');
        if ($fh === false) {
            throw new RuntimeException('Failed to open /wprs/host_call');
        }
        $encoded = json_encode($payload, JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE);
        if ($encoded === false) {
            fclose($fh);
            throw new RuntimeException('Failed to encode host_call payload');
        }
        fwrite($fh, $encoded);
        fflush($fh);
        $raw = stream_get_contents($fh);
        fclose($fh);

        if ($raw === false || $raw === '') {
            throw new RuntimeException('Empty response from /wprs/host_call');
        }
        $resp = json_decode($raw, true);
        if (!is_array($resp)) {
            throw new RuntimeException('Invalid JSON from /wprs/host_call');
        }
        if (empty($resp['ok'])) {
            throw new RuntimeException((string)($resp['error'] ?? 'wprs host_call failed'));
        }
        return $resp['data'] ?? null;
    }

    public static function log(string $level, string $message): void
    {
        self::call(['op' => 'log', 'level' => $level, 'message' => $message]);
    }

    public static function siteUrl(): string
    {
        return (string)self::call(['op' => 'site_url']);
    }

    public static function doAction(string $hook, mixed ...$args): void
    {
        self::call(['op' => 'do_action', 'hook' => $hook, 'args' => array_values($args)]);
    }

    public static function applyFilters(string $hook, mixed $value, mixed ...$args): mixed
    {
        return self::call([
            'op' => 'apply_filters',
            'hook' => $hook,
            'value' => $value,
            'args' => array_values($args),
        ]);
    }

    public static function getOption(string $name): ?string
    {
        $val = self::call(['op' => 'get_option', 'name' => $name]);
        return $val === null ? null : (string)$val;
    }

    public static function updateOption(string $name, string $value): void
    {
        self::call(['op' => 'update_option', 'name' => $name, 'value' => $value]);
    }

    public static function deleteOption(string $name): void
    {
        self::call(['op' => 'delete_option', 'name' => $name]);
    }

    /** @param list<mixed> $params */
    public static function dbQuery(string $sql, array $params = []): array
    {
        $rows = self::call(['op' => 'db_query', 'sql' => $sql, 'params' => array_values($params)]);
        return is_array($rows) ? $rows : [];
    }

    /** @param list<mixed> $params */
    public static function dbExecute(string $sql, array $params = []): array
    {
        $res = self::call(['op' => 'db_execute', 'sql' => $sql, 'params' => array_values($params)]);
        return is_array($res) ? $res : [];
    }

    public static function getPost(int $id): ?array
    {
        $post = self::call(['op' => 'get_post', 'id' => $id]);
        return is_array($post) ? $post : null;
    }

    /** @param array<string, mixed> $context */
    public static function renderView(string $template, array $context = []): string
    {
        return (string)self::call([
            'op' => 'render_view',
            'template' => $template,
            'context' => (object)$context,
        ]);
    }

    public static function scfGetField(int $postId, string $name): mixed
    {
        return self::call(['op' => 'scf_get_field', 'post_id' => $postId, 'name' => $name]);
    }

    public static function commerceGetProduct(int $id): ?array
    {
        $p = self::call(['op' => 'commerce_get_product', 'id' => $id]);
        return is_array($p) ? $p : null;
    }

    /** @param array<string, string> $headers */
    public static function httpRequest(
        string $method,
        string $url,
        array $headers = [],
        ?string $body = null
    ): array {
        $payload = [
            'op' => 'http_request',
            'method' => $method,
            'url' => $url,
            'headers' => (object)$headers,
        ];
        if ($body !== null) {
            $payload['body'] = $body;
        }
        $res = self::call($payload);
        return is_array($res) ? $res : [];
    }
}

final class WprsApp
{
    public const ABI_VERSION = 1;

    private int $nextId = 0;

    /** @var array<string, callable> */
    private array $handlers = [];

    /** @var array<string, mixed> */
    private array $manifest;

    private function __construct(string $kind, string $slug, string $name, string $version)
    {
        $this->manifest = [
            'abi_version' => self::ABI_VERSION,
            'kind' => $kind,
            'slug' => $slug,
            'name' => $name,
            'version' => $version,
            'actions' => [],
            'filters' => [],
            'rest_routes' => [],
            'shortcodes' => [],
            'admin_pages' => [],
            'template_controllers' => [],
            'template_renderers' => [],
        ];
    }

    public static function plugin(string $slug, string $name, string $version): self
    {
        return new self('plugin', $slug, $name, $version);
    }

    public static function theme(string $slug, string $name, string $version): self
    {
        return new self('theme', $slug, $name, $version);
    }

    private function reg(string $prefix, callable $fn): string
    {
        $this->nextId++;
        $id = $prefix . '_' . $this->nextId;
        $this->handlers[$id] = $fn;
        return $id;
    }

    public function onActivate(callable $fn): self
    {
        $this->manifest['has_activate'] = true;
        $this->handlers['__activate'] = $fn;
        return $this;
    }

    public function onDeactivate(callable $fn): self
    {
        $this->manifest['has_deactivate'] = true;
        $this->handlers['__deactivate'] = $fn;
        return $this;
    }

    public function addAction(string $hook, int $priority, callable $fn): self
    {
        $handler = $this->reg('action', $fn);
        $this->manifest['actions'][] = [
            'hook' => $hook,
            'priority' => $priority,
            'handler' => $handler,
        ];
        return $this;
    }

    public function addFilter(string $hook, int $priority, callable $fn): self
    {
        $handler = $this->reg('filter', $fn);
        $this->manifest['filters'][] = [
            'hook' => $hook,
            'priority' => $priority,
            'handler' => $handler,
        ];
        return $this;
    }

    /** @param list<string> $methods */
    public function addRestRoute(string $namespace, string $route, array $methods, callable $fn): self
    {
        $handler = $this->reg('rest', $fn);
        $this->manifest['rest_routes'][] = [
            'namespace' => $namespace,
            'route' => $route,
            'methods' => array_values($methods),
            'handler' => $handler,
        ];
        return $this;
    }

    public function addShortcode(string $tag, callable $fn): self
    {
        $handler = $this->reg('shortcode', $fn);
        $this->manifest['shortcodes'][] = ['tag' => $tag, 'handler' => $handler];
        return $this;
    }

    public function addAdminPage(
        string $slug,
        string $pageTitle,
        string $menuTitle,
        string $capability,
        callable $fn
    ): self {
        $handler = $this->reg('admin', $fn);
        $this->manifest['admin_pages'][] = [
            'slug' => $slug,
            'page_title' => $pageTitle,
            'menu_title' => $menuTitle,
            'capability' => $capability,
            'handler' => $handler,
        ];
        return $this;
    }

    public function addTemplateController(string $template, callable $fn): self
    {
        $handler = $this->reg('ctrl', $fn);
        $this->manifest['template_controllers'][] = ['template' => $template, 'handler' => $handler];
        return $this;
    }

    public function addTemplateRenderer(string $template, callable $fn): self
    {
        $handler = $this->reg('render', $fn);
        $this->manifest['template_renderers'][] = ['template' => $template, 'handler' => $handler];
        return $this;
    }

    /**
     * Execute the manifest or dispatch request from `/wprs/request` and write the
     * JSON result to `/wprs/response`.
     */
    public function run(): void
    {
        $mode = getenv('WPRS_MODE') ?: '';
        $reqRaw = @file_get_contents('/wprs/request');
        $req = is_string($reqRaw) && $reqRaw !== '' ? json_decode($reqRaw, true) : [];
        if (!is_array($req)) {
            $req = [];
        }

        if ($mode === 'manifest' || ($req['mode'] ?? null) === 'manifest') {
            self::writeResponse($this->manifest);
            return;
        }

        $handler = (string)($req['handler'] ?? '');
        $payload = is_array($req['payload'] ?? null) ? $req['payload'] : [];
        if (!isset($this->handlers[$handler])) {
            self::writeResponse(['ok' => false, 'error' => "unknown handler: {$handler}"]);
            return;
        }

        try {
            $data = ($this->handlers[$handler])($payload);
            self::writeResponse(['ok' => true, 'data' => $data]);
        } catch (Throwable $e) {
            self::writeResponse(['ok' => false, 'error' => $e->getMessage()]);
        }
    }

    /** @return array<string, mixed> */
    public static function restJson(int $status, mixed $body): array
    {
        return ['status' => $status, 'body' => $body];
    }

    /** @return array<string, string> */
    public static function adminHtml(string $title, string $html): array
    {
        return ['title' => $title, 'html' => $html];
    }

    /**
     * @param array<string, string> $headers
     * @return array<string, mixed>
     */
    public static function themeHtml(string $html, int $status = 200, array $headers = []): array
    {
        return ['status' => $status, 'html' => $html, 'headers' => (object)$headers];
    }

    /** Escape plain text safely for HTML output. */
    public static function e(mixed $value): string
    {
        return htmlspecialchars((string)($value ?? ''), ENT_QUOTES | ENT_SUBSTITUTE, 'UTF-8');
    }

    /**
     * Render a real PHP template file (e.g. `__DIR__ . '/templates/single.php'`)
     * with `$vars` extracted into local scope via output buffering.
     *
     * @param array<string, mixed> $vars
     */
    public static function renderTemplate(string $file, array $vars = []): string
    {
        if (!is_file($file)) {
            throw new RuntimeException("PHP template not found: {$file}");
        }
        $render = static function (string $__wprs_file, array $__wprs_vars): string {
            extract($__wprs_vars, EXTR_SKIP);
            ob_start();
            try {
                include $__wprs_file;
                return (string)ob_get_clean();
            } catch (Throwable $e) {
                ob_end_clean();
                throw $e;
            }
        };
        return $render($file, $vars);
    }

    /**
     * Wrap body HTML in a complete WordPress HTML5 document with `<title>`,
     * `wp_head`, `body_class`, and `wp_footer`.
     *
     * @param array<string, mixed> $context
     */
    public static function page(array $context, string $body, ?string $title = null, string $lang = 'en'): string
    {
        $post = is_array($context['post'] ?? null) ? $context['post'] : [];
        $site = is_array($context['site'] ?? null) ? $context['site'] : [];
        if ($title === null) {
            $postTitle = (string)($post['title'] ?? '');
            $siteName = (string)($site['name'] ?? '');
            $title = $postTitle !== '' && $siteName !== ''
                ? "{$postTitle} — {$siteName}"
                : ($postTitle !== '' ? $postTitle : $siteName);
        }
        $safeTitle = self::e($title);
        $safeLang = self::e($lang);
        $bodyClass = self::e((string)($context['body_class'] ?? ''));
        $wpHead = (string)($context['wp_head'] ?? '');
        $wpFooter = (string)($context['wp_footer'] ?? '');
        return "<!doctype html><html lang=\"{$safeLang}\"><head><meta charset=\"utf-8\" />"
            . "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\" />"
            . "<title>{$safeTitle}</title>{$wpHead}</head>"
            . "<body class=\"{$bodyClass}\">{$body}{$wpFooter}</body></html>";
    }

    /** @param array<string, mixed> $obj */
    private static function writeResponse(array $obj): void
    {
        $json = json_encode($obj, JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE);
        if ($json === false) {
            $json = '{"ok":false,"error":"failed to encode PHP response as JSON"}';
        }
        $fh = fopen('/wprs/response', 'w');
        if ($fh !== false) {
            fwrite($fh, $json);
            fclose($fh);
        }
    }
}

function wprs_rest_json(int $status, mixed $body): array
{
    return ['status' => $status, 'body' => $body];
}

function wprs_admin_html(string $title, string $html): array
{
    return ['title' => $title, 'html' => $html];
}

/** @param array<string, string> $headers */
function wprs_theme_html(string $html, int $status = 200, array $headers = []): array
{
    return ['status' => $status, 'html' => $html, 'headers' => (object)$headers];
}
