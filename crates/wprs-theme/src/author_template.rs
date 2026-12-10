//! Port of `wp-includes/author-template.php` (WordPress 7.1.4).

use std::collections::{BTreeMap, HashSet};
use wprs_formatting::escaping::{EscapeContext, esc_attr};
use wprs_formatting::url::{UrlContext, esc_url};
use wprs_hooks::{HookContext, apply_filters, deprecated_argument};
use wprs_php::{Key, PhpArray, Value};

#[derive(Debug, Clone, Default)]
pub struct AuthorUser {
    pub id: i64,
    pub user_login: String,
    pub user_nicename: String,
    pub user_email: String,
    pub user_url: String,
    pub display_name: String,
    pub first_name: String,
    pub last_name: String,
    pub description: String,
}

#[derive(Debug, Clone, Default)]
pub struct AuthorPost {
    pub id: i64,
    pub post_author: i64,
    pub post_type: String,
    pub post_status: String,
    pub edit_last: Option<i64>,
}

#[derive(Debug, Default)]
pub struct AuthorEnv {
    pub home_url: String,
    pub author_permastruct: String,
    pub authordata: Option<AuthorUser>,
    pub current_post: Option<AuthorPost>,
    pub users: Vec<AuthorUser>,
    pub posts: Vec<AuthorPost>,
    pub multi_author_transient: Option<i64>,
    pub out: String,
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn php_is_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Int(i) => *i != 0,
        Value::Float(f) => *f != 0.0,
        Value::String(s) => !s.is_empty() && s.as_slice() != b"0",
        Value::Array(a) => !a.is_empty(),
        Value::Object { .. } => true,
    }
}

fn php_str_truthy(s: &str) -> bool {
    !s.is_empty() && s != "0"
}

fn escape_url<C: UrlContext>(ctx: &mut C, s: &str) -> String {
    esc_url(ctx, text(s), Value::Null, text("display"))
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_default()
}

fn escape_attr<C: EscapeContext>(ctx: &mut C, s: &str) -> String {
    esc_attr(ctx, s.as_bytes())
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_default()
}

fn find_user(env: &AuthorEnv, id: i64) -> Option<&AuthorUser> {
    env.users.iter().find(|u| u.id == id)
}

/// Port of `get_the_author( $deprecated = '' )`.
pub fn get_the_author<C: HookContext>(ctx: &mut C, env: &AuthorEnv, deprecated: &str) -> String {
    if php_str_truthy(deprecated) {
        deprecated_argument(ctx, b"get_the_author", b"2.1.0", b"", false);
    }
    let name = env
        .authordata
        .as_ref()
        .map_or("", |u| u.display_name.as_str());
    String::from_utf8_lossy(&apply_filters(ctx, "the_author", text(name), &[]).to_string_bytes())
        .into_owned()
}

/// Port of `the_author( $deprecated = '', $deprecated_echo = true )`.
pub fn the_author<C: HookContext>(
    ctx: &mut C,
    env: &mut AuthorEnv,
    deprecated: &str,
    deprecated_echo: bool,
) -> String {
    if php_str_truthy(deprecated) {
        deprecated_argument(ctx, b"the_author", b"2.1.0", b"", false);
    }
    if !deprecated_echo {
        deprecated_argument(
            ctx,
            b"the_author",
            b"1.5.0",
            b"Use <code>get_the_author()</code> instead if you do not want the value echoed.",
            false,
        );
    }
    if deprecated_echo {
        let s = get_the_author(ctx, env, "");
        env.out.push_str(&s);
    }
    get_the_author(ctx, env, "")
}

/// Port of `get_the_modified_author( $post = null )`.
pub fn get_the_modified_author<C: HookContext>(
    ctx: &mut C,
    env: &AuthorEnv,
    post_id: Option<i64>,
) -> Option<String> {
    let post = match post_id {
        Some(id) => env.posts.iter().find(|p| p.id == id),
        None => env.current_post.as_ref(),
    }?;
    let last_id = post.edit_last.filter(|&id| id != 0)?;
    let name = find_user(env, last_id).map_or("", |u| u.display_name.as_str());
    let filtered = apply_filters(ctx, "the_modified_author", text(name), &[]).to_string_bytes();
    Some(String::from_utf8_lossy(&filtered).into_owned())
}

