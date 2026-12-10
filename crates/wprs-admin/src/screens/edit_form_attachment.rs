//! post.php?action=edit for attachments: the classic edit screen of
//! wp-admin/edit-form-advanced.php with register_and_do_post_meta_boxes(),
//! edit_form_image_editor() (wp-admin/includes/media.php), the attachment
//! meta boxes (wp-admin/includes/meta-boxes.php) and
//! attachment_submitbox_metadata().
use super::editor::EditorType;
use super::page::{Admin, esc_attr, esc_html, esc_url, lossy, nonce, option, user_option};
use super::{Result, require_unhooked, text};
use crate::{Ctx, login};
use wprs_php::Value;
use wprs_query::{QueryContext as _, Row};
use wprs_rest::RestContext as _;

const COMMENT_REPLY: &str = include_str!("templates/comment_reply_single.html");

fn field(row: &Row, name: &str) -> Vec<u8> {
    wprs_feeds::content::field(row, name)
}
fn int(bytes: &[u8]) -> i64 {
    text(bytes).to_int()
}
/// A scalar's PHP string value.
fn bytes(value: &Value) -> Vec<u8> {
    match value {
        Value::String(s) => s.clone(),
        Value::Int(n) => n.to_string().into_bytes(),
        Value::Bool(true) => b"1".to_vec(),
        Value::Float(f) => f.to_string().into_bytes(),
        _ => Vec::new(),
    }
}
fn can(ctx: &mut Ctx, cap: &str, args: &[Value]) -> Result<bool> {
    wprs_auth::capabilities::current_user_can(ctx, cap.as_bytes(), args).map_err(|e| e.to_string())
}

/// The attachment post type's labels and capabilities.
pub(crate) const ATTACHMENT: EditorType = EditorType {
    name: "attachment",
    singular: "Media File",
    add_new_item: "Add Media File",
    edit_item: "Edit Media",
    edit_posts: "edit_posts",
    create_posts: "upload_files",
};

/// The meta boxes register_and_do_post_meta_boxes() adds for an
/// attachment, in registration order: (id, title, context).
struct MetaBox {
    id: &'static str,
    title: &'static str,
    side: bool,
}

