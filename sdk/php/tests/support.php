<?php
/**
 * Test support for the WPRS PHP compat layer: a small in-process stand-in for
 * the WPRS host. It answers `host_call` operations the way
 * `crates/wprs-wasm/src/host.rs` does and re-dispatches `do_action` /
 * `apply_filters` into the guest's own manifest handlers by priority.
 */
declare(strict_types=1);

final class FakeHost
{
    /** @var array<string, string> */
    public array $options = [];
    /** @var list<array<string, mixed>> */
    public array $calls = [];
    /** @var array<string, mixed> */
    public array $manifest;
    public mixed $currentUser = ['id' => 0];
    /** @var list<string> */
    public array $caps = [];
    /** @var array<string, mixed>|null */
    public ?array $httpResponse = null;
    /**
     * Rows in the host post wire format (`sql_row_to_post_json` in
     * crates/wprs-runtime/src/dropin.rs).
     *
     * @var list<array<string, mixed>>
     */
    public array $posts = [];

    public function __construct(public WprsApp $app)
    {
        $this->manifest = $app->handle(['mode' => 'manifest']);
        WprsHost::$transport = fn (array $p): array => $this->call($p);
    }

    /** @param array<string, mixed> $payload */
    public function dispatch(string $handler, array $payload): mixed
    {
        $resp = $this->app->handle(['handler' => $handler, 'payload' => $payload]);
        if (empty($resp['ok'])) {
            throw new RuntimeException('guest error: ' . (string)($resp['error'] ?? '?'));
        }
        return $resp['data'] ?? null;
    }

    /** @return list<array{hook:string, priority:int, handler:string}> */
    private function subs(string $kind, string $hook): array
    {
        $subs = array_values(array_filter($this->manifest[$kind], fn ($s) => $s['hook'] === $hook));
        usort($subs, fn ($a, $b) => $a['priority'] <=> $b['priority']);
        return $subs;
    }

    /** @param list<mixed> $args */
    public function applyFilters(string $hook, mixed $value, array $args = []): mixed
    {
        foreach ($this->subs('filters', $hook) as $s) {
            $value = $this->dispatch($s['handler'], ['hook' => $hook, 'value' => $value, 'args' => $args]);
        }
        return $value;
    }

    /** @param list<mixed> $args */
    public function doAction(string $hook, array $args = []): void
    {
        foreach ($this->subs('actions', $hook) as $s) {
            $this->dispatch($s['handler'], ['hook' => $hook, 'args' => $args]);
        }
    }

    /** Find the handler id of a manifest entry by field match. */
    public function handler(string $list, string $field, string $value): string
    {
        foreach ($this->manifest[$list] as $e) {
            if (($e[$field] ?? null) === $value) {
                return $e['handler'];
            }
        }
        throw new RuntimeException("no {$list} entry with {$field}={$value}");
    }

