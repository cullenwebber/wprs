//! Ported `WP_Terms_List_Table` (`wp-admin/includes/class-wp-terms-list-table.php`).

use crate::Ctx;
use wprs_hooks::apply_filters;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::QueryContext as _;

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn prop_str(v: &Value, name: &str) -> String {
    let bytes = match v {
        Value::Object { properties, .. } | Value::Array(properties) => properties
            .get(&key(name))
            .map(Value::to_string_bytes)
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    String::from_utf8_lossy(&bytes).into_owned()
}

fn prop_int(v: &Value, name: &str) -> i64 {
    match v {
        Value::Object { properties, .. } | Value::Array(properties) => {
            properties.get(&key(name)).map_or(0, Value::to_int)
        }
        _ => 0,
    }
}

fn is_hierarchical(taxonomy: &str) -> bool {
    taxonomy == "category"
}

fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') {
            out.push(b as char);
        } else if b == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn esc_url_str(ctx: &mut Ctx, s: &str) -> String {
    wprs_formatting::url::esc_url(ctx, text(s), Value::Null, text("display"))
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_else(|_| s.to_owned())
}

fn esc_attr_str(ctx: &mut Ctx, s: &str) -> String {
    wprs_formatting::escaping::esc_attr(ctx, s.as_bytes())
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_else(|_| s.to_owned())
}

fn number_format_i18n(ctx: &mut Ctx, n: i64) -> String {
    let v = wprs_formatting::numbers::number_format_i18n(ctx, &Value::Int(n), &Value::Int(0));
    String::from_utf8_lossy(&v.to_string_bytes()).into_owned()
}

/// `WP_Terms_List_Table::__construct( $args )`
pub(crate) fn construct(taxonomy: &str, post_type: &str) -> Value {
    let tax = if taxonomy.is_empty() {
        "post_tag"
    } else {
        taxonomy
    };
    let pt = if post_type.is_empty()
        || !matches!(post_type, "post" | "page" | "attachment" | "wp_navigation")
    {
        "post"
    } else {
        post_type
    };
    let mut out = PhpArray::new();
    out.insert(key("plural"), text("tags"));
    out.insert(key("singular"), text("tag"));
    out.insert(key("taxonomy"), text(tax));
    out.insert(key("post_type"), text(pt));
    Value::Array(out)
}

/// `WP_Terms_List_Table::ajax_user_can()`
pub(crate) fn ajax_user_can(is_admin: bool) -> Value {
    Value::Bool(is_admin)
}

/// `WP_Terms_List_Table::prepare_items()`
pub(crate) fn prepare_items(
    ctx: &mut Ctx,
    taxonomy: &str,
    search: &str,
    orderby: &str,
    order: &str,
    page: i64,
) -> Value {
    let mut per_page: i64 = 20;
    if taxonomy == "post_tag" {
        per_page = apply_filters(ctx, "edit_tags_per_page", Value::Int(per_page), &[]).to_int();
        per_page = apply_filters(ctx, "tagsperpage", Value::Int(per_page), &[]).to_int();
    } else if taxonomy == "category" {
        per_page =
            apply_filters(ctx, "edit_categories_per_page", Value::Int(per_page), &[]).to_int();
    }
    let page = page.max(1);
    let offset = (page - 1) * per_page;

    let mut cb_args = PhpArray::new();
    cb_args.insert(key("taxonomy"), text(taxonomy));
    cb_args.insert(key("search"), text(search.trim()));
    cb_args.insert(key("page"), Value::Int(page));
    cb_args.insert(key("number"), Value::Int(per_page));
    cb_args.insert(key("hide_empty"), Value::Int(0));
    if !orderby.trim().is_empty() {
        cb_args.insert(key("orderby"), text(orderby.trim()));
    }
    if !order.trim().is_empty() {
        cb_args.insert(key("order"), text(order.trim()));
    }
    cb_args.insert(key("offset"), Value::Int(offset));

    let p = ctx.table_prefix().to_owned();
    let tax_esc = String::from_utf8_lossy(&wprs_db::esc_sql(taxonomy.as_bytes())).into_owned();
    let where_search = if !search.trim().is_empty() {
        let liked = wprs_db::helpers::esc_like(search.trim().as_bytes());
        let s_esc = String::from_utf8_lossy(&wprs_db::esc_sql(&liked)).into_owned();
        format!(" AND (t.name LIKE '%{s_esc}%' OR t.slug LIKE '%{s_esc}%')")
    } else {
        String::new()
    };
    let rows = ctx
        .query_rows(&format!(
            "SELECT t.term_id FROM {p}terms t INNER JOIN {p}term_taxonomy tt ON t.term_id = tt.term_id WHERE tt.taxonomy = '{tax_esc}'{where_search} ORDER BY t.name ASC"
        ))
        .unwrap_or_default();
    let total_items = rows.len() as i64;

    let mut out = PhpArray::new();
    out.insert(key("callback_args"), Value::Array(cb_args));
    out.insert(key("total_items"), Value::Int(total_items));
    out.insert(key("per_page"), Value::Int(per_page));
    Value::Array(out)
}

