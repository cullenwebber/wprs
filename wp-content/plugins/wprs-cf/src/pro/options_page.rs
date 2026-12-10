//! pro/options-page.php: `acf_options_page`, `acf_add_options_page()`,
//! `acf_add_options_sub_page()`, `acf_get_options_pages()`, `acf_get_options_page()`,
//! `acf_update_options_page()`, and live wp-admin Options Page rendering & saving.

use std::sync::Arc;

use crate::includes::acf_field_functions::acf_get_fields;
use crate::includes::acf_field_group_functions::acf_get_field_groups;
use crate::includes::acf_helper_functions::acf_slugify;
use crate::includes::forms::{form_nonce_action_for_options_page, save_acf_options_page_form};
use crate::includes::render::{acf_render_fields, esc};
use crate::wp::php::{self, PhpArray, Value, s};
use crate::wp::{ScfContext, state};
use wprs_sdk::{
    AdminPageMeta, AdminPageRegistration, AdminPageRequest, AdminPageResponse, register_admin_page,
};

#[derive(Debug, Default)]
pub struct OptionsPagesState {
    pub pages: PhpArray,
    pub last_utility_menu: i64,
}

fn op_state<C: ScfContext>(cx: &mut C) -> &mut OptionsPagesState {
    state::get::<C, OptionsPagesState>(cx)
}

fn is_numeric_val(v: &Value) -> bool {
    match v {
        Value::Int(_) | Value::Float(_) => true,
        Value::String(b) => {
            let t = String::from_utf8_lossy(b);
            let t = t.trim();
            !t.is_empty() && t.parse::<f64>().is_ok()
        }
        _ => false,
    }
}

/// `acf_options_page::validate_page( $page )`.
pub fn acf_validate_options_page<C: ScfContext>(cx: &mut C, page: &Value) -> Value {
    let raw = if !page.to_bool() {
        php::assoc([
            ("page_title", s("Options")),
            ("menu_title", s("Options")),
            ("menu_slug", s("acf-options")),
        ])
    } else if php::is_string(page) {
        php::assoc([("page_title", page.clone()), ("menu_title", page.clone())])
    } else if php::is_array(page) {
        page.clone()
    } else {
        php::empty_array()
    };
    let defaults = php::as_array(&php::assoc([
        ("page_title", s("")),
        ("menu_title", s("")),
        ("menu_slug", s("")),
        ("capability", s("edit_posts")),
        ("parent_slug", s("")),
        ("position", Value::Null),
        ("icon_url", Value::Bool(false)),
        ("redirect", Value::Bool(true)),
        ("post_id", s("options")),
        ("autoload", Value::Bool(false)),
        ("update_button", s("Update")),
        ("updated_message", s("Options Updated")),
    ]));
    let mut page = php::wp_parse_args(&raw, &defaults);
    for (old, new) in [
        ("title", "page_title"),
        ("menu", "menu_title"),
        ("slug", "menu_slug"),
        ("parent", "parent_slug"),
    ] {
        if !php::empty_at(&page, old) {
            let v = php::at(&page, old);
            php::set(&mut page, new, v);
        }
    }
    if php::empty_at(&page, "menu_title") {
        let pt = php::at(&page, "page_title");
        php::set(&mut page, "menu_title", pt);
    }
    if php::empty_at(&page, "menu_slug") {
        let slug = format!(
            "acf-options-{}",
            acf_slugify(cx, &php::at_str(&page, "menu_title"), "-")
        );
        php::set(&mut page, "menu_slug", s(&slug));
    }
    let pos = php::at(&page, "position");
    php::set(
        &mut page,
        "position",
        if is_numeric_val(&pos) {
            Value::Int(pos.to_int())
        } else {
            Value::Null
        },
    );
    wprs_hooks::apply_filters(cx, "acf/validate_options_page", page, &[])
}

/// `acf_add_options_page( $page = '' )`.
pub fn acf_add_options_page<C: ScfContext>(cx: &mut C, page: &Value) -> Value {
    let page = acf_validate_options_page(cx, page);
    let slug = php::at_str(&page, "menu_slug");
    if op_state(cx).pages.get_bytes(slug.as_bytes()).is_some() {
        return Value::Bool(false);
    }
    op_state(cx).pages.insert(php::key(&slug), page.clone());
    register_options_admin_screen(cx, &page);
    page
}

/// `acf_add_options_sub_page( $page = '' )`.
pub fn acf_add_options_sub_page<C: ScfContext>(cx: &mut C, page: &Value) -> Value {
    let mut page = acf_validate_options_page(cx, page);
    if php::empty_at(&page, "parent_slug") {
        php::set(&mut page, "parent_slug", s("acf-options"));
    }
    if php::at_str(&page, "parent_slug") == "acf-options"
        && op_state(cx).pages.get_bytes(b"acf-options").is_none()
    {
        acf_add_options_page(cx, &s(""));
    }
    acf_add_options_page(cx, &page)
}

