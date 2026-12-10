//! includes/class-acf-internal-post-type.php: `ACF_Internal_Post_Type`.
//!
//! PHP subclasses (`ACF_Field_Group`, `ACF_Post_Type`, ...) become a
//! [`PostTypeDef`] plus, where the subclass overrides a method, a branch to
//! its module (see `post_types::class_acf_field_group`).

use std::sync::Arc;

use super::acf_helper_functions::{
    acf_cache_key, acf_disable_filters, acf_enable_filters, acf_maybe_unserialize,
};
use super::acf_utility_functions::store;
use super::acf_wp_functions::{
    acf_insert_or_update_internal_post, acf_maybe_kses_internal_post_settings,
};
use super::api::api_helpers::{
    acf_current_user_can_admin, acf_extract_vars, acf_get_setting, acf_parse_types, acf_translate,
};
use super::local_fields as local;
use super::post_types::class_acf_field_group as field_group;
use crate::wp::php::{self, PhpArray, Value, s};
use crate::wp::post;
use crate::wp::{ScfContext, cache};

/// The class properties of one `ACF_Internal_Post_Type` subclass.
#[derive(Debug)]
pub struct PostTypeDef {
    pub post_type: &'static str,
    pub post_key_prefix: &'static str,
    pub cache_key: &'static str,
    pub cache_key_plural: &'static str,
    pub hook_name: &'static str,
    pub hook_name_plural: &'static str,
    pub store: &'static str,
    /// `get_settings_array()`.
    pub settings: fn() -> PhpArray,
}

impl PostTypeDef {
    fn is_field_group(&self) -> bool {
        self.post_type == "acf-field-group"
    }
}

/// `__construct()`: stores and the filters every subclass adds.
pub fn construct<C: ScfContext>(cx: &mut C, def: &'static PostTypeDef) {
    store(cx, def.store).multisite = true;
    store(cx, "internal-post-types").set(&s(def.post_type), s(def.post_type));
    let cb = wprs_hooks::Callback {
        function: Arc::new(move |cx: &mut C, args: &[Value]| {
            translate_post(cx, def, args.first().cloned().unwrap_or(Value::Null))
        }),
        accepted_args: 1,
    };
    cx.hooks().add(
        &format!("acf/validate_{}", def.hook_name),
        &format!("{}::translate_post", def.post_type),
        10,
        cb,
    );
    let cb = wprs_hooks::Callback {
        function: Arc::new(move |_cx: &mut C, args: &[Value]| {
            let slug = args.first().cloned().unwrap_or(Value::Null);
            let post_type = args.get(3).map(php::str_of).unwrap_or_default();
            if post_type == def.post_type {
                args.get(5).cloned().unwrap_or(Value::Null)
            } else {
                slug
            }
        }),
        accepted_args: 6,
    };
    cx.hooks().add(
        "wp_unique_post_slug",
        &format!("{}::apply_unique_post_slug", def.post_type),
        999,
        cb,
    );
    let cb = wprs_hooks::Callback {
        function: Arc::new(move |cx: &mut C, args: &[Value]| {
            let new_status = args.first().cloned().unwrap_or(Value::Null);
            let id = args.get(1).map(Value::to_int).unwrap_or(0);
            if post::get_post_type(cx, id).as_deref() == Some(def.post_type) {
                args.get(2).cloned().unwrap_or(Value::Null)
            } else {
                new_status
            }
        }),
        accepted_args: 3,
    };
    cx.hooks().add(
        "wp_untrash_post_status",
        &format!("{}::untrash_post_status", def.post_type),
        10,
        cb,
    );
}

/// `get_post( $id )`.
pub fn get_post<C: ScfContext>(cx: &mut C, def: &PostTypeDef, id: &Value) -> Value {
    let id = match id {
        Value::Object { properties, .. } => {
            properties.get_bytes(b"ID").cloned().unwrap_or(Value::Null)
        }
        other => other.clone(),
    };
    if store(cx, def.store).has(&id) {
        return store(cx, def.store).get(&id);
    }
    let is_local = local::acf_is_local_internal_post_type(cx, &id, def.post_type);
    let mut post = if is_local {
        local::acf_get_local_internal_post_type(cx, &id, def.post_type)
    } else {
        get_raw_post(cx, def, &id)
    };
    if !post.to_bool() {
        return Value::Bool(false);
    }
    post = validate_post(cx, def, post);
    post = wprs_hooks::apply_filters(cx, &format!("acf/load_{}", def.hook_name), post, &[]);
    let valid = php::is_array(&post) && php::isset(&post, "key") && php::isset(&post, "ID");
    let scalar = def.is_field_group()
        || (php::is_scalar(&php::at(&post, "key")) && php::is_scalar(&php::at(&post, "ID")));
    if !valid || !scalar {
        return Value::Bool(false);
    }
    let key = php::at(&post, "key");
    let pid = php::at(&post, "ID");
    let st = store(cx, def.store);
    st.set(&key, post.clone());
    st.alias(&key, &[pid]);
    post
}

