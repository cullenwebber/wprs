//! includes/forms/: SCF meta boxes and form save handlers on Post, Page, Term, User,
//! and Options screens, driven by real SCF field groups (`acf_get_field_groups`),
//! all 23 SCF location rules, and `acf_update_values`.

use std::sync::Arc;

use crate::includes::acf_field_functions::acf_get_fields;
use crate::includes::acf_field_group_functions::acf_get_field_groups;
use crate::includes::acf_value_functions::{acf_update_values, acf_update_values_for_screen};
use crate::includes::acf_wp_functions::acf_decode_post_id;
use crate::includes::render::{acf_render_fields, esc};
use crate::wp::ScfContext;
use crate::wp::php::{self, PhpArray, Value, s};
use wprs_sdk::{MetaBoxPost, MetaBoxRegistration, register_meta_box};

/// Register SCF meta boxes for Post, Page, Term, and User edit screens.
pub fn register<C: ScfContext>(cx: &mut C) {
    // 1. Post & Page edit screens (block editor + classic post.php save).
    register_meta_box(
        cx,
        MetaBoxRegistration {
            id: "acf-field-groups".into(),
            title: "Custom Fields".into(),
            post_types: vec!["post".into(), "page".into()],
            context: "normal".into(),
            render: Arc::new(|cx: &mut C, post: &MetaBoxPost| render_post_groups(cx, post)),
            save_post: Some(Arc::new(|cx: &mut C, post_id: i64, form: &PhpArray| {
                save_acf_form(cx, &Value::Int(post_id), form);
            })),
        },
    );

    // 2. Term edit screens (`term.php?taxonomy=...&tag_ID=...`).
    register_meta_box(
        cx,
        MetaBoxRegistration {
            id: "acf-term-fields".into(),
            title: "SCF Term Fields".into(),
            post_types: vec!["term".into()],
            context: "normal".into(),
            render: Arc::new(|cx: &mut C, term: &MetaBoxPost| render_term_groups(cx, term)),
            save_post: Some(Arc::new(|cx: &mut C, term_id: i64, form: &PhpArray| {
                save_acf_form(cx, &s(&format!("term_{term_id}")), form);
            })),
        },
    );

    // 3. User edit / profile screens (`profile.php`, `user-edit.php`).
    register_meta_box(
        cx,
        MetaBoxRegistration {
            id: "acf-user-fields".into(),
            title: "SCF User Fields".into(),
            post_types: vec!["user".into()],
            context: "normal".into(),
            render: Arc::new(|cx: &mut C, user: &MetaBoxPost| render_user_groups(cx, user)),
            save_post: Some(Arc::new(|cx: &mut C, user_id: i64, form: &PhpArray| {
                save_acf_form(cx, &s(&format!("user_{user_id}")), form);
            })),
        },
    );
}

/// Scoped CSRF nonce action for post edit forms.
pub fn form_nonce_action_for_post(post_id: i64) -> String {
    format!("acf_save_post:post:{post_id}")
}

/// Scoped CSRF nonce action for term edit forms.
pub fn form_nonce_action_for_term(term_id: i64) -> String {
    format!("acf_save_post:term:{term_id}")
}

/// Scoped CSRF nonce action for user profile edit forms.
pub fn form_nonce_action_for_user(user_id: i64) -> String {
    format!("acf_save_post:user:{user_id}")
}

/// Scoped CSRF nonce action for an Options Page form.
pub fn form_nonce_action_for_options_page(slug: &str, post_id: &str) -> String {
    format!("acf_save_post:options:{slug}:{post_id}")
}

/// Resolve the target-scoped CSRF nonce action for `post_id` (and optional options page slug).
pub fn form_nonce_action_for_target<C: ScfContext>(
    cx: &mut C,
    post_id: &Value,
    options_page_slug: Option<&str>,
) -> String {
    if let Some(slug) = options_page_slug {
        return form_nonce_action_for_options_page(slug, &php::str_of(post_id));
    }
    let decoded = acf_decode_post_id(cx, post_id);
    match php::at_str(&decoded, "type").as_str() {
        "post" => form_nonce_action_for_post(php::at(&decoded, "id").to_int()),
        "term" => form_nonce_action_for_term(php::at(&decoded, "id").to_int()),
        "user" => form_nonce_action_for_user(php::at(&decoded, "id").to_int()),
        other => format!("acf_save_post:{other}:{}", php::str_of(post_id)),
    }
}

