//! includes/admin/: Native SCF wp-admin menu and screens (`edit.php?post_type=acf-*`,
//! `post-new.php?post_type=acf-*`, `post.php?post_type=acf-*`, Tools, Settings).

pub mod field_groups;
pub mod post_types;
pub mod tools;

use std::sync::Arc;

use crate::includes::api::api_helpers::acf_get_setting;
use crate::includes::render::esc;
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};
use wprs_sdk::{
    AdminPageMeta, AdminPageRegistration, AdminPageRequest, AdminPageResponse, register_admin_page,
};

const SCF_ADMIN_RESPONSIVE_CSS: &str = r#"<style id="scf-admin-responsive">
.acf-headerbar.acf-headerbar-field-editor {
  position: static !important;
  top: 0 !important;
  left: auto !important;
  right: auto !important;
  width: auto !important;
  height: auto !important;
  min-height: 56px;
  margin: 0 0 16px -20px !important;
  padding: 12px 24px !important;
  background: #fff;
  border-bottom: 1px solid #dcdcde;
  box-sizing: border-box;
}
.acf-headerbar.acf-headerbar-field-editor .acf-headerbar-inner,
.acf-headerbar.acf-headerbar-field-editor .acf-headerbar-content {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 10px;
  width: 100%;
  height: auto !important;
  position: static !important;
  margin: 0 !important;
  padding: 0 !important;
}
.acf-headerbar.acf-headerbar-field-editor h1.acf-page-title {
  margin: 0 !important;
  padding: 0 !important;
  line-height: 1.3 !important;
  position: static !important;
}
.acf-field-group-editor,
.acf-admin-wrap {
  max-width: 100%;
  box-sizing: border-box;
}
.acf-field-group-editor *,
.acf-admin-wrap * {
  box-sizing: border-box;
}
.acf-field-group-editor #titlediv.scf-titlediv {
  margin: 16px 0;
  display: flex;
  flex-wrap: wrap;
  gap: 10px;
  align-items: center;
  position: static !important;
}
.acf-field-group-editor #titlediv.scf-titlediv #title {
  flex: 1 1 240px;
  min-width: 0;
  width: 100%;
  font-size: 18px;
  line-height: 1.4;
  padding: 8px 12px;
  height: auto;
  margin: 0;
}
.acf-field-group-editor #titlediv.scf-titlediv .button {
  flex: 0 0 auto;
  margin: 0;
}
.acf-field-group-editor .postbox,
.acf-admin-wrap .postbox {
  min-width: 0;
  max-width: 100%;
  overflow: hidden;
}
.acf-field-group-editor .postbox-header,
.acf-admin-wrap .postbox-header {
  display: flex;
  flex-wrap: wrap;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
  padding: 10px 14px;
  height: auto;
}
.acf-field-group-editor .postbox-header .hndle,
.acf-admin-wrap .postbox-header .hndle {
  margin: 0;
  padding: 0;
}
.acf-field-group-editor .postbox .inside,
.acf-admin-wrap .postbox .inside {
  padding: 12px 14px;
  margin: 0;
}
.acf-field-group-editor .acf-tab-wrap,
.acf-field-group-editor .acf-field-settings-tabs {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  border-bottom: 1px solid #dcdcde;
  margin-bottom: 12px;
  padding-bottom: 10px;
}
.acf-field-group-editor .scf-group-tab.is-active,
.acf-field-group-editor .scf-field-tab.is-active {
  background: #2271b1;
  border-color: #2271b1;
  color: #fff;
}
.acf-field-group-editor .rule-group {
  border: 1px solid #dcdcde;
  border-radius: 4px;
  padding: 10px;
  margin-bottom: 10px;
  background: #fcfcfc;
}
.acf-field-group-editor .rule-row {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-bottom: 8px;
  align-items: center;
}
.acf-field-group-editor .rule-row:last-child {
  margin-bottom: 0;
}
.acf-field-group-editor .rule-row select,
.acf-field-group-editor .rule-row input[type="text"] {
  flex: 1 1 150px;
  min-width: 0;
  max-width: 100%;
  margin: 0;
}
.acf-field-group-editor .rule-row .button {
  flex: 0 0 auto;
  margin: 0;
}
.acf-field-group-editor .acf-field-object {
  border: 1px solid #c3c4c7;
  border-radius: 4px;
  margin-bottom: 10px;
  background: #fff;
  overflow: hidden;
}
.acf-field-group-editor .acf-field-object .handle {
  display: flex;
  flex-wrap: wrap;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
  padding: 10px 14px;
  background: #f6f7f7;
  border-bottom: 1px solid #dcdcde;
}
.acf-field-group-editor .scf-field-meta {
  min-width: 0;
  word-break: break-word;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}