/// `get_raw_post( $id )`.
pub fn get_raw_post<C: ScfContext>(cx: &mut C, def: &PostTypeDef, id: &Value) -> Value {
    let Some(p) = get_post_object(cx, def, id) else {
        return Value::Bool(false);
    };
    if p.post_type != def.post_type {
        return Value::Bool(false);
    }
    let mut raw = Value::Array(php::to_array(acf_maybe_unserialize(&s(&p.post_content))));
    php::set(&mut raw, "ID", Value::Int(p.id));
    php::set(&mut raw, "title", s(&p.post_title));
    php::set(&mut raw, "key", s(&p.post_name));
    php::set(&mut raw, "menu_order", Value::Int(p.menu_order));
    php::set(
        &mut raw,
        "active",
        Value::Bool(matches!(p.post_status.as_str(), "publish" | "auto-draft")),
    );
    raw
}

/// `get_post_object( $id )`.
pub fn get_post_object<C: ScfContext>(
    cx: &mut C,
    def: &PostTypeDef,
    id: &Value,
) -> Option<post::WpPost> {
    if php::is_numeric(id) {
        let p = post::get_post(cx, id.to_int())?;
        return (p.post_type == def.post_type).then_some(p);
    }
    if let Value::String(b) = id {
        let id = String::from_utf8_lossy(b).into_owned();
        let cache_key = format!("{}{id}", def.cache_key);
        let post_id = match cache::get(cx, &cache_key, "secure-custom-fields") {
            Some(v) => v.to_int(),
            None => {
                let query_key = format!("acf_{}key", def.post_key_prefix);
                let args = php::assoc([
                    ("posts_per_page", Value::Int(1)),
                    ("post_type", s(def.post_type)),
                    (
                        "post_status",
                        php::list([s("publish"), s("acf-disabled"), s("trash")]),
                    ),
                    ("orderby", s("menu_order title")),
                    ("order", s("ASC")),
                    ("suppress_filters", Value::Bool(false)),
                    ("cache_results", Value::Bool(true)),
                    ("update_post_meta_cache", Value::Bool(false)),
                    ("update_post_term_cache", Value::Bool(false)),
                    (query_key.as_str(), s(&id)),
                ]);
                let found = post::get_posts(cx, &args).first().map_or(0, |p| p.id);
                cache::set(cx, &cache_key, Value::Int(found), "secure-custom-fields");
                found
            }
        };
        if post_id != 0 {
            return post::get_post(cx, post_id);
        }
    }
    None
}

/// `is_post_key( $id )`.
pub fn is_post_key<C: ScfContext>(cx: &mut C, def: &PostTypeDef, id: &Value) -> bool {
    if let Value::String(b) = id
        && b.starts_with(def.post_key_prefix.as_bytes())
    {
        return true;
    }
    wprs_hooks::apply_filters(
        cx,
        &format!("acf/is_{}_key", def.hook_name),
        Value::Bool(false),
        &[id.clone(), s(def.post_type)],
    )
    .to_bool()
}

/// `validate_post( $post )`.
pub fn validate_post<C: ScfContext>(cx: &mut C, def: &PostTypeDef, post: Value) -> Value {
    if php::is_array(&post) && !php::empty_at(&post, "_valid") {
        return post;
    }
    let mut post = php::wp_parse_args(&post, &(def.settings)());
    let id = php::at(&post, "ID").to_int();
    let order = php::at(&post, "menu_order").to_int();
    let active = php::at(&post, "active").to_bool();
    php::set(&mut post, "ID", Value::Int(id));
    php::set(&mut post, "menu_order", Value::Int(order));
    php::set(&mut post, "active", Value::Bool(active));
    php::set(&mut post, "_valid", Value::Bool(true));
    wprs_hooks::apply_filters(cx, &format!("acf/validate_{}", def.hook_name), post, &[])
}

