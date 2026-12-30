//! The comments block family (blocks/comments.php, comments-title.php,
//! comment-template.php, avatar.php, comment-*.php, comments-pagination*.php
//! and post-comments-form.php) with the comment-template.php, comment.php,
//! link-template.php and pluggable.php helpers they call, for authenticated and
//! anonymous visitors, including commenter cookies (sanitize_comment_cookies,
//! wp_get_current_commenter) and unapproved-comment preview links. Legacy
//! comments_template output refuses.
use crate::blocks::{attribute, escaped, wrap, wrapper, wrapper_with_aria};
use crate::{ThemeContext, ThemeError};
use wprs_blocks::{Block, registry};
use wprs_feeds::content;
use wprs_hooks::apply_filters;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::Row;
use wprs_query::wp_query::{post_field, post_id};

/// Globals get_comment_class and the comment template share for a request.
#[derive(Debug, Default)]
pub struct CommentState {
    /// `$comment_alt`.
    pub alt: i64,
    /// `$comment_thread_alt`.
    pub thread_alt: i64,
    /// `$comment_depth` (0 while unset).
    pub depth: i64,
    /// `$in_comment_loop`: wp_list_comments() is walking the comments.
    pub in_loop: bool,
}

fn unsupported<T>(part: &str) -> Result<T, ThemeError> {
    Err(ThemeError::Unsupported(part.into()))
}

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

pub(crate) fn text(value: &[u8]) -> Value {
    Value::String(value.to_vec())
}

pub(crate) fn field(row: &Row, name: &str) -> Vec<u8> {
    post_field(row, name).unwrap_or_default().to_vec()
}

pub(crate) fn int(bytes: &[u8]) -> i64 {
    Value::String(bytes.to_vec()).to_int()
}

pub(crate) fn string(value: Value, what: &str) -> Result<Vec<u8>, ThemeError> {
    match value {
        Value::String(s) => Ok(s),
        Value::Int(n) => Ok(n.to_string().into_bytes()),
        Value::Null | Value::Bool(false) => Ok(Vec::new()),
        _ => Err(ThemeError::Unsupported(format!("non-string {what}"))),
    }
}

/// PHP string conversion for scalar attribute values.
fn strval(value: &Value) -> Vec<u8> {
    match value {
        Value::String(s) => s.clone(),
        Value::Int(n) => n.to_string().into_bytes(),
        Value::Float(n) if n.fract() == 0.0 && n.abs() < 1e15 => format!("{n:.0}").into_bytes(),
        Value::Float(n) => n.to_string().into_bytes(),
        Value::Bool(true) => b"1".to_vec(),
        _ => Vec::new(),
    }
}

pub(crate) fn take_error<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    if let Some(error) = ctx.feed_state().error.take() {
        return Err(error.into());
    }
    if let Some(error) = ctx.render_state().error.take() {
        return Err(ThemeError::Unsupported(error.to_string()));
    }
    Ok(())
}

pub(crate) fn filter<C: ThemeContext>(
    ctx: &mut C,
    hook: &str,
    value: Value,
    args: &[Value],
) -> Result<Value, ThemeError> {
    let value = apply_filters(ctx, hook, value, args);
    take_error(ctx)?;
    Ok(value)
}

pub(crate) fn filter_string<C: ThemeContext>(
    ctx: &mut C,
    hook: &str,
    value: &[u8],
    args: &[Value],
) -> Result<Vec<u8>, ThemeError> {
    let value = filter(ctx, hook, text(value), args)?;
    string(value, hook)
}

pub(crate) fn require_unhooked<C: ThemeContext>(
    ctx: &mut C,
    hooks: &[&str],
) -> Result<(), ThemeError> {
    for hook in hooks {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return Err(ThemeError::Unsupported(format!("{hook} callbacks")));
        }
    }
    Ok(())
}

pub(crate) fn option<C: ThemeContext>(ctx: &mut C, name: &str) -> Result<Value, ThemeError> {
    Ok(wprs_options::get(ctx, name, None)?)
}

pub(crate) fn option_bytes<C: ThemeContext>(
    ctx: &mut C,
    name: &str,
) -> Result<Vec<u8>, ThemeError> {
    match option(ctx, name)? {
        Value::String(s) => Ok(s),
        Value::Int(n) => Ok(n.to_string().into_bytes()),
        Value::Bool(true) => Ok(b"1".to_vec()),
        Value::Bool(false) | Value::Null => Ok(Vec::new()),
        _ => unsupported(&format!("non-scalar {name} option")),
    }
}

pub(crate) fn esc_html<C: ThemeContext>(ctx: &mut C, input: &[u8]) -> Result<Vec<u8>, ThemeError> {
    match wprs_formatting::escaping::esc_html(ctx, input)
        .map_err(|error| ThemeError::Unsupported(format!("HTML escaping: {error:?}")))?
    {
        Value::String(s) => Ok(s),
        _ => unsupported("esc_html filter string coercion"),
    }
}

pub(crate) fn add_query_arg<C: ThemeContext>(
    ctx: &mut C,
    args: &[(Vec<u8>, Value)],
    uri: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    wprs_formatting::query_arg::add_query_arg(ctx, args, uri)
        .map_err(|e| ThemeError::Unsupported(e.0.into()))
}

/// The block attribute, falling back to the block.json default as
/// WP_Block::$attributes does.
fn attr(block: &Block, name: &str) -> Option<Value> {
    attribute(block, &[name]).cloned().or_else(|| {
        block
            .name
            .as_deref()
            .and_then(registry::get_registered)
            .and_then(|t| t.attribute_defaults.get(&key(name)).cloned())
    })
}

/// `$block->context[$name]`.
fn context<C: ThemeContext>(ctx: &mut C, name: &str) -> Option<Value> {
    ctx.render_state().context.get(&key(name)).cloned()
}

/// `$block->context['postId']` resolved from the global post, which the
/// renderer keeps in place of the postId/postType top-level context.
fn context_post<C: ThemeContext>(ctx: &mut C) -> Option<Row> {
    ctx.feed_state().post.clone()
}

fn has_link_color(block: &Block) -> bool {
    attribute(block, &["style", "elements", "link", "color", "text"]).is_some()
}

fn align_classes(block: &Block) -> Vec<Vec<u8>> {
    let mut classes = Vec::new();
    if let Some(align) = attribute(block, &["textAlign"]) {
        classes.push([b"has-text-align-".as_slice(), &strval(align)].concat());
    }
    if has_link_color(block) {
        classes.push(b"has-link-color".to_vec());
    }
    classes
}

fn query_var<C: ThemeContext>(ctx: &mut C, name: &str) -> Value {
    ctx.theme_state()
        .main
        .as_ref()
        .and_then(|main| main.vars.get(&key(name)).cloned())
        .unwrap_or(Value::String(Vec::new()))
}

fn is_singular<C: ThemeContext>(ctx: &mut C) -> bool {
    ctx.theme_state()
        .main
        .as_ref()
        .is_some_and(|main| main.flags.is_singular)
}

/// `$_GET` for the current request.
pub(crate) fn get_params<C: ThemeContext>(ctx: &mut C) -> Result<PhpArray, ThemeError> {
    let uri = ctx.request_uri();
    let query = uri
        .iter()
        .position(|c| *c == b'?')
        .map_or(&[][..], |at| &uri[at + 1..]);
    let query = query
        .iter()
        .position(|c| *c == b'#')
        .map_or(query, |at| &query[..at]);
    Ok(wprs_php::functions::parse_str(query)
        .unwrap_or_else(|| wprs_php::functions::parse_str_arrays(query)))
}

/// The commenter cookies and moderation preview links the comment blocks
/// read: wp_get_current_commenter and wp_get_unapproved_comment_author_email.
pub(crate) fn require_supported_visitor<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    unapproved_comment_author_email(ctx).map(|_| ())
}

/// wp_get_current_commenter() after sanitize_comment_cookies() ran at init:
/// the cookies are slashed (wp_magic_quotes), saved through the
/// pre_comment_author_* chains, unslashed and attribute-escaped (the URL is
/// not escaped).
pub fn current_commenter<C: ThemeContext>(ctx: &mut C) -> Result<crate::Commenter, ThemeError> {
    require_unhooked(
        ctx,
        &["sanitize_comment_cookies", "wp_get_current_commenter"],
    )?;
    use wprs_formatting::comment::{
        addslashes, pre_comment_author_email, pre_comment_author_name, pre_comment_author_url,
        stripslashes,
    };
    let site = option_bytes(ctx, "siteurl")?;
    let hash = wprs_php::functions::md5_hex(&site);
    let cookies = ctx.request_cookies();
    let cookie = |name: String| {
        cookies
            .iter()
            .find(|(n, _)| *n == name.as_bytes())
            .map(|(_, v)| addslashes(v))
    };
    let failed = |e: wprs_formatting::escaping::EscapeError<_>| {
        ThemeError::Unsupported(format!("commenter cookie sanitization: {e:?}"))
    };
    let mut commenter = crate::Commenter::default();
    if let Some(value) = cookie(format!("comment_author_{hash}")) {
        let value = pre_comment_author_name(ctx, &value).map_err(failed)?;
        commenter.author = content::esc_attr(ctx, &stripslashes(&value))?;
    }
    if let Some(value) = cookie(format!("comment_author_email_{hash}")) {
        let value = pre_comment_author_email(ctx, &value).map_err(failed)?;
        commenter.email = content::esc_attr(ctx, &stripslashes(&value))?;
    }
    if let Some(value) = cookie(format!("comment_author_url_{hash}")) {
        let value = pre_comment_author_url(ctx, &value).map_err(failed)?;
        commenter.url = stripslashes(&value);
    }
    Ok(commenter)
}

/// wp_kses( $text, array() ): every tag stripped.
pub(crate) fn kses_strip<C: ThemeContext>(
    ctx: &mut C,
    text_value: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    wprs_formatting::kses::kses_context(ctx, text_value, &Value::Array(PhpArray::new()))
        .map_err(|e| ThemeError::Unsupported(format!("wp_kses: {e:?}")))
}

/// PHP hash_equals: length check, then a comparison without early exit.
fn hash_equals(known: &[u8], user: &[u8]) -> bool {
    known.len() == user.len() && known.iter().zip(user).fold(0, |acc, (a, b)| acc | (a ^ b)) == 0
}

/// comment.php::wp_get_unapproved_comment_author_email.
pub fn unapproved_comment_author_email<C: ThemeContext>(
    ctx: &mut C,
) -> Result<Vec<u8>, ThemeError> {
    let get = get_params(ctx)?;
    let nonempty = |name: &str| get.get(&key(name)).is_some_and(Value::to_bool);
    let mut email = Vec::new();
    if nonempty("unapproved") && nonempty("moderation-hash") {
        let id = get.get(&key("unapproved")).map_or(0, Value::to_int);
        let Some(Value::String(hash)) = get.get(&key("moderation-hash")).cloned() else {
            return unsupported("non-string moderation hashes");
        };
        if let Some(comment) = get_comment(ctx, id)? {
            let date = field(&comment, "comment_date_gmt");
            let expected = ctx.theme_hash(&date)?;
            if hash_equals(&expected, &hash) {
                // strtotime( $comment_date_gmt . '+10 minutes' ) in UTC.
                let posted = std::str::from_utf8(&date)
                    .ok()
                    .and_then(|d| {
                        chrono::NaiveDateTime::parse_from_str(d, "%Y-%m-%d %H:%M:%S").ok()
                    })
                    .ok_or_else(|| ThemeError::Unsupported("invalid comment GMT date".into()))?;
                if ctx.request_time()? < posted.and_utc().timestamp() + 600 {
                    email = field(&comment, "comment_author_email");
                }
            }
        }
    }
    if email.is_empty() || email == b"0" {
        email = current_commenter(ctx)?.email;
    }
    Ok(email)
}

pub fn comment_value(row: &Row) -> Value {
    let mut properties = PhpArray::new();
    for (name, value) in row {
        properties.insert(
            Key::from_bytes(name.as_bytes().to_vec()),
            value.clone().map_or(Value::Null, Value::String),
        );
    }
    Value::Object {
        class: "WP_Comment".into(),
        properties,
    }
}

const QUERY_HOOKS: [&str; 8] = [
    "get_comment",
    "pre_get_comments",
    "comments_pre_query",
    "comments_clauses",
    "the_comments",
    "found_comments_query",
    "parse_comment_query",
    "comment_feed_where",
];

/// get_comment.
pub fn get_comment<C: ThemeContext>(ctx: &mut C, id: i64) -> Result<Option<Row>, ThemeError> {
    if id <= 0 {
        return Ok(None);
    }
    require_unhooked(ctx, &QUERY_HOOKS)?;
    Ok(wprs_query::cache::get_comment(ctx, id)?)
}

/// get_post for a numeric ID.
pub fn get_post<C: ThemeContext>(ctx: &mut C, id: i64) -> Result<Option<Row>, ThemeError> {
    if id <= 0 {
        return Ok(None);
    }
    if let Some(post) = ctx.feed_state().post.clone()
        && post_id(&post) == id
    {
        return Ok(Some(post));
    }
    Ok(wprs_query::cache::get_post(ctx, id)?)
}

/// comments_open.
pub(crate) fn comments_open<C: ThemeContext>(
    ctx: &mut C,
    post: Option<&Row>,
) -> Result<bool, ThemeError> {
    let open = post.is_some_and(|post| field(post, "comment_status") == b"open");
    let id = post.map_or(0, post_id);
    Ok(filter(ctx, "comments_open", Value::Bool(open), &[Value::Int(id)])?.to_bool())
}

/// get_comments_number.
pub(crate) fn get_comments_number<C: ThemeContext>(
    ctx: &mut C,
    post: Option<&Row>,
) -> Result<Value, ThemeError> {
    let count = post.map_or(Value::Int(0), |post| text(&field(post, "comment_count")));
    let id = post.map_or(0, post_id);
    filter(ctx, "get_comments_number", count, &[Value::Int(id)])
}

/// get_comment_type.
pub(crate) fn comment_type<C: ThemeContext>(
    ctx: &mut C,
    comment: &Row,
) -> Result<Vec<u8>, ThemeError> {
    let mut kind = field(comment, "comment_type");
    if kind.is_empty() {
        kind = b"comment".to_vec();
    }
    let id = field(comment, "comment_ID");
    filter_string(
        ctx,
        "get_comment_type",
        &kind,
        &[text(&id), comment_value(comment)],
    )
}

/// get_comment_author.
pub fn comment_author<C: ThemeContext>(ctx: &mut C, comment: &Row) -> Result<Vec<u8>, ThemeError> {
    let mut author = field(comment, "comment_author");
    if author.is_empty() || author == b"0" {
        let user = int(&field(comment, "user_id"));
        author = if user != 0 {
            match wprs_query::cache::get_user_field(ctx, user, "display_name")? {
                Some(name) => name,
                None => b"Anonymous".to_vec(),
            }
        } else {
            b"Anonymous".to_vec()
        };
    }
    let id = field(comment, "comment_ID");
    filter_string(
        ctx,
        "get_comment_author",
        &author,
        &[text(&id), comment_value(comment)],
    )
}

/// get_comment_author_url.
pub fn comment_author_url<C: ThemeContext>(
    ctx: &mut C,
    comment: &Row,
) -> Result<Vec<u8>, ThemeError> {
    let mut url = field(comment, "comment_author_url");
    if url == b"http://" {
        url.clear();
    }
    if !url.is_empty() {
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with(b"http://") || lower.starts_with(b"https://")) {
            return unsupported("comment author URLs outside http(s)");
        }
        url = content::esc_url(ctx, &url)?;
    }
    let id = field(comment, "comment_ID");
    filter_string(
        ctx,
        "get_comment_author_url",
        &url,
        &[text(&id), comment_value(comment)],
    )
}

/// get_comment_date (mysql2date with translation).
pub fn comment_date<C: ThemeContext>(
    ctx: &mut C,
    format: &str,
    comment: &Row,
) -> Result<Vec<u8>, ThemeError> {
    let pattern = if format.is_empty() || format == "0" {
        crate::date::date_format(ctx)?
    } else {
        format.to_string()
    };
    if pattern == "G" || pattern == "U" {
        return unsupported("timestamp comment date formats");
    }
    let date = crate::date::post_datetime(ctx, &field(comment, "comment_date"))?;
    let formatted = crate::date::format(ctx, &date, &pattern)?;
    filter_string(
        ctx,
        "get_comment_date",
        formatted.as_bytes(),
        &[text(format.as_bytes()), comment_value(comment)],
    )
}

