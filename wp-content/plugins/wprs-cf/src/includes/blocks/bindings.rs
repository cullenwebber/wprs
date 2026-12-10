//! includes/Blocks/Bindings.php: `SCF\Blocks\Bindings`, `acf/field` Block Bindings source.

use std::sync::Arc;

use crate::includes::acf_input_functions::acf_esc_html;
use crate::includes::acf_value_functions::{acf_format_value, acf_get_value};
use crate::includes::api::api_helpers::{acf_get_setting, acf_get_valid_post_id};
use crate::includes::api::api_template::{
    acf_bindings_flatten_value, acf_bindings_reduce_user_value,
    acf_bindings_should_reduce_user_data, get_field_object,
};
use crate::includes::fields::acf_field_type_supports;
use crate::wp::ScfContext;
use crate::wp::php::{self, PhpArray, Value, s};
use wprs_sdk::{BlockBindingSource, register_block_bindings_source};

/// `SCF\Blocks\Bindings::register_binding_sources()`.
pub fn register<C: ScfContext>(cx: &mut C) {
    if !acf_get_setting(cx, "enable_block_bindings", Value::Bool(true)).to_bool() {
        return;
    }
    register_block_bindings_source(
        cx,
        BlockBindingSource {
            name: "acf/field".into(),
            label: "Custom Fields".into(),
            get_value: Arc::new(|cx: &mut C, args, block_context, attribute| {
                get_value(cx, args, block_context, attribute)
            }),
        },
    );
}

