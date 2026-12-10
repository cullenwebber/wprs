//! The `wp-includes/post.php` functions SCF calls: `get_post`, `get_posts`,
//! `wp_insert_post`, `wp_update_post`, `wp_delete_post`, `wp_trash_post`,
//! `wp_untrash_post`, `get_post_type` and `get_post_field`. Each is the
//! runtime's core port, reached through the plugin host (`PluginHost`), so
//! revisions, comments, term relationships, meta and every core hook behave
//! as in core.

use super::ScfContext;
use super::php::{self, PhpArray, Value, s};

/// A `WP_Post` row.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WpPost {
    pub id: i64,
    pub post_author: String,
    pub post_date: String,
    pub post_date_gmt: String,
    pub post_content: String,
    pub post_title: String,
    pub post_excerpt: String,
    pub post_status: String,
    pub comment_status: String,
    pub ping_status: String,
    pub post_password: String,
    pub post_name: String,
    pub to_ping: String,
    pub pinged: String,
    pub post_modified: String,
    pub post_modified_gmt: String,
    pub post_content_filtered: String,
    pub post_parent: i64,
    pub guid: String,
    pub menu_order: i64,
    pub post_type: String,
    pub post_mime_type: String,
    pub comment_count: String,
}

const COLUMNS: [&str; 23] = [
    "ID",
    "post_author",
    "post_date",
    "post_date_gmt",
    "post_content",
    "post_title",
    "post_excerpt",
    "post_status",
    "comment_status",
    "ping_status",
    "post_password",
    "post_name",
    "to_ping",
    "pinged",
    "post_modified",
    "post_modified_gmt",
    "post_content_filtered",
    "post_parent",
    "guid",
    "menu_order",
    "post_type",
    "post_mime_type",
    "comment_count",
];

impl WpPost {
    /// A `WP_Post` object (or its property array) as the host returns it.
    pub fn from_value(post: &Value) -> Option<Self> {
        let props = match post {
            Value::Object { properties, .. } => properties,
            Value::Array(properties) => properties,
            _ => return None,
        };
        let text = |col: &str| {
            props
                .get(&php::key(col))
                .map(php::str_of)
                .unwrap_or_default()
        };
        let int = |col: &str| props.get(&php::key(col)).map_or(0, php::intval);
        Some(Self {
            id: int("ID"),
            post_author: text("post_author"),
            post_date: text("post_date"),
            post_date_gmt: text("post_date_gmt"),
            post_content: text("post_content"),
            post_title: text("post_title"),
            post_excerpt: text("post_excerpt"),
            post_status: text("post_status"),
            comment_status: text("comment_status"),
            ping_status: text("ping_status"),
            post_password: text("post_password"),
            post_name: text("post_name"),
            to_ping: text("to_ping"),
            pinged: text("pinged"),
            post_modified: text("post_modified"),
            post_modified_gmt: text("post_modified_gmt"),
            post_content_filtered: text("post_content_filtered"),
            post_parent: int("post_parent"),
            guid: text("guid"),
            menu_order: int("menu_order"),
            post_type: text("post_type"),
            post_mime_type: text("post_mime_type"),
            comment_count: text("comment_count"),
        })
    }

    /// `get_post( $id, ARRAY_A )`: the row as a PHP array (ints as PHP has them).
    pub fn to_array(&self) -> PhpArray {
        let mut a = PhpArray::new();
        for col in COLUMNS {
            let v = match col {
                "ID" => Value::Int(self.id),
                "post_parent" => Value::Int(self.post_parent),
                "menu_order" => Value::Int(self.menu_order),
                other => s(&self.field(other)),
            };
            a.insert(php::key(col), v);
        }
        a.insert(php::key("filter"), s("raw"));
        a
    }

    /// A `WP_Post` object value, as hooks receive it.
    pub fn to_object(&self) -> Value {
        Value::Object {
            class: "WP_Post".into(),
            properties: self.to_array(),
        }
    }

    /// The string form of a column.
    pub fn field(&self, col: &str) -> String {
        match col {
            "ID" => self.id.to_string(),
            "post_author" => self.post_author.clone(),
            "post_date" => self.post_date.clone(),
            "post_date_gmt" => self.post_date_gmt.clone(),
            "post_content" => self.post_content.clone(),
            "post_title" => self.post_title.clone(),
            "post_excerpt" => self.post_excerpt.clone(),
            "post_status" => self.post_status.clone(),
            "comment_status" => self.comment_status.clone(),
            "ping_status" => self.ping_status.clone(),
            "post_password" => self.post_password.clone(),
            "post_name" => self.post_name.clone(),
            "to_ping" => self.to_ping.clone(),
            "pinged" => self.pinged.clone(),
            "post_modified" => self.post_modified.clone(),
            "post_modified_gmt" => self.post_modified_gmt.clone(),
            "post_content_filtered" => self.post_content_filtered.clone(),
            "post_parent" => self.post_parent.to_string(),
            "guid" => self.guid.clone(),
            "menu_order" => self.menu_order.to_string(),
            "post_type" => self.post_type.clone(),
            "post_mime_type" => self.post_mime_type.clone(),
            "comment_count" => self.comment_count.clone(),
            _ => String::new(),
        }
    }
}