fn render_post_groups<C: ScfContext>(cx: &mut C, post: &MetaBoxPost) -> String {
    let screen = php::assoc([
        ("post_id", Value::Int(post.id)),
        ("post_type", s(&post.post_type)),
        ("post_status", s(&post.post_status)),
        ("page_template", s(&post.page_template)),
    ]);
    let groups = acf_get_field_groups(cx, &screen);
    let list = php::values(&groups);
    if list.is_empty() {
        return String::new();
    }
    let nonce_action = form_nonce_action_for_post(post.id);
    let nonce = cx.host_create_nonce(&nonce_action);
    let mut out = format!(
        "<div id=\"acf-form-data\" class=\"acf-hidden\"><input type=\"hidden\" name=\"_acf_screen\" value=\"post\" /><input type=\"hidden\" name=\"_acf_post_id\" value=\"{}\" /><input type=\"hidden\" name=\"_acf_nonce\" value=\"{}\" /><input type=\"hidden\" name=\"_acf_changed\" value=\"0\" /></div>\n",
        post.id,
        esc(&nonce)
    );
    let pid = Value::Int(post.id);
    for group in list {
        let title = php::at_str(&group, "title");
        let gkey = php::at_str(&group, "key");
        let fields = acf_get_fields(cx, &group);
        let rendered = acf_render_fields(cx, &fields, &pid, "div", "label");
        out.push_str(&format!(
            "<div class=\"acf-postbox\" data-key=\"{}\"><h3 class=\"acf-group-title\">{}</h3><div class=\"acf-fields -top\">{rendered}</div></div>\n",
            esc(&gkey),
            esc(&title),
        ));
    }
    out
}

fn render_term_groups<C: ScfContext>(cx: &mut C, term: &MetaBoxPost) -> String {
    let taxonomy = &term.page_template;
    let screen = php::assoc([("taxonomy", s(taxonomy))]);
    let groups = acf_get_field_groups(cx, &screen);
    let list = php::values(&groups);
    if list.is_empty() {
        return String::new();
    }
    let nonce_action = form_nonce_action_for_term(term.id);
    let nonce = cx.host_create_nonce(&nonce_action);
    let pid = s(&format!("term_{}", term.id));
    let mut out = format!(
        "<tr class=\"acf-hidden\"><td colspan=\"2\"><input type=\"hidden\" name=\"_acf_screen\" value=\"taxonomy\" /><input type=\"hidden\" name=\"_acf_post_id\" value=\"term_{}\" /><input type=\"hidden\" name=\"_acf_nonce\" value=\"{}\" /></td></tr>\n",
        term.id,
        esc(&nonce)
    );
    for group in list {
        let title = php::at_str(&group, "title");
        let fields = acf_get_fields(cx, &group);
        out.push_str(&format!(
            "<tr class=\"acf-term-group-heading\"><th colspan=\"2\"><h2>{}</h2></th></tr>\n",
            esc(&title)
        ));
        out.push_str(&acf_render_fields(cx, &fields, &pid, "tr", "field"));
    }
    out
}

fn render_user_groups<C: ScfContext>(cx: &mut C, user: &MetaBoxPost) -> String {
    let screen = php::assoc([("user_id", Value::Int(user.id)), ("user_form", s("edit"))]);
    let groups = acf_get_field_groups(cx, &screen);
    let list = php::values(&groups);
    if list.is_empty() {
        return String::new();
    }
    let nonce_action = form_nonce_action_for_user(user.id);
    let nonce = cx.host_create_nonce(&nonce_action);
    let pid = s(&format!("user_{}", user.id));
    let mut out = format!(
        "<div id=\"acf-form-data\" class=\"acf-hidden\"><input type=\"hidden\" name=\"_acf_screen\" value=\"user\" /><input type=\"hidden\" name=\"_acf_post_id\" value=\"user_{}\" /><input type=\"hidden\" name=\"_acf_nonce\" value=\"{}\" /></div>\n",
        user.id,
        esc(&nonce)
    );
    for group in list {
        let title = php::at_str(&group, "title");
        let fields = acf_get_fields(cx, &group);
        let rows = acf_render_fields(cx, &fields, &pid, "tr", "label");
        out.push_str(&format!(
            "<h2>{}</h2>\n<table class=\"form-table acf-fields\" role=\"presentation\"><tbody>{rows}</tbody></table>\n",
            esc(&title)
        ));
    }
    out
}