/// get_hidden_meta_boxes() for the attachment screen.
fn hidden_meta_boxes(ctx: &mut Ctx, admin: &Admin) -> Result<Vec<String>> {
    require_unhooked(ctx, "default_hidden_meta_boxes")?;
    require_unhooked(ctx, "hidden_meta_boxes")?;
    Ok(
        match user_option(ctx, admin.user_id, "metaboxhidden_attachment")? {
            Value::Array(hidden) => hidden
                .iter()
                .map(|(_, v)| match v {
                    Value::String(s) => lossy(s),
                    other => other.to_int().to_string(),
                })
                .collect(),
            _ => [
                "slugdiv",
                "trackbacksdiv",
                "postcustom",
                "postexcerpt",
                "commentstatusdiv",
                "commentsdiv",
                "authordiv",
                "revisionsdiv",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        },
    )
}

/// sanitize_post_field( 'edit' ) of post_title and post_excerpt:
/// format_to_edit(), which is esc_textarea().
fn edit_field(ctx: &mut Ctx, post: &Row, name: &str, short: &str) -> Result<Vec<u8>> {
    require_unhooked(ctx, &format!("edit_{name}"))?;
    require_unhooked(ctx, &format!("{short}_edit_pre"))?;
    require_unhooked(ctx, "esc_textarea")?;
    super::edit::esc_textarea(&field(post, name))
}

/// post.php's edit action from the post lock on, then
/// edit-form-advanced.php before admin-header.php; returns the page markup.
pub(crate) fn build(
    ctx: &mut Ctx,
    admin: &mut Admin,
    post: &Row,
    message: Option<&[u8]>,
) -> Result<String> {
    let id = wprs_query::wp_query::post_id(post);
    let uid = admin.user_id;
    for hook in [
        "post_edit_form_tag",
        "edit_form_top",
        "edit_form_before_permalink",
        "edit_form_after_title",
        "edit_form_after_editor",
        "submitpost_box",
        "edit_form_advanced",
        "dbx_post_sidebar",
        "dbx_post_advanced",
        "add_meta_boxes",
        "add_meta_boxes_attachment",
        "do_meta_boxes",
        "post_updated_messages",
        "enter_title_here",
        "wp_editor_expand",
        "the_editor",
        "the_editor_content",
        "wp_editor_settings",
        "quicktags_settings",
        "activate_tinymce_for_media_description",
        "attachment_fields_to_edit",
        "attachment_submitbox_misc_actions",
        "media_meta",
        "editable_slug",
        "get_sample_permalink_html",
        "get_sample_permalink",
        "pre_get_shortlink",
        "get_shortlink",
        "get_delete_post_link",
        "wp_comment_reply",
        "wp_dropdown_users_args",
        "wp_dropdown_users",
        "get_edit_post_link",
        "wp_is_mobile",
        "show_post_locked_dialog",
        "admin_post_thumbnail_html",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let mime = field(post, "post_mime_type");
    // post.php: wp_check_post_lock(), then wp_set_post_lock() (no autosave
    // script for attachments).
    let locked_by_other = super::edit::check_post_lock(ctx, id, uid)?.is_some();
    let lock = if locked_by_other {
        String::new()
    } else {
        super::edit_form_blocks::set_post_lock(ctx, id, uid)?
    };
    // post_type_supports( 'attachment', 'comments' ).
    admin.enqueue_script("admin-comments")?;
    // enqueue_comment_hotkeys_js().
    if matches!(user_option(ctx, uid, "comment_shortcuts")?, Value::String(s) if s == b"true") {
        admin.enqueue_script("jquery-table-hotkeys")?;
    }
    // edit-form-advanced.php: _admin_notice_post_locked() when
    // get_user_count() > 1.
    let user_count = option(ctx, "user_count")?;
    let lock_notice = locked_by_other
        || match user_count {
            Value::Bool(false) => false,
            other => other.to_int() > 1,
        };
    admin.enqueue_script("post")?;
    let mobile = wprs_theme::ThemeContext::theme_state(ctx).mobile;
    if mobile {
        admin.enqueue_script("jquery-touch-punch")?;
    }
    // post_type_supports( 'attachment:audio', 'thumbnail' ) (core adds it).
    let attached = wprs_theme::attachment::attached_file(ctx, id)
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    // ... and 'attachment:video' (or theme-supported attachment thumbnails).
    let thumbnail_support = current_theme_supports_attachment_thumbnails(ctx)?
        || is_audio(&mime, &attached)
        || is_video(&mime, &attached);
    if thumbnail_support {
        // add_thickbox().
        admin.enqueue_script("thickbox")?;
        admin.enqueue_style("thickbox")?;
        super::media_enqueue::wp_enqueue_media(ctx, admin, Some(id))?;
    }

    // register_and_do_post_meta_boxes().
    admin.enqueue_script("image-edit")?;
    admin.enqueue_style("imgareaselect")?;
    page_templates_absent(ctx)?;
    let mut boxes = vec![MetaBox {
        id: "submitdiv",
        title: "Save",
        side: true,
    }];
    if thumbnail_support && admin.can(ctx, "upload_files")? {
        boxes.push(MetaBox {
            id: "postimagediv",
            title: "Featured image",
            side: true,
        });
    }
    if is_audio(&mime, &attached) {
        // wp_attachment_is( 'audio' ): attachment_id3_data_meta_box.
        boxes.push(MetaBox {
            id: "attachment-id3",
            title: "Metadata",
            side: false,
        });
    }
    boxes.push(MetaBox {
        id: "commentstatusdiv",
        title: "Discussion",
        side: false,
    });
    let status =
        lossy(&wprs_feeds::permalinks::get_post_status(ctx, post).map_err(|e| e.to_string())?);
    let has_comments_box = matches!(status.as_str(), "publish" | "private");
    if has_comments_box {
        boxes.push(MetaBox {
            id: "commentsdiv",
            title: "Comments",
            side: false,
        });
    }
    if !(status == "pending" && !admin.can(ctx, "publish_posts")?) {
        boxes.push(MetaBox {
            id: "slugdiv",
            title: "Slug",
            side: false,
        });
    }
    if admin.can(ctx, "edit_others_posts")? {
        boxes.push(MetaBox {
            id: "authordiv",
            title: "Author",
            side: false,
        });
    }
    // add_screen_option( 'layout_columns' ).
    let columns = match user_option(ctx, uid, "screen_layout_attachment")? {
        Value::Bool(false) | Value::Null => 2,
        other => match other.to_int() {
            1 => 1,
            _ => 2,
        },
    };
    let hidden = hidden_meta_boxes(ctx, admin)?;
    let closed: Vec<String> = match user_option(ctx, uid, "closedpostboxes_attachment")? {
        Value::Array(a) => a
            .iter()
            .map(|(_, v)| match v {
                Value::String(s) => lossy(s),
                _ => String::new(),
            })
            .collect(),
        _ => Vec::new(),
    };
    admin.screen.add_help((
        "overview".into(),
        "Overview".into(),
        "<p>This screen allows you to edit fields for metadata in a file within the media library.</p><p>For images only, you can click on Edit Image under the thumbnail to expand out an inline image editor with icons for cropping, rotating, or flipping the image as well as for undoing and redoing. The boxes on the right give you more options for scaling the image, for cropping it, and for cropping the thumbnail in a different way than you crop the original image. You can click on Help in those boxes to get more information.</p><p>Note that you crop the image by clicking on it (the Crop icon is already selected) and dragging the cropping frame to select the desired part. Then click Save to retain the cropping.</p><p>Remember to click Update to save metadata entered or changed.</p>".into(),
    ));
    admin.screen.set_help_sidebar("<p><strong>For more information:</strong></p><p><a href=\"https://wordpress.org/documentation/article/edit-media/\">Documentation on Edit Media</a></p><p><a href=\"https://wordpress.org/support/forums/\">Support forums</a></p>".into());
    admin.screen.options = Some(screen_options(admin, &boxes, &hidden, columns));

    // The page markup.
    let mut out =
        String::from("<div class=\"wrap\">\n<h1 class=\"wp-heading-inline\">\nEdit Media</h1>\n\n");
    if admin.can(ctx, ATTACHMENT.create_posts)? {
        let new = login::admin_url(ctx, "media-new.php", "admin")?;
        let new = esc_url(ctx, &new)?;
        out.push_str(&format!(
            " <a href=\"{new}\" class=\"page-title-action\">Add Media File</a>"
        ));
    }
    out.push_str("\n<hr class=\"wp-header-end\">\n\n");
    // $messages['attachment'] = array_fill( 1, 10, 'Media file updated.' ),
    // keyed by absint( $_GET['message'] ).
    if let Some(message) = message {
        let n = Value::String(message.to_vec()).to_int().abs();
        if (1..=10).contains(&n) {
            out.push_str("<div id=\"message\" class=\"notice notice-success is-dismissible updated\"><p>Media file updated.</p></div>");
        }
    }
    out.push_str("<div id=\"lost-connection-notice\" class=\"notice error hidden\"><p><span class=\"spinner\"></span> <strong>Connection lost.</strong> Saving has been disabled until you are reconnected. <span class=\"hide-if-no-sessionstorage\">This post is being backed up in your browser, just in case.</span></p></div><form name=\"post\" action=\"post.php\" method=\"post\" id=\"post\"\n>\n");
    out.push_str(&super::profile::nonce_field(
        ctx,
        &format!("update-post_{id}"),
        "_wpnonce",
    )?);
    let referer = super::edit_form_blocks::wp_get_referer(ctx)?;
    let referer_url = match &referer {
        Some(r) => esc_url(ctx, r.as_bytes())?,
        None => String::new(),
    };
    let referer_attr = match &referer {
        Some(r) => esc_attr(ctx, r.as_bytes())?,
        None => String::new(),
    };
    let author = esc_attr(ctx, &field(post, "post_author"))?;
    let raw_status = esc_attr(ctx, &field(post, "post_status"))?;
    let lock = esc_attr(ctx, lock.as_bytes())?;
    out.push_str(&format!("<input type=\"hidden\" id=\"user-id\" name=\"user_ID\" value=\"{uid}\" />\n<input type=\"hidden\" id=\"hiddenaction\" name=\"action\" value=\"editpost\" />\n<input type=\"hidden\" id=\"originalaction\" name=\"originalaction\" value=\"editpost\" />\n<input type=\"hidden\" id=\"post_author\" name=\"post_author\" value=\"{author}\" />\n<input type=\"hidden\" id=\"post_type\" name=\"post_type\" value=\"attachment\" />\n<input type=\"hidden\" id=\"original_post_status\" name=\"original_post_status\" value=\"{raw_status}\" />\n<input type=\"hidden\" id=\"referredby\" name=\"referredby\" value=\"{referer_url}\" />\n<input type=\"hidden\" id=\"active_post_lock\" value=\"{lock}\" />\n\t"));
    // 'draft' !== get_post_status( $post ): wp_original_referer_field().
    if status != "draft" {
        out.push_str(&format!(
            "<input type=\"hidden\" name=\"_wp_original_http_referer\" value=\"{referer_attr}\" />"
        ));
    }
    out.push_str(&format!(
        "<input type='hidden' id='post_ID' name='post_ID' value='{id}' />"
    ));
    for (action, name) in [
        ("meta-box-order", "meta-box-order-nonce"),
        ("closedpostboxes", "closedpostboxesnonce"),
    ] {
        let value = nonce(ctx, action)?;
        out.push_str(&format!(
            "<input type=\"hidden\" id=\"{name}\" name=\"{name}\" value=\"{value}\" />"
        ));
    }
    out.push_str(&format!(
        "\n\n<div id=\"poststuff\">\n<div id=\"post-body\" class=\"metabox-holder columns-{columns}\">\n<div id=\"post-body-content\">\n\n"
    ));
    // The title box.
    let title = edit_field(ctx, post, "post_title", "title")?;
    let title_attr = esc_attr(ctx, &title)?;
    out.push_str(&format!("<div id=\"titlediv\">\n<div id=\"titlewrap\">\n\t\t<label class=\"screen-reader-text\" id=\"title-prompt-text\" for=\"title\">Add title</label>\n\t<input type=\"text\" name=\"post_title\" size=\"30\" value=\"{title_attr}\" id=\"title\" spellcheck=\"true\" autocomplete=\"off\" />\n\t</div>\n\t<div class=\"inside\">\n\t"));
    // is_post_type_viewable( attachment ) and its public flag.
    if !(status == "pending" && !admin.can(ctx, "publish_posts")?) {
        let sample = sample_permalink_html(ctx, admin, post)?;
        out.push_str(&format!(
            "\t<div id=\"edit-slug-box\" class=\"hide-if-no-js\">\n\t\t\t{sample}\t</div>\n\t\t\t"
        ));
    }
    let sample_nonce = nonce(ctx, "samplepermalink")?;
    out.push_str(&format!("</div>\n\t<input type=\"hidden\" id=\"samplepermalinknonce\" name=\"samplepermalinknonce\" value=\"{sample_nonce}\" /></div><!-- /titlediv -->\n\t"));
    out.push_str(&image_editor(ctx, admin, post)?);
    out.push_str("</div><!-- /post-body-content -->\n\n<div id=\"postbox-container-1\" class=\"postbox-container\">\n");
    // do_meta_boxes() for the side, normal and advanced contexts.
    out.push_str("<div id=\"side-sortables\" class=\"meta-box-sortables\">");
    for meta_box in boxes.iter().filter(|b| b.side) {
        let content = match meta_box.id {
            "postimagediv" => post_thumbnail_box(ctx, id)?,
            _ => submit_box(ctx, admin, post)?,
        };
        out.push_str(&postbox(meta_box, &hidden, &closed, &content));
    }
    out.push_str("</div></div>\n<div id=\"postbox-container-2\" class=\"postbox-container\">\n<div id=\"normal-sortables\" class=\"meta-box-sortables\">");
    for meta_box in boxes.iter().filter(|b| !b.side) {
        let content = match meta_box.id {
            "commentstatusdiv" => comment_status_box(post),
            "commentsdiv" => comments_box(ctx, admin, id)?,
            "slugdiv" => {
                let slug = esc_attr(ctx, &field(post, "post_name"))?;
                let slug = esc_attr(ctx, slug.as_bytes())?;
                format!(
                    "\n<label class=\"screen-reader-text\" for=\"post_name\">\n\tSlug</label><input name=\"post_name\" type=\"text\" class=\"large-text\" id=\"post_name\" value=\"{slug}\" />\n\t"
                )
            }
            "authordiv" => author_box(ctx, post)?,
            "attachment-id3" => id3_box(ctx, id)?,
            _ => return Err("unknown meta box".into()),
        };
        out.push_str(&postbox(meta_box, &hidden, &closed, &content));
    }
    out.push_str("</div>");
    // edit_form_advanced: WP_Embed::maybe_run_ajax_cache() when
    // $_GET['message'] is not empty().
    if message.is_some_and(|m| !m.is_empty() && m != b"0") {
        let ajax = login::admin_url(ctx, "admin-ajax.php", "relative")?;
        let ajax = esc_url(ctx, &ajax)?;
        let oembed_nonce = nonce(ctx, &format!("oembed-cache_{id}"))?;
        out.push_str(&format!("<script>\n\tjQuery( function($) {{\n\t\t$.get(\"{ajax}?action=oembed-cache&post={id}&_wpnonce={oembed_nonce}\");\n\t}} );\n</script>\n\t\t"));
    }
    out.push_str("<div id=\"advanced-sortables\" class=\"meta-box-sortables\"></div></div>\n</div><!-- /post-body -->\n<br class=\"clear\" />\n</div><!-- /poststuff -->\n</form>\n</div>\n\n");
    // wp_comment_reply(): _WP_Editors' quicktags editor for replycontent;
    // its scripts are enqueued in the footer.
    admin.quicktags_editors.push("replycontent");
    let mut reply = super::dashboard::fill(ctx, COMMENT_REPLY)?;
    let unfiltered = if admin.can(ctx, "unfiltered_html")? {
        let value = nonce(ctx, "unfiltered-html-comment")?;
        format!(
            "<input type=\"hidden\" id=\"_wp_unfiltered_html_comment\" name=\"_wp_unfiltered_html_comment\" value=\"{value}\" />"
        )
    } else {
        String::new()
    };
    reply = reply.replace("{unfiltered}", &unfiltered);
    out.push_str(&reply);
    out.push('\n');
    if !mobile && title.is_empty() {
        out.push_str("<script>\ntry{document.post.title.focus();}catch(e){}\n</script>\n");
    }

    // admin_footer: _admin_notice_post_locked(), wp_print_media_templates()
    // for audio, _local_storage_notice(),
    // then the two WP_Post_Comments_List_Table instances' _js_vars().
    let mut footer = String::new();
    if lock_notice {
        let sendback = login::admin_url(ctx, "edit.php", "admin")?;
        let sendback = login::add_query_arg(ctx, &[("post_type", text(b"attachment"))], &sendback)?;
        let sendback = esc_url(ctx, &sendback)?;
        let spinner = login::admin_url(ctx, "images/spinner-2x.gif", "admin")?;
        let spinner = esc_url(ctx, &spinner)?;
        require_unhooked(ctx, "post_lock_lost_dialog")?;
        footer.push_str(&format!("\t<div id=\"post-lock-dialog\" class=\"notification-dialog-wrap hidden\">\n\t<div class=\"notification-dialog-background\"></div>\n\t<div class=\"notification-dialog\">\n\t\t\t<div class=\"post-taken-over\">\n\t\t\t<div class=\"post-locked-avatar\"></div>\n\t\t\t<p class=\"wp-tab-first\" tabindex=\"0\">\n\t\t\t<span class=\"currently-editing\"></span><br />\n\t\t\t<span class=\"locked-saving hidden\"><img src=\"{spinner}\" width=\"16\" height=\"16\" alt=\"\" /> Saving revision&hellip;</span>\n\t\t\t<span class=\"locked-saved hidden\">Your latest changes were saved as a revision.</span>\n\t\t\t</p>\n\t\t\t\t\t\t<p><a class=\"button button-primary wp-tab-last\" href=\"{sendback}\">Media</a></p>\n\t\t</div>\n\t\t\t</div>\n\t</div>\n\t"));
    }
    // wp_enqueue_media() hooked wp_print_media_templates before
    // _local_storage_notice.
    if admin.media_templates {
        admin.media_templates = false;
        let deprecated = admin.media_deprecated;
        footer.push_str(&super::media_enqueue::print_media_templates(
            ctx, deprecated,
        )?);
    }
    footer.push_str("<div id=\"local-storage-notice\" class=\"notice is-dismissible hidden\"><p class=\"local-restore\">The backup of this post in your browser is different from the version below.<button type=\"button\" class=\"button restore-backup\">Restore the backup</button></p><p class=\"help\">This will replace the current editor content with the last backup version. You can use undo and redo in the editor to get the old content back or to return to the restored version.</p></div>");
    let tables = if has_comments_box { 2 } else { 1 };
    for _ in 0..tables {
        footer.push_str("<script>list_args = {\"class\":\"WP_Post_Comments_List_Table\",\"screen\":{\"id\":\"attachment\",\"base\":\"post\"}};</script>\n");
    }
    admin.admin_footer.push_str(&footer);
    Ok(out)
}

/// current_theme_supports( 'post-thumbnails', 'attachment' ) &&
/// post_type_supports( 'attachment', 'thumbnail' ): attachments never
/// support thumbnails by default.
fn current_theme_supports_attachment_thumbnails(ctx: &mut Ctx) -> Result<bool> {
    require_unhooked(ctx, "current_theme_supports-post-thumbnails")?;
    Ok(false)
}

/// Hook checks for attachment page template filters.
fn page_templates_absent(ctx: &mut Ctx) -> Result<()> {
    require_unhooked(ctx, "theme_templates")?;
    require_unhooked(ctx, "theme_attachment_templates")?;
    Ok(())
}

fn postbox(meta_box: &MetaBox, hidden: &[String], closed: &[String], content: &str) -> String {
    let id = meta_box.id;
    super::dashboard::postbox_markup(
        id,
        meta_box.title,
        hidden.iter().any(|h| h == id),
        closed.iter().any(|c| c == id),
        content,
    )
}

/// WP_Screen::render_screen_options(): meta_box_prefs(), the layout
/// columns and the editor-expand setting.
fn screen_options(admin: &Admin, boxes: &[MetaBox], hidden: &[String], columns: i64) -> String {
    let mut out = String::from(
        "\t\t<fieldset class=\"metabox-prefs\">\n\t\t<legend>Screen elements</legend>\n\t\t<p>\n\t\t\tSome screen elements can be shown or hidden by using the checkboxes.\t\t\tExpand or collapse the elements by clicking on their headings, and arrange them by dragging their headings or by clicking on the up and down arrows.\t\t</p>\n\t\t<div class=\"metabox-prefs-container\">\n\t\t",
    );
    // meta_box_prefs(): every context in registration order (side first),
    // without the submit box.
    for meta_box in boxes.iter().filter(|b| b.id != "submitdiv") {
        let id = meta_box.id;
        let checked = if hidden.iter().any(|h| h == id) {
            ""
        } else {
            " checked='checked'"
        };
        out.push_str(&format!("<label for=\"{id}-hide\"><input class=\"hide-postbox-tog\" name=\"{id}-hide\" type=\"checkbox\" id=\"{id}-hide\" value=\"{id}\" {checked} />{}</label>", meta_box.title));
    }
    let (one, two) = if columns == 1 {
        (" checked='checked'", "")
    } else {
        ("", " checked='checked'")
    };
    // get_user_setting( 'editor_expand', 'on' ).
    let settings = super::page::parse_user_settings(&admin.user_settings);
    let expand = match settings.get("editor_expand") {
        Some(v) if v != "on" => "",
        _ => " checked='checked'",
    };
    out.push_str(&format!("\t\t</div>\n\t\t</fieldset>\n\t\t\t\t<fieldset class='columns-prefs'>\n\t\t<legend class=\"screen-layout\">Layout</legend>\n\t\t\t\t\t<label class=\"columns-prefs-1\">\n\t\t\t<input type='radio' name='screen_columns' value='1' {one} />\n\t\t\t1 column\t\t\t</label>\n\t\t\t\t\t<label class=\"columns-prefs-2\">\n\t\t\t<input type='radio' name='screen_columns' value='2' {two} />\n\t\t\t2 columns\t\t\t</label>\n\t\t\t\t</fieldset>\n\t\t<fieldset class=\"editor-expand hidden\"><legend>Additional settings</legend><label for=\"editor-expand-toggle\"><input type=\"checkbox\" id=\"editor-expand-toggle\"{expand} />Enable full-height editor and distraction-free functionality.</label></fieldset>\n"));
    out
}

/// get_sample_permalink_html() for an attachment (plain and pretty permalinks).
fn sample_permalink_html(ctx: &mut Ctx, admin: &mut Admin, post: &Row) -> Result<String> {
    let _ = admin;
    super::post_ajax::get_sample_permalink_html(ctx, post, None, None)
}

/// edit_form_image_editor() without the open image editor.
fn image_editor(ctx: &mut Ctx, admin: &mut Admin, post: &Row) -> Result<String> {
    let id = wprs_query::wp_query::post_id(post);
    let mime = field(post, "post_mime_type");
    let file = wprs_theme::attachment::attached_file(ctx, id)
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let icon = super::media_ajax::mime_type_icon(ctx, &file, &mime)?;
    let thumb = wprs_theme::attachment::wp_get_attachment_image_src_dims(
        ctx,
        id,
        (900, 450),
        Some(icon.into_bytes()),
    )
    .map_err(|e| e.to_string())?;
    let alt = attachment_alt(ctx, id)?;
    let is_image =
        wprs_theme::attachment::wp_attachment_is_image(ctx, id).map_err(|e| e.to_string())?;
    let mut out = String::from("\t<div class=\"wp_attachment_holder wp-clearfix\">\n\t");
    let media_url =
        wprs_theme::attachment::wp_get_attachment_url(ctx, id).map_err(|e| e.to_string())?;
    if is_image {
        // wp_image_editor_supports( array( 'mime_type' => ... ) ).
        require_unhooked(ctx, "wp_image_editors")?;
        let supported = matches!(
            mime.as_slice(),
            b"image/jpeg" | b"image/png" | b"image/gif" | b"image/webp"
        );
        let button = if supported {
            let n = nonce(ctx, &format!("image_editor-{id}"))?;
            format!(
                "<input type='button' id='imgedit-open-btn-{id}' onclick='imageEdit.open( {id}, \"{n}\" )' class='button' value='Edit Image' /> <span class='spinner'></span>"
            )
        } else {
            String::new()
        };
        let src = thumb
            .as_ref()
            .map(|(s, _, _)| lossy(s))
            .or_else(|| media_url.as_ref().map(|u| lossy(u)));
        if let Some(src) = src {
            let src = esc_url(ctx, src.as_bytes())?;
            out.push_str(&format!("\t\t<div class=\"imgedit-response\" id=\"imgedit-response-{id}\"></div>\n\n\t\t<div class=\"wp_attachment_image wp-clearfix\" id=\"media-head-{id}\">\n\t\t\t<p id=\"thumbnail-head-{id}\"><img class=\"thumbnail\" src=\"{src}\" style=\"max-width:100%\" alt=\"\" /></p>\n\t\t\t<p>{button}</p>\n\t\t</div>\n\t\t<div style=\"display:none\" class=\"image-editor\" id=\"image-editor-{id}\">\n\t\t\t\t</div>\n\t\t"));
        } else {
            out.push_str(&format!("\t\t<div class=\"imgedit-response\" id=\"imgedit-response-{id}\"></div>\n\n\t\t<div class=\"wp_attachment_image wp-clearfix\" id=\"media-head-{id}\">\n\t\t\t<p>{button}</p>\n\t\t</div>\n\t\t<div style=\"display:none\" class=\"image-editor\" id=\"image-editor-{id}\">\n\t\t\t\t</div>\n\t\t"));
        }
    } else if is_audio(&mime, &file)
        && let Some(url) = media_url.clone()
    {
        let mut attr = wprs_php::PhpArray::new();
        attr.insert(
            wprs_php::Key::from_bytes(b"src".to_vec()),
            Value::String(url),
        );
        // get_post() in wp_audio_shortcode() is the attachment.
        let saved = wprs_feeds::FeedContext::feed_state(ctx)
            .post
            .replace(post.clone());
        let audio = wprs_feeds::content::shortcodes::wp_audio_shortcode(ctx, &attr);
        wprs_feeds::FeedContext::feed_state(ctx).post = saved;
        out.push_str(&lossy(
            &audio.map_err(|e| e.to_string())?.unwrap_or_default(),
        ));
    } else if is_video(&mime, &file)
        && let Some(url) = media_url
    {
        let meta = wprs_theme::attachment::wp_get_attachment_metadata(ctx, id)
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        let dim = |k: &str| {
            meta.get(&wprs_php::Key::from_bytes(k.as_bytes().to_vec()))
                .map_or(0, Value::to_int)
        };
        let (meta_w, meta_h) = (dim("width"), dim("height"));
        let w = if meta_w != 0 { meta_w.min(640) } else { 0 };
        let mut h = meta_h;
        if h != 0 && w < meta_w {
            h = ((meta_h * w) as f64 / meta_w as f64).round() as i64;
        }
        let mut attr = wprs_php::PhpArray::new();
        attr.insert(
            wprs_php::Key::from_bytes(b"src".to_vec()),
            Value::String(url),
        );
        if w != 0 && h != 0 {
            attr.insert(wprs_php::Key::from_bytes(b"width".to_vec()), Value::Int(w));
            attr.insert(wprs_php::Key::from_bytes(b"height".to_vec()), Value::Int(h));
        }
        let p = ctx.table_prefix();
        if let Some(poster_id) = ctx
            .query_column(&format!(
                "SELECT meta_value FROM {p}postmeta WHERE post_id = {id} AND meta_key = '_thumbnail_id' ORDER BY meta_id LIMIT 1"
            ))
            .map_err(|e| e.to_string())?
            .into_iter()
            .next()
            .map(|v| int(&v))
            .filter(|&n| n > 0)
            && let Some(poster_url) = wprs_theme::attachment::wp_get_attachment_url(ctx, poster_id)
                .map_err(|e| e.to_string())?
        {
            attr.insert(
                wprs_php::Key::from_bytes(b"poster".to_vec()),
                Value::String(poster_url),
            );
        }
        let saved = wprs_feeds::FeedContext::feed_state(ctx)
            .post
            .replace(post.clone());
        let video = wprs_feeds::content::shortcodes::wp_video_shortcode(ctx, &attr);
        wprs_feeds::FeedContext::feed_state(ctx).post = saved;
        out.push_str(&lossy(
            &video.map_err(|e| e.to_string())?.unwrap_or_default(),
        ));
        // The shortcode's wp_enqueue_style/script calls, on this screen's
        // queues in body order (wp-mediaelement is already a media-views
        // dependency).
        admin.enqueue_style("wp-mediaelement")?;
        admin
            .body_scripts
            .extend(["wp-mediaelement", "mediaelement-vimeo"]);
    } else if let Some((src, _, _)) = thumb {
        let src = lossy(&src);
        out.push_str(&format!("\t\t<div class=\"wp_attachment_image wp-clearfix\" id=\"media-head-{id}\">\n\t\t\t<p id=\"thumbnail-head-{id}\">\n\t\t\t\t<img class=\"thumbnail\" src=\"{src}\" style=\"max-width:100%\" alt=\"\" />\n\t\t\t</p>\n\t\t</div>\n\t\t"));
    } else {
        require_unhooked(ctx, "wp_edit_form_attachment_display")?;
        out.push_str("\n\t");
    }
    out.push_str("\t</div>\n\t<div class=\"wp_attachment_details edit-form-section\">\n\t");
    if mime.starts_with(b"image") {
        let alt = esc_attr(ctx, &alt)?;
        out.push_str(&format!("\t\t<p class=\"attachment-alt-text\">\n\t\t\t<label for=\"attachment_alt\"><strong>Alternative Text</strong></label><br />\n\t\t\t<textarea class=\"widefat\" name=\"_wp_attachment_image_alt\" id=\"attachment_alt\" aria-describedby=\"alt-text-description\">{alt}</textarea>\n\t\t</p>\n\t\t<p class=\"attachment-alt-text-description\" id=\"alt-text-description\">\n\t\t<a href=\"https://www.w3.org/WAI/tutorials/images/decision-tree/\" target=\"_blank\">Learn how to describe the purpose of the image<span class=\"screen-reader-text\"> (opens in a new tab)</span><span aria-hidden=\"true\" class=\"dashicons dashicons-external\"></span></a>. Leave empty if the image is purely decorative.\t\t</p>\n\t"));
    }
    let caption_label = if is_image {
        "Image Caption"
    } else {
        "Short Description"
    };
    let excerpt = lossy(&edit_field(ctx, post, "post_excerpt", "excerpt")?);
    out.push_str(&format!("\n\t\t<p>\n\t\t\t<label for=\"attachment_caption\"><strong>\n\t\t\t\t{caption_label}\t\t\t</strong></label><br />\n\t\t\t<textarea class=\"widefat\" name=\"excerpt\" id=\"attachment_caption\">{excerpt}</textarea>\n\t\t</p>\n\n\t\n\t<label for=\"attachment_content\" class=\"attachment-content-description\"><strong>Description</strong>\n\t{}\t</label>\n\t", if mime.starts_with(b"audio/") || mime.starts_with(b"video/") { ": Displayed on attachment pages." } else { "" }));
    // wp_editor( format_to_edit( $post->post_content ), 'attachment_content',
    // quicktags only ).
    for hook in [
        "edit_post_content",
        "content_edit_pre",
        "format_for_editor",
        "format_to_edit",
        "esc_textarea",
        "the_editor_content",
    ] {
        require_unhooked(ctx, hook)?;
    }
    // get_post( $post_id, OBJECT, 'edit' ): sanitize_post_field() runs
    // format_to_edit( $content, user_can_richedit() ), which escapes only
    // without rich editing; edit_form_image_editor()'s format_to_edit()
    // then escapes again.
    let mut content = field(post, "post_content");
    if !super::edit_form_blocks::user_can_richedit(ctx, admin)? {
        content = super::edit::esc_textarea(&content)?;
    }
    let content = super::edit::esc_textarea(&content)?;
    admin.editor_used = true;
    admin.quicktags_editors.push("attachment_content");
    let site = lossy(&super::page::option_bytes(ctx, "siteurl")?);
    out.push_str(&format!("<div id=\"wp-attachment_content-wrap\" class=\"wp-core-ui wp-editor-wrap html-active\"><link rel='stylesheet' id='editor-buttons-css' href='{site}/wp-includes/css/editor.min.css?ver=7.2' media='all' />\n<div id=\"wp-attachment_content-editor-container\" class=\"wp-editor-container\"><div id=\"qt_attachment_content_toolbar\" class=\"quicktags-toolbar hide-if-no-js\"></div><textarea class=\"wp-editor-area\" rows=\"5\" cols=\"40\" name=\"content\" id=\"attachment_content\">{}</textarea></div>\n</div>\n\n\n\t</div>\n\t", lossy(&content)));
    // get_compat_media_markup(): no extra fields.
    out.push_str("<input type=\"hidden\" id=\"image-edit-context\" value=\"edit-attachment\" />\n");
    Ok(out)
}

/// get_post_meta( $id, '_wp_attachment_image_alt', true ).
pub(super) fn attachment_alt(ctx: &mut Ctx, id: i64) -> Result<Vec<u8>> {
    let p = ctx.table_prefix();
    Ok(ctx
        .query_column(&format!(
            "SELECT meta_value FROM {p}postmeta WHERE post_id = {id} AND meta_key = '_wp_attachment_image_alt' ORDER BY meta_id LIMIT 1"
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
        .unwrap_or_default())
}

/// attachment_submit_meta_box() with attachment_submitbox_metadata().
fn submit_box(ctx: &mut Ctx, admin: &mut Admin, post: &Row) -> Result<String> {
    let id = wprs_query::wp_query::post_id(post);
    let date = field(post, "post_date");
    let local = wprs_theme::date::post_datetime(ctx, &date).map_err(|e| e.to_string())?;
    let uploaded_on = format!(
        "{} at {}",
        local.format("%b %-d, %Y"),
        local.format("%H:%M")
    );
    let mut out = format!(
        "\n<div class=\"submitbox\" id=\"submitpost\">\n\n<div id=\"minor-publishing\">\n\n\t<div style=\"display:none;\">\n\t<p class=\"submit\"><input type=\"submit\" name=\"save\" id=\"save\" class=\"button\" value=\"Save\"  /></p></div>\n\n\n<div id=\"misc-publishing-actions\">\n\t<div class=\"misc-pub-section curtime misc-pub-curtime\">\n\t\t<span id=\"timestamp\">\n\t\t\tUploaded on: <b>{uploaded_on}</b>\t\t</span>\n\t</div><!-- .misc-pub-section -->\n\n\t"
    );
    out.push_str(&submitbox_metadata(ctx, admin, post)?);
    out.push_str("</div><!-- #misc-publishing-actions -->\n<div class=\"clear\"></div>\n</div><!-- #minor-publishing -->\n\n<div id=\"major-publishing-actions\">\n\t<div id=\"delete-action\">\n\t");
    if can(ctx, "delete_post", &[Value::Int(id)])? {
        // get_delete_post_link( $id, '', true ) behind the MEDIA_TRASH
        // (false) confirmation.
        let url = login::admin_url(ctx, &format!("post.php?post={id}&action=delete"), "admin")?;
        let n = nonce(ctx, &format!("delete-post_{id}"))?;
        let url = login::add_query_arg(ctx, &[("_wpnonce", text(n.as_bytes()))], &url)?;
        let url = esc_html(ctx, &url)?;
        out.push_str(&format!("<a class=\"submitdelete deletion\" onclick='return showNotice.warn();' href=\"{url}\">Delete permanently</a>"));
    }
    out.push_str("\t</div>\n\n\t<div id=\"publishing-action\">\n\t\t<span class=\"spinner\"></span>\n\t\t<input name=\"original_publish\" type=\"hidden\" id=\"original_publish\" value=\"Update\" />\n\t\t<input name=\"save\" type=\"submit\" class=\"button button-primary button-large\" id=\"publish\" value=\"Update\" />\n\t</div>\n\t<div class=\"clear\"></div>\n</div><!-- #major-publishing-actions -->\n\n</div>\n\n\t");
    Ok(out)
}

/// attachment_submitbox_metadata().
fn submitbox_metadata(ctx: &mut Ctx, _admin: &mut Admin, post: &Row) -> Result<String> {
    let id = wprs_query::wp_query::post_id(post);
    let file = wprs_theme::attachment::attached_file(ctx, id)
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let basename = file
        .rsplit(|b| *b == b'/')
        .next()
        .unwrap_or_default()
        .to_vec();
    let filename = esc_html(ctx, &basename)?;
    let meta = wprs_theme::attachment::wp_get_attachment_metadata(ctx, id)
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let get = |name: &str| meta.get(&wprs_php::Key::from_bytes(name.as_bytes().to_vec()));
    let dims = match (get("width"), get("height")) {
        (Some(w), Some(h)) => format!(
            "<span id='media-dims-{id}'>{} by {} pixels</span>",
            lossy(&bytes(w)),
            lossy(&bytes(h))
        ),
        _ => String::new(),
    };
    let url = wprs_theme::attachment::wp_get_attachment_url(ctx, id)
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let author_id = int(&field(post, "post_author"));
    let p = ctx.table_prefix();
    let author = ctx
        .query_rows(&format!(
            "SELECT ID, user_login, display_name FROM {p}users WHERE ID = {author_id} LIMIT 1"
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next();
    let mut out = String::from(
        "\t<div class=\"misc-pub-section misc-pub-uploadedby word-wrap-break-word\">\n\t\t",
    );
    match author {
        Some(user) => {
            let mut name = field(&user, "display_name");
            if name.is_empty() {
                name = field(&user, "user_login");
            }
            if name.is_empty() {
                out.push_str("\t\t\tUploaded by: <strong>(no author)</strong>\n\t\t");
            } else {
                let shown = esc_html(ctx, &name)?;
                let link = super::media_ajax::edit_user_link(ctx, author_id)?;
                if link.is_empty() {
                    out.push_str(&format!(
                        "\t\t\tUploaded by: <strong>{shown}</strong>\n\t\t"
                    ));
                } else {
                    out.push_str(&format!(
                        "\t\t\tUploaded by: <a href=\"{link}\"><strong>{shown}</strong></a>\n\t\t"
                    ));
                }
            }
        }
        None => out.push_str("\t\t\tUploaded by: <strong>(no author)</strong>\n\t\t"),
    }
    out.push_str("\t</div>\n\n\t");
    let parent_id = int(&field(post, "post_parent"));
    if parent_id != 0 {
        let parent = wprs_theme::comments::get_post(ctx, parent_id).map_err(|e| e.to_string())?;
        if let Some(parent) = parent
            && can(ctx, "read_post", &[Value::Int(parent_id)])?
        {
            let title = field(&parent, "post_title");
            let title = if title.is_empty() {
                "(no title)".to_string()
            } else {
                lossy(&title)
            };
            // get_edit_post_link( $parent, 'raw' ).
            let link = edit_post_link(ctx, &parent)?;
            out.push_str("\t\t\t<div class=\"misc-pub-section misc-pub-uploadedto\">\n\t\t\t\t");
            match link {
                Some(link) => out.push_str(&format!(
                    "\t\t\t\t\tUploaded to: <a href=\"{link}\"><strong>{title}</strong></a>\n\t\t\t\t"
                )),
                None => out.push_str(&format!(
                    "\t\t\t\t\tUploaded to: <strong>{title}</strong>\n\t\t\t\t"
                )),
            }
            out.push_str("\t\t\t</div>\n\t\t\t");
        }
    }
    let url_attr = esc_attr(ctx, &url)?;
    let url_href = esc_url(ctx, &url)?;
    out.push_str(&format!("\n\t<div class=\"misc-pub-section misc-pub-attachment\">\n\t\t<label for=\"attachment_url\">File URL:</label>\n\t\t<input type=\"text\" class=\"widefat urlfield ltr\" readonly=\"readonly\" name=\"attachment_url\" id=\"attachment_url\" value=\"{url_attr}\" />\n\t\t<span class=\"copy-to-clipboard-container\">\n\t\t\t<button type=\"button\" class=\"button copy-attachment-url edit-media\" data-clipboard-target=\"#attachment_url\">Copy URL to clipboard</button>\n\t\t\t<span class=\"success hidden\" aria-hidden=\"true\">Copied!</span>\n\t\t</span>\n\t</div>\n\t<div class=\"misc-pub-section misc-pub-download\">\n\t\t<a href=\"{url_href}\" download>Download file</a>\n\t</div>\n\t<div class=\"misc-pub-section misc-pub-filename\">\n\t\tFile name: <strong>{filename}</strong>\n\t</div>\n\t<div class=\"misc-pub-section misc-pub-filetype\">\n\t\tFile type:\t\t<strong>\n\t\t"));
    // preg_match( '/^.*?\.(\w+)$/', get_attached_file() ).
    let ext = file
        .iter()
        .rposition(|b| *b == b'.')
        .map(|at| &file[at + 1..])
        .filter(|ext| {
            !ext.is_empty() && ext.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
        });
    let mime = field(post, "post_mime_type");
    match ext {
        Some(ext) => {
            out.push_str(&esc_html(ctx, &ext.to_ascii_uppercase())?);
            let major = mime.split(|b| *b == b'/').next().unwrap_or_default();
            if major != b"image"
                && let Some(meta_mime) = get("mime_type").map(bytes)
                && !meta_mime.is_empty()
            {
                let mut expected = major.to_vec();
                expected.push(b'/');
                expected.extend(ext.to_ascii_lowercase());
                if expected != meta_mime {
                    out.push_str(&format!(" ({})", lossy(&meta_mime)));
                }
            }
        }
        None => {
            let stripped = lossy(&mime).replace("image/", "");
            out.push_str(&stripped.to_uppercase());
        }
    }
    out.push_str("\t\t</strong>\n\t</div>\n\n\t");
    // The size from the metadata, else the file on disk.
    let mut size = get("filesize").map(Value::to_int).filter(|n| *n > 0);
    if size.is_none()
        && !file.is_empty()
        && let Some(dir) = ctx.uploads_basedir()
    {
        size = std::fs::metadata(dir.join(lossy(&file)))
            .ok()
            .map(|m| m.len() as i64)
            .filter(|n| *n > 0);
    }
    if let Some(size) = size {
        out.push_str(&format!("\t\t<div class=\"misc-pub-section misc-pub-filesize\">\n\t\t\tFile size: <strong>{}</strong>\n\t\t</div>\n\t\t", super::media_ajax::size_format(size)));
    }
    if mime.starts_with(b"audio/") || mime.starts_with(b"video/") {
        for hook in [
            "media_submitbox_misc_sections",
            "audio_submitbox_misc_sections",
        ] {
            require_unhooked(ctx, hook)?;
        }
        for (key, label) in [("length_formatted", "Length:"), ("bitrate", "Bitrate:")] {
            let Some(value) = get(key).filter(|v| v.to_bool()) else {
                continue;
            };
            let shown = match key {
                "bitrate" => {
                    let bitrate = match value {
                        Value::Float(f) => *f,
                        Value::Int(n) => *n as f64,
                        Value::String(s) => lossy(s).trim().parse::<f64>().unwrap_or(0.0),
                        _ => 0.0,
                    };
                    if !bitrate.is_finite() || bitrate <= 0.0 {
                        continue;
                    }
                    let mut shown = format!("{}kb/s", (bitrate / 1000.0).round());
                    if let Some(mode) = get("bitrate_mode").filter(|v| v.to_bool()) {
                        let mode = esc_html(ctx, &bytes(mode))?;
                        shown.push(' ');
                        shown.push_str(&mode.to_ascii_uppercase());
                    }
                    shown
                }
                _ => super::media_ajax::human_readable_duration(&bytes(value)).unwrap_or_default(),
            };
            out.push_str(&format!("\t\t\t<div class=\"misc-pub-section misc-pub-mime-meta misc-pub-{key}\">\n\t\t\t\t{label}\t\t\t\t<strong>\n\t\t\t\t{shown}\t\t\t\t</strong>\n\t\t\t</div>\n\t\t\t"));
        }
        // $meta['audio']: the stream fields of video files with sound.
        if let Some(Value::Array(audio)) = get("audio") {
            for (key, label) in [("dataformat", "Audio Format:"), ("codec", "Audio Codec:")] {
                let Some(value) = audio
                    .get(&wprs_php::Key::from_bytes(key.as_bytes().to_vec()))
                    .filter(|v| v.to_bool())
                else {
                    continue;
                };
                let shown = esc_html(ctx, &bytes(value))?;
                out.push_str(&format!("\t\t\t<div class=\"misc-pub-section misc-pub-audio misc-pub-{key}\">\n\t\t\t\t{label} <strong>{shown}</strong>\n\t\t\t</div>\n\t\t\t"));
            }
        }
    }
    if !dims.is_empty() {
        out.push_str(&format!("\t\t<div class=\"misc-pub-section misc-pub-dimensions\">\n\t\t\tDimensions: <strong>{dims}</strong>\n\t\t</div>\n\t\t"));
    }
    if let Some(original) = get("original_image")
        .map(bytes)
        .filter(|v| !v.is_empty() && v != b"0")
    {
        // wp_get_original_image_url() / wp_basename( wp_get_original_image_path() ):
        // path_join( dirname( file or URL ), original_image ).
        for hook in ["wp_get_original_image_url", "wp_get_original_image_path"] {
            require_unhooked(ctx, hook)?;
        }
        if let Some(url) =
            wprs_theme::attachment::wp_get_attachment_url(ctx, id).map_err(|e| e.to_string())?
        {
            let target = if original.starts_with(b"http://") || original.starts_with(b"https://") {
                original.clone()
            } else {
                let dir = match url.iter().rposition(|b| *b == b'/') {
                    Some(at) => &url[..at],
                    None => &url[..0],
                };
                let rel = original.strip_prefix(b"/").unwrap_or(&original);
                [dir, b"/", rel].concat()
            };
            let base = original.rsplit(|b| *b == b'/').next().unwrap_or(&original);
            let href = esc_url(ctx, &target)?;
            let name = esc_html(ctx, base)?;
            out.push_str(&format!("\t\t<div class=\"misc-pub-section misc-pub-original-image word-wrap-break-word\">\n\t\t\tOriginal image:\t\t\t<a href=\"{href}\">\n\t\t\t\t<strong>{name}</strong>\n\t\t\t</a>\n\t\t</div>\n\t\t"));
        }
    }
    Ok(out)
}

/// get_edit_post_link( $post, 'raw' ) for a post type with show_ui.
fn edit_post_link(ctx: &mut Ctx, post: &Row) -> Result<Option<String>> {
    let id = wprs_query::wp_query::post_id(post);
    if matches!(
        field(post, "post_type").as_slice(),
        b"" | b"revision"
            | b"nav_menu_item"
            | b"custom_css"
            | b"customize_changeset"
            | b"oembed_cache"
            | b"user_request"
            | b"wp_font_family"
            | b"wp_font_face"
    ) {
        return Ok(None);
    }
    if !can(ctx, "edit_post", &[Value::Int(id)])? {
        return Ok(None);
    }
    let url = login::admin_url(ctx, &format!("post.php?post={id}&action=edit"), "admin")?;
    Ok(Some(lossy(&url)))
}

/// post_comment_status_meta_box().
fn comment_status_box(post: &Row) -> String {
    let checked = |name: &str| {
        if field(post, name) == b"open" {
            " checked='checked'"
        } else {
            ""
        }
    };
    format!(
        "\n<input name=\"advanced_view\" type=\"hidden\" value=\"1\" />\n<p class=\"meta-options\">\n\t<label for=\"comment_status\" class=\"selectit\"><input name=\"comment_status\" type=\"checkbox\" id=\"comment_status\" value=\"open\" {} /> Allow comments</label><br />\n\t<label for=\"ping_status\" class=\"selectit\"><input name=\"ping_status\" type=\"checkbox\" id=\"ping_status\" value=\"open\" {} />\n\t\tAllow <a href=\"https://wordpress.org/documentation/article/introduction-to-blogging/#managing-comments\">trackbacks and pingbacks</a>\t</label>\n\t</p>\n\t",
        checked("comment_status"),
        checked("ping_status")
    )
}

/// post_comment_meta_box().
fn comments_box(ctx: &mut Ctx, _admin: &mut Admin, id: i64) -> Result<String> {
    let p = ctx.table_prefix();
    let total = ctx
        .query_column(&format!(
            "SELECT COUNT(*) FROM {p}comments WHERE comment_post_ID = {id} AND comment_approved IN ('0','1')"
        ))
        .map_err(|e| e.to_string())?;
    let count = total.first().map_or(0, |n| int(n));
    require_unhooked(ctx, "comments_pre_query")?;
    let add_nonce = nonce(ctx, "get-comments")?;
    let fetch = super::profile::nonce_field(
        ctx,
        "fetch-list-WP_Post_Comments_List_Table",
        "_ajax_fetch_list_nonce",
    )?;
    let status_html = if count == 0 {
        "<p id=\"no-comments\">No comments yet.</p>".to_string()
    } else {
        format!(
            "<p class=\"hide-if-no-js\" id=\"show-comments\"><a href=\"#commentstatusdiv\" onclick=\"commentsBox.load({count});return false;\">Show comments</a> <span class=\"spinner\"></span></p>"
        )
    };
    Ok(format!(
        "\n<input type=\"hidden\" id=\"add_comment_nonce\" name=\"add_comment_nonce\" value=\"{add_nonce}\" />\t<p class=\"hide-if-no-js\" id=\"add-new-comment\"><button type=\"button\" class=\"button\" onclick=\"window.commentReply && commentReply.addcomment({id});\">Add Comment</button></p>\n\t{fetch}<table class=\"widefat fixed striped table-view-list comments wp-list-table comments-box\" style=\"display:none;\">\n\t<tbody id=\"the-comment-list\"\n\t\t data-wp-lists='list:comment'\t\t>\n\t\t\t</tbody>\n</table>\n\t\t{status_html}<div class=\"hidden\" id=\"trash-undo-holder\">\n\t<div class=\"trash-undo-inside\">\n\t\tComment by <strong></strong> moved to the Trash.\t\t<span class=\"undo untrash\"><a href=\"#\">Undo</a></span>\n\t</div>\n</div>\n<div class=\"hidden\" id=\"spam-undo-holder\">\n\t<div class=\"spam-undo-inside\">\n\t\tComment by <strong></strong> marked as spam.\t\t<span class=\"undo unspam\"><a href=\"#\">Undo</a></span>\n\t</div>\n</div>\n\t"
    ))
}

/// post_author_meta_box(): wp_dropdown_users() of the users who can
/// edit_posts, by display name, plus the post's author.
fn author_box(ctx: &mut Ctx, post: &Row) -> Result<String> {
    let selected = int(&field(post, "post_author"));
    let p = ctx.table_prefix();
    let users = ctx
        .query_rows(&format!(
            "SELECT ID, user_login, display_name FROM {p}users ORDER BY display_name ASC"
        ))
        .map_err(|e| e.to_string())?;
    let mut out = String::from(
        "\n<label class=\"screen-reader-text\" for=\"post_author_override\">\n\tAuthor</label>\n\t<select name='post_author_override' id='post_author_override' class=''>\n",
    );
    let mut found = false;
    let mut extra = None;
    for user in &users {
        let uid = int(&field(user, "ID"));
        if !wprs_auth::capabilities::user_can(ctx, uid, b"edit_posts", &[])
            .map_err(|e| e.to_string())?
        {
            if uid == selected {
                extra = Some(user.clone());
            }
            continue;
        }
        found |= uid == selected;
        out.push_str(&user_option_html(ctx, user, selected)?);
    }
    if !found && let Some(user) = extra {
        out.push_str(&user_option_html(ctx, &user, selected)?);
    }
    out.push_str("</select>");
    Ok(out)
}

fn user_option_html(ctx: &mut Ctx, user: &Row, selected: i64) -> Result<String> {
    let uid = int(&field(user, "ID"));
    let label = format!(
        "{} ({})",
        lossy(&field(user, "display_name")),
        lossy(&field(user, "user_login"))
    );
    let label = esc_html(ctx, label.as_bytes())?;
    let sel = if uid == selected {
        " selected='selected'"
    } else {
        ""
    };
    Ok(format!("\t<option value='{uid}'{sel}>{label}</option>\n"))
}

/// The outcome of post.php's editpost action.
pub(crate) enum Saved {
    /// redirect_post(): the location.
    Redirect(String),
    /// wp_die( message, '', status ).
    Die(String, u16),
    /// check_admin_referer()'s wp_nonce_ays().
    Ays,
}

/// post.php's `editpost` action for an attachment: check_admin_referer(),
/// edit_post() (_wp_translate_postdata(), the alt text, _edit_last,
/// wp_update_post(), wp_set_post_lock()) and redirect_post().
pub(crate) fn edit_post(
    ctx: &mut Ctx,
    admin: &mut Admin,
    request: &super::options::Request,
    post: &Row,
) -> Result<Saved> {
    use super::options::unslash;
    let id = wprs_query::wp_query::post_id(post);
    let uid = admin.user_id;
    for hook in [
        "check_admin_referer",
        "attachment_fields_to_save",
        "redirect_post_location",
        "edit_post",
        "post_updated",
        "edit_attachment",
        "attachment_updated",
        "wp_insert_post_data",
        "wp_insert_attachment_data",
        "pre_post_update",
        "save_post",
        "save_post_attachment",
        "wp_insert_post",
        "add_meta_boxes",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let field_of = |name: &str| request.request_slashed(name).map(|v| unslash(&v));
    // check_admin_referer( 'update-post_' . $post_id ).
    let nonce = field_of("_wpnonce").unwrap_or_default();
    if !super::media_ajax::verify_nonce(ctx, &nonce, &format!("update-post_{id}"))? {
        return Ok(Saved::Ays);
    }
    // edit_post().
    if !can(ctx, "edit_post", &[Value::Int(id)])? {
        return Ok(Saved::Die(
            "Sorry, you are not allowed to edit this post.".into(),
            500,
        ));
    }
    // _wp_translate_postdata( true ): the author.
    let override_author = field_of("post_author_override").filter(|v| !v.is_empty() && v != b"0");
    let posted_author = field_of("post_author").filter(|v| !v.is_empty() && v != b"0");
    let author = match override_author.or(posted_author) {
        Some(v) => Value::String(v).to_int(),
        None => i64::try_from(uid).map_err(|_| "user IDs past i64")?,
    };
    if u64::try_from(author).ok() != Some(uid) && !admin.can(ctx, "edit_others_posts")? {
        return Ok(Saved::Die(
            "Sorry, you are not allowed to edit posts as this user.".into(),
            500,
        ));
    }
    let open = |name: &str| match field_of(name) {
        Some(v) if v == b"open" => b"open".to_vec(),
        _ => b"closed".to_vec(),
    };
    let comment_status = open("comment_status");
    let ping_status = open("ping_status");
    // Audio and video: the 'edit' ID3 keys into the attachment metadata.
    let mime = field(post, "post_mime_type");
    if mime.starts_with(b"audio/") || mime.starts_with(b"video/") {
        for hook in [
            "wp_get_attachment_id3_keys",
            "wp_update_attachment_metadata",
        ] {
            require_unhooked(ctx, hook)?;
        }
        let mut id3 = wprs_theme::attachment::wp_get_attachment_metadata(ctx, id)
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        for key in ["artist", "album"] {
            let name = wprs_php::Key::from_bytes(format!("id3_{key}").into_bytes());
            let Some(Value::String(value)) = request.post.get(&name) else {
                continue;
            };
            let value = unslash(value);
            let value = wprs_formatting::text::sanitize_text_field(ctx, Value::String(value))
                .map_err(|e| format!("sanitize_text_field: {e:?}"))?
                .to_string_bytes();
            id3.insert(
                wprs_php::Key::from_bytes(key.as_bytes().to_vec()),
                Value::String(value),
            );
        }
        wprs_rest::media_writes::update_attachment_metadata(ctx, id, id3)
            .map_err(|e| e.to_string())?;
    }
    // wp_insert_post(): `_thumbnail_id` -1 deletes, positive sets featured image.
    if let Some(thumbnail) = field_of("_thumbnail_id") {
        let thumb_id = Value::String(thumbnail).to_int();
        if thumb_id == -1 {
            wprs_rest::post_meta::delete_post_meta_value(ctx, id, b"_thumbnail_id", None)
                .map_err(|e| e.to_string())?;
        } else if thumb_id > 0 {
            wprs_rest::post_meta::update_post_meta_value(
                ctx,
                id,
                b"_thumbnail_id",
                Value::Int(thumb_id),
            )
            .map_err(|e| e.to_string())?;
        }
    }
    // The alt text: wp_strip_all_tags( $alt, true ) when it changed.
    if let Some(alt) = field_of("_wp_attachment_image_alt") {
        let current = attachment_alt(ctx, id)?;
        if current != alt {
            let stripped =
                wprs_formatting::text::strip_all_tags::<String>(&Value::String(alt), true)
                    .map_err(|e| format!("strip_all_tags: {e:?}"))?;
            wprs_rest::media_writes::set_meta(
                ctx,
                id,
                "_wp_attachment_image_alt",
                &Value::String(stripped),
            )
            .map_err(|e| e.to_string())?;
        }
    }
    // update_post_meta( $post_id, '_edit_last', get_current_user_id() ).
    wprs_rest::media_writes::set_meta(
        ctx,
        id,
        "_edit_last",
        &Value::String(uid.to_string().into_bytes()),
    )
    .map_err(|e| e.to_string())?;
    let title = field_of("post_title").unwrap_or_else(|| field(post, "post_title"));
    let excerpt = field_of("excerpt").unwrap_or_else(|| field(post, "post_excerpt"));
    let content = field_of("content").unwrap_or_else(|| field(post, "post_content"));
    let raw_slug = field_of("post_name").unwrap_or_else(|| field(post, "post_name"));
    let slug = if raw_slug.is_empty() {
        raw_slug
    } else {
        wprs_formatting::slug::sanitize_title::<_, String>(ctx, &raw_slug, b"")
            .map_err(|e| format!("sanitize_title: {e}"))?
    };
    let parent = int(&field(post, "post_parent"));
    wprs_rest::media_writes::update_attachment_post_with(
        ctx,
        id,
        post,
        title,
        excerpt,
        content,
        parent,
        slug,
        &[
            ("post_author", author.to_string().into_bytes()),
            ("comment_status", comment_status),
            ("ping_status", ping_status),
        ],
    )
    .map_err(|e| e.to_string())?;
    // _fix_attachment_links() returns early for the inherit status.
    super::edit_form_blocks::set_post_lock(ctx, id, uid)?;
    // redirect_post(): $_POST['save'] is set.
    let status =
        lossy(&wprs_feeds::permalinks::get_post_status(ctx, post).map_err(|e| e.to_string())?);
    let message = if request.request("save").is_none() && request.request("publish").is_none() {
        4
    } else {
        match status.as_str() {
            "pending" => 8,
            "future" => 9,
            "draft" => 10,
            _ if request.request("publish").is_some() => 6,
            _ => 1,
        }
    };
    let link = login::admin_url(ctx, &format!("post.php?post={id}&action=edit"), "admin")?;
    let location = login::add_query_arg(ctx, &[("message", Value::Int(message))], &link)?;
    Ok(Saved::Redirect(lossy(&location)))
}

/// wp_attachment_is( 'audio' ): an audio MIME type and an audio extension.
fn is_audio(mime: &[u8], file: &[u8]) -> bool {
    let ext = wprs_media::filename::extension(file).to_ascii_lowercase();
    mime.starts_with(b"audio/")
        && matches!(ext.as_slice(), b"mp3" | b"ogg" | b"flac" | b"m4a" | b"wav")
}

/// post_thumbnail_meta_box(): _wp_post_thumbnail_html() with the raw
/// `_thumbnail_id` meta (the featured image shows at 266 by 266).
fn post_thumbnail_box(ctx: &mut Ctx, id: i64) -> Result<String> {
    require_unhooked(ctx, "image_upload_iframe_src")?;
    require_unhooked(ctx, "admin_post_thumbnail_size")?;
    let p = ctx.table_prefix();
    let thumbnail = ctx
        .query_column(&format!(
            "SELECT meta_value FROM {p}postmeta WHERE post_id = {id} AND meta_key = '_thumbnail_id' ORDER BY meta_id LIMIT 1"
        ))
        .map_err(|e| e.to_string())?;
    let thumbnail = thumbnail
        .first()
        .filter(|v| Value::String((*v).clone()).to_bool())
        .cloned();
    // get_upload_iframe_src( 'image', $post->ID ).
    let src = login::admin_url(ctx, "media-upload.php", "admin")?;
    let src = login::add_query_arg(
        ctx,
        &[
            ("post_id", Value::Int(id)),
            ("type", Value::String(b"image".to_vec())),
            ("TB_iframe", Value::Bool(true)),
        ],
        &src,
    )?;
    let src = esc_url(ctx, &src)?;
    let link = |described: &str, label: &str| {
        format!(
            "<p class=\"hide-if-no-js\"><a href=\"{src}\" id=\"set-post-thumbnail\"{described} class=\"thickbox\" role=\"button\" aria-haspopup=\"dialog\" aria-controls=\"wp-media-modal\">{label}</a></p>"
        )
    };
    let mut content = link("", "Set featured image");
    if let Some(thumbnail) = &thumbnail {
        let thumb_id = Value::String(thumbnail.clone()).to_int();
        let html = wprs_theme::attachment::wp_get_attachment_image_dims(
            ctx,
            thumb_id,
            (266, 266),
            None,
            &[],
        )
        .map_err(|e| e.to_string())?;
        if !html.is_empty() {
            content = link(
                " aria-describedby=\"set-post-thumbnail-desc\"",
                &lossy(&html),
            );
            content.push_str("<p class=\"hide-if-no-js howto\" id=\"set-post-thumbnail-desc\">Click the image to edit or update</p>");
            content.push_str("<p class=\"hide-if-no-js\"><a href=\"#\" id=\"remove-post-thumbnail\" role=\"button\">Remove featured image</a></p>");
        }
    }
    let value = match &thumbnail {
        Some(t) => esc_attr(ctx, t)?,
        None => "-1".to_string(),
    };
    content.push_str(&format!(
        "<input type=\"hidden\" id=\"_thumbnail_id\" name=\"_thumbnail_id\" value=\"{value}\" />"
    ));
    Ok(content)
}

/// attachment_id3_data_meta_box(): wp_get_attachment_id3_keys( 'edit' ).
fn id3_box(ctx: &mut Ctx, id: i64) -> Result<String> {
    require_unhooked(ctx, "wp_get_attachment_id3_keys")?;
    let meta = wprs_theme::attachment::wp_get_attachment_metadata(ctx, id)
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let mut out = String::new();
    for (key, label) in [("artist", "Artist"), ("album", "Album")] {
        let value = match meta.get(&wprs_php::Key::from_bytes(key.as_bytes().to_vec())) {
            Some(v) if v.to_bool() => bytes(v),
            _ => Vec::new(),
        };
        let value = esc_attr(ctx, &value)?;
        out.push_str(&format!("\n\t<p>\n\t\t<label for=\"title\">{label}</label><br />\n\t\t<input type=\"text\" name=\"id3_{key}\" id=\"id3_{key}\" class=\"large-text\" value=\"{value}\" />\n\t</p>\n\t\t"));
    }
    Ok(out)
}

/// wp_attachment_is( 'video' ): a video MIME type and a video extension.
fn is_video(mime: &[u8], file: &[u8]) -> bool {
    let ext = wprs_media::filename::extension(file).to_ascii_lowercase();
    mime.starts_with(b"video/")
        && matches!(ext.as_slice(), b"mp4" | b"m4v" | b"webm" | b"ogv" | b"flv")
}