/// `get_post( $id )`.
pub fn get_post<C: ScfContext>(cx: &mut C, id: i64) -> Option<WpPost> {
    if id <= 0 {
        return None;
    }
    cx.host_get_post(id).as_ref().and_then(WpPost::from_value)
}

/// `get_post_type( $id )`.
pub fn get_post_type<C: ScfContext>(cx: &mut C, id: i64) -> Option<String> {
    get_post(cx, id).map(|p| p.post_type)
}

/// `get_post_field( $field, $id, 'raw' )`.
pub fn get_post_field<C: ScfContext>(cx: &mut C, field: &str, id: i64) -> String {
    get_post(cx, id).map(|p| p.field(field)).unwrap_or_default()
}

/// `get_posts( $args )`.
pub fn get_posts<C: ScfContext>(cx: &mut C, args: &Value) -> Vec<WpPost> {
    php::values(&cx.host_get_posts(args))
        .iter()
        .filter_map(WpPost::from_value)
        .collect()
}

/// `wp_insert_post( $postarr )`: the post ID, or 0 on failure.
pub fn wp_insert_post<C: ScfContext>(cx: &mut C, postarr: &Value) -> i64 {
    let id = php::intval(&cx.host_wp_insert_post(postarr, false, true));
    if id > 0 {
        crate::secure_custom_fields::invalidate_boot_probe(cx);
    }
    id
}

/// `wp_update_post( $postarr )`: the post ID, or 0 on failure.
pub fn wp_update_post<C: ScfContext>(cx: &mut C, postarr: &Value) -> i64 {
    let id = php::intval(&cx.host_wp_update_post(postarr, false, true));
    if id > 0 {
        crate::secure_custom_fields::invalidate_boot_probe(cx);
    }
    id
}

/// `wp_delete_post( $id, true )`: whether the post was deleted.
pub fn wp_delete_post<C: ScfContext>(cx: &mut C, id: i64) -> bool {
    let ok = cx.host_wp_delete_post(id, true).to_bool();
    if ok {
        crate::secure_custom_fields::invalidate_boot_probe(cx);
    }
    ok
}

/// `wp_trash_post( $id )`: whether the post was trashed.
pub fn wp_trash_post<C: ScfContext>(cx: &mut C, id: i64) -> bool {
    let ok = cx.host_wp_trash_post(id).to_bool();
    if ok {
        crate::secure_custom_fields::invalidate_boot_probe(cx);
    }
    ok
}

/// `wp_untrash_post( $id )`: whether the post was restored.
pub fn wp_untrash_post<C: ScfContext>(cx: &mut C, id: i64) -> bool {
    let ok = cx.host_wp_untrash_post(id).to_bool();
    if ok {
        crate::secure_custom_fields::invalidate_boot_probe(cx);
    }
    ok
}

/// `post_type_exists( $post_type )`.
pub fn post_type_exists<C: ScfContext>(cx: &mut C, post_type: &str) -> bool {
    cx.host_post_type_exists(post_type)
}

/// `get_post_type_object( $post_type )`: the `WP_Post_Type` object, or None.
pub fn get_post_type_object<C: ScfContext>(cx: &mut C, post_type: &str) -> Option<Value> {
    cx.host_get_post_type_object(post_type)
}

/// `get_post_types( $args, $output, $operator )`.
pub fn get_post_types<C: ScfContext>(
    cx: &mut C,
    args: &Value,
    output: &str,
    operator: &str,
) -> Value {
    cx.host_get_post_types(args, output, operator)
}

/// `register_post_type( $post_type, $args )`.
pub fn register_post_type<C: ScfContext>(cx: &mut C, post_type: &str, args: &Value) -> Value {
    cx.host_register_post_type(post_type, args)
}

/// `register_post_status( $post_status, $args )`.
pub fn register_post_status<C: ScfContext>(cx: &mut C, post_status: &str, args: &Value) -> Value {
    cx.host_register_post_status(post_status, args)
}