.acf-field-group-editor .scf-field-actions {
  display: flex;
  gap: 6px;
  flex-shrink: 0;
}
.acf-field-group-editor .acf-field-object .settings {
  padding: 12px 14px;
}
.acf-field-group-editor .scf-inline-inputs {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  align-items: center;
}
.acf-admin-wrap .scf-tools-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 20px;
  margin-top: 16px;
}
.acf-admin-wrap .scf-table-wrap {
  width: 100%;
  max-width: 100%;
  overflow-x: auto;
  -webkit-overflow-scrolling: touch;
}
@media screen and (max-width: 782px) {
  .acf-headerbar.acf-headerbar-field-editor {
    margin: 0 -10px 14px -10px !important;
    padding: 12px 14px !important;
    min-height: 0 !important;
  }
  .acf-field-group-editor,
  .acf-admin-wrap {
    margin: 0 0 20px 0 !important;
    padding: 0 4px;
  }
  .acf-field-group-editor #titlediv.scf-titlediv {
    flex-direction: column;
    align-items: stretch;
    margin: 12px 0;
  }
  .acf-field-group-editor #titlediv.scf-titlediv #title {
    flex: 1 1 auto;
    font-size: 16px;
  }
  .acf-field-group-editor #titlediv.scf-titlediv .button {
    width: 100%;
    text-align: center;
    justify-content: center;
  }
  .acf-field-group-editor .rule-row select,
  .acf-field-group-editor .rule-row input[type="text"] {
    flex: 1 1 100% !important;
    width: 100% !important;
  }
  .acf-field-group-editor .form-table th,
  .acf-field-group-editor .form-table td,
  .acf-admin-wrap .form-table th,
  .acf-admin-wrap .form-table td {
    display: block;
    width: 100% !important;
    padding: 6px 0 !important;
  }
  .acf-field-group-editor .form-table input[type="text"],
  .acf-field-group-editor .form-table input[type="number"],
  .acf-field-group-editor .form-table select,
  .acf-field-group-editor .form-table textarea,
  .acf-admin-wrap .form-table input[type="text"],
  .acf-admin-wrap .form-table input[type="number"],
  .acf-admin-wrap .form-table select,
  .acf-admin-wrap .form-table textarea {
    width: 100% !important;
    max-width: 100% !important;
  }
  .acf-field-group-editor .scf-inline-inputs input[type="text"] {
    width: 100px !important;
    flex: 1 1 90px;
  }
  .acf-admin-wrap .scf-tools-grid {
    grid-template-columns: 1fr;
    gap: 14px;
  }
  .acf-admin-wrap .scf-table-wrap .wp-list-table {
    table-layout: auto;
    min-width: 560px;
  }
}
</style>"#;

/// Shared SCF top header bar and stylesheet links.
pub fn scf_admin_head<C: ScfContext>(
    cx: &mut C,
    title: &str,
    add_new_url: Option<&str>,
    add_new_label: &str,
) -> String {
    let base = cx.host_site_url();
    let base = base.trim_end_matches('/');
    let btn = match add_new_url {
        Some(url) => format!(
            " <a href=\"{}\" class=\"acf-btn acf-btn-sm page-title-action\">{}</a>",
            esc(url),
            esc(add_new_label)
        ),
        None => String::new(),
    };
    format!(
        "<link rel=\"stylesheet\" href=\"{base}/wp-content/plugins/secure-custom-fields/assets/build/css/acf-global.min.css\" />\
        <link rel=\"stylesheet\" href=\"{base}/wp-content/plugins/secure-custom-fields/assets/build/css/acf-field-group.min.css\" />\
        {SCF_ADMIN_RESPONSIVE_CSS}\
        <div class=\"acf-headerbar acf-headerbar-field-editor\">\
            <div class=\"acf-headerbar-inner\">\
                <div class=\"acf-headerbar-content\">\
                    <h1 class=\"acf-page-title\">{}</h1>{btn}\
                </div>\
            </div>\
        </div>",
        esc(title),
    )
}