/// `translate_post( $post )`.
pub fn translate_post<C: ScfContext>(cx: &mut C, def: &PostTypeDef, mut post: Value) -> Value {
    let l10n = acf_get_setting(cx, "l10n", Value::Null).to_bool();
    let domain = acf_get_setting(cx, "l10n_textdomain", Value::Null).to_bool();
    if l10n && domain {
        let title = acf_translate(cx, php::at(&post, "title"));
        php::set(&mut post, "title", title);
        post =
            wprs_hooks::apply_filters(cx, &format!("acf/translate_{}", def.hook_name), post, &[]);
    }
    post
}

/// `get_posts( $filter )`.
pub fn get_posts<C: ScfContext>(cx: &mut C, def: &PostTypeDef, filter: &Value) -> Value {
    let mut posts = PhpArray::new();
    for raw in php::values(&get_raw_posts(cx, def)) {
        let p = get_post(cx, def, &php::at(&raw, "ID"));
        php::push(&mut posts, p);
    }
    let posts = wprs_hooks::apply_filters(
        cx,
        &format!("acf/load_{}", def.hook_name_plural),
        Value::Array(posts),
        &[s(def.post_type)],
    );
    if filter.to_bool() && posts.to_bool() {
        return filter_posts(cx, def, &posts, filter);
    }
    posts
}

/// `get_raw_posts()`.
pub fn get_raw_posts<C: ScfContext>(cx: &mut C, def: &PostTypeDef) -> Value {
    let cache_key = acf_cache_key(cx, def.cache_key_plural);
    let ids: Vec<i64> = match cache::get(cx, &cache_key, "secure-custom-fields") {
        Some(v) => php::values(&v).iter().map(Value::to_int).collect(),
        None => {
            let args = php::assoc([
                ("posts_per_page", Value::Int(-1)),
                ("post_type", s(def.post_type)),
                ("orderby", s("menu_order title")),
                ("order", s("ASC")),
                ("suppress_filters", Value::Bool(false)),
                ("cache_results", Value::Bool(true)),
                ("update_post_meta_cache", Value::Bool(false)),
                ("update_post_term_cache", Value::Bool(false)),
                ("post_status", php::list([s("publish"), s("acf-disabled")])),
            ]);
            let ids: Vec<i64> = post::get_posts(cx, &args).iter().map(|p| p.id).collect();
            cache::set(
                cx,
                &cache_key,
                php::list(ids.iter().map(|i| Value::Int(*i))),
                "secure-custom-fields",
            );
            ids
        }
    };
    let mut out = PhpArray::new();
    for id in ids {
        let raw = get_raw_post(cx, def, &Value::Int(id));
        if raw.to_bool() {
            php::push(&mut out, raw);
        }
    }
    Value::Array(out)
}

/// `filter_posts( $posts, $args )`.
pub fn filter_posts<C: ScfContext>(
    cx: &mut C,
    def: &PostTypeDef,
    posts: &Value,
    args: &Value,
) -> Value {
    if def.is_field_group() {
        return field_group::filter_posts(cx, def, posts, args);
    }
    base_filter_posts(posts, args)
}

/// `ACF_Internal_Post_Type::filter_posts()` (the parent implementation).
pub fn base_filter_posts(posts: &Value, args: &Value) -> Value {
    if php::isset(args, "active") {
        let want = php::at(args, "active").to_bool();
        let mut out = PhpArray::new();
        if let Value::Array(a) = posts {
            for (k, p) in a.iter() {
                if php::at(p, "active").to_bool() == want {
                    out.insert(k.clone(), p.clone());
                }
            }
        }
        return Value::Array(out);
    }
    posts.clone()
}

/// `update_post( $post )`.
pub fn update_post<C: ScfContext>(cx: &mut C, def: &PostTypeDef, post: Value) -> Value {
    let post = validate_post(cx, def, post);
    let post = php::wp_unslash(post);
    let post = acf_parse_types(&post);
    let post =
        wprs_hooks::apply_filters(cx, &format!("acf/pre_update_{}", def.hook_name), post, &[]);
    let mut post = acf_maybe_kses_internal_post_settings(cx, post);
    let mut content = post.clone();
    acf_extract_vars(
        &mut content,
        &[
            "ID",
            "key",
            "title",
            "menu_order",
            "fields",
            "active",
            "_valid",
            "_parent",
        ],
    );
    let title = php::at_str(&post, "title");
    let excerpt = wprs_sdk::formatting::sanitize_title(cx, &title, "").unwrap_or_default();
    let parent = if php::empty_at(&post, "_parent") {
        0
    } else {
        php::at(&post, "_parent").to_int()
    };
    let save = php::assoc([
        ("ID", php::at(&post, "ID")),
        (
            "post_status",
            s(if php::at(&post, "active").to_bool() {
                "publish"
            } else {
                "acf-disabled"
            }),
        ),
        ("post_type", s(def.post_type)),
        ("post_title", php::at(&post, "title")),
        ("post_name", php::at(&post, "key")),
        ("post_excerpt", s(&excerpt)),
        (
            "post_content",
            Value::String(php::maybe_serialize(&content)),
        ),
        ("menu_order", php::at(&post, "menu_order")),
        ("comment_status", s("closed")),
        ("ping_status", s("closed")),
        ("post_parent", Value::Int(parent)),
    ]);
    let save = php::wp_slash(save);
    let post_id = acf_insert_or_update_internal_post(cx, &save);
    if !php::at(&post, "ID").to_bool() {
        php::set(&mut post, "ID", Value::Int(post_id));
    }
    flush_post_cache(cx, def, &post);
    wprs_hooks::do_action(
        cx,
        &format!("acf/update_{}", def.hook_name),
        &[post.clone()],
    );
    post
}