/// `WP_Terms_List_Table::no_items()`
pub(crate) fn no_items(taxonomy: &str) -> &'static str {
    match taxonomy {
        "category" => "No categories found.",
        _ => "No tags found.",
    }
}

/// `WP_Terms_List_Table::get_bulk_actions()`
pub(crate) fn get_bulk_actions(is_admin: bool) -> Value {
    let mut out = PhpArray::new();
    if is_admin {
        out.insert(key("delete"), text("Delete"));
    }
    Value::Array(out)
}

/// `WP_Terms_List_Table::current_action()`
pub(crate) fn current_action(action: &str, _action2: &str, has_delete_tags: bool) -> Value {
    if action == "delete" && has_delete_tags {
        return text("bulk-delete");
    }
    if !action.is_empty() && action != "-1" {
        return text(action);
    }
    Value::Bool(false)
}

/// `WP_Terms_List_Table::get_columns()`
pub(crate) fn get_columns(taxonomy: &str) -> Value {
    let mut cols = PhpArray::new();
    cols.insert(key("cb"), text("<input type=\"checkbox\" />"));
    cols.insert(key("name"), text("Name"));
    cols.insert(key("description"), text("Description"));
    cols.insert(key("slug"), text("Slug"));
    if taxonomy == "link_category" {
        cols.insert(key("links"), text("Links"));
    } else {
        cols.insert(key("posts"), text("Count"));
    }
    Value::Array(cols)
}

/// `WP_Terms_List_Table::get_sortable_columns()`
pub(crate) fn get_sortable_columns(taxonomy: &str, has_orderby: bool) -> Value {
    let name_text = if !has_orderby && is_hierarchical(taxonomy) {
        "Table ordered hierarchically."
    } else {
        "Table ordered by Name."
    };
    let make4 = |a: &str, b: bool, c: &str, d: &str| {
        let mut arr = PhpArray::new();
        arr.insert(Key::Int(0), text(a));
        arr.insert(Key::Int(1), Value::Bool(b));
        arr.insert(Key::Int(2), text(c));
        arr.insert(Key::Int(3), text(d));
        Value::Array(arr)
    };
    let mut name_arr = PhpArray::new();
    name_arr.insert(Key::Int(0), text("name"));
    name_arr.insert(Key::Int(1), Value::Bool(false));
    name_arr.insert(Key::Int(2), text("Name"));
    name_arr.insert(Key::Int(3), text(name_text));
    name_arr.insert(Key::Int(4), text("asc"));

    let mut out = PhpArray::new();
    out.insert(key("name"), Value::Array(name_arr));
    out.insert(
        key("description"),
        make4(
            "description",
            false,
            "Description",
            "Table ordered by Description.",
        ),
    );
    out.insert(
        key("slug"),
        make4("slug", false, "Slug", "Table ordered by Slug."),
    );
    out.insert(
        key("posts"),
        make4("count", false, "Count", "Table ordered by Posts Count."),
    );
    out.insert(
        key("links"),
        make4("count", false, "Links", "Table ordered by Links."),
    );
    Value::Array(out)
}

