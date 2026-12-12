<?php
/**
 * Plugin Name: Hello Compat
 * Description: Plain WordPress plugin used to test the WPRS PHP compat layer.
 * Version: 1.2.3
 * Text Domain: hello-compat
 */

if (!defined('ABSPATH')) {
    exit;
}

function hello_compat_title($title, $post_id = 0)
{
    $suffix = get_option('hello_compat_suffix', 'none');
    return $title . ' [' . $suffix . '#' . $post_id . ']';
}
add_filter('the_title', 'hello_compat_title', 10, 2);
add_filter('the_title', 'strtoupper', 20);

function hello_compat_never()
{
    return 'never';
}
add_filter('the_title', 'hello_compat_never', 30);
remove_filter('the_title', 'hello_compat_never', 30);

register_activation_hook(__FILE__, function () {
    add_option('hello_compat_suffix', 'sfx');
    update_option('hello_compat_settings', ['count' => 3, 'on' => true]);
});

class Hello_Compat
{
    public int $seen = 0;

    public function __construct()
    {
        add_action('wp_footer', [$this, 'footer'], 5, 0);
        add_action('hello_compat_ping', [$this, 'ping'], 10, 2);
        add_shortcode('hello', [$this, 'shortcode']);
        add_action('rest_api_init', [$this, 'routes']);
    }

    public function footer()
    {
        do_action('hello_compat_ping', 'from-footer', did_action('wp_footer'));
    }

    public function ping($where, $count)
    {
        update_option('hello_compat_ping', $where . ':' . $count . ':' . current_action());
    }

    public function shortcode($atts, $content = null, $tag = '')
    {
        if ($atts === '') {
            return '<span>no-atts</span>';
        }
        $a = shortcode_atts(['name' => 'World'], $atts, 'hello');
        return '<span class="' . esc_attr($tag) . '">Hello, ' . esc_html($a['name']) . ($content !== null ? ' ' . esc_html($content) : '') . '</span>';
    }

    public function routes()
    {
        register_rest_route('hello/v1', '/greet', [
            'methods' => WP_REST_Server::READABLE,
            'callback' => [$this, 'greet'],
            'permission_callback' => '__return_true',
            'args' => [
                'name' => [
                    'default' => 'World',
                    'sanitize_callback' => 'sanitize_text_field',
                ],
            ],
        ]);
        register_rest_route('hello/v1', '/items/(?P<id>\d+)', [
            [
                'methods' => 'GET',
                'callback' => function (WP_REST_Request $req) {
                    return ['id' => (int)$req['id'], 'route' => $req->get_route()];
                },
                'permission_callback' => '__return_true',
            ],
            [
                'methods' => WP_REST_Server::CREATABLE,
                'callback' => function (WP_REST_Request $req) {
                    $r = new WP_REST_Response(['saved' => $req->get_param('title')], 201);
                    $r->header('X-Hello', 'yes');
                    return $r;
                },
                'permission_callback' => function () {
                    return current_user_can('edit_posts');
                },
                'args' => [
                    'title' => ['required' => true],
                    'count' => [
                        'validate_callback' => function ($v) {
                            return is_numeric($v);
                        },
                    ],
                ],
            ],
        ]);
        register_rest_route('hello/v1', '/fail', [
            'methods' => 'GET',
            'callback' => function () {
                return new WP_Error('hello_nope', 'Nope.', ['status' => 418]);
            },
            'permission_callback' => '__return_true',
        ]);
    }

    public function greet(WP_REST_Request $req)
    {
        return rest_ensure_response(['greeting' => 'Hello, ' . $req->get_param('name')]);
    }
}

new Hello_Compat();