/// Port of `the_modified_author()`.
pub fn the_modified_author<C: HookContext>(ctx: &mut C, env: &mut AuthorEnv) {
    if let Some(s) = get_the_modified_author(ctx, env, None) {
        env.out.push_str(&s);
    }
}

/// Port of `get_the_author_meta( $field = '', $user_id = false )`.
pub fn get_the_author_meta<C: HookContext>(
    ctx: &mut C,
    env: &AuthorEnv,
    field: &str,
    user_id: Option<i64>,
) -> String {
    let original_user_id = match user_id {
        Some(id) => Value::Int(id),
        None => Value::Bool(false),
    };
    let (user, resolved_id) = match user_id {
        None | Some(0) => (
            env.authordata.as_ref(),
            env.authordata.as_ref().map_or(0, |u| u.id),
        ),
        Some(id) => (find_user(env, id), id),
    };

    let normalized_field = match field {
        "login" | "pass" | "nicename" | "email" | "url" | "registered" | "activation_key"
        | "status" => format!("user_{field}"),
        other => other.to_string(),
    };

    let value = match (user, normalized_field.as_str()) {
        (Some(u), "ID") => u.id.to_string(),
        (Some(u), "user_login") => u.user_login.clone(),
        (Some(u), "user_nicename") => u.user_nicename.clone(),
        (Some(u), "user_email") => u.user_email.clone(),
        (Some(u), "user_url") => u.user_url.clone(),
        (Some(u), "display_name") => u.display_name.clone(),
        (Some(u), "first_name" | "user_firstname") => u.first_name.clone(),
        (Some(u), "last_name" | "user_lastname") => u.last_name.clone(),
        (Some(u), "description" | "user_description") => u.description.clone(),
        _ => String::new(),
    };

    let filtered = apply_filters(
        ctx,
        &format!("get_the_author_{normalized_field}"),
        text(&value),
        &[Value::Int(resolved_id), original_user_id],
    );
    String::from_utf8_lossy(&filtered.to_string_bytes()).into_owned()
}

/// Port of `the_author_meta( $field = '', $user_id = false )`.
pub fn the_author_meta<C: HookContext>(
    ctx: &mut C,
    env: &mut AuthorEnv,
    field: &str,
    user_id: Option<i64>,
) {
    let author_meta = get_the_author_meta(ctx, env, field, user_id);
    let uid_val = match user_id {
        Some(id) => Value::Int(id),
        None => Value::Bool(false),
    };
    let filtered = apply_filters(
        ctx,
        &format!("the_author_{field}"),
        text(&author_meta),
        &[uid_val],
    );
    env.out
        .push_str(&String::from_utf8_lossy(&filtered.to_string_bytes()));
}

/// Port of `get_the_author_link( $use_title_attr = true )`.
pub fn get_the_author_link<C: EscapeContext + UrlContext>(
    ctx: &mut C,
    env: &AuthorEnv,
    use_title_attr: bool,
) -> String {
    let url_check = get_the_author_meta(ctx, env, "url", None);
    if php_str_truthy(&url_check) {
        let author_url = get_the_author_meta(ctx, env, "url", None);
        let author_display_name = get_the_author(ctx, env, "");
        let author_title = format!("Visit {author_display_name}&#8217;s website");
        let escaped_url = escape_url(ctx, &author_url);
        let title_attr = if use_title_attr {
            let escaped_title = escape_attr(ctx, &author_title);
            format!(" title=\"{escaped_title}\"")
        } else {
            String::new()
        };
        let link = format!(
            "<a href=\"{escaped_url}\"{title_attr} rel=\"author external\">{author_display_name}</a>"
        );
        let filtered = apply_filters(
            ctx,
            "the_author_link",
            text(&link),
            &[text(&author_url), Value::Null],
        );
        String::from_utf8_lossy(&filtered.to_string_bytes()).into_owned()
    } else {
        get_the_author(ctx, env, "")
    }
}