/// `WP_Terms_List_Table::display_rows_or_placeholder()` (placeholder branch when empty)
pub(crate) fn display_rows_or_placeholder_empty(taxonomy: &str) -> String {
    format!(
        "<tr class=\"no-items\"><td class=\"colspanchange\" colspan=\"5\">{}</td></tr>",
        no_items(taxonomy)
    )
}

/// `WP_Terms_List_Table::column_cb( $item )`
pub(crate) fn column_cb(term: &Value, is_admin: bool) -> String {
    if is_admin {
        let id = prop_int(term, "term_id");
        let name = prop_str(term, "name");
        format!(
            "<input type=\"checkbox\" name=\"delete_tags[]\" value=\"{id}\" id=\"cb-select-{id}\" />\
             <label for=\"cb-select-{id}\"><span class=\"screen-reader-text\">Select {name}</span></label>"
        )
    } else {
        "&nbsp;".to_owned()
    }
}

/// `WP_Terms_List_Table::column_name( $tag )`
pub(crate) fn column_name(
    ctx: &mut Ctx,
    taxonomy: &str,
    post_type: &str,
    term: &Value,
    level: i64,
    is_admin: bool,
    request_uri: &str,
) -> String {
    let pad = "&#8212; ".repeat(level.max(0) as usize);
    let raw_name = prop_str(term, "name");
    let padded = format!("{pad} {raw_name}");
    let filtered_name = apply_filters(ctx, "term_name", text(&padded), std::slice::from_ref(term));
    let mut name = String::from_utf8_lossy(&filtered_name.to_string_bytes()).into_owned();
    let id = prop_int(term, "term_id");
    let slug = prop_str(term, "slug");
    let parent = prop_int(term, "parent");

    if is_admin {
        let base = crate::login::admin_url(ctx, "term.php", "admin")
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        let mut edit_link = format!("{base}?taxonomy={taxonomy}&tag_ID={id}");
        if !post_type.is_empty() {
            edit_link.push_str(&format!("&post_type={post_type}"));
        }
        edit_link.push_str(&format!("&wp_http_referer={}", urlencode(request_uri)));
        let esc_link = esc_url_str(ctx, &edit_link);
        name = format!("<a class=\"row-title\" href=\"{esc_link}\">{name}</a>");
    }

    let mut out = format!("<strong>{name}</strong><br />");
    let qe_enabled = apply_filters(
        ctx,
        "quick_edit_enabled_for_taxonomy",
        Value::Bool(true),
        &[text(taxonomy)],
    )
    .to_bool();
    if qe_enabled {
        let mut qe_term = term.clone();
        if let Value::Object {
            ref mut properties, ..
        } = qe_term
        {
            properties.insert(key("filter"), text("edit"));
        }
        let ed_slug = apply_filters(ctx, "editable_slug", text(&slug), &[qe_term]);
        let ed_slug_s = String::from_utf8_lossy(&ed_slug.to_string_bytes()).into_owned();
        out.push_str(&format!(
            "<div class=\"hidden\" id=\"inline_{id}\">\
             <div class=\"name\">{raw_name}</div>\
             <div class=\"slug\">{ed_slug_s}</div>\
             <div class=\"parent\">{parent}</div></div>"
        ));
    }
    out
}

/// `WP_Terms_List_Table::get_default_primary_column_name()`
pub(crate) fn get_default_primary_column_name() -> &'static str {
    "name"
}