pub(crate) fn quote_datetime(bytes: &[u8]) -> Result<String, ThemeError> {
    if bytes.len() != 19
        || !bytes
            .iter()
            .all(|c| c.is_ascii_digit() || matches!(c, b'-' | b':' | b' '))
    {
        return unsupported("non-datetime comment dates in date queries");
    }
    Ok(format!("'{}'", String::from_utf8_lossy(bytes)))
}

/// get_page_of_comment with default arguments.
fn page_of_comment<C: ThemeContext>(
    ctx: &mut C,
    comment: &Row,
    per_page: i64,
) -> Result<Option<i64>, ThemeError> {
    let page = if per_page < 1 {
        1
    } else {
        let max_depth = if option(ctx, "thread_comments")?.to_bool() {
            option(ctx, "thread_comments_depth")?.to_int()
        } else {
            -1
        };
        if max_depth > 1 && field(comment, "comment_parent") != b"0" {
            let parent = int(&field(comment, "comment_parent"));
            return match get_comment(ctx, parent)? {
                Some(parent) => page_of_comment(ctx, &parent, per_page),
                None => Ok(None),
            };
        }
        require_unhooked(ctx, &["get_page_of_comment_query_args"])?;
        let prefix = ctx.table_prefix();
        let post = int(&field(comment, "comment_post_ID"));
        let before = quote_datetime(&field(comment, "comment_date_gmt"))?;
        let approved = approval_clause(ctx)?;
        let sql = format!(
            "SELECT COUNT(*) FROM {prefix}comments WHERE {approved} AND comment_post_ID = {post} AND comment_parent = 0 AND ( {prefix}comments.comment_date_gmt < {before} )"
        );
        let cache_key = format!("page_of_comment:{sql}");
        let older = wprs_query::cache::cached_comment_count(ctx, &cache_key, &sql)?;
        if older == 0 {
            1
        } else {
            (older + 1 + per_page - 1) / per_page
        }
    };
    require_unhooked(ctx, &["get_page_of_comment"])?;
    Ok(Some(page))
}

/// get_comment_link with default arguments outside the comment loop.
pub fn comment_link<C: ThemeContext>(ctx: &mut C, comment: &Row) -> Result<Vec<u8>, ThemeError> {
    let post_id = int(&field(comment, "comment_post_ID"));
    // get_permalink( $comment->comment_post_ID ) is false for a missing post
    // (post 0 would fall back to the global post).
    let (mut link, missing) = match get_post(ctx, post_id)? {
        Some(post) => (content::get_permalink(ctx, &post)?, false),
        None if post_id <= 0 && ctx.feed_state().post.is_some() => {
            return unsupported("comment links for post 0 with a global post");
        }
        None => (Vec::new(), true),
    };
    let page_comments = option(ctx, "page_comments")?.to_bool();
    let per_page = if page_comments {
        option(ctx, "comments_per_page")?
    } else {
        Value::String(Vec::new())
    };
    let in_loop = ctx.theme_state().comments.in_loop;
    let mut cpage = if !per_page.to_bool() {
        0
    } else if in_loop {
        // (int) get_query_var( 'cpage' ).
        ctx.theme_state()
            .main
            .as_ref()
            .and_then(|main| main.vars.get(&key("cpage")).map(Value::to_int))
            .unwrap_or(0)
    } else {
        page_of_comment(ctx, comment, per_page.to_int())?.unwrap_or(0)
    };
    if option_bytes(ctx, "default_comments_page")? == b"oldest" && cpage == 1 {
        cpage = 0;
    }
    let rewrite = wprs_feeds::permalinks::rewrite(ctx)?;
    if cpage != 0 && page_comments {
        link = if rewrite.using_permalinks() {
            [
                wprs_feeds::permalinks::trailingslashit(link).as_slice(),
                rewrite.comments_pagination_base.as_bytes(),
                format!("-{cpage}").as_bytes(),
            ]
            .concat()
        } else {
            // add_query_arg( 'cpage', $cpage, false ) works on REQUEST_URI.
            if missing {
                link = wprs_feeds::FeedContext::request_uri(ctx);
            }
            add_query_arg(ctx, &[(b"cpage".to_vec(), Value::Int(cpage))], &link)?
        };
    }
    if rewrite.using_permalinks() {
        link = wprs_feeds::permalinks::user_trailingslashit(ctx, link, "comment")?;
    }
    link.extend_from_slice(b"#comment-");
    link.extend(field(comment, "comment_ID"));
    filter_string(
        ctx,
        "get_comment_link",
        &link,
        &[
            comment_value(comment),
            Value::Array(PhpArray::new()),
            Value::Int(cpage),
        ],
    )
}

/// get_comment_class + comment_class( '', $id, $post_id, false ).
fn comment_class<C: ThemeContext>(ctx: &mut C, comment: &Row) -> Result<Vec<u8>, ThemeError> {
    let classes = comment_classes(ctx, comment, None)?;
    Ok([b"class=\"".as_slice(), &classes.join(&b' '), b"\""].concat())
}

/// get_comment_class( $css_class, $comment ): the escaped classes, with
/// `extra` (a single class) last.
pub fn comment_classes<C: ThemeContext>(
    ctx: &mut C,
    comment: &Row,
    extra: Option<&[u8]>,
) -> Result<Vec<Vec<u8>>, ThemeError> {
    let mut classes = vec![{
        let kind = field(comment, "comment_type");
        if kind.is_empty() {
            b"comment".to_vec()
        } else {
            kind
        }
    }];
    // Registered comment authors: byuser, comment-author-{nicename} and
    // bypostauthor when the (string) IDs match.
    let user_id = field(comment, "user_id");
    if !user_id.is_empty() && user_id != b"0" {
        let nicename = wprs_query::cache::get_user_field(ctx, int(&user_id), "user_nicename")?;
        if let Some(nicename) = nicename {
            classes.push(b"byuser".to_vec());
            let class = crate::query_loop::sanitize_html_class(ctx, &nicename, &user_id)?;
            classes.push([b"comment-author-".as_slice(), &class].concat());
            if let Some(post) = get_post(ctx, int(&field(comment, "comment_post_ID")))?
                && field(&post, "post_author") == user_id
            {
                classes.push(b"bypostauthor".to_vec());
            }
        }
    }
    let state = &mut ctx.theme_state().comments;
    if state.depth == 0 {
        state.depth = 1;
    }
    if state.alt % 2 != 0 {
        classes.push(b"odd".to_vec());
        classes.push(b"alt".to_vec());
    } else {
        classes.push(b"even".to_vec());
    }
    state.alt += 1;
    if state.depth == 1 {
        if state.thread_alt % 2 != 0 {
            classes.push(b"thread-odd".to_vec());
            classes.push(b"thread-alt".to_vec());
        } else {
            classes.push(b"thread-even".to_vec());
        }
        state.thread_alt += 1;
    }
    classes.push(format!("depth-{}", state.depth).into_bytes());
    if let Some(extra) = extra.filter(|e| !e.is_empty()) {
        classes.push(extra.to_vec());
    }
    let mut class_arr = PhpArray::new();
    for (i, c) in classes.iter().enumerate() {
        class_arr.insert(Key::Int(i as i64), text(c));
    }
    let mut css_class_arr = PhpArray::new();
    if let Some(extra) = extra.filter(|e| !e.is_empty()) {
        css_class_arr.insert(Key::Int(0), text(extra));
    }
    let filtered = apply_filters(
        ctx,
        "comment_class",
        Value::Array(class_arr),
        &[
            Value::Array(css_class_arr),
            text(&field(comment, "comment_ID")),
            text(&field(comment, "comment_post_ID")),
        ],
    );
    let classes: Vec<Vec<u8>> = match filtered {
        Value::Array(arr) => arr.iter().map(|(_, v)| v.to_string_bytes()).collect(),
        _ => classes,
    };
    let mut escaped_classes = Vec::new();
    for class in classes {
        escaped_classes.push(escaped(ctx, &class)?);
    }
    Ok(escaped_classes)
}

/// A comment with its threaded children (WP_Comment::get_children).
pub(crate) struct Thread {
    pub(crate) comment: Row,
    pub(crate) children: Vec<Thread>,
}

/// build_comment_query_vars_from_block for an anonymous visitor.
pub(crate) struct QueryVars {
    pub(crate) post: i64,
    pub(crate) threaded: bool,
    pub(crate) number: i64,
    pub(crate) paged: Option<i64>,
}

const ORDER: &str = "ORDER BY {p}comments.comment_date_gmt ASC, {p}comments.comment_ID ASC";

fn order(prefix: &str) -> String {
    ORDER.replace("{p}", prefix)
}

/// The status clause with include_unapproved: the current user's ID, else
/// wp_get_unapproved_comment_author_email().
fn approval_clause<C: ThemeContext>(ctx: &mut C) -> Result<String, ThemeError> {
    let id = ctx.current_user_id();
    if id != 0 {
        return Ok(format!(
            "( comment_approved = '1' OR ( user_id = {id} AND comment_approved = '0' ) )"
        ));
    }
    let email = unapproved_comment_author_email(ctx)?;
    if email.is_empty() || email == b"0" {
        return Ok("( comment_approved = '1' )".into());
    }
    let email = String::from_utf8(wprs_db::esc_sql(&email))
        .map_err(|_| ThemeError::Unsupported("non-UTF-8 commenter email".into()))?;
    Ok(format!(
        "( comment_approved = '1' OR ( comment_author_email = '{email}' AND comment_approved = '0' ) )"
    ))
}

/// WP_Comment_Query (6.9) excludes the 'note' comment type unless 'all' or
/// 'note' is requested; build_comment_query_vars_from_block requests neither.
const EXCLUDE_NOTES: &str = " AND comment_type NOT IN ('note')";

/// WP_Comment_Query found_comments for the top-level query.
fn found_comments<C: ThemeContext>(ctx: &mut C, vars: &QueryVars) -> Result<i64, ThemeError> {
    require_unhooked(ctx, &QUERY_HOOKS)?;
    let prefix = ctx.table_prefix();
    let approved = approval_clause(ctx)?;
    let mut sql = format!("SELECT COUNT(*) FROM {prefix}comments WHERE {approved}{EXCLUDE_NOTES}");
    if vars.post != 0 {
        sql.push_str(&format!(" AND comment_post_ID = {}", vars.post));
    }
    if vars.threaded {
        sql.push_str(" AND comment_parent = 0");
    }
    let cache_key = format!("found_comments:{sql}");
    Ok(wprs_query::cache::cached_comment_count(
        ctx, &cache_key, &sql,
    )?)
}

/// WP_Comment_Query::$max_num_pages.
pub(crate) fn max_num_pages<C: ThemeContext>(
    ctx: &mut C,
    vars: &QueryVars,
) -> Result<i64, ThemeError> {
    let mut found = found_comments(ctx, vars)?;
    // get_comments() calls set_found_comments() only when the page's
    // LIMIT ( number * ( absint( paged ) - 1 ) ), number returned ids; paged
    // 0 gives a negative offset, a failed query and no ids.
    if vars.number != 0 {
        let paged = vars.paged.unwrap_or(1).unsigned_abs() as i64;
        if paged == 0 || found <= vars.number * (paged - 1) {
            found = 0;
        }
    }
    Ok(if found != 0 && vars.number != 0 {
        (found + vars.number - 1) / vars.number
    } else {
        0
    })
}

pub(crate) fn build_query_vars<C: ThemeContext>(
    ctx: &mut C,
    post: Option<&Row>,
) -> Result<QueryVars, ThemeError> {
    require_supported_visitor(ctx)?;
    let mut vars = QueryVars {
        post: post.map_or(0, post_id),
        threaded: option(ctx, "thread_comments")?.to_bool(),
        number: 0,
        paged: None,
    };
    let page_comments = option(ctx, "page_comments")?;
    if matches!(&page_comments, Value::String(s) if s == b"1")
        || matches!(page_comments, Value::Bool(true))
    {
        let per_page = option(ctx, "comments_per_page")?;
        let default_page = option_bytes(ctx, "default_comments_page")?;
        if !matches!(per_page, Value::Int(_) | Value::String(_)) {
            return unsupported("non-scalar comments_per_page");
        }
        if per_page.to_int() > 0 {
            vars.number = per_page.to_int();
            let page = query_var(ctx, "cpage").to_int();
            if page != 0 {
                vars.paged = Some(page);
            } else if default_page == b"oldest" {
                vars.paged = Some(1);
            } else if default_page == b"newest" {
                let max = max_num_pages(ctx, &vars)?;
                if max != 0 {
                    vars.paged = Some(max);
                }
            }
        }
    }
    Ok(vars)
}

fn ids(rows: &[Row]) -> String {
    rows.iter()
        .map(|row| int(&field(row, "comment_ID")).to_string())
        .collect::<Vec<_>>()
        .join(",")
}

/// WP_Comment_Query::get_comments with fill_descendants for 'threaded'.
pub(crate) fn query_comments<C: ThemeContext>(
    ctx: &mut C,
    vars: &QueryVars,
) -> Result<Vec<Thread>, ThemeError> {
    require_unhooked(ctx, &QUERY_HOOKS)?;
    let prefix = ctx.table_prefix();
    let approved = approval_clause(ctx)?;
    let mut sql = format!("SELECT * FROM {prefix}comments WHERE {approved}{EXCLUDE_NOTES}");
    if vars.post != 0 {
        sql.push_str(&format!(" AND comment_post_ID = {}", vars.post));
    }
    let base = sql.clone();
    if vars.threaded {
        sql.push_str(" AND comment_parent = 0");
    }
    sql.push(' ');
    sql.push_str(&order(&prefix));
    if vars.number != 0 {
        let paged = vars.paged.unwrap_or(1).max(0);
        let offset = vars.number * (paged - 1);
        if offset < 0 {
            return unsupported("negative comment query offsets");
        }
        sql.push_str(&format!(" LIMIT {offset},{}", vars.number));
    }
    let top_key = format!("query_comments:{sql}");
    let top = wprs_query::cache::cached_comment_rows(ctx, &top_key, &sql)?;
    if !vars.threaded {
        return Ok(top
            .into_iter()
            .map(|comment| Thread {
                comment,
                children: Vec::new(),
            })
            .collect());
    }
    // fill_descendants: one query per level of the tree, cached in
    // 'comment-queries' and priming the 'comment' object cache.
    let mut all = top.clone();
    let mut level = top.clone();
    while !level.is_empty() {
        let child_sql = format!(
            "{base} AND comment_parent IN ({}) {}",
            ids(&level),
            order(&prefix)
        );
        let child_key = format!("query_comments_desc:{child_sql}");
        let children = wprs_query::cache::cached_comment_rows(ctx, &child_key, &child_sql)?;
        all.extend(children.iter().cloned());
        level = children;
    }
    // Build the tree in the order the flat list was assembled.
    fn insert(threads: &mut [Thread], parent: &[u8], comment: &Row) -> bool {
        for thread in threads.iter_mut() {
            if field(&thread.comment, "comment_ID") == parent {
                thread.children.push(Thread {
                    comment: comment.clone(),
                    children: Vec::new(),
                });
                return true;
            }
            if insert(&mut thread.children, parent, comment) {
                return true;
            }
        }
        false
    }
    let mut threads = Vec::new();
    for comment in &all {
        let parent = field(comment, "comment_parent");
        if !insert(&mut threads, &parent, comment) {
            threads.push(Thread {
                comment: comment.clone(),
                children: Vec::new(),
            });
        }
    }
    Ok(threads)
}

fn render_error(error: wprs_blocks::render::RenderError) -> ThemeError {
    ThemeError::Unsupported(error.to_string())
}

/// render_block_core_comments (non-legacy).
pub fn comments<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    let Some(post) = context_post(ctx) else {
        return Ok(Vec::new());
    };
    if !comments_open(ctx, Some(&post))? && get_comments_number(ctx, Some(&post))?.to_int() == 0 {
        return Ok(Vec::new());
    }
    let legacy = block.name.as_deref() == Some(b"core/post-comments")
        || attr(block, "legacy").is_some_and(|v| v.to_bool());
    if legacy {
        return unsupported("legacy post comments (comments_template)");
    }
    wprs_blocks::render::render_static(ctx, block).map_err(render_error)
}

