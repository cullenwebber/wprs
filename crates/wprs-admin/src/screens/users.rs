//! wp-admin/users.php and WP_Users_List_Table (single site): the users
//! list with its role views, search, sorting and paging, the role-change
//! and delete flows, and the remove/reset actions' refusals.
use super::list_table::{self, Column, Sort, number};
use super::options::{Request, unslash};
use super::page::{self, Admin, esc_attr, esc_html, esc_url, lossy, option};
use super::profile::nonce_field;
use super::routes::Screen;
use super::{Result, require_unhooked};
use crate::{Ctx, login};
use wprs_feeds::Response;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::{QueryContext as _, Row};

fn field(row: &Row, name: &str) -> Vec<u8> {
    wprs_feeds::content::field(row, name)
}

fn int(bytes: &[u8]) -> i64 {
    Value::String(bytes.to_vec()).to_int()
}

fn can(ctx: &mut Ctx, cap: &str, args: &[Value]) -> Result<bool> {
    wprs_auth::capabilities::current_user_can(ctx, cap.as_bytes(), args).map_err(|e| e.to_string())
}

fn key_text(key: &Key) -> Vec<u8> {
    match key {
        Key::Int(n) => n.to_string().into_bytes(),
        Key::String(s) => s.clone(),
    }
}

/// wp_roles(): the stored roles as (role, name, capabilities), in their
/// stored order.
pub(crate) fn roles(ctx: &mut Ctx) -> Result<Vec<(String, String, PhpArray)>> {
    let p = ctx.table_prefix();
    let Value::Array(stored) = option(ctx, &format!("{p}user_roles"))? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for (role, details) in stored.iter() {
        let Value::Array(details) = details else {
            continue;
        };
        let role = lossy(&key_text(role));
        let name = match details.get(&Key::from_bytes(b"name".to_vec())) {
            Some(Value::String(name)) => lossy(name),
            Some(other) => lossy(&other.to_string_bytes()),
            None => role.clone(),
        };
        let caps = match details.get(&Key::from_bytes(b"capabilities".to_vec())) {
            Some(Value::Array(caps)) => caps.clone(),
            _ => PhpArray::new(),
        };
        out.push((role, name, caps));
    }
    Ok(out)
}

/// translate_user_role() for the default locale: the name unchanged.
fn role_name(name: &str) -> String {
    name.to_string()
}

/// get_editable_roles() without an editable_roles filter.
pub(crate) fn editable_roles(ctx: &mut Ctx) -> Result<Vec<(String, String, PhpArray)>> {
    require_unhooked(ctx, "editable_roles")?;
    roles(ctx)
}

/// wp_dropdown_roles( $selected ): the editable roles, reversed.
pub(crate) fn dropdown_roles(ctx: &mut Ctx, selected: &str) -> Result<String> {
    let mut out = String::new();
    for (role, name, _) in editable_roles(ctx)?.into_iter().rev() {
        let value = esc_attr(ctx, role.as_bytes())?;
        let name = role_name(&name);
        if role == selected {
            out.push_str(&format!(
                "\n\t<option selected='selected' value='{value}'>{name}</option>"
            ));
        } else {
            out.push_str(&format!("\n\t<option value='{value}'>{name}</option>"));
        }
    }
    Ok(out)
}

/// The user's capabilities meta (WP_User::$caps), decoded.
fn user_caps(ctx: &mut Ctx, user_id: i64) -> Result<PhpArray> {
    let p = ctx.table_prefix();
    let id = u64::try_from(user_id).map_err(|_| "negative user ID")?;
    Ok(
        match page::user_meta(ctx, id, &format!("{p}capabilities"))? {
            Some(Value::Array(caps)) => caps,
            _ => PhpArray::new(),
        },
    )
}

/// WP_User::$roles: the capability keys that name a role.
fn user_roles(
    ctx: &mut Ctx,
    user_id: i64,
    all: &[(String, String, PhpArray)],
) -> Result<Vec<String>> {
    let caps = user_caps(ctx, user_id)?;
    Ok(caps
        .iter()
        .filter(|(_, v)| v.to_bool())
        .map(|(k, _)| lossy(&key_text(k)))
        .filter(|k| all.iter().any(|(r, _, _)| r == k))
        .collect())
}

/// WP_User::$roles of a user, as role names.
pub(crate) fn user_role_names(ctx: &mut Ctx, user_id: i64) -> Result<Vec<String>> {
    let all = roles(ctx)?;
    user_roles(ctx, user_id, &all)
}

/// The display-context user field filters in wp-admin for names
/// (`user_first_name`, `user_last_name`, `user_display_name`):
/// sanitize_text_field, wp_kses_data and _wp_specialchars.
fn display_text(ctx: &mut Ctx, hook: &str, value: &[u8]) -> Result<Vec<u8>> {
    require_unhooked(ctx, hook)?;
    let e = |e: &dyn std::fmt::Debug| format!("user display filters: {e:?}");
    let value = wprs_formatting::text::sanitize_text_field(ctx, Value::String(value.to_vec()))
        .map_err(|x| e(&x))?
        .to_string_bytes();
    let value = wprs_formatting::kses::kses_context(ctx, &value, &Value::String(hook.into()))
        .map_err(|x| e(&x))?;
    wprs_formatting::escaping::specialchars(ctx, &value, &Value::Int(0), &Value::Bool(false), false)
        .map_err(|x| e(&x))
}

/// The display-context `user_email` filters in wp-admin: sanitize_email,
/// wp_kses_data.
fn display_email(ctx: &mut Ctx, value: &[u8]) -> Result<Vec<u8>> {
    require_unhooked(ctx, "user_email")?;
    let email = wprs_formatting::email::sanitize_email(ctx, value).to_string_bytes();
    wprs_formatting::kses::kses_context(ctx, &email, &Value::String(b"user_email".to_vec()))
        .map_err(|e| format!("user email display filters: {e:?}"))
}

/// PHP is_numeric() for a string.
fn is_numeric(value: &[u8]) -> bool {
    let s = String::from_utf8_lossy(value);
    let t = s.trim_start_matches([' ', '\t', '\n', '\r', '\x0B', '\x0C']);
    let t = t.trim_end_matches([' ', '\t', '\n', '\r', '\x0B', '\x0C']);
    let t = t.strip_prefix(['+', '-']).unwrap_or(t);
    let (mantissa, exponent) = match t.find(['e', 'E']) {
        Some(at) => (&t[..at], Some(&t[at + 1..])),
        None => (t, None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let mantissa_ok = match mantissa.split_once('.') {
        Some((a, b)) => {
            (digits(a) || a.is_empty())
                && (digits(b) || b.is_empty())
                && !(a.is_empty() && b.is_empty())
        }
        None => digits(mantissa),
    };
    let exponent_ok = exponent.is_none_or(|e| digits(e.strip_prefix(['+', '-']).unwrap_or(e)));
    mantissa_ok && exponent_ok
}

/// wpdb::esc_like() then esc_sql().
fn like_escape(value: &[u8]) -> String {
    let mut like = Vec::new();
    for c in value {
        if matches!(c, b'_' | b'%' | b'\\') {
            like.push(b'\\');
        }
        like.push(*c);
    }
    lossy(&wprs_db::esc_sql(&like))
}

/// The arguments the screen and its list table read from $_REQUEST/$_GET.
#[derive(Default)]
struct Args {
    search: Vec<u8>,
    role: String,
    orderby: Option<Vec<u8>>,
    order: Option<Vec<u8>>,
    get_orderby: Option<Vec<u8>>,
    get_order: Option<Vec<u8>>,
    paged: i64,
}

fn args(request: &Request) -> Result<Args> {
    let string = |name: &str| -> Option<Vec<u8>> {
        match request.request_value(name) {
            Some(Value::String(s)) => Some(s),
            _ => None,
        }
    };
    let get = |name: &str| -> Option<Vec<u8>> {
        match request.get.get(&Key::from_bytes(name.as_bytes().to_vec())) {
            Some(Value::String(s)) => Some(s.clone()),
            _ => None,
        }
    };
    // wp_unslash( trim( $_REQUEST['s'] ) ).
    let search = string("s")
        .map(|s| unslash(wprs_auth::pluggable::php_trim(&s)))
        .unwrap_or_default();
    let role = string("role").unwrap_or_default();
    let orderby = string("orderby");
    let order = string("order");
    let paged = match string("paged") {
        // absint().
        Some(p) => Value::String(p).to_int().unsigned_abs() as i64,
        None => 0,
    };
    Ok(Args {
        search,
        role: lossy(&role),
        orderby,
        order,
        get_orderby: get("orderby"),
        get_order: get("order"),
        paged,
    })
}

/// WP_User_Query::parse_orderby() for the supported fields.
fn orderby_column(orderby: &str) -> Option<&'static str> {
    Some(match orderby {
        "login" | "user_login" => "user_login",
        "nicename" | "user_nicename" => "user_nicename",
        "email" | "user_email" => "user_email",
        "url" | "user_url" => "user_url",
        "registered" | "user_registered" => "user_registered",
        "name" | "display_name" => "display_name",
        "ID" | "id" => "ID",
        _ => return None,
    })
}

/// WP_User_Query::parse_order().
fn parse_order(order: &[u8]) -> &'static str {
    if order.eq_ignore_ascii_case(b"asc") {
        "ASC"
    } else {
        "DESC"
    }
}

