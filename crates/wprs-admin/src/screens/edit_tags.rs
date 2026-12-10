//! wp-admin/edit-tags.php for categories and tags: WP_Terms_List_Table
//! (search box, pagination, sortable headers, the hierarchical _rows walk,
//! row actions), the Add form with its parent dropdown, the term messages
//! (edit-tag-messages.php) and the Quick Edit row.
use super::options::{Request, unslash};
use super::page::{self, Admin, esc_attr, esc_html, esc_url, lossy, nonce, option};
use super::profile::nonce_field;
use super::routes::Screen;
use super::{Result, require_unhooked, unsupported};
use crate::{Ctx, login};
use wprs_feeds::Response;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::{QueryContext as _, Row};
use wprs_theme::ThemeContext as _;

/// Optional output buffer for callbacks hooked into `edit-tags.php` / `edit-tag-form.php` actions.
#[derive(Debug, Default)]
pub struct TermFormHookOutput(pub String);

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn fire_action_html(ctx: &mut Ctx, hook: &str, args: &[Value], out: &mut String) {
    ctx.theme_state()
        .features
        .get_mut::<TermFormHookOutput>()
        .0
        .clear();
    wprs_hooks::do_action(ctx, hook, args);
    let chunk = std::mem::take(&mut ctx.theme_state().features.get_mut::<TermFormHookOutput>().0);
    out.push_str(&chunk);
}

fn fire_action_deprecated_html(
    ctx: &mut Ctx,
    hook: &str,
    args: &[Value],
    version: &str,
    replacement: &str,
    out: &mut String,
) {
    ctx.theme_state()
        .features
        .get_mut::<TermFormHookOutput>()
        .0
        .clear();
    wprs_hooks::do_action_deprecated(
        ctx,
        hook,
        args,
        version.as_bytes(),
        replacement.as_bytes(),
        b"",
        false,
    );
    let chunk = std::mem::take(&mut ctx.theme_state().features.get_mut::<TermFormHookOutput>().0);
    out.push_str(&chunk);
}

fn parent_zero_obj() -> Value {
    let mut props = PhpArray::new();
    props.insert(key("parent"), Value::Int(0));
    Value::Object {
        class: "stdClass".to_owned(),
        properties: props,
    }
}

fn term_row_object(term: &Row) -> Value {
    let mut props = PhpArray::new();
    props.insert(key("term_id"), Value::Int(int(&field(term, "term_id"))));
    props.insert(key("name"), Value::String(field(term, "name")));
    props.insert(key("slug"), Value::String(field(term, "slug")));
    props.insert(
        key("term_group"),
        Value::Int(int(&field(term, "term_group"))),
    );
    props.insert(
        key("term_taxonomy_id"),
        Value::Int(int(&field(term, "term_taxonomy_id"))),
    );
    props.insert(key("taxonomy"), Value::String(field(term, "taxonomy")));
    props.insert(
        key("description"),
        Value::String(field(term, "description")),
    );
    props.insert(key("parent"), Value::Int(int(&field(term, "parent"))));
    props.insert(key("count"), Value::Int(int(&field(term, "count"))));
    props.insert(key("filter"), s("edit"));
    Value::Object {
        class: "WP_Term".to_owned(),
        properties: props,
    }
}

fn tax_object(tax: &Tax) -> Value {
    let mut props = PhpArray::new();
    props.insert(key("name"), s(tax.name));
    props.insert(key("label"), s(tax.label));
    props.insert(key("hierarchical"), Value::Bool(tax.hierarchical));
    Value::Object {
        class: "WP_Taxonomy".to_owned(),
        properties: props,
    }
}

/// Port of `wp-admin/includes/edit-tag-messages.php` including the
/// `term_updated_messages` filter.
pub fn term_updated_message(ctx: &mut Ctx, taxonomy: &str, msg_num: i64) -> Option<String> {
    fn build_msgs(items: [&str; 7]) -> Value {
        let mut arr = PhpArray::new();
        for (i, item) in items.iter().enumerate() {
            arr.insert(Key::Int(i as i64), s(item));
        }
        Value::Array(arr)
    }

    let mut messages = PhpArray::new();
    messages.insert(
        key("_item"),
        build_msgs([
            "",
            "Item added.",
            "Item deleted.",
            "Item updated.",
            "Item not added.",
            "Item not updated.",
            "Items deleted.",
        ]),
    );
    messages.insert(
        key("category"),
        build_msgs([
            "",
            "Category added.",
            "Category deleted.",
            "Category updated.",
            "Category not added.",
            "Category not updated.",
            "Categories deleted.",
        ]),
    );
    messages.insert(
        key("post_tag"),
        build_msgs([
            "",
            "Tag added.",
            "Tag deleted.",
            "Tag updated.",
            "Tag not added.",
            "Tag not updated.",
            "Tags deleted.",
        ]),
    );

    let filtered =
        wprs_hooks::apply_filters(ctx, "term_updated_messages", Value::Array(messages), &[]);
    if msg_num == 0 {
        return None;
    }
    let Value::Array(map) = filtered else {
        return None;
    };
    let lookup = |bucket: &str| -> Option<String> {
        let Value::Array(inner) = map.get(&key(bucket))? else {
            return None;
        };
        let val = inner.get(&Key::Int(msg_num))?;
        let text = lossy(&val.to_string_bytes());
        if text.is_empty() || text == "0" {
            None
        } else {
            Some(text)
        }
    };
    if let Some(m) = lookup(taxonomy) {
        return Some(m);
    }
    if map.get(&key(taxonomy)).is_none() {
        return lookup("_item");
    }
    None
}

pub fn field(row: &Row, name: &str) -> Vec<u8> {
    row.iter()
        .find(|(column, _)| column == name)
        .and_then(|(_, value)| value.clone())
        .unwrap_or_default()
}
pub fn int(bytes: &[u8]) -> i64 {
    Value::String(bytes.to_vec()).to_int()
}
fn can(ctx: &mut Ctx, cap: &str, args: &[Value]) -> Result<bool> {
    wprs_auth::capabilities::current_user_can(ctx, cap.as_bytes(), args).map_err(|e| e.to_string())
}
fn s(value: &str) -> Value {
    Value::String(value.as_bytes().to_vec())
}