/// The heading tag for core/comments-title. block.json types `level` as a
/// number, so anything else falls back to the default instead of reaching the
/// tag name.
fn title_tag(level: Option<&Value>) -> String {
    match level {
        Some(Value::Int(n)) if (1..=6).contains(n) => format!("h{n}"),
        Some(value @ Value::Float(_)) if (1..=6).contains(&value.to_int()) => {
            format!("h{}", value.to_int())
        }
        _ => "h2".into(),
    }
}

/// render_block_core_comments_title.
pub fn title<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    let post = context_post(ctx);
    if let Some(post) = &post
        && content::post_password_required(ctx, post)
    {
        return Ok(Vec::new());
    }
    let align = match attribute(block, &["textAlign"]) {
        Some(value) if value.to_bool() => [b"has-text-align-".as_slice(), &strval(value)].concat(),
        _ => Vec::new(),
    };
    let show_title = attr(block, "showPostTitle").is_some_and(|v| v.to_bool());
    let show_count = attr(block, "showCommentsCount").is_some_and(|v| v.to_bool());
    let attributes = wrapper(ctx, block, &align)?;
    let count = get_comments_number(ctx, post.as_ref())?;
    let title = match &post {
        Some(post) => content::get_the_title(ctx, post)?,
        None => Vec::new(),
    };
    let tag = title_tag(attribute(block, &["level"]));
    let one = matches!(&count, Value::String(s) if s == b"1");
    if matches!(&count, Value::String(s) if s == b"0") {
        return Ok(Vec::new());
    }
    let count_int = count.to_int();
    let number = number_format_i18n(count_int);
    let title_str = String::from_utf8_lossy(&title);
    let heading: Vec<u8> = if show_count {
        if show_title {
            if one {
                let tpl = wprs_feeds::i18n::translate(ctx, "One response to &#8220;%s&#8221;")?;
                wprs_feeds::i18n::sprintf_str(&tpl, &[&title_str]).into_bytes()
            } else {
                let tpl = wprs_feeds::i18n::translate_plural(
                    ctx,
                    "%1$s response to &#8220;%2$s&#8221;",
                    "%1$s responses to &#8220;%2$s&#8221;",
                    count_int,
                )?;
                wprs_feeds::i18n::sprintf_str(&tpl, &[&number, &title_str]).into_bytes()
            }
        } else if one {
            wprs_feeds::i18n::translate(ctx, "One response")?.into_bytes()
        } else {
            let tpl =
                wprs_feeds::i18n::translate_plural(ctx, "%s response", "%s responses", count_int)?;
            wprs_feeds::i18n::sprintf_str(&tpl, &[&number]).into_bytes()
        }
    } else if show_title {
        let tpl = if one {
            wprs_feeds::i18n::translate(ctx, "Response to &#8220;%s&#8221;")?
        } else {
            wprs_feeds::i18n::translate(ctx, "Responses to &#8220;%s&#8221;")?
        };
        wprs_feeds::i18n::sprintf_str(&tpl, &[&title_str]).into_bytes()
    } else if one {
        wprs_feeds::i18n::translate(ctx, "Response")?.into_bytes()
    } else {
        wprs_feeds::i18n::translate(ctx, "Responses")?.into_bytes()
    };
    Ok([
        b"<".as_slice(),
        tag.as_bytes(),
        b" id=\"comments\" ",
        &attributes,
        b">",
        &heading,
        b"</",
        tag.as_bytes(),
        b">",
    ]
    .concat())
}

/// number_format_i18n for the en_US locale.
pub(crate) fn number_format_i18n(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// block_core_comment_template_render_comments.
fn render_comments<C: ThemeContext>(
    ctx: &mut C,
    block: &Block,
    threads: &[Thread],
) -> Result<Vec<u8>, ThemeError> {
    let thread_comments = option(ctx, "thread_comments")?.to_bool();
    let thread_depth = option(ctx, "thread_comments_depth")?.to_int();
    if ctx.theme_state().comments.depth == 0 {
        ctx.theme_state().comments.depth = 1;
    }
    let mut out = Vec::new();
    for thread in threads {
        let id = field(&thread.comment, "comment_ID");
        // A fresh WP_Block without ancestor context; the commentId comes from
        // the render_block_context filter the source adds at priority 1.
        let mut available = PhpArray::new();
        available.insert(key("commentId"), text(&id));
        let saved = std::mem::replace(&mut ctx.render_state().context, available);
        let result = wprs_blocks::render::render_static(ctx, block);
        ctx.render_state().context = saved;
        let mut html = result.map_err(render_error)?;
        let classes = comment_class(ctx, &thread.comment)?;
        if !thread.children.is_empty() && thread_comments {
            let depth = ctx.theme_state().comments.depth;
            if depth < thread_depth {
                ctx.theme_state().comments.depth += 1;
                let inner = render_comments(ctx, block, &thread.children);
                ctx.theme_state().comments.depth -= 1;
                html.extend(b"<ol>");
                html.extend(inner?);
                html.extend(b"</ol>");
            } else {
                html.extend(render_comments(ctx, block, &thread.children)?);
            }
        }
        out.extend(b"<li id=\"comment-");
        out.extend(&id);
        out.extend(b"\" ");
        out.extend(classes);
        out.extend(b">");
        out.extend(html);
        out.extend(b"</li>");
    }
    Ok(out)
}

/// render_block_core_comment_template.
pub fn template<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    let Some(post) = context_post(ctx) else {
        return Ok(Vec::new());
    };
    if content::post_password_required(ctx, &post) {
        return Ok(Vec::new());
    }
    let vars = build_query_vars(ctx, Some(&post))?;
    let mut threads = query_comments(ctx, &vars)?;
    if threads.is_empty() {
        return Ok(Vec::new());
    }
    if option_bytes(ctx, "comment_order")? == b"desc" {
        threads.reverse();
    }
    let attributes = wrapper(ctx, block, b"")?;
    let content = render_comments(ctx, block, &threads)?;
    Ok([b"<ol ".as_slice(), &attributes, b">", &content, b"</ol>"].concat())
}

fn context_comment<C: ThemeContext>(ctx: &mut C) -> Result<Option<Row>, ThemeError> {
    match context(ctx, "commentId") {
        None | Some(Value::Null) => Ok(None),
        Some(id) => get_comment(ctx, id.to_int()),
    }
}

/// get_avatar_data(...)['url'] and found_avatar for a WP_Comment.
fn avatar_data<C: ThemeContext>(
    ctx: &mut C,
    comment: &Row,
    size: i64,
) -> Result<Option<(Vec<u8>, bool)>, ThemeError> {
    require_avatar_data_unhooked(ctx)?;
    let kind = comment_type(ctx, comment)?;
    if kind != b"comment" && kind != b"note" {
        return Ok(None);
    }
    let mut email = Vec::new();
    let user = int(&field(comment, "user_id"));
    if user != 0 {
        if let Some(found) = wprs_query::cache::get_user_field(ctx, user, "user_email")? {
            email = found;
        } else {
            email = field(comment, "comment_author_email");
        }
    } else {
        email = [email, field(comment, "comment_author_email")].concat();
    }
    avatar_url(ctx, &email, size).map(Some)
}

/// is_avatar_comment_type( $comment_type ) (`wp-includes/link-template.php`).
pub fn is_avatar_comment_type<C: ThemeContext>(ctx: &mut C, comment_type: &[u8]) -> bool {
    let mut defaults = PhpArray::new();
    defaults.insert(Key::Int(0), text(b"comment"));
    defaults.insert(Key::Int(1), text(b"note"));
    let allowed = apply_filters(ctx, "get_avatar_comment_types", Value::Array(defaults), &[]);
    match allowed {
        Value::Array(arr) => arr.iter().any(|(_, v)| v.to_string_bytes() == comment_type),
        other => other.to_string_bytes() == comment_type,
    }
}

