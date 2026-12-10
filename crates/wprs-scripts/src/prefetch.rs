//! WordPress 7.2 `wp_prefetch_admin_assets()` (`wp-includes/script-loader.php`, `@since 7.2.0`).
//!
//! Emits `<link rel='prefetch' href='...' as='...' />` tags (plus Safari's
//! `fetch()` fallback inline script) for assets needed by the next predicted
//! admin screen:
//! - On the login screen, prefetches render-blocking admin scripts and styles
//!   (and block editor styles when redirecting to `post-new.php` / `post.php?action=edit`).
//! - On the Dashboard and post list tables (`edit`), prefetches block editor styles.

use crate::deps::{DepsError, DepsKind, WpDeps};
use crate::{ScriptError, ScriptsContext, wp_get_inline_script_tag};
use std::collections::{HashSet, VecDeque};
use wprs_php::{Key, PhpArray, Value};

/// Render-blocking head script roots prefetched on the login screen.
pub const LOGIN_SCRIPT_ROOTS: &[&str] = &["jquery", "utils"];

/// Render-blocking stylesheet roots prefetched on the login screen.
pub const LOGIN_STYLE_ROOTS: &[&str] = &[
    "wp-admin",
    "buttons",
    "admin-bar",
    "wp-auth-check",
    "wp-commands",
];

/// Block editor stylesheet roots prefetched when the next screen is the block editor.
pub const BLOCK_EDITOR_STYLE_ROOTS: &[&str] = &[
    "wp-edit-post",
    "wp-block-directory",
    "wp-format-library",
    "editor-buttons",
    "media-views",
    "imgareaselect",
];

/// One prefetch resource (`href`, `as`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefetchResource {
    pub href: String,
    pub r#as: String,
}

/// Context for predicting the next admin screen in `wp_prefetch_admin_assets()`.
#[derive(Debug, Clone)]
pub enum PrefetchScreen<'a> {
    /// On `wp-login.php` (`did_action('login_init') > 0`).
    Login {
        /// Full `admin_url()` (e.g. `"https://example.com/wp-admin/"`).
        admin_url: &'a str,
        /// Validated redirect destination (defaults to `admin_url`).
        next_screen: &'a str,
        /// `use_block_editor_for_post_type( $next_screen_post_type )`.
        use_block_editor: bool,
    },
    /// On an admin screen (`$current_screen->base` is `"dashboard"` or `"edit"`).
    Admin {
        /// `$current_screen->base`.
        screen_base: &'a str,
        /// Post type (`$current_screen->post_type` on `"edit"`, otherwise `"post"`).
        post_type: &'a str,
        /// `current_user_can( $post_type_object->cap->edit_posts )`.
        can_edit_posts: bool,
        /// Full `admin_url()` (e.g. `"https://example.com/wp-admin/"`).
        admin_url: &'a str,
        /// `use_block_editor_for_post_type( $post_type )`.
        use_block_editor: bool,
    },
}

#[derive(Debug, Default)]
struct ParsedUrl<'a> {
    scheme: Option<&'a str>,
    host: Option<&'a str>,
    port: Option<u16>,
    path: &'a str,
    query: Option<&'a str>,
}

fn parse_url_parts(raw: &str) -> ParsedUrl<'_> {
    let without_frag = raw.split('#').next().unwrap_or(raw);
    let (before_query, query) = match without_frag.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (without_frag, None),
    };
    if let Some((scheme, rest)) = before_query.split_once("://") {
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let host_port = authority.rsplit('@').next().unwrap_or(authority);
        let (host, port) = if let Some(stripped) = host_port.strip_prefix('[') {
            match stripped.split_once(']') {
                Some((h, after)) => (
                    Some(h),
                    after.strip_prefix(':').and_then(|p| p.parse::<u16>().ok()),
                ),
                None => (Some(host_port), None),
            }
        } else if let Some((h, p)) = host_port.rsplit_once(':') {
            (Some(h), p.parse::<u16>().ok())
        } else {
            (Some(host_port), None)
        };
        ParsedUrl {
            scheme: Some(scheme),
            host,
            port,
            path,
            query,
        }
    } else {
        ParsedUrl {
            scheme: None,
            host: None,
            port: None,
            path: before_query,
            query,
        }
    }
}

fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    }
}

fn trailingslashit(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    format!("{trimmed}/")
}

fn query_param<'a>(query: Option<&'a str>, name: &str) -> Option<&'a str> {
    query?.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k == name { Some(v) } else { None }
    })
}

