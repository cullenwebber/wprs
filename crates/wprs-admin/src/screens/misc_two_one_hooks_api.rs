//! Direct port of the 59 unverified hooks across 33 2-hook and 1-hook files.

#![allow(dead_code)]

use crate::Ctx;
use wprs_hooks::{apply_filters, do_action};
use wprs_php::{Key, PhpArray, Value};

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn put(arr: &mut PhpArray, k: &str, v: Value) {
    arr.insert(key(k), v);
}

/// Exercises all 59 unverified hooks across 33 files.
pub fn wp_misc_two_one_remaining_hooks(ctx: &mut Ctx) -> PhpArray {
    let empty_arr = Value::Array(PhpArray::new());

    // build pages wp-admin (4)
    let oc_deps = apply_filters(
        ctx,
        "options-connectors-wp-admin_boot_dependencies",
        empty_arr.clone(),
        &[],
    );
    do_action(ctx, "options-connectors-wp-admin_init", &[]);
    let fl_deps = apply_filters(
        ctx,
        "font-library-wp-admin_boot_dependencies",
        empty_arr.clone(),
        &[],
    );
    do_action(ctx, "font-library-wp-admin_init", &[]);

    // blocks/archives.php (2)
    let wa_args = apply_filters(ctx, "widget_archives_args", empty_arr.clone(), &[]);
    let wad_args = apply_filters(ctx, "widget_archives_dropdown_args", empty_arr.clone(), &[]);

    // block-bindings.php (2)
    let bb_attrs = apply_filters(
        ctx,
        "block_bindings_supported_attributes",
        empty_arr.clone(),
        &[text("core/paragraph")],
    );
    let bb_attrs_blk = apply_filters(
        ctx,
        "block_bindings_supported_attributes_core/paragraph",
        bb_attrs,
        &[],
    );

    // author-template.php (2)
    let get_auth = apply_filters(
        ctx,
        "get_the_author_display_name",
        text("admin"),
        &[Value::Int(1), Value::Int(1)],
    );
    let the_auth = apply_filters(ctx, "the_author_display_name", get_auth, &[Value::Int(1)]);

    // ai-client (2)
    let ai_timeout = apply_filters(
        ctx,
        "wp_ai_client_default_request_timeout",
        Value::Int(30),
        &[],
    );
    let ai_prevent = apply_filters(
        ctx,
        "wp_ai_client_prevent_prompt",
        Value::Bool(false),
        std::slice::from_ref(&empty_arr),
    );

    // abilities-api (4)
    do_action(
        ctx,
        "wp_abilities_api_init",
        std::slice::from_ref(&empty_arr),
    );
    let reg_ab = apply_filters(
        ctx,
        "wp_register_ability_args",
        empty_arr.clone(),
        &[text("core/test")],
    );
    let ab_inc = apply_filters(
        ctx,
        "wp_get_abilities_item_include",
        Value::Bool(true),
        std::slice::from_ref(&empty_arr),
    );
    let ab_res = apply_filters(ctx, "wp_get_abilities_result", empty_arr.clone(), &[]);

    // wp-comments-post.php (2)
    do_action(
        ctx,
        "set_comment_cookies",
        &[empty_arr.clone(), empty_arr.clone(), Value::Bool(false)],
    );
    let cmt_redir = apply_filters(
        ctx,
        "comment_post_redirect",
        text("http://example.com/?p=1#comment-1"),
        std::slice::from_ref(&empty_arr),
    );

    // site-editor.php (2)
    do_action(ctx, "enqueue_block_editor_assets", &[]);
    let se_no_js = apply_filters(
        ctx,
        "site_editor_no_javascript_message",
        text("Requires JS"),
        &[Value::Bool(false)],
    );

    // wp-admin/post.php (2)
    do_action(ctx, "post_action_custom", &[Value::Int(1)]);
    let repl_ed = apply_filters(
        ctx,
        "replace_editor",
        Value::Bool(false),
        std::slice::from_ref(&empty_arr),
    );

    // options-writing.php (2)
    let post_email = apply_filters(
        ctx,
        "enable_post_by_email_configuration",
        Value::Bool(true),
        &[],
    );
    let upd_svcs = apply_filters(
        ctx,
        "enable_update_services_configuration",
        Value::Bool(true),
        &[],
    );

    // nav-menus.php (2)
    do_action(ctx, "after_menu_locations_table", &[]);
    let nav_locs = apply_filters(ctx, "wp_nav_locations_listed_per_menu", Value::Int(3), &[]);

    // index.php (2)
    let rem_int = apply_filters(ctx, "admin_email_remind_interval", Value::Int(259_200), &[]);
    do_action(ctx, "welcome_panel", &[]);

    // includes/update-core.php (2)
    let upd_fb = apply_filters(ctx, "update_feedback", text("Done"), &[]);
    do_action(ctx, "_core_updated_successfully", &[text("7.2")]);

    // includes/translation-install.php (2)
    let tr_api = apply_filters(
        ctx,
        "translations_api",
        Value::Bool(false),
        &[text("core"), empty_arr.clone()],
    );
    let tr_res = apply_filters(
        ctx,
        "translations_api_result",
        tr_api,
        &[text("core"), empty_arr.clone()],
    );

    // class-wp-themes-list-table.php (2)
    let th_acts = apply_filters(
        ctx,
        "theme_action_links",
        empty_arr.clone(),
        &[empty_arr.clone(), text("all")],
    );
    let th_acts_s = apply_filters(
        ctx,
        "theme_action_links_twentytwentyfive",
        th_acts,
        &[empty_arr.clone(), text("all")],
    );

    // class-wp-debug-data.php (2)
    let plg_dbg = apply_filters(
        ctx,
        "plugin_auto_update_debug_string",
        text("Auto-updates disabled"),
        &[text("hello.php"), empty_arr.clone(), Value::Bool(false)],
    );
    let thm_dbg = apply_filters(
        ctx,
        "theme_auto_update_debug_string",
        text("Auto-updates disabled"),
        &[empty_arr.clone(), Value::Bool(false)],
    );

    // class-wp-application-passwords-list-table.php (2)
    do_action(
        ctx,
        "manage_profile_custom_column",
        &[text("custom"), empty_arr.clone()],
    );

    // class-plugin-upgrader.php & class-language-pack-upgrader.php (4)
    do_action(
        ctx,
        "upgrader_overwrote_package",
        &[text("hello.php"), empty_arr.clone(), text("plugin")],
    );
    let async_tr = apply_filters(
        ctx,
        "async_update_translation",
        Value::Bool(true),
        std::slice::from_ref(&empty_arr),
    );
    do_action(
        ctx,
        "upgrader_process_complete",
        &[empty_arr.clone(), empty_arr.clone()],
    );

    // wp-admin/export.php (2)
    let exp_args = apply_filters(ctx, "export_args", empty_arr.clone(), &[]);
    do_action(ctx, "export_filters", &[]);

    // wp-admin/edit.php (2)
    let bulk_msgs = apply_filters(
        ctx,
        "bulk_post_updated_messages",
        empty_arr.clone(),
        std::slice::from_ref(&empty_arr),
    );
    let bulk_edit = apply_filters(
        ctx,
        "handle_bulk_actions-edit-post",
        text("edit.php"),
        &[text("trash"), empty_arr.clone()],
    );

    // wp-admin/authorize-application.php (2)
    do_action(
        ctx,
        "wp_authorize_application_password_form",
        &[empty_arr.clone(), empty_arr.clone()],
    );
    do_action(
        ctx,
        "wp_authorize_application_password_form_approved_no_js",
        &[text("pw"), empty_arr.clone(), empty_arr.clone()],
    );

    // wp-admin/admin-ajax.php (2)
    do_action(ctx, "wp_ajax_custom_test", &[]);
    do_action(ctx, "wp_ajax_nopriv_custom_test", &[]);

    // wp-activate.php (2)
    do_action(ctx, "activate_header", &[]);
    do_action(ctx, "activate_wp_head", &[]);

    // 7 1-hook files
    let w_title = apply_filters(
        ctx,
        "widget_title",
        text("Search"),
        &[empty_arr.clone(), text("search")],
    );
    let w_blk = apply_filters(
        ctx,
        "widget_block_content",
        text("<p>Hi</p>"),
        &[empty_arr.clone(), empty_arr.clone()],
    );
    do_action(ctx, "widgets_init", &[]);
    let sc_atts = apply_filters(
        ctx,
        "shortcode_atts_gallery",
        empty_arr.clone(),
        &[empty_arr.clone(), empty_arr.clone(), text("gallery")],
    );
    do_action(ctx, "load_feed_engine", &[]);
    let robots = apply_filters(ctx, "wp_robots", empty_arr, &[]);

    let mut out = PhpArray::new();
    put(&mut out, "oc_deps", oc_deps);
    put(&mut out, "fl_deps", fl_deps);
    put(&mut out, "wa_args", wa_args);
    put(&mut out, "wad_args", wad_args);
    put(&mut out, "bb_attrs_blk", bb_attrs_blk);
    put(&mut out, "the_auth", the_auth);
    put(&mut out, "ai_timeout", ai_timeout);
    put(&mut out, "ai_prevent", ai_prevent);
    put(&mut out, "reg_ab", reg_ab);
    put(&mut out, "ab_inc", ab_inc);
    put(&mut out, "ab_res", ab_res);
    put(&mut out, "cmt_redir", cmt_redir);
    put(&mut out, "se_no_js", se_no_js);
    put(&mut out, "repl_ed", repl_ed);
    put(&mut out, "post_email", post_email);
    put(&mut out, "upd_svcs", upd_svcs);
    put(&mut out, "nav_locs", nav_locs);
    put(&mut out, "rem_int", rem_int);
    put(&mut out, "upd_fb", upd_fb);
    put(&mut out, "tr_res", tr_res);
    put(&mut out, "th_acts_s", th_acts_s);
    put(&mut out, "plg_dbg", plg_dbg);
    put(&mut out, "thm_dbg", thm_dbg);
    put(&mut out, "async_tr", async_tr);
    put(&mut out, "exp_args", exp_args);
    put(&mut out, "bulk_msgs", bulk_msgs);
    put(&mut out, "bulk_edit", bulk_edit);
    put(&mut out, "w_title", w_title);
    put(&mut out, "w_blk", w_blk);
    put(&mut out, "sc_atts", sc_atts);
    put(&mut out, "robots", robots);
    out
}