/// `SCF\Blocks\Bindings::get_value( $source_attrs, $block_instance, $attribute_name )`.
pub fn get_value<C: ScfContext>(
    cx: &mut C,
    source_attrs: &PhpArray,
    block_context: &PhpArray,
    attribute_name: &str,
) -> Option<Value> {
    let attrs_val = Value::Array(source_attrs.clone());
    let key_val = source_attrs.get_bytes(b"key");
    let value = match key_val {
        Some(Value::String(_)) => {
            let mut post_id = acf_get_valid_post_id(cx, Value::Bool(false));
            if !post_id.to_bool()
                && let Some(ctx_pid) = block_context.get_bytes(b"postId")
                && ctx_pid.to_bool()
            {
                post_id = ctx_pid.clone();
            }

            let key = key_val.unwrap();
            let decoded = crate::includes::acf_wp_functions::acf_decode_post_id(cx, &post_id);
            if !crate::includes::api::api_template::scf_can_read_target(cx, &decoded) {
                return Some(s(""));
            }
            let field = get_field_object(cx, key, post_id.clone(), true, true, true);
            if !field.to_bool() {
                return Some(s(""));
            }

            let field_type = php::at_str(&field, "type");
            if !acf_field_type_supports(cx, &field_type, "bindings", Value::Bool(true)).to_bool() {
                return Some(s(""));
            }

            if php::isset(&field, "allow_in_bindings")
                && !php::at(&field, "allow_in_bindings").to_bool()
            {
                return Some(s(""));
            }

            let mut val = php::at(&field, "value");

            if acf_bindings_should_reduce_user_data(cx, &field, &post_id, "bindings") {
                let raw = acf_get_value(cx, &post_id, &field);
                let formatted = acf_format_value(cx, raw, &post_id, &field, false);
                let reduced = acf_bindings_reduce_user_value(formatted, &field);
                val = acf_esc_html(cx, &reduced);
            }

            match attribute_name {
                "id" | "alt" | "title" => {
                    if php::is_array(&val) {
                        let sub = php::get(&val, attribute_name)
                            .cloned()
                            .unwrap_or_else(|| s(""));
                        acf_bindings_flatten_value(sub)
                    } else {
                        s("")
                    }
                }
                "url" => {
                    let sub = if php::is_array(&val) {
                        php::get(&val, "url").cloned().unwrap_or_else(|| s(""))
                    } else {
                        val
                    };
                    acf_bindings_flatten_value(sub)
                }
                "rel" => {
                    if let Value::Array(arr) = val {
                        let parts: Vec<String> = arr
                            .iter()
                            .filter(|(_, v)| php::is_scalar(v))
                            .map(|(_, v)| php::str_of(v))
                            .collect();
                        s(&parts.join(" "))
                    } else {
                        acf_bindings_flatten_value(val)
                    }
                }
                _ => {
                    let is_arr = php::is_array(&val);
                    let flat = acf_bindings_flatten_value(val.clone());
                    if is_arr && !matches!(flat, Value::Null) {
                        wprs_php::functions_php::wp_json_encode(&val, 0, 512)
                            .map(Value::String)
                            .unwrap_or(flat)
                    } else {
                        flat
                    }
                }
            }
        }
        _ => s(""),
    };

    let filtered = wprs_hooks::apply_filters(
        cx,
        "acf/blocks/binding_value",
        value,
        &[
            attrs_val,
            Value::Array(block_context.clone()),
            s(attribute_name),
        ],
    );
    if matches!(filtered, Value::Null) {
        None
    } else {
        Some(filtered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::includes::api::api_template::{acf_shortcode, update_field};
    use crate::includes::local_fields::acf_add_local_field_group;
    use crate::includes::rest_api::class_acf_rest_api::{load_fields, update_fields};
    use crate::includes::rest_api::class_acf_rest_types_endpoint::get_scf_post_id;
    use wprs_hooks::HookContext;

    #[test]
    fn block_bindings_shortcode_and_rest_respect_scf_rules() {
        let mut cx = crate::vectors::new_ctx("integrations-unit");
        crate::secure_custom_fields::boot(&mut cx);

        let group = php::assoc([
            ("key", s("group_int_test")),
            ("title", s("Integrations Group")),
            ("show_in_rest", Value::Int(1)),
            (
                "location",
                php::list([php::list([php::assoc([
                    ("param", s("post_type")),
                    ("operator", s("==")),
                    ("value", s("post")),
                ])])]),
            ),
            (
                "fields",
                php::list([
                    php::assoc([
                        ("key", s("field_int_allowed")),
                        ("name", s("int_allowed")),
                        ("label", s("Allowed")),
                        ("type", s("text")),
                        ("allow_in_bindings", Value::Int(1)),
                    ]),
                    php::assoc([
                        ("key", s("field_int_blocked")),
                        ("name", s("int_blocked")),
                        ("label", s("Blocked")),
                        ("type", s("text")),
                        ("allow_in_bindings", Value::Int(0)),
                    ]),
                    php::assoc([
                        ("key", s("field_int_select")),
                        ("name", s("int_select")),
                        ("label", s("Select")),
                        ("type", s("select")),
                        ("choices", php::assoc([("a", s("Alpha")), ("b", s("Beta"))])),
                        ("return_format", s("label")),
                        ("allow_in_bindings", Value::Int(1)),
                    ]),
                ]),
            ),
        ]);
        acf_add_local_field_group(&mut cx, &group);
        update_field(
            &mut cx,
            &s("field_int_allowed"),
            s("Hi <b>there</b>"),
            Value::Int(1),
        );
        update_field(&mut cx, &s("field_int_blocked"), s("Secret"), Value::Int(1));
        update_field(&mut cx, &s("field_int_select"), s("a"), Value::Int(1));

        // Block bindings: allow_in_bindings=1 returns formatted/escaped value; 0 returns empty string.
        let mut ctx_arr = PhpArray::new();
        ctx_arr.insert(php::key("postId"), Value::Int(1));

        let mut allowed_args = PhpArray::new();
        allowed_args.insert(php::key("key"), s("int_allowed"));
        assert_eq!(
            get_value(&mut cx, &allowed_args, &ctx_arr, "content"),
            Some(s("Hi <b>there</b>"))
        );

        let mut blocked_args = PhpArray::new();
        blocked_args.insert(php::key("key"), s("int_blocked"));
        assert_eq!(
            get_value(&mut cx, &blocked_args, &ctx_arr, "content"),
            Some(s(""))
        );

        let mut sel_args = PhpArray::new();
        sel_args.insert(php::key("key"), s("int_select"));
        assert_eq!(
            get_value(&mut cx, &sel_args, &ctx_arr, "content"),
            Some(s("Alpha"))
        );

        // Shortcode outside the_content on block theme returns null; allowed via filter returns value.
        let atts = php::assoc([("field", s("int_select")), ("post_id", Value::Int(1))]);
        assert_eq!(acf_shortcode(&mut cx, &atts), Value::Null);
        let allow_cb = wprs_hooks::Callback {
            function: Arc::new(|_cx: &mut crate::vectors::ParityCtx, _a: &[Value]| {
                Value::Bool(true)
            }),
            accepted_args: 0,
        };
        cx.hooks().add(
            "acf/shortcode/allow_in_block_themes_outside_content",
            "test_allow",
            10,
            allow_cb,
        );
        assert_eq!(acf_shortcode(&mut cx, &atts), s("Alpha"));

        // REST API: load_fields emits value + _source for show_in_rest group, [] for non-matching post_type.
        let rest_post = load_fields(&mut cx, 1, "post");
        assert_eq!(php::at_str(&rest_post, "int_select"), "a");
        assert_eq!(
            php::at_str(&php::at(&rest_post, "int_select_source"), "formatted_value"),
            "Alpha"
        );
        let rest_page = load_fields(&mut cx, 2, "page");
        assert_eq!(rest_page, php::empty_array());

        // REST API update_fields rejects unauthenticated writes, then writes through SCF when authenticated.
        assert!(
            update_fields(
                &mut cx,
                1,
                "post",
                &php::assoc([("int_allowed", s("Denied"))]),
            )
            .is_err()
        );
        cx.current_user = 1;
        update_fields(
            &mut cx,
            1,
            "post",
            &php::assoc([("int_allowed", s("Updated via REST"))]),
        )
        .unwrap();
        let rest_post2 = load_fields(&mut cx, 1, "post");
        assert_eq!(php::at_str(&rest_post2, "int_allowed"), "Updated via REST");

        // REST types endpoint scf_post_id returns null for core post types.
        assert_eq!(get_scf_post_id(&mut cx, "post"), Value::Null);
    }

    #[test]
    fn shortcode_and_bindings_enforce_options_user_password_revision_and_attachment_authz() {
        let mut cx = crate::vectors::new_ctx("shortcode-authz");
        crate::secure_custom_fields::boot(&mut cx);
        let allow_cb = wprs_hooks::Callback {
            function: Arc::new(|_cx: &mut crate::vectors::ParityCtx, _a: &[Value]| {
                Value::Bool(true)
            }),
            accepted_args: 0,
        };
        cx.hooks().add(
            "acf/shortcode/allow_in_block_themes_outside_content",
            "test_allow_authz",
            10,
            allow_cb,
        );

        let group = php::assoc([
            ("key", s("group_authz_sc")),
            ("title", s("Authz Shortcode Group")),
            (
                "location",
                php::list([
                    php::list([php::assoc([
                        ("param", s("post_type")),
                        ("operator", s("==")),
                        ("value", s("post")),
                    ])]),
                    php::list([php::assoc([
                        ("param", s("options_page")),
                        ("operator", s("==")),
                        ("value", s("all")),
                    ])]),
                    php::list([php::assoc([
                        ("param", s("user_form")),
                        ("operator", s("==")),
                        ("value", s("all")),
                    ])]),
                ]),
            ),
            (
                "fields",
                php::list([php::assoc([
                    ("key", s("field_sec_val")),
                    ("name", s("sec_val")),
                    ("label", s("Sec Val")),
                    ("type", s("text")),
                    ("allow_in_bindings", Value::Int(1)),
                ])]),
            ),
        ]);
        acf_add_local_field_group(&mut cx, &group);

        // Seed options and user_1 values.
        update_field(
            &mut cx,
            &s("field_sec_val"),
            s("Site API Key"),
            s("options"),
        );
        update_field(
            &mut cx,
            &s("field_sec_val"),
            s("Admin Private Bio"),
            s("user_1"),
        );

        // Seed a password-protected published post.
        let pw_post = crate::wp::post::wp_insert_post(
            &mut cx,
            &php::assoc([
                ("post_title", s("Locked Post")),
                ("post_status", s("publish")),
                ("post_type", s("post")),
                ("post_password", s("topsecret")),
                ("post_author", Value::Int(1)),
            ]),
        );
        assert!(pw_post > 0);
        update_field(
            &mut cx,
            &s("field_sec_val"),
            s("Password Secret"),
            Value::Int(pw_post),
        );

        // Seed a private post, plus genuine DB rows for its inherit revision,
        // its inherit attachment, and an unattached public inherit attachment.
        let priv_post = crate::wp::post::wp_insert_post(
            &mut cx,
            &php::assoc([
                ("post_title", s("Private Post")),
                ("post_status", s("private")),
                ("post_type", s("post")),
                ("post_author", Value::Int(1)),
            ]),
        );
        assert!(priv_post > 0, "priv_post inserted");
        let insert_raw_post = |cx: &mut crate::vectors::ParityCtx,
                               title: &str,
                               post_type: &str,
                               post_status: &str,
                               post_parent: i64|
         -> i64 {
            let table = crate::wp::db::table(cx, "posts");
            let sql = format!(
                "INSERT INTO {table} (post_author, post_date, post_date_gmt, post_content, post_title, post_excerpt, post_status, comment_status, ping_status, post_password, post_name, to_ping, pinged, post_modified, post_modified_gmt, post_content_filtered, post_parent, guid, menu_order, post_type, post_mime_type, comment_count) \
                 VALUES (1, '2025-01-01 00:00:00', '2025-01-01 00:00:00', '', '{title}', '', '{post_status}', 'closed', 'closed', '', '{title}', '', '', '2025-01-01 00:00:00', '2025-01-01 00:00:00', '', {post_parent}, '', 0, '{post_type}', '', 0)"
            );
            crate::wp::db::exec(cx, &sql).expect("insert raw post row");
            crate::wp::db::insert_id(cx)
        };
        let rev_post = insert_raw_post(&mut cx, "priv-rev", "revision", "inherit", priv_post);
        let priv_att = insert_raw_post(&mut cx, "priv-att", "attachment", "inherit", priv_post);
        let pub_att = insert_raw_post(&mut cx, "pub-att", "attachment", "inherit", 0);
        assert!(rev_post > 0, "rev_post inserted");
        assert!(priv_att > 0, "priv_att inserted");
        assert!(pub_att > 0, "pub_att inserted");
        let rev_row = crate::wp::post::get_post(&mut cx, rev_post).expect("rev_post exists");
        assert_eq!(
            (
                rev_row.post_type.as_str(),
                rev_row.post_status.as_str(),
                rev_row.post_parent
            ),
            ("revision", "inherit", priv_post)
        );
        let pub_post = crate::wp::post::get_post(&mut cx, pub_att).expect("pub_att exists");
        assert_eq!(
            (
                pub_post.post_type.as_str(),
                pub_post.post_status.as_str(),
                pub_post.post_parent
            ),
            ("attachment", "inherit", 0)
        );
        update_field(
            &mut cx,
            &s("field_sec_val"),
            s("Revision Secret"),
            Value::Int(rev_post),
        );
        update_field(
            &mut cx,
            &s("field_sec_val"),
            s("Private Att Secret"),
            Value::Int(priv_att),
        );
        update_field(
            &mut cx,
            &s("field_sec_val"),
            s("Public Att Value"),
            Value::Int(pub_att),
        );

        // Unauthenticated visitor must be blocked from options, user_1, password-protected post,
        // revision, and attachment of private post, while still reading public attachment.
        cx.current_user = 0;
        assert_eq!(
            acf_shortcode(
                &mut cx,
                &php::assoc([("field", s("sec_val")), ("post_id", s("options"))])
            ),
            Value::Null
        );
        assert_eq!(
            acf_shortcode(
                &mut cx,
                &php::assoc([("field", s("sec_val")), ("post_id", s("user_1"))])
            ),
            Value::Null
        );
        assert_eq!(
            acf_shortcode(
                &mut cx,
                &php::assoc([("field", s("sec_val")), ("post_id", Value::Int(pw_post))])
            ),
            Value::Null
        );
        assert_eq!(
            acf_shortcode(
                &mut cx,
                &php::assoc([("field", s("sec_val")), ("post_id", Value::Int(rev_post))])
            ),
            Value::Null
        );
        assert_eq!(
            acf_shortcode(
                &mut cx,
                &php::assoc([("field", s("sec_val")), ("post_id", Value::Int(priv_att))])
            ),
            Value::Null
        );
        assert_eq!(
            acf_shortcode(
                &mut cx,
                &php::assoc([("field", s("sec_val")), ("post_id", Value::Int(pub_att))])
            ),
            s("Public Att Value")
        );

        // Block binding must also reject password-protected post for anonymous visitors.
        let mut pw_ctx = PhpArray::new();
        pw_ctx.insert(php::key("postId"), Value::Int(pw_post));
        let mut key_args = PhpArray::new();
        key_args.insert(php::key("key"), s("sec_val"));
        assert_eq!(
            get_value(&mut cx, &key_args, &pw_ctx, "content"),
            Some(s(""))
        );

        // Administrator CAN read options, user_1, password-protected post, and revision.
        cx.current_user = 1;
        assert_eq!(
            acf_shortcode(
                &mut cx,
                &php::assoc([("field", s("sec_val")), ("post_id", s("options"))])
            ),
            s("Site API Key")
        );
        assert_eq!(
            acf_shortcode(
                &mut cx,
                &php::assoc([("field", s("sec_val")), ("post_id", s("user_1"))])
            ),
            s("Admin Private Bio")
        );
        assert_eq!(
            acf_shortcode(
                &mut cx,
                &php::assoc([("field", s("sec_val")), ("post_id", Value::Int(pw_post))])
            ),
            s("Password Secret")
        );
        assert_eq!(
            acf_shortcode(
                &mut cx,
                &php::assoc([("field", s("sec_val")), ("post_id", Value::Int(rev_post))])
            ),
            s("Revision Secret")
        );
    }
}