/// Save submitted `acf[field_key] => value` POST array for a Post, Page, Term, or User screen.
pub fn save_acf_form<C: ScfContext>(cx: &mut C, post_id: &Value, form: &PhpArray) {
    let Some(acf_vals) = form.get_bytes(b"acf") else {
        return;
    };
    let Some(nonce_val) = form.get_bytes(b"_acf_nonce") else {
        return;
    };
    let nonce = php::str_of(nonce_val);
    let nonce_action = form_nonce_action_for_target(cx, post_id, None);
    if nonce.is_empty() || !cx.host_verify_nonce(&nonce, &nonce_action) {
        return;
    }
    acf_update_values(cx, acf_vals, post_id);
}

/// Save submitted `acf[field_key] => value` POST array for a specific Pro Options Page.
/// Returns `false` if the target-scoped CSRF nonce is missing or invalid.
pub fn save_acf_options_page_form<C: ScfContext>(
    cx: &mut C,
    slug: &str,
    post_id: &Value,
    form: &PhpArray,
) -> bool {
    let Some(nonce_val) = form.get_bytes(b"_acf_nonce") else {
        return false;
    };
    let nonce = php::str_of(nonce_val);
    let nonce_action = form_nonce_action_for_options_page(slug, &php::str_of(post_id));
    if nonce.is_empty() || !cx.host_verify_nonce(&nonce, &nonce_action) {
        return false;
    }
    if let Some(acf_vals) = form.get_bytes(b"acf") {
        acf_update_values_for_screen(cx, acf_vals, post_id, Some(slug));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::includes::api::api_template::{get_field, update_field};
    use crate::includes::local_fields::acf_add_local_field_group;
    use wprs_sdk::PluginHost;

    #[test]
    fn scf_meta_boxes_render_and_save_for_post_term_and_user() {
        let mut cx = crate::vectors::new_ctx("forms-render-save");
        crate::wp::options::update_option(
            &mut cx,
            "nonce_key",
            s("scf-test-nonce-key"),
            Value::Bool(true),
        );
        crate::wp::options::update_option(
            &mut cx,
            "nonce_salt",
            s("scf-test-nonce-salt"),
            Value::Bool(true),
        );
        crate::secure_custom_fields::boot(&mut cx);
        cx.current_user = 1;

        let group = php::assoc([
            ("key", s("group_forms")),
            ("title", s("E2E Form Group")),
            (
                "location",
                php::list([
                    php::list([php::assoc([
                        ("param", s("post_type")),
                        ("operator", s("==")),
                        ("value", s("post")),
                    ])]),
                    php::list([php::assoc([
                        ("param", s("taxonomy")),
                        ("operator", s("==")),
                        ("value", s("category")),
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
                php::list([
                    php::assoc([
                        ("key", s("field_f_text")),
                        ("name", s("f_text")),
                        ("label", s("F Text")),
                        ("type", s("text")),
                    ]),
                    php::assoc([
                        ("key", s("field_f_range")),
                        ("name", s("f_range")),
                        ("label", s("F Range")),
                        ("type", s("range")),
                    ]),
                    php::assoc([
                        ("key", s("field_f_pw")),
                        ("name", s("f_pw")),
                        ("label", s("F Password")),
                        ("type", s("password")),
                    ]),
                    php::assoc([
                        ("key", s("field_f_bg")),
                        ("name", s("f_bg")),
                        ("label", s("F Button Group")),
                        ("type", s("button_group")),
                        ("choices", php::assoc([("a", s("A")), ("b", s("B"))])),
                    ]),
                ]),
            ),
        ]);
        acf_add_local_field_group(&mut cx, &group);
        update_field(&mut cx, &s("field_f_text"), s("Seeded Post"), Value::Int(1));
        update_field(&mut cx, &s("field_f_text"), s("Seeded Term"), s("term_1"));
        update_field(&mut cx, &s("field_f_text"), s("Seeded User"), s("user_1"));

        // Post meta box renders all 4 fields including range, password, button_group.
        let post_html = render_post_groups(
            &mut cx,
            &MetaBoxPost {
                id: 1,
                post_type: "post".into(),
                post_status: "publish".into(),
                post_title: "Hello".into(),
                page_template: String::new(),
            },
        );
        assert!(post_html.contains("acf-field-text"));
        assert!(post_html.contains("acf-field-range"));
        assert!(post_html.contains("acf-field-password"));
        assert!(post_html.contains("acf-field-button-group"));
        assert!(post_html.contains("Seeded Post"));

        // Term screen renders `.acf-field` rows with seeded term value.
        let term_html = render_term_groups(
            &mut cx,
            &MetaBoxPost {
                id: 1,
                post_type: "term".into(),
                post_status: "publish".into(),
                post_title: "Uncategorized".into(),
                page_template: "category".into(),
            },
        );
        assert!(term_html.contains("Seeded Term"));

        // User screen renders `.acf-field` rows with seeded user value & saves roundtrip.
        let user_html = render_user_groups(
            &mut cx,
            &MetaBoxPost {
                id: 1,
                post_type: "user".into(),
                post_status: "profile".into(),
                post_title: "admin".into(),
                page_template: String::new(),
            },
        );
        assert!(user_html.contains("Seeded User"));

        let mut form = PhpArray::new();
        let save_nonce = cx.host_create_nonce(&form_nonce_action_for_user(1));
        form.insert(php::key("_acf_nonce"), s(&save_nonce));
        form.insert(
            php::key("acf"),
            php::assoc([("field_f_text", s("User Roundtrip Saved"))]),
        );
        save_acf_form(&mut cx, &s("user_1"), &form);
        assert_eq!(
            get_field(&mut cx, &s("f_text"), s("user_1"), true, false),
            s("User Roundtrip Saved")
        );
    }

    #[test]
    fn form_save_enforces_scoped_nonces_field_group_location_and_options_capabilities() {
        use crate::pro::options_page::acf_add_options_page;
        use wprs_sdk::{AdminPageRequest, AdminPageResponse};

        let mut cx = crate::vectors::new_ctx("forms-scope-authz");
        crate::wp::options::update_option(
            &mut cx,
            "nonce_key",
            s("scf-scope-nonce-key"),
            Value::Bool(true),
        );
        crate::wp::options::update_option(
            &mut cx,
            "nonce_salt",
            s("scf-scope-nonce-salt"),
            Value::Bool(true),
        );
        crate::secure_custom_fields::boot(&mut cx);

        // Create a real lower-privileged Author user (has edit_posts, lacks manage_options & edit_users).
        let author_id = cx
            .host_create_user(
                "author_bob",
                "bob@example.com",
                "strong-pass-123!",
                "author",
            )
            .expect("create author user");
        cx.current_user = author_id;
        assert!(cx.host_current_user_can("edit_posts"));
        assert!(!cx.host_current_user_can("manage_options"));

        // Register two options pages sharing post_id = "options": one for edit_posts, one for manage_options.
        acf_add_options_page(
            &mut cx,
            &php::assoc([
                ("page_title", s("Editor Options")),
                ("menu_slug", s("editor-opts")),
                ("capability", s("edit_posts")),
                ("post_id", s("options")),
            ]),
        );
        acf_add_options_page(
            &mut cx,
            &php::assoc([
                ("page_title", s("Admin Options")),
                ("menu_slug", s("admin-opts")),
                ("capability", s("manage_options")),
                ("post_id", s("options")),
            ]),
        );

        acf_add_local_field_group(
            &mut cx,
            &php::assoc([
                ("key", s("group_editor_opts")),
                ("title", s("Editor Opts Group")),
                (
                    "location",
                    php::list([php::list([php::assoc([
                        ("param", s("options_page")),
                        ("operator", s("==")),
                        ("value", s("editor-opts")),
                    ])])]),
                ),
                (
                    "fields",
                    php::list([php::assoc([
                        ("key", s("field_editor_note")),
                        ("name", s("editor_note")),
                        ("label", s("Editor Note")),
                        ("type", s("text")),
                    ])]),
                ),
            ]),
        );
        acf_add_local_field_group(
            &mut cx,
            &php::assoc([
                ("key", s("group_admin_opts")),
                ("title", s("Admin Opts Group")),
                (
                    "location",
                    php::list([php::list([php::assoc([
                        ("param", s("options_page")),
                        ("operator", s("==")),
                        ("value", s("admin-opts")),
                    ])])]),
                ),
                (
                    "fields",
                    php::list([php::assoc([
                        ("key", s("field_admin_secret")),
                        ("name", s("admin_secret")),
                        ("label", s("Admin Secret")),
                        ("type", s("text")),
                    ])]),
                ),
            ]),
        );

        // Seed initial values.
        update_field(
            &mut cx,
            &s("field_editor_note"),
            s("Original Editor"),
            s("options"),
        );
        update_field(
            &mut cx,
            &s("field_admin_secret"),
            s("Original Admin"),
            s("options"),
        );

        let editor_page = cx
            .plugin_extensions
            .find_admin_page("editor-opts")
            .expect("editor-opts registered");
        let admin_page = cx
            .plugin_extensions
            .find_admin_page("admin-opts")
            .expect("admin-opts registered");

        // Author cannot access admin-opts at all.
        let denied = (admin_page.handler)(
            &mut cx,
            &AdminPageRequest {
                method: "GET".into(),
                ..Default::default()
            },
        );
        assert!(matches!(
            denied,
            AdminPageResponse::Error { status: 403, .. }
        ));

        // Author submits BOTH editor_note and admin_secret to editor-opts using editor-opts's valid nonce.
        let editor_nonce = cx.host_create_nonce(&form_nonce_action_for_options_page(
            "editor-opts",
            "options",
        ));
        let mut attack_post = PhpArray::new();
        attack_post.insert(php::key("_acf_nonce"), s(&editor_nonce));
        attack_post.insert(
            php::key("acf"),
            php::assoc([
                ("field_editor_note", s("Author Updated")),
                ("field_admin_secret", s("Pwned By Author")),
            ]),
        );
        let resp = (editor_page.handler)(
            &mut cx,
            &AdminPageRequest {
                method: "POST".into(),
                post: attack_post.clone(),
                ..Default::default()
            },
        );
        assert!(matches!(resp, AdminPageResponse::Redirect(_)));
        // Own-group field updated, but cross-group admin field MUST NOT be overwritten!
        assert_eq!(
            get_field(&mut cx, &s("editor_note"), s("options"), true, false),
            s("Author Updated")
        );
        assert_eq!(
            get_field(&mut cx, &s("admin_secret"), s("options"), true, false),
            s("Original Admin")
        );

        // Replaying editor-opts nonce against user_1 or direct acf_update_values on options fails.
        save_acf_form(&mut cx, &s("user_1"), &attack_post);
        acf_update_values(
            &mut cx,
            &php::assoc([("field_admin_secret", s("Direct Overwrite"))]),
            &s("options"),
        );
        assert_eq!(
            get_field(&mut cx, &s("admin_secret"), s("options"), true, false),
            s("Original Admin")
        );

        // Admin submitting to admin-opts with a mismatched (editor-opts) nonce is rejected with 403.
        cx.current_user = 1;
        let bad_nonce_resp = (admin_page.handler)(
            &mut cx,
            &AdminPageRequest {
                method: "POST".into(),
                post: attack_post,
                ..Default::default()
            },
        );
        assert!(matches!(
            bad_nonce_resp,
            AdminPageResponse::Error { status: 403, .. }
        ));

        // Admin submitting to admin-opts with admin-opts's scoped nonce updates admin_secret only.
        let admin_nonce =
            cx.host_create_nonce(&form_nonce_action_for_options_page("admin-opts", "options"));
        let mut legit_post = PhpArray::new();
        legit_post.insert(php::key("_acf_nonce"), s(&admin_nonce));
        legit_post.insert(
            php::key("acf"),
            php::assoc([
                ("field_admin_secret", s("Legit Admin Update")),
                ("field_editor_note", s("Cross Group Ignored")),
            ]),
        );
        let ok_resp = (admin_page.handler)(
            &mut cx,
            &AdminPageRequest {
                method: "POST".into(),
                post: legit_post,
                ..Default::default()
            },
        );
        assert!(matches!(ok_resp, AdminPageResponse::Redirect(_)));
        assert_eq!(
            get_field(&mut cx, &s("admin_secret"), s("options"), true, false),
            s("Legit Admin Update")
        );
        assert_eq!(
            get_field(&mut cx, &s("editor_note"), s("options"), true, false),
            s("Author Updated")
        );
    }
}
