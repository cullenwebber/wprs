<?php
/**
 * Run the PHP compat layer tests with any PHP >= 8.1 CLI:
 *
 *     php sdk/php/tests/run.php
 *
 * Each case runs in its own process because the adapter keeps per-process
 * state, exactly as each WASI dispatch is a fresh PHP process.
 */
declare(strict_types=1);

$php = PHP_BINARY;
$dir = __DIR__;
$cases = [
    [$dir . '/plugin_test.php'],
    [$dir . '/theme_test.php', 'manifest'],
    [$dir . '/theme_test.php', 'single'],
    [$dir . '/theme_test.php', 'index'],
    [$dir . '/theme_test.php', 'fallback'],
    [$dir . '/posts_test.php', 'plugin'],
    [$dir . '/posts_test.php', 'pre_get_posts'],
    [$dir . '/posts_test.php', 'theme'],
];

$failed = 0;
foreach ($cases as $case) {
    $cmd = escapeshellarg($php) . ' -d display_errors=stderr -d error_reporting=-1 ' . implode(' ', array_map('escapeshellarg', $case)) . ' 2>&1';
    $out = [];
    exec($cmd, $out, $code);
    echo implode("\n", $out), "\n";
    // Any PHP notice or warning is a failure too.
    if ($code !== 0 || preg_grep('/^(PHP )?(Warning|Notice|Deprecated|Fatal error)/', $out)) {
        $failed++;
    }
}

echo $failed === 0 ? "OK\n" : "{$failed} case(s) failed\n";
exit($failed === 0 ? 0 : 1);