/// `flush_post_cache( $post )`.
pub fn flush_post_cache<C: ScfContext>(cx: &mut C, def: &PostTypeDef, post: &Value) {
    let key = php::at(post, "key");
    store(cx, def.store).remove(&key);
    let k = acf_cache_key(cx, &format!("{}{}", def.cache_key, php::str_of(&key)));
    cache::delete(cx, &k, "secure-custom-fields");
    let k = acf_cache_key(cx, def.cache_key_plural);
    cache::delete(cx, &k, "secure-custom-fields");
    crate::secure_custom_fields::invalidate_boot_probe(cx);
}

/// `delete_post( $id )`.
pub fn delete_post<C: ScfContext>(cx: &mut C, def: &PostTypeDef, id: &Value) -> bool {
    acf_disable_filters(cx);
    let p = get_post(cx, def, id);
    if !p.to_bool() || !php::at(&p, "ID").to_bool() {
        return false;
    }
    if def.is_field_group() {
        field_group::delete_fields(cx, &p);
    }
    post::wp_delete_post(cx, php::at(&p, "ID").to_int());
    flush_post_cache(cx, def, &p);
    wprs_hooks::do_action(cx, &format!("acf/delete_{}", def.hook_name), &[p]);
    true
}

/// `trash_post( $id )`.
pub fn trash_post<C: ScfContext>(cx: &mut C, def: &PostTypeDef, id: &Value) -> bool {
    acf_disable_filters(cx);
    let p = get_post(cx, def, id);
    if !p.to_bool() || !php::at(&p, "ID").to_bool() {
        return false;
    }
    if def.is_field_group() {
        field_group::trash_fields(cx, &p);
    }
    post::wp_trash_post(cx, php::at(&p, "ID").to_int());
    flush_post_cache(cx, def, &p);
    wprs_hooks::do_action(cx, &format!("acf/trash_{}", def.hook_name), &[p]);
    true
}

/// `untrash_post( $id )`.
pub fn untrash_post<C: ScfContext>(cx: &mut C, def: &PostTypeDef, id: &Value) -> bool {
    acf_disable_filters(cx);
    let p = get_post(cx, def, id);
    if !p.to_bool() || !php::at(&p, "ID").to_bool() {
        return false;
    }
    if def.is_field_group() {
        field_group::untrash_fields(cx, &p);
    }
    post::wp_untrash_post(cx, php::at(&p, "ID").to_int());
    flush_post_cache(cx, def, &p);
    wprs_hooks::do_action(cx, &format!("acf/untrash_{}", def.hook_name), &[p]);
    true
}

/// `is_post( $post )`.
pub fn is_post(post: &Value) -> bool {
    php::is_array(post) && php::isset(post, "key") && php::isset(post, "title")
}

/// `update_post_active_status( $id, $activate )`.
pub fn update_post_active_status<C: ScfContext>(
    cx: &mut C,
    def: &PostTypeDef,
    id: &Value,
    activate: bool,
) -> bool {
    acf_disable_filters(cx);
    let mut p = get_post(cx, def, id);
    if !p.to_bool() || !php::at(&p, "ID").to_bool() {
        return false;
    }
    php::set(&mut p, "active", Value::Bool(activate));
    let updated = update_post(cx, def, p);
    wprs_hooks::do_action(
        cx,
        &format!("acf/update_{}_active_status", def.hook_name),
        std::slice::from_ref(&updated),
    );
    php::isset(&updated, "active")
        && php::identical(&Value::Bool(activate), &php::at(&updated, "active"))
}