/// `WP_Terms_List_Table::get_primary_column_aria_label( $term )`
pub(crate) fn get_primary_column_aria_label(term: &Value) -> String {
    prop_str(term, "name")
}

/// `WP_Terms_List_Table::handle_row_actions( $item, $column_name, $primary )`
#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_row_actions(
    ctx: &mut Ctx,
    taxonomy: &str,
    post_type: &str,
    term: &Value,
    column_name: &str,
    primary: &str,
    is_admin: bool,
    request_uri: &str,
) -> String {
    if primary != column_name {
        return String::new();
    }
    let id = prop_int(term, "term_id");
    let name = prop_str(term, "name");
    let mut actions = PhpArray::new();

    if is_admin {
        let base = crate::login::admin_url(ctx, "term.php", "admin")
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        let mut edit_link = format!("{base}?taxonomy={taxonomy}&tag_ID={id}");
        if !post_type.is_empty() {
            edit_link.push_str(&format!("&post_type={post_type}"));
        }
        edit_link.push_str(&format!("&wp_http_referer={}", urlencode(request_uri)));
        let esc_link = esc_url_str(ctx, &edit_link);
        let edit_aria = esc_attr_str(ctx, &format!("Edit &#8220;{name}&#8221;"));
        actions.insert(
            key("edit"),
            text(&format!(
                "<a href=\"{esc_link}\" aria-label=\"{edit_aria}\">Edit</a>"
            )),
        );
        let qe_enabled = apply_filters(
            ctx,
            "quick_edit_enabled_for_taxonomy",
            Value::Bool(true),
            &[text(taxonomy)],
        )
        .to_bool();
        if qe_enabled {
            let qe_aria = esc_attr_str(ctx, &format!("Quick edit &#8220;{name}&#8221; inline"));
            actions.insert(
                key("inline hide-if-no-js"),
                text(&format!(
                    "<button type=\"button\" class=\"button-link editinline\" aria-label=\"{qe_aria}\" aria-expanded=\"false\">Quick&nbsp;Edit</button>"
                )),
            );
        }
        let old_uid = ctx.current_user;
        ctx.current_user = 1;
        let nonce = crate::admin::page::nonce(ctx, &format!("delete-tag_{id}")).unwrap_or_default();
        ctx.current_user = old_uid;
        let del_url = format!(
            "edit-tags.php?action=delete&amp;taxonomy={taxonomy}&amp;tag_ID={id}&amp;_wpnonce={nonce}"
        );
        let del_aria = esc_attr_str(ctx, &format!("Delete &#8220;{name}&#8221;"));
        actions.insert(
            key("delete"),
            text(&format!(
                "<a href=\"{del_url}\" class=\"delete-tag aria-button-if-js\" aria-label=\"{del_aria}\">Delete</a>"
            )),
        );
    }

    if taxonomy == "category" || taxonomy == "post_tag" {
        let link = crate::category_template::get_term_link(ctx, term, taxonomy.as_bytes())
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();
        let view_aria = esc_attr_str(ctx, &format!("View &#8220;{name}&#8221; archive"));
        actions.insert(
            key("view"),
            text(&format!(
                "<a href=\"{link}\" aria-label=\"{view_aria}\">View</a>"
            )),
        );
    }

    let actions = apply_filters(
        ctx,
        "tag_row_actions",
        Value::Array(actions),
        std::slice::from_ref(term),
    );
    let actions = apply_filters(
        ctx,
        &format!("{taxonomy}_row_actions"),
        actions,
        std::slice::from_ref(term),
    );

    let arr = match actions {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    };
    if arr.is_empty() {
        return String::new();
    }
    let total = arr.iter().count();
    let mut out = String::from("<div class=\"row-actions\">");
    for (i, (k, v)) in arr.iter().enumerate() {
        let action_key = match k {
            Key::String(b) => String::from_utf8_lossy(b).into_owned(),
            Key::Int(n) => n.to_string(),
        };
        let link_html = String::from_utf8_lossy(&v.to_string_bytes()).into_owned();
        let sep = if i + 1 < total { " | " } else { "" };
        out.push_str(&format!(
            "<span class='{action_key}'>{link_html}{sep}</span>"
        ));
    }
    out.push_str("</div><button type=\"button\" class=\"toggle-row\"><span class=\"screen-reader-text\">Show more details</span></button>");
    out
}