/// Port of `the_author_link( $use_title_attr = true )`.
pub fn the_author_link<C: EscapeContext + UrlContext>(
    ctx: &mut C,
    env: &mut AuthorEnv,
    use_title_attr: bool,
) {
    let s = get_the_author_link(ctx, env, use_title_attr);
    env.out.push_str(&s);
}

/// Port of `get_the_author_posts()`.
pub fn get_the_author_posts(env: &AuthorEnv) -> i64 {
    let Some(post) = env.current_post.as_ref() else {
        return 0;
    };
    env.posts
        .iter()
        .filter(|p| {
            p.post_author == post.post_author
                && p.post_type == post.post_type
                && p.post_status == "publish"
        })
        .count() as i64
}

/// Port of `the_author_posts()`.
pub fn the_author_posts(env: &mut AuthorEnv) {
    let n = get_the_author_posts(env);
    env.out.push_str(&n.to_string());
}

/// Helper mirroring `get_author_posts_url( $author_id, $author_nicename )`.
pub fn author_posts_url<C: HookContext>(
    ctx: &mut C,
    env: &AuthorEnv,
    author_id: i64,
    author_nicename: &str,
) -> String {
    let base = env.home_url.trim_end_matches('/');
    let mut nicename = author_nicename.to_string();
    let link = if env.author_permastruct.is_empty() {
        format!("{base}/?author={author_id}")
    } else {
        if nicename.is_empty()
            && let Some(u) = find_user(env, author_id)
            && !u.user_nicename.is_empty()
        {
            nicename = u.user_nicename.clone();
        }
        let path = env.author_permastruct.replace("%author%", &nicename);
        let path = path.trim_start_matches('/');
        format!("{base}/{path}")
    };
    let filtered = apply_filters(
        ctx,
        "author_link",
        text(&link),
        &[Value::Int(author_id), text(&nicename)],
    );
    String::from_utf8_lossy(&filtered.to_string_bytes()).into_owned()
}

/// Port of `get_the_author_posts_link()`.
pub fn get_the_author_posts_link<C: EscapeContext + UrlContext>(
    ctx: &mut C,
    env: &AuthorEnv,
) -> String {
    let Some(author_obj) = env.authordata.as_ref() else {
        return String::new();
    };
    let author = get_the_author(ctx, env, "");
    let title = format!("Posts by {author}");
    let url = author_posts_url(ctx, env, author_obj.id, &author_obj.user_nicename);
    let escaped_url = escape_url(ctx, &url);
    let link = format!("<a href=\"{escaped_url}\" rel=\"author\">{author}</a>");
    let filtered = apply_filters(
        ctx,
        "the_author_posts_link",
        text(&link),
        &[text(&author), text(&title)],
    );
    String::from_utf8_lossy(&filtered.to_string_bytes()).into_owned()
}

/// Port of `the_author_posts_link( $deprecated = '' )`.
pub fn the_author_posts_link<C: EscapeContext + UrlContext>(
    ctx: &mut C,
    env: &mut AuthorEnv,
    deprecated: &str,
) {
    if php_str_truthy(deprecated) {
        deprecated_argument(ctx, b"the_author_posts_link", b"2.1.0", b"", false);
    }
    let s = get_the_author_posts_link(ctx, env);
    env.out.push_str(&s);
}

fn parse_id_list(val: &Value) -> HashSet<i64> {
    let mut set = HashSet::new();
    match val {
        Value::Array(a) => {
            for (_, v) in a.iter() {
                let s = String::from_utf8_lossy(&v.to_string_bytes()).into_owned();
                if let Ok(id) = s.trim().parse::<i64>() {
                    set.insert(id);
                }
            }
        }
        _ => {
            let s = String::from_utf8_lossy(&val.to_string_bytes()).into_owned();
            for part in s.split(|c: char| c == ',' || c.is_ascii_whitespace()) {
                if let Ok(id) = part.trim().parse::<i64>() {
                    set.insert(id);
                }
            }
        }
    }
    set
}

fn author_feed_link(env: &AuthorEnv, author_id: i64, feed_type: &str) -> String {
    let base = env.home_url.trim_end_matches('/');
    let feed = if feed_type.is_empty() {
        "rss2"
    } else {
        feed_type
    };
    format!("{base}/?feed={feed}&amp;author={author_id}")
}

