<?php
if (!class_exists('WP_Post')) {
    /**
     * Port of wp-includes/class-wp-post.php over the host's `get_post` row.
     *
     * The host row (`{id, title, slug, content, excerpt, status, post_type,
     * date, author_id}`) carries only some `wp_posts` columns. The others
     * (MISSING) are not declared, so reading one throws instead of returning a
     * made-up default. Unknown properties read post meta, as in WordPress.
     */
    #[AllowDynamicProperties]
    final class WP_Post
    {
        /** `wp_posts` columns the host row does not carry. */
        public const MISSING = [
            'post_date_gmt', 'comment_status', 'ping_status', 'post_password', 'to_ping', 'pinged',
            'post_modified', 'post_modified_gmt', 'post_content_filtered', 'post_parent', 'guid',
            'menu_order', 'post_mime_type', 'comment_count',
        ];

        /** Columns the host row can carry. */
        private const COLUMNS = [
            'ID', 'post_author', 'post_date', 'post_content', 'post_title', 'post_excerpt',
            'post_status', 'post_name', 'post_type',
        ];

        public $ID;
        public $post_author = 0;
        public $post_date = '0000-00-00 00:00:00';
        public $post_content = '';
        public $post_title = '';
        public $post_excerpt = '';
        public $post_status = 'publish';
        public $post_name = '';
        public $post_type = 'post';
        public $filter;

        /** @return WP_Post|false */
        public static function get_instance($post_id)
        {
            $post_id = (int)$post_id;
            if ($post_id <= 0) {
                return false;
            }
            $row = WprsHost::call(['op' => 'get_post', 'id' => $post_id]);
            if (!is_array($row) || $row === []) {
                return false;
            }
            return self::fromHost($row);
        }

        /**
         * Build from a host post row (the `get_post` / `query_posts` wire
         * format, also used for the theme context's `post` and `posts`). Only
         * keys present in the row become properties.
         *
         * @param array<string, mixed> $row
         */
        public static function fromHost(array $row): self
        {
            $map = [
                'id' => 'ID', 'author_id' => 'post_author', 'date' => 'post_date', 'title' => 'post_title',
                'content' => 'post_content', 'excerpt' => 'post_excerpt', 'status' => 'post_status',
                'slug' => 'post_name', 'post_type' => 'post_type',
            ];
            $vars = new stdClass();
            foreach ($map as $wire => $prop) {
                if (array_key_exists($wire, $row) && $row[$wire] !== null) {
                    // Raw DB values are strings except the int fields that
                    // sanitize_post_field() casts in the 'raw' context.
                    $vars->$prop = $prop === 'ID' ? (int)$row[$wire] : (string)$row[$wire];
                }
            }
            $vars->filter = 'raw';
            $post = new self($vars);
            // Unset declared columns the row lacks so reading them throws.
            foreach (array_keys(get_object_vars($post)) as $prop) {
                if (in_array($prop, self::COLUMNS, true) && !property_exists($vars, $prop)) {
                    unset($post->$prop);
                }
            }
            return $post;
        }

        public function __construct($post)
        {
            foreach (get_object_vars($post) as $key => $value) {
                $this->$key = $value;
            }
        }

        public function __isset($key)
        {
            if (in_array($key, ['ancestors', 'page_template', 'post_category', 'tags_input'], true)) {
                return true;
            }
            if (in_array($key, self::MISSING, true) || in_array($key, self::COLUMNS, true)) {
                self::missing((string)$key);
            }
            // metadata_exists(): the host returns null for an absent key.
            return WprsHost::call(['op' => 'get_post_meta', 'post_id' => (int)$this->ID, 'key' => (string)$key]) !== null;
        }

        public function __get($key)
        {
            if (in_array($key, self::MISSING, true) || in_array($key, self::COLUMNS, true)) {
                self::missing((string)$key);
            }
            if ('page_template' === $key && $this->__isset($key)) {
                return get_post_meta($this->ID, '_wp_page_template', true);
            }
            if ('ancestors' === $key || 'post_category' === $key || 'tags_input' === $key) {
                WprsCompat::unsupported('WP_Post::$' . $key, 'post ancestors and term lists need post_parent and taxonomy data the host post row does not carry.');
            }
            // Rest of the keys are post meta; 'raw' sanitize_post_field() is the identity.
            return get_post_meta($this->ID, $key, true);
        }

        /** @return WP_Post|array<string, mixed>|false|null */
        public function filter($filter)
        {
            if ($this->filter === $filter) {
                return $this;
            }
            if ('raw' === $filter) {
                return self::get_instance($this->ID);
            }
            WprsCompat::unsupported('WP_Post::filter', "only the 'raw' filter is supported; '{$filter}' runs sanitize_post() field filters, which are not bridged.");
        }

        /** @return array<string, mixed> */
        public function to_array()
        {
            $post = get_object_vars($this);
            foreach (['ancestors', 'page_template', 'post_category', 'tags_input'] as $key) {
                if ($this->__isset($key)) {
                    $post[$key] = $this->__get($key);
                }
            }
            return $post;
        }

        private static function missing(string $key): never
        {
            WprsCompat::unsupported('WP_Post::$' . $key, "the host post row carries ID, post_author, post_date, post_title, post_content, post_excerpt, post_status, post_name and post_type at most; '{$key}' is not available for this post.");
        }
    }
}