/// Resolves `(next_screen_url, script_roots, style_roots)` for `wp_prefetch_admin_assets()`.
///
/// Returns `None` when nothing should be prefetched for this screen/destination.
pub fn resolve_prefetch_roots(
    screen: &PrefetchScreen<'_>,
) -> Option<(String, Vec<&'static str>, Vec<&'static str>)> {
    let mut script_roots: Vec<&'static str> = Vec::new();
    let mut style_roots: Vec<&'static str> = Vec::new();

    let (next_screen, use_block_editor) = match *screen {
        PrefetchScreen::Login {
            admin_url,
            next_screen,
            use_block_editor,
        } => {
            let admin_parsed = parse_url_parts(admin_url);
            let next_parsed = parse_url_parts(next_screen);

            if admin_parsed.path.is_empty()
                || !trailingslashit(next_parsed.path).starts_with(admin_parsed.path)
            {
                return None;
            }
            if let Some(next_host) = next_parsed.host {
                let admin_host = admin_parsed.host.unwrap_or("");
                let admin_scheme = admin_parsed.scheme.unwrap_or("").to_ascii_lowercase();
                let next_scheme = next_parsed.scheme.unwrap_or("").to_ascii_lowercase();
                let admin_port = admin_parsed.port.or_else(|| default_port(&admin_scheme));
                let next_port = next_parsed.port.or_else(|| default_port(&next_scheme));

                if !next_host.eq_ignore_ascii_case(admin_host)
                    || next_scheme != admin_scheme
                    || next_port != admin_port
                {
                    return None;
                }
            }

            script_roots.extend_from_slice(LOGIN_SCRIPT_ROOTS);
            style_roots.extend_from_slice(LOGIN_STYLE_ROOTS);
            (next_screen.to_string(), use_block_editor)
        }
        PrefetchScreen::Admin {
            screen_base,
            post_type,
            can_edit_posts,
            admin_url,
            use_block_editor,
        } => {
            if !matches!(screen_base, "dashboard" | "edit") || !can_edit_posts {
                return None;
            }
            let effective_post_type = if screen_base == "edit" && !post_type.is_empty() {
                post_type
            } else {
                "post"
            };
            let base = admin_url.trim_end_matches('/');
            let next_screen = format!("{base}/post-new.php?post_type={effective_post_type}");
            (next_screen, use_block_editor)
        }
    };

    let next_parsed = parse_url_parts(&next_screen);
    let next_file = next_parsed.path.rsplit('/').next().unwrap_or("");
    let is_editor_screen = next_file == "post-new.php"
        || (next_file == "post.php" && query_param(next_parsed.query, "action") == Some("edit"));

    if is_editor_screen && use_block_editor {
        style_roots.extend_from_slice(BLOCK_EDITOR_STYLE_ROOTS);
    }

    if script_roots.is_empty() && style_roots.is_empty() {
        return None;
    }

    Some((next_screen, script_roots, style_roots))
}

fn expand_handles(deps: &WpDeps, seeds: &[String]) -> Vec<String> {
    let mut expanded_order: Vec<String> = Vec::new();
    let mut expanded_set: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = seeds.iter().cloned().collect();
    while let Some(handle) = queue.pop_front() {
        if expanded_set.contains(&handle) {
            continue;
        }
        let Some(obj) = deps.get(&handle) else {
            continue;
        };
        expanded_set.insert(handle.clone());
        expanded_order.push(handle);
        for dep in &obj.deps {
            if !dep.is_empty() && !expanded_set.contains(dep) {
                queue.push_back(dep.clone());
            }
        }
    }
    expanded_order
}

/// Expands `script_roots` and `style_roots` into unescaped [`PrefetchResource`] entries
/// without mutating `scripts` or `styles`, matching `wp_prefetch_admin_assets()`.
pub fn collect_admin_prefetch_resources<C: ScriptsContext>(
    ctx: &mut C,
    scripts: &WpDeps,
    styles: &WpDeps,
    script_roots: &[&str],
    style_roots: &[&str],
) -> Result<Vec<PrefetchResource>, DepsError> {
    let mut resources = Vec::new();
    let pairs: [(&str, &WpDeps, &[&str]); 2] = [
        ("script", scripts, script_roots),
        ("style", styles, style_roots),
    ];

    for (as_type, deps, roots) in pairs {
        if roots.is_empty() {
            continue;
        }
        let root_seeds: Vec<String> = roots.iter().map(|s| (*s).to_string()).collect();
        let expanded_roots = expand_handles(deps, &root_seeds);
        let expanded_queue = expand_handles(deps, &deps.queue);

        let mut on_current_screen: HashSet<String> = expanded_queue.into_iter().collect();
        on_current_screen.extend(deps.done.iter().cloned());

        for handle in expanded_roots {
            if on_current_screen.contains(&handle) {
                continue;
            }
            let Some(obj) = deps.get(&handle) else {
                continue;
            };
            if obj
                .extra
                .get(&Key::from_bytes(b"conditional".to_vec()))
                .is_some_and(Value::to_bool)
            {
                continue;
            }

            let raw_src = deps.get_src(ctx, &handle)?;
            if raw_src.is_empty() {
                continue;
            }
            let src = String::from_utf8_lossy(&raw_src).into_owned();
            let mut urls = vec![src];

            if deps.kind == DepsKind::Styles
                && let Some(raw_rtl) = deps.get_rtl_src(ctx, &handle)?
            {
                let rtl_src = String::from_utf8_lossy(&raw_rtl).into_owned();
                if deps.get_data(&handle, "rtl") == Value::String(b"replace".to_vec()) {
                    urls = vec![rtl_src];
                } else {
                    urls.push(rtl_src);
                }
            }

            for url in urls.into_iter().filter(|u| !u.is_empty()) {
                resources.push(PrefetchResource {
                    href: url,
                    r#as: as_type.to_string(),
                });
            }
        }
    }

    Ok(resources)
}