/// `acf_get_options_pages()`.
pub fn acf_get_options_pages<C: ScfContext>(cx: &mut C) -> Value {
    let raw_pages = op_state(cx).pages.clone();
    if raw_pages.is_empty() {
        return Value::Bool(false);
    }
    let mut entries: Vec<(String, Value)> = Vec::new();
    for (k, _) in raw_pages.iter() {
        let slug = match k {
            php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
            php::Key::Int(n) => n.to_string(),
        };
        let filtered = acf_get_options_page(cx, &slug);
        entries.push((slug, filtered));
    }
    // Sort: top-level first in registration order, then child pages grouped by parent + position.
    let mut parent_order: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for (_, p) in &entries {
        let ps = php::at_str(p, "parent_slug");
        if !ps.is_empty() && !parent_order.contains_key(&ps) {
            let next = parent_order.len();
            parent_order.insert(ps, next);
        }
    }
    let indexed: Vec<(usize, String, Value)> = entries
        .into_iter()
        .enumerate()
        .map(|(i, (s, v))| (i, s, v))
        .collect();
    let mut indexed = indexed;
    indexed.sort_by_key(|(reg_idx, _, page)| {
        let ps = php::at_str(page, "parent_slug");
        if ps.is_empty() {
            (0usize, 0usize, 0usize, 0i64, *reg_idx)
        } else {
            let po = *parent_order.get(&ps).unwrap_or(&0);
            let pos = php::at(page, "position");
            let has_pos = is_numeric_val(&pos);
            (
                1usize,
                po,
                if has_pos { 0 } else { 1 },
                if has_pos { pos.to_int() } else { 0 },
                *reg_idx,
            )
        }
    });
    let mut pages: Vec<(String, Value)> = indexed.into_iter().map(|(_, s, v)| (s, v)).collect();

    // Calculate parent => child redirects and assign positions to top-level pages.
    for i in 0..pages.len() {
        if !php::empty_at(&pages[i].1, "parent_slug") {
            continue;
        }
        if !php::at(&pages[i].1, "position").to_bool() {
            op_state(cx).last_utility_menu += 1;
            let next_pos = op_state(cx).last_utility_menu;
            php::set(&mut pages[i].1, "position", Value::Int(next_pos));
        }
        if !php::at(&pages[i].1, "redirect").to_bool() {
            continue;
        }
        let parent = php::at_str(&pages[i].1, "menu_slug");
        let mut child = String::new();
        for (_, sub_page) in pages.iter_mut() {
            if php::at_str(sub_page, "parent_slug") != parent {
                continue;
            }
            if child.is_empty() {
                child = php::at_str(sub_page, "menu_slug");
            }
            php::set(sub_page, "parent_slug", s(&child));
        }
        if !child.is_empty() {
            let orig = php::at(&pages[i].1, "menu_slug");
            php::set(&mut pages[i].1, "_menu_slug", orig);
            php::set(&mut pages[i].1, "menu_slug", s(&child));
        }
    }

    let mut out = PhpArray::new();
    for (slug, page) in pages {
        out.insert(php::key(&slug), page);
    }
    wprs_hooks::apply_filters(cx, "acf/get_options_pages", Value::Array(out), &[])
}

/// `acf_get_options_page( $slug )`.
pub fn acf_get_options_page<C: ScfContext>(cx: &mut C, slug: &str) -> Value {
    let Some(page) = op_state(cx).pages.get_bytes(slug.as_bytes()).cloned() else {
        return Value::Bool(false);
    };
    wprs_hooks::apply_filters(cx, "acf/get_options_page", page, &[s(slug)])
}

/// `acf_update_options_page( $slug, $data )`.
pub fn acf_update_options_page<C: ScfContext>(cx: &mut C, slug: &str, data: &Value) -> Value {
    let Some(existing) = op_state(cx).pages.get_bytes(slug.as_bytes()).cloned() else {
        return Value::Bool(false);
    };
    let merged = php::wp_parse_args(data, &php::as_array(&existing));
    op_state(cx).pages.insert(php::key(slug), merged.clone());
    merged
}

fn register_options_admin_screen<C: ScfContext>(cx: &mut C, page: &Value) {
    let slug = php::at_str(page, "menu_slug");
    let page_title = php::at_str(page, "page_title");
    let menu_title = php::at_str(page, "menu_title");
    let cap = {
        let c = php::at_str(page, "capability");
        if c.is_empty() { "edit_posts".into() } else { c }
    };
    let parent = {
        let p = php::at_str(page, "parent_slug");
        if p.is_empty() || p == "none" {
            None
        } else {
            Some(p)
        }
    };
    let icon = {
        let i = php::at_str(page, "icon_url");
        if i.is_empty() || i == "0" || i == "false" {
            "dashicons-admin-generic".into()
        } else {
            i
        }
    };
    let slug_for_cb = slug.clone();
    register_admin_page(
        cx,
        AdminPageRegistration {
            meta: AdminPageMeta {
                slug,
                page_title,
                menu_title,
                capability: cap,
                parent_slug: parent,
                icon,
                position: 82,
                ..Default::default()
            },
            handler: Arc::new(move |cx: &mut C, req: &AdminPageRequest| {
                handle_options_page(cx, req, &slug_for_cb)
            }),
        },
    );
}