/**
 * Port of get_posts() (wp-includes/post.php). The WP_Query it builds runs as
 * the host `query_posts` op, which filters by one post type and one status,
 * orders by post_date DESC and returns at most 200 rows. Any argument that
 * query cannot express throws instead of being ignored.
 */
function wprs_compat_get_posts($args = null)
{
    $defaults = [
        'numberposts' => 5,
        'category' => 0,
        'orderby' => 'date',
        'order' => 'DESC',
        'include' => [],
        'exclude' => [],
        'meta_key' => '',
        'meta_value' => '',
        'post_type' => 'post',
        'suppress_filters' => true,
    ];

    $parsed_args = wp_parse_args($args, $defaults);
    if (empty($parsed_args['post_status'])) {
        $parsed_args['post_status'] = ('attachment' === $parsed_args['post_type']) ? 'inherit' : 'publish';
    }
    if (!empty($parsed_args['numberposts']) && empty($parsed_args['posts_per_page'])) {
        $parsed_args['posts_per_page'] = $parsed_args['numberposts'];
    }
    if (!empty($parsed_args['category'])) {
        $parsed_args['cat'] = $parsed_args['category'];
    }
    if (!empty($parsed_args['include'])) {
        WprsCompat::unsupported('get_posts', "'include' (post__in) is not supported by the host query.");
    } elseif (!empty($parsed_args['exclude'])) {
        WprsCompat::unsupported('get_posts', "'exclude' (post__not_in) is not supported by the host query.");
    }

    $parsed_args['ignore_sticky_posts'] = true;
    $parsed_args['no_found_rows'] = true;

    return wprs_compat_query_posts($parsed_args);
}

/**
 * The subset of WP_Query::get_posts() that the host `query_posts` op runs.
 *
 * @param array<string, mixed> $q
 * @return list<WP_Post|int>
 */