/// get_avatar_data( $id_or_email, $args ) (`wp-includes/link-template.php`).
pub fn get_avatar_data<C: ThemeContext>(
    ctx: &mut C,
    id_or_email: &Value,
    args_in: PhpArray,
) -> Result<PhpArray, ThemeError> {
    let mut args = PhpArray::new();
    args.insert(key("size"), Value::Int(96));
    args.insert(key("height"), Value::Null);
    args.insert(key("width"), Value::Null);
    let default_opt = wprs_options::get(ctx, "avatar_default", Some(text(b"mystery")))?;
    args.insert(key("default"), default_opt);
    args.insert(key("force_default"), Value::Bool(false));
    let rating_opt = wprs_options::get(ctx, "avatar_rating", Some(text(b"G")))?;
    args.insert(key("rating"), rating_opt);
    args.insert(key("scheme"), Value::Null);
    args.insert(key("processed_args"), Value::Null);
    args.insert(key("extra_attr"), text(b""));
    for (k, v) in args_in.iter() {
        args.insert(k.clone(), v.clone());
    }
    let size = args.get(&key("size")).map_or(96, |v| {
        let n = v.to_int().abs();
        if n == 0 { 96 } else { n }
    });
    args.insert(key("size"), Value::Int(size));
    let height = args
        .get(&key("height"))
        .filter(|v| !matches!(v, Value::Null))
        .map_or(size, |v| {
            let n = v.to_int().abs();
            if n == 0 { size } else { n }
        });
    let width = args
        .get(&key("width"))
        .filter(|v| !matches!(v, Value::Null))
        .map_or(size, |v| {
            let n = v.to_int().abs();
            if n == 0 { size } else { n }
        });
    args.insert(key("height"), Value::Int(height));
    args.insert(key("width"), Value::Int(width));
    let def_val = args
        .get(&key("default"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let norm_def = match def_val.as_slice() {
        b"" | b"mm" | b"mystery" | b"mysteryman" => text(b"mm"),
        b"gravatar_default" => Value::Bool(false),
        other => text(other),
    };
    args.insert(key("default"), norm_def);
    let force_default = args.get(&key("force_default")).is_some_and(Value::to_bool);
    args.insert(key("force_default"), Value::Bool(force_default));
    let rating = args
        .get(&key("rating"))
        .map(|v| v.to_string_bytes().to_ascii_lowercase())
        .unwrap_or_default();
    args.insert(key("rating"), text(&rating));
    args.insert(key("found_avatar"), Value::Bool(false));

    let pre = apply_filters(
        ctx,
        "pre_get_avatar_data",
        Value::Array(args.clone()),
        std::slice::from_ref(id_or_email),
    );
    let mut args = match pre {
        Value::Array(a) => a,
        _ => args,
    };
    if args
        .get(&key("url"))
        .is_some_and(|v| !matches!(v, Value::Null))
    {
        let out = apply_filters(
            ctx,
            "get_avatar_data",
            Value::Array(args.clone()),
            std::slice::from_ref(id_or_email),
        );
        return Ok(match out {
            Value::Array(a) => a,
            _ => args,
        });
    }
    let email = match id_or_email {
        Value::Int(uid) => {
            wprs_query::cache::get_user_field(ctx, *uid, "user_email")?.unwrap_or_default()
        }
        Value::String(s) => {
            if let Ok(uid) = String::from_utf8_lossy(s).parse::<i64>() {
                wprs_query::cache::get_user_field(ctx, uid, "user_email")?.unwrap_or_default()
            } else {
                s.clone()
            }
        }
        _ => Vec::new(),
    };
    let hash = if email.is_empty() || email == b"0" {
        String::new()
    } else {
        use sha2::Digest;
        let trimmed = wprs_formatting::protocols::trim(&email).to_ascii_lowercase();
        sha2::Sha256::digest(&trimmed)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    if !hash.is_empty() {
        args.insert(key("found_avatar"), Value::Bool(true));
    }
    let mut url_args: Vec<(Vec<u8>, Value)> =
        vec![(b"s".to_vec(), text(size.to_string().as_bytes()))];
    if let Some(d) = args.get(&key("default"))
        && d.to_bool()
    {
        let db = d.to_string_bytes();
        url_args.push((
            b"d".to_vec(),
            text(&wprs_formatting::query_arg::rawurlencode(&db)),
        ));
    }
    if force_default {
        url_args.push((b"f".to_vec(), text(b"y")));
    }
    if !rating.is_empty() && rating != b"0" {
        url_args.push((
            b"r".to_vec(),
            text(&wprs_formatting::query_arg::rawurlencode(&rating)),
        ));
    }
    let base = format!("https://secure.gravatar.com/avatar/{hash}");
    let url = add_query_arg(ctx, &url_args, base.as_bytes())?;
    let filtered_url = apply_filters(
        ctx,
        "get_avatar_url",
        Value::String(url),
        &[id_or_email.clone(), Value::Array(args.clone())],
    );
    args.insert(key("url"), filtered_url);
    let out = apply_filters(
        ctx,
        "get_avatar_data",
        Value::Array(args.clone()),
        std::slice::from_ref(id_or_email),
    );
    Ok(match out {
        Value::Array(a) => a,
        _ => args,
    })
}

fn require_avatar_data_unhooked<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    require_unhooked(
        ctx,
        &[
            "pre_get_avatar_data",
            "get_avatar_data",
            "get_avatar_url",
            "get_avatar_comment_types",
        ],
    )
}

/// get_avatar_data(...)['url'] and found_avatar for a user ID: the email
/// comes from get_user_by( 'id' ), empty when there is no such user.
fn user_avatar_data<C: ThemeContext>(
    ctx: &mut C,
    user: i64,
    size: i64,
) -> Result<(Vec<u8>, bool), ThemeError> {
    require_avatar_data_unhooked(ctx)?;
    let email = wprs_query::cache::get_user_field(ctx, user, "user_email")?.unwrap_or_default();
    avatar_url(ctx, &email, size)
}

/// get_avatar_url( $user_id, array( 'size' => $size ) ).
pub fn user_avatar_url<C: ThemeContext>(
    ctx: &mut C,
    user: i64,
    size: i64,
) -> Result<Vec<u8>, ThemeError> {
    Ok(user_avatar_data(ctx, user, size)?.0)
}

/// The Gravatar URL part of get_avatar_data once the email is known.
fn avatar_url<C: ThemeContext>(
    ctx: &mut C,
    email: &[u8],
    size: i64,
) -> Result<(Vec<u8>, bool), ThemeError> {
    let size = if size > 0 { size } else { 96 };
    let mut default = wprs_options::get(ctx, "avatar_default", Some(text(b"mystery")))?;
    if !default.to_bool() {
        default = wprs_options::get(ctx, "avatar_default", Some(text(b"mystery")))?;
    }
    let default: Option<Vec<u8>> = match string(default, "avatar_default")?.as_slice() {
        b"mm" | b"mystery" | b"mysteryman" => Some(b"mm".to_vec()),
        b"gravatar_default" => None,
        b"initials" => return unsupported("initials avatars"),
        other => Some(other.to_vec()),
    };
    let rating = option_bytes(ctx, "avatar_rating")?.to_ascii_lowercase();
    let hash = if email.is_empty() || email == b"0" {
        String::new()
    } else {
        use sha2::Digest;
        let trimmed = wprs_formatting::protocols::trim(email).to_ascii_lowercase();
        sha2::Sha256::digest(&trimmed)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    let found = !hash.is_empty();
    let truthy = |v: &[u8]| !v.is_empty() && v != b"0";
    let mut args: Vec<(Vec<u8>, Value)> = vec![(b"s".to_vec(), text(size.to_string().as_bytes()))];
    if let Some(d) = default.filter(|d| truthy(d)) {
        args.push((
            b"d".to_vec(),
            text(&wprs_formatting::query_arg::rawurlencode(&d)),
        ));
    }
    if truthy(&rating) {
        args.push((
            b"r".to_vec(),
            text(&wprs_formatting::query_arg::rawurlencode(&rating)),
        ));
    }
    let base = format!("https://secure.gravatar.com/avatar/{hash}");
    let url = add_query_arg(ctx, &args, base.as_bytes())?;
    Ok((url, found))
}

/// get_avatar( $email, $size, $default, '', array( 'force_default' => true ) )
/// with show_avatars forced on (options-discussion.php's default avatar
/// picker): the Gravatar URL carries `d` (unless gravatar_default), `f=y`
/// and, for the initials default, the email's local-part initials.
pub fn get_forced_default_avatar<C: ThemeContext>(
    ctx: &mut C,
    email: &[u8],
    size: i64,
    default: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let loading = avatar_loading(ctx, if size > 0 { size } else { 96 })?;
    require_unhooked(ctx, &["pre_get_avatar", "get_avatar"])?;
    require_avatar_data_unhooked(ctx)?;
    let url = |ctx: &mut C, size: i64| -> Result<Vec<u8>, ThemeError> {
        let default: Option<Vec<u8>> = match default {
            b"" => {
                return unsupported("empty forced avatar defaults");
            }
            b"mm" | b"mystery" | b"mysteryman" => Some(b"mm".to_vec()),
            b"gravatar_default" => None,
            other => Some(other.to_vec()),
        };
        let rating = option_bytes(ctx, "avatar_rating")?.to_ascii_lowercase();
        let hash: String = if email.is_empty() || email == b"0" {
            String::new()
        } else {
            use sha2::Digest;
            let trimmed = wprs_formatting::protocols::trim(email).to_ascii_lowercase();
            sha2::Sha256::digest(&trimmed)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        };
        let truthy = |v: &[u8]| !v.is_empty() && v != b"0";
        let mut args: Vec<(Vec<u8>, Value)> =
            vec![(b"s".to_vec(), text(size.to_string().as_bytes()))];
        let initials = default.as_deref() == Some(b"initials".as_slice());
        if let Some(d) = default.filter(|d| truthy(d)) {
            args.push((
                b"d".to_vec(),
                text(&wprs_formatting::query_arg::rawurlencode(&d)),
            ));
        }
        args.push((b"f".to_vec(), text(b"y")));
        if truthy(&rating) {
            args.push((
                b"r".to_vec(),
                text(&wprs_formatting::query_arg::rawurlencode(&rating)),
            ));
        }
        if initials {
            // The name from an email string: the local part with . _ -
            // as spaces.
            let at = email.iter().position(|c| *c == b'@');
            let Some(at) = at else {
                return unsupported("initials avatars for strings without @");
            };
            let name: Vec<u8> = email[..at]
                .iter()
                .map(|c| {
                    if matches!(c, b'.' | b'_' | b'-') {
                        b' '
                    } else {
                        *c
                    }
                })
                .collect();
            if !name.is_ascii() {
                return unsupported("initials avatars for non-ASCII names");
            }
            if !name.is_empty() {
                let initials = if !name.contains(&b' ') {
                    name[..name.len().min(2)].to_vec()
                } else {
                    let last = name.iter().rposition(|c| *c == b' ').unwrap_or(0) + 1;
                    let mut v = vec![name[0]];
                    if let Some(c) = name.get(last) {
                        v.push(*c);
                    }
                    v
                };
                if truthy(&initials) {
                    args.push((
                        b"initials".to_vec(),
                        text(&wprs_formatting::query_arg::rawurlencode(&initials)),
                    ));
                }
            }
        }
        let base = format!("https://secure.gravatar.com/avatar/{hash}");
        add_query_arg(ctx, &args, base.as_bytes())
    };
    let size = if size > 0 { size } else { 96 };
    let url2x = url(ctx, size * 2)?;
    let url = url(ctx, size)?;
    Ok([
        b"<img alt='' src='".as_slice(),
        &content::esc_url(ctx, &url)?,
        b"' srcset='",
        &content::esc_url(ctx, &url2x)?,
        b" 2x' class='",
        format!("avatar avatar-{size} photo avatar-default' height='{size}' width='{size}' ")
            .as_bytes(),
        &loading,
        b"/>",
    ]
    .concat())
}

/// wp_get_loading_optimization_attributes( 'img', $args, 'get_avatar' ) for
/// an avatar rendered outside the_content.
fn avatar_loading<C: ThemeContext>(ctx: &mut C, size: i64) -> Result<Vec<u8>, ThemeError> {
    require_unhooked(
        ctx,
        &[
            "pre_wp_get_loading_optimization_attributes",
            "wp_get_loading_optimization_attributes",
            "wp_loading_optimization_force_header_contexts",
            "wp_lazy_loading_enabled",
        ],
    )?;
    // Inside the_content any other context gets no loading attributes.
    if !ctx.theme_state().rendering_content.is_empty() {
        return Ok(Vec::new());
    }
    let mut attr = PhpArray::new();
    for (name, value) in [
        ("width", Value::Int(size)),
        ("height", Value::Int(size)),
        ("loading", Value::Null),
        ("fetchpriority", Value::Null),
        ("decoding", Value::Null),
    ] {
        attr.insert(Key::from_bytes(name.as_bytes().to_vec()), value);
    }
    let attrs = wprs_feeds::media::wp_get_loading_optimization_attributes(
        ctx,
        "img",
        &attr,
        &text(b"get_avatar"),
    )?;
    let mut out: Vec<Vec<u8>> = Vec::new();
    for (name, allowed) in [
        ("loading", &[b"lazy".as_slice(), b"eager"][..]),
        ("fetchpriority", &[b"high".as_slice(), b"low", b"auto"][..]),
        ("decoding", &[b"async".as_slice(), b"sync", b"auto"][..]),
    ] {
        if let Some(Value::String(v)) = attrs.get(&Key::from_bytes(name.as_bytes().to_vec()))
            && allowed.contains(&v.as_slice())
        {
            out.push([name.as_bytes(), b"='", v, b"'"].concat());
        }
    }
    Ok(out.join(&b' '))
}

/// get_avatar( $comment, $size, '', $alt, array( 'class' => ... ) ).
pub fn get_avatar<C: ThemeContext>(
    ctx: &mut C,
    comment: &Row,
    size: i64,
    alt: &[u8],
    class: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    get_avatar_with(ctx, comment, size, alt, class, b"")
}

/// The `extra_attr` argument precedes the loading optimization attributes.
fn extra_attributes(extra: &[u8], loading: Vec<u8>) -> Vec<u8> {
    match (extra.is_empty(), loading.is_empty()) {
        (true, _) => loading,
        (false, true) => extra.to_vec(),
        (false, false) => [extra, b" ", &loading].concat(),
    }
}

/// get_avatar with `extra_attr`.
pub(crate) fn get_avatar_with<C: ThemeContext>(
    ctx: &mut C,
    comment: &Row,
    size: i64,
    alt: &[u8],
    class: &[u8],
    extra: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let loading = extra_attributes(
        extra,
        avatar_loading(ctx, if size > 0 { size } else { 96 })?,
    );
    require_unhooked(ctx, &["pre_get_avatar", "get_avatar"])?;
    if !option(ctx, "show_avatars")?.to_bool() {
        return Ok(Vec::new());
    }
    let Some((url2x, _)) = avatar_data(ctx, comment, size * 2)? else {
        return Ok(Vec::new());
    };
    let Some((url, found)) = avatar_data(ctx, comment, size)? else {
        return Ok(Vec::new());
    };
    if url.is_empty() {
        return Ok(Vec::new());
    }
    let size = if size > 0 { size } else { 96 };
    let mut classes = format!("avatar avatar-{size} photo").into_bytes();
    if !found {
        classes.extend(b" avatar-default");
    }
    if !class.is_empty() {
        classes.push(b' ');
        classes.extend(class);
    }
    Ok([
        b"<img alt='".as_slice(),
        &escaped(ctx, alt)?,
        b"' src='",
        &content::esc_url(ctx, &url)?,
        b"' srcset='",
        &content::esc_url(ctx, &url2x)?,
        b" 2x' class='",
        &escaped(ctx, &classes)?,
        format!("' height='{size}' width='{size}' ").as_bytes(),
        &loading,
        b"/>",
    ]
    .concat())
}

/// get_avatar( $user_id, $size, '', $alt, array( 'class' => $class ) ); an
/// empty class is get_avatar's default null class.
pub fn get_user_avatar<C: ThemeContext>(
    ctx: &mut C,
    user: i64,
    size: i64,
    alt: &[u8],
    class: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    get_user_avatar_with(ctx, user, size, alt, class, b"")
}

fn get_user_avatar_with<C: ThemeContext>(
    ctx: &mut C,
    user: i64,
    size: i64,
    alt: &[u8],
    class: &[u8],
    extra: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let loading = extra_attributes(
        extra,
        avatar_loading(ctx, if size > 0 { size } else { 96 })?,
    );
    require_unhooked(ctx, &["pre_get_avatar", "get_avatar"])?;
    if !option(ctx, "show_avatars")?.to_bool() {
        return Ok(Vec::new());
    }
    let (url2x, _) = user_avatar_data(ctx, user, size * 2)?;
    let (url, found) = user_avatar_data(ctx, user, size)?;
    if url.is_empty() {
        return Ok(Vec::new());
    }
    let size = if size > 0 { size } else { 96 };
    let mut classes = format!("avatar avatar-{size} photo").into_bytes();
    if !found {
        classes.extend(b" avatar-default");
    }
    if !class.is_empty() {
        classes.push(b' ');
        classes.extend(class);
    }
    Ok([
        b"<img alt='".as_slice(),
        &escaped(ctx, alt)?,
        b"' src='",
        &content::esc_url(ctx, &url)?,
        b"' srcset='",
        &content::esc_url(ctx, &url2x)?,
        b" 2x' class='",
        &escaped(ctx, &classes)?,
        format!("' height='{size}' width='{size}' ").as_bytes(),
        &loading,
        b"/>",
    ]
    .concat())
}

/// get_block_core_avatar_border_attributes: the image classes and the
/// ` style="..."` extra attribute.
fn avatar_border<C: ThemeContext>(
    ctx: &mut C,
    block: &Block,
) -> Result<(Vec<u8>, Vec<u8>), ThemeError> {
    let border = attribute(block, &["style", "border"]).cloned();
    let get = |path: &[&str]| -> Value {
        let mut value = border.clone().unwrap_or(Value::Null);
        for key in path {
            value = match value {
                Value::Array(a) => a
                    .get(&Key::from_bytes(key.as_bytes().to_vec()))
                    .cloned()
                    .unwrap_or(Value::Null),
                _ => Value::Null,
            };
        }
        value
    };
    let mut styles = PhpArray::new();
    let k = |name: &str| Key::from_bytes(name.as_bytes().to_vec());
    for name in ["radius", "style", "width"] {
        let value = get(&[name]);
        if !matches!(value, Value::Null) {
            styles.insert(k(name), value);
        }
    }
    let preset = match attribute(block, &["borderColor"]) {
        Some(value) => {
            let mut preset = b"var:preset|color|".to_vec();
            preset.extend(strval(value));
            Value::String(preset)
        }
        None => Value::Null,
    };
    let color = if preset.to_bool() {
        preset
    } else {
        get(&["color"])
    };
    styles.insert(k("color"), color);
    for side in ["top", "right", "bottom", "left"] {
        let mut entry = PhpArray::new();
        for name in ["color", "style", "width"] {
            entry.insert(k(name), get(&[side, name]));
        }
        styles.insert(k(side), Value::Array(entry));
    }
    let mut input = PhpArray::new();
    input.insert(k("border"), Value::Array(styles));
    let styles = crate::style_engine::get_styles(ctx, &Value::Array(input), None, false, false)?;
    let class = if styles.classnames.is_empty() {
        b"wp-block-avatar__image".to_vec()
    } else {
        [b"wp-block-avatar__image ".as_slice(), &styles.classnames].concat()
    };
    let extra = if styles.css.is_empty() {
        Vec::new()
    } else {
        [b" style=\"".as_slice(), &escaped(ctx, &styles.css)?, b"\""].concat()
    };
    Ok((class, extra))
}

/// render_block_core_avatar for comments.
pub fn avatar<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    let size = attr(block, "size").map_or(96, |v| v.to_int());
    let attributes = wrapper(ctx, block, b"")?;
    // get_block_core_avatar_border_attributes.
    let (class, extra) = avatar_border(ctx, block)?;
    if context(ctx, "commentId").is_none() {
        return author_avatar(ctx, block, size, &attributes, &class, &extra);
    }
    let Some(comment) = context_comment(ctx)? else {
        return Ok(Vec::new());
    };
    let author = field(&comment, "comment_author");
    let avatar_tpl = wprs_feeds::i18n::translate(ctx, "%s Avatar")?;
    let author_str = String::from_utf8_lossy(&author);
    let alt = wprs_feeds::i18n::sprintf_str(&avatar_tpl, &[&author_str]).into_bytes();
    let mut image = get_avatar_with(ctx, &comment, size, &alt, &class, &extra)?;
    let url = field(&comment, "comment_author_url");
    if attr(block, "isLink").is_some_and(|v| v.to_bool()) && !url.is_empty() {
        let target = attr(block, "linkTarget").map_or(Vec::new(), |v| strval(&v));
        let label = if target == b"_blank" {
            let label = format!(
                "({} website link, opens in a new tab)",
                String::from_utf8_lossy(&author)
            );
            [
                b"aria-label=\"".as_slice(),
                &escaped(ctx, label.as_bytes())?,
                b"\"",
            ]
            .concat()
        } else {
            Vec::new()
        };
        image = [
            b"<a href=\"".as_slice(),
            &content::esc_url(ctx, &url)?,
            b"\" target=\"",
            &escaped(ctx, &target)?,
            b"\" ",
            &label,
            b" class=\"wp-block-avatar__link\">",
            &image,
            b"</a>",
        ]
        .concat();
    }
    Ok(wrap("div", &attributes, &image))
}

/// render_block_core_avatar without a commentId: the avatar of the userId
/// attribute, the postId context's post_author or the author query var.
fn author_avatar<C: ThemeContext>(
    ctx: &mut C,
    block: &Block,
    size: i64,
    attributes: &[u8],
    class: &[u8],
    extra: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    // isset( $attributes['userId'] ).
    let user = attr(block, "userId").filter(|v| !matches!(v, Value::Null));
    let author = if let Some(user) = user {
        match user {
            Value::Int(_) | Value::String(_) => user,
            _ => return unsupported("non-scalar avatar userId attributes"),
        }
    } else if let Some(post) = context_post(ctx) {
        // get_post_field( 'post_author', $postId ) in the display context.
        let author = Value::String(field(&post, "post_author"));
        match apply_filters(
            ctx,
            "post_author",
            author,
            &[Value::Int(post_id(&post)), text(b"display")],
        ) {
            value @ (Value::String(_) | Value::Int(_)) => value,
            _ => return unsupported("non-scalar post_author filter results"),
        }
    } else {
        query_var(ctx, "author")
    };
    // empty( $author_id ).
    if !author.to_bool() {
        return Ok(Vec::new());
    }
    // get_avatar_data reads a numeric ID through absint(); anything else is
    // an email, a hash URL or an object.
    let author_id = author.to_int();
    if author_id <= 0 || strval(&author) != author_id.to_string().as_bytes() {
        return unsupported("non-canonical avatar author IDs");
    }
    // get_the_author_meta( 'display_name', $author_id ).
    let name =
        wprs_query::cache::get_user_field(ctx, author_id, "display_name")?.unwrap_or_default();
    let name = match apply_filters(
        ctx,
        "get_the_author_display_name",
        Value::String(name),
        &[author.clone(), author.clone()],
    ) {
        Value::String(s) => s,
        _ => return unsupported("author display name coercion"),
    };
    let avatar_tpl = wprs_feeds::i18n::translate(ctx, "%s Avatar")?;
    let name_str = String::from_utf8_lossy(&name);
    let alt = wprs_feeds::i18n::sprintf_str(&avatar_tpl, &[&name_str]).into_bytes();
    let mut image = get_user_avatar_with(ctx, author_id, size, &alt, class, extra)?;
    if attr(block, "isLink").is_some_and(|v| v.to_bool()) {
        let target = attr(block, "linkTarget").map_or(Vec::new(), |v| strval(&v));
        let label = if target == b"_blank" {
            let label = [
                b"(".as_slice(),
                &name,
                b" author archive, opens in a new tab)",
            ]
            .concat();
            [b"aria-label=\"".as_slice(), &escaped(ctx, &label)?, b"\""].concat()
        } else {
            Vec::new()
        };
        let url = wprs_feeds::permalinks::get_author_posts_url(ctx, author_id, b"")?;
        image = [
            b"<a href=\"".as_slice(),
            &content::esc_url(ctx, &url)?,
            b"\" target=\"",
            &escaped(ctx, &target)?,
            b"\" ",
            &label,
            b" class=\"wp-block-avatar__link\">",
            &image,
            b"</a>",
        ]
        .concat();
    }
    Ok(wrap("div", attributes, &image))
}

/// render_block_core_comment_date.
pub fn date<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    if context(ctx, "commentId").is_none() {
        return Ok(Vec::new());
    }
    let Some(comment) = context_comment(ctx)? else {
        return Ok(Vec::new());
    };
    let class: &[u8] = if has_link_color(block) {
        b"has-link-color"
    } else {
        b""
    };
    let attributes = wrapper(ctx, block, class)?;
    let format = match attribute(block, &["format"]) {
        Some(Value::String(s)) if s == b"human-diff" => {
            return unsupported("human-diff comment dates");
        }
        Some(value) if value.to_bool() => String::from_utf8_lossy(&strval(value)).into_owned(),
        _ => String::new(),
    };
    let mut formatted = comment_date(ctx, &format, &comment)?;
    let link = comment_link(ctx, &comment)?;
    if attr(block, "isLink").is_some_and(|v| v.to_bool()) {
        formatted = [
            b"<a href=\"".as_slice(),
            &content::esc_url(ctx, &link)?,
            b"\">",
            &formatted,
            b"</a>",
        ]
        .concat();
    }
    let datetime = comment_date(ctx, "c", &comment)?;
    Ok([
        b"<div ".as_slice(),
        &attributes,
        b"><time datetime=\"",
        &escaped(ctx, &datetime)?,
        b"\">",
        &formatted,
        b"</time></div>",
    ]
    .concat())
}

/// render_block_core_comment_author_name.
pub fn author_name<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    if context(ctx, "commentId").is_none() {
        return Ok(Vec::new());
    }
    let comment = context_comment(ctx)?;
    require_supported_visitor(ctx)?;
    let Some(comment) = comment else {
        return Ok(Vec::new());
    };
    let classes = align_classes(block).join(&b' ');
    let attributes = wrapper(ctx, block, &classes)?;
    let mut author = comment_author(ctx, &comment)?;
    let link = comment_author_url(ctx, &comment)?;
    let target = attr(block, "linkTarget").map_or(Vec::new(), |v| strval(&v));
    if !link.is_empty()
        && link != b"0"
        && attr(block, "isLink").is_some_and(|v| v.to_bool())
        && !target.is_empty()
        && target != b"0"
    {
        author = [
            b"<a rel=\"external nofollow ugc\" href=\"".as_slice(),
            &content::esc_url(ctx, &link)?,
            b"\" target=\"",
            &escaped(ctx, &target)?,
            b"\" >",
            &author,
            b"</a>",
        ]
        .concat();
    }
    if field(&comment, "comment_approved") == b"0" && !show_pending_links(ctx)? {
        author = kses_strip(ctx, &author)?;
    }
    Ok(wrap("div", &attributes, &author))
}