/// Port of `wp_list_authors( $args = '' )`.
pub fn wp_list_authors<C: EscapeContext + UrlContext>(
    ctx: &mut C,
    env: &mut AuthorEnv,
    args: &PhpArray,
) -> Option<String> {
    let mut parsed = PhpArray::new();
    let defaults: &[(&str, Value)] = &[
        ("orderby", text("name")),
        ("order", text("ASC")),
        ("number", text("")),
        ("optioncount", Value::Bool(false)),
        ("exclude_admin", Value::Bool(true)),
        ("show_fullname", Value::Bool(false)),
        ("hide_empty", Value::Bool(true)),
        ("feed", text("")),
        ("feed_image", text("")),
        ("feed_type", text("")),
        ("echo", Value::Bool(true)),
        ("style", text("list")),
        ("html", Value::Bool(true)),
        ("exclude", text("")),
        ("include", text("")),
    ];
    for (k, v) in defaults {
        parsed.insert(key(k), v.clone());
    }
    for (k, v) in args.iter() {
        parsed.insert(k.clone(), v.clone());
    }

    let mut query_args = PhpArray::new();
    for k in ["orderby", "order", "number", "exclude", "include"] {
        if let Some(v) = parsed.get(&key(k)) {
            query_args.insert(key(k), v.clone());
        }
    }
    query_args.insert(key("fields"), text("ids"));

    let query_args = apply_filters(
        ctx,
        "wp_list_authors_args",
        Value::Array(query_args),
        &[Value::Array(parsed.clone())],
    );
    let qa = match query_args {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    };

    let orderby = qa
        .get(&key("orderby"))
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_else(|| "name".into());
    let order_desc = qa
        .get(&key("order"))
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).eq_ignore_ascii_case("desc"))
        .unwrap_or(false);
    let include_set = qa
        .get(&key("include"))
        .map(parse_id_list)
        .unwrap_or_default();
    let exclude_set = qa
        .get(&key("exclude"))
        .map(parse_id_list)
        .unwrap_or_default();
    let number: Option<usize> = qa.get(&key("number")).and_then(|v| {
        let s = String::from_utf8_lossy(&v.to_string_bytes()).into_owned();
        let n = s.trim().parse::<usize>().ok()?;
        (n > 0).then_some(n)
    });

    let mut users: Vec<AuthorUser> = env
        .users
        .iter()
        .filter(|u| {
            if !include_set.is_empty() && !include_set.contains(&u.id) {
                return false;
            }
            if !exclude_set.is_empty() && exclude_set.contains(&u.id) {
                return false;
            }
            true
        })
        .cloned()
        .collect();

    users.sort_by(|a, b| {
        let ord = match orderby.as_str() {
            "ID" => a.id.cmp(&b.id),
            "user_login" | "login" => a
                .user_login
                .to_ascii_lowercase()
                .cmp(&b.user_login.to_ascii_lowercase()),
            "nicename" | "user_nicename" => a
                .user_nicename
                .to_ascii_lowercase()
                .cmp(&b.user_nicename.to_ascii_lowercase()),
            _ => a
                .display_name
                .to_ascii_lowercase()
                .cmp(&b.display_name.to_ascii_lowercase())
                .then_with(|| a.id.cmp(&b.id)),
        };
        if order_desc { ord.reverse() } else { ord }
    });
    if let Some(lim) = number {
        users.truncate(lim);
    }

    let pre_counts = apply_filters(
        ctx,
        "pre_wp_list_authors_post_counts_query",
        Value::Bool(false),
        &[Value::Array(parsed.clone())],
    );
    let mut post_counts: BTreeMap<i64, i64> = BTreeMap::new();
    if let Value::Array(arr) = pre_counts {
        for (k, v) in arr.iter() {
            let uid = match k {
                Key::Int(i) => *i,
                Key::String(b) => String::from_utf8_lossy(b).parse::<i64>().unwrap_or(0),
            };
            let cnt = String::from_utf8_lossy(&v.to_string_bytes())
                .parse::<i64>()
                .unwrap_or(0);
            post_counts.insert(uid, cnt);
        }
    } else {
        for p in &env.posts {
            if p.post_type == "post" && p.post_status == "publish" {
                *post_counts.entry(p.post_author).or_insert(0) += 1;
            }
        }
    }

    let hide_empty = parsed.get(&key("hide_empty")).is_some_and(php_is_truthy);
    let exclude_admin = parsed.get(&key("exclude_admin")).is_some_and(php_is_truthy);
    let show_fullname = parsed.get(&key("show_fullname")).is_some_and(php_is_truthy);
    let html = parsed.get(&key("html")).is_some_and(php_is_truthy);
    let optioncount = parsed.get(&key("optioncount")).is_some_and(php_is_truthy);
    let echo = parsed.get(&key("echo")).is_some_and(php_is_truthy);
    let style = parsed
        .get(&key("style"))
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_else(|| "list".into());
    let feed = parsed
        .get(&key("feed"))
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_default();
    let feed_image = parsed
        .get(&key("feed_image"))
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_default();
    let feed_type = parsed
        .get(&key("feed_type"))
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_default();

    let mut out = String::new();
    for author in &users {
        let posts = *post_counts.get(&author.id).unwrap_or(&0);
        if posts == 0 && hide_empty {
            continue;
        }
        if exclude_admin && author.display_name == "admin" {
            continue;
        }
        let mut name = if show_fullname
            && php_str_truthy(&author.first_name)
            && php_str_truthy(&author.last_name)
        {
            format!("{} {}", author.first_name, author.last_name)
        } else {
            author.display_name.clone()
        };

        if !html {
            out.push_str(&name);
            out.push_str(", ");
            continue;
        }

        if style == "list" {
            out.push_str("<li>");
        }

        let url = author_posts_url(ctx, env, author.id, &author.user_nicename);
        let escaped_url = escape_url(ctx, &url);
        let mut link = format!("<a href=\"{escaped_url}\">{name}</a>");

        if php_str_truthy(&feed_image) || php_str_truthy(&feed) {
            link.push(' ');
            if !php_str_truthy(&feed_image) {
                link.push('(');
            }
            link.push_str("<a href=\"");
            link.push_str(&author_feed_link(env, author.id, &feed_type));
            link.push('"');
            let mut alt = String::new();
            if php_str_truthy(&feed) {
                let esc = escape_attr(ctx, &feed);
                alt = format!(" alt=\"{esc}\"");
                name = feed.clone();
            }
            link.push('>');
            if php_str_truthy(&feed_image) {
                let esc = escape_url(ctx, &feed_image);
                link.push_str(&format!(
                    "<img src=\"{esc}\" style=\"border: none;\"{alt} />"
                ));
            } else {
                link.push_str(&name);
            }
            link.push_str("</a>");
            if !php_str_truthy(&feed_image) {
                link.push(')');
            }
        }

        if optioncount {
            link.push_str(&format!(" ({posts})"));
        }

        out.push_str(&link);
        if style == "list" {
            out.push_str("</li>");
        } else {
            out.push_str(", ");
        }
    }

    let trimmed = out.trim_end_matches([',', ' ']).to_string();
    if echo {
        env.out.push_str(&trimmed);
        None
    } else {
        Some(trimmed)
    }
}

/// Port of `is_multi_author()`.
pub fn is_multi_author<C: HookContext>(ctx: &mut C, env: &mut AuthorEnv) -> bool {
    let val = match env.multi_author_transient {
        Some(v) => v,
        None => {
            let mut authors = HashSet::new();
            for p in &env.posts {
                if p.post_type == "post" && p.post_status == "publish" {
                    authors.insert(p.post_author);
                    if authors.len() >= 2 {
                        break;
                    }
                }
            }
            let computed = if authors.len() > 1 { 1 } else { 0 };
            env.multi_author_transient = Some(computed);
            computed
        }
    };
    let filtered = apply_filters(ctx, "is_multi_author", Value::Bool(val != 0), &[]);
    php_is_truthy(&filtered)
}

/// Port of `__clear_multi_author_cache()`.
pub fn clear_multi_author_cache(env: &mut AuthorEnv) {
    env.multi_author_transient = None;
}