/// number_format_i18n() for the default locale.
fn number(n: i64) -> String {
    let digits = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// The two taxonomies whose screens are ported: their labels and caps.
pub struct Tax {
    pub name: &'static str,
    pub hierarchical: bool,
    /// The query var of its archive links; None uses taxonomy/term.
    pub query_var: Option<&'static str>,
    /// is_taxonomy_viewable(): View links and the toolbar node.
    pub view_item: Option<&'static str>,
    /// The count column: key and label (posts/Count or links/Links).
    pub count_column: (&'static str, &'static str, &'static str),
    pub label: &'static str,
    pub search_items: &'static str,
    pub add_new_item: &'static str,
    pub edit_item: &'static str,
    pub update_item: &'static str,
    pub back_to_items: &'static str,
    pub not_found: &'static str,
    pub items_list_navigation: &'static str,
    pub items_list: &'static str,
    pub manage_terms: &'static str,
    pub edit_terms: &'static str,
    pub delete_terms: &'static str,
    /// edit-tag-messages.php, indexes 1 to 6.
    pub messages: [&'static str; 6],
}

pub const CATEGORY: Tax = Tax {
    name: "category",
    hierarchical: true,
    query_var: Some("category_name"),
    view_item: Some("View Category"),
    count_column: ("posts", "Count", "Table ordered by Posts Count."),
    label: "Categories",
    search_items: "Search Categories",
    add_new_item: "Add Category",
    edit_item: "Edit Category",
    update_item: "Update Category",
    back_to_items: "&larr; Go to Categories",
    not_found: "No categories found.",
    items_list_navigation: "Categories list navigation",
    items_list: "Categories list",
    manage_terms: "manage_categories",
    edit_terms: "edit_categories",
    delete_terms: "delete_categories",
    messages: [
        "Category added.",
        "Category deleted.",
        "Category updated.",
        "Category not added.",
        "Category not updated.",
        "Categories deleted.",
    ],
};

pub const POST_TAG: Tax = Tax {
    name: "post_tag",
    hierarchical: false,
    query_var: Some("tag"),
    view_item: Some("View Tag"),
    count_column: ("posts", "Count", "Table ordered by Posts Count."),
    label: "Tags",
    search_items: "Search Tags",
    add_new_item: "Add Tag",
    edit_item: "Edit Tag",
    update_item: "Update Tag",
    back_to_items: "&larr; Go to Tags",
    not_found: "No tags found.",
    items_list_navigation: "Tags list navigation",
    items_list: "Tags list",
    manage_terms: "manage_post_tags",
    edit_terms: "edit_post_tags",
    delete_terms: "delete_post_tags",
    messages: [
        "Tag added.",
        "Tag deleted.",
        "Tag updated.",
        "Tag not added.",
        "Tag not updated.",
        "Tags deleted.",
    ],
};

/// edit-tag-messages.php's '_item' messages.
const ITEM_MESSAGES: [&str; 6] = [
    "Item added.",
    "Item deleted.",
    "Item updated.",
    "Item not added.",
    "Item not updated.",
    "Items deleted.",
];

/// link_category: its own labels over the non-hierarchical defaults.
pub const LINK_CATEGORY: Tax = Tax {
    name: "link_category",
    hierarchical: false,
    query_var: None,
    view_item: None,
    count_column: ("links", "Links", "Table ordered by Links."),
    label: "Link Categories",
    search_items: "Search Link Categories",
    add_new_item: "Add Link Category",
    edit_item: "Edit Link Category",
    update_item: "Update Link Category",
    back_to_items: "&larr; Go to Link Categories",
    not_found: "No tags found.",
    items_list_navigation: "Tags list navigation",
    items_list: "Tags list",
    manage_terms: "manage_links",
    edit_terms: "manage_links",
    delete_terms: "manage_links",
    messages: ITEM_MESSAGES,
};

/// wp_pattern_category, with the default term capabilities.
pub const WP_PATTERN_CATEGORY: Tax = Tax {
    name: "wp_pattern_category",
    hierarchical: false,
    query_var: None,
    view_item: None,
    count_column: ("posts", "Count", "Table ordered by Posts Count."),
    label: "Pattern Categories",
    search_items: "Search Pattern Categories",
    add_new_item: "Add Category",
    edit_item: "Edit Pattern Category",
    update_item: "Update Pattern Category",
    back_to_items: "&larr; Go to Pattern Categories",
    not_found: "No pattern categories found.",
    items_list_navigation: "Pattern Categories list navigation",
    items_list: "Pattern Categories list",
    manage_terms: "manage_categories",
    edit_terms: "manage_categories",
    delete_terms: "manage_categories",
    messages: ITEM_MESSAGES,
};

/// The taxonomies whose term screens are ported, by name.
pub fn tax_by_name(name: &[u8]) -> Option<&'static Tax> {
    match name {
        b"category" => Some(&CATEGORY),
        b"post_tag" => Some(&POST_TAG),
        b"link_category" => Some(&LINK_CATEGORY),
        b"wp_pattern_category" => Some(&WP_PATTERN_CATEGORY),
        _ => None,
    }
}

pub const NAME_FIELD_DESCRIPTION: &str = "The name is how it appears on your site.";
pub const SLUG_FIELD_DESCRIPTION: &str = "The &#8220;slug&#8221; is the URL-friendly version of the name. It is usually all lowercase and contains only letters, numbers, and hyphens.";
pub const DESC_FIELD_DESCRIPTION: &str =
    "The description is not prominent by default; however, some themes may show it.";

/// WP_Screen::get() defaults to post_tag and clears unregistered names.
fn screen_taxonomy(request: &Request) -> Option<&'static str> {
    match request.request("taxonomy") {
        None => Some(POST_TAG.name),
        Some(name) => wprs_model::registry::taxonomy(&name).map(|tax| tax.name),
    }
}

/// Sanitize a request key (lowercase ASCII alphanumerics, `_`, `-`).
fn sanitize_key_bytes(raw: &[u8]) -> String {
    raw.iter()
        .copied()
        .map(|b| b.to_ascii_lowercase())
        .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        .map(char::from)
        .collect()
}

/// Parse GET and form-urlencoded POST arguments while accepting arbitrary list
/// parameters (such as `delete_tags[]` or extra query args) without bailing.
fn parse_request(ctx: &Ctx, query: &str) -> Result<Request> {
    let get =
        wprs_php::functions::parse_str_lists(query.as_bytes()).ok_or("unparseable query string")?;
    let is_form = ctx.rest_body.1.as_ref().is_some_and(|v| {
        v.split(|b| *b == b';').next().is_some_and(|t| {
            t.trim_ascii()
                .eq_ignore_ascii_case(b"application/x-www-form-urlencoded")
        })
    });
    let post = if ctx.method == "POST" && is_form {
        let parsed = wprs_php::functions::parse_str_lists(&ctx.rest_body.0)
            .ok_or("unparseable form body")?;
        crate::login::add_magic_quotes(parsed)
    } else {
        PhpArray::new()
    };
    Ok(Request { get, post })
}

/// $_REQUEST['post_type'] for a term screen: the screen's post type and
/// the admin.php $typenow.
fn request_post_type(request: &Request) -> (String, String) {
    let Some(raw) = request.request("post_type") else {
        return ("post".to_string(), String::new());
    };
    let clean = sanitize_key_bytes(&raw);
    if clean.is_empty() {
        return ("post".to_string(), String::new());
    }
    if let Some(pt) = wprs_model::registry::post_type(clean.as_bytes()) {
        return (pt.name.to_string(), pt.name.to_string());
    }
    (clean.clone(), clean)
}

/// edit-tags.php and term.php's $parent_file and $submenu_file.
fn menu_files(admin: &mut Admin, tax: &Tax, post_type: &str) {
    let t = tax.name;
    if post_type == "post" && t == "link_category" {
        admin.parent_file = "link-manager.php".into();
        admin.submenu_file = Some("edit-tags.php?taxonomy=link_category".into());
    } else if post_type == "post" {
        admin.parent_file = "edit.php".into();
        admin.submenu_file = Some(format!("edit-tags.php?taxonomy={t}"));
    } else {
        admin.parent_file = format!("edit.php?post_type={post_type}");
        admin.submenu_file = Some(format!(
            "edit-tags.php?taxonomy={t}&amp;post_type={post_type}"
        ));
    }
}

/// The term hooks whose default callbacks are inlined here.
pub fn require_term_hooks_unhooked(ctx: &mut Ctx, tax: &Tax) -> Result<()> {
    let t = tax.name;
    for hook in [
        "get_term".to_string(),
        format!("get_{t}"),
        "get_terms".into(),
        "get_terms_args".into(),
        "get_terms_defaults".into(),
        "get_terms_orderby".into(),
        "get_terms_fields".into(),
        "terms_clauses".into(),
        "terms_pre_query".into(),
        "pre_get_terms".into(),
        "parse_term_query".into(),
        "get_terms_sql".into(),
        "list_terms_exclusions".into(),
        "wp_count_terms".into(),
        "term_name".into(),
        "term_description".into(),
        "term_slug".into(),
        format!("{t}_name"),
        format!("{t}_description"),
        format!("{t}_slug"),
        "edit_term_name".into(),
        "edit_term_slug".into(),
        "edit_term_description".into(),
        "edit_term_parent".into(),
        format!("edit_{t}_name"),
        format!("edit_{t}_slug"),
        format!("edit_{t}_description"),
        format!("edit_{t}_parent"),
        "get_edit_term_link".into(),
        "term_link".into(),
        "pre_term_link".into(),
        "category_link".into(),
        "tag_link".into(),
        "wp_admin_notice_args".into(),
        "wp_admin_notice_markup".into(),
        "wp_admin_notice".into(),
        "wp_dropdown_cats".into(),
        "list_cats".into(),
        "quick_edit_enabled_for_taxonomy".into(),
    ] {
        require_unhooked(ctx, &hook)?;
    }
    Ok(())
}

/// The term_name display filters in wp-admin: sanitize_text_field,
/// wp_kses_data, wptexturize, convert_chars, esc_html, _wp_specialchars.
pub fn display_name(ctx: &mut Ctx, name: &[u8]) -> Result<Vec<u8>> {
    let e = |e: &dyn std::fmt::Debug| format!("term name display filters: {e:?}");
    let value = wprs_formatting::text::sanitize_text_field(ctx, Value::String(name.to_vec()))
        .map_err(|x| e(&x))?
        .to_string_bytes();
    let value =
        wprs_formatting::kses::kses_context(ctx, &value, &s("term_name")).map_err(|x| e(&x))?;
    let value = wprs_formatting::texturize::wptexturize(ctx, &value).map_err(|x| e(&x))?;
    let value = wprs_formatting::chars::convert_chars(&value).map_err(|x| e(&x))?;
    let value = esc_html(ctx, &value)?.into_bytes();
    wprs_formatting::escaping::specialchars(ctx, &value, &Value::Int(0), &Value::Bool(false), false)
        .map_err(|x| e(&x))
}

/// The term_description display filters in wp-admin: wp_kses_data,
/// wptexturize, convert_chars, wpautop, shortcode_unautop.
fn display_description(ctx: &mut Ctx, description: &[u8]) -> Result<Vec<u8>> {
    let e = |e: &dyn std::fmt::Debug| format!("term description display filters: {e:?}");
    let value = wprs_formatting::kses::kses_context(ctx, description, &s("term_description"))
        .map_err(|x| e(&x))?;
    let value = wprs_formatting::texturize::wptexturize(ctx, &value).map_err(|x| e(&x))?;
    let value = wprs_formatting::chars::convert_chars(&value).map_err(|x| e(&x))?;
    let value = wprs_formatting::autop::wpautop(&value, true).map_err(|x| e(&x))?;
    wprs_formatting::autop::shortcode_unautop(ctx, &value).map_err(|x| e(&x))
}

/// The editable_slug filters: urldecode, then esc_textarea.
pub fn editable_slug(slug: &[u8]) -> Result<String> {
    let decoded = wprs_php::functions::urldecode(slug);
    Ok(lossy(&super::edit::esc_textarea(&decoded)?))
}

/// get_term( $id ) restricted to the taxonomy.
pub fn get_term(ctx: &mut Ctx, tax: &Tax, id: i64) -> Result<Option<Row>> {
    get_term_in_taxonomy(ctx, tax.name, id)
}

fn get_term_in_taxonomy(ctx: &mut Ctx, taxonomy: &'static str, id: i64) -> Result<Option<Row>> {
    if id <= 0 {
        return Ok(None);
    }
    let prefix = ctx.table_prefix();
    Ok(ctx
        .query_rows(&format!(
            "SELECT t.*, tt.* FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE t.term_id = {id} AND tt.taxonomy = '{taxonomy}' LIMIT 1",
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next())
}

/// get_ancestors( $id, $taxonomy, 'taxonomy' ).
fn ancestors(ctx: &mut Ctx, tax: &Tax, term: &Row) -> Result<Vec<i64>> {
    let mut out: Vec<i64> = Vec::new();
    let mut parent = int(&field(term, "parent"));
    while parent > 0 && !out.contains(&parent) {
        out.push(parent);
        parent = match get_term(ctx, tax, parent)? {
            Some(row) => int(&field(&row, "parent")),
            None => break,
        };
    }
    Ok(out)
}

/// _get_term_hierarchy( $taxonomy ) from its `{$taxonomy}_children` option,
/// rebuilt and stored when the option holds no array.
fn term_hierarchy(ctx: &mut Ctx, tax: &Tax) -> Result<Vec<(i64, Vec<i64>)>> {
    let option_name = format!("{}_children", tax.name);
    if let Value::Array(children) = option(ctx, &option_name)? {
        return Ok(children
            .iter()
            .map(|(parent, kids)| {
                let parent = match parent {
                    wprs_php::Key::Int(n) => *n,
                    wprs_php::Key::String(s) => int(s),
                };
                let kids = match kids {
                    Value::Array(kids) => kids.iter().map(|(_, k)| k.to_int()).collect(),
                    _ => Vec::new(),
                };
                (parent, kids)
            })
            .collect());
    }
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_rows(&format!(
            "SELECT term_id, parent FROM {prefix}term_taxonomy WHERE taxonomy = '{}' AND parent > 0",
            tax.name
        ))
        .map_err(|e| e.to_string())?;
    let mut map: Vec<(i64, Vec<i64>)> = Vec::new();
    for row in rows {
        let tid = int(&field(&row, "term_id"));
        let parent = int(&field(&row, "parent"));
        match map.iter_mut().find(|(p, _)| *p == parent) {
            Some((_, kids)) => kids.push(tid),
            None => map.push((parent, vec![tid])),
        }
    }
    Ok(map)
}

/// The screen's request arguments.
pub struct Args {
    /// trim( wp_unslash( $_REQUEST['s'] ) ) when not empty().
    pub search: Vec<u8>,
    /// wp_unslash( $_REQUEST['s'] ) when set.
    pub s: Option<Vec<u8>>,
    /// empty( $_REQUEST['s'] ).
    pub s_empty: bool,
    pub paged: Option<i64>,
    pub orderby: Option<Vec<u8>>,
    pub order: Option<Vec<u8>>,
    /// $_GET['orderby'] is set (get_sortable_columns, print_column_headers).
    pub get_orderby: Option<Vec<u8>>,
    pub get_order: Option<Vec<u8>>,
    pub message: i64,
    pub error: bool,
}

fn parse_args(request: &Request) -> Args {
    let request_text = |name: &str| request.request_slashed(name).map(|v| unslash(&v));
    let non_empty =
        |name: &str| request_text(name).filter(|v| !v.is_empty() && v.as_slice() != b"0");
    let paged = request_text("paged")
        .map(|value| wprs_php::absint(&Value::String(value)).to_int())
        .filter(|&n| n > 0);
    let message =
        request_text("message").map_or(0, |value| wprs_php::absint(&Value::String(value)).to_int());
    let s_raw = request_text("s");
    let s_non_empty = s_raw
        .as_ref()
        .filter(|v| !v.is_empty() && v.as_slice() != b"0");
    let search = s_non_empty
        .map(|v| v.trim_ascii().to_vec())
        .unwrap_or_default();
    let get_string = |name: &str| match request
        .get
        .get(&wprs_php::Key::from_bytes(name.as_bytes().to_vec()))
    {
        Some(Value::String(v)) => Some(v.clone()),
        _ => None,
    };
    Args {
        s_empty: s_non_empty.is_none(),
        s: s_raw,
        search,
        paged,
        orderby: non_empty("orderby").map(|v| v.trim_ascii().to_vec()),
        order: non_empty("order").map(|v| v.trim_ascii().to_vec()),
        get_orderby: get_string("orderby"),
        get_order: get_string("order"),
        message,
        error: request.request("error").is_some(),
    }
}

pub struct TermsTable {
    tax: &'static Tax,
    args: Args,
    items: Vec<Row>,
    /// callback_args 'number' and 'offset'.
    number: i64,
    offset: i64,
    per_page: i64,
    total_items: i64,
    total_pages: i64,
    /// get_pagenum() after set_pagination_args().
    pagenum: i64,
    /// posts_list_mode is 'excerpt'.
    excerpt_mode: bool,
    /// get_hidden_columns( $screen ).
    hidden: Vec<String>,
    /// The screen's post type.
    post_type: String,
}

/// get_hidden_columns() for a term screen: the stored list, else none.
fn hidden_columns(ctx: &mut Ctx, tax: &Tax) -> Result<Vec<String>> {
    for hook in ["default_hidden_columns", "hidden_columns"] {
        require_unhooked(ctx, hook)?;
    }
    let stored = page::user_option(
        ctx,
        ctx.current_user,
        &format!("manageedit-{}columnshidden", tax.name),
    )?;
    let Value::Array(items) = stored else {
        return Ok(Vec::new());
    };
    let mut hidden = Vec::new();
    for (_, item) in items.iter() {
        if let Value::String(name) = item {
            let col = lossy(name);
            if col != "name" && col != "cb" {
                hidden.push(col);
            }
        }
    }
    Ok(hidden)
}

/// get_column_count(): the five columns less the hidden ones.
fn column_count(tax: &Tax, hidden: &[String]) -> usize {
    let columns = ["cb", "name", "description", "slug", tax.count_column.0];
    5 - columns
        .iter()
        .filter(|c| hidden.iter().any(|h| h == *c))
        .count()
}

/// WP_Term_Query's ORDER BY for an `orderby` argument.
fn order_clause(orderby: Option<&[u8]>, order: Option<&[u8]>) -> String {
    let orderby = orderby.map(|o| lossy(o).to_ascii_lowercase());
    let column = match orderby.as_deref() {
        None | Some("name") => "t.name",
        Some("term_id" | "id") => "t.term_id",
        Some("slug") => "t.slug",
        Some("term_group") => "t.term_group",
        Some("count") => "tt.count",
        Some("parent") => "tt.parent",
        Some("taxonomy") => "tt.taxonomy",
        Some("term_taxonomy_id") => "tt.term_taxonomy_id",
        Some("description") => "tt.description",
        Some("none") => return String::new(),
        Some(_) => "t.name",
    };
    let order = match order {
        None => "ASC",
        Some(order) if order.eq_ignore_ascii_case(b"asc") => "ASC",
        Some(_) => "DESC",
    };
    format!(" ORDER BY {column} {order}")
}

fn esc_like(value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    for &b in value {
        if matches!(b, b'\\' | b'%' | b'_') {
            out.push(b'\\');
        }
        out.push(b);
    }
    out
}

fn search_where(search: &[u8]) -> Result<String> {
    if search.is_empty() {
        return Ok(String::new());
    }
    let like = format!("%{}%", lossy(&esc_like(search)));
    let like = lossy(&wprs_db::esc_sql(like.as_bytes()));
    Ok(format!(
        " AND ((t.name LIKE '{like}') OR (t.slug LIKE '{like}'))"
    ))
}

/// The list table and the edit-tags.php checks before admin-header.php.
/// Ok(Err(response)) is a die page or a redirect.
fn prepare(
    ctx: &mut Ctx,
    admin: &mut Admin,
    tax: &'static Tax,
    request: &Request,
) -> Result<std::result::Result<TermsTable, Response>> {
    let args = parse_args(request);
    require_term_hooks_unhooked(ctx, tax)?;
    let t = tax.name;
    for hook in [
        "edit_tags_per_page".to_string(),
        "tagsperpage".into(),
        "edit_categories_per_page".into(),
        format!("edit_{t}_per_page"),
        format!("manage_edit-{t}_columns"),
        format!("manage_edit-{t}_sortable_columns"),
        format!("manage_{t}_custom_column"),
        format!("views_edit-{t}"),
        format!("bulk_actions-edit-{t}"),
        "tag_row_actions".into(),
        format!("{t}_row_actions"),
        "list_table_primary_column".into(),
        "default_hidden_columns".into(),
        "hidden_columns".into(),
        "quick_edit_custom_box".into(),
        "load-categories.php".into(),
        "load-edit-link-categories.php".into(),
        "is_plugin_active".into(),
    ] {
        require_unhooked(ctx, &hook)?;
    }
    if !admin.can(ctx, tax.manage_terms)? {
        let message = "<h1>You need a higher level of permission.</h1><p>Sorry, you are not allowed to manage terms in this taxonomy.</p>";
        return Ok(Err(super::screens::die(ctx, admin, message, None, 403)?));
    }
    // The list table's get_pagenum() before the pagination arguments.
    let pagenum = args.paged.unwrap_or(0).max(1);
    admin.title = tax.label.into();
    let post_type = request_post_type(request).0;
    menu_files(admin, tax, &post_type);
    if let Some(response) = actions(ctx, admin, tax, request, pagenum)? {
        return Ok(Err(response));
    }
    // get_items_per_page( "edit_{$taxonomy}_per_page" ).
    let stored = page::user_option(ctx, ctx.current_user, &format!("edit_{t}_per_page"))?;
    let per_page = match stored {
        Value::Bool(false) | Value::Null => 20,
        Value::String(s) if s.is_empty() => 20,
        other => {
            let n = other.to_int();
            if n < 1 { 20 } else { n }
        }
    };
    let hidden = hidden_columns(ctx, tax)?;
    // prepare_items(): get_terms() and wp_count_terms().
    let prefix = ctx.table_prefix();
    let search = search_where(&args.search)?;
    let offset = (pagenum - 1) * per_page;
    let (number, query_offset) = if tax.hierarchical && args.orderby.is_none() {
        (0, 0)
    } else {
        (per_page, offset)
    };
    let mut sql = format!(
        "SELECT t.*, tt.* FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy IN ('{t}'){search}{}",
        order_clause(args.orderby.as_deref(), args.order.as_deref())
    );
    if number > 0 {
        sql.push_str(&format!(" LIMIT {query_offset},{number}"));
    }
    let items = ctx.query_rows(&sql).map_err(|e| e.to_string())?;
    let total_items = ctx
        .query_column(&format!(
            "SELECT COUNT(*) FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy IN ('{t}'){search}"
        ))
        .map_err(|e| e.to_string())?
        .first()
        .map_or(0, |n| int(n));
    // set_pagination_args(): a page past the end redirects.
    let total_pages = if per_page > 0 {
        (total_items + per_page - 1) / per_page
    } else {
        0
    };
    if total_pages > 0 && args.paged.is_some_and(|p| p > total_pages) {
        let uri = ctx.request_uri.clone();
        let location = wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[(b"paged".to_vec(), Value::Int(total_pages))],
            &uri,
        )
        .map_err(|e| e.to_string())?;
        let headers = page::response_headers(ctx, admin)?;
        return Ok(Err(login::redirect(ctx, headers, location, 302)?));
    }
    let pagenum = if total_pages > 0 {
        pagenum.min(total_pages)
    } else {
        pagenum
    };
    admin.enqueue_script("admin-tags")?;
    if admin.can(ctx, tax.edit_terms)? {
        admin.enqueue_script("inline-edit-tax")?;
    }
    help(admin, tax);
    Ok(Ok(TermsTable {
        tax,
        args,
        items,
        number: per_page,
        offset,
        per_page,
        total_items,
        total_pages,
        pagenum,
        excerpt_mode: false,
        hidden,
        post_type,
    }))
}

fn help(admin: &mut Admin, tax: &Tax) {
    if tax.name == "link_category" {
        admin.screen.add_help((
            "overview".into(),
            "Overview".into(),
            "<p>You can create groups of links by using Link Categories. Link Category names must be unique and Link Categories are separate from the categories you use for posts.</p><p>You can delete Link Categories in the Bulk Action pull-down, but that action does not delete the links within the category. Instead, it moves them to the default Link Category.</p>".into(),
        ));
        admin.screen.set_help_sidebar("<p><strong>For more information:</strong></p><p><a href=\"https://wprs.dev/\">Documentation on Link Categories</a></p><p><a href=\"https://wprs.dev/\">Support forums</a></p>".into());
        return;
    }
    if !matches!(tax.name, "category" | "post_tag") {
        return;
    }
    let category = tax.name == "category";
    let mut overview = if category {
        "<p>You can use categories to define sections of your site and group related posts. The default category is &#8220;Uncategorized&#8221; until you change it in your <a href=\"options-writing.php\">writing settings</a>.</p>".to_string()
    } else {
        "<p>You can assign keywords to your posts using <strong>tags</strong>. Unlike categories, tags have no hierarchy, meaning there is no relationship from one tag to another.</p>".to_string()
    };
    overview.push_str("<p>What&#8217;s the difference between categories and tags? Normally, tags are ad-hoc keywords that identify important information in your post (names, subjects, etc) that may or may not recur in other posts, while categories are pre-determined sections. If you think of your site like a book, the categories are like the Table of Contents and the tags are like the terms in the index.</p>");
    admin
        .screen
        .add_help(("overview".into(), "Overview".into(), overview));
    let mut adding = if category {
        "<p>When adding a new category on this screen, you&#8217;ll fill in the following fields:</p>".to_string()
    } else {
        "<p>When adding a new tag on this screen, you&#8217;ll fill in the following fields:</p>"
            .to_string()
    };
    adding.push_str("<ul><li><strong>Name</strong> &mdash; The name is how it appears on your site.</li><li><strong>Slug</strong> &mdash; The &#8220;slug&#8221; is the URL-friendly version of the name. It is usually all lowercase and contains only letters, numbers, and hyphens.</li>");
    if category {
        adding.push_str("<li><strong>Parent</strong> &mdash; Categories, unlike tags, can have a hierarchy. You might have a Jazz category, and under that have child categories for Bebop and Big Band. Totally optional. To create a subcategory, just choose another category from the Parent dropdown.</li>");
    }
    adding.push_str("<li><strong>Description</strong> &mdash; The description is not prominent by default; however, some themes may display it.</li></ul><p>You can change the display of this screen using the Screen Options tab to set how many items are displayed per screen and to display/hide columns in the table.</p>");
    admin.screen.add_help((
        "adding-terms".into(),
        if category {
            "Adding Categories"
        } else {
            "Adding Tags"
        }
        .into(),
        adding,
    ));
    let docs = if category {
        "<a href=\"https://wprs.dev/\">Documentation on Categories</a>"
    } else {
        "<a href=\"https://wprs.dev/\">Documentation on Tags</a>"
    };
    admin.screen.set_help_sidebar(format!(
        "<p><strong>For more information:</strong></p><p>{docs}</p><p><a href=\"https://wprs.dev/\">Support forums</a></p>"
    ));
}

/// The screen options: the hidable columns and the per_page option.
fn screen_options(table: &TermsTable) -> String {
    let t = table.tax.name;
    let mut columns = String::new();
    for (key, label) in [
        ("description", "Description"),
        ("slug", "Slug"),
        (table.tax.count_column.0, table.tax.count_column.1),
    ] {
        let checked = if table.hidden.iter().any(|h| h == key) {
            ""
        } else {
            " checked='checked'"
        };
        columns.push_str(&format!("<label><input class=\"hide-column-tog\" name=\"{key}-hide\" type=\"checkbox\" id=\"{key}-hide\" value=\"{key}\"{checked} />{label}</label>\n"));
    }
    format!(
        "\t\t<fieldset class=\"metabox-prefs\">\n\t\t<legend>Columns</legend>\n\t\t{columns}\t\t</fieldset>\n\t\t\t\t<fieldset class=\"screen-options\">\n\t\t<legend>Pagination</legend>\n\t\t\t\t\t\t\t<label for=\"edit_{t}_per_page\">Number of items per page:</label>\n\t\t\t\t<input type=\"number\" step=\"1\" min=\"1\" max=\"999\" class=\"screen-per-page small-text\" name=\"wp_screen_options[value]\"\n\t\t\t\t\tid=\"edit_{t}_per_page\"\n\t\t\t\t\tvalue=\"{}\" />\n\t\t\t\t\t\t\t<input type=\"hidden\" name=\"wp_screen_options[option]\" value=\"edit_{t}_per_page\" />\n\t\t</fieldset>\n\t\t<p class=\"submit\"><input type=\"submit\" name=\"screen-options-apply\" id=\"screen-options-apply\" class=\"button button-primary\" value=\"Apply\"  /></p>",
        table.per_page
    )
}

/// The screens this module serves.
pub const SCREENS: &[Screen] = &[
    Screen::get_post("edit-tags.php", |ctx, _, query| serve(ctx, query)),
    Screen::get("term.php", |ctx, _, query| term_screen(ctx, query)),
];

/// edit-tags.php: the list screen, with its redirects and die pages.
pub fn serve(ctx: &mut Ctx, query: &str) -> Result<Response> {
    let request = parse_request(ctx, query)?;
    let (post_type, typenow) = request_post_type(&request);
    let mut admin = match super::screens::bootstrap(ctx, "edit-tags.php", &typenow)? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    admin.screen.base = "edit-tags".into();
    admin.screen.post_type = post_type;
    if let Some(raw_tax) = request.request("taxonomy")
        && let Some((slug, rel)) = match raw_tax.as_slice() {
            b"product_cat" => Some(("wc-categories", "admin.php?page=wc-categories")),
            b"product_tag" => Some(("wc-tags", "admin.php?page=wc-tags")),
            _ => None,
        }
        && ctx.plugin_extensions.find_admin_page(slug).is_some()
    {
        let location = login::admin_url(ctx, rel, "admin")?;
        let headers = page::response_headers(ctx, &admin)?;
        return login::redirect(ctx, headers, location, 302);
    }
    let Some(taxonomy) = screen_taxonomy(&request) else {
        admin.screen.id = "edit-".into();
        return super::screens::die(ctx, &admin, "Invalid taxonomy.", None, 500);
    };
    admin.screen.id = format!("edit-{taxonomy}");
    admin.screen.taxonomy = taxonomy.into();
    // Only the four term-screen taxonomies in the core registry have show_ui.
    let Some(tax) = tax_by_name(taxonomy.as_bytes()) else {
        return super::screens::die(
            ctx,
            &admin,
            "Sorry, you are not allowed to edit terms in this taxonomy.",
            None,
            500,
        );
    };
    let mut table = match prepare(ctx, &mut admin, tax, &request)? {
        Ok(table) => table,
        Err(response) => return Ok(response),
    };
    admin.screen.options = Some(screen_options(&table));
    let menu_html = super::menu::output(ctx, &mut admin)?;
    let mut body = page::header(ctx, &mut admin, &menu_html)?;
    let settings = page::parse_user_settings(&admin.user_settings);
    table.excerpt_mode = settings
        .get("posts_list_mode")
        .is_some_and(|m| m == "excerpt");
    let content = render(ctx, &mut admin, &table)?;
    body.extend(content.into_bytes());
    body.extend(page::footer(ctx, &mut admin)?);
    let headers = page::response_headers(ctx, &admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}

fn render(ctx: &mut Ctx, admin: &mut Admin, table: &TermsTable) -> Result<String> {
    let tax = table.tax;
    let t = tax.name;
    let mut out = format!(
        "<div class=\"wrap nosubsub\">\n<h1 class=\"wp-heading-inline\">{}</h1>\n\n",
        esc_html(ctx, tax.label.as_bytes())?
    );
    if let Some(search) = table.args.s.as_ref().filter(|s| !s.is_empty()) {
        let search = esc_html(ctx, search)?;
        out.push_str(&format!(
            "<span class=\"subtitle\">Search results for: <strong>{search}</strong></span>"
        ));
    }
    out.push_str("\n<hr class=\"wp-header-end\">\n\n");
    let message = term_updated_message(ctx, t, table.args.message);
    if let Some(message) = message {
        let class = if table.args.error { "error" } else { "updated" };
        out.push_str(&format!(
            "<div id=\"message\" class=\"notice is-dismissible {class}\"><p>{message}</p></div>"
        ));
        // $_SERVER['REQUEST_URI'] = remove_query_arg( array( 'message', 'error' ) ).
        let uri = ctx.request_uri.clone();
        ctx.request_uri = wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[
                (b"message".to_vec(), Value::Bool(false)),
                (b"error".to_vec(), Value::Bool(false)),
            ],
            &uri,
        )
        .map_err(|e| e.to_string())?;
    }
    out.push_str("<div id=\"ajax-response\"></div>\n\n<form class=\"search-form wp-clearfix\" method=\"get\">\n");
    out.push_str(&format!(
        "<input type=\"hidden\" name=\"taxonomy\" value=\"{t}\" />\n<input type=\"hidden\" name=\"post_type\" value=\"{}\" />\n\n",
        table.post_type
    ));
    out.push_str(&search_box(ctx, table)?);
    out.push_str("\n</form>\n\n");
    let can_edit_terms = admin.can(ctx, tax.edit_terms)?;
    if can_edit_terms {
        out.push_str(&add_form(ctx, admin, tax)?);
    }
    out.push_str("\n<form id=\"posts-filter\" method=\"post\">\n");
    out.push_str(&format!(
        "<input type=\"hidden\" name=\"taxonomy\" value=\"{t}\" />\n<input type=\"hidden\" name=\"post_type\" value=\"{}\" />\n\n",
        table.post_type
    ));
    out.push_str(&display(ctx, table)?);
    out.push_str("\n</form>\n\n");
    let import_link = login::admin_url(ctx, "import.php", "admin")?;
    let import_link = esc_url(ctx, &import_link)?;
    let can_import = admin.can(ctx, "import")?;
    out.push_str(&render_edit_term_notes_and_after(
        ctx,
        tax,
        can_import,
        &import_link,
    )?);
    if can_edit_terms {
        out.push_str("</div>\n</div><!-- /col-right -->\n\n</div><!-- /col-container -->\n");
    }
    out.push_str("\n</div><!-- /wrap -->\n\n");
    if !ctx.theme_state().mobile {
        out.push_str(
            "<script>\ntry{document.forms.addtag['tag-name'].focus();}catch(e){}\n</script>\n\t",
        );
    }
    out.push_str(&inline_edit(ctx, admin, table)?);
    Ok(out)
}

/// Renders the `edit-term-notes` block (applying `the_category`) and fires
/// `after-{$taxonomy}-table`.
pub fn render_edit_term_notes_and_after(
    ctx: &mut Ctx,
    tax: &Tax,
    can_import: bool,
    import_link: &str,
) -> Result<String> {
    let t = tax.name;
    let mut out = String::new();
    if t == "category" {
        let default = option(ctx, "default_category")?.to_int();
        let name = get_term(ctx, tax, default)?.map_or(Vec::new(), |row| field(&row, "name"));
        let cat_name =
            wprs_hooks::apply_filters(ctx, "the_category", Value::String(name), &[s(""), s("")])
                .to_string_bytes();
        out.push_str(&format!(
            "<div class=\"form-wrap edit-term-notes\">\n<p>\n\tDeleting a category does not delete the posts in that category. Instead, posts that were only assigned to the deleted category are set to the default category <strong>{}</strong>. The default category cannot be deleted.</p>\n",
            lossy(&cat_name)
        ));
        if can_import {
            out.push_str(&format!("\t<p>\n\t\tCategories can be selectively converted to tags using the <a href=\"{import_link}\">category to tag converter</a>.\t</p>\n\t"));
        }
        out.push_str("</div>\n");
    } else if t == "post_tag" && can_import {
        out.push_str(&format!("<div class=\"form-wrap edit-term-notes\">\n<p>\n\tTags can be selectively converted to categories using the <a href=\"{import_link}\">tag to category converter</a>.\t</p>\n</div>\n\t"));
    }
    fire_action_html(ctx, &format!("after-{t}-table"), &[s(t)], &mut out);
    Ok(out)
}

/// Applies `handle_bulk_actions-{$screen}` and, if a redirect URL is returned,
/// applies `redirect_term_location`.
pub fn apply_bulk_and_redirect_hooks(
    ctx: &mut Ctx,
    screen_id: &str,
    tax: &Tax,
    action: &str,
    tag_ids: &[i64],
) -> Option<String> {
    let mut tags_arr = PhpArray::new();
    for (i, id) in tag_ids.iter().enumerate() {
        tags_arr.insert(Key::Int(i as i64), Value::Int(*id));
    }
    let filtered = wprs_hooks::apply_filters(
        ctx,
        &format!("handle_bulk_actions-{screen_id}"),
        Value::Bool(false),
        &[s(action), Value::Array(tags_arr)],
    );
    if !filtered.to_bool() {
        return None;
    }
    let loc = wprs_hooks::apply_filters(
        ctx,
        "redirect_term_location",
        Value::String(filtered.to_string_bytes()),
        &[tax_object(tax)],
    )
    .to_string_bytes();
    Some(lossy(&loc))
}

/// WP_List_Table::search_box( $tax->labels->search_items, 'tag' ).
fn search_box(ctx: &mut Ctx, table: &TermsTable) -> Result<String> {
    if table.args.s_empty && table.items.is_empty() {
        return Ok(String::new());
    }
    let mut out = String::new();
    if let Some(orderby) = &table.args.orderby {
        out.push_str(&format!(
            "<input type=\"hidden\" name=\"orderby\" value=\"{}\" />",
            esc_attr(ctx, orderby)?
        ));
    }
    if let Some(order) = &table.args.order {
        out.push_str(&format!(
            "<input type=\"hidden\" name=\"order\" value=\"{}\" />",
            esc_attr(ctx, order)?
        ));
    }
    let text = table.tax.search_items;
    let value = match &table.args.s {
        Some(s) => esc_attr(ctx, s)?,
        None => String::new(),
    };
    out.push_str(&format!("<p class=\"search-box\">\n\t<label class=\"screen-reader-text\" for=\"tag-search-input\">{text}:</label>\n\t<input type=\"search\" id=\"tag-search-input\" name=\"s\" value=\"{value}\" />\n\t\t<input type=\"submit\" id=\"search-submit\" class=\"button button-compact\" value=\"{text}\"  /></p>\n\t\t"));
    Ok(out)
}

/// The Add form (col-left) up to the opening of col-right.
pub fn add_form(ctx: &mut Ctx, admin: &mut Admin, tax: &Tax) -> Result<String> {
    let t = tax.name;
    let mut out = String::from(
        "<div id=\"col-container\" class=\"wp-clearfix\">\n\n<div id=\"col-left\">\n<div class=\"col-wrap\">\n\n\t",
    );
    if t == "category" {
        fire_action_deprecated_html(
            ctx,
            "add_category_form_pre",
            &[parent_zero_obj()],
            "3.0.0",
            "{$taxonomy}_pre_add_form",
            &mut out,
        );
    } else if t == "link_category" {
        fire_action_deprecated_html(
            ctx,
            "add_link_category_form_pre",
            &[parent_zero_obj()],
            "3.0.0",
            "{$taxonomy}_pre_add_form",
            &mut out,
        );
    } else {
        fire_action_deprecated_html(
            ctx,
            "add_tag_form_pre",
            &[s(t)],
            "3.0.0",
            "{$taxonomy}_pre_add_form",
            &mut out,
        );
    }
    fire_action_html(ctx, &format!("{t}_pre_add_form"), &[s(t)], &mut out);
    out.push_str("\n<div class=\"form-wrap\">\n");
    out.push_str(&format!(
        "<h2>{}</h2>\n<form id=\"addtag\" method=\"post\" action=\"edit-tags.php\" class=\"validate\"\n\t",
        tax.add_new_item,
    ));
    fire_action_html(ctx, &format!("{t}_term_new_form_tag"), &[], &mut out);
    out.push_str(&format!(
        ">\n<input type=\"hidden\" name=\"action\" value=\"add-tag\" />\n<input type=\"hidden\" name=\"screen\" value=\"{}\" />\n<input type=\"hidden\" name=\"taxonomy\" value=\"{t}\" />\n<input type=\"hidden\" name=\"post_type\" value=\"{}\" />\n\t",
        esc_attr(ctx, admin.screen.id.as_bytes())?,
        admin.screen.post_type
    ));
    out.push_str(&nonce_field(ctx, "add-tag", "_wpnonce_add-tag")?);
    out.push_str(&format!("\n<div class=\"form-field form-required term-name-wrap\">\n\t<label for=\"tag-name\">Name</label>\n\t<input name=\"tag-name\" id=\"tag-name\" type=\"text\" value=\"\" size=\"40\" aria-required=\"true\" aria-describedby=\"name-description\" />\n\t<p id=\"name-description\">{NAME_FIELD_DESCRIPTION}</p>\n</div>\n<div class=\"form-field term-slug-wrap\">\n\t<label for=\"tag-slug\">Slug</label>\n\t<input name=\"slug\" id=\"tag-slug\" type=\"text\" value=\"\" size=\"40\" aria-describedby=\"slug-description\" />\n\t<p id=\"slug-description\">{SLUG_FIELD_DESCRIPTION}</p>\n</div>\n\t"));
    if tax.hierarchical {
        out.push_str("<div class=\"form-field term-parent-wrap\">\n\t<label for=\"parent\">Parent Category</label>\n\t\t");
        let mut dd_args = PhpArray::new();
        dd_args.insert(key("hide_empty"), Value::Int(0));
        dd_args.insert(key("hide_if_empty"), Value::Bool(false));
        dd_args.insert(key("taxonomy"), s(t));
        dd_args.insert(key("name"), s("parent"));
        dd_args.insert(key("orderby"), s("name"));
        dd_args.insert(key("hierarchical"), Value::Bool(true));
        dd_args.insert(key("show_option_none"), s("None"));
        let filtered = wprs_hooks::apply_filters(
            ctx,
            "taxonomy_parent_dropdown_args",
            Value::Array(dd_args),
            &[s(t), s("new")],
        );
        let (dd_name, dd_none) = match &filtered {
            Value::Array(a) => (
                a.get(&key("name"))
                    .map(|v| lossy(&v.to_string_bytes()))
                    .unwrap_or_else(|| "parent".to_owned()),
                a.get(&key("show_option_none"))
                    .map(|v| lossy(&v.to_string_bytes()))
                    .unwrap_or_else(|| "None".to_owned()),
            ),
            _ => ("parent".to_owned(), "None".to_owned()),
        };
        out.push_str(&dropdown_categories_with_none(
            ctx,
            tax,
            &dd_name,
            &dd_name,
            Some("parent-description"),
            None,
            &dd_none,
        )?);
        out.push_str("\t\t\t\t<p id=\"parent-description\">Categories, unlike tags, can have a hierarchy. You might have a Jazz category, and under that have children categories for Bebop and Big Band. Totally optional.</p>\n\t</div>\n\t");
    }
    out.push_str(&format!("<div class=\"form-field term-description-wrap\">\n\t<label for=\"tag-description\">Description</label>\n\t<textarea name=\"description\" id=\"tag-description\" rows=\"5\" cols=\"40\" aria-describedby=\"description-description\"></textarea>\n\t<p id=\"description-description\">{DESC_FIELD_DESCRIPTION}</p>\n</div>\n\n\t"));
    if !tax.hierarchical {
        fire_action_html(ctx, "add_tag_form_fields", &[s(t)], &mut out);
    }
    fire_action_html(ctx, &format!("{t}_add_form_fields"), &[s(t)], &mut out);
    out.push_str(&format!(
        "\t<p class=\"submit\">\n\t\t<input type=\"submit\" name=\"submit\" id=\"submit\" class=\"button button-primary\" value=\"{}\"  />\t\t<span class=\"spinner\"></span>\n\t</p>\n\t",
        tax.add_new_item
    ));
    if t == "category" {
        fire_action_deprecated_html(
            ctx,
            "edit_category_form",
            &[parent_zero_obj()],
            "3.0.0",
            "{$taxonomy}_add_form",
            &mut out,
        );
    } else if t == "link_category" {
        fire_action_deprecated_html(
            ctx,
            "edit_link_category_form",
            &[parent_zero_obj()],
            "3.0.0",
            "{$taxonomy}_add_form",
            &mut out,
        );
    } else {
        fire_action_deprecated_html(
            ctx,
            "add_tag_form",
            &[s(t)],
            "3.0.0",
            "{$taxonomy}_add_form",
            &mut out,
        );
    }
    fire_action_html(ctx, &format!("{t}_add_form"), &[s(t)], &mut out);
    out.push_str("</form></div>\n</div>\n</div><!-- /col-left -->\n\n<div id=\"col-right\">\n<div class=\"col-wrap\">\n");
    Ok(out)
}

/// wp_dropdown_categories() with hide_empty 0, orderby name, hierarchical
/// and show_option_none 'None', for the term forms' parent field.
/// `exclude_tree` drops a term and its descendants (the edit form).
fn dropdown_categories_with_none(
    ctx: &mut Ctx,
    tax: &Tax,
    name: &str,
    id: &str,
    describedby: Option<&str>,
    selected_and_exclude: Option<(i64, i64)>,
    show_option_none: &str,
) -> Result<String> {
    let prefix = ctx.table_prefix();
    let mut terms = ctx
        .query_rows(&format!(
            "SELECT t.*, tt.* FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy IN ('{}') ORDER BY t.name ASC",
            tax.name
        ))
        .map_err(|e| e.to_string())?;
    let (selected, exclude) = selected_and_exclude.unwrap_or((0, 0));
    if exclude > 0 {
        // exclude_tree: the term and get_term_children().
        let hierarchy = term_hierarchy(ctx, tax)?;
        let mut excluded = vec![exclude];
        let mut i = 0;
        while i < excluded.len() {
            if let Some((_, kids)) = hierarchy.iter().find(|(p, _)| *p == excluded[i]) {
                for kid in kids {
                    if !excluded.contains(kid) {
                        excluded.push(*kid);
                    }
                }
            }
            i += 1;
        }
        terms.retain(|row| !excluded.contains(&int(&field(row, "term_id"))));
    }
    let aria = match describedby {
        Some(d) => format!(" aria-describedby=\"{d}\""),
        None => String::new(),
    };
    let mut out = format!("<select  name='{name}' id='{id}' class='postform'{aria}>\n");
    let none_selected = if selected == -1 || (terms.is_empty() && selected == 0) {
        " selected='selected'"
    } else {
        ""
    };
    out.push_str(&format!(
        "\t<option value='-1'{none_selected}>{show_option_none}</option>\n"
    ));
    // Walker_CategoryDropdown through Walker::walk( $terms, 0 ).
    let mut lines: Vec<(Row, i64)> = Vec::new();
    walk(&terms, &mut lines);
    for (row, depth) in lines {
        let term_id = int(&field(&row, "term_id"));
        let pad = "&nbsp;".repeat(usize::try_from(depth * 3).unwrap_or(0));
        let label = wprs_formatting::texturize::wptexturize(ctx, &field(&row, "name"))
            .map_err(|e| format!("list_cats: {e:?}"))?;
        let sel = if selected > 0 && term_id == selected {
            " selected=\"selected\""
        } else {
            ""
        };
        out.push_str(&format!(
            "\t<option class=\"level-{depth}\" value=\"{term_id}\"{sel}>{pad}{}</option>\n",
            lossy(&label)
        ));
    }
    out.push_str("</select>\n");
    Ok(out)
}

/// Walker::walk() with max_depth 0: top-level elements and their children
/// depth first, then orphans at depth 0 without their children.
pub fn walk(elements: &[Row], out: &mut Vec<(Row, i64)>) {
    if elements.is_empty() {
        return;
    }
    let parent_of = |row: &Row| int(&field(row, "parent"));
    let mut root = 0;
    if !elements.iter().any(|e| parent_of(e) == 0) {
        root = parent_of(&elements[0]);
    }
    let mut children: Vec<(i64, Vec<&Row>)> = Vec::new();
    let mut top: Vec<&Row> = Vec::new();
    for e in elements {
        if parent_of(e) == root {
            top.push(e);
        } else {
            let parent = parent_of(e);
            match children.iter_mut().find(|(p, _)| *p == parent) {
                Some((_, list)) => list.push(e),
                None => children.push((parent, vec![e])),
            }
        }
    }
    fn display<'a>(
        element: &'a Row,
        children: &mut Vec<(i64, Vec<&'a Row>)>,
        depth: i64,
        out: &mut Vec<(Row, i64)>,
    ) {
        let id = int(&field(element, "term_id"));
        out.push((element.clone(), depth));
        if let Some(at) = children.iter().position(|(p, _)| *p == id) {
            let kids = children[at].1.clone();
            for child in kids {
                display(child, children, depth + 1, out);
            }
            children.retain(|(p, _)| *p != id);
        }
    }
    for e in top {
        display(e, &mut children, 0, out);
    }
    for (_, orphans) in std::mem::take(&mut children) {
        for orphan in orphans {
            out.push((orphan.clone(), 0));
        }
    }
}

/// WP_List_Table::display().
fn display(ctx: &mut Ctx, table: &TermsTable) -> Result<String> {
    let mut out = tablenav(ctx, table, "top")?;
    out.push_str(&format!(
        "<h2 class='screen-reader-text'>{}</h2><table class=\"wp-list-table widefat fixed striped {} tags\">\n\t\t",
        table.tax.items_list,
        if table.excerpt_mode {
            "table-view-excerpt"
        } else {
            "table-view-list"
        }
    ));
    out.push_str(&table_description(table));
    out.push_str("\t<thead>\n\t<tr>\n\t\t");
    out.push_str(&column_headers(ctx, table, 1)?);
    out.push_str("\t</tr>\n\t</thead>\n\n\t<tbody id=\"the-list\"\n\t\t data-wp-lists='list:tag'\t\t>\n\t\t\t");
    out.push_str(&rows_or_placeholder(ctx, table)?);
    out.push_str("\t\t</tbody>\n\n\t<tfoot>\n\t<tr>\n\t\t");
    out.push_str(&column_headers(ctx, table, 2)?);
    out.push_str("\t</tr>\n\t</tfoot>\n\n</table>\n\t\t\t");
    if !table.items.is_empty() {
        out.push_str(&tablenav(ctx, table, "bottom")?);
    }
    Ok(out)
}

fn tablenav(ctx: &mut Ctx, table: &TermsTable, which: &str) -> Result<String> {
    let mut out = String::new();
    if which == "top" {
        out.push_str(&nonce_field(ctx, "bulk-tags", "_wpnonce")?);
    }
    out.push_str(&format!("\t<div class=\"tablenav {which}\">\n\n"));
    let visibility = if table.items.is_empty() {
        " hidden"
    } else {
        ""
    };
    out.push_str(&format!(
        "\t\t\t\t<div class=\"alignleft actions bulkactions{visibility}\">\n\t\t\t"
    ));
    if can(ctx, table.tax.delete_terms, &[])? {
        let (suffix, name, id) = if which == "top" {
            ("top", "action", "doaction")
        } else {
            ("bottom", "action2", "doaction2")
        };
        out.push_str(&format!("<label for=\"bulk-action-selector-{suffix}\" class=\"screen-reader-text\">Select bulk action</label><select name=\"{name}\" id=\"bulk-action-selector-{suffix}\">\n<option value=\"-1\">Bulk actions</option>\n\t<option value=\"delete\">Delete</option>\n</select>\n<input type=\"submit\" name=\"bulk_action\" id=\"{id}\" class=\"button action button-compact\" value=\"Apply\"  />\n"));
    }
    out.push_str("\t\t</div>\n\t\t");
    out.push_str(&pagination(ctx, table, which)?);
    out.push_str("\n\t\t<br class=\"clear\" />\n\t</div>\n\t\t");
    Ok(out)
}

/// WP_List_Table::pagination().
fn pagination(ctx: &mut Ctx, table: &TermsTable, which: &str) -> Result<String> {
    let total = table.total_items;
    if total == 0 {
        return Ok("<div class=\"tablenav-pages no-pages\"><span class=\"displaying-num\">0 items</span></div>".into());
    }
    let pages = table.total_pages;
    let mut out = String::new();
    if which == "top" && pages > 1 {
        out.push_str(&format!(
            "<h2 class='screen-reader-text'>{}</h2>",
            table.tax.items_list_navigation
        ));
    }
    let items = if total == 1 {
        "1 item".to_string()
    } else {
        format!("{} items", number(total))
    };
    let current = table.pagenum;
    require_unhooked(ctx, "removable_query_args")?;
    let host = lossy(&ctx.request_host.clone());
    let uri = lossy(&ctx.request_uri.clone());
    let current_url = format!("http://{host}{uri}");
    let removable: Vec<(Vec<u8>, Value)> = page::REMOVABLE_QUERY_ARGS
        .iter()
        .map(|a| (a.as_bytes().to_vec(), Value::Bool(false)))
        .collect();
    let current_url = if uri.contains('?') {
        wprs_formatting::query_arg::add_query_arg(ctx, &removable, current_url.as_bytes())
            .map_err(|e| e.to_string())?
    } else {
        current_url.into_bytes()
    };
    let link = |ctx: &mut Ctx, page: Option<i64>| -> Result<String> {
        let value = page.map_or(Value::Bool(false), Value::Int);
        let url = wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[(b"paged".to_vec(), value)],
            &current_url,
        )
        .map_err(|e| e.to_string())?;
        esc_url(ctx, &url)
    };
    let mut links = Vec::new();
    if current == 1 {
        links.push("<span class=\"tablenav-pages-navspan button disabled\" aria-hidden=\"true\">&laquo;</span>".to_string());
        links.push("<span class=\"tablenav-pages-navspan button disabled\" aria-hidden=\"true\">&lsaquo;</span>".to_string());
    } else {
        links.push(format!("<a class='first-page button' href='{}'><span class='screen-reader-text'>First page</span><span aria-hidden='true'>&laquo;</span></a>", link(ctx, None)?));
        links.push(format!("<a class='prev-page button' href='{}'><span class='screen-reader-text'>Previous page</span><span aria-hidden='true'>&lsaquo;</span></a>", link(ctx, Some((current - 1).max(1)))?));
    }
    let total_pages = format!("<span class='total-pages'>{}</span>", number(pages));
    if which == "bottom" {
        links.push(format!("<span class=\"screen-reader-text\">Current Page</span><span id=\"table-paging\" class=\"paging-input\"><span class=\"tablenav-paging-text\">{current} of {total_pages}</span></span>"));
    } else {
        links.push(format!("<span class=\"paging-input\"><label for=\"current-page-selector\" class=\"screen-reader-text\">Current Page</label><input class='current-page' id='current-page-selector' type='text'\n\t\t\t\t\tname='paged' value='{current}' size='{}' aria-describedby='table-paging' /><span class='tablenav-paging-text'> of {total_pages}</span></span>", pages.to_string().len()));
    }
    if current == pages {
        links.push("<span class=\"tablenav-pages-navspan button disabled\" aria-hidden=\"true\">&rsaquo;</span>".to_string());
        links.push("<span class=\"tablenav-pages-navspan button disabled\" aria-hidden=\"true\">&raquo;</span>".to_string());
    } else {
        links.push(format!("<a class='next-page button' href='{}'><span class='screen-reader-text'>Next page</span><span aria-hidden='true'>&rsaquo;</span></a>", link(ctx, Some((current + 1).min(pages)))?));
        links.push(format!("<a class='last-page button' href='{}'><span class='screen-reader-text'>Last page</span><span aria-hidden='true'>&raquo;</span></a>", link(ctx, Some(pages))?));
    }
    let class = if pages < 2 { " one-page" } else { "" };
    out.push_str(&format!(
        "<div class='tablenav-pages{class}'><span class=\"displaying-num\">{items}</span>\n<span class='pagination-links'>{}</span></div>",
        links.join("\n")
    ));
    Ok(out)
}

/// A column: key, label, sortable (orderby, abbr, orderby text, initial order).
type Column = (
    &'static str,
    &'static str,
    Option<(&'static str, &'static str, &'static str, &'static str)>,
);

fn columns(table: &TermsTable) -> Vec<Column> {
    let name_text = if table.args.get_orderby.is_none() && table.tax.hierarchical {
        "Table ordered hierarchically."
    } else {
        "Table ordered by Name."
    };
    vec![
        ("cb", "", None),
        ("name", "Name", Some(("name", "Name", name_text, "asc"))),
        (
            "description",
            "Description",
            Some((
                "description",
                "Description",
                "Table ordered by Description.",
                "",
            )),
        ),
        (
            "slug",
            "Slug",
            Some(("slug", "Slug", "Table ordered by Slug.", "")),
        ),
        (
            table.tax.count_column.0,
            table.tax.count_column.1,
            Some((
                "count",
                table.tax.count_column.1,
                table.tax.count_column.2,
                "",
            )),
        ),
    ]
}

/// The `$current_orderby` and `$current_order` of the column headers.
fn current_sort(table: &TermsTable) -> (String, String) {
    let orderby = table
        .args
        .get_orderby
        .as_ref()
        .map_or(String::new(), |o| lossy(o));
    let order = if table.args.get_order.as_deref() == Some(b"desc") {
        "desc"
    } else {
        "asc"
    };
    (orderby, order.to_string())
}

/// print_table_description().
fn table_description(table: &TermsTable) -> String {
    let (mut current_orderby, mut current_order) = current_sort(table);
    for (_, _, sort) in columns(table) {
        let Some((orderby, _, text, initial)) = sort else {
            continue;
        };
        if current_orderby.is_empty() && !initial.is_empty() {
            current_orderby = orderby.into();
            current_order = initial.into();
        }
        if current_orderby == orderby {
            let order = if current_order == "asc" {
                "Ascending."
            } else {
                "Descending."
            };
            return format!("<caption class=\"screen-reader-text\">{text} {order}</caption>");
        }
    }
    String::new()
}

/// print_column_headers( $with_id ).
fn column_headers(ctx: &mut Ctx, table: &TermsTable, cb_id: u32) -> Result<String> {
    let with_id = cb_id == 1;
    let host = lossy(&ctx.request_host.clone());
    let uri = lossy(&ctx.request_uri.clone());
    let current_url = format!("http://{host}{uri}");
    let current_url = wprs_formatting::query_arg::add_query_arg(
        ctx,
        &[(b"paged".to_vec(), Value::Bool(false))],
        current_url.as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    let (mut current_orderby, mut current_order) = current_sort(table);
    let mut out = String::new();
    for (key, label, sort) in columns(table) {
        let mut class = vec!["manage-column".to_string(), format!("column-{key}")];
        let (mut aria, mut abbr_attr, mut order_text) =
            (String::new(), String::new(), String::new());
        let mut display = label.to_string();
        if table.hidden.iter().any(|h| h == key) {
            class.push("hidden".into());
        }
        if key == "cb" {
            class.push("check-column".into());
            display = format!(
                "<input id=\"cb-select-all-{cb_id}\" type=\"checkbox\" />\n\t\t\t<label for=\"cb-select-all-{cb_id}\"><span class=\"screen-reader-text\">Select All</span></label>"
            );
        } else if key == "posts" || key == "links" {
            class.push("num".into());
        }
        if key == "name" {
            class.push("column-primary".into());
        }
        if let Some((orderby, abbr, _, initial)) = sort {
            if current_orderby.is_empty() && !initial.is_empty() {
                current_orderby = orderby.into();
                current_order = initial.into();
            }
            let order;
            if current_orderby == orderby {
                if current_order == "asc" {
                    order = "desc";
                    aria = " aria-sort=\"ascending\"".into();
                } else {
                    order = "asc";
                    aria = " aria-sort=\"descending\"".into();
                }
                class.push("sorted".into());
                class.push(current_order.clone());
            } else {
                order = "asc";
                class.push("sortable".into());
                class.push("desc".into());
                order_text = " <span class=\"screen-reader-text\">Sort ascending.</span>".into();
            }
            abbr_attr = format!(" abbr=\"{abbr}\"");
            let url = wprs_formatting::query_arg::add_query_arg(
                ctx,
                &[
                    (b"orderby".to_vec(), s(orderby)),
                    (b"order".to_vec(), s(order)),
                ],
                &current_url,
            )
            .map_err(|e| e.to_string())?;
            let url = esc_url(ctx, &url)?;
            display = format!(
                "<a href=\"{url}\"><span>{display}</span><span class=\"sorting-indicators\"><span class=\"sorting-indicator asc\" aria-hidden=\"true\"></span><span class=\"sorting-indicator desc\" aria-hidden=\"true\"></span></span>{order_text}</a>"
            );
        }
        let tag = if key == "cb" { "td" } else { "th" };
        let scope = if tag == "th" { "scope=\"col\"" } else { "" };
        let id = if with_id {
            format!("id='{key}'")
        } else {
            String::new()
        };
        out.push_str(&format!(
            "<{tag} {scope} {id} class='{}' {aria} {abbr_attr}>{display}</{tag}>",
            class.join(" ")
        ));
    }
    Ok(out)
}

/// display_rows_or_placeholder().
fn rows_or_placeholder(ctx: &mut Ctx, table: &TermsTable) -> Result<String> {
    if table.items.is_empty() {
        return Ok(format!(
            "<tr class=\"no-items\"><td class=\"colspanchange\" colspan=\"{}\">{}</td></tr>",
            column_count(table.tax, &table.hidden),
            table.tax.not_found
        ));
    }
    let mut out = String::new();
    if table.tax.hierarchical && table.args.orderby.is_none() {
        let children = if table.args.search.is_empty() {
            term_hierarchy(ctx, table.tax)?
        } else {
            Vec::new()
        };
        let mut count = 0;
        let terms: Vec<Option<Row>> = table.items.iter().cloned().map(Some).collect();
        rows(
            ctx,
            table,
            terms,
            &children,
            table.offset,
            table.number,
            &mut count,
            0,
            0,
            &mut out,
        )?;
    } else {
        for term in &table.items {
            out.push_str(&single_row(ctx, table, term, 0)?);
        }
    }
    Ok(out)
}

/// WP_Terms_List_Table::_rows().
#[allow(clippy::too_many_arguments)]
fn rows(
    ctx: &mut Ctx,
    table: &TermsTable,
    mut terms: Vec<Option<Row>>,
    children: &[(i64, Vec<i64>)],
    start: i64,
    per_page: i64,
    count: &mut i64,
    parent_term: i64,
    level: i64,
    out: &mut String,
) -> Result<()> {
    let end = start + per_page;
    let searching = !table.args.s_empty;
    for key in 0..terms.len() {
        let Some(term) = terms[key].clone() else {
            continue;
        };
        if *count >= end {
            break;
        }
        let parent = int(&field(&term, "parent"));
        if parent != parent_term && !searching {
            continue;
        }
        // If the page starts in a subtree, print the parents.
        if *count == start && parent > 0 && !searching {
            let mut my_parents = Vec::new();
            let mut parent_ids: Vec<i64> = Vec::new();
            let mut p = parent;
            while p != 0 {
                let Some(my_parent) = get_term(ctx, table.tax, p)? else {
                    break;
                };
                p = int(&field(&my_parent, "parent"));
                my_parents.push(my_parent);
                if parent_ids.contains(&p) {
                    break;
                }
                parent_ids.push(p);
            }
            let mut num_parents = my_parents.len() as i64;
            while let Some(my_parent) = my_parents.pop() {
                out.push('\t');
                out.push_str(&single_row(ctx, table, &my_parent, level - num_parents)?);
                num_parents -= 1;
            }
        }
        if *count >= start {
            out.push('\t');
            out.push_str(&single_row(ctx, table, &term, level)?);
        }
        *count += 1;
        terms[key] = None;
        let term_id = int(&field(&term, "term_id"));
        if children.iter().any(|(p, _)| *p == term_id) && !searching {
            rows(
                ctx,
                table,
                terms.clone(),
                children,
                start,
                per_page,
                count,
                term_id,
                level + 1,
                out,
            )?;
        }
    }
    Ok(())
}

fn single_row(ctx: &mut Ctx, table: &TermsTable, term: &Row, level: i64) -> Result<String> {
    let uri = ctx.request_uri.clone();
    term_row(
        ctx,
        table.tax,
        table.excerpt_mode,
        &table.hidden,
        &table.post_type,
        &uri,
        term,
        level,
    )
}

/// WP_Terms_List_Table::single_row() after sanitize_term( 'display' ).
/// `uri` is $_SERVER['REQUEST_URI'], or wp_get_referer() in Ajax requests.
#[allow(clippy::too_many_arguments)]
fn term_row(
    ctx: &mut Ctx,
    tax: &Tax,
    excerpt_mode: bool,
    hidden: &[String],
    post_type: &str,
    uri: &[u8],
    term: &Row,
    level: i64,
) -> Result<String> {
    let class = |key: &str, primary: bool| {
        let mut class = format!("{key} column-{key}");
        if primary {
            class.push_str(" has-row-actions column-primary");
        }
        if hidden.iter().any(|h| h == key) {
            class.push_str(" hidden");
        }
        class
    };
    let t = tax.name;
    let term_id = int(&field(term, "term_id"));
    let name = display_name(ctx, &field(term, "name"))?;
    let slug = field(term, "slug");
    let class_level = if int(&field(term, "parent")) > 0 {
        ancestors(ctx, tax, term)?.len()
    } else {
        0
    };
    let mut out = format!("<tr id=\"tag-{term_id}\" class=\"level-{class_level}\">");
    // column_cb.
    out.push_str("<td class=\"check-column\">");
    if can(ctx, "delete_term", &[Value::Int(term_id)])? {
        out.push_str(&format!("<input type=\"checkbox\" name=\"delete_tags[]\" value=\"{term_id}\" id=\"cb-select-{term_id}\" /><label for=\"cb-select-{term_id}\"><span class=\"screen-reader-text\">Select {}</span></label>", lossy(&name)));
    } else {
        out.push_str("&nbsp;");
    }
    out.push_str("</td>");
    // column_name.
    let aria = esc_attr(ctx, &name)?;
    out.push_str(&format!("<th class='name column-name has-row-actions column-primary' data-colname=\"Name\" scope=\"row\" aria-label=\"{aria}\">"));
    let pad = "&#8212; ".repeat(usize::try_from(level.max(0)).unwrap_or(0));
    let padded = [pad.as_bytes(), b" ", &name].concat();
    let padded = lossy(&display_name(ctx, &padded)?);
    let referer = wprs_formatting::query_arg::urlencode(uri);
    let edit_link = edit_term_link(ctx, tax, term_id, post_type)?;
    let edit_link = wprs_formatting::query_arg::add_query_arg(
        ctx,
        &[(b"wp_http_referer".to_vec(), Value::String(referer))],
        &edit_link,
    )
    .map_err(|e| e.to_string())?;
    let edit_url = esc_url(ctx, &edit_link)?;
    out.push_str(&format!(
        "<strong><a class=\"row-title\" href=\"{edit_url}\">{padded}</a></strong><br />"
    ));
    // Quick Edit data: get_term( 'edit' ).
    let qe_name = esc_attr(ctx, &field(term, "name"))?;
    let qe_slug = esc_attr(ctx, &slug)?;
    let qe_slug = editable_slug(qe_slug.as_bytes())?;
    out.push_str(&format!(
        "<div class=\"hidden\" id=\"inline_{term_id}\"><div class=\"name\">{qe_name}</div><div class=\"slug\">{qe_slug}</div><div class=\"parent\">{}</div></div>",
        int(&field(term, "parent")).max(0)
    ));
    // handle_row_actions.
    let mut actions: Vec<(&str, String)> = Vec::new();
    let quoted = lossy(&name);
    if can(ctx, "edit_term", &[Value::Int(term_id)])? {
        let label = esc_attr(ctx, format!("Edit &#8220;{quoted}&#8221;").as_bytes())?;
        actions.push((
            "edit",
            format!("<a href=\"{edit_url}\" aria-label=\"{label}\">Edit</a>"),
        ));
        let label = esc_attr(
            ctx,
            format!("Quick edit &#8220;{quoted}&#8221; inline").as_bytes(),
        )?;
        actions.push(("inline hide-if-no-js", format!("<button type=\"button\" class=\"button-link editinline\" aria-label=\"{label}\" aria-expanded=\"false\">Quick&nbsp;Edit</button>")));
    }
    if can(ctx, "delete_term", &[Value::Int(term_id)])? {
        let nonce = nonce(ctx, &format!("delete-tag_{term_id}"))?;
        let url = format!(
            "edit-tags.php?action=delete&amp;taxonomy={t}&amp;tag_ID={term_id}&amp;_wpnonce={nonce}"
        );
        let label = esc_attr(ctx, format!("Delete &#8220;{quoted}&#8221;").as_bytes())?;
        actions.push(("delete", format!("<a href=\"{url}\" class=\"delete-tag aria-button-if-js\" aria-label=\"{label}\">Delete</a>")));
    }
    // is_term_publicly_viewable().
    if tax.view_item.is_some() {
        let link = wprs_feeds::permalinks::get_term_link(ctx, term).map_err(|e| e.to_string())?;
        let label = esc_attr(
            ctx,
            format!("View &#8220;{quoted}&#8221; archive").as_bytes(),
        )?;
        actions.push((
            "view",
            format!(
                "<a href=\"{}\" aria-label=\"{label}\">View</a>",
                lossy(&link)
            ),
        ));
    }
    let visible = if excerpt_mode {
        "row-actions visible"
    } else {
        "row-actions"
    };
    out.push_str(&format!("<div class=\"{visible}\">"));
    let n = actions.len();
    for (i, (action, link)) in actions.iter().enumerate() {
        let separator = if i + 1 < n { " | " } else { "" };
        out.push_str(&format!("<span class='{action}'>{link}{separator}</span>"));
    }
    out.push_str("</div><button type=\"button\" class=\"toggle-row\"><span class=\"screen-reader-text\">Show more details</span></button></th>");
    // column_description.
    let description = display_description(ctx, &field(term, "description"))?;
    out.push_str(&format!(
        "<td class='{}' data-colname=\"Description\">",
        class("description", false)
    ));
    if Value::String(description.clone()).to_bool() {
        out.push_str(&lossy(&description));
    } else {
        out.push_str("<span aria-hidden=\"true\">&#8212;</span><span class=\"screen-reader-text\">No description</span>");
    }
    out.push_str("</td>");
    // column_slug: editable_slug of the display slug.
    out.push_str(&format!(
        "<td class='{}' data-colname=\"Slug\">{}</td>",
        class("slug", false),
        editable_slug(&slug)?
    ));
    let count = number(int(&field(term, "count")).max(0));
    if tax.count_column.0 == "links" {
        // column_links: a link only for a non-empty count.
        let cell = if count == "0" {
            count
        } else {
            format!("<a href='link-manager.php?cat_id={term_id}'>{count}</a>")
        };
        out.push_str(&format!(
            "<td class='{}' data-colname=\"Links\">{cell}</td>",
            class("links", false)
        ));
    } else {
        // column_posts.
        let href = wprs_formatting::query_arg::add_query_arg(
            ctx,
            &count_args(tax, &slug, post_type),
            b"edit.php",
        )
        .map_err(|e| e.to_string())?;
        let href = esc_url(ctx, &href)?;
        out.push_str(&format!(
            "<td class='{}' data-colname=\"Count\"><a href='{href}'>{count}</a></td>",
            class("posts", false)
        ));
    }
    out.push_str("</tr>");
    Ok(out)
}

/// column_posts()'s query arguments.
fn count_args(tax: &Tax, slug: &[u8], post_type: &str) -> Vec<(Vec<u8>, Value)> {
    let mut args = match tax.query_var {
        Some(var) => vec![(var.as_bytes().to_vec(), Value::String(slug.to_vec()))],
        None => vec![
            (b"taxonomy".to_vec(), s(tax.name)),
            (b"term".to_vec(), Value::String(slug.to_vec())),
        ],
    };
    if post_type != "post" {
        args.push((b"post_type".to_vec(), s(post_type)));
    }
    args
}

/// get_edit_term_link( $term, $taxonomy, $post_type ) for a user who can edit
/// the term.
pub fn edit_term_link(ctx: &mut Ctx, tax: &Tax, term_id: i64, post_type: &str) -> Result<Vec<u8>> {
    let url = login::admin_url(ctx, "term.php", "admin")?;
    wprs_formatting::query_arg::add_query_arg(
        ctx,
        &[
            (b"taxonomy".to_vec(), s(tax.name)),
            (b"tag_ID".to_vec(), Value::Int(term_id)),
            (b"post_type".to_vec(), s(post_type)),
        ],
        &url,
    )
    .map_err(|e| e.to_string())
}

/// WP_Terms_List_Table::inline_edit().
fn inline_edit(ctx: &mut Ctx, admin: &mut Admin, table: &TermsTable) -> Result<String> {
    let tax = table.tax;
    if !admin.can(ctx, tax.edit_terms)? {
        return Ok(String::new());
    }
    let nonce = nonce(ctx, "taxinlineeditnonce")?;
    let colspan = column_count(table.tax, &table.hidden);
    Ok(format!(
        "\n\t\t<form method=\"get\">\n\t\t<table style=\"display: none\"><tbody id=\"inlineedit\">\n\n\t\t\t<tr id=\"inline-edit\" class=\"inline-edit-row\" style=\"display: none\">\n\t\t\t<td colspan=\"{colspan}\" class=\"colspanchange\">\n\t\t\t<div class=\"inline-edit-wrapper\">\n\n\t\t\t<fieldset>\n\t\t\t\t<legend class=\"inline-edit-legend\">Quick Edit</legend>\n\t\t\t\t<div class=\"inline-edit-col\">\n\t\t\t\t<label>\n\t\t\t\t\t<span class=\"title\">Name</span>\n\t\t\t\t\t<span class=\"input-text-wrap\"><input type=\"text\" name=\"name\" class=\"ptitle\" value=\"\" /></span>\n\t\t\t\t</label>\n\n\t\t\t\t<label>\n\t\t\t\t\t<span class=\"title\">Slug</span>\n\t\t\t\t\t<span class=\"input-text-wrap\"><input type=\"text\" name=\"slug\" class=\"ptitle\" value=\"\" /></span>\n\t\t\t\t</label>\n\t\t\t\t</div>\n\t\t\t</fieldset>\n\n\t\t\t\n\t\t\t<div class=\"inline-edit-save submit\">\n\t\t\t\t<button type=\"button\" class=\"save button button-primary\">{}</button>\n\t\t\t\t<button type=\"button\" class=\"cancel button\">Cancel</button>\n\t\t\t\t<span class=\"spinner\"></span>\n\n\t\t\t\t<input type=\"hidden\" id=\"_inline_edit\" name=\"_inline_edit\" value=\"{nonce}\" />\t\t\t\t<input type=\"hidden\" name=\"taxonomy\" value=\"{}\" />\n\t\t\t\t<input type=\"hidden\" name=\"post_type\" value=\"{}\" />\n\n\t\t\t\t<div class=\"notice notice-error notice-alt inline hidden\"><p class=\"error\"></p></div>\t\t\t</div>\n\t\t\t</div>\n\n\t\t\t</td></tr>\n\n\t\t</tbody></table>\n\t\t</form>\n\t\t",
        tax.update_item, tax.name, table.post_type
    ))
}

/// wp_validate_redirect( $location, false ) for the referers the term forms
/// carry: a root-relative path, or an absolute URL on the site's host, after
/// wp_sanitize_redirect() has stripped what a location cannot hold.
pub fn validated(ctx: &mut Ctx, location: Vec<u8>) -> Result<Option<Vec<u8>>> {
    crate::login_post::wp_validate_redirect(ctx, &location)
}

/// wp_get_referer(): `_wp_http_referer`, else the Referer header, unless it
/// is the current request.
pub fn wp_get_referer(ctx: &mut Ctx, request: &Request) -> Result<Option<Vec<u8>>> {
    let raw = match request.request_slashed("_wp_http_referer") {
        Some(value) if !value.is_empty() && value != b"0" => unslash(&value),
        _ => match ctx
            .http_referer
            .clone()
            .filter(|v| !v.is_empty() && v != b"0")
        {
            Some(value) => value,
            None => return Ok(None),
        },
    };
    let home = page::option_bytes(ctx, "home")?;
    let uri = ctx.request_uri.clone();
    if raw == uri || raw == [home.as_slice(), &uri].concat() {
        return Ok(None);
    }
    validated(ctx, raw)
}

/// remove_query_arg( $keys, $url ).
pub fn remove_args(ctx: &mut Ctx, keys: &[&str], url: &[u8]) -> Result<Vec<u8>> {
    let removed: Vec<(Vec<u8>, Value)> = keys
        .iter()
        .map(|key| (key.as_bytes().to_vec(), Value::Bool(false)))
        .collect();
    wprs_formatting::query_arg::add_query_arg(ctx, &removed, url).map_err(|e| e.to_string())
}

pub fn add_args(ctx: &mut Ctx, args: &[(&str, Value)], url: &[u8]) -> Result<Vec<u8>> {
    let added: Vec<(Vec<u8>, Value)> = args
        .iter()
        .map(|(key, value)| (key.as_bytes().to_vec(), value.clone()))
        .collect();
    wprs_formatting::query_arg::add_query_arg(ctx, &added, url).map_err(|e| e.to_string())
}

/// check_admin_referer( $action, $field ): None when the nonce verifies,
/// otherwise the wp_nonce_ays() page.
pub fn check_admin_referer(
    ctx: &mut Ctx,
    admin: &Admin,
    request: &Request,
    action: &str,
    field: &str,
) -> Result<Option<Response>> {
    require_unhooked(ctx, "check_admin_referer")?;
    if super::options::verify_nonce_field(ctx, request, field, action)? {
        return Ok(None);
    }
    let referer = wp_get_referer(ctx, request)?;
    Ok(Some(super::options::nonce_ays(
        ctx,
        admin,
        referer.as_deref(),
    )?))
}

pub fn permission_die(ctx: &mut Ctx, admin: &Admin, message: &str) -> Result<Response> {
    let html = format!("<h1>You need a higher level of permission.</h1><p>{message}</p>");
    super::screens::die(ctx, admin, &html, None, 403)
}

/// A form field as wp_insert_term()/wp_update_term() read it: unslashed.
fn form_text(request: &Request, name: &str) -> Option<Vec<u8>> {
    match request.request_value_slashed(name) {
        Some(Value::String(value)) => Some(unslash(&value)),
        Some(Value::Int(n)) => Some(n.to_string().into_bytes()),
        Some(Value::Bool(true)) => Some(b"1".to_vec()),
        Some(Value::Bool(false)) => Some(Vec::new()),
        Some(Value::Float(f)) => Some(f.to_string().into_bytes()),
        _ => None,
    }
}

fn term_failure(error: wprs_rest::RestError) -> String {
    error.to_string()
}

/// The current_action() switch of edit-tags.php and the redirect after it.
/// None continues to the list screen.
fn actions(
    ctx: &mut Ctx,
    admin: &mut Admin,
    tax: &'static Tax,
    request: &Request,
    pagenum: i64,
) -> Result<Option<Response>> {
    let t = tax.name;
    let delete_tags = request.request_value("delete_tags");
    // WP_Terms_List_Table::current_action().
    let current: Option<Vec<u8>> = if request
        .request("filter_action")
        .is_some_and(|f| !f.is_empty() && f != b"0")
    {
        None
    } else {
        let picked = match request.request_value("action") {
            Some(Value::String(a)) if a != b"-1" => Some(a),
            _ => match request.request_value("action2") {
                Some(Value::String(a)) if a != b"-1" => Some(a),
                _ => None,
            },
        };
        match picked {
            Some(a) if delete_tags.is_some() && a == b"delete" => Some(b"bulk-delete".to_vec()),
            other => other,
        }
    };
    let current = current.filter(|a| !a.is_empty() && a != b"0");
    let Some(current) = current else {
        return redirect_after(ctx, admin, tax, request, None, pagenum);
    };
    let referer = match wp_get_referer(ctx, request)? {
        Some(referer) => referer,
        None => ctx.request_uri.clone(),
    };
    let referer = remove_args(
        ctx,
        &["_wp_http_referer", "_wpnonce", "error", "message", "paged"],
        &referer,
    )?;
    let location = match current.as_slice() {
        b"add-tag" => {
            if let Some(ays) =
                check_admin_referer(ctx, admin, request, "add-tag", "_wpnonce_add-tag")?
            {
                return Ok(Some(ays));
            }
            if !admin.can(ctx, tax.edit_terms)? {
                return Ok(Some(permission_die(
                    ctx,
                    admin,
                    "Sorry, you are not allowed to create terms in this taxonomy.",
                )?));
            }
            let name = form_text(request, "tag-name").unwrap_or_default();
            let slug = form_text(request, "slug").unwrap_or_default();
            let description = form_text(request, "description").unwrap_or_default();
            let parent = form_text(request, "parent").map_or(0, |p| Value::String(p).to_int());
            let result = wprs_rest::wp_insert_term(ctx, t, &name, &slug, &description, parent)
                .map_err(term_failure)?;
            match result {
                Ok(_) => add_args(ctx, &[("message", Value::Int(1))], &referer)?,
                Err(_) => add_args(
                    ctx,
                    &[("error", Value::Bool(true)), ("message", Value::Int(4))],
                    &referer,
                )?,
            }
        }
        b"delete" => {
            let Some(id) = form_text(request, "tag_ID") else {
                return redirect_after(ctx, admin, tax, request, None, pagenum);
            };
            let id = Value::String(id).to_int();
            if let Some(ays) =
                check_admin_referer(ctx, admin, request, &format!("delete-tag_{id}"), "_wpnonce")?
            {
                return Ok(Some(ays));
            }
            if !can(ctx, "delete_term", &[Value::Int(id)])? {
                return Ok(Some(permission_die(
                    ctx,
                    admin,
                    "Sorry, you are not allowed to delete this item.",
                )?));
            }
            wprs_rest::wp_delete_term(ctx, t, id).map_err(term_failure)?;
            let location = add_args(ctx, &[("message", Value::Int(2))], &referer)?;
            remove_args(ctx, &["tag_ID", "action"], &location)?
        }
        b"bulk-delete" => {
            if let Some(ays) = check_admin_referer(ctx, admin, request, "bulk-tags", "_wpnonce")? {
                return Ok(Some(ays));
            }
            if !admin.can(ctx, tax.delete_terms)? {
                return Ok(Some(permission_die(
                    ctx,
                    admin,
                    "Sorry, you are not allowed to delete these items.",
                )?));
            }
            let ids: Vec<i64> = match delete_tags {
                Some(Value::Array(items)) => items.iter().map(|(_, v)| v.to_int()).collect(),
                Some(Value::String(one)) => vec![Value::String(one).to_int()],
                _ => Vec::new(),
            };
            for id in ids {
                wprs_rest::wp_delete_term(ctx, t, id).map_err(term_failure)?;
            }
            add_args(ctx, &[("message", Value::Int(6))], &referer)?
        }
        b"edit" => {
            let Some(id) = form_text(request, "tag_ID") else {
                return redirect_after(ctx, admin, tax, request, None, pagenum);
            };
            let id = Value::String(id).to_int();
            let Some(term) = any_term(ctx, id)? else {
                return Ok(Some(super::screens::die(
                    ctx,
                    admin,
                    MISSING_TERM,
                    None,
                    500,
                )?));
            };
            if field(&term, "taxonomy") != t.as_bytes() {
                return Ok(Some(super::screens::die(
                    ctx,
                    admin,
                    MISSING_TERM,
                    None,
                    500,
                )?));
            }
            if !can(ctx, "edit_term", &[Value::Int(id)])? {
                return Ok(Some(permission_die(
                    ctx,
                    admin,
                    "Sorry, you are not allowed to edit this item.",
                )?));
            }
            let post_type = request_post_type(request).0;
            let location = edit_term_link(ctx, tax, id, &post_type)?;
            let headers = page::response_headers(ctx, admin)?;
            return login::redirect(ctx, headers, location, 302).map(Some);
        }
        b"editedtag" => {
            let id = match request
                .post
                .get(&wprs_php::Key::from_bytes(b"tag_ID".to_vec()))
            {
                Some(value) => value.to_int(),
                None => 0,
            };
            if let Some(ays) =
                check_admin_referer(ctx, admin, request, &format!("update-tag_{id}"), "_wpnonce")?
            {
                return Ok(Some(ays));
            }
            if !can(ctx, "edit_term", &[Value::Int(id)])? {
                return Ok(Some(permission_die(
                    ctx,
                    admin,
                    "Sorry, you are not allowed to edit this item.",
                )?));
            }
            if get_term(ctx, tax, id)?.is_none() {
                return Ok(Some(super::screens::die(
                    ctx,
                    admin,
                    MISSING_TERM,
                    None,
                    500,
                )?));
            }
            let parent = form_text(request, "parent").map(|parent| Value::String(parent).to_int());
            let update = wprs_rest::TermUpdate {
                name: form_text(request, "name"),
                slug: form_text(request, "slug"),
                description: form_text(request, "description"),
                parent,
            };
            match wprs_rest::wp_update_term(ctx, t, id, &update).map_err(term_failure)? {
                Ok(_) => {
                    if !ctx.plugin_extensions.meta_boxes.is_empty() {
                        let boxes = ctx.plugin_extensions.meta_boxes_for("term");
                        for mb in boxes {
                            if let Some(save) = mb.save_post {
                                save(ctx, id, &request.post);
                            }
                        }
                    }
                    add_args(ctx, &[("message", Value::Int(3))], &referer)?
                }
                Err(_) => add_args(
                    ctx,
                    &[("error", Value::Bool(true)), ("message", Value::Int(5))],
                    &referer,
                )?,
            }
        }
        _ => {
            if delete_tags.is_none() {
                return redirect_after(ctx, admin, tax, request, None, pagenum);
            }
            if let Some(ays) = check_admin_referer(ctx, admin, request, "bulk-tags", "_wpnonce")? {
                return Ok(Some(ays));
            }
            let screen = admin.screen.id.clone();
            let mut tags_arr = PhpArray::new();
            match delete_tags {
                Some(Value::Array(items)) => {
                    for (i, (_, v)) in items.iter().enumerate() {
                        tags_arr.insert(Key::Int(i as i64), v.clone());
                    }
                }
                Some(other) => {
                    tags_arr.insert(Key::Int(0), other.clone());
                }
                None => {}
            }
            let filtered = wprs_hooks::apply_filters(
                ctx,
                &format!("handle_bulk_actions-{screen}"),
                Value::Bool(false),
                &[Value::String(current), Value::Array(tags_arr)],
            );
            let loc = if filtered.to_bool() {
                Some(filtered.to_string_bytes())
            } else {
                None
            };
            return redirect_after(ctx, admin, tax, request, loc, pagenum);
        }
    };
    redirect_after(ctx, admin, tax, request, Some(location), pagenum)
}

/// The end of the action switch: a location, or the form's referer field,
/// redirects with the page number.
fn redirect_after(
    ctx: &mut Ctx,
    admin: &mut Admin,
    tax: &Tax,
    request: &Request,
    location: Option<Vec<u8>>,
    pagenum: i64,
) -> Result<Option<Response>> {
    let location = match location {
        Some(location) => location,
        None if request
            .request("_wp_http_referer")
            .is_some_and(|r| !r.is_empty() && r != b"0") =>
        {
            let uri = unslash(&ctx.request_uri.clone());
            remove_args(ctx, &["_wp_http_referer", "_wpnonce"], &uri)?
        }
        None => return Ok(None),
    };
    let location = if pagenum > 1 {
        add_args(ctx, &[("paged", Value::Int(pagenum))], &location)?
    } else {
        remove_args(ctx, &["paged"], &location)?
    };
    let location = wprs_hooks::apply_filters(
        ctx,
        "redirect_term_location",
        Value::String(location),
        &[tax_object(tax)],
    )
    .to_string_bytes();
    let headers = page::response_headers(ctx, admin)?;
    login::redirect(ctx, headers, location, 302).map(Some)
}

const MISSING_TERM: &str =
    "You attempted to edit an item that does not exist. Perhaps it was deleted?";

/// get_term( $id ) in any taxonomy.
fn any_term(ctx: &mut Ctx, id: i64) -> Result<Option<Row>> {
    if id <= 0 {
        return Ok(None);
    }
    let prefix = ctx.table_prefix();
    Ok(ctx
        .query_rows(&format!(
            "SELECT t.*, tt.* FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE t.term_id = {id} LIMIT 1"
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next())
}

/// wp-admin/term.php: the Edit Category / Edit Tag form.
pub fn term_screen(ctx: &mut Ctx, query: &str) -> Result<Response> {
    let request = parse_request(ctx, query)?;
    let (post_type, typenow) = request_post_type(&request);
    // WP_Screen::get(): the taxonomy defaults to post_tag; a requested one
    // that does not exist leaves $taxnow empty.
    let screen_tax = screen_taxonomy(&request);
    let mut admin = match super::screens::bootstrap(ctx, "term.php", &typenow)? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    admin.screen.base = "term".into();
    admin.screen.post_type = post_type.clone();
    admin.screen.id = format!("edit-{}", screen_tax.unwrap_or_default());
    admin.screen.taxonomy = screen_tax.unwrap_or_default().into();
    require_unhooked(ctx, "load-edit-tags.php")?;
    let tag_id = request
        .request("tag_ID")
        .filter(|v| !v.is_empty() && v != b"0");
    let Some(tag_id) = tag_id else {
        // No term: back to the list screen.
        let mut sendback = login::admin_url(ctx, "edit-tags.php", "admin")?;
        if let Some(taxonomy) = screen_tax {
            sendback = add_args(ctx, &[("taxonomy", s(taxonomy))], &sendback)?;
        }
        if post_type != "post" {
            sendback = add_args(ctx, &[("post_type", s(&post_type))], &sendback)?;
        }
        let headers = page::response_headers(ctx, &admin)?;
        return login::redirect(ctx, headers, sendback, 302);
    };
    let tag_id = Value::String(tag_id).to_int().saturating_abs();
    let term = match screen_tax {
        Some(taxonomy) => get_term_in_taxonomy(ctx, taxonomy, tag_id)?,
        None => any_term(ctx, tag_id)?,
    };
    let Some(term) = term else {
        return super::screens::die(ctx, &admin, MISSING_TERM, None, 500);
    };
    let taxonomy = field(&term, "taxonomy");
    if wprs_model::registry::taxonomy(&taxonomy).is_none() {
        return super::screens::die(ctx, &admin, MISSING_TERM, None, 500);
    }
    let Some(tax) = tax_by_name(&taxonomy) else {
        return permission_die(ctx, &admin, "Sorry, you are not allowed to edit this item.");
    };
    require_term_hooks_unhooked(ctx, tax)?;
    if !can(ctx, "edit_term", &[Value::Int(tag_id)])? {
        return permission_die(ctx, &admin, "Sorry, you are not allowed to edit this item.");
    }
    admin.title = tax.edit_item.into();
    menu_files(&mut admin, tax, &post_type);
    admin.enqueue_script("admin-tags")?;
    // wp_admin_bar_edit_menu(): the term archive's View node.
    if let Some(view_item) = tax.view_item {
        let link = wprs_feeds::permalinks::get_term_link(ctx, &term).map_err(|e| e.to_string())?;
        admin.toolbar_edit_node =
            Some(("view".into(), view_item.into(), lossy(&link), String::new()));
    }
    let menu_html = super::menu::output(ctx, &mut admin)?;
    let mut body = page::header(ctx, &mut admin, &menu_html)?;
    let content = edit_form(ctx, &request, tax, &term)?;
    body.extend(content.into_bytes());
    body.extend(page::footer(ctx, &mut admin)?);
    let headers = page::response_headers(ctx, &admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}

/// wp-admin/edit-tag-form.php for a term read in the 'edit' context.
pub fn edit_form(ctx: &mut Ctx, request: &Request, tax: &Tax, term: &Row) -> Result<String> {
    let t = tax.name;
    let term_id = int(&field(term, "term_id"));
    let term_obj = term_row_object(term);
    let mut out = String::new();
    // Back compat hooks before the Edit Term form.
    if t == "category" {
        fire_action_deprecated_html(
            ctx,
            "edit_category_form_pre",
            std::slice::from_ref(&term_obj),
            "3.0.0",
            "{$taxonomy}_pre_edit_form",
            &mut out,
        );
    } else if t == "link_category" {
        fire_action_deprecated_html(
            ctx,
            "edit_link_category_form_pre",
            std::slice::from_ref(&term_obj),
            "3.0.0",
            "{$taxonomy}_pre_edit_form",
            &mut out,
        );
    } else {
        fire_action_deprecated_html(
            ctx,
            "edit_tag_form_pre",
            std::slice::from_ref(&term_obj),
            "3.0.0",
            "{$taxonomy}_pre_edit_form",
            &mut out,
        );
    }
    let wp_http_referer = match request
        .request("wp_http_referer")
        .filter(|v| !v.is_empty() && v != b"0")
    {
        Some(value) => {
            let value = validated_url(ctx, &value)?;
            remove_args(ctx, &["action", "message", "tag_ID"], &value)?
        }
        None => Vec::new(),
    };
    let msg_num = request
        .request("message")
        .map_or(0, |value| wprs_php::absint(&Value::String(value)).to_int());
    let message = term_updated_message(ctx, t, msg_num);
    fire_action_html(
        ctx,
        &format!("{t}_pre_edit_form"),
        &[term_obj.clone(), s(t)],
        &mut out,
    );
    out.push_str(&format!(
        "\n<div class=\"wrap\">\n<h1>{}</h1>\n\n",
        tax.edit_item
    ));
    if let Some(message) = message {
        let class = if request.request("error").is_some() {
            "error"
        } else {
            "success"
        };
        let mut html = format!("<p><strong>{message}</strong></p>");
        if !wp_http_referer.is_empty() {
            let back = match validated(ctx, wp_http_referer.clone())? {
                Some(back) => back,
                None => login::admin_url(ctx, &format!("term.php?taxonomy={t}"), "admin")?,
            };
            let back = esc_url(ctx, &back)?;
            html.push_str(&format!(
                "<p><a href=\"{back}\">{}</a></p>",
                tax.back_to_items
            ));
        }
        out.push_str(&format!(
            "<div id=\"message\" class=\"notice notice-{class}\">{html}</div>"
        ));
    }
    out.push_str("\n<div id=\"ajax-response\"></div>\n\n<form name=\"edittag\" id=\"edittag\" method=\"post\" action=\"edit-tags.php\" class=\"validate\"\n");
    fire_action_html(ctx, &format!("{t}_term_edit_form_tag"), &[], &mut out);
    out.push_str(">\n<input type=\"hidden\" name=\"action\" value=\"editedtag\" />\n");
    out.push_str(&format!(
        "<input type=\"hidden\" name=\"tag_ID\" value=\"{term_id}\" />\n<input type=\"hidden\" name=\"taxonomy\" value=\"{t}\" />\n"
    ));
    // wp_original_referer_field( true, 'previous' ): the Referer header.
    let original = match ctx
        .http_referer
        .clone()
        .filter(|v| !v.is_empty() && v != b"0")
    {
        Some(referer) => {
            let home = page::option_bytes(ctx, "home")?;
            let uri = ctx.request_uri.clone();
            if referer == uri || referer == [home.as_slice(), &uri].concat() {
                String::new()
            } else {
                let referer = validated(ctx, referer)?.unwrap_or_default();
                esc_attr(ctx, &referer)?
            }
        }
        None => String::new(),
    };
    out.push_str(&format!(
        "<input type=\"hidden\" name=\"_wp_original_http_referer\" value=\"{original}\" />"
    ));
    out.push_str(&nonce_field(
        ctx,
        &format!("update-tag_{term_id}"),
        "_wpnonce",
    )?);
    fire_action_html(
        ctx,
        &format!("{t}_term_edit_form_top"),
        &[term_obj.clone(), s(t)],
        &mut out,
    );
    // get_term( 'edit' ): esc_attr() of the name, esc_html() of the description.
    let name = esc_attr(ctx, &field(term, "name"))?;
    let name = esc_attr(ctx, name.as_bytes())?;
    let slug = esc_attr(ctx, &field(term, "slug"))?;
    let slug = editable_slug(slug.as_bytes())?;
    let slug = wprs_hooks::apply_filters(
        ctx,
        "editable_slug",
        Value::String(slug.into_bytes()),
        std::slice::from_ref(&term_obj),
    )
    .to_string_bytes();
    let slug = esc_attr(ctx, &slug)?;
    let description = esc_html(ctx, &field(term, "description"))?;
    out.push_str(&format!("\n\t<table class=\"form-table\" role=\"presentation\">\n\t\t<tr class=\"form-field form-required term-name-wrap\">\n\t\t\t<th scope=\"row\"><label for=\"name\">Name</label></th>\n\t\t\t<td><input name=\"name\" id=\"name\" type=\"text\" value=\"{name}\" size=\"40\" aria-required=\"true\" aria-describedby=\"name-description\" />\n\t\t\t<p class=\"description\" id=\"name-description\">{NAME_FIELD_DESCRIPTION}</p></td>\n\t\t</tr>\n\t\t<tr class=\"form-field term-slug-wrap\">\n\t\t\t<th scope=\"row\"><label for=\"slug\">Slug</label></th>\n\t\t\t<td><input name=\"slug\" id=\"slug\" type=\"text\" value=\"{slug}\" size=\"40\" aria-describedby=\"slug-description\" />\n\t\t\t<p class=\"description\" id=\"slug-description\">{SLUG_FIELD_DESCRIPTION}</p></td>\n\t\t</tr>\n"));
    if tax.hierarchical {
        out.push_str("\t\t<tr class=\"form-field term-parent-wrap\">\n\t\t\t<th scope=\"row\"><label for=\"parent\">Parent Category</label></th>\n\t\t\t<td>\n\t\t\t\t");
        let parent = int(&field(term, "parent")).max(0);
        let mut dd_args = PhpArray::new();
        dd_args.insert(key("hide_empty"), Value::Int(0));
        dd_args.insert(key("hide_if_empty"), Value::Bool(false));
        dd_args.insert(key("taxonomy"), s(t));
        dd_args.insert(key("name"), s("parent"));
        dd_args.insert(key("orderby"), s("name"));
        dd_args.insert(key("selected"), Value::Int(parent));
        dd_args.insert(key("exclude_tree"), Value::Int(term_id));
        dd_args.insert(key("hierarchical"), Value::Bool(true));
        dd_args.insert(key("show_option_none"), s("None"));
        dd_args.insert(key("aria_describedby"), s("parent-description"));
        let filtered = wprs_hooks::apply_filters(
            ctx,
            "taxonomy_parent_dropdown_args",
            Value::Array(dd_args),
            &[s(t), s("edit")],
        );
        let (dd_name, dd_selected, dd_exclude, dd_none, dd_desc) = match &filtered {
            Value::Array(a) => (
                a.get(&key("name"))
                    .map(|v| lossy(&v.to_string_bytes()))
                    .unwrap_or_else(|| "parent".to_owned()),
                a.get(&key("selected")).map_or(parent, Value::to_int),
                a.get(&key("exclude_tree")).map_or(term_id, Value::to_int),
                a.get(&key("show_option_none"))
                    .map(|v| lossy(&v.to_string_bytes()))
                    .unwrap_or_else(|| "None".to_owned()),
                a.get(&key("aria_describedby"))
                    .map(|v| lossy(&v.to_string_bytes()))
                    .filter(|s| !s.is_empty()),
            ),
            _ => (
                "parent".to_owned(),
                parent,
                term_id,
                "None".to_owned(),
                Some("parent-description".to_owned()),
            ),
        };
        out.push_str(&dropdown_categories_with_none(
            ctx,
            tax,
            &dd_name,
            &dd_name,
            dd_desc.as_deref(),
            Some((dd_selected, dd_exclude)),
            &dd_none,
        )?);
        out.push_str("\t\t\t\t\t\t\t\t\t<p class=\"description\" id=\"parent-description\">Categories, unlike tags, can have a hierarchy. You might have a Jazz category, and under that have children categories for Bebop and Big Band. Totally optional.</p>\n\t\t\t\t\t\t\t</td>\n\t\t</tr>\n");
    }
    out.push_str(&format!("\t\t<tr class=\"form-field term-description-wrap\">\n\t\t\t<th scope=\"row\"><label for=\"description\">Description</label></th>\n\t\t\t<td><textarea name=\"description\" id=\"description\" rows=\"5\" cols=\"50\" class=\"large-text\" aria-describedby=\"description-description\">{description}</textarea>\n\t\t\t<p class=\"description\" id=\"description-description\">{DESC_FIELD_DESCRIPTION}</p></td>\n\t\t</tr>\n\t\t"));
    // Back compat hooks after Edit Term form fields.
    if t == "category" {
        fire_action_deprecated_html(
            ctx,
            "edit_category_form_fields",
            std::slice::from_ref(&term_obj),
            "3.0.0",
            "{$taxonomy}_edit_form_fields",
            &mut out,
        );
    } else if t == "link_category" {
        fire_action_deprecated_html(
            ctx,
            "edit_link_category_form_fields",
            std::slice::from_ref(&term_obj),
            "3.0.0",
            "{$taxonomy}_edit_form_fields",
            &mut out,
        );
    } else {
        fire_action_deprecated_html(
            ctx,
            "edit_tag_form_fields",
            std::slice::from_ref(&term_obj),
            "3.0.0",
            "{$taxonomy}_edit_form_fields",
            &mut out,
        );
    }
    fire_action_html(
        ctx,
        &format!("{t}_edit_form_fields"),
        &[term_obj.clone(), s(t)],
        &mut out,
    );
    if !ctx.plugin_extensions.meta_boxes.is_empty() {
        let mb_term = wprs_sdk::MetaBoxPost {
            id: term_id,
            post_type: "term".into(),
            post_status: "publish".into(),
            post_title: String::new(),
            page_template: t.to_string(),
        };
        let boxes = ctx.plugin_extensions.meta_boxes_for("term");
        for mb in boxes {
            let rendered = (mb.render)(ctx, &mb_term);
            if !rendered.is_empty() {
                out.push_str(&rendered);
            }
        }
    }
    out.push_str("\t</table>\n");
    // Back compat hooks at the end of the Edit Term form.
    if t == "category" {
        fire_action_deprecated_html(
            ctx,
            "edit_category_form",
            std::slice::from_ref(&term_obj),
            "3.0.0",
            "{$taxonomy}_add_form",
            &mut out,
        );
    } else if t == "link_category" {
        fire_action_deprecated_html(
            ctx,
            "edit_link_category_form",
            std::slice::from_ref(&term_obj),
            "3.0.0",
            "{$taxonomy}_add_form",
            &mut out,
        );
    } else {
        fire_action_deprecated_html(
            ctx,
            "edit_tag_form",
            std::slice::from_ref(&term_obj),
            "3.0.0",
            "{$taxonomy}_edit_form",
            &mut out,
        );
    }
    fire_action_html(ctx, &format!("{t}_edit_form"), &[term_obj, s(t)], &mut out);
    out.push_str("\n<div class=\"edit-tag-actions\">\n\n\t<input type=\"submit\" class=\"button button-primary\" value=\"Update\"  />\n");
    if can(ctx, "delete_term", &[Value::Int(term_id)])? {
        let nonce = nonce(ctx, &format!("delete-tag_{term_id}"))?;
        let url = login::admin_url(
            ctx,
            &format!(
                "edit-tags.php?action=delete&amp;taxonomy={t}&amp;tag_ID={term_id}&amp;_wpnonce={nonce}"
            ),
            "admin",
        )?;
        let url = esc_url(ctx, &url)?;
        out.push_str(&format!("\n\t\t\t<span id=\"delete-link\">\n\t\t\t<a class=\"delete\" href=\"{url}\">Delete</a>\n\t\t</span>\n\t"));
    }
    out.push_str("\n</div>\n\n</form>\n</div>\n\n");
    if !ctx.theme_state().mobile {
        out.push_str(
            "<script>\ntry{document.forms.edittag.name.focus();}catch(e){}\n</script>\n\t",
        );
    }
    Ok(out)
}

/// sanitize_url() of a referer URL.
fn validated_url(ctx: &mut Ctx, value: &[u8]) -> Result<Vec<u8>> {
    let clean = wprs_formatting::url::sanitize_url(ctx, Value::String(value.to_vec()), Value::Null)
        .map_err(|e| format!("sanitize_url: {e:?}"))?;
    Ok(clean.to_string_bytes())
}

/// An admin-ajax.php response: _ajax_wp_die_handler( $message ) with the
/// headers admin-ajax.php and admin_init sent.
pub fn ajax_response(
    ctx: &mut Ctx,
    status: u16,
    content_type: &str,
    body: Vec<u8>,
) -> Result<Response> {
    require_unhooked(ctx, "admin_referrer_policy")?;
    let charset = lossy(&page::option_bytes(ctx, "blog_charset")?);
    Ok(Response {
        status,
        headers: vec![
            (
                "Content-Type".into(),
                format!("{content_type}; charset={charset}"),
            ),
            ("X-Robots-Tag".into(), "noindex".into()),
            ("X-Content-Type-Options".into(), "nosniff".into()),
            ("Expires".into(), "Wed, 11 Jan 1984 05:00:00 GMT".into()),
            (
                "Cache-Control".into(),
                "no-cache, must-revalidate, max-age=0, no-store, private".into(),
            ),
            (
                "Referrer-Policy".into(),
                "strict-origin-when-cross-origin".into(),
            ),
            ("X-Frame-Options".into(), "SAMEORIGIN".into()),
            (
                "Content-Security-Policy".into(),
                "frame-ancestors 'self';".into(),
            ),
        ],
        body,
    })
}

pub fn ajax_die(ctx: &mut Ctx, status: u16, message: &str) -> Result<Response> {
    ajax_response(ctx, status, "text/html", message.as_bytes().to_vec())
}

/// The core actions admin-ajax.php registers for GET and POST requests.
const AJAX_GET: [&str; 9] = [
    "fetch-list",
    "ajax-tag-search",
    "wp-compression-test",
    "imgedit-preview",
    "oembed-cache",
    "autocomplete-user",
    "dashboard-widgets",
    "logged-in",
    "rest-nonce",
];

/// The core POST actions admin-ajax.php registers (with the deprecated ones).
const AJAX_POST: [&str; 87] = [
    "wp-fullscreen-save-post",
    "press-this-save-post",
    "press-this-add-category",
    "oembed-cache",
    "image-editor",
    "delete-comment",
    "delete-tag",
    "delete-link",
    "delete-meta",
    "delete-post",
    "trash-post",
    "untrash-post",
    "delete-page",
    "dim-comment",
    "add-link-category",
    "add-tag",
    "get-tagcloud",
    "get-comments",
    "replyto-comment",
    "edit-comment",
    "add-menu-item",
    "add-meta",
    "add-user",
    "closed-postboxes",
    "hidden-columns",
    "update-welcome-panel",
    "menu-get-metabox",
    "wp-link-ajax",
    "menu-locations-save",
    "menu-quick-search",
    "meta-box-order",
    "get-permalink",
    "sample-permalink",
    "inline-save",
    "inline-save-tax",
    "find_posts",
    "widgets-order",
    "save-widget",
    "delete-inactive-widgets",
    "set-post-thumbnail",
    "date_format",
    "time_format",
    "wp-remove-post-lock",
    "dismiss-wp-pointer",
    "upload-attachment",
    "get-attachment",
    "query-attachments",
    "save-attachment",
    "save-attachment-compat",
    "send-link-to-editor",
    "send-attachment-to-editor",
    "save-attachment-order",
    "media-create-image-subsizes",
    "heartbeat",
    "get-revision-diffs",
    "save-user-color-scheme",
    "update-widget",
    "query-themes",
    "parse-embed",
    "set-attachment-thumbnail",
    "parse-media-shortcode",
    "destroy-sessions",
    "install-plugin",
    "activate-plugin",
    "update-plugin",
    "crop-image",
    "generate-password",
    "save-wporg-username",
    "delete-plugin",
    "search-plugins",
    "search-install-plugins",
    "update-theme",
    "delete-theme",
    "install-theme",
    "get-post-thumbnail-html",
    "get-community-events",
    "edit-theme-plugin-file",
    "wp-privacy-export-personal-data",
    "wp-privacy-erase-personal-data",
    "health-check-site-status-result",
    "health-check-dotorg-communication",
    "health-check-is-in-debug-mode",
    "health-check-background-updates",
    "health-check-loopback-requests",
    "health-check-get-sizes",
    "toggle-auto-updates",
    "send-password-reset",
];

/// get_user_setting( 'posts_list_mode' ) is 'excerpt': the settings cookie,
/// else the stored user-settings option.
fn ajax_excerpt_mode(ctx: &mut Ctx) -> Result<bool> {
    let name = format!("wp-settings-{}", ctx.current_user);
    let cookie = ctx
        .cookies
        .iter()
        .find(|(n, _)| n == name.as_bytes())
        .map(|(_, v)| v.clone());
    let raw = match cookie {
        Some(value) => {
            let decoded = wprs_php::functions::urldecode(&value);
            decoded
                .into_iter()
                .filter(|b| b.is_ascii_alphanumeric() || b"=&_-".contains(b))
                .collect()
        }
        None => match page::user_option(ctx, ctx.current_user, "user-settings")? {
            Value::String(s) => s,
            _ => Vec::new(),
        },
    };
    let settings = page::parse_user_settings(&lossy(&raw));
    Ok(settings
        .get("posts_list_mode")
        .is_some_and(|m| m == "excerpt"))
}

/// check_ajax_referer( $action, $query_arg ): the nonce field it reads.
pub fn ajax_nonce_ok(
    ctx: &mut Ctx,
    request: &Request,
    action: &str,
    query_arg: &str,
) -> Result<bool> {
    require_unhooked(ctx, "check_ajax_referer")?;
    let field = if !query_arg.is_empty() && request.request(query_arg).is_some() {
        query_arg
    } else if request.request("_ajax_nonce").is_some() {
        "_ajax_nonce"
    } else {
        "_wpnonce"
    };
    super::options::verify_nonce_field(ctx, request, field, action)
}

fn ajax_tax(name: &[u8]) -> Option<&'static Tax> {
    tax_by_name(name)
}

/// $_POST['taxonomy'] when not empty, else post_tag.
fn posted_taxonomy(request: &Request) -> Vec<u8> {
    match request
        .post
        .get(&wprs_php::Key::from_bytes(b"taxonomy".to_vec()))
    {
        Some(Value::String(t)) if !t.is_empty() && t != b"0" => t.clone(),
        _ => b"post_tag".to_vec(),
    }
}

fn cdata(value: &[u8]) -> String {
    let escaped = lossy(value).replace("]]>", "]]]]><![CDATA[>");
    format!("<![CDATA[{escaped}]]>")
}

/// WP_Ajax_Response::add() for an action without an ID.
fn ajax_item(
    action: &str,
    what: &str,
    position: i64,
    response: String,
    supplemental: &[(&str, Vec<u8>)],
) -> String {
    let mut s = String::new();
    for (key, value) in supplemental {
        s.push_str(&format!("<{key}>{}</{key}>", cdata(value)));
    }
    format!(
        "<response action='{action}_0'><{what} id='0' position='{position}'>{response}<supplemental>{s}</supplemental></{what}></response>"
    )
}

fn ajax_xml(ctx: &mut Ctx, items: &[String]) -> Result<Response> {
    let charset = lossy(&page::option_bytes(ctx, "blog_charset")?);
    let body = format!(
        "<?xml version='1.0' encoding='{charset}' standalone='yes'?><wp_ajax>{}</wp_ajax>",
        items.concat()
    );
    ajax_response(ctx, 200, "text/xml", body.into_bytes())
}

/// wp-admin/admin-ajax.php for a logged-in user: admin_init, then the
/// wp_ajax_{action} handler. The term actions are ported.
pub fn ajax(ctx: &mut Ctx, query: &str) -> Result<Response> {
    let request = parse_request(ctx, query)?;
    let action = match request.request_value("action") {
        Some(Value::String(a)) if !a.is_empty() && a != b"0" => a,
        _ => return ajax_die(ctx, 400, "0"),
    };
    let action = lossy(&action);
    ajax_prelude(ctx, &action)?;
    let posted = |name: &str| match request
        .post
        .get(&wprs_php::Key::from_bytes(b"action".to_vec()))
    {
        Some(Value::String(a)) => a == name.as_bytes(),
        _ => false,
    };
    let get_action = match request
        .get
        .get(&wprs_php::Key::from_bytes(b"action".to_vec()))
    {
        Some(Value::String(a)) => lossy(a),
        _ => String::new(),
    };
    match action.as_str() {
        "add-tag" if posted("add-tag") => ajax_add_tag(ctx, &request),
        "add-link-category" if posted("add-link-category") => ajax_add_link_category(ctx, &request),
        "add-user" if posted("add-user") => ajax_add_user(ctx, &request),
        "delete-tag" if posted("delete-tag") => ajax_delete_tag(ctx, &request),
        "inline-save-tax" if posted("inline-save-tax") => ajax_inline_save_tax(ctx, &request),
        // wp_ajax_rest_nonce(): exit( wp_create_nonce( 'wp_rest' ) ).
        "rest-nonce" if get_action == "rest-nonce" => {
            let nonce = page::nonce(ctx, "wp_rest")?;
            ajax_response(ctx, 200, "text/html", nonce.into_bytes())
        }
        _ if AJAX_GET.contains(&get_action.as_str()) && get_action == action => {
            unsupported(&format!("the {action} Ajax action"))
        }
        _ if AJAX_POST.iter().any(|a| posted(a)) => {
            unsupported(&format!("the {action} Ajax action"))
        }
        _ => ajax_die(ctx, 400, "0"),
    }
}

/// admin-ajax.php from admin_init up to the `wp_ajax_{$action}` dispatch.
pub fn ajax_prelude(ctx: &mut Ctx, action: &str) -> Result<()> {
    for hook in ["admin_init", "send_headers", "wp_die_ajax_handler"] {
        require_unhooked(ctx, hook)?;
    }
    super::screens::admin_init_events(ctx)?;
    require_unhooked(ctx, &format!("wp_ajax_{action}"))
}

/// wp_ajax_add_link_category().
fn ajax_add_link_category(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    if !ajax_nonce_ok(ctx, request, "add-link-category", "")? {
        return ajax_die(ctx, 403, "-1");
    }
    require_term_hooks_unhooked(ctx, &LINK_CATEGORY)?;
    if !can(ctx, LINK_CATEGORY.manage_terms, &[])? {
        return ajax_die(ctx, 200, "-1");
    }
    let newcat = form_text(request, "newcat").unwrap_or_default();
    let mut items = Vec::new();
    for raw in newcat.split(|&b| b == b',') {
        let name = trim_php_bytes(raw);
        let slug = wprs_formatting::slug::sanitize_title::<_, String>(ctx, name, b"")
            .map_err(|e| format!("sanitize_title: {e}"))?;
        if slug.is_empty() {
            continue;
        }
        let Ok(category_id) = wprs_rest::wp_insert_term(ctx, "link_category", name, b"", b"", 0)
            .map_err(term_failure)?
        else {
            continue;
        };
        let category_name = esc_html(ctx, name)?;
        let html = format!(
            "<li id='link-category-{category_id}'><label for='in-link-category-{category_id}' class='selectit'><input value='{category_id}' type='checkbox' checked='checked' name='link_category[]' id='in-link-category-{category_id}'/> {category_name}</label></li>"
        );
        items.push(format!(
            "<response action='add-link-category_{category_id}'><link-category id='{category_id}' position='-1'><response_data>{}</response_data></link-category></response>",
            cdata(html.as_bytes())
        ));
    }
    ajax_xml(ctx, &items)
}

/// wp_ajax_add_user().
fn ajax_add_user(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    if !ajax_nonce_ok(ctx, request, "add-user", "")? {
        return ajax_die(ctx, 403, "-1");
    }
    if !can(ctx, "create_users", &[])? {
        return ajax_die(ctx, 200, "-1");
    }
    let can_promote = can(ctx, "promote_users", &[])?;
    let user_id = match super::user_edit::create_user_id(ctx, can_promote, request)? {
        Ok(id) => id,
        Err(msg) => return ajax_die(ctx, 403, msg),
    };
    let (row_html, user_login, role) = super::users::ajax_single_row(ctx, user_id)?;
    let show_link = format!(
        "User <a href=\"#user-{user_id}\">{}</a> added",
        esc_html(ctx, user_login.as_bytes())?
    );
    let item = format!(
        "<response action='add-user_{user_id}'><user id='{user_id}' position='1'><response_data>{}</response_data><supplemental><show-link>{}</show-link><role>{}</role></supplemental></user></response>",
        cdata(row_html.as_bytes()),
        cdata(show_link.as_bytes()),
        cdata(role.as_bytes()),
    );
    ajax_xml(ctx, &[item])
}

fn trim_php_bytes(mut bytes: &[u8]) -> &[u8] {
    let is_ws = |b: u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
    while let Some(&first) = bytes.first() {
        if is_ws(first) {
            bytes = &bytes[1..];
        } else {
            break;
        }
    }
    while let Some(&last) = bytes.last() {
        if is_ws(last) {
            bytes = &bytes[..bytes.len() - 1];
        } else {
            break;
        }
    }
    bytes
}

/// wp_ajax_add_tag().
fn ajax_add_tag(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    if !ajax_nonce_ok(ctx, request, "add-tag", "_wpnonce_add-tag")? {
        return ajax_die(ctx, 403, "-1");
    }
    let Some(tax) = ajax_tax(&posted_taxonomy(request)) else {
        return ajax_die(ctx, 200, "0");
    };
    require_term_hooks_unhooked(ctx, tax)?;
    if !can(ctx, tax.edit_terms, &[])? {
        return ajax_die(ctx, 200, "-1");
    }
    let name = form_text(request, "tag-name").unwrap_or_default();
    let slug = form_text(request, "slug").unwrap_or_default();
    let description = form_text(request, "description").unwrap_or_default();
    let parent = form_text(request, "parent").map_or(0, |p| Value::String(p).to_int());
    let result = wprs_rest::wp_insert_term(ctx, tax.name, &name, &slug, &description, parent)
        .map_err(term_failure)?;
    let term_id = match result {
        Ok(id) => id,
        Err(error) => {
            let data = format!(
                "<wp_error code='{}'>{}</wp_error>",
                error.code,
                cdata(error.message.as_bytes())
            );
            let item = ajax_item("add-tag", "taxonomy", 1, data, &[]);
            return ajax_xml(ctx, &[item]);
        }
    };
    let term = get_term(ctx, tax, term_id)?.ok_or("the inserted term is missing")?;
    let excerpt = ajax_excerpt_mode(ctx)?;
    let hidden = hidden_columns(ctx, tax)?;
    // The list table's screen reads $_REQUEST['post_type'].
    let post_type = request_post_type(request).0;
    let uri = wp_get_referer(ctx, request)?.unwrap_or_default();
    let mut level = 0;
    let mut no_parents = Vec::new();
    if tax.hierarchical {
        level = ancestors(ctx, tax, &term)?.len() as i64;
        no_parents =
            term_row(ctx, tax, excerpt, &hidden, &post_type, &uri, &term, level)?.into_bytes();
    }
    let parents = term_row(ctx, tax, excerpt, &hidden, &post_type, &uri, &term, 0)?.into_bytes();
    let message = tax.messages[0].as_bytes().to_vec();
    let first = ajax_item(
        "add-tag",
        "taxonomy",
        1,
        format!("<response_data>{}</response_data>", cdata(&message)),
        &[
            ("parents", parents),
            ("noparents", no_parents),
            ("notice", message.clone()),
        ],
    );
    // (array) $tag: single_row() ran sanitize_term( $tag ) on the same
    // object, so the text fields hold their display values; the reference
    // still reports the 'raw' filter.
    let mut properties: Vec<(&str, Vec<u8>)> = Vec::new();
    for key in [
        "term_id",
        "name",
        "slug",
        "term_group",
        "term_taxonomy_id",
        "taxonomy",
        "description",
        "parent",
        "count",
    ] {
        let value = match key {
            "name" => display_name(ctx, &field(&term, key))?,
            "description" => display_description(ctx, &field(&term, key))?,
            _ => field(&term, key),
        };
        let value = if matches!(
            key,
            "term_id" | "term_group" | "term_taxonomy_id" | "parent" | "count"
        ) {
            int(&value).max(0).to_string().into_bytes()
        } else {
            value
        };
        properties.push((key, value));
    }
    properties.push(("filter", b"raw".to_vec()));
    let second = ajax_item(
        "add-tag",
        "term",
        level,
        "<response_data><![CDATA[]]></response_data>".into(),
        &properties,
    );
    ajax_xml(ctx, &[first, second])
}

/// wp_ajax_delete_tag().
fn ajax_delete_tag(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    let id = match request
        .post
        .get(&wprs_php::Key::from_bytes(b"tag_ID".to_vec()))
    {
        Some(value) => value.to_int(),
        None => 0,
    };
    if !ajax_nonce_ok(ctx, request, &format!("delete-tag_{id}"), "")? {
        return ajax_die(ctx, 403, "-1");
    }
    if !can(ctx, "delete_term", &[Value::Int(id)])? {
        return ajax_die(ctx, 200, "-1");
    }
    let Some(tax) = ajax_tax(&posted_taxonomy(request)) else {
        return ajax_die(ctx, 200, "0");
    };
    require_term_hooks_unhooked(ctx, tax)?;
    if get_term(ctx, tax, id)?.is_none() {
        return ajax_die(ctx, 200, "1");
    }
    let deleted = wprs_rest::wp_delete_term(ctx, tax.name, id).map_err(term_failure)?;
    let body = if deleted == wprs_rest::Deleted::Deleted {
        "1"
    } else {
        "0"
    };
    ajax_die(ctx, 200, body)
}

/// wp_ajax_inline_save_tax().
fn ajax_inline_save_tax(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    if !ajax_nonce_ok(ctx, request, "taxinlineeditnonce", "_inline_edit")? {
        return ajax_die(ctx, 403, "-1");
    }
    // sanitize_key( $_POST['taxonomy'] ).
    let taxonomy: Vec<u8> = request
        .request("taxonomy")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .into_iter()
        .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        .collect();
    let Some(tax) = ajax_tax(&taxonomy) else {
        return ajax_die(ctx, 200, "0");
    };
    require_term_hooks_unhooked(ctx, tax)?;
    let id = match request
        .post
        .get(&wprs_php::Key::from_bytes(b"tax_ID".to_vec()))
    {
        Some(value) => value.to_int(),
        None => 0,
    };
    if id == 0 {
        return ajax_die(ctx, 200, "-1");
    }
    if !can(ctx, "edit_term", &[Value::Int(id)])? {
        return ajax_die(ctx, 200, "-1");
    }
    let Some(term) = get_term(ctx, tax, id)? else {
        return ajax_die(ctx, 200, "Item not updated.");
    };
    let parent = form_text(request, "parent").map(|p| Value::String(p).to_int());
    let update = wprs_rest::TermUpdate {
        name: form_text(request, "name"),
        slug: form_text(request, "slug"),
        // $_POST['description'] = $tag->description: an unslashed value
        // that wp_update_term() unslashes again.
        description: Some(unslash(&field(&term, "description"))),
        parent,
    };
    if let Err(error) =
        wprs_rest::wp_update_term(ctx, tax.name, id, &update).map_err(term_failure)?
    {
        let message = if error.message.is_empty() {
            "Item not updated.".to_string()
        } else {
            error.message
        };
        return ajax_die(ctx, 200, &message);
    }
    let term = get_term(ctx, tax, id)?.ok_or("the updated term is missing")?;
    let level = ancestors(ctx, tax, &term)?.len() as i64;
    let excerpt = ajax_excerpt_mode(ctx)?;
    let hidden = hidden_columns(ctx, tax)?;
    // The list table's screen reads $_REQUEST['post_type'].
    let post_type = request_post_type(request).0;
    let uri = wp_get_referer(ctx, request)?.unwrap_or_default();
    let row = term_row(ctx, tax, excerpt, &hidden, &post_type, &uri, &term, level)?;
    ajax_response(ctx, 200, "text/html", row.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_accepts_encoded_search_extra_params_and_invalid_paged() {
        let get = wprs_php::functions::parse_str_lists(
            b"taxonomy=category&s=C%2B%2B+%22hello+world%22+caf%C3%A9&paged=notanumber&message=oops&utm_source=test&foo[]=bar&post_type=product",
        )
        .expect("parse query");
        let req = Request {
            get,
            post: PhpArray::new(),
        };
        let args = parse_args(&req);
        assert_eq!(args.search, "C++ \"hello world\" café".as_bytes());
        assert_eq!(args.paged, None);
        assert_eq!(args.message, 0);
        assert_eq!(
            request_post_type(&req),
            ("product".to_string(), "product".to_string())
        );
    }

    #[test]
    fn cdata_escapes_closing_sequence() {
        assert_eq!(cdata(b"a]]>b"), "<![CDATA[a]]]]><![CDATA[>b]]>");
    }
}