/// `$show_pending_links`: the commenter cookie names an author.
pub(crate) fn show_pending_links<C: ThemeContext>(ctx: &mut C) -> Result<bool, ThemeError> {
    let author = current_commenter(ctx)?.author;
    Ok(!author.is_empty() && author != b"0")
}

/// render_block_core_comment_content.
pub fn comment_content<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    if context(ctx, "commentId").is_none() {
        return Ok(Vec::new());
    }
    let comment = context_comment(ctx)?;
    require_supported_visitor(ctx)?;
    let Some(comment) = comment else {
        return Ok(Vec::new());
    };
    let value = comment_value(&comment);
    let text_value = filter(
        ctx,
        "get_comment_text",
        text(&field(&comment, "comment_content")),
        &[value.clone(), Value::Array(PhpArray::new())],
    )?;
    if !text_value.to_bool() {
        return Ok(Vec::new());
    }
    let text_value = string(text_value, "get_comment_text")?;
    let mut rendered = content::comment_text(ctx, &text_value, value)?;
    let mut note = Vec::new();
    if field(&comment, "comment_approved") == b"0" {
        let commenter = current_commenter(ctx)?;
        note.extend_from_slice(b"<p><em class=\"comment-awaiting-moderation\">");
        note.extend_from_slice(if commenter.email.is_empty() || commenter.email == b"0" {
            b"Your comment is awaiting moderation. This is a preview; your comment will be visible after it has been approved.".as_slice()
        } else {
            b"Your comment is awaiting moderation.".as_slice()
        });
        note.extend_from_slice(b"</em></p>");
        if !show_pending_links(ctx)? {
            rendered = kses_strip(ctx, &rendered)?;
        }
    }
    let classes = align_classes(block).join(&b' ');
    let attributes = wrapper(ctx, block, &classes)?;
    Ok(wrap("div", &attributes, &[note, rendered].concat()))
}

/// render_block_core_comment_edit_link: current_user_can( 'edit_comment' )
/// is false for anonymous visitors.
pub fn edit_link<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    let Some(id) = context(ctx, "commentId") else {
        return Ok(Vec::new());
    };
    if !ctx.theme_can("edit_comment", std::slice::from_ref(&id))? {
        return Ok(Vec::new());
    }
    let link = site_url(
        ctx,
        format!("/wp-admin/comment.php?action=editcomment&c={}", id.to_int()).as_bytes(),
    )?;
    let link = filter_string(ctx, "get_edit_comment_link", &link, &[id])?;
    let classes = align_classes(block).join(&b' ');
    let attrs = wrapper(ctx, block, &classes)?;
    let target = match attr(block, "linkTarget") {
        Some(Value::String(s)) if !s.is_empty() => {
            [b"target=\"".as_slice(), &escaped(ctx, &s)?, b"\""].concat()
        }
        _ => Vec::new(),
    };
    Ok(wrap(
        "div",
        &attrs,
        &[
            b"<a href=\"".as_slice(),
            &content::esc_url(ctx, &link)?,
            b"\" ",
            &target,
            b">Edit</a>",
        ]
        .concat(),
    ))
}

/// get_comment_reply_link( array( 'depth' => ..., 'max_depth' => ... ), $comment ).
fn reply_link<C: ThemeContext>(
    ctx: &mut C,
    comment: &Row,
    depth: i64,
    max_depth: i64,
) -> Result<Option<Vec<u8>>, ThemeError> {
    reply_link_with(ctx, comment, depth, max_depth, b"comment", b"", b"")
}

/// get_comment_reply_link( $args, $comment ) with `add_below`, `before` and
/// `after`; the other arguments are the defaults.
pub fn reply_link_with<C: ThemeContext>(
    ctx: &mut C,
    comment: &Row,
    depth: i64,
    max_depth: i64,
    add_below: &[u8],
    before: &[u8],
    after: &[u8],
) -> Result<Option<Vec<u8>>, ThemeError> {
    if depth == 0 || max_depth <= depth {
        return Ok(None);
    }
    let post = int(&field(comment, "comment_post_ID"));
    let Some(post) = get_post(ctx, post)? else {
        return unsupported("reply links without a post");
    };
    if !comments_open(ctx, Some(&post))? {
        return Ok(None);
    }
    let permalink = if option(ctx, "page_comments")?.to_bool() {
        let link = comment_link(ctx, comment)?;
        let anchor = [b"#comment-".as_slice(), &field(comment, "comment_ID")].concat();
        content::replace(&link, &anchor, b"")
    } else {
        content::get_permalink(ctx, &post)?
    };
    let reply_text_default = wprs_feeds::i18n::translate_context(ctx, "Reply", "verb")?;
    let reply_to_text_default = wprs_feeds::i18n::translate(ctx, "Reply to %s")?;
    let login_text_default = wprs_feeds::i18n::translate(ctx, "Log in to Reply")?;
    let mut reply_args = PhpArray::new();
    reply_args.insert(key("add_below"), text(add_below));
    reply_args.insert(key("respond_id"), text(b"respond"));
    reply_args.insert(key("reply_text"), text(reply_text_default.as_bytes()));
    reply_args.insert(key("reply_to_text"), text(reply_to_text_default.as_bytes()));
    reply_args.insert(key("login_text"), text(login_text_default.as_bytes()));
    reply_args.insert(key("max_depth"), Value::Int(max_depth));
    reply_args.insert(key("depth"), Value::Int(depth));
    reply_args.insert(key("before"), text(before));
    reply_args.insert(key("after"), text(after));
    let filtered_args = apply_filters(
        ctx,
        "comment_reply_link_args",
        Value::Array(reply_args.clone()),
        &[comment_value(comment), content::post_value(&post)],
    );
    let reply_args = match filtered_args {
        Value::Array(a) => a,
        _ => reply_args,
    };
    let add_below_val = reply_args
        .get(&key("add_below"))
        .map(Value::to_string_bytes)
        .unwrap_or_else(|| add_below.to_vec());
    let respond_id_val = reply_args
        .get(&key("respond_id"))
        .map(Value::to_string_bytes)
        .unwrap_or_else(|| b"respond".to_vec());
    let reply_text_val = reply_args
        .get(&key("reply_text"))
        .map(Value::to_string_bytes)
        .unwrap_or_else(|| reply_text_default.as_bytes().to_vec());
    let reply_to_tpl_val = reply_args
        .get(&key("reply_to_text"))
        .map(Value::to_string_bytes)
        .unwrap_or_else(|| reply_to_text_default.as_bytes().to_vec());
    let before_val = reply_args
        .get(&key("before"))
        .map(Value::to_string_bytes)
        .unwrap_or_else(|| before.to_vec());
    let after_val = reply_args
        .get(&key("after"))
        .map(Value::to_string_bytes)
        .unwrap_or_else(|| after.to_vec());
    let link = if ctx.current_user_id() == 0 && option(ctx, "comment_registration")?.to_bool() {
        let login_text = reply_args
            .get(&key("login_text"))
            .map(Value::to_string_bytes)
            .unwrap_or_else(|| login_text_default.as_bytes().to_vec());
        let siteurl = site_url(ctx, b"")?;
        let redirect = content::get_permalink(ctx, &post)?;
        let login = crate::loginout::login_url(ctx, &siteurl, &redirect)?;
        [
            b"<a rel=\"nofollow\" class=\"comment-reply-login\" href=\"".as_slice(),
            &content::esc_url(ctx, &login)?,
            b"\">",
            &login_text,
            b"</a>",
        ]
        .concat()
    } else {
        let id = field(comment, "comment_ID");
        let author = comment_author(ctx, comment)?;
        let reply_to = wprs_feeds::i18n::sprintf_str(
            &String::from_utf8_lossy(&reply_to_tpl_val),
            &[&String::from_utf8_lossy(&author)],
        )
        .into_bytes();
        let mut data = Vec::new();
        for (name, value) in [
            ("commentid", id.clone()),
            ("postid", post_id(&post).to_string().into_bytes()),
            (
                "belowelement",
                [add_below_val.as_slice(), b"-", &id].concat(),
            ),
            ("respondelement", respond_id_val.clone()),
            ("replyto", reply_to.clone()),
        ] {
            data.extend(format!(" data-{name}=\"").as_bytes());
            data.extend(escaped(ctx, &value)?);
            data.push(b'"');
        }
        let data = wprs_formatting::protocols::trim(&data).to_vec();
        let href = add_query_arg(
            ctx,
            &[
                (b"replytocom".to_vec(), text(&id)),
                (b"unapproved".to_vec(), Value::Bool(false)),
                (b"moderation-hash".to_vec(), Value::Bool(false)),
            ],
            &permalink,
        )?;
        [
            b"<a rel=\"nofollow\" class=\"comment-reply-link\" href=\"".as_slice(),
            &content::esc_url(ctx, &href)?,
            b"#",
            &respond_id_val,
            b"\" ",
            &data,
            b" aria-label=\"",
            &escaped(ctx, &reply_to)?,
            b"\">",
            &reply_text_val,
            b"</a>",
        ]
        .concat()
    };
    let link = [before_val.as_slice(), &link, after_val.as_slice()].concat();
    let filtered = filter(
        ctx,
        "comment_reply_link",
        text(&link),
        &[
            Value::Array(reply_args),
            comment_value(comment),
            content::post_value(&post),
        ],
    )?;
    Ok(Some(string(filtered, "comment_reply_link")?))
}

/// render_block_core_comment_reply_link.
pub fn reply<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    if context(ctx, "commentId").is_none() {
        return Ok(Vec::new());
    }
    if !option(ctx, "thread_comments")?.to_bool() {
        return Ok(Vec::new());
    }
    let Some(comment) = context_comment(ctx)? else {
        return Ok(Vec::new());
    };
    let mut depth = 1;
    let max_depth = option(ctx, "thread_comments_depth")?.to_int();
    let mut parent = int(&field(&comment, "comment_parent"));
    while parent != 0 {
        depth += 1;
        let Some(row) = get_comment(ctx, parent)? else {
            return unsupported("comment reply depth with a missing ancestor");
        };
        parent = int(&field(&row, "comment_parent"));
    }
    let Some(link) = reply_link(ctx, &comment, depth, max_depth)? else {
        return Ok(Vec::new());
    };
    if link.is_empty() || link == b"0" {
        return Ok(Vec::new());
    }
    let classes = align_classes(block).join(&b' ');
    let attributes = wrapper(ctx, block, &classes)?;
    Ok(wrap("div", &attributes, &link))
}

/// render_block_core_comments_pagination.
pub fn pagination<C: ThemeContext>(
    ctx: &mut C,
    block: &Block,
    inner: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    if wprs_formatting::protocols::trim(inner).is_empty() {
        return Ok(Vec::new());
    }
    if let Some(post) = context_post(ctx)
        && content::post_password_required(ctx, &post)
    {
        return Ok(Vec::new());
    }
    let class: &[u8] = if has_link_color(block) {
        b"has-link-color"
    } else {
        b""
    };
    let aria = wprs_feeds::i18n::translate(ctx, "Comments pagination")?;
    let attributes = wrapper_with_aria(ctx, block, class, Some(aria.as_bytes()))?;
    Ok(wrap("nav", &attributes, inner))
}

/// get_comments_pagination_arrow.
fn arrow<C: ThemeContext>(ctx: &mut C, next: bool) -> Option<Vec<u8>> {
    let kind = match context(ctx, "comments/paginationArrow") {
        Some(Value::String(s)) => s,
        _ => return None,
    };
    let symbol = match (kind.as_slice(), next) {
        (b"arrow", true) => "→",
        (b"arrow", false) => "←",
        (b"chevron", true) => "»",
        (b"chevron", false) => "«",
        _ => return None,
    };
    let direction = if next { "next" } else { "previous" };
    let kind = String::from_utf8_lossy(&kind);
    Some(
        format!("<span class='wp-block-comments-pagination-{direction}-arrow is-arrow-{kind}' aria-hidden='true'>{symbol}</span>")
            .into_bytes(),
    )
}

/// link-template.php::get_comments_pagenum_link for the global post.
pub(crate) fn comments_pagenum_link<C: ThemeContext>(
    ctx: &mut C,
    pagenum: i64,
    max_page: i64,
) -> Result<Vec<u8>, ThemeError> {
    let Some(post) = ctx.feed_state().post.clone() else {
        return unsupported("comment page links without a global post");
    };
    comments_pagenum_link_for(ctx, &post, pagenum, max_page)
}

/// get_comments_pagenum_link( $pagenum, $max_page ) with `$post` as the
/// global post.
pub fn comments_pagenum_link_for<C: ThemeContext>(
    ctx: &mut C,
    post: &Row,
    pagenum: i64,
    max_page: i64,
) -> Result<Vec<u8>, ThemeError> {
    let mut result = content::get_permalink(ctx, post)?;
    let add = if option_bytes(ctx, "default_comments_page")? == b"newest" {
        pagenum != max_page
    } else {
        pagenum > 1
    };
    if add {
        let rewrite = wprs_feeds::permalinks::rewrite(ctx)?;
        result = if rewrite.using_permalinks() {
            let link = [
                wprs_feeds::permalinks::trailingslashit(result).as_slice(),
                rewrite.comments_pagination_base.as_bytes(),
                format!("-{pagenum}").as_bytes(),
            ]
            .concat();
            wprs_feeds::permalinks::user_trailingslashit(ctx, link, "commentpaged")?
        } else {
            add_query_arg(ctx, &[(b"cpage".to_vec(), Value::Int(pagenum))], &result)?
        };
    }
    result.extend(b"#comments");
    filter_string(ctx, "get_comments_pagenum_link", &result, &[])
}