/// Extract string from a `PhpArray` key.
pub fn qstr(arr: &php::PhpArray, key: &str) -> String {
    arr.get_bytes(key.as_bytes())
        .map(php::str_of)
        .unwrap_or_default()
}

/// Extract integer from a `PhpArray` key.
pub fn qint(arr: &php::PhpArray, key: &str) -> i64 {
    arr.get_bytes(key.as_bytes())
        .map(Value::to_int)
        .unwrap_or(0)
}

/// Register the full native SCF wp-admin menu and CPT screen handlers.
pub fn register<C: ScfContext>(cx: &mut C) {
    if !acf_get_setting(cx, "show_admin", Value::Bool(true)).to_bool() {
        return;
    }
    let cap = php::str_of(&acf_get_setting(cx, "capability", s("manage_options")));
    let parent = "edit.php?post_type=acf-field-group";

    // Top-level menu: SCF -> Field Groups
    register_admin_page(
        cx,
        AdminPageRegistration {
            meta: AdminPageMeta {
                slug: parent.into(),
                page_title: "Field Groups".into(),
                menu_title: "SCF".into(),
                capability: cap.clone(),
                parent_slug: None,
                icon: "dashicons-welcome-widgets-menus".into(),
                position: 80,
                ..Default::default()
            },
            handler: Arc::new(|cx: &mut C, req: &AdminPageRequest| {
                field_groups::handle_list(cx, req)
            }),
        },
    );

    // Submenu 1: Field Groups
    register_admin_page(
        cx,
        AdminPageRegistration {
            meta: AdminPageMeta {
                slug: "edit.php?post_type=acf-field-group".into(),
                page_title: "Field Groups".into(),
                menu_title: "Field Groups".into(),
                capability: cap.clone(),
                parent_slug: Some(parent.into()),
                icon: String::new(),
                position: 10,
                ..Default::default()
            },
            handler: Arc::new(|cx: &mut C, req: &AdminPageRequest| {
                field_groups::handle_list(cx, req)
            }),
        },
    );

    // Submenu 2: Post Types
    if acf_get_setting(cx, "enable_post_types", Value::Bool(true)).to_bool() {
        register_admin_page(
            cx,
            AdminPageRegistration {
                meta: AdminPageMeta {
                    slug: "edit.php?post_type=acf-post-type".into(),
                    page_title: "Post Types".into(),
                    menu_title: "Post Types".into(),
                    capability: cap.clone(),
                    parent_slug: Some(parent.into()),
                    icon: String::new(),
                    position: 20,
                    ..Default::default()
                },
                handler: Arc::new(|cx: &mut C, req: &AdminPageRequest| {
                    post_types::handle_list(cx, req, "acf-post-type")
                }),
            },
        );
        // Submenu 3: Taxonomies
        register_admin_page(
            cx,
            AdminPageRegistration {
                meta: AdminPageMeta {
                    slug: "edit.php?post_type=acf-taxonomy".into(),
                    page_title: "Taxonomies".into(),
                    menu_title: "Taxonomies".into(),
                    capability: cap.clone(),
                    parent_slug: Some(parent.into()),
                    icon: String::new(),
                    position: 30,
                    ..Default::default()
                },
                handler: Arc::new(|cx: &mut C, req: &AdminPageRequest| {
                    post_types::handle_list(cx, req, "acf-taxonomy")
                }),
            },
        );
    }

    // Submenu 4: Options Pages
    if acf_get_setting(cx, "enable_options_pages_ui", Value::Bool(true)).to_bool() {
        register_admin_page(
            cx,
            AdminPageRegistration {
                meta: AdminPageMeta {
                    slug: "edit.php?post_type=acf-ui-options-page".into(),
                    page_title: "Options Pages".into(),
                    menu_title: "Options Pages".into(),
                    capability: cap.clone(),
                    parent_slug: Some(parent.into()),
                    icon: String::new(),
                    position: 40,
                    ..Default::default()
                },
                handler: Arc::new(|cx: &mut C, req: &AdminPageRequest| {
                    post_types::handle_list(cx, req, "acf-ui-options-page")
                }),
            },
        );
    }

    // Submenu 5: Tools
    register_admin_page(
        cx,
        AdminPageRegistration {
            meta: AdminPageMeta {
                slug: "edit.php?post_type=acf-field-group&page=acf-tools".into(),
                page_title: "Tools".into(),
                menu_title: "Tools".into(),
                capability: cap.clone(),
                parent_slug: Some(parent.into()),
                icon: String::new(),
                position: 50,
                ..Default::default()
            },
            handler: Arc::new(|cx: &mut C, req: &AdminPageRequest| tools::handle_tools(cx, req)),
        },
    );

    // Submenu 6: Settings
    if acf_get_setting(cx, "show_settings", Value::Bool(true)).to_bool() {
        register_admin_page(
            cx,
            AdminPageRegistration {
                meta: AdminPageMeta {
                    slug: "edit.php?post_type=acf-field-group&page=acf-settings-tab-general".into(),
                    page_title: "Settings".into(),
                    menu_title: "Settings".into(),
                    capability: cap.clone(),
                    parent_slug: Some(parent.into()),
                    icon: String::new(),
                    position: 60,
                    ..Default::default()
                },
                handler: Arc::new(|cx: &mut C, req: &AdminPageRequest| {
                    tools::handle_settings(cx, req)
                }),
            },
        );
    }

    // Hidden CPT routes for `post-new.php?post_type=...` and `post.php?post_type=...`
    register_hidden_route(
        cx,
        "post-new.php?post_type=acf-field-group",
        "Add New Field Group",
        &cap,
        |cx, req| field_groups::handle_editor(cx, req, true),
    );
    register_hidden_route(
        cx,
        "post.php?post_type=acf-field-group",
        "Edit Field Group",
        &cap,
        |cx, req| field_groups::handle_editor(cx, req, false),
    );
    for (pt, add_title, edit_title) in [
        ("acf-post-type", "Add New Post Type", "Edit Post Type"),
        ("acf-taxonomy", "Add New Taxonomy", "Edit Taxonomy"),
        (
            "acf-ui-options-page",
            "Add New Options Page",
            "Edit Options Page",
        ),
    ] {
        register_hidden_route(
            cx,
            &format!("post-new.php?post_type={pt}"),
            add_title,
            &cap,
            move |cx, req| post_types::handle_editor(cx, req, pt, true),
        );
        register_hidden_route(
            cx,
            &format!("post.php?post_type={pt}"),
            edit_title,
            &cap,
            move |cx, req| post_types::handle_editor(cx, req, pt, false),
        );
    }
}

