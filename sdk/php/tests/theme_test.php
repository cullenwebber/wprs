<?php
// Loads an unmodified classic theme (style.css + functions.php + templates)
// through the compat layer. Templates use require_once for header/footer as
// WordPress does, so each render case runs in its own process:
//   php theme_test.php manifest|single|index|fallback
require __DIR__ . '/../wp-compat.php';
require __DIR__ . '/support.php';

$themeDir = __DIR__ . '/fixtures/hello-theme';
WprsCompat::begin('theme', $themeDir);
require $themeDir . '/functions.php';
$host = new FakeHost(WprsCompat::app());
$m = $host->manifest;
$case = $argv[1] ?? 'manifest';

$context = [
    'template' => 'single',
    'document_title' => 'First &#8211; Hello Site',
    'site' => [
        'name' => 'Hello Site',
        'description' => 'Just <a> test',
        'url' => 'https://example.test',
        'language_attributes' => 'lang="en-US"',
    ],
    'theme' => ['slug' => 'hello-theme', 'uri' => 'https://example.test/wp-content/themes/hello-theme'],
    'query' => ['is_singular' => true, 'is_404' => false],
    'post' => ['id' => 7, 'title' => 'First', 'content' => '<p>Body</p>', 'permalink' => 'https://example.test/first/', 'post_type' => 'post', 'date' => '2026-03-04 05:06:07'],
    'posts' => [],
    'body_class' => ['single', 'postid-7'],
    'wp_head' => '<meta name="x-head">',
    'wp_footer' => '<script id="x-foot"></script>',
];

$render = function (array $payload) use ($host, $m): string {
    $h = $m['template_renderers'][0]['handler'];
    return (string)$host->dispatch($h, $payload);
};

switch ($case) {
    case 'manifest':
        T::eq('theme', $m['kind'], 'manifest kind');
        T::eq('hello-theme', $m['slug'], 'slug');
        T::eq('Hello Classic', $m['name'], 'Theme Name header');
        T::eq('0.4.0', $m['version'], 'Version header');
        T::eq(['index', 'single'], array_column($m['template_renderers'], 'template'), 'renderers: top-level templates only, partials excluded');
        T::eq(['after_setup_theme', 'wp_enqueue_scripts'], array_column($m['actions'], 'hook'), 'functions.php actions');
        T::eq([99], array_column($m['filters'], 'priority'), 'functions.php filter');
        $host->doAction('after_setup_theme');
        T::eq(0, count($host->callsOf('log')), 'add_theme_support accepted silently');
        $host->doAction('wp_enqueue_scripts');
        $style = $host->callsOf('enqueue_style')[0] ?? [];
        T::eq('https://example.test/wp-content/themes/hello-theme/style.css?ver=0.4.0', $style['src'] ?? null, 'enqueue theme stylesheet');
        T::eq(20, $host->applyFilters('excerpt_length', 55), 'theme filter');
        break;

    case 'single':
        $html = $render(['template' => 'single', 'candidates' => ['single-post', 'single', 'singular', 'index'], 'context' => $context]);
        T::contains('<html lang="en-US">', $html, 'language_attributes');
        T::contains('<meta charset="UTF-8">', $html, 'bloginfo charset');
        T::contains('<title>First &#8211; Hello Site</title>', $html, 'document title');
        T::contains('<meta name="x-head">', $html, 'wp_head');
        T::contains('<body class="single postid-7 hello">', $html, 'body_class');
        T::contains('<a href="https://example.test/">Hello Site</a>', $html, 'home_url + bloginfo name');
        T::contains('<article id="post-7">', $html, 'the_ID');
        T::contains('<h1>First</h1>', $html, 'the_title before/after');
        T::contains('<p class="meta">2026</p>', $html, 'get_the_date format');
        T::contains('data-label="via-args" data-global="7"><p>Body</p></div>', $html, 'get_template_part with $args and global $post');
        T::contains('<footer>Just &lt;a&gt; test</footer>', $html, 'get_bloginfo description');
        T::contains('<script id="x-foot"></script>', $html, 'wp_footer');
        T::eq(1, substr_count($html, '<article'), 'one loop iteration');
        T::eq(['get_header', 'get_template_part_parts/content', 'get_footer'], array_column($host->callsOf('do_action'), 'hook'), 'template actions fired through host');
        break;

    case 'index':
        $ctx = $context;
        $ctx['query'] = ['is_home' => true];
        $ctx['posts'] = [
            ['id' => 1, 'title' => 'One', 'permalink' => 'https://example.test/one/'],
            ['id' => 2, 'title' => 'Two & more', 'permalink' => 'https://example.test/two/?a=1&b=2'],
        ];
        $html = $render(['template' => 'index', 'candidates' => ['home', 'index'], 'context' => $ctx]);
        T::contains('<h2><a href="https://example.test/one/">One</a></h2>', $html, 'loop post 1');
        T::contains('<h2><a href="https://example.test/two/?a=1&#038;b=2">Two & more</a></h2>', $html, 'loop post 2 with esc_url');
        T::ok(!str_contains($html, 'Not found'), 'is_404 false');
        break;

    case 'fallback':
        $ctx = $context;
        $ctx['query'] = ['is_404' => true];
        $ctx['post'] = null;
        $html = $render(['template' => 'page', 'candidates' => ['page-about', 'page', 'singular', 'index'], 'context' => $ctx]);
        T::contains('<main class="index">', $html, 'falls back to index.php');
        T::contains('<p>Not found</p>', $html, 'is_404 true');
        T::throws(WprsCompatUnsupported::class, fn () => wp_nav_menu(), 'wp_nav_menu unsupported');
        T::throws(WprsCompatUnsupported::class, fn () => is_front_page(), 'is_front_page unsupported');
        break;

    default:
        fwrite(STDERR, "unknown case {$case}\n");
        exit(2);
}

T::finish("theme:{$case}");