/// The `&` escaping get_{next,previous}_comments_link applies to labels.
fn escape_label(label: &[u8]) -> Result<Vec<u8>, ThemeError> {
    Ok(
        wprs_php::pcre::preg_replace(b"/&([^#])(?![a-z]{1,8};)/i", b"&#038;$1", label, None)
            .map_err(|e| ThemeError::Unsupported(format!("{e:?}")))?
            .0,
    )
}

fn label<C: ThemeContext>(
    ctx: &mut C,
    block: &Block,
    default: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let label = match attribute(block, &["label"]) {
        Some(value) if value.to_bool() => strval(value),
        _ => default.to_vec(),
    };
    esc_html(ctx, &label)
}

/// get_previous_comments_link( $label, $page ).
pub fn get_previous_comments_link<C: ThemeContext>(
    ctx: &mut C,
    label: Option<&str>,
    page: Option<i64>,
) -> Result<Option<Vec<u8>>, ThemeError> {
    if !is_singular(ctx) {
        return Ok(None);
    }
    let page = match page {
        Some(p) => p,
        None => query_var(ctx, "cpage").to_int(),
    };
    if page <= 1 {
        return Ok(None);
    }
    let previous_page = page - 1;
    let label = match label {
        Some(l) if !l.is_empty() && l != "0" => l.as_bytes(),
        _ => b"&laquo; Older Comments",
    };
    let filtered = wprs_hooks::apply_filters(
        ctx,
        "previous_comments_link_attributes",
        Value::String(Vec::new()),
        &[],
    );
    let attr = match filtered {
        Value::String(s) => s,
        Value::Null | Value::Bool(false) => Vec::new(),
        other => other.to_string_bytes(),
    };
    let href = comments_pagenum_link(ctx, previous_page, 0)?;
    Ok(Some(
        [
            b"<a href=\"".as_slice(),
            &content::esc_url(ctx, &href)?,
            b"\" ",
            &attr,
            b">",
            &escape_label(label)?,
            b"</a>",
        ]
        .concat(),
    ))
}

/// get_next_comments_link( $label, $max_page, $page ).
pub fn get_next_comments_link<C: ThemeContext>(
    ctx: &mut C,
    label: Option<&str>,
    max_page: i64,
    page: Option<i64>,
) -> Result<Option<Vec<u8>>, ThemeError> {
    if !is_singular(ctx) {
        return Ok(None);
    }
    let page = match page {
        Some(p) if p != 0 => p,
        Some(_) => 1,
        None => {
            let v = query_var(ctx, "cpage").to_int();
            if v != 0 { v } else { 1 }
        }
    };
    let next_page = page + 1;
    let max_page = if max_page != 0 {
        max_page
    } else {
        ctx.theme_state().classic.comments.max_pages
    };
    if next_page > max_page {
        return Ok(None);
    }
    let label = match label {
        Some(l) if !l.is_empty() && l != "0" => l.as_bytes(),
        _ => b"Newer Comments &raquo;",
    };
    let filtered = wprs_hooks::apply_filters(
        ctx,
        "next_comments_link_attributes",
        Value::String(Vec::new()),
        &[],
    );
    let attr = match filtered {
        Value::String(s) => s,
        Value::Null | Value::Bool(false) => Vec::new(),
        other => other.to_string_bytes(),
    };
    let href = comments_pagenum_link(ctx, next_page, max_page)?;
    Ok(Some(
        [
            b"<a href=\"".as_slice(),
            &content::esc_url(ctx, &href)?,
            b"\" ",
            &attr,
            b">",
            &escape_label(label)?,
            b"</a>",
        ]
        .concat(),
    ))
}

/// render_block_core_comments_pagination_previous.
pub fn previous<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    let default_older = wprs_feeds::i18n::translate(ctx, "Older Comments")?;
    let mut label = label(ctx, block, default_older.as_bytes())?;
    if let Some(arrow) = arrow(ctx, false) {
        label = [arrow, label].concat();
    }
    require_unhooked(ctx, &["previous_comments_link_attributes"])?;
    let post = context_post(ctx);
    let vars = build_query_vars(ctx, post.as_ref())?;
    if !is_singular(ctx) {
        return Ok(Vec::new());
    }
    let page = match vars.paged {
        Some(page) => page,
        None => query_var(ctx, "cpage").to_int(),
    };
    if page <= 1 {
        return Ok(Vec::new());
    }
    // The block's filter returns get_block_wrapper_attributes().
    let attributes = wrapper(ctx, block, b"")?;
    let href = comments_pagenum_link(ctx, page - 1, 0)?;
    Ok([
        b"<a href=\"".as_slice(),
        &content::esc_url(ctx, &href)?,
        b"\" ",
        &attributes,
        b">",
        &escape_label(&label)?,
        b"</a>",
    ]
    .concat())
}

/// render_block_core_comments_pagination_next.
pub fn next<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    let Some(post) = context_post(ctx) else {
        return Ok(Vec::new());
    };
    let vars = build_query_vars(ctx, Some(&post))?;
    let max_page = max_num_pages(ctx, &vars)?;
    let default_newer = wprs_feeds::i18n::translate(ctx, "Newer Comments")?;
    let mut label = label(ctx, block, default_newer.as_bytes())?;
    if let Some(arrow) = arrow(ctx, true) {
        label.extend(arrow);
    }
    require_unhooked(ctx, &["next_comments_link_attributes"])?;
    if !is_singular(ctx) {
        return Ok(Vec::new());
    }
    let page = match vars.paged {
        Some(page) => Value::Int(page),
        None => query_var(ctx, "cpage"),
    };
    let page = if page.to_bool() { page.to_int() } else { 1 };
    let next_page = page + 1;
    // $wp_query->max_num_comment_pages and get_comment_pages_count() are 0
    // in block themes, which never run comments_template().
    if next_page > max_page {
        return Ok(Vec::new());
    }
    let attributes = wrapper(ctx, block, b"")?;
    let href = comments_pagenum_link(ctx, next_page, max_page)?;
    Ok([
        b"<a href=\"".as_slice(),
        &content::esc_url(ctx, &href)?,
        b"\" ",
        &attributes,
        b">",
        &escape_label(&label)?,
        b"</a>",
    ]
    .concat())
}

/// render_block_core_comments_pagination_numbers with paginate_comments_links.
/// paginate_comments_links()'s default `base`: the comment page permalink
/// pattern on pretty permalinks, else `add_query_arg( 'cpage', '%#%' )`.
pub(crate) fn comments_pagination_base<C: ThemeContext>(
    ctx: &mut C,
    post: &Row,
) -> Result<Vec<u8>, ThemeError> {
    let uri = ctx.request_uri();
    let rewrite = wprs_feeds::permalinks::rewrite(ctx)?;
    Ok(if rewrite.using_permalinks() {
        // trailingslashit( get_permalink() ) . 'comment-page-%#%'.
        let permalink = content::get_permalink(ctx, post)?;
        let link = [
            wprs_feeds::permalinks::trailingslashit(permalink).as_slice(),
            rewrite.comments_pagination_base.as_bytes(),
            b"-%#%",
        ]
        .concat();
        wprs_feeds::permalinks::user_trailingslashit(ctx, link, "commentpaged")?
    } else {
        add_query_arg(ctx, &[(b"cpage".to_vec(), text(b"%#%"))], &uri)?
    })
}

pub fn numbers<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    let Some(post) = context_post(ctx) else {
        return Ok(Vec::new());
    };
    let vars = build_query_vars(ctx, Some(&post))?;
    let total = max_num_pages(ctx, &vars)?;
    let current = vars.paged.unwrap_or(0);
    if !is_singular(ctx) {
        return Ok(Vec::new());
    }
    if total < 2 {
        return Ok(Vec::new());
    }
    require_unhooked(
        ctx,
        &[
            "get_pagenum_link",
            "wp_parse_str",
            "paginate_links",
            "paginate_links_output",
        ],
    )?;
    let uri = ctx.request_uri();
    let base = comments_pagination_base(ctx, &post)?;
    // paginate_links merges the query arguments of get_pagenum_link() that
    // the base does not set; on plain permalinks that is the request query
    // without `paged`.
    let request = add_query_arg(ctx, &[(b"paged".to_vec(), Value::Bool(false))], &uri)?;
    let mut add_args: Vec<(Vec<u8>, Value)> = Vec::new();
    if let Some(at) = request.iter().position(|c| *c == b'?') {
        let query = &request[at + 1..];
        let query = query
            .iter()
            .position(|c| *c == b'?')
            .map_or(query, |end| &query[..end]);
        let Some(mut url_args) = wprs_php::functions::parse_str(query) else {
            return unsupported("unparseable pagination query string");
        };
        let format_query = base
            .iter()
            .position(|c| *c == b'?')
            .map_or(&[][..], |at| &base[at + 1..]);
        let format_query = format_query
            .iter()
            .position(|c| *c == b'?')
            .map_or(format_query, |end| &format_query[..end]);
        let Some(format_args) = wprs_php::functions::parse_str(format_query) else {
            return unsupported("unparseable pagination base");
        };
        for (name, _) in format_args.iter() {
            url_args.remove(name);
        }
        let encoded = wprs_formatting::query_arg::urlencode_flat(&url_args)
            .map_err(|e| ThemeError::Unsupported(e.0.into()))?;
        for (k, v) in encoded.iter() {
            let k = match k {
                Key::String(s) => s.clone(),
                Key::Int(n) => n.to_string().into_bytes(),
            };
            add_args.push((k, v.clone()));
        }
    }
    let (end, mid) = (1, 2);
    let mut links: Vec<Vec<u8>> = Vec::new();
    let mut dots = false;
    for n in 1..=total {
        if n == current {
            links.push(
                format!(
                    "<span aria-current=\"page\" class=\"page-numbers current\">{}</span>",
                    number_format_i18n(n)
                )
                .into_bytes(),
            );
            dots = true;
        } else if n <= end
            || (current != 0 && n >= current - mid && n <= current + mid)
            || n > total - end
        {
            let mut link = content::replace(&base, b"%_%", b"");
            link = content::replace(&link, b"%#%", n.to_string().as_bytes());
            if !add_args.is_empty() {
                link = add_query_arg(ctx, &add_args, &link)?;
            }
            link.extend(b"#comments");
            let href = content::esc_url(ctx, &link)?;
            links.push(
                [
                    b"<a class=\"page-numbers\" href=\"".as_slice(),
                    &href,
                    b"\">",
                    number_format_i18n(n).as_bytes(),
                    b"</a>",
                ]
                .concat(),
            );
            dots = true;
        } else if dots {
            links.push(b"<span class=\"page-numbers dots\">&hellip;</span>".to_vec());
            dots = false;
        }
    }
    let content = links.join(&b'\n');
    if content.is_empty() {
        return Ok(Vec::new());
    }
    let attributes = wrapper(ctx, block, b"")?;
    Ok(wrap("div", &attributes, &content))
}

/// _get_comment_reply_id.
pub(crate) fn reply_id<C: ThemeContext>(ctx: &mut C, post: &Row) -> Result<i64, ThemeError> {
    let get = get_params(ctx)?;
    let Some(value) = get.get(&key("replytocom")) else {
        return Ok(0);
    };
    let raw = strval(value);
    let numeric = {
        let s = String::from_utf8_lossy(&raw);
        let t = s.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
        !t.is_empty() && t.parse::<f64>().is_ok() && !t.ends_with(char::is_whitespace)
    };
    if !numeric {
        return Ok(0);
    }
    let id = value.to_int();
    let Some(comment) = get_comment(ctx, id)? else {
        return Ok(0);
    };
    if int(&field(&comment, "comment_approved")) == 0
        || post_id(post) != int(&field(&comment, "comment_post_ID"))
    {
        return Ok(0);
    }
    Ok(id)
}

/// site_url( $path ) with the default scheme on an http request.
pub(crate) fn site_url<C: ThemeContext>(ctx: &mut C, path: &[u8]) -> Result<Vec<u8>, ThemeError> {
    let mut url = option_bytes(ctx, "siteurl")?;
    if !(url.starts_with(b"http://") || url.starts_with(b"https://")) {
        return unsupported("non-HTTP(S) siteurl for site_url");
    }
    if !path.is_empty() && path != b"0" {
        let start = path.iter().position(|c| *c != b'/').unwrap_or(path.len());
        url.push(b'/');
        url.extend_from_slice(&path[start..]);
    }
    filter_string(
        ctx,
        "site_url",
        &url,
        &[text(path), Value::Null, Value::Null],
    )
}

/// comment_form( array(), $post_id ) with post_comments_form_block_form_defaults
/// for a block theme (html5 comment-form support), for an anonymous visitor.
fn comment_form<C: ThemeContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, ThemeError> {
    // render_block_core_post_comments_form adds
    // post_comments_form_block_form_defaults at the default priority; with no
    // other comment_form_defaults callbacks, applying it to the defaults is
    // the same as running it as a filter.
    // The filter changes the defaults only when wp_is_block_theme(); a
    // classic theme's own comment_form_defaults callbacks run as usual.
    let block_theme = crate::classic::loaded(ctx).is_none();
    if block_theme {
        require_unhooked(ctx, &["comment_form_defaults"])?;
    }
    comment_form_with(ctx, post, PhpArray::new(), block_theme)
}

fn args_get<'a>(args: &'a PhpArray, name: &str) -> Option<&'a Value> {
    args.get(&key(name))
}

fn args_bytes(args: &PhpArray, name: &str) -> Result<Vec<u8>, ThemeError> {
    match args_get(args, name) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(Value::Int(n)) => Ok(n.to_string().into_bytes()),
        Some(Value::Bool(false)) | Some(Value::Null) | None => Ok(Vec::new()),
        Some(Value::Bool(true)) => Ok(b"1".to_vec()),
        Some(_) => unsupported(&format!("non-string comment_form {name} argument")),
    }
}

/// sprintf() with %1$s..%4$s (or plain %s) placeholders.
fn sprintf_positional(format: &[u8], values: &[&[u8]]) -> Result<Vec<u8>, ThemeError> {
    let mut out = Vec::new();
    let mut next = 0;
    let mut i = 0;
    while i < format.len() {
        if format[i] != b'%' {
            out.push(format[i]);
            i += 1;
            continue;
        }
        let rest = &format[i + 1..];
        if rest.first() == Some(&b'%') {
            out.push(b'%');
            i += 2;
            continue;
        }
        if rest.len() >= 3 && rest[0].is_ascii_digit() && rest[1] == b'$' && rest[2] == b's' {
            let n = (rest[0] - b'1') as usize;
            out.extend_from_slice(values.get(n).copied().unwrap_or_default());
            i += 4;
            continue;
        }
        if rest.first() == Some(&b's') {
            out.extend_from_slice(values.get(next).copied().unwrap_or_default());
            next += 1;
            i += 2;
            continue;
        }
        return unsupported("sprintf() conversions in comment form markup");
    }
    Ok(out)
}

fn capture_action<C: ThemeContext>(ctx: &mut C, hook: &str, args: &[Value]) -> Vec<u8> {
    crate::classic::ob_start(ctx);
    wprs_hooks::do_action(ctx, hook, args);
    crate::classic::ob_get_clean(ctx).unwrap_or_default()
}