fn register_hidden_route<C: ScfContext>(
    cx: &mut C,
    slug: &str,
    title: &str,
    cap: &str,
    handler: impl Fn(&mut C, &AdminPageRequest) -> AdminPageResponse + Send + Sync + 'static,
) {
    register_admin_page(
        cx,
        AdminPageRegistration {
            meta: AdminPageMeta {
                slug: slug.into(),
                page_title: title.into(),
                menu_title: title.into(),
                capability: cap.into(),
                parent_slug: Some("edit.php?post_type=acf-field-group".into()),
                icon: String::new(),
                position: -1,
                ..Default::default()
            },
            handler: Arc::new(handler),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::includes::acf_field_functions::{acf_get_fields, acf_update_field};
    use crate::includes::acf_field_group_functions::{
        acf_get_field_group, acf_get_field_groups, acf_update_field_group,
    };
    use crate::includes::acf_internal_post_type_functions::acf_get_internal_post_type_posts;
    use crate::includes::api::api_template::get_field;
    use crate::pro::options_page::acf_add_options_page;
    use crate::vectors;
    use crate::wp::options;
    use wprs_php::PhpArray;
    use wprs_sdk::PluginHost;

    fn req_get(pairs: &[(&str, &str)]) -> AdminPageRequest {
        let mut query = PhpArray::new();
        for (k, v) in pairs {
            query.insert(php::key(k), s(v));
        }
        AdminPageRequest {
            method: "GET".into(),
            query,
            post: PhpArray::new(),
            raw_query: String::new(),
        }
    }

    fn req_post(query_pairs: &[(&str, &str)], post: PhpArray) -> AdminPageRequest {
        let mut query = PhpArray::new();
        for (k, v) in query_pairs {
            query.insert(php::key(k), s(v));
        }
        AdminPageRequest {
            method: "POST".into(),
            query,
            post,
            raw_query: String::new(),
        }
    }

    fn boot_admin_ctx(name: &str) -> vectors::ParityCtx {
        let mut cx = vectors::new_ctx(name);
        cx.current_user = 1;
        options::update_option(
            &mut cx,
            "nonce_key",
            s("scf-test-nonce-key"),
            Value::Bool(true),
        );
        options::update_option(
            &mut cx,
            "nonce_salt",
            s("scf-test-nonce-salt"),
            Value::Bool(true),
        );
        crate::secure_custom_fields::boot(&mut cx);
        cx
    }

    #[test]
    fn native_scf_admin_field_group_editor_and_list_crud() {
        let mut cx = boot_admin_ctx("admin-fg");
        // 1. GET Add New Field Group screen: renders all 37 types, 5 field tabs, 4 group tabs, 23 location params.
        let resp = field_groups::handle_editor(&mut cx, &req_get(&[]), true);
        let AdminPageResponse::Html(html) = resp else {
            panic!("expected Html from new field group editor");
        };
        assert!(html.contains("Add New Field Group"));
        for tab in [
            "General",
            "Validation",
            "Presentation",
            "Conditional Logic",
            "Advanced",
            "Location Rules",
            "Group Settings",
            "SCF AI",
        ] {
            assert!(html.contains(tab), "missing tab {tab}");
        }
        for ftype in [
            "wysiwyg",
            "repeater",
            "flexible_content",
            "clone",
            "icon_picker",
            "button_group",
        ] {
            assert!(html.contains(ftype), "missing field type {ftype}");
        }
        for param in [
            "post_type",
            "page_template",
            "taxonomy",
            "user_form",
            "options_page",
        ] {
            assert!(html.contains(param), "missing location param {param}");
        }

        // 2. POST save creates field group + field + location rule.
        let fg_nonce = cx.host_create_nonce("acf_save_field_group");
        let mut post = PhpArray::new();
        post.insert(php::key("_acf_fg_nonce"), s(&fg_nonce));
        post.insert(php::key("post_title"), s("Hero Banner"));
        post.insert(
            php::key("acf_field_group"),
            php::assoc([
                ("key", s("group_admin_test")),
                ("active", s("1")),
                ("show_in_rest", s("1")),
                ("style", s("default")),
                ("position", s("normal")),
                (
                    "location",
                    php::list([php::list([php::assoc([
                        ("param", s("post_type")),
                        ("operator", s("==")),
                        ("value", s("post")),
                    ])])]),
                ),
            ]),
        );
        post.insert(
            php::key("acf_fields"),
            php::list([php::assoc([
                ("key", s("field_admin_hero")),
                ("label", s("Headline")),
                ("name", s("headline")),
                ("type", s("text")),
                ("required", s("1")),
                ("allow_in_bindings", s("1")),
            ])]),
        );
        let save_resp = field_groups::handle_editor(&mut cx, &req_post(&[], post), true);
        assert!(matches!(save_resp, AdminPageResponse::Redirect(_)));

        let saved = acf_get_field_group(&mut cx, &s("group_admin_test"));
        let gid = php::at(&saved, "ID").to_int();
        assert!(gid > 0);
        assert_eq!(php::at_str(&saved, "title"), "Hero Banner");
        let saved_fields = acf_get_fields(&mut cx, &saved);
        assert_eq!(php::values(&saved_fields).len(), 1);
        assert_eq!(
            php::at_str(&php::values(&saved_fields)[0], "name"),
            "headline"
        );

        // 3. List screen shows group, duplicate creates second group, deactivate/activate/trash/untrash/delete work.
        let list_resp = field_groups::handle_list(&mut cx, &req_get(&[]));
        let AdminPageResponse::Html(list_html) = list_resp else {
            panic!("expected list Html");
        };
        assert!(list_html.contains("Hero Banner"));
        assert!(list_html.contains("Duplicate"));

        let gid_str = gid.to_string();
        let act_nonce = cx.host_create_nonce("acf_fg_action");
        assert!(matches!(
            field_groups::handle_list(
                &mut cx,
                &req_get(&[
                    ("acf_action", "duplicate"),
                    ("post", &gid_str),
                    ("_wpnonce", &act_nonce),
                ])
            ),
            AdminPageResponse::Redirect(_)
        ));
        assert_eq!(
            php::values(&acf_get_field_groups(&mut cx, &php::empty_array())).len(),
            2
        );

        assert!(matches!(
            field_groups::handle_list(
                &mut cx,
                &req_get(&[
                    ("acf_action", "deactivate"),
                    ("post", &gid_str),
                    ("_wpnonce", &act_nonce),
                ])
            ),
            AdminPageResponse::Redirect(_)
        ));
        assert!(!php::at(&acf_get_field_group(&mut cx, &Value::Int(gid)), "active").to_bool());

        assert!(matches!(
            field_groups::handle_list(
                &mut cx,
                &req_get(&[
                    ("acf_action", "activate"),
                    ("post", &gid_str),
                    ("_wpnonce", &act_nonce),
                ])
            ),
            AdminPageResponse::Redirect(_)
        ));
        assert!(php::at(&acf_get_field_group(&mut cx, &Value::Int(gid)), "active").to_bool());

        assert!(matches!(
            field_groups::handle_list(
                &mut cx,
                &req_get(&[
                    ("acf_action", "trash"),
                    ("post", &gid_str),
                    ("_wpnonce", &act_nonce),
                ])
            ),
            AdminPageResponse::Redirect(_)
        ));
        assert!(matches!(
            field_groups::handle_list(
                &mut cx,
                &req_get(&[
                    ("acf_action", "untrash"),
                    ("post", &gid_str),
                    ("_wpnonce", &act_nonce),
                ])
            ),
            AdminPageResponse::Redirect(_)
        ));
        assert!(matches!(
            field_groups::handle_list(
                &mut cx,
                &req_get(&[
                    ("acf_action", "delete"),
                    ("post", &gid_str),
                    ("_wpnonce", &act_nonce),
                ])
            ),
            AdminPageResponse::Redirect(_)
        ));
        assert!(!acf_get_field_group(&mut cx, &Value::Int(gid)).to_bool());
    }

    #[test]
    fn native_scf_admin_post_types_taxonomies_tools_settings_and_options_page() {
        let mut cx = boot_admin_ctx("admin-ipt");

        // 1. Create a CPT via native admin editor.
        let ipt_nonce = cx.host_create_nonce("acf_save_ipt");
        let mut pt_post = PhpArray::new();
        pt_post.insert(php::key("_acf_ipt_nonce"), s(&ipt_nonce));
        pt_post.insert(php::key("title"), s("Books"));
        pt_post.insert(php::key("post_type"), s("book"));
        pt_post.insert(php::key("active"), s("1"));
        pt_post.insert(php::key("public"), s("1"));
        pt_post.insert(php::key("show_in_rest"), s("1"));
        assert!(matches!(
            post_types::handle_editor(&mut cx, &req_post(&[], pt_post), "acf-post-type", true),
            AdminPageResponse::Redirect(_)
        ));
        let pts = acf_get_internal_post_type_posts(&mut cx, "acf-post-type", &php::empty_array());
        assert_eq!(php::values(&pts).len(), 1);
        let AdminPageResponse::Html(pt_list) =
            post_types::handle_list(&mut cx, &req_get(&[]), "acf-post-type")
        else {
            panic!("expected CPT list Html");
        };
        assert!(pt_list.contains("Books"));

        // 2. Tools: Import JSON, Export JSON, Generate PHP.
        let tools_nonce = cx.host_create_nonce("acf_tools");
        let import_json = r#"[{"key":"group_imported_1","title":"Imported Group","fields":[{"key":"field_imp_1","label":"Imp Field","name":"imp_field","type":"text"}],"location":[[{"param":"post_type","operator":"==","value":"post"}]],"active":true}]"#;
        let mut imp_post = PhpArray::new();
        imp_post.insert(php::key("_acf_tools_nonce"), s(&tools_nonce));
        imp_post.insert(php::key("acf_tool_action"), s("import_json"));
        imp_post.insert(php::key("import_json"), s(import_json));
        let AdminPageResponse::Html(imp_html) =
            tools::handle_tools(&mut cx, &req_post(&[], imp_post))
        else {
            panic!("expected tools import Html");
        };
        assert!(imp_html.contains("Imported 1 item(s)."));
        assert!(acf_get_field_group(&mut cx, &s("group_imported_1")).to_bool());

        let mut exp_post = PhpArray::new();
        exp_post.insert(php::key("_acf_tools_nonce"), s(&tools_nonce));
        exp_post.insert(php::key("acf_tool_action"), s("export_json"));
        exp_post.insert(php::key("keys"), php::list([s("group_imported_1")]));
        let AdminPageResponse::Download { filename, body, .. } =
            tools::handle_tools(&mut cx, &req_post(&[], exp_post))
        else {
            panic!("expected JSON Download");
        };
        assert_eq!(filename, "scf-export.json");
        assert!(String::from_utf8_lossy(&body).contains("group_imported_1"));

        let mut php_post = PhpArray::new();
        php_post.insert(php::key("_acf_tools_nonce"), s(&tools_nonce));
        php_post.insert(php::key("acf_tool_action"), s("generate_php"));
        php_post.insert(php::key("keys"), php::list([s("group_imported_1")]));
        let AdminPageResponse::Html(php_html) =
            tools::handle_tools(&mut cx, &req_post(&[], php_post))
        else {
            panic!("expected Generate PHP Html");
        };
        assert!(php_html.contains("acf_add_local_field_group"));

        // 3. Settings screen saves options.
        let set_nonce = cx.host_create_nonce("acf_settings");
        let mut set_post = PhpArray::new();
        set_post.insert(php::key("_acf_settings_nonce"), s(&set_nonce));
        set_post.insert(php::key("rest_api_enabled"), s("1"));
        set_post.insert(php::key("enable_shortcode"), s("1"));
        let AdminPageResponse::Html(set_html) =
            tools::handle_settings(&mut cx, &req_post(&[], set_post))
        else {
            panic!("expected Settings Html");
        };
        assert!(set_html.contains("Settings saved."));
        assert_eq!(
            php::str_of(&options::get_option(&mut cx, "acf_rest_api_enabled", s(""))),
            "1"
        );

        // 4. Live Pro Options Page render + POST save + get_field(..., "options") readback!
        let _op = acf_add_options_page(
            &mut cx,
            &php::assoc([
                ("page_title", s("Site Settings")),
                ("menu_slug", s("site-settings")),
            ]),
        );
        let fg = acf_update_field_group(
            &mut cx,
            php::assoc([
                ("key", s("group_opts_1")),
                ("title", s("Options Fields")),
                (
                    "location",
                    php::list([php::list([php::assoc([
                        ("param", s("options_page")),
                        ("operator", s("==")),
                        ("value", s("site-settings")),
                    ])])]),
                ),
            ]),
        );
        let _f = acf_update_field(
            &mut cx,
            php::assoc([
                ("key", s("field_opt_tagline")),
                ("label", s("Tagline")),
                ("name", s("site_tagline")),
                ("type", s("text")),
                ("parent", php::at(&fg, "ID")),
            ]),
            &[],
        );

        let reg = cx
            .plugin_extensions
            .find_admin_page("site-settings")
            .expect("options page registered");
        let AdminPageResponse::Html(opt_html) = (reg.handler)(&mut cx, &req_get(&[])) else {
            panic!("expected Options Page Html");
        };
        assert!(opt_html.contains("Site Settings"));
        assert!(opt_html.contains("field_opt_tagline"));

        let opt_nonce = cx.host_create_nonce(
            &crate::includes::forms::form_nonce_action_for_options_page("site-settings", "options"),
        );
        let mut opt_post = PhpArray::new();
        opt_post.insert(php::key("_acf_nonce"), s(&opt_nonce));
        opt_post.insert(
            php::key("acf"),
            php::assoc([("field_opt_tagline", s("Built in Rust"))]),
        );
        assert!(matches!(
            (reg.handler)(&mut cx, &req_post(&[], opt_post)),
            AdminPageResponse::Redirect(_)
        ));
        let val = get_field(&mut cx, &s("site_tagline"), s("options"), true, true);
        assert_eq!(php::str_of(&val), "Built in Rust");
    }
}