/// `WP_Terms_List_Table::column_description( $tag )`
pub(crate) fn column_description(term: &Value) -> String {
    let desc = prop_str(term, "description");
    if !desc.is_empty() {
        desc
    } else {
        "<span aria-hidden=\"true\">&#8212;</span><span class=\"screen-reader-text\">No description</span>".to_owned()
    }
}

/// `WP_Terms_List_Table::column_slug( $tag )`
pub(crate) fn column_slug(ctx: &mut Ctx, term: &Value) -> Value {
    let slug = prop_str(term, "slug");
    apply_filters(
        ctx,
        "editable_slug",
        text(&slug),
        std::slice::from_ref(term),
    )
}

/// `WP_Terms_List_Table::column_posts( $tag )`
pub(crate) fn column_posts(ctx: &mut Ctx, taxonomy: &str, post_type: &str, term: &Value) -> String {
    let count_n = prop_int(term, "count");
    let count = number_format_i18n(ctx, count_n);
    let slug = prop_str(term, "slug");
    let mut params: Vec<(&str, String)> = match taxonomy {
        "category" => vec![("category_name", slug)],
        "post_tag" => vec![("tag", slug)],
        _ => vec![("taxonomy", taxonomy.to_owned()), ("term", slug)],
    };
    if post_type != "post" {
        params.push(("post_type", post_type.to_owned()));
    }
    let base = if post_type == "attachment" {
        "upload.php"
    } else {
        "edit.php"
    };
    let qs: Vec<String> = params
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    let url = format!("{base}?{}", qs.join("&"));
    let esc = esc_url_str(ctx, &url);
    format!("<a href='{esc}'>{count}</a>")
}

/// `WP_Terms_List_Table::column_links( $tag )`
pub(crate) fn column_links(ctx: &mut Ctx, term: &Value) -> String {
    let count_n = prop_int(term, "count");
    let count = number_format_i18n(ctx, count_n);
    if count_n != 0 {
        let id = prop_int(term, "term_id");
        format!("<a href='link-manager.php?cat_id={id}'>{count}</a>")
    } else {
        count
    }
}

/// `WP_Terms_List_Table::column_default( $item, $column_name )`
pub(crate) fn column_default(
    ctx: &mut Ctx,
    taxonomy: &str,
    term: &Value,
    column_name: &str,
) -> Value {
    let id = prop_int(term, "term_id");
    apply_filters(
        ctx,
        &format!("manage_{taxonomy}_custom_column"),
        text(""),
        &[text(column_name), Value::Int(id)],
    )
}

/// `WP_Terms_List_Table::inline_edit()` `quick_edit_custom_box` hook check.
pub(crate) fn inline_edit_custom_box(ctx: &mut Ctx, taxonomy: &str) -> Value {
    let cols = apply_filters(
        ctx,
        &format!("manage_edit-{taxonomy}_columns"),
        get_columns(taxonomy),
        &[],
    );
    if let Value::Array(arr) = cols {
        for (k, _) in arr.iter() {
            let name = match k {
                Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                Key::Int(n) => n.to_string(),
            };
            if matches!(
                name.as_str(),
                "cb" | "description" | "name" | "slug" | "posts"
            ) {
                continue;
            }
            wprs_hooks::do_action(
                ctx,
                "quick_edit_custom_box",
                &[text(&name), text("edit-tags"), text(taxonomy)],
            );
        }
    }
    Value::Null
}