/// comment-template.php::comment_form( $args, $post ), returned instead of
/// echoed. `block` applies post_comments_form_block_form_defaults.
pub fn comment_form_with<C: ThemeContext>(
    ctx: &mut C,
    post: &Row,
    args: PhpArray,
    block: bool,
) -> Result<Vec<u8>, ThemeError> {
    if !comments_open(ctx, Some(post))? {
        return Ok(capture_action(ctx, "comment_form_comments_closed", &[]));
    }
    require_supported_visitor(ctx)?;
    let id = post_id(post);
    let mut args = args;
    if args_get(&args, "format").is_none() {
        let html5 = if crate::classic::loaded(ctx).is_some() {
            crate::classic::supports::current_theme_supports(
                ctx,
                "html5",
                &[text(b"comment-form")],
            )?
        } else {
            true
        };
        args.insert(key("format"), text(if html5 { b"html5" } else { b"xhtml" }));
    }
    let html5 = args_bytes(&args, "format")? == b"html5";
    if !html5 {
        return unsupported("xhtml comment forms");
    }
    let req = option(ctx, "require_name_email")?.to_bool();
    let indicator = crate::classic::general::wp_required_field_indicator(ctx)?;
    let required_indicator = [b" ".as_slice(), &indicator].concat();
    let required_msg = crate::classic::general::wp_required_field_message(ctx)?;
    let required_text = [b" ".as_slice(), &required_msg].concat();
    let commenter = current_commenter(ctx)?;
    let author_value = content::esc_attr(ctx, &commenter.author)?;
    let email_value = content::esc_attr(ctx, &commenter.email)?;
    let url_value = content::esc_attr(ctx, &commenter.url)?;
    let consent: &[u8] = if commenter.email.is_empty() || commenter.email == b"0" {
        b""
    } else {
        b" checked"
    };
    let req_indicator: &[u8] = if req { &required_indicator } else { b"" };
    let req_attribute: &[u8] = if req { b" required" } else { b"" };
    let lbl_name = wprs_feeds::i18n::translate(ctx, "Name")?;
    let lbl_email = wprs_feeds::i18n::translate(ctx, "Email")?;
    let lbl_website = wprs_feeds::i18n::translate(ctx, "Website")?;
    let lbl_cookies = wprs_feeds::i18n::translate(
        ctx,
        "Save my name, email, and website in this browser for the next time I comment.",
    )?;
    let lbl_comment = wprs_feeds::i18n::translate_context(ctx, "Comment", "noun")?;
    let lbl_email_notes =
        wprs_feeds::i18n::translate(ctx, "Your email address will not be published.")?;
    let lbl_title_reply = wprs_feeds::i18n::translate(ctx, "Leave a Reply")?;
    let lbl_title_reply_to = wprs_feeds::i18n::translate(ctx, "Leave a Reply to %s")?;
    let lbl_cancel_reply = wprs_feeds::i18n::translate(ctx, "Cancel reply")?;
    let lbl_post_comment = wprs_feeds::i18n::translate(ctx, "Post Comment")?;

    let mut fields = PhpArray::new();
    fields.insert(
        key("author"),
        text(
            &[
                b"<p class=\"comment-form-author\"><label for=\"author\">".as_slice(),
                lbl_name.as_bytes(),
                req_indicator,
                b"</label> <input id=\"author\" name=\"author\" type=\"text\" value=\"",
                &author_value,
                b"\" size=\"30\" maxlength=\"245\" autocomplete=\"name\"",
                req_attribute,
                b" /></p>",
            ]
            .concat(),
        ),
    );
    fields.insert(
        key("email"),
        text(
            &[
                b"<p class=\"comment-form-email\"><label for=\"email\">".as_slice(),
                lbl_email.as_bytes(),
                req_indicator,
                b"</label> <input id=\"email\" name=\"email\" type=\"email\" value=\"",
                &email_value,
                b"\" size=\"30\" maxlength=\"100\" aria-describedby=\"email-notes\" autocomplete=\"email\"",
                req_attribute,
                b" /></p>",
            ]
            .concat(),
        ),
    );
    fields.insert(
        key("url"),
        text(
            &[
                b"<p class=\"comment-form-url\"><label for=\"url\">".as_slice(),
                lbl_website.as_bytes(),
                b"</label> <input id=\"url\" name=\"url\" type=\"url\" value=\"",
                &url_value,
                b"\" size=\"30\" maxlength=\"200\" autocomplete=\"url\" /></p>",
            ]
            .concat(),
        ),
    );
    // has_action( 'set_comment_cookies', 'wp_set_comment_cookies' ) holds for
    // the core default registration.
    if option(ctx, "show_comments_cookies_opt_in")?.to_bool() {
        let cookies = text(
            &[
                b"<p class=\"comment-form-cookies-consent\"><input id=\"wp-comment-cookies-consent\" name=\"wp-comment-cookies-consent\" type=\"checkbox\" value=\"yes\"".as_slice(),
                consent,
                b" /> <label for=\"wp-comment-cookies-consent\">",
                lbl_cookies.as_bytes(),
                b"</label></p>",
            ]
            .concat(),
        );
        fields.insert(key("cookies"), cookies.clone());
        if let Some(Value::Array(given)) = args_get(&args, "fields").cloned()
            && given.get(&key("cookies")).is_none()
        {
            let mut given = given;
            given.insert(key("cookies"), cookies);
            args.insert(key("fields"), Value::Array(given));
        }
    }
    let original_fields = fields.clone();
    let fields = match filter(
        ctx,
        "comment_form_default_fields",
        Value::Array(fields),
        &[],
    )? {
        Value::Array(fields) => fields,
        _ => return unsupported("non-array comment_form_default_fields results"),
    };
    crate::classic::take_hook_error(ctx)?;
    let mut defaults = PhpArray::new();
    let set = |defaults: &mut PhpArray, name: &str, value: &[u8]| {
        defaults.insert(key(name), text(value));
    };
    defaults.insert(key("fields"), Value::Array(fields));
    set(
        &mut defaults,
        "comment_field",
        &[
            b"<p class=\"comment-form-comment\"><label for=\"comment\">".as_slice(),
            lbl_comment.as_bytes(),
            &required_indicator,
            b"</label> <textarea id=\"comment\" name=\"comment\" cols=\"45\" rows=\"8\" maxlength=\"65525\" required></textarea></p>",
        ]
        .concat(),
    );
    // must_log_in and logged_in_as are built when used (they need the login
    // and profile URLs).
    set(
        &mut defaults,
        "comment_notes_before",
        &[
            b"<p class=\"comment-notes\"><span id=\"email-notes\">".as_slice(),
            lbl_email_notes.as_bytes(),
            b"</span>",
            &required_text,
            b"</p>",
        ]
        .concat(),
    );
    set(&mut defaults, "comment_notes_after", b"");
    let action = site_url(ctx, b"/wp-comments-post.php")?;
    set(&mut defaults, "action", &action);
    defaults.insert(key("novalidate"), Value::Bool(false));
    set(&mut defaults, "id_form", b"commentform");
    set(&mut defaults, "id_submit", b"submit");
    set(&mut defaults, "class_container", b"comment-respond");
    set(&mut defaults, "class_form", b"comment-form");
    set(&mut defaults, "class_submit", b"submit");
    set(&mut defaults, "name_submit", b"submit");
    set(&mut defaults, "title_reply", lbl_title_reply.as_bytes());
    set(
        &mut defaults,
        "title_reply_to",
        lbl_title_reply_to.as_bytes(),
    );
    set(
        &mut defaults,
        "title_reply_before",
        b"<h3 id=\"reply-title\" class=\"comment-reply-title\">",
    );
    set(&mut defaults, "title_reply_after", b"</h3>");
    set(&mut defaults, "cancel_reply_before", b" <small>");
    set(&mut defaults, "cancel_reply_after", b"</small>");
    set(
        &mut defaults,
        "cancel_reply_link",
        lbl_cancel_reply.as_bytes(),
    );
    set(&mut defaults, "label_submit", lbl_post_comment.as_bytes());
    set(
        &mut defaults,
        "submit_button",
        b"<input name=\"%1$s\" type=\"submit\" id=\"%2$s\" class=\"%3$s\" value=\"%4$s\" />",
    );
    set(
        &mut defaults,
        "submit_field",
        b"<p class=\"form-submit\">%1$s %2$s</p>",
    );
    set(&mut defaults, "format", b"xhtml");
    let mut filtered_defaults = defaults.clone();
    if block {
        // post_comments_form_block_form_defaults().
        set(&mut filtered_defaults, "submit_button", b"<input name=\"%1$s\" type=\"submit\" id=\"%2$s\" class=\"wp-block-button__link wp-element-button\" value=\"%4$s\" />");
        set(
            &mut filtered_defaults,
            "submit_field",
            b"<p class=\"form-submit wp-block-button\">%1$s %2$s</p>",
        );
    }
    let filtered_defaults = match filter(
        ctx,
        "comment_form_defaults",
        Value::Array(filtered_defaults),
        &[],
    )? {
        Value::Array(d) => d,
        _ => return unsupported("non-array comment_form_defaults results"),
    };
    crate::classic::take_hook_error(ctx)?;
    // wp_parse_args( $args, $filtered ), then array_merge( $defaults, $args ).
    let mut parsed = filtered_defaults;
    for (k, v) in args.iter() {
        parsed.insert(k.clone(), v.clone());
    }
    let mut merged = defaults;
    for (k, v) in parsed.iter() {
        merged.insert(k.clone(), v.clone());
    }
    let mut args = merged;
    let notes_before = args_bytes(&args, "comment_notes_before")?;
    if let Some(Value::Array(fields)) = args_get(&args, "fields").cloned()
        && let Some(Value::String(email)) = fields.get(&key("email"))
        && !notes_before.windows(16).any(|w| w == b"id=\"email-notes\"")
    {
        let mut fields = fields.clone();
        let email = content::replace(email, b" aria-describedby=\"email-notes\"", b"");
        fields.insert(key("email"), text(&email));
        args.insert(key("fields"), Value::Array(fields));
    }
    let class_container = content::esc_attr(ctx, &args_bytes(&args, "class_container")?)?;
    let mut html = capture_action(ctx, "comment_form_before", &[]);
    html.extend(
        [
            b"\t<div id=\"respond\" class=\"".as_slice(),
            &class_container,
            b"\">\n\t\t",
        ]
        .concat(),
    );
    html.extend(args_bytes(&args, "title_reply_before")?);
    // comment_form_title( $title_reply, $title_reply_to, true, $post_id ).
    let reply_to = reply_id(ctx, post)?;
    if reply_to == 0 {
        html.extend(args_bytes(&args, "title_reply")?);
    } else {
        let Some(parent) = get_comment(ctx, reply_to)? else {
            return unsupported("reply-to comment disappeared");
        };
        let author = comment_author(ctx, &parent)?;
        let link = [
            b"<a href=\"#comment-".as_slice(),
            &field(&parent, "comment_ID"),
            b"\">",
            &author,
            b"</a>",
        ]
        .concat();
        html.extend(sprintf_positional(
            &args_bytes(&args, "title_reply_to")?,
            &[&link],
        )?);
    }
    if option(ctx, "thread_comments")?.to_bool() {
        html.extend(args_bytes(&args, "cancel_reply_before")?);
        let uri = ctx.request_uri();
        let url = add_query_arg(
            ctx,
            &[
                (b"replytocom".to_vec(), Value::Bool(false)),
                (b"unapproved".to_vec(), Value::Bool(false)),
                (b"moderation-hash".to_vec(), Value::Bool(false)),
            ],
            &uri,
        )?;
        let url = [content::esc_url(ctx, &url)?, b"#respond".to_vec()].concat();
        let style: &[u8] = if reply_to != 0 {
            b""
        } else {
            b" style=\"display:none;\""
        };
        let link_text = args_bytes(&args, "cancel_reply_link")?;
        let link = [
            b"<a rel=\"nofollow\" id=\"cancel-comment-reply-link\" href=\"".as_slice(),
            &url,
            b"\"",
            style,
            b">",
            &link_text,
            b"</a>",
        ]
        .concat();
        let link = filter_string(
            ctx,
            "cancel_comment_reply_link",
            &link,
            &[text(&url), text(&link_text)],
        )?;
        html.extend(link);
        html.extend(args_bytes(&args, "cancel_reply_after")?);
    }
    html.extend(args_bytes(&args, "title_reply_after")?);
    if ctx.current_user_id() == 0 && option(ctx, "comment_registration")?.to_bool() {
        if args_get(&args, "must_log_in").is_some() {
            html.extend(args_bytes(&args, "must_log_in")?);
        } else {
            let permalink = content::get_permalink(ctx, post)?;
            let permalink = filter_string(ctx, "the_permalink", &permalink, &[Value::Int(id)])?;
            let siteurl = site_url(ctx, b"")?;
            let login = crate::loginout::login_url(ctx, &siteurl, &permalink)?;
            let message = wprs_feeds::i18n::translate(
                ctx,
                "You must be <a href=\"%s\">logged in</a> to post a comment.",
            )?;
            let message =
                wprs_feeds::i18n::sprintf_str(&message, &[&String::from_utf8_lossy(&login)]);
            html.extend(b"<p class=\"must-log-in\">");
            html.extend(message.as_bytes());
            html.extend(b"</p>");
        }
        html.extend(capture_action(ctx, "comment_form_must_log_in_after", &[]));
        html.extend(b"\t</div><!-- #respond -->\n\t");
        html.extend(capture_action(ctx, "comment_form_after", &[]));
        return Ok(html);
    }
    let action = args_bytes(&args, "action")?;
    let id_form = content::esc_attr(ctx, &args_bytes(&args, "id_form")?)?;
    let class_form = content::esc_attr(ctx, &args_bytes(&args, "class_form")?)?;
    html.extend(b"<form action=\"");
    html.extend(content::esc_url(ctx, &action)?);
    html.extend(b"\" method=\"post\" id=\"");
    html.extend(id_form);
    html.extend(b"\" class=\"");
    html.extend(class_form);
    html.extend(b"\"");
    if args_get(&args, "novalidate").is_some_and(Value::to_bool) {
        html.extend(b" novalidate");
    }
    html.extend(b">");
    html.extend(capture_action(ctx, "comment_form_top", &[]));
    let logged_in = ctx.current_user_id() != 0;
    if logged_in {
        let user = crate::admin_bar::user(ctx)?;
        let user_identity = field(&user, "display_name");
        let logged_in_as = if args_get(&args, "logged_in_as").is_some() {
            args_bytes(&args, "logged_in_as")?
        } else {
            let name = esc_html(ctx, &user_identity)?;
            let profile = site_url(ctx, b"/wp-admin/profile.php")?;
            let permalink = content::get_permalink(ctx, post)?;
            let permalink = filter_string(ctx, "the_permalink", &permalink, &[Value::Int(id)])?;
            let logout = crate::admin_bar::logout_url(ctx, &permalink)?;
            let mut p = b"<p class=\"logged-in-as\">Logged in as ".to_vec();
            p.extend(name);
            p.extend(b". <a href=\"");
            p.extend(profile);
            p.extend(b"\">Edit your profile</a>. <a href=\"");
            p.extend(logout);
            p.extend(b"\">Log out?</a>");
            p.extend(&required_text);
            p.extend(b"</p>");
            p
        };
        let mut commenter_arr = PhpArray::new();
        commenter_arr.insert(key("comment_author"), text(&commenter.author));
        commenter_arr.insert(key("comment_author_email"), text(&commenter.email));
        commenter_arr.insert(key("comment_author_url"), text(&commenter.url));
        let logged_in_html = filter_string(
            ctx,
            "comment_form_logged_in",
            &logged_in_as,
            &[Value::Array(commenter_arr.clone()), text(&user_identity)],
        )?;
        html.extend(logged_in_html);
        html.extend(capture_action(
            ctx,
            "comment_form_logged_in_after",
            &[Value::Array(commenter_arr), text(&user_identity)],
        ));
    } else {
        html.extend(args_bytes(&args, "comment_notes_before")?);
    }
    // array( 'comment' => $args['comment_field'] ) + (array) $args['fields'].
    let mut comment_fields = PhpArray::new();
    comment_fields.insert(key("comment"), text(&args_bytes(&args, "comment_field")?));
    if let Some(Value::Array(fields)) = args_get(&args, "fields") {
        for (k, v) in fields.iter() {
            if comment_fields.get(k).is_none() {
                comment_fields.insert(k.clone(), v.clone());
            }
        }
    }
    let comment_fields = match filter(
        ctx,
        "comment_form_fields",
        Value::Array(comment_fields),
        &[],
    )? {
        Value::Array(fields) => fields,
        _ => return unsupported("non-array comment_form_fields results"),
    };
    crate::classic::take_hook_error(ctx)?;
    let non_comment_keys: Vec<Vec<u8>> = comment_fields
        .iter()
        .map(|(k, _)| match k {
            Key::String(s) => s.clone(),
            Key::Int(n) => n.to_string().into_bytes(),
        })
        .filter(|k| k != b"comment")
        .collect();
    let first_field = non_comment_keys.first().cloned();
    let last_field = non_comment_keys.last().cloned();
    for (name, value) in comment_fields.iter() {
        let name = match name {
            Key::String(s) => s.clone(),
            Key::Int(n) => n.to_string().into_bytes(),
        };
        let value = string(value.clone(), "comment form field")?;
        if name == b"comment" {
            html.extend(filter_string(
                ctx,
                "comment_form_field_comment",
                &value,
                &[],
            )?);
            html.extend(args_bytes(&args, "comment_notes_after")?);
        } else if !logged_in
            || original_fields
                .get(&Key::from_bytes(name.clone()))
                .is_none()
        {
            if first_field.as_deref() == Some(name.as_slice()) {
                html.extend(capture_action(ctx, "comment_form_before_fields", &[]));
            }
            let hook = format!("comment_form_field_{}", String::from_utf8_lossy(&name));
            html.extend(filter_string(ctx, &hook, &value, &[])?);
            html.push(b'\n');
            if last_field.as_deref() == Some(name.as_slice()) {
                html.extend(capture_action(ctx, "comment_form_after_fields", &[]));
            }
        }
    }
    let name_submit = content::esc_attr(ctx, &args_bytes(&args, "name_submit")?)?;
    let id_submit = content::esc_attr(ctx, &args_bytes(&args, "id_submit")?)?;
    let class_submit = content::esc_attr(ctx, &args_bytes(&args, "class_submit")?)?;
    let label_submit = content::esc_attr(ctx, &args_bytes(&args, "label_submit")?)?;
    let submit_button = sprintf_positional(
        &args_bytes(&args, "submit_button")?,
        &[&name_submit, &id_submit, &class_submit, &label_submit],
    )?;
    let submit_button = filter_string(
        ctx,
        "comment_form_submit_button",
        &submit_button,
        &[Value::Array(args.clone())],
    )?;
    let mut id_fields = format!(
        "<input type='hidden' name='comment_post_ID' value='{id}' id='comment_post_ID' />\n"
    )
    .into_bytes();
    id_fields.extend(
        format!(
            "<input type='hidden' name='comment_parent' id='comment_parent' value='{reply_to}' />\n"
        )
        .as_bytes(),
    );
    let id_fields = filter_string(
        ctx,
        "comment_id_fields",
        &id_fields,
        &[Value::Int(id), Value::Int(reply_to)],
    )?;
    let submit_field = sprintf_positional(
        &args_bytes(&args, "submit_field")?,
        &[&submit_button, &id_fields],
    )?;
    html.extend(filter_string(
        ctx,
        "comment_form_submit_field",
        &submit_field,
        &[Value::Array(args.clone())],
    )?);
    // do_action( 'comment_form', $post_id ): wp_comment_form_unfiltered_html_nonce.
    html.extend(capture_action(ctx, "comment_form", &[Value::Int(id)]));
    if logged_in && ctx.theme_can("unfiltered_html", &[])? {
        let nonce = ctx.theme_nonce(format!("unfiltered-html-comment_{id}").as_bytes())?;
        html.extend(b"<input type=\"hidden\" id=\"_wp_unfiltered_html_comment_disabled\" name=\"_wp_unfiltered_html_comment_disabled\" value=\"");
        html.extend(nonce);
        html.extend(b"\" /><script>\n(function(){if(window===window.parent){document.getElementById('_wp_unfiltered_html_comment_disabled').name='_wp_unfiltered_html_comment';}})();\n//# sourceURL=wp_comment_form_unfiltered_html_nonce\n</script>\n");
    }
    html.extend(b"</form>\t</div><!-- #respond -->\n\t");
    html.extend(capture_action(ctx, "comment_form_after", &[]));
    Ok(html)
}
pub fn form<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    let Some(post) = context_post(ctx) else {
        return Ok(Vec::new());
    };
    if content::post_password_required(ctx, &post) {
        return Ok(Vec::new());
    }
    let mut classes = vec![b"comment-respond".to_vec()];
    classes.extend(align_classes(block));
    let attributes = wrapper(ctx, block, &classes.join(&b' '))?;
    let form = comment_form(ctx, &post)?;
    let form = content::replace(&form, b"class=\"comment-respond\"", &attributes);
    if !wprs_formatting::protocols::trim(&form).is_empty() {
        let scripts = &mut ctx.theme_state().enqueued_scripts;
        if !scripts.iter().any(|s| s == "comment-reply") {
            scripts.push("comment-reply".into());
        }
    }
    Ok(form)
}