fn handle_options_page<C: ScfContext>(
    cx: &mut C,
    req: &AdminPageRequest,
    slug: &str,
) -> AdminPageResponse {
    let page = acf_get_options_page(cx, slug);
    if !page.to_bool() {
        return AdminPageResponse::Error {
            status: 404,
            message: "Options page not found.".into(),
        };
    }
    let required_cap = {
        let c = php::at_str(&page, "capability");
        if c.is_empty() {
            "manage_options".into()
        } else {
            c
        }
    };
    if !cx.host_current_user_can(&required_cap) {
        return AdminPageResponse::Error {
            status: 403,
            message: "Sorry, you are not allowed to access this options page.".into(),
        };
    }
    let page_title = php::at_str(&page, "page_title");
    let post_id_str = {
        let p = php::at_str(&page, "post_id");
        if p.is_empty() { "options".into() } else { p }
    };
    let update_btn = {
        let u = php::at_str(&page, "update_button");
        if u.is_empty() { "Update".into() } else { u }
    };
    let updated_msg = {
        let m = php::at_str(&page, "updated_message");
        if m.is_empty() {
            "Options Updated".into()
        } else {
            m
        }
    };

    if req.method == "POST" {
        if !save_acf_options_page_form(cx, slug, &s(&post_id_str), &req.post) {
            return AdminPageResponse::Error {
                status: 403,
                message: "Security check failed (invalid or expired nonce).".into(),
            };
        }
        let url = cx.host_admin_url(&format!("admin.php?page={slug}&message=1"));
        return AdminPageResponse::Redirect(url);
    }

    let notice = if req
        .query
        .get_bytes(b"message")
        .is_some_and(|v| php::str_of(v) == "1")
    {
        format!(
            "<div id=\"message\" class=\"updated notice is-dismissible\"><p>{}</p></div>",
            esc(&updated_msg)
        )
    } else {
        String::new()
    };

    let groups = acf_get_field_groups(cx, &php::assoc([("options_page", s(slug))]));
    let nonce_action = form_nonce_action_for_options_page(slug, &post_id_str);
    let nonce = cx.host_create_nonce(&nonce_action);
    let pid = s(&post_id_str);
    let mut boxes_html = String::new();
    for group in php::values(&groups) {
        let title = php::at_str(&group, "title");
        let fields = acf_get_fields(cx, &group);
        let rendered = acf_render_fields(cx, &fields, &pid, "div", "label");
        boxes_html.push_str(&format!(
            "<div class=\"postbox acf-postbox\"><div class=\"postbox-header\"><h2 class=\"hndle\">{}</h2></div><div class=\"inside acf-fields -top\">{rendered}</div></div>",
            esc(&title)
        ));
    }
    if boxes_html.is_empty() {
        boxes_html = "<div class=\"postbox\"><div class=\"inside\"><p>No field groups are currently assigned to this options page. Assign a field group with Location Rule <code>Options Page == ".to_string()
            + &esc(slug)
            + "</code>.</p></div></div>";
    }

    let html = format!(
        "<div class=\"wrap acf-settings-wrap\">\
        <h1>{}</h1>\
        {notice}\
        <form id=\"post\" method=\"post\" name=\"post\">\
        <input type=\"hidden\" name=\"_acf_screen\" value=\"options\" />\
        <input type=\"hidden\" name=\"_acf_post_id\" value=\"{}\" />\
        <input type=\"hidden\" name=\"_acf_nonce\" value=\"{}\" />\
        <div id=\"poststuff\"><div id=\"post-body\" class=\"metabox-holder columns-2\">\
        <div id=\"post-body-content\">{boxes_html}</div>\
        <div id=\"postbox-container-1\" class=\"postbox-container\">\
        <div class=\"postbox\"><div class=\"postbox-header\"><h2 class=\"hndle\">Publish</h2></div>\
        <div class=\"inside\"><div id=\"major-publishing-actions\">\
        <input type=\"submit\" class=\"button button-primary button-large\" value=\"{}\" />\
        </div></div></div></div>\
        </div></div>\
        </form></div>",
        esc(&page_title),
        esc(&post_id_str),
        esc(&nonce),
        esc(&update_btn)
    );
    AdminPageResponse::Html(html)
}