const SAFARI_PREFETCH_FALLBACK_JS: &str = r#"( /**
 * Prefetches the page's rel=prefetch links with fetch() in browsers that do not support rel=prefetch.
 *
 * @link https://caniuse.com/link-rel-prefetch
 */
() => {
	if ( document.createElement( 'link' ).relList?.supports?.( 'prefetch' ) ) {
		return;
	}

	const prefetch = () => {
		for ( const link of /** @type {NodeListOf<HTMLLinkElement>} */ ( document.querySelectorAll( 'link[rel~="prefetch"][href]' ) ) ) {
			fetch( link.href, { mode: 'no-cors', credentials: 'include', priority: 'low' } )
				.then( ( response ) => response.blob() )
				.catch( () => {} );
		}
	};

	const schedule = () => {
		if ( 'requestIdleCallback' in window ) {
			window.requestIdleCallback( prefetch );
		} else {
			setTimeout( prefetch, 0 );
		}
	};

	if ( 'complete' === document.readyState ) {
		schedule();
	} else {
		window.addEventListener( 'load', schedule, { once: true } );
	}
} )();
//# sourceURL=wp_prefetch_admin_assets"#;

/// Renders `<link rel='prefetch' ... />` tags and the Safari `fetch()` fallback
/// inline script for `resources` (after any `wp_prefetch_admin_assets` filter).
pub fn render_prefetch_html<C: ScriptsContext>(
    ctx: &mut C,
    resources: &[PrefetchResource],
) -> Result<Vec<u8>, ScriptError> {
    let mut allowed_protocols = PhpArray::new();
    allowed_protocols.insert(Key::Int(0), Value::String(b"http".to_vec()));
    allowed_protocols.insert(Key::Int(1), Value::String(b"https".to_vec()));
    let protocols = Value::Array(allowed_protocols);

    let mut seen: HashSet<String> = HashSet::new();
    let mut unique: Vec<(String, String)> = Vec::new();

    for res in resources {
        if res.href.is_empty() || res.r#as.is_empty() {
            continue;
        }
        let escaped = wprs_formatting::url::esc_url(
            ctx,
            Value::String(res.href.as_bytes().to_vec()),
            protocols.clone(),
            Value::String(b"display".to_vec()),
        )
        .map_err(|e| ScriptError(e.to_string()))?;
        let escaped_href = String::from_utf8_lossy(&escaped.to_string_bytes()).into_owned();
        if escaped_href.is_empty() || !seen.insert(escaped_href.clone()) {
            continue;
        }
        unique.push((escaped_href, res.r#as.clone()));
    }

    if unique.is_empty() {
        return Ok(Vec::new());
    }

    let mut out = Vec::new();
    for (escaped_href, as_val) in unique {
        let escaped_as =
            wprs_formatting::escaping::esc_attr(ctx, as_val.as_bytes()).map_err(|e| match e {
                wprs_formatting::escaping::EscapeError::Unsupported(part) => {
                    ScriptError(part.into())
                }
                wprs_formatting::escaping::EscapeError::Context(_) => {
                    ScriptError("esc_attr option lookup".into())
                }
            })?;
        let as_str = String::from_utf8_lossy(&escaped_as.to_string_bytes()).into_owned();
        out.extend_from_slice(
            format!("<link rel='prefetch' href='{escaped_href}' as='{as_str}' />\n").as_bytes(),
        );
    }

    out.extend(wp_get_inline_script_tag(
        ctx,
        SAFARI_PREFETCH_FALLBACK_JS,
        Vec::new(),
    )?);
    Ok(out)
}