/// wp_localize_script/wp_add_inline_script data of mediaelement-core.
const MEJS_L10N: &str = include_str!("mejs_l10n.json");

/// A wp_default_scripts() entry the front end prints.
struct Script {
    handle: &'static str,
    /// The registered src; None for aliases.
    src: Option<&'static str>,
    /// The registered version; None for the WordPress version.
    ver: Option<&'static str>,
    deps: &'static [&'static str],
    /// Registered for the footer (group 1).
    footer: bool,
}

const SCRIPTS: &[Script] = &[
    Script {
        handle: "jquery",
        src: None,
        ver: Some("3.7.1"),
        deps: &["jquery-core", "jquery-migrate"],
        footer: false,
    },
    Script {
        handle: "jquery-core",
        src: Some("/wp-includes/js/jquery/jquery.min.js"),
        ver: Some("3.7.1"),
        deps: &[],
        footer: false,
    },
    Script {
        handle: "jquery-migrate",
        src: Some("/wp-includes/js/jquery/jquery-migrate.min.js"),
        ver: Some("3.4.1"),
        deps: &[],
        footer: false,
    },
    Script {
        handle: "underscore",
        src: Some("/wp-includes/js/underscore.min.js"),
        ver: Some("1.13.8"),
        deps: &[],
        footer: true,
    },
    Script {
        handle: "backbone",
        src: Some("/wp-includes/js/backbone.min.js"),
        ver: Some("1.6.1"),
        deps: &["underscore", "jquery"],
        footer: true,
    },
    Script {
        handle: "wp-util",
        src: Some("/wp-includes/js/wp-util.min.js"),
        ver: None,
        deps: &["underscore", "jquery"],
        footer: true,
    },
    Script {
        handle: "mediaelement",
        src: None,
        ver: Some("4.2.17"),
        deps: &["jquery", "mediaelement-core", "mediaelement-migrate"],
        footer: true,
    },
    Script {
        handle: "mediaelement-core",
        src: Some("/wp-includes/js/mediaelement/mediaelement-and-player.min.js"),
        ver: Some("4.2.17"),
        deps: &[],
        footer: true,
    },
    Script {
        handle: "mediaelement-migrate",
        src: Some("/wp-includes/js/mediaelement/mediaelement-migrate.min.js"),
        ver: None,
        deps: &[],
        footer: true,
    },
    Script {
        handle: "mediaelement-vimeo",
        src: Some("/wp-includes/js/mediaelement/renderers/vimeo.min.js"),
        ver: Some("4.2.17"),
        deps: &["mediaelement"],
        footer: true,
    },
    Script {
        handle: "wp-mediaelement",
        src: Some("/wp-includes/js/mediaelement/wp-mediaelement.min.js"),
        ver: None,
        deps: &["mediaelement"],
        footer: true,
    },
    Script {
        handle: "wp-playlist",
        src: Some("/wp-includes/js/mediaelement/wp-playlist.min.js"),
        ver: None,
        deps: &["wp-util", "backbone", "mediaelement"],
        footer: true,
    },
    Script {
        handle: "wp-embed",
        src: Some("/wp-includes/js/wp-embed.min.js"),
        ver: None,
        deps: &[],
        footer: false,
    },
    Script {
        handle: "comment-reply",
        src: Some("/wp-includes/js/comment-reply.min.js"),
        ver: None,
        deps: &[],
        footer: true,
    },
    Script {
        handle: "wp-embed",
        src: Some("/wp-includes/js/wp-embed.min.js"),
        ver: None,
        deps: &[],
        footer: false,
    },
];

fn script(handle: &str) -> Result<&'static Script, ThemeError> {
    match SCRIPTS.iter().find(|s| s.handle == handle) {
        Some(s) => Ok(s),
        None => unsupported(&format!("footer script {handle}")),
    }
}

/// WP_Dependencies::all_deps() over the enqueued scripts: every handle after
/// its dependencies, once, with its group (0 head, 1 footer; a dependency
/// takes the lower of its own and its dependent's group).
fn all_deps<C: ThemeContext>(ctx: &mut C) -> Result<Vec<(&'static Script, u8)>, ThemeError> {
    fn visit(
        handle: &str,
        cap: u8,
        order: &mut Vec<(&'static Script, u8)>,
    ) -> Result<(), ThemeError> {
        let entry = script(handle)?;
        let group = u8::from(entry.footer).min(cap);
        if let Some(seen) = order.iter_mut().find(|(s, _)| s.handle == handle) {
            seen.1 = seen.1.min(group);
            return Ok(());
        }
        for dep in entry.deps {
            visit(dep, group, order)?;
        }
        order.push((entry, group));
        Ok(())
    }
    let mut order = Vec::new();
    for handle in ctx.theme_state().enqueued_scripts.clone() {
        visit(&handle, 1, &mut order)?;
    }
    Ok(order)
}

/// `<script id="{handle}-js" src="{src}?ver={ver}"></script>` for a
/// classic script without attributes.
fn script_tag<C: ThemeContext>(
    ctx: &mut C,
    handle: &str,
    path: &str,
    ver: &str,
) -> Result<Vec<u8>, ThemeError> {
    let src = site_url(ctx, b"")?;
    let src = [
        src.strip_suffix(b"/").unwrap_or(&src),
        path.as_bytes(),
        b"?ver=",
        ver.as_bytes(),
    ]
    .concat();
    let src = content::esc_url(ctx, &src)?;
    Ok([
        format!("<script id=\"{handle}-js\" src=\"").as_bytes(),
        &src,
        b"\"></script>\n",
    ]
    .concat())
}

/// WP_Scripts inline/localized data: `<script id="{id}">\n{code}\n//#
/// sourceURL={id}\n</script>`.
fn inline_tag(id: &str, code: &str) -> Vec<u8> {
    format!("<script id=\"{id}\">\n{code}\n//# sourceURL={id}\n</script>\n").into_bytes()
}

fn require_script_hooks_unhooked<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    require_unhooked(
        ctx,
        &[
            "script_loader_src",
            "wp_script_attributes",
            "wp_inline_script_attributes",
            "script_loader_tag",
            "print_head_scripts",
            "print_footer_scripts",
            "mejs_settings",
            "wp_audio_shortcode_library",
            "wp_video_shortcode_library",
        ],
    )
}

/// The site URL's path without its trailing slash, for the relative URLs
/// includes_url()/admin_url() build with the 'relative' scheme.
fn site_path<C: ThemeContext>(ctx: &mut C) -> Result<String, ThemeError> {
    let site = site_url(ctx, b"")?;
    let path = match site.windows(3).position(|w| w == b"://") {
        Some(at) => {
            let rest = &site[at + 3..];
            rest.iter()
                .position(|b| *b == b'/')
                .map_or(&b""[..], |slash| &rest[slash..])
        }
        None => &b""[..],
    };
    let path = String::from_utf8_lossy(path.strip_suffix(b"/").unwrap_or(path)).into_owned();
    if path.contains(['"', '\\', '<', '>', '&', '\'']) {
        return unsupported("script settings for this site path");
    }
    Ok(path)
}

/// WP_Scripts::do_item() for one handle: localized data, the `before`
/// inline script, then the tag (none for aliases).
fn do_item<C: ThemeContext>(ctx: &mut C, entry: &Script) -> Result<Vec<u8>, ThemeError> {
    let mut out = Vec::new();
    match entry.handle {
        "wp-util" => {
            let path = site_path(ctx)?;
            out.extend(inline_tag(
                "wp-util-js-extra",
                &format!("var _wpUtilSettings = {{\"ajax\":{{\"url\":\"{path}/wp-admin/admin-ajax.php\"}}}};"),
            ));
        }
        "mediaelement" => {
            let path = site_path(ctx)?;
            out.extend(inline_tag(
                "mediaelement-js-extra",
                &format!("var _wpmejsSettings = {{\"pluginPath\":\"{path}/wp-includes/js/mediaelement/\",\"classPrefix\":\"mejs-\",\"stretching\":\"responsive\",\"audioShortcodeLibrary\":\"mediaelement\",\"videoShortcodeLibrary\":\"mediaelement\"}};"),
            ));
        }
        "mediaelement-core" => out.extend(inline_tag(
            "mediaelement-core-js-before",
            &format!("var mejsL10n = {MEJS_L10N};"),
        )),
        _ => {}
    }
    let Some(src) = entry.src else {
        return Ok(out);
    };
    let version = ctx.version().to_string();
    let ver = entry.ver.unwrap_or(&version);
    if entry.handle == "comment-reply" || entry.handle == "wp-embed" {
        // An async (comment-reply) or defer (wp-embed) script:
        // wp_script_attributes with its strategy.
        let base = site_url(ctx, b"")?;
        let url = [
            base.strip_suffix(b"/").unwrap_or(&base),
            src.as_bytes(),
            b"?ver=",
            ver.as_bytes(),
        ]
        .concat();
        let url = content::esc_url(ctx, &url)?;
        if entry.handle == "wp-embed" {
            out.extend(b"<script defer data-wp-strategy=\"defer\" id=\"wp-embed-js\" src=\"");
        } else {
            out.extend(b"<script async data-wp-strategy=\"async\" fetchpriority=\"low\" id=\"comment-reply-js\" src=\"");
        }
        out.extend(url);
        out.extend(b"\"></script>\n");
        return Ok(out);
    }
    out.extend(script_tag(ctx, entry.handle, src, ver)?);
    Ok(out)
}

/// wp_print_head_scripts() for the classic scripts rendered content
/// enqueued: their header (group 0) dependencies.
pub fn head_scripts<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let order = all_deps(ctx)?;
    let mut out = Vec::new();
    for (entry, group) in order {
        if group == 0 {
            require_script_hooks_unhooked(ctx)?;
            out.extend(do_item(ctx, entry)?);
        }
    }
    Ok(out)
}

/// wp_print_footer_scripts() for the classic scripts rendered blocks and
/// shortcodes enqueued (comment-reply, mediaelement, the playlist).
pub fn footer_scripts<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let order = all_deps(ctx)?;
    let mut out = Vec::new();
    for (entry, group) in order {
        if group == 1 {
            require_script_hooks_unhooked(ctx)?;
            out.extend(do_item(ctx, entry)?);
        }
    }
    Ok(out)
}

/// The dynamic blocks this module renders (their render_callback).
pub(crate) fn renderers<C: crate::ThemeContext>() -> Vec<crate::blocks::Renderer<C>> {
    use crate::blocks::Renderer;
    vec![
        Renderer::new(b"core/comments", |ctx, block, _| comments(ctx, block)),
        Renderer::new(b"core/post-comments", |ctx, block, _| comments(ctx, block)),
        Renderer::new(b"core/comments-title", |ctx, block, _| title(ctx, block)),
        Renderer::new(b"core/comment-template", |ctx, block, _| {
            template(ctx, block)
        }),
        Renderer::new(b"core/avatar", |ctx, block, _| avatar(ctx, block)),
        Renderer::new(b"core/comment-date", |ctx, block, _| date(ctx, block)),
        Renderer::new(b"core/comment-author-name", |ctx, block, _| {
            author_name(ctx, block)
        }),
        Renderer::new(b"core/comment-content", |ctx, block, _| {
            comment_content(ctx, block)
        }),
        Renderer::new(b"core/comment-edit-link", |ctx, block, _| {
            edit_link(ctx, block)
        }),
        Renderer::new(b"core/comment-reply-link", |ctx, block, _| {
            reply(ctx, block)
        }),
        Renderer::new(b"core/comments-pagination", pagination),
        Renderer::new(b"core/comments-pagination-previous", |ctx, block, _| {
            previous(ctx, block)
        }),
        Renderer::new(b"core/comments-pagination-next", |ctx, block, _| {
            next(ctx, block)
        }),
        Renderer::new(b"core/comments-pagination-numbers", |ctx, block, _| {
            numbers(ctx, block)
        }),
        Renderer::new(b"core/post-comments-form", |ctx, block, _| form(ctx, block)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_title_tag_accepts_only_heading_levels() {
        assert_eq!(title_tag(None), "h2");
        assert_eq!(title_tag(Some(&Value::Int(3))), "h3");
        assert_eq!(title_tag(Some(&Value::Float(4.0))), "h4");
        assert_eq!(title_tag(Some(&Value::Int(7))), "h2");
        assert_eq!(
            title_tag(Some(&Value::String(
                b"2 autofocus onfocus=alert(1)".to_vec()
            ))),
            "h2"
        );
    }
}
