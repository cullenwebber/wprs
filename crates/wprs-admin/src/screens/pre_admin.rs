//! wp-admin files that answer before admin.php's bootstrap: include files
//! that exit without ABSPATH, and entry points that load wp-load.php only
//! (no classic theme load, no auth_redirect()). Add such a file here, not
//! to admin::serve.
use super::{Result, misc};
use crate::Ctx;
use wprs_feeds::Response;

type Serve = fn(&mut Ctx, &str) -> Result<Response>;

/// One file: the request methods it answers (empty: every method) and its
/// handler. A request with another method goes on to the admin screens.
struct Entry {
    path: &'static str,
    methods: &'static [&'static str],
    serve: Serve,
}

const ANY: &[&str] = &[];
const GET: &[&str] = &["GET"];
const GET_POST: &[&str] = &["GET", "POST"];
const GET_POST_OPTIONS: &[&str] = &["GET", "POST", "OPTIONS"];

/// Include files that start with `if ( ! defined( 'ABSPATH' ) ) exit;`.
const fn guarded(path: &'static str) -> Entry {
    Entry {
        path,
        methods: ANY,
        serve: empty_page,
    }
}

const ENTRIES: &[Entry] = &[
    guarded("/wp-admin/admin-footer.php"),
    guarded("/wp-admin/admin-functions.php"),
    guarded("/wp-admin/admin-header.php"),
    guarded("/wp-admin/custom-background.php"),
    guarded("/wp-admin/custom-header.php"),
    guarded("/wp-admin/edit-form-advanced.php"),
    guarded("/wp-admin/edit-form-blocks.php"),
    guarded("/wp-admin/edit-form-comment.php"),
    guarded("/wp-admin/edit-link-form.php"),
    guarded("/wp-admin/edit-tag-form.php"),
    guarded("/wp-admin/link-parse-opml.php"),
    guarded("/wp-admin/menu-header.php"),
    guarded("/wp-admin/menu.php"),
    guarded("/wp-admin/network/menu.php"),
    guarded("/wp-admin/options-head.php"),
    guarded("/wp-admin/site-health-info.php"),
    guarded("/wp-admin/user/menu.php"),
    guarded("/wp-admin/widgets-form-blocks.php"),
    guarded("/wp-admin/widgets-form.php"),
    // install-helper.php loads wp-load.php and only defines functions.
    Entry {
        path: "/wp-admin/install-helper.php",
        methods: ANY,
        serve: empty_page,
    },
    Entry {
        path: "/wp-admin/upgrade-functions.php",
        methods: ANY,
        serve: upgrade_functions,
    },
    // moderation.php loads wp-load.php only: no admin bootstrap.
    Entry {
        path: "/wp-admin/moderation.php",
        methods: GET_POST,
        serve: |ctx, _| misc::moderation(ctx),
    },
    // upgrade.php: wp-load.php only.
    Entry {
        path: "/wp-admin/upgrade.php",
        methods: GET,
        serve: misc::upgrade,
    },
    // admin-post.php: wp-load.php and admin_init, no auth_redirect().
    Entry {
        path: "/wp-admin/admin-post.php",
        methods: GET_POST_OPTIONS,
        serve: misc::admin_post,
    },
];

/// The response of a file in ENTRIES, or None for any other request.
pub(super) fn serve(ctx: &mut Ctx, path: &str, query: &str) -> Result<Option<Response>> {
    if path == "/wp-admin/tools.php"
        && let Some(response) = misc::tools_redirect(ctx, query)?
    {
        return Ok(Some(response));
    }
    let Some(entry) = ENTRIES.iter().find(|e| {
        e.path == path && (e.methods.is_empty() || e.methods.contains(&ctx.method.as_str()))
    }) else {
        return Ok(None);
    };
    (entry.serve)(ctx, query).map(Some)
}

/// Requested directly, nothing has defined ABSPATH (or nothing prints), so
/// PHP answers an empty page with its default content type.
fn empty_page(_: &mut Ctx, _: &str) -> Result<Response> {
    Ok(Response {
        status: 200,
        headers: vec![("Content-Type".into(), "text/html; charset=UTF-8".into())],
        body: Vec::new(),
    })
}

/// upgrade-functions.php calls _deprecated_file() before anything loads
/// WordPress. Never disclose absolute server paths (`INSTALL_ROOT`) to
/// unauthenticated callers.
fn upgrade_functions(_: &mut Ctx, _: &str) -> Result<Response> {
    Ok(upgrade_functions_response())
}

fn upgrade_functions_response() -> Response {
    Response {
        status: 500,
        headers: vec![("Content-Type".into(), "text/html; charset=UTF-8".into())],
        body: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::ENTRIES;

    /// serve() takes the first entry whose path and method match, so two
    /// entries for one path must answer different methods, and an entry for
    /// every method (empty list) must be the only one for its path.
    #[test]
    fn entries_do_not_shadow_each_other() {
        for (i, a) in ENTRIES.iter().enumerate() {
            assert!(a.path.starts_with("/wp-admin/"), "{}", a.path);
            for b in &ENTRIES[i + 1..] {
                if a.path != b.path {
                    continue;
                }
                assert!(
                    !a.methods.is_empty()
                        && !b.methods.is_empty()
                        && !a.methods.iter().any(|m| b.methods.contains(m)),
                    "ENTRIES has overlapping entries for {}",
                    a.path
                );
            }
        }
    }

    #[test]
    fn upgrade_functions_does_not_disclose_install_root() {
        let resp = super::upgrade_functions_response();
        assert_eq!(resp.status, 500);
        assert!(
            resp.body.is_empty(),
            "upgrade-functions.php must not disclose filesystem paths or stack traces"
        );
    }
}
