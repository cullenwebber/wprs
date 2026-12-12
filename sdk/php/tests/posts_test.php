<?php
// get_post() / get_posts() over the host `get_post` and `query_posts` ops,
// from plugin code and from a theme loop:
//   php posts_test.php plugin|theme|pre_get_posts
require __DIR__ . '/../wp-compat.php';
require __DIR__ . '/support.php';

$case = $argv[1] ?? 'plugin';
if ($case === 'theme') {
    $themeDir = __DIR__ . '/fixtures/hello-theme';
    WprsCompat::begin('theme', $themeDir);
    require $themeDir . '/functions.php';
} else {
    $pluginFile = __DIR__ . '/fixtures/hello-plugin/hello-plugin.php';
    WprsCompat::begin('plugin', $pluginFile);
    require $pluginFile;
    if ($case === 'pre_get_posts') {
        add_action('pre_get_posts', static function ($query): void {
        });
    }
}
$host = new FakeHost(WprsCompat::app());
$host->options['posts_per_page'] = '2';
$row = fn (int $id, string $type, string $status, string $date): array => [
    'id' => $id, 'title' => "T{$id}", 'slug' => "t-{$id}", 'content' => "<p>C{$id}</p>",
    'excerpt' => '', 'status' => $status, 'post_type' => $type, 'date' => $date, 'author_id' => 3,
];
$host->posts = [
    $row(7, 'post', 'publish', '2026-01-07 00:00:00'),
    $row(8, 'post', 'publish', '2026-01-08 00:00:00'),
    $row(9, 'post', 'draft', '2026-01-09 00:00:00'),
    $row(10, 'page', 'publish', '2026-01-10 00:00:00'),
    $row(11, 'post', 'publish', '2026-01-11 00:00:00'),
    $row(12, 'attachment', 'inherit', '2026-01-12 00:00:00'),
    $row(13, 'post', 'publish', '2026-01-05 00:00:00'),
    $row(14, 'post', 'publish', '2026-01-04 00:00:00'),
    $row(15, 'post', 'publish', '2026-01-03 00:00:00'),
    $row(16, 'post', 'publish', '2026-01-02 00:00:00'),
];
$ids = fn (array $posts): array => array_map(fn ($p) => $p->ID, $posts);
$lastQuery = fn (): array => end($host->calls)['args'] ?? [];