pub(crate) struct UsersTable {
    args: Args,
    items: Vec<Row>,
    total_items: i64,
    total_pages: i64,
    pagenum: i64,
    hidden: Vec<String>,
    roles: Vec<(String, String, PhpArray)>,
    /// get_user_setting( 'posts_list_mode' ) is 'excerpt'.
    excerpt_mode: bool,
}

/// get_user_meta( $id, $key, true ) as text.
fn meta_text(ctx: &mut Ctx, uid: u64, key: &str) -> Result<Vec<u8>> {
    Ok(match page::user_meta(ctx, uid, key)? {
        None => Vec::new(),
        Some(Value::String(s)) => s,
        Some(Value::Int(n)) => n.to_string().into_bytes(),
        Some(Value::Float(f)) => Value::Float(f).to_string_bytes(),
        Some(Value::Bool(true)) => b"1".to_vec(),
        Some(_) => Vec::new(),
    })
}

const PRIMARY: &str = "username";

fn columns() -> Vec<Column> {
    vec![
        Column {
            key: "cb",
            label: "<input type=\"checkbox\" />",
            sort: None,
        },
        Column {
            key: "username",
            label: "Username",
            sort: Some(Sort {
                orderby: "login",
                abbr: "Username",
                text: "Table ordered by Username.",
                initial: "asc",
            }),
        },
        Column {
            key: "name",
            label: "Name",
            sort: None,
        },
        Column {
            key: "email",
            label: "Email",
            sort: Some(Sort {
                orderby: "email",
                abbr: "E-mail",
                text: "Table ordered by E-mail.",
                initial: "",
            }),
        },
        Column {
            key: "role",
            label: "Role",
            sort: None,
        },
        Column {
            key: "posts",
            label: "Posts",
            sort: None,
        },
    ]
}

/// wp_get_users_with_no_role().
fn users_with_no_role(ctx: &mut Ctx, roles: &[(String, String, PhpArray)]) -> Result<Vec<i64>> {
    let p = ctx.table_prefix();
    let regex: String = roles
        .iter()
        .map(|(r, _, _)| r.as_str())
        .collect::<Vec<_>>()
        .join("|")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '|' | '-'))
        .collect();
    let sql = if regex.is_empty() {
        format!("SELECT user_id FROM {p}usermeta WHERE meta_key = '{p}capabilities'")
    } else {
        format!(
            "SELECT user_id FROM {p}usermeta WHERE meta_key = '{p}capabilities' AND meta_value NOT REGEXP '{regex}'"
        )
    };
    let ids = ctx.query_column(&sql).map_err(|e| e.to_string())?;
    Ok(ids.iter().map(|id| int(id)).collect())
}