function wprs_compat_query_posts(array $q): array
{
    $handled = [
        'numberposts', 'category', 'orderby', 'order', 'include', 'exclude', 'meta_key', 'meta_value',
        'post_type', 'post_status', 'suppress_filters', 'posts_per_page', 'offset', 'paged', 'nopaging',
        'fields', 'ignore_sticky_posts', 'no_found_rows', 'cache_results', 'update_post_meta_cache',
        'update_post_term_cache', 'lazy_load_term_meta', 'update_menu_item_cache',
    ];
    foreach ($q as $key => $value) {
        if (in_array($key, $handled, true) || $value === null || $value === '' || $value === [] || $value === false) {
            continue;
        }
        WprsCompat::unsupported('get_posts', "query argument '{$key}' is not supported by the host query (supported: post_type, post_status, numberposts/posts_per_page, offset, paged, orderby date, order DESC, fields).");
    }
    foreach (['meta_key', 'meta_value'] as $key) {
        if (!empty($q[$key])) {
            WprsCompat::unsupported('get_posts', "'{$key}' meta queries are not supported by the host query.");
        }
    }
    if (empty($q['suppress_filters'])) {
        WprsCompat::unsupported('get_posts', "'suppress_filters' => false needs the WP_Query SQL filters, which are not bridged.");
    }
    if (WprsCompat::hasHook('pre_get_posts', false)) {
        WprsCompat::unsupported('get_posts', "this extension hooks 'pre_get_posts', which needs a WP_Query object passed by reference; the host query does not fire it.");
    }

    // Post type: one type. WP_Query falls back to 'post' when it is empty.
    $post_type = $q['post_type'] ?? 'post';
    if (is_array($post_type)) {
        $post_type = array_values(array_unique($post_type));
        if (count($post_type) !== 1) {
            WprsCompat::unsupported('get_posts', "'post_type' must name exactly one post type for the host query.");
        }
        $post_type = $post_type[0];
    }
    $post_type = (string)$post_type;
    if ($post_type === '') {
        $post_type = 'post';
    }
    if ('any' === $post_type) {
        WprsCompat::unsupported('get_posts', "post_type 'any' needs the registered post types, which the host query does not resolve.");
    }

    // Post status: WP_Query splits strings on commas. One core status, not private.
    $q_status = $q['post_status'];
    if (!is_array($q_status)) {
        $q_status = explode(',', (string)$q_status);
    }
    $q_status = array_values(array_unique(array_map('strval', $q_status)));
    if (count($q_status) !== 1) {
        WprsCompat::unsupported('get_posts', "'post_status' must name exactly one status for the host query.");
    }
    $status = $q_status[0];
    $core_stati = ['publish', 'future', 'draft', 'pending', 'trash', 'auto-draft', 'inherit', 'request-pending', 'request-confirmed', 'request-failed', 'request-completed'];
    if (!in_array($status, $core_stati, true)) {
        WprsCompat::unsupported('get_posts', "post_status '{$status}' is not supported: 'any' and 'private' need capability checks and other statuses need the status registry.");
    }

    // Order: post_date only. parse_order() maps anything but ASC to DESC.
    $orderby = $q['orderby'] ?? '';
    if (!in_array($orderby, ['', 'date', 'post_date'], true)) {
        WprsCompat::unsupported('get_posts', "only orderby 'date' is supported by the host query.");
    }
    $order = $q['order'] ?? '';
    if (is_string($order) && 'ASC' === strtoupper($order)) {
        WprsCompat::unsupported('get_posts', "order 'ASC' is not supported by the host query (it sorts post_date DESC).");
    }

    // Paging, as in WP_Query::get_posts().
    if (empty($q['posts_per_page'])) {
        $q['posts_per_page'] = get_option('posts_per_page');
    }
    if (!isset($q['nopaging'])) {
        $q['nopaging'] = -1 == $q['posts_per_page'];
    }
    $per_page = (int)$q['posts_per_page'];
    if ($per_page < -1) {
        $per_page = abs($per_page);
    } elseif (0 === $per_page) {
        $per_page = 1;
    }
    if (!empty($q['nopaging']) || $per_page === -1) {
        WprsCompat::unsupported('get_posts', 'unpaged queries (numberposts/posts_per_page -1, nopaging) are not supported: the host query returns at most 200 posts.');
    }
    if ($per_page > 200) {
        WprsCompat::unsupported('get_posts', "posts_per_page {$per_page} is over the host query's limit of 200.");
    }
    if (isset($q['offset']) && is_numeric($q['offset'])) {
        $offset = absint($q['offset']);
    } else {
        $page = absint($q['paged'] ?? 0);
        if (!$page) {
            $page = 1;
        }
        $offset = absint(($page - 1) * $per_page);
    }

    $fields = $q['fields'] ?? '';
    if ('id=>parent' === $fields) {
        WprsCompat::unsupported('get_posts', "fields 'id=>parent' needs post_parent, which the host post row does not carry.");
    }

    // The host reads integers only: a numeric string would fall back to its defaults.
    $rows = WprsHost::call(['op' => 'query_posts', 'args' => [
        'post_type' => $post_type,
        'post_status' => $status,
        'posts_per_page' => $per_page,
        'offset' => $offset,
    ]]);
    $posts = [];
    foreach (is_array($rows) ? $rows : [] as $row) {
        if (is_array($row)) {
            $posts[] = 'ids' === $fields ? (int)($row['id'] ?? 0) : WP_Post::fromHost($row);
        }
    }
    return $posts;
}