switch ($case) {
    case 'plugin':
        // get_post(): numeric, string, WP_Post, stdClass forms.
        $p = get_post(7);
        T::ok($p instanceof WP_Post, 'get_post(int) returns WP_Post');
        T::eq(7, $p->ID, 'ID is int');
        T::eq('3', $p->post_author, 'post_author is the raw string');
        T::eq('T7', $p->post_title, 'post_title');
        T::eq('t-7', $p->post_name, 'post_name');
        T::eq('<p>C7</p>', $p->post_content, 'post_content');
        T::eq('publish', $p->post_status, 'post_status');
        T::eq('post', $p->post_type, 'post_type');
        T::eq('2026-01-07 00:00:00', $p->post_date, 'post_date');
        T::eq('raw', $p->filter, 'filter raw');
        T::eq(['op' => 'get_post', 'id' => 7], $host->callsOf('get_post')[0], 'get_post wire payload');
        T::eq(7, get_post('7')->ID, 'numeric string id');
        T::eq(null, get_post(999), 'missing post is null');
        T::eq(null, get_post(), 'no global post is null');
        T::eq(null, get_post(-3), 'negative id is null');
        T::eq(null, get_post('abc'), 'non-numeric is null');
        T::ok(get_post($p) === $p, 'WP_Post passes through');
        $calls = count($host->callsOf('get_post'));
        $std = get_post((object)['ID' => '5', 'post_title' => 'Std']);
        T::ok($std instanceof WP_Post && $std->ID === 5 && $std->post_title === 'Std' && $std->filter === 'raw', 'stdClass without filter is sanitized raw');
        T::eq($calls, count($host->callsOf('get_post')), 'stdClass needs no host call');
        T::eq(8, get_post((object)['ID' => 8, 'filter' => 'display'])->ID, 'stdClass with other filter refetches by ID');
        $GLOBALS['post'] = get_post(8);
        T::eq(8, get_post()->ID, 'empty $post uses global $post');
        T::eq(8, get_post(0)->ID, '0 uses global $post');
        unset($GLOBALS['post']);

        // Meta-backed and missing properties.
        T::eq(['one'], $p->labels, 'unknown property reads post meta');
        T::ok(isset($p->labels), '__isset: meta exists');
        T::ok(!isset($p->nope), '__isset: meta missing');
        T::eq('', $p->nope, 'missing meta property is empty string');
        T::eq('tpl-wide.php', $p->page_template, 'page_template from _wp_page_template');
        T::throws(WprsCompatUnsupported::class, fn () => $p->post_parent, 'post_parent not in host row', 'post_parent');
        T::throws(WprsCompatUnsupported::class, fn () => $p->guid, 'guid not in host row', 'guid');
        T::throws(WprsCompatUnsupported::class, fn () => $p->ancestors, 'ancestors unsupported');
        T::throws(WprsCompatUnsupported::class, fn () => get_post(7, ARRAY_A), 'ARRAY_A unsupported (to_array needs ancestors)');
        T::throws(WprsCompatUnsupported::class, fn () => get_post(7, OBJECT, 'display'), 'non-raw filter unsupported');
        $partial = WP_Post::fromHost(['id' => 4, 'title' => 'Ctx']);
        T::throws(WprsCompatUnsupported::class, fn () => $partial->post_status, 'column absent from row throws, no default', 'post_status');

        // get_posts(): defaults are 5 published posts, post_date DESC.
        T::eq([11, 8, 7, 13, 14], $ids(get_posts()), 'default get_posts()');
        T::eq(['post_type' => 'post', 'post_status' => 'publish', 'posts_per_page' => 5, 'offset' => 0], $lastQuery(), 'query_posts wire payload (ints)');
        T::eq([11, 8, 7], $ids(get_posts(['numberposts' => 3])), 'numberposts');
        T::eq([11, 8, 7], $ids(get_posts('numberposts=3&order=desc')), 'query string args');
        T::eq(3, $lastQuery()['posts_per_page'], 'numeric string becomes int on the wire');
        T::eq([7, 13], $ids(get_posts(['posts_per_page' => 2, 'offset' => 2])), 'offset');
        T::eq([7, 13], $ids(get_posts(['posts_per_page' => 2, 'paged' => 2])), 'paged');
        T::eq([11, 8], $ids(get_posts(['numberposts' => 0])), 'numberposts 0 uses posts_per_page option');
        T::eq([11, 8], $ids(get_posts(['numberposts' => 0, 'posts_per_page' => '0'])), 'posts_per_page "0" is empty: uses the option');
        T::eq([11, 8, 7], $ids(get_posts(['posts_per_page' => -3])), 'posts_per_page < -1 uses abs()');
        T::eq([9], $ids(get_posts(['post_status' => 'draft'])), 'post_status draft');
        T::eq([10], $ids(get_posts(['post_type' => 'page'])), 'post_type page');
        T::eq([10], $ids(get_posts(['post_type' => ['page']])), 'single-element post_type array');
        T::eq([12], $ids(get_posts(['post_type' => 'attachment'])), 'attachment defaults to inherit');
        T::eq([11, 8], get_posts(['numberposts' => 2, 'fields' => 'ids']), "fields 'ids'");
        T::eq([], get_posts(['post_type' => 'book']), 'no rows');

        // Unsupported arguments throw instead of being ignored.
        $unsupported = [
            'numberposts -1' => ['numberposts' => -1],
            'nopaging' => ['nopaging' => true],
            'over 200' => ['numberposts' => 201],
            'order ASC' => ['order' => 'ASC'],
            'orderby title' => ['orderby' => 'title'],
            'post_type any' => ['post_type' => 'any'],
            'two post types' => ['post_type' => ['post', 'page']],
            'two statuses' => ['post_status' => 'publish,draft'],
            'private' => ['post_status' => 'private'],
            'any status' => ['post_status' => 'any'],
            'include' => ['include' => [7]],
            'exclude' => ['exclude' => '7,8'],
            'category' => ['category' => 3],
            'meta_key' => ['meta_key' => 'x'],
            'tax_query' => ['tax_query' => [['taxonomy' => 'category', 'terms' => [1]]]],
            'post_parent 0' => ['post_parent' => 0],
            'suppress_filters false' => ['suppress_filters' => false],
            'id=>parent' => ['fields' => 'id=>parent'],
        ];
        foreach ($unsupported as $label => $args) {
            T::throws(WprsCompatUnsupported::class, fn () => get_posts($args), "get_posts unsupported: {$label}", 'get_posts()');
        }
        T::throws(WprsCompatUnsupported::class, fn () => new WP_Query(['post_type' => 'post']), 'WP_Query still unsupported');
        break;

    case 'pre_get_posts':
        T::throws(WprsCompatUnsupported::class, fn () => get_posts(), 'pre_get_posts hook makes get_posts unsupported', 'pre_get_posts');
        T::eq(7, get_post(7)->ID, 'get_post unaffected');
        break;

    case 'theme':
        $h = $host->manifest['template_renderers'][0]['handler'];
        $html = (string)$host->dispatch($h, ['template' => 'single', 'candidates' => ['single'], 'context' => [
            'query' => ['is_singular' => true],
            'post' => ['id' => 7, 'title' => 'First', 'content' => '<p>Body</p>', 'permalink' => 'https://example.test/first/', 'post_type' => 'post', 'date' => '2026-03-04 05:06:07'],
            'posts' => [],
            'site' => ['name' => 'S', 'url' => 'https://example.test'],
        ]]);
        T::contains('data-global="7"', $html, 'global $post is a WP_Post in the loop');
        T::ok($GLOBALS['post'] instanceof WP_Post, 'loop global is WP_Post');
        T::eq('First', get_post()->post_title, 'get_post() returns the loop post without a host call');
        T::eq([], $host->callsOf('get_post'), 'no host get_post for the loop post');
        T::throws(WprsCompatUnsupported::class, fn () => get_post()->guid, 'context row: guid is not the permalink', 'guid');
        T::eq([11, 8], $ids(get_posts(['numberposts' => 2])), 'get_posts from a theme');
        break;

    default:
        fwrite(STDERR, "unknown case {$case}\n");
        exit(2);
}

T::finish("posts:{$case}");