    /**
     * @param array<string, mixed> $p
     * @return array<string, mixed>
     */
    public function call(array $p): array
    {
        $this->calls[] = $p;
        $ok = fn (mixed $d = null): array => ['ok' => true, 'data' => $d];
        switch ($p['op']) {
            case 'log':
                return $ok();
            case 'site_url':
                return $ok('https://example.test');
            case 'admin_url':
                return $ok('https://example.test/wp-admin/' . $p['path']);
            case 'get_option':
                return $ok($this->options[$p['name']] ?? null);
            case 'get_post_meta':
                if ($p['post_id'] === 7 && $p['key'] === '_wp_page_template') {
                    return $ok('tpl-wide.php');
                }
                return $ok($p['post_id'] === 7 && $p['key'] === 'labels' ? serialize(['one']) : null);
            case 'get_post':
                foreach ($this->posts as $row) {
                    if ($row['id'] === $p['id']) {
                        return $ok($row);
                    }
                }
                return $ok(null);
            case 'query_posts':
                return $ok($this->queryPosts($p['args'] ?? []));
            case 'update_option':
                if (!is_string($p['value'])) {
                    return ['ok' => false, 'error' => 'invalid host_call payload: value must be a string'];
                }
                $this->options[$p['name']] = $p['value'];
                return $ok();
            case 'delete_option':
                unset($this->options[$p['name']]);
                return $ok();
            case 'get_transient':
                return $ok($this->options['_transient_' . $p['name']] ?? null);
            case 'set_transient':
                $this->options['_transient_' . $p['name']] = $p['value'];
                return $ok();
            case 'current_user':
                return $ok($this->currentUser);
            case 'current_user_can':
                return $ok(in_array($p['capability'], $this->caps, true));
            case 'create_nonce':
                return $ok('nonce-' . $p['action']);
            case 'verify_nonce':
                return $ok($p['nonce'] === 'nonce-' . $p['action']);
            case 'apply_filters':
                return $ok($this->applyFilters($p['hook'], $p['value'], $p['args']));
            case 'do_action':
                $this->doAction($p['hook'], $p['args']);
                return $ok();
            case 'enqueue_script':
            case 'enqueue_style':
            case 'add_head_html':
            case 'mail_send':
                return $ok();
            case 'http_request':
                return $this->httpResponse === null
                    ? ['ok' => false, 'error' => 'permission denied: http']
                    : $ok($this->httpResponse);
        }
        return ['ok' => false, 'error' => 'FakeHost: unhandled op ' . $p['op']];
    }

    /**
     * Mirrors `query_posts` in crates/wprs-runtime/src/dropin.rs: one type,
     * one status, post_date DESC, integer limit clamped to 1..200 (non-int
     * values fall back to 20), integer offset.
     *
     * @param array<string, mixed> $a
     * @return list<array<string, mixed>>
     */
    private function queryPosts(array $a): array
    {
        $type = is_string($a['post_type'] ?? null) ? $a['post_type'] : 'post';
        $status = is_string($a['post_status'] ?? null) ? $a['post_status'] : 'publish';
        $limit = max(1, min(200, is_int($a['posts_per_page'] ?? null) ? $a['posts_per_page'] : 20));
        $offset = max(0, is_int($a['offset'] ?? null) ? $a['offset'] : 0);
        $rows = array_values(array_filter($this->posts, fn ($r) => $r['post_type'] === $type && $r['status'] === $status));
        usort($rows, fn ($x, $y) => strcmp($y['date'], $x['date']));
        return array_slice($rows, $offset, $limit);
    }

    /** @return list<array<string, mixed>> */
    public function callsOf(string $op): array
    {
        return array_values(array_filter($this->calls, fn ($c) => $c['op'] === $op));
    }
}

final class T
{
    public static int $pass = 0;
    /** @var list<string> */
    public static array $fail = [];

    public static function eq(mixed $expected, mixed $actual, string $label): void
    {
        if ($expected === $actual) {
            self::$pass++;
            return;
        }
        self::$fail[] = $label . "\n    expected: " . var_export($expected, true) . "\n    actual:   " . var_export($actual, true);
    }

    public static function ok(bool $cond, string $label): void
    {
        self::eq(true, $cond, $label);
    }

    public static function contains(string $needle, string $haystack, string $label): void
    {
        self::ok(str_contains($haystack, $needle), $label . " (missing '{$needle}' in: " . substr($haystack, 0, 400) . ')');
    }

    public static function throws(string $class, callable $fn, string $label, string $messagePart = ''): void
    {
        try {
            $fn();
        } catch (Throwable $e) {
            self::ok($e instanceof $class && ($messagePart === '' || str_contains($e->getMessage(), $messagePart)), $label . ' (got ' . $e::class . ': ' . $e->getMessage() . ')');
            return;
        }
        self::$fail[] = $label . ' (nothing thrown)';
    }

    public static function finish(string $name): void
    {
        foreach (self::$fail as $f) {
            fwrite(STDERR, "FAIL {$name}: {$f}\n");
        }
        echo sprintf("%s: %d passed, %d failed\n", $name, self::$pass, count(self::$fail));
        exit(self::$fail === [] ? 0 : 1);
    }
}
