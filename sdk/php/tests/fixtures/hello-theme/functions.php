<?php
add_action('after_setup_theme', function () {
    add_theme_support('title-tag');
});

add_action('wp_enqueue_scripts', function () {
    wp_enqueue_style('hello-classic', get_stylesheet_uri(), [], '0.4.0');
});

add_filter('excerpt_length', function ($length) {
    return 20;
}, 99);

function hello_classic_meta()
{
    return '<p class="meta">' . esc_html(get_the_date('Y')) . '</p>';
}