/// prepare_items(): WP_User_Query for the page of users.
fn query_users(
    ctx: &mut Ctx,
    args: &Args,
    per_page: i64,
    pagenum: i64,
    roles: &[(String, String, PhpArray)],
) -> Result<(Vec<Row>, i64)> {
    for hook in [
        "users_list_table_query_args",
        "pre_get_users",
        "pre_user_query",
        "users_pre_query",
        "found_users_query",
        "user_search_columns",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let p = ctx.table_prefix();
    let users = format!("{p}users");
    let mut from = format!("FROM {users}");
    let mut wheres = String::from("WHERE 1=1");
    let mut include = Vec::new();
    if args.role == "none" {
        include = users_with_no_role(ctx, roles)?;
    } else if !args.role.is_empty() {
        // The role meta query: capabilities LIKE '%"role"%'.
        let roles: Vec<&str> = args.role.split(',').map(str::trim).collect();
        let mut seen: Vec<&str> = Vec::new();
        for role in roles {
            if !seen.contains(&role) {
                seen.push(role);
            }
        }
        // WP_Meta_Query joins clauses connected by AND separately: the first
        // on {p}usermeta, the rest on mt1, mt2, ... Users must match each role.
        let mut clauses = Vec::new();
        for (i, role) in seen.iter().enumerate() {
            let alias = if i == 0 {
                format!("{p}usermeta")
            } else {
                format!("mt{i}")
            };
            let table = if i == 0 {
                alias.clone()
            } else {
                format!("{p}usermeta AS {alias}")
            };
            from.push_str(&format!(
                " INNER JOIN {table} ON ( {users}.ID = {alias}.user_id )"
            ));
            let like = like_escape(format!("\"{role}\"").as_bytes());
            clauses.push(format!(
                "( {alias}.meta_key = '{p}capabilities' AND {alias}.meta_value LIKE '%{like}%' )"
            ));
        }
        if clauses.len() == 1 {
            wheres.push_str(&format!(" AND {}", clauses[0]));
        } else {
            wheres.push_str(&format!(" AND ( {} )", clauses.join(" AND ")));
        }
    }
    // The search, wrapped in '*' wildcards by the list table.
    if !args.search.is_empty() {
        let wrapped = [b"*".as_slice(), &args.search, b"*"].concat();
        let trimmed = wprs_auth::pluggable::php_trim(&wrapped).to_vec();
        if !trimmed.is_empty() {
            let start = trimmed
                .iter()
                .position(|c| *c != b'*')
                .unwrap_or(trimmed.len());
            let end = trimmed
                .iter()
                .rposition(|c| *c != b'*')
                .map_or(start, |e| e + 1);
            let leading = start > 0;
            let trailing = end < trimmed.len();
            let search = if leading || trailing {
                trimmed[start..end].to_vec()
            } else {
                trimmed.clone()
            };
            let columns: &[&str] = if search.contains(&b'@') {
                &["user_email"]
            } else if is_numeric(&search) {
                &["user_login", "ID"]
            } else if search.starts_with(b"http://") || search.starts_with(b"https://") {
                &["user_url"]
            } else {
                &[
                    "user_login",
                    "user_url",
                    "user_email",
                    "user_nicename",
                    "display_name",
                ]
            };
            let like = format!(
                "{}{}{}",
                if leading { "%" } else { "" },
                like_escape(&search),
                if trailing { "%" } else { "" }
            );
            let exact = lossy(&wprs_db::esc_sql(&search));
            let clauses: Vec<String> = columns
                .iter()
                .map(|c| {
                    if *c == "ID" {
                        format!("{c} = '{exact}'")
                    } else {
                        format!("{c} LIKE '{like}'")
                    }
                })
                .collect();
            wheres.push_str(&format!(" AND ({})", clauses.join(" OR ")));
        }
    }
    if !include.is_empty() {
        let mut ids: Vec<i64> = Vec::new();
        for id in include {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        let ids: Vec<String> = ids.iter().map(i64::to_string).collect();
        wheres.push_str(&format!(" AND {users}.ID IN ({})", ids.join(",")));
    }
    // Sorting.
    let order = match &args.order {
        Some(o) => parse_order(&o.to_ascii_uppercase()),
        None => "ASC",
    };
    let mut orderby_array = Vec::new();
    if let Some(orderby) = args.orderby.as_ref().filter(|o| !o.is_empty()) {
        for part in lossy(orderby).split([',', ' ', '\t', '\n', '\r']) {
            if part.is_empty() || part == "0" {
                continue;
            }
            if part == "post_count" {
                // The LEFT OUTER JOIN on published posts per author
                // (get_posts_by_author_sql( 'post' )).
                if orderby_array
                    .iter()
                    .any(|o: &String| o.starts_with("post_count "))
                {
                    continue;
                }
                require_unhooked(ctx, "pub_priv_sql_capability")?;
                let status = if can(ctx, "read_private_posts", &[])? {
                    "post_status = 'publish' OR post_status = 'private'"
                } else {
                    "post_status = 'publish'"
                };
                from.push_str(&format!(
                    " LEFT OUTER JOIN (SELECT post_author, COUNT(*) as post_count FROM {p}posts WHERE ( post_type = 'post' AND ( {status} ) ) GROUP BY post_author) p ON ({users}.ID = p.post_author)"
                ));
                orderby_array.push(format!("post_count {order}"));
            } else if let Some(column) = orderby_column(part) {
                orderby_array.push(format!("{column} {order}"));
            }
        }
    }
    if orderby_array.is_empty() {
        orderby_array.push(format!("user_login {order}"));
    }
    let offset = (pagenum - 1) * per_page;
    let ids = ctx
        .query_column(&format!(
            "SELECT {users}.ID {from} {wheres} ORDER BY {} LIMIT {offset}, {per_page}",
            orderby_array.join(", ")
        ))
        .map_err(|e| e.to_string())?;
    let total = ctx
        .query_column(&format!("SELECT COUNT(*) {from} {wheres}"))
        .map_err(|e| e.to_string())?
        .first()
        .map_or(0, |n| int(n));
    let mut items = Vec::new();
    if !ids.is_empty() {
        let joined: Vec<String> = ids.iter().map(|id| int(id).to_string()).collect();
        let rows = ctx
            .query_rows(&format!(
                "SELECT * FROM {users} WHERE ID IN ({})",
                joined.join(",")
            ))
            .map_err(|e| e.to_string())?;
        for id in &ids {
            let id = int(id);
            if let Some(row) = rows.iter().find(|r| int(&field(r, "ID")) == id) {
                items.push(row.clone());
            }
        }
    }
    Ok((items, total))
}

/// count_users(): total users and per-role counts ('none' last).
fn count_users(
    ctx: &mut Ctx,
    roles: &[(String, String, PhpArray)],
) -> Result<(i64, Vec<(String, i64)>)> {
    require_unhooked(ctx, "pre_count_users")?;
    let p = ctx.table_prefix();
    let rows = ctx
        .query_column(&format!(
            "SELECT meta_value FROM {p}usermeta INNER JOIN {p}users ON user_id = ID WHERE meta_key = '{p}capabilities'"
        ))
        .map_err(|e| e.to_string())?;
    let total = rows.len() as i64;
    let mut counts: Vec<(String, i64)> = Vec::new();
    let decoded: Vec<Value> = rows
        .iter()
        .map(|v| wprs_php::storage::decode_stored(v))
        .collect();
    for (role, _, _) in roles {
        // COUNT(NULLIF(meta_value LIKE '%"role"%', false)): the serialized
        // array holds the role as a key or a string value.
        let count = decoded
            .iter()
            .filter(|caps| match caps {
                Value::Array(caps) => caps.iter().any(|(k, v)| {
                    key_text(k) == role.as_bytes()
                        || matches!(v, Value::String(s) if s == role.as_bytes())
                }),
                _ => false,
            })
            .count() as i64;
        if count > 0 {
            counts.push((role.clone(), count));
        }
    }
    // COUNT(NULLIF(meta_value = 'a:0:{}', false)).
    let none = decoded
        .iter()
        .filter(|caps| matches!(caps, Value::Array(c) if c.is_empty()))
        .count() as i64;
    counts.push(("none".into(), none));
    Ok((total, counts))
}

/// count_many_users_posts( $ids ): published posts, and private ones when
/// the current user can read them.
fn count_posts(ctx: &mut Ctx, ids: &[i64]) -> Result<Vec<(i64, i64)>> {
    require_unhooked(ctx, "pre_count_many_users_posts")?;
    require_unhooked(ctx, "pub_priv_sql_capability")?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let p = ctx.table_prefix();
    let status = if can(ctx, "read_private_posts", &[])? {
        "(post_status = 'publish' OR post_status = 'private')"
    } else {
        "(post_status = 'publish')"
    };
    let list: Vec<String> = ids.iter().map(i64::to_string).collect();
    let rows = ctx
        .query_rows(&format!(
            "SELECT post_author, COUNT(*) AS n FROM {p}posts WHERE (post_type = 'post' AND {status}) AND post_author IN ({}) GROUP BY post_author",
            list.join(",")
        ))
        .map_err(|e| e.to_string())?;
    Ok(rows
        .iter()
        .map(|r| (int(&field(r, "post_author")), int(&field(r, "n"))))
        .collect())
}

fn help(ctx: &mut Ctx, admin: &mut Admin) -> Result<()> {
    admin.screen.add_help((
        "overview".into(),
        "Overview".into(),
        "<p>This screen lists all the existing users for your site. Each user has one of five defined roles as set by the site admin: Site Administrator, Editor, Author, Contributor, or Subscriber. Users with roles other than Administrator will see fewer options in the dashboard navigation when they are logged in, based on their role.</p><p>To add a new user for your site, click the Add User button at the top of the screen or Add User in the Users menu section.</p>".into(),
    ));
    admin.screen.add_help((
        "screen-content".into(),
        "Screen Content".into(),
        "<p>You can customize the display of this screen in a number of ways:</p><ul><li>You can hide/display columns based on your needs and decide how many users to list per screen using the Screen Options tab.</li><li>You can filter the list of users by User Role using the text links above the users list to show All, Administrator, Editor, Author, Contributor, or Subscriber. The default view is to show all users. Unused User Roles are not listed.</li><li>You can view all posts made by a user by clicking on the number under the Posts column.</li></ul>".into(),
    ));
    let mut actions = String::from(
        "<p>Hovering over a row in the users list will display action links that allow you to manage users. You can perform the following actions:</p><ul><li><strong>Edit</strong> takes you to the editable profile screen for that user. You can also reach that screen by clicking on the username.</li><li><strong>Delete</strong> brings you to the Delete Users screen for confirmation, where you can permanently remove a user from your site and delete their content. You can also delete multiple users at once by using bulk actions.</li><li><strong>View</strong> takes you to a public author archive which lists all the posts published by the user.</li>",
    );
    if admin.can(ctx, "edit_users")? {
        actions.push_str("<li><strong>Send password reset</strong> sends the user an email with a link to set a new password.</li>");
    }
    actions.push_str("</ul>");
    admin
        .screen
        .add_help(("action-links".into(), "Available Actions".into(), actions));
    admin.screen.set_help_sidebar("<p><strong>For more information:</strong></p><p><a href=\"https://wprs.dev/\">Documentation on Managing Users</a></p><p><a href=\"https://wprs.dev/\">Descriptions of Roles and Capabilities</a></p><p><a href=\"https://wprs.dev/\">Support forums</a></p>".into());
    Ok(())
}

/// The screens this module serves.
pub(crate) const SCREENS: &[Screen] = &[Screen::get_post("users.php", |ctx, _, query| {
    serve(ctx, query)
})];

/// users.php.
pub(crate) fn serve(ctx: &mut Ctx, query: &str) -> Result<Response> {
    let request = Request::parse_with_lists(
        ctx,
        query,
        &[
            "users",
            "delete_option",
            "reassign_user",
            "_wp_http_referer",
        ],
    )?;
    let mut admin = match super::screens::bootstrap(ctx, "users.php", "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    if !admin.can(ctx, "list_users")? {
        return super::terms::permission_die(
            ctx,
            &admin,
            "Sorry, you are not allowed to list users.",
        );
    }
    for hook in [
        "manage_users_columns",
        "manage_users_sortable_columns",
        "manage_users_custom_column",
        "views_users",
        "bulk_actions-users",
        "user_row_actions",
        "get_role_list",
        "list_table_primary_column",
        "restrict_manage_users",
        "manage_users_extra_tablenav",
        "allow_password_reset",
        "get_edit_user_link",
        "edit_profile_url",
        "author_link",
        "wp_is_large_user_count",
        "user_login",
        "handle_bulk_actions-users",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let args = args(&request)?;
    // get_pagenum() before the pagination arguments.
    let pagenum = args.paged.max(1);
    admin.title = "Users".into();
    admin.parent_file = "users.php".into();
    help(ctx, &mut admin)?;
    // $_REQUEST is empty: the referer field holds the request URI.
    let request_empty = request.get.is_empty() && request.post.is_empty();
    let referer_field = if request_empty {
        let uri = ctx.request_uri.clone();
        Some(format!(
            "<input type=\"hidden\" name=\"wp_http_referer\" value=\"{}\" />",
            esc_attr(ctx, &uri)?
        ))
    } else {
        None
    };
    // elseif ( isset( $_REQUEST['wp_http_referer'] ) ): the redirect target
    // is the referer with its transient arguments removed, echoed back in the
    // forms' hidden field.
    let mut referer_field = referer_field.unwrap_or_default();
    let redirect: Vec<u8> = match request.request_value("wp_http_referer") {
        Some(Value::String(r)) if !request_empty => {
            let cleaned = super::terms::remove_args(
                ctx,
                &["wp_http_referer", "updated", "delete_count"],
                &r,
            )?;
            let fallback = login::admin_url(ctx, "users.php", "admin")?;
            let safe = crate::login_post::safe_redirect(ctx, &cleaned, &fallback)?;
            referer_field = format!(
                "<input type=\"hidden\" name=\"wp_http_referer\" value=\"{}\" />",
                esc_attr(ctx, &safe)?
            );
            safe
        }
        _ => b"users.php".to_vec(),
    };
    // The list table's screen options print on every branch.
    let per_page = list_table::items_per_page(ctx, "users_per_page")?;
    let hidden = list_table::hidden_columns(ctx, "users", PRIMARY)?;
    admin.screen.options = Some(list_table::screen_options(
        &columns(),
        &hidden,
        PRIMARY,
        "users_per_page",
        per_page,
    ));
    // current_action().
    let action_value = |name: &str| match request.request_value(name) {
        Some(Value::String(s)) if s != b"-1" => Some(lossy(&s)),
        _ => None,
    };
    // WP_Users_List_Table::current_action(): changeit/changeit2 means promote;
    // otherwise a non-empty filter_action cancels it, and only `action`
    // counts (not action2).
    let filtering = request
        .request_value("filter_action")
        .is_some_and(|v| v.to_bool());
    let action = if request.request_value("changeit").is_some()
        || request.request_value("changeit2").is_some()
    {
        Some("promote".to_string())
    } else if filtering {
        None
    } else {
        action_value("action")
    };
    match action.as_deref() {
        Some("promote") => return promote(ctx, &mut admin, &request, &redirect),
        Some("dodelete") => return dodelete(ctx, &mut admin, &request, &redirect),
        Some("resetpassword") => return resetpassword(ctx, &mut admin, &request, &redirect),
        Some("delete") => {
            return delete_screen(ctx, &mut admin, &request, &redirect, &referer_field);
        }
        Some("doremove") => {
            if let Some(response) = super::terms::check_admin_referer(
                ctx,
                &admin,
                &request,
                "remove-users",
                "_wpnonce",
            )? {
                return Ok(response);
            }
            return super::screens::die(ctx, &admin, "You cannot remove users.", None, 400);
        }
        Some("remove") => {
            if let Some(response) =
                super::terms::check_admin_referer(ctx, &admin, &request, "bulk-users", "_wpnonce")?
            {
                return Ok(response);
            }
            return super::screens::die(ctx, &admin, "You cannot remove users.", None, 400);
        }
        _ => {}
    }
    // The default branch.
    // ! empty( $_GET['_wp_http_referer'] ): a non-empty array counts too.
    if request
        .get
        .get(&Key::from_bytes(b"_wp_http_referer".to_vec()))
        .is_some_and(Value::to_bool)
    {
        let uri = ctx.request_uri.clone();
        let location = super::terms::remove_args(ctx, &["_wp_http_referer", "_wpnonce"], &uri)?;
        let headers = page::response_headers(ctx, &admin)?;
        return login::redirect(ctx, headers, location, 302);
    }
    if action.is_some() && users_requested(&request) {
        // $sendback = wp_get_referer(); wp_safe_redirect( $sendback ).
        let sendback = super::terms::wp_get_referer(ctx, &request)?.unwrap_or_default();
        let admin_url = login::admin_url(ctx, "", "admin")?;
        let location = crate::login_post::safe_redirect(ctx, &sendback, &admin_url)?;
        if location.is_empty() {
            // wp_redirect() returns false for an empty location and the
            // script exits: the admin headers and an empty page.
            let headers = page::response_headers(ctx, &admin)?;
            return Ok(Response {
                status: 200,
                headers,
                body: Vec::new(),
            });
        }
        return redirect_to(ctx, &admin, location);
    }
    let roles = roles(ctx)?;
    let (items, total_items) = query_users(ctx, &args, per_page, pagenum, &roles)?;
    let total_pages = if per_page > 0 {
        (total_items + per_page - 1) / per_page
    } else {
        0
    };
    if total_pages > 0 && args.paged > total_pages {
        let uri = ctx.request_uri.clone();
        let location = super::terms::add_args(ctx, &[("paged", Value::Int(total_pages))], &uri)?;
        let headers = page::response_headers(ctx, &admin)?;
        return login::redirect(ctx, headers, location, 302);
    }
    let pagenum = if total_pages > 0 {
        pagenum.min(total_pages)
    } else {
        pagenum
    };
    let table = UsersTable {
        args,
        items,
        total_items,
        total_pages,
        pagenum,
        hidden,
        roles,
        excerpt_mode: false,
    };
    let menu_html = super::menu::output(ctx, &mut admin)?;
    let mut body = page::header(ctx, &mut admin, &menu_html)?;
    let mut table = table;
    table.excerpt_mode = page::parse_user_settings(&admin.user_settings)
        .get("posts_list_mode")
        .is_some_and(|m| m == "excerpt");
    let content = render(ctx, &mut admin, &request, &table)?;
    body.extend(content.into_bytes());
    body.extend(page::footer(ctx, &mut admin)?);
    let headers = page::response_headers(ctx, &admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}

fn users_requested(request: &Request) -> bool {
    match request.request_value("users") {
        None => false,
        Some(Value::String(s)) => !s.is_empty() && s != b"0",
        Some(Value::Array(a)) => !a.is_empty(),
        Some(_) => true,
    }
}

/// array_map( 'intval', (array) $_REQUEST['users'] ).
fn requested_ids(request: &Request, name: &str) -> Vec<i64> {
    match request.request_value(name) {
        None => Vec::new(),
        Some(Value::Array(items)) => items.iter().map(|(_, v)| v.to_int()).collect(),
        Some(value) => vec![value.to_int()],
    }
}

/// A user row (get_userdata()).
fn user_row(ctx: &mut Ctx, id: i64) -> Result<Option<Row>> {
    if id <= 0 {
        return Ok(None);
    }
    let p = ctx.table_prefix();
    Ok(ctx
        .query_rows(&format!("SELECT * FROM {p}users WHERE ID = {id} LIMIT 1"))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next())
}

fn redirect_to(ctx: &mut Ctx, admin: &Admin, location: Vec<u8>) -> Result<Response> {
    let headers = page::response_headers(ctx, admin)?;
    login::redirect(ctx, headers, location, 302)
}

/// The `promote` action: the bulk role change.
fn promote(
    ctx: &mut Ctx,
    admin: &mut Admin,
    request: &Request,
    redirect: &[u8],
) -> Result<Response> {
    if let Some(response) =
        super::terms::check_admin_referer(ctx, admin, request, "bulk-users", "_wpnonce")?
    {
        return Ok(response);
    }
    if !admin.can(ctx, "promote_users")? {
        return super::screens::die(
            ctx,
            admin,
            "Sorry, you are not allowed to edit this user.",
            None,
            403,
        );
    }
    if !users_requested(request) {
        return redirect_to(ctx, admin, redirect.to_vec());
    }
    let role = match request.request_value("new_role") {
        Some(Value::String(role)) if !role.is_empty() && role != b"0" => lossy(&role),
        _ => match request.request_value("new_role2") {
            Some(Value::String(role)) if !role.is_empty() && role != b"0" => lossy(&role),
            _ => String::new(),
        },
    };
    if role.is_empty() {
        return redirect_to(ctx, admin, redirect.to_vec());
    }
    let editable = editable_roles(ctx)?;
    let valid = role == "none" || editable.iter().any(|(r, _, _)| *r == role);
    if !valid {
        return super::screens::die(
            ctx,
            admin,
            "Sorry, you are not allowed to give users that role.",
            None,
            403,
        );
    }
    let role = if role == "none" { String::new() } else { role };
    let ids = requested_ids(request, "users");
    let mut update = "promote";
    let current = i64::try_from(admin.user_id).map_err(|_| "user IDs past i64")?;
    let mut changes = Vec::new();
    for id in ids {
        if !can(ctx, "promote_user", &[Value::Int(id)])? {
            return super::screens::die(
                ctx,
                admin,
                "Sorry, you are not allowed to edit this user.",
                None,
                403,
            );
        }
        if id == current {
            if role.is_empty() {
                return super::screens::die(
                    ctx,
                    admin,
                    "Sorry, you cannot remove your own role.",
                    None,
                    403,
                );
            }
            let promotes =
                editable
                    .iter()
                    .find(|(r, _, _)| *r == role)
                    .is_some_and(|(_, _, caps)| {
                        caps.get(&Key::from_bytes(b"promote_users".to_vec()))
                            .is_some_and(Value::to_bool)
                    });
            if !promotes {
                update = "err_admin_role";
            }
            continue;
        }
        if user_row(ctx, id)?.is_none() {
            continue;
        }
        changes.push(id);
    }
    for hook in [
        "add_user_role",
        "remove_user_role",
        "set_user_role",
        "update_user_meta",
        "updated_user_meta",
        "added_user_meta",
        "add_user_meta",
        "update_user_metadata",
        "add_user_metadata",
    ] {
        require_unhooked(ctx, hook)?;
    }
    for id in changes {
        wprs_model::user::set_role(
            ctx,
            u64::try_from(id).map_err(|_| "negative user ID")?,
            role.as_bytes(),
        )
        .map_err(|e| e.to_string())?;
    }
    let location =
        super::terms::add_args(ctx, &[("update", Value::String(update.into()))], redirect)?;
    redirect_to(ctx, admin, location)
}

/// The `dodelete` action: delete the confirmed users.
fn dodelete(
    ctx: &mut Ctx,
    admin: &mut Admin,
    request: &Request,
    redirect: &[u8],
) -> Result<Response> {
    if let Some(response) =
        super::terms::check_admin_referer(ctx, admin, request, "delete-users", "_wpnonce")?
    {
        return Ok(response);
    }
    if !users_requested(request) {
        return redirect_to(ctx, admin, redirect.to_vec());
    }
    let ids = requested_ids(request, "users");
    let options = match request.request_value("delete_option") {
        Some(Value::Array(options)) => options,
        _ => PhpArray::new(),
    };
    if options.is_empty() {
        // self_admin_url( 'users.php?action=delete&users[]=…&error=true' ),
        // with a bulk-users nonce.
        let list: Vec<String> = ids.iter().map(i64::to_string).collect();
        let path = format!(
            "users.php?action=delete&users[]={}&error=true",
            list.join("&users[]=")
        );
        let url = login::admin_url(ctx, &path, "admin")?;
        let nonce = page::nonce(ctx, "bulk-users")?;
        let url = super::terms::add_args(
            ctx,
            &[("_wpnonce", Value::String(nonce.into_bytes()))],
            &url,
        )?;
        // wp_nonce_url()'s esc_html(), then str_replace( '&amp;', '&' ).
        let url = esc_html(ctx, &url)?.replace("&amp;", "&");
        return redirect_to(ctx, admin, url.into_bytes());
    }
    if !admin.can(ctx, "delete_users")? {
        return super::screens::die(
            ctx,
            admin,
            "Sorry, you are not allowed to delete users.",
            None,
            403,
        );
    }
    let reassign = match request.request_value("reassign_user") {
        Some(Value::Array(r)) => r,
        _ => PhpArray::new(),
    };
    let current = i64::try_from(admin.user_id).map_err(|_| "user IDs past i64")?;
    let mut update = "del";
    let mut delete_count = 0;
    let mut deletions: Vec<(i64, Option<i64>)> = Vec::new();
    for id in ids {
        if !can(ctx, "delete_user", &[Value::Int(id)])? {
            return super::screens::die(
                ctx,
                admin,
                "Sorry, you are not allowed to delete that user.",
                None,
                403,
            );
        }
        if id == current {
            update = "err_admin_del";
            continue;
        }
        let option = match options.get(&Key::Int(id)) {
            Some(Value::String(o)) => o.clone(),
            _ => continue,
        };
        let target = reassign.get(&Key::Int(id)).cloned();
        let empty_target = match &target {
            Some(Value::String(s)) => s.is_empty() || s == b"0",
            _ => true,
        };
        if option == b"reassign" && empty_target {
            update = "err_missing_reassign";
            continue;
        }
        match option.as_slice() {
            b"delete" => deletions.push((id, None)),
            b"reassign" => deletions.push((id, target.map(|t| t.to_int()))),
            _ => {}
        }
        delete_count += 1;
    }
    for (id, reassign) in deletions {
        if user_row(ctx, id)?.is_none() {
            // wp_delete_user() returns false for a missing user.
            continue;
        }
        delete_user(ctx, id, reassign)?;
    }
    let location = super::terms::add_args(
        ctx,
        &[
            ("delete_count", Value::Int(delete_count)),
            ("update", Value::String(update.into())),
        ],
        redirect,
    )?;
    redirect_to(ctx, admin, location)
}

/// The `resetpassword` action: retrieve_password() for each requested user
/// but the current one (err_admin_reset is set and then overwritten).
fn resetpassword(
    ctx: &mut Ctx,
    admin: &mut Admin,
    request: &Request,
    redirect: &[u8],
) -> Result<Response> {
    if let Some(response) =
        super::terms::check_admin_referer(ctx, admin, request, "bulk-users", "_wpnonce")?
    {
        return Ok(response);
    }
    if !users_requested(request) {
        return redirect_to(ctx, admin, redirect.to_vec());
    }
    let current = i64::try_from(admin.user_id).map_err(|_| "user IDs past i64")?;
    let ids = requested_ids(request, "users");
    for id in &ids {
        if !can(ctx, "edit_user", &[Value::Int(*id)])? {
            return super::screens::die(
                ctx,
                admin,
                "Sorry, you are not allowed to edit this user.",
                None,
                403,
            );
        }
    }
    let mut reset_count = 0;
    for id in ids {
        if id == current {
            continue;
        }
        // get_userdata( $id )->user_login.
        let p = ctx.table_prefix();
        let login = ctx
            .query_column(&format!(
                "SELECT user_login FROM {p}users WHERE ID = {id} LIMIT 1"
            ))
            .map_err(|e| e.to_string())?
            .into_iter()
            .next();
        let Some(login) = login else {
            continue;
        };
        if crate::login::retrieve_password(ctx, &login)? {
            reset_count += 1;
        }
    }
    let location = super::terms::add_args(
        ctx,
        &[
            ("reset_count", Value::Int(reset_count)),
            ("update", Value::String(b"resetpassword".to_vec())),
        ],
        redirect,
    )?;
    redirect_to(ctx, admin, location)
}

/// wp_dropdown_users() for the reassignment select: every user but the
/// excluded ones, by display name, shown as "Name (login)".
fn dropdown_users(ctx: &mut Ctx, name: &str, id: &str, exclude: &[i64]) -> Result<String> {
    for hook in ["wp_dropdown_users_args", "wp_dropdown_users"] {
        require_unhooked(ctx, hook)?;
    }
    let p = ctx.table_prefix();
    let mut sql = format!("SELECT ID, user_login, display_name FROM {p}users WHERE 1=1");
    if !exclude.is_empty() {
        let mut ids: Vec<i64> = Vec::new();
        for id in exclude {
            let id = id.abs();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        let ids: Vec<String> = ids.iter().map(i64::to_string).collect();
        sql.push_str(&format!(" AND {p}users.ID NOT IN ({})", ids.join(",")));
    }
    sql.push_str(" ORDER BY display_name ASC");
    let users = ctx.query_rows(&sql).map_err(|e| e.to_string())?;
    if users.is_empty() {
        return Ok(String::new());
    }
    let name = esc_attr(ctx, name.as_bytes())?;
    let id = esc_attr(ctx, id.as_bytes())?;
    let mut out = format!(
        "<select name='{name}' id='{id}' class=''>\n\t<option value=''>Select a user</option>\n"
    );
    for user in users {
        let display = [
            field(&user, "display_name"),
            b" (".to_vec(),
            field(&user, "user_login"),
            b")".to_vec(),
        ]
        .concat();
        out.push_str(&format!(
            "\t<option value='{}'>{}</option>\n",
            int(&field(&user, "ID")),
            esc_html(ctx, &display)?
        ));
    }
    out.push_str("</select>");
    Ok(out)
}

/// The `delete` action: the Delete Users confirmation screen.
fn delete_screen(
    ctx: &mut Ctx,
    admin: &mut Admin,
    request: &Request,
    redirect: &[u8],
    referer_field: &str,
) -> Result<Response> {
    if let Some(response) =
        super::terms::check_admin_referer(ctx, admin, request, "bulk-users", "_wpnonce")?
    {
        return Ok(response);
    }
    if !admin.can(ctx, "delete_users")? {
        return super::screens::die(
            ctx,
            admin,
            "Sorry, you are not allowed to delete users.",
            None,
            403,
        );
    }
    let single = match request.request_value("user") {
        Some(Value::String(s)) if !s.is_empty() && s != b"0" => Some(Value::String(s).to_int()),
        _ => None,
    };
    if !users_requested(request) && single.is_none() {
        return redirect_to(ctx, admin, redirect.to_vec());
    }
    for hook in ["users_have_additional_content", "delete_user_form"] {
        require_unhooked(ctx, hook)?;
    }
    let all_ids = if users_requested(request) {
        requested_ids(request, "users")
    } else {
        vec![single.unwrap_or(0)]
    };
    let current = i64::try_from(admin.user_id).map_err(|_| "user IDs past i64")?;
    let user_ids: Vec<i64> = all_ids
        .iter()
        .copied()
        .filter(|id| *id != current)
        .collect();
    let menu_html = super::menu::output(ctx, &mut *admin)?;
    let mut body = page::header(ctx, admin, &menu_html)?;
    let nonce = nonce_field(ctx, "delete-users", "_wpnonce")?;
    let mut out = format!(
        "\t\t<form method=\"post\" name=\"updateusers\" id=\"updateusers\" class=\"delete-and-reassign-users-form\">\n\t\t{nonce}\t\t{referer_field}\n\t\t<div class=\"wrap\">\n\t\t<h1>Delete Users</h1>\n\n\t\t"
    );
    if request.request_value("error").is_some() {
        out.push_str("<div class=\"notice error\"><p><strong>Error:</strong> Please select an option.</p></div>");
    }
    out.push_str("\n\t\t");
    if all_ids.len() == 1 {
        out.push_str("\t\t\t<p>You have specified this user for deletion:</p>\n\t\t");
    } else {
        out.push_str("\t\t\t<p>You have specified these users for deletion:</p>\n\t\t");
    }
    out.push_str("\n\t\t<ul>\n\t\t");
    let mut go_delete = 0;
    let p = ctx.table_prefix();
    for id in &all_ids {
        let Some(user) = user_row(ctx, *id)? else {
            continue;
        };
        let login_text = esc_html(ctx, &field(&user, "user_login"))?;
        if *id == current {
            out.push_str(&format!(
                "<li>ID #{id}: {login_text} <strong>The current user will not be deleted.</strong></li>\n"
            ));
            continue;
        }
        out.push_str(&format!(
            "<li><input type=\"hidden\" name=\"users[]\" value=\"{}\" />",
            esc_attr(ctx, id.to_string().as_bytes())?
        ));
        let has_posts = !ctx
            .query_column(&format!(
                "SELECT ID FROM {p}posts\n\t\t\t\t\t\t\tWHERE post_author = {id}\n\t\t\t\t\t\t\tLIMIT 1"
            ))
            .map_err(|e| e.to_string())?
            .is_empty();
        let has_content = has_posts
            || !ctx
                .query_column(&format!(
                    "SELECT link_id FROM {p}links WHERE link_owner = {id} LIMIT 1"
                ))
                .map_err(|e| e.to_string())?
                .is_empty();
        let attr = esc_attr(ctx, id.to_string().as_bytes())?;
        if !has_content {
            out.push_str(&format!("\t\t\t\t\t<input type=\"hidden\" name=\"delete_option[{attr}]\" value=\"delete\" required />\n\t\t\t\t\t<p>\n\t\t\t\t\t<strong>{login_text}</strong> (ID #{id}): This user does not have any content.\t\t\t\t\t</p>\n\t\t\t\t\t"));
        } else {
            let dropdown = dropdown_users(
                ctx,
                &format!("reassign_user[{id}]"),
                &format!("reassign_user_{id}"),
                &user_ids,
            )?;
            out.push_str(&format!("\t\t\t\t\t<fieldset>\n\t\t\t\t\t<legend>\n\t\t\t\t\t<strong>{login_text}</strong> (ID #{id}): What should be done with the content owned by this user?\t\t\t\t\t</legend>\n\n\t\t\t\t\t<ul>\n\t\t\t\t\t\t<li>\n\t\t\t\t\t\t\t<input type=\"radio\" id=\"delete_option_{attr}\" name=\"delete_option[{attr}]\" value=\"delete\" required />\n\t\t\t\t\t\t\t<label for=\"delete_option_{attr}\">Delete all content.</label>\n\t\t\t\t\t\t</li>\n\t\t\t\t\t\t<li>\n\t\t\t\t\t\t\t<input type=\"radio\" id=\"reassign_option_{attr}\" name=\"delete_option[{attr}]\" value=\"reassign\" required />\n\t\t\t\t\t\t\t<label for=\"reassign_option_{attr}\">Attribute all content to another user.</label>\n\n\t\t\t\t\t\t\t<label for=\"reassign_user_{attr}\" class=\"screen-reader-text\">Select a user to attribute the content to.</label>\n\t\t\t\t\t\t\t{dropdown}\t\t\t\t\t\t</li>\n\t\t\t\t\t</ul>\n\t\t\t\t\t</fieldset>\n\t\t\t\t\t"));
        }
        out.push_str("</li>\n");
        go_delete += 1;
    }
    out.push_str("\t\t</ul>\n\n\t\t");
    if go_delete > 0 {
        out.push_str("\t\t\t<input type=\"hidden\" name=\"action\" value=\"dodelete\" />\n\t\t\t<p class=\"submit\"><input type=\"submit\" name=\"submit\" id=\"submit\" class=\"button button-primary\" value=\"Confirm Deletion\"  /></p>\n\t\t");
    } else {
        out.push_str("\n\t\t\t<p>There are no valid users selected for deletion.</p>\n\n\t\t");
    }
    out.push_str("\t\t</div><!-- .wrap -->\n\t\t</form><!-- #updateusers -->\n\t\t");
    body.extend(out.into_bytes());
    body.extend(page::footer(ctx, admin)?);
    let headers = page::response_headers(ctx, admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}

/// wp_get_admin_notice( $message, id 'message', classes, dismissible ).
fn notice(message: &str, class: &str) -> String {
    format!("<div id=\"message\" class=\"notice is-dismissible {class}\"><p>{message}</p></div>")
}

/// The update messages of the default branch.
fn messages(ctx: &mut Ctx, request: &Request) -> Result<String> {
    let get = |name: &str| {
        request
            .get
            .get(&Key::from_bytes(name.as_bytes().to_vec()))
            .cloned()
    };
    let Some(update) = get("update") else {
        return Ok(String::new());
    };
    let Value::String(update) = update else {
        return Ok(String::new());
    };
    let delete_count = get("delete_count").map_or(0, |v| v.to_int());
    let mut out = Vec::new();
    match update.as_slice() {
        b"del" | b"del_many" => {
            let message = if delete_count == 1 {
                "User deleted.".to_string()
            } else {
                format!("{} users deleted.", number(delete_count))
            };
            out.push(notice(&message, "updated"));
        }
        b"add" => {
            let mut message = String::from("New user created.");
            if let Some(id) = get("id").filter(Value::to_bool)
                && let Value::String(raw) = &id
                && can(ctx, "edit_user", std::slice::from_ref(&id))?
            {
                // self_admin_url( 'user-edit.php?user_id=' . $user_id ).
                let path = format!("user-edit.php?user_id={}", lossy(raw));
                let base = login::admin_url(ctx, &path, "admin")?;
                let uri = ctx.request_uri.clone();
                let encoded = wprs_formatting::query_arg::urlencode(&uri);
                let link = super::terms::add_args(
                    ctx,
                    &[("wp_http_referer", Value::String(encoded))],
                    &base,
                )?;
                message.push_str(&format!(
                    " <a href=\"{}\">Edit user</a>",
                    esc_url(ctx, &link)?
                ));
            }
            out.push(notice(&message, "updated"));
        }
        b"resetpassword" => {
            let count = get("reset_count").map_or(0, |v| v.to_int());
            let message = if count == 1 {
                "Password reset link sent.".to_string()
            } else {
                format!("Password reset links sent to {} users.", number(count))
            };
            out.push(notice(&message, "updated"));
        }
        b"promote" => out.push(notice("Changed roles.", "updated")),
        b"err_admin_role" => {
            out.push(notice("You cannot change your own role to one that does not allow managing other users. Your role was not changed.", "error"));
            if delete_count > 0 {
                out.push(notice("Other user roles have been changed.", "updated"));
            }
        }
        b"err_admin_del" => {
            out.push(notice("You cannot delete the current user.", "error"));
            if delete_count > 0 {
                out.push(notice("Other users have been deleted.", "updated"));
            }
        }
        b"err_missing_reassign" => {
            out.push(notice(
                "Users could not be deleted because no user was selected for content reassignment.",
                "error",
            ));
            if delete_count > 0 {
                out.push(notice("Other users have been deleted.", "updated"));
            }
        }
        b"remove" => out.push(notice("User removed from this site.", "updated fade")),
        b"err_admin_remove" => {
            out.push(notice("You cannot remove the current user.", "error"));
            out.push(notice("Other users have been removed.", "updated fade"));
        }
        _ => {}
    }
    Ok(out.concat())
}

/// users.php's default branch after admin-header.php.
fn render(
    ctx: &mut Ctx,
    admin: &mut Admin,
    request: &Request,
    table: &UsersTable,
) -> Result<String> {
    let mut out = String::from("\n\t\t");
    out.push_str(&messages(ctx, request)?);
    out.push_str("\n\t\t<div class=\"wrap\">\n\t\t<h1 class=\"wp-heading-inline\">\n\t\t\tUsers\t\t</h1>\n\n\t\t");
    if admin.can(ctx, "create_users")? {
        let url = login::admin_url(ctx, "user-new.php", "admin")?;
        let url = esc_url(ctx, &url)?;
        out.push_str(&format!(
            "<a href=\"{url}\" class=\"page-title-action\">Add User</a>"
        ));
    }
    if !table.args.search.is_empty() {
        let search = esc_html(ctx, &table.args.search)?;
        out.push_str(&format!(
            "<span class=\"subtitle\">Search results for: <strong>{search}</strong></span>"
        ));
    }
    out.push_str("\n\t\t<hr class=\"wp-header-end\">\n\n\t\t");
    out.push_str(&views(ctx, table)?);
    out.push_str("\n\t\t<form method=\"get\">\n\n\t\t");
    out.push_str(&search_box(ctx, request, table)?);
    out.push_str("\n\t\t");
    if !table.args.role.is_empty() && table.args.role != "0" {
        let role = esc_attr(ctx, table.args.role.as_bytes())?;
        out.push_str(&format!(
            "\t\t\t<input type=\"hidden\" name=\"role\" value=\"{role}\" />\n\t\t"
        ));
    }
    out.push_str("\n\t\t");
    out.push_str(&display(ctx, admin, table)?);
    out.push_str(
        "\n\t\t</form>\n\n\t\t<div class=\"clear\"></div>\n\t\t</div><!-- .wrap -->\n\t\t",
    );
    Ok(out)
}

fn views(ctx: &mut Ctx, table: &UsersTable) -> Result<String> {
    let (total, counts) = count_users(ctx, &table.roles)?;
    let role = &table.args.role;
    let mut links = vec![(
        "all".to_string(),
        b"users.php".to_vec(),
        format!("All <span class=\"count\">({})</span>", number(total)),
        role.is_empty() || role == "0",
    )];
    for (this_role, name, _) in &table.roles {
        let Some((_, count)) = counts.iter().find(|(r, _)| r == this_role) else {
            continue;
        };
        if this_role == "none" {
            continue;
        }
        let url = super::terms::add_args(
            ctx,
            &[("role", Value::String(this_role.clone().into_bytes()))],
            b"users.php",
        )?;
        let url = esc_url(ctx, &url)?;
        links.push((
            this_role.clone(),
            url.into_bytes(),
            format!(
                "{} <span class=\"count\">({})</span>",
                role_name(name),
                number(*count)
            ),
            this_role == role,
        ));
    }
    let none = counts
        .iter()
        .find(|(r, _)| r == "none")
        .map_or(0, |(_, n)| *n);
    if none != 0 {
        let url = super::terms::add_args(
            ctx,
            &[("role", Value::String(b"none".to_vec()))],
            b"users.php",
        )?;
        let url = esc_url(ctx, &url)?;
        links.push((
            "none".into(),
            url.into_bytes(),
            format!("No role <span class=\"count\">({})</span>", number(none)),
            role == "none",
        ));
    }
    list_table::views(ctx, "Filter users list", &links)
}

/// search_box( __( 'Search Users' ), 'user' ).
fn search_box(ctx: &mut Ctx, request: &Request, table: &UsersTable) -> Result<String> {
    let s_empty = match request.request_value("s") {
        None => true,
        Some(Value::String(s)) => s.is_empty() || s == b"0",
        Some(_) => false,
    };
    if s_empty && table.items.is_empty() {
        return Ok(String::new());
    }
    let mut out = String::new();
    if let Some(orderby) = table
        .args
        .orderby
        .as_ref()
        .filter(|o| !o.is_empty() && o.as_slice() != b"0")
    {
        out.push_str(&format!(
            "<input type=\"hidden\" name=\"orderby\" value=\"{}\" />",
            esc_attr(ctx, orderby)?
        ));
    }
    if let Some(order) = table
        .args
        .order
        .as_ref()
        .filter(|o| !o.is_empty() && o.as_slice() != b"0")
    {
        out.push_str(&format!(
            "<input type=\"hidden\" name=\"order\" value=\"{}\" />",
            esc_attr(ctx, order)?
        ));
    }
    // _admin_search_query(): esc_attr( wp_unslash( $_REQUEST['s'] ) ).
    let value = match request.request_value("s") {
        Some(Value::String(s)) => esc_attr(ctx, &unslash(&s))?,
        _ => String::new(),
    };
    out.push_str(&format!("<p class=\"search-box\">\n\t<label class=\"screen-reader-text\" for=\"user-search-input\">Search Users:</label>\n\t<input type=\"search\" id=\"user-search-input\" name=\"s\" value=\"{value}\" />\n\t\t<input type=\"submit\" id=\"search-submit\" class=\"button button-compact\" value=\"Search Users\"  /></p>\n\t\t"));
    Ok(out)
}

/// get_bulk_actions().
fn bulk_actions(ctx: &mut Ctx, admin: &mut Admin) -> Result<Vec<(&'static str, &'static str)>> {
    let mut actions = Vec::new();
    if admin.can(ctx, "delete_users")? {
        actions.push(("delete", "Delete"));
    }
    if admin.can(ctx, "edit_users")? {
        actions.push(("resetpassword", "Send password reset"));
    }
    Ok(actions)
}

/// display(): the tablenavs, the table and its rows.
fn display(ctx: &mut Ctx, admin: &mut Admin, table: &UsersTable) -> Result<String> {
    let columns = columns();
    let sort = list_table::current_sort(
        table.args.get_orderby.as_deref(),
        table.args.get_order.as_deref(),
    );
    let mut out = tablenav(ctx, admin, table, "top")?;
    out.push_str("<h2 class='screen-reader-text'>Users list</h2><table class=\"wp-list-table widefat fixed striped table-view-list users\">\n\t\t");
    out.push_str(&list_table::table_description(&columns, &sort));
    out.push_str("\t<thead>\n\t<tr>\n\t\t");
    out.push_str(&list_table::column_headers(
        ctx,
        &columns,
        &table.hidden,
        PRIMARY,
        &sort,
        1,
    )?);
    out.push_str("\t</tr>\n\t</thead>\n\n\t<tbody id=\"the-list\"\n\t\t data-wp-lists='list:user'\t\t>\n\t\t\t");
    if table.items.is_empty() {
        out.push_str(&format!(
            "<tr class=\"no-items\"><td class=\"colspanchange\" colspan=\"{}\">No users found.</td></tr>",
            list_table::column_count(&columns, &table.hidden)
        ));
    } else {
        let ids: Vec<i64> = table.items.iter().map(|r| int(&field(r, "ID"))).collect();
        let counts = count_posts(ctx, &ids)?;
        for user in &table.items {
            let id = int(&field(user, "ID"));
            let posts = counts.iter().find(|(u, _)| *u == id).map_or(0, |(_, n)| *n);
            out.push_str("\n\t");
            out.push_str(&row(ctx, table, user, posts)?);
        }
    }
    out.push_str("\t\t</tbody>\n\n\t<tfoot>\n\t<tr>\n\t\t");
    out.push_str(&list_table::column_headers(
        ctx,
        &columns,
        &table.hidden,
        PRIMARY,
        &sort,
        2,
    )?);
    out.push_str("\t</tr>\n\t</tfoot>\n\n</table>\n\t\t\t");
    if !table.items.is_empty() {
        out.push_str(&tablenav(ctx, admin, table, "bottom")?);
    }
    Ok(out)
}

fn tablenav(ctx: &mut Ctx, admin: &mut Admin, table: &UsersTable, which: &str) -> Result<String> {
    let mut out = String::new();
    if which == "top" {
        out.push_str(&nonce_field(ctx, "bulk-users", "_wpnonce")?);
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
    let actions = bulk_actions(ctx, admin)?;
    out.push_str(&list_table::bulk_actions(ctx, &actions, which)?);
    out.push_str("\t\t</div>\n\t\t");
    // extra_tablenav( $which ).
    let (id, button) = if which == "bottom" {
        ("new_role2", "changeit2")
    } else {
        ("new_role", "changeit")
    };
    out.push_str("\t<div class=\"alignleft actions\">\n\t\t");
    if admin.can(ctx, "promote_users")? && !table.items.is_empty() {
        let roles = dropdown_roles(ctx, "")?;
        out.push_str(&format!("\t\t<label class=\"screen-reader-text\" for=\"{id}\">\n\t\t\tChange role to&hellip;\t\t</label>\n\t\t<select name=\"{id}\" id=\"{id}\">\n\t\t\t<option value=\"\">Change role to&hellip;</option>\n\t\t\t{roles}\t\t\t<option value=\"none\">&mdash; No role for this site &mdash;</option>\n\t\t</select>\n\t\t\t<input type=\"submit\" name=\"{button}\" id=\"{button}\" class=\"button\" value=\"Change\"  />"));
    }
    out.push_str("\t\t</div>\n\t\t");
    out.push_str(&list_table::pagination(
        ctx,
        table.total_items,
        table.total_pages,
        table.pagenum,
        which,
        "Users list navigation",
    )?);
    out.push_str("\n\t\t<br class=\"clear\" />\n\t</div>\n\t\t");
    Ok(out)
}

/// single_row() for a user with the display filter.
fn row(ctx: &mut Ctx, table: &UsersTable, user: &Row, numposts: i64) -> Result<String> {
    let id = int(&field(user, "ID"));
    let uid = u64::try_from(id).map_err(|_| "negative user ID")?;
    let current = i64::try_from(ctx.current_user).map_err(|_| "user IDs past i64")?;
    let login_raw = field(user, "user_login");
    let email = display_email(ctx, &field(user, "user_email"))?;
    let email = lossy(&email);
    let role_ids = user_roles(ctx, id, &table.roles)?;
    let mut role_list: Vec<(String, String)> = role_ids
        .iter()
        .filter_map(|r| {
            table
                .roles
                .iter()
                .find(|(k, _, _)| k == r)
                .map(|(k, name, _)| (k.clone(), role_name(name)))
        })
        .collect();
    if role_list.is_empty() {
        role_list.push(("none".into(), "None".into()));
    }
    let mut actions: Vec<(&str, String)> = Vec::new();
    let login_html = esc_html(ctx, &login_raw)?;
    // current_user_can( 'list_users' ) holds on this screen.
    let can_edit = can(ctx, "edit_user", &[Value::Int(id)])?;
    let edit_link = if can_edit {
        let link = if id == current {
            login::admin_url(ctx, "profile.php", "admin")?
        } else {
            let base = login::admin_url(ctx, "user-edit.php", "admin")?;
            super::terms::add_args(ctx, &[("user_id", Value::Int(id))], &base)?
        };
        let uri = ctx.request_uri.clone();
        let encoded = wprs_formatting::query_arg::urlencode(&uri);
        let link =
            super::terms::add_args(ctx, &[("wp_http_referer", Value::String(encoded))], &link)?;
        esc_url(ctx, &link)?
    } else {
        String::new()
    };
    let edit = if can_edit {
        actions.push(("edit", format!("<a href=\"{edit_link}\">Edit</a>")));
        format!("<strong><a href=\"{edit_link}\">{login_html}</a></strong><br />")
    } else {
        format!("<strong>{login_html}</strong><br />")
    };
    if id != current && can(ctx, "delete_user", &[Value::Int(id)])? {
        let nonce = page::nonce(ctx, "bulk-users")?;
        actions.push((
            "delete",
            format!("<a class='submitdelete' href='users.php?action=delete&amp;user={id}&amp;_wpnonce={nonce}'>Delete</a>"),
        ));
    }
    let nicename = field(user, "user_nicename");
    let author_url = wprs_feeds::permalinks::get_author_posts_url(ctx, id, &nicename)
        .map_err(|e| e.to_string())?;
    if !author_url.is_empty() {
        let url = esc_url(ctx, &author_url)?;
        let display_name = display_text(ctx, "user_display_name", &field(user, "display_name"))?;
        let label = esc_attr(ctx, &[b"View posts by ".as_slice(), &display_name].concat())?;
        actions.push((
            "view",
            format!("<a href=\"{url}\" aria-label=\"{label}\">View</a>"),
        ));
    }
    if id != current && can_edit {
        // wp_is_password_reset_allowed_for_user(): allowed without the filter.
        let nonce = page::nonce(ctx, "bulk-users")?;
        actions.push((
            "resetpassword",
            format!("<a class='resetpassword' href='users.php?action=resetpassword&amp;users={id}&amp;_wpnonce={nonce}'>Send password reset</a>"),
        ));
    }
    let role_classes: Vec<&str> = role_list.iter().map(|(k, _)| k.as_str()).collect();
    let role_classes = esc_attr(ctx, role_classes.join(" ").as_bytes())?;
    let checkbox = format!(
        "<input type=\"checkbox\" name=\"users[]\" id=\"user_{id}\" class=\"{role_classes}\" value=\"{id}\" /><label for=\"user_{id}\"><span class=\"screen-reader-text\">Select {login_html}</span></label>"
    );
    let avatar =
        wprs_theme::comments::get_user_avatar(ctx, id, 32, b"", b"").map_err(|e| e.to_string())?;
    let avatar = lossy(&avatar);
    let roles_text: Vec<&str> = role_list.iter().map(|(_, n)| n.as_str()).collect();
    let roles_text = esc_html(ctx, roles_text.join(", ").as_bytes())?;
    let mut out = format!("<tr id='user-{id}'>");
    let excerpt = table.excerpt_mode;
    for column in columns() {
        let key = column.key;
        let mut classes = format!("{key} column-{key}");
        if key == PRIMARY {
            classes.push_str(" has-row-actions column-primary");
        }
        if key == "posts" {
            classes.push_str(" num");
        }
        if table.hidden.iter().any(|h| h == key) {
            classes.push_str(" hidden");
        }
        if key == "cb" {
            out.push_str(&format!("<td class='check-column'>{checkbox}</td>"));
            continue;
        }
        let colname = esc_attr(ctx, column.label.as_bytes())?;
        let primary = key == PRIMARY;
        let tag = if primary { "th" } else { "td" };
        let scope = if primary { " scope=\"row\"" } else { "" };
        let aria = if primary {
            format!(" aria-label=\"{}\"", esc_attr(ctx, &login_raw)?)
        } else {
            String::new()
        };
        out.push_str(&format!(
            "<{tag} class='{classes}' data-colname=\"{colname}\"{scope}{aria}>"
        ));
        match key {
            "username" => out.push_str(&format!("{avatar} {edit}")),
            "name" => {
                let first = meta_text(ctx, uid, "first_name")?;
                let last = meta_text(ctx, uid, "last_name")?;
                let first = display_text(ctx, "user_first_name", &first)?;
                let last = display_text(ctx, "user_last_name", &last)?;
                let truthy = |v: &[u8]| !v.is_empty() && v != b"0";
                if truthy(&first) && truthy(&last) {
                    out.push_str(&format!("{} {}", lossy(&first), lossy(&last)));
                } else if truthy(&first) {
                    out.push_str(&lossy(&first));
                } else if truthy(&last) {
                    out.push_str(&lossy(&last));
                } else {
                    out.push_str("<span aria-hidden=\"true\">&#8212;</span><span class=\"screen-reader-text\">Unknown</span>");
                }
            }
            "email" => {
                let href = esc_url(ctx, format!("mailto:{email}").as_bytes())?;
                out.push_str(&format!("<a href='{href}'>{email}</a>"));
            }
            "role" => out.push_str(&roles_text),
            "posts" => {
                if numposts > 0 {
                    let noun = if numposts == 1 { "post" } else { "posts" };
                    out.push_str(&format!(
                        "<a href=\"edit.php?author={id}\" class=\"edit\"><span aria-hidden=\"true\">{numposts}</span><span class=\"screen-reader-text\">{} {noun} by this author</span></a>",
                        number(numposts)
                    ));
                } else {
                    out.push('0');
                }
            }
            _ => {}
        }
        if primary {
            out.push_str(&list_table::row_actions(&actions, excerpt));
        }
        out.push_str(&format!("</{tag}>"));
    }
    out.push_str("</tr>");
    Ok(out)
}

/// Renders `WP_Users_List_Table::single_row()` for `wp_ajax_add_user()`.
/// Returns `(row_html, user_login, primary_role)`.
pub(crate) fn ajax_single_row(ctx: &mut Ctx, user_id: u64) -> Result<(String, String, String)> {
    let user_id = i64::try_from(user_id).map_err(|_| "user IDs past i64")?;
    let Some(user) = user_row(ctx, user_id)? else {
        return Err(format!("user {user_id} not found after insert"));
    };
    let all_roles = roles(ctx)?;
    let role = user_roles(ctx, user_id, &all_roles)?
        .into_iter()
        .next()
        .unwrap_or_default();
    let table = UsersTable {
        args: Args::default(),
        items: Vec::new(),
        total_items: 0,
        total_pages: 0,
        pagenum: 1,
        hidden: Vec::new(),
        roles: all_roles,
        excerpt_mode: false,
    };
    let html = row(ctx, &table, &user, 0)?;
    let login = lossy(&field(&user, "user_login"));
    Ok((html, login, role))
}

/// wp-admin/includes/user.php::wp_delete_user( $id, $reassign ), single
/// site; shared with the REST controller (wprs_rest::wp_delete_user).
fn delete_user(ctx: &mut Ctx, id: i64, reassign: Option<i64>) -> Result<()> {
    wprs_rest::wp_delete_user(ctx, id, reassign)
        .map(|_| ())
        .map_err(|e| e.to_string())
}