/// `get_post_edit_link( $post_id )`.
pub fn get_post_edit_link<C: ScfContext>(cx: &mut C, post_id: &Value) -> String {
    if post_id.to_bool() && acf_current_user_can_admin(cx) {
        return cx.host_admin_url(&format!(
            "post.php?post={}&action=edit",
            php::str_of(post_id)
        ));
    }
    String::new()
}

/// `prepare_post_for_export( $post )`.
pub fn prepare_post_for_export<C: ScfContext>(
    cx: &mut C,
    def: &PostTypeDef,
    mut post: Value,
) -> Value {
    acf_extract_vars(&mut post, &["ID", "local", "_valid"]);
    if def.is_field_group() {
        let fields = super::acf_field_functions::acf_prepare_fields_for_export(
            cx,
            &php::at(&post, "fields"),
        );
        php::set(&mut post, "fields", fields);
    }
    wprs_hooks::apply_filters(
        cx,
        &format!("acf/prepare_{}_for_export", def.hook_name),
        post,
        &[],
    )
}

/// `prepare_post_for_import( $post )`.
pub fn prepare_post_for_import<C: ScfContext>(
    cx: &mut C,
    def: &PostTypeDef,
    mut post: Value,
) -> Value {
    if def.is_field_group() && !php::empty_at(&post, "fields") {
        let key = php::at(&post, "key");
        let mut fields = php::at(&post, "fields");
        if let Value::Array(a) = &mut fields {
            let mut out = PhpArray::new();
            for (k, f) in a.iter() {
                let mut f = f.clone();
                php::set(&mut f, "parent", key.clone());
                let index = match k {
                    php::Key::Int(n) => Value::Int(*n),
                    php::Key::String(b) => Value::String(b.clone()),
                };
                php::set(&mut f, "menu_order", index);
                out.insert(k.clone(), f);
            }
            *a = out;
        }
        php::set(&mut post, "fields", fields);
    }
    wprs_hooks::apply_filters(
        cx,
        &format!("acf/prepare_{}_for_import", def.hook_name),
        post,
        &[],
    )
}

/// `import_post( $post )`.
pub fn import_post<C: ScfContext>(cx: &mut C, def: &PostTypeDef, post: Value) -> Value {
    let filters = acf_disable_filters(cx);
    let post = validate_post(cx, def, post);
    let post = prepare_post_for_import(cx, def, post);
    let post = if def.is_field_group() {
        field_group::import_fields(cx, def, post)
    } else {
        post
    };
    let post = update_post(cx, def, post);
    acf_enable_filters(cx, &filters);
    wprs_hooks::do_action(
        cx,
        &format!("acf/import_{}", def.hook_name),
        std::slice::from_ref(&post),
    );
    post
}

/// `duplicate_post( $id, $new_post_id )` (wrapped in
/// `acf_skip_internal_post_sanitization` by its caller).
pub fn duplicate_post<C: ScfContext>(
    cx: &mut C,
    def: &PostTypeDef,
    id: &Value,
    new_post_id: i64,
) -> Value {
    acf_disable_filters(cx);
    if new_post_id < 0 {
        return Value::Bool(false);
    }
    if new_post_id != 0 {
        match post::get_post(cx, new_post_id) {
            Some(t) if t.post_type == def.post_type => {}
            _ => return Value::Bool(false),
        }
    }
    let mut p = get_post(cx, def, id);
    if !p.to_bool() || !php::at(&p, "ID").to_bool() {
        return Value::Bool(false);
    }
    let fields = if def.is_field_group() {
        super::acf_field_functions::acf_get_fields(cx, &php::at(&p, "ID"))
    } else {
        Value::Null
    };
    php::set(&mut p, "ID", Value::Int(new_post_id));
    let key = super::acf_utility_functions::uniqid(cx, def.post_key_prefix);
    php::set(&mut p, "key", s(&key));
    if new_post_id == 0 {
        let title = format!("{} (copy)", php::at_str(&p, "title"));
        php::set(&mut p, "title", s(&title));
    }
    if !php::at(&p, "ID").to_bool() {
        let new_id = post::wp_insert_post(
            cx,
            &php::assoc([("post_title", s(&key)), ("post_type", s(def.post_type))]),
        );
        php::set(&mut p, "ID", Value::Int(new_id));
    }
    if def.is_field_group() {
        let parent = php::at(&p, "ID").to_int();
        super::acf_field_functions::acf_duplicate_fields(cx, &fields, parent);
    }
    let p = update_post(cx, def, p);
    wprs_hooks::do_action(
        cx,
        &format!("acf/duplicate_{}", def.hook_name),
        std::slice::from_ref(&p),
    );
    p
}
