//! wp-admin/customize.php and WP_Customize_Manager: the Customizer screen,
//! its core panels/sections/settings/controls, WP_Customize_Nav_Menus, and
//! JavaScript settings/templates.
use super::customize_controls_api::{WpCustomizeDateTimeControl, render_date_time_fields};
use super::page::{
    self, Admin, esc_attr, esc_html, esc_url, lossy, nonce, option, option_bytes,
    sanitize_html_class,
};
use super::routes::Screen;
use super::themes;
use super::{INSTALLED_CLASSIC_THEMES, Result, require_unhooked, screens, text};
use crate::{Ctx, login};
use serde_json::{Map, Value as Json, json};
use std::time::{SystemTime, UNIX_EPOCH};
use wprs_feeds::Response;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::{QueryContext as _, Row};
use wprs_theme::ThemeContext as _;

pub const SCREENS: &[Screen] = &[Screen::get_post("customize.php", serve)];

const CUSTOMIZE_TEMPLATES: &str = include_str!("templates/customize_templates.html");
const THEMES_DETAILS_TEMPLATE: &str = include_str!("templates/customize_themes_details.html");
const UPDATE_NOTICES_TEMPLATE: &str = include_str!("templates/update_notices.html");
const CODE_EDITOR_JSON: &str = include_str!("templates/code_editor.json");

/// `wp_is_uuid( $uuid, $version = null )` (wp-includes/functions.php).
pub fn wp_is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    for (i, &c) in b.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if c != b'-' {
                return false;
            }
        } else if !c.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

/// `wp_generate_uuid4()` (wp-includes/functions.php).
pub fn wp_generate_uuid4() -> String {
    let mut bytes = [0u8; 16];
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let mut state = now as u64 ^ ((now >> 64) as u64).rotate_left(17) ^ 0x9e37_79b9_7f4a_7c15;
    for chunk in bytes.as_chunks_mut::<8>().0 {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        *chunk = state.to_le_bytes();
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

fn wp_json_hex_tag(value: &Json) -> String {
    let raw = serde_json::to_string(value).expect("json serialize");
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '<' => out.push_str("\\u003C"),
            '>' => out.push_str("\\u003E"),
            c if (c as u32) >= 0x80 => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// Parse `$_GET` + `$_POST` (POST overrides GET, matching PHP `$_REQUEST` with GP order).
struct Request {
    params: PhpArray,
}

impl Request {
    fn from(ctx: &Ctx, query: &str) -> Self {
        let mut params = wprs_php::functions::parse_str_arrays(query.as_bytes());
        if ctx.method == "POST" && !ctx.rest_body.0.is_empty() {
            let post = wprs_php::functions::parse_str_arrays(&ctx.rest_body.0);
            for (k, v) in post.iter() {
                params.insert(k.clone(), v.clone());
            }
        }
        Self { params }
    }

    fn string(&self, name: &str) -> Option<String> {
        match self.params.get(&Key::from_bytes(name.as_bytes().to_vec())) {
            Some(Value::String(s)) => Some(lossy(s)),
            _ => None,
        }
    }

    fn non_empty(&self, name: &str) -> Option<String> {
        self.string(name).filter(|s| !s.is_empty() && s != "0")
    }

    fn autofocus(&self, ctx: &mut Ctx) -> Result<Vec<(String, String)>> {
        let Some(Value::Array(arr)) = self.params.get(&Key::from_bytes(b"autofocus".to_vec()))
        else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for key in ["panel", "section", "control"] {
            if let Some(Value::String(v)) = arr.get(&Key::from_bytes(key.as_bytes().to_vec())) {
                let cleaned =
                    wprs_formatting::text::sanitize_text_field(ctx, Value::String(v.clone()))
                        .map_err(|e| e.to_string())?;
                let s = match cleaned {
                    Value::String(b) => lossy(&b),
                    _ => String::new(),
                };
                out.push((key.to_string(), s));
            }
        }
        Ok(out)
    }
}

/// Core panel registered on WP_Customize_Manager.
struct Panel {
    id: String,
    panel_type: String,
    title: String,
    description: String,
    priority: i64,
    capability: &'static str,
    active: bool,
    instance_number: usize,
    auto_expand_sole_section: bool,
}

/// Core section registered on WP_Customize_Manager.
struct Section {
    id: String,
    section_type: String,
    title: String,
    description: String,
    description_hidden: bool,
    priority: i64,
    panel: String,
    capability: &'static str,
    theme_supports: Option<&'static str>,
    active: bool,
    instance_number: usize,
    action: Option<&'static str>,
    filter_type: Option<&'static str>,
    menu_id: Option<i64>,
}

/// Core setting registered on WP_Customize_Manager.
struct Setting {
    id: String,
    setting_type: String,
    capability: &'static str,
    theme_supports: Option<&'static str>,
    transport: String,
    value: Json,
    dirty: bool,
}

/// Core control registered on WP_Customize_Manager.
struct Control {
    id: String,
    control_type: String,
    section: String,
    priority: i64,
    capability: &'static str,
    theme_supports: Option<&'static str>,
    active: bool,
    instance_number: usize,
    label: String,
    description: String,
    settings: Map<String, Json>,
    content: String,
    extra: Map<String, Json>,
}

struct NavMenuTerm {
    term_id: i64,
    name: String,
    slug: String,
    term_group: i64,
    term_taxonomy_id: i64,
    description: String,
    parent: i64,
    count: i64,
}

struct CustomizeManager {
    stylesheet: String,
    original_stylesheet: String,
    theme_name: String,
    theme_compatible_wp: bool,
    theme_compatible_php: bool,
    changeset_uuid: String,
    changeset_status: String,
    changeset_date: Option<String>,
    changeset_lock_user: Option<Json>,
    branching: bool,
    autosaved: bool,
    preview_url: String,
    return_url: String,
    autofocus: Vec<(String, String)>,
    panels: Vec<Panel>,
    sections: Vec<Section>,
    settings: Vec<Setting>,
    controls: Vec<Control>,
    panel_count: usize,
    section_count: usize,
    control_count: usize,
    nav_menus: Vec<NavMenuTerm>,
}

impl CustomizeManager {
    fn is_theme_active(&self) -> bool {
        self.stylesheet == self.original_stylesheet
    }

    fn next_panel_instance(&mut self) -> usize {
        self.panel_count += 1;
        self.panel_count
    }

    fn next_section_instance(&mut self) -> usize {
        self.section_count += 1;
        self.section_count
    }

    fn next_control_instance(&mut self) -> usize {
        self.control_count += 1;
        self.control_count
    }

    fn supports_theme(&self, _feature: &str) -> bool {
        // Bundled block themes (TT5/TT4/TT3) do not declare classic custom-logo,
        // custom-header, custom-background, or menus theme_supports.
        false
    }

    fn check_cap(
        &self,
        ctx: &mut Ctx,
        admin: &mut Admin,
        cap: &str,
        supports: Option<&str>,
    ) -> Result<bool> {
        if let Some(feat) = supports
            && !self.supports_theme(feat)
        {
            return Ok(false);
        }
        if cap.is_empty() {
            return Ok(true);
        }
        admin.can(ctx, cap)
    }

    fn get_nonces(&self, ctx: &mut Ctx) -> Result<Map<String, Json>> {
        let mut map = Map::new();
        map.insert(
            "save".into(),
            json!(nonce(ctx, &format!("save-customize_{}", self.stylesheet))?),
        );
        map.insert(
            "preview".into(),
            json!(nonce(
                ctx,
                &format!("preview-customize_{}", self.stylesheet)
            )?),
        );
        map.insert("switch_themes".into(), json!(nonce(ctx, "switch_themes")?));
        map.insert(
            "dismiss_autosave_or_lock".into(),
            json!(nonce(ctx, "customize_dismiss_autosave_or_lock")?),
        );
        map.insert(
            "override_lock".into(),
            json!(nonce(ctx, "customize_override_changeset_lock")?),
        );
        map.insert(
            "trash".into(),
            json!(nonce(ctx, "trash_customize_changeset")?),
        );
        // WP_Customize_Nav_Menus::filter_nonces()
        map.insert(
            "customize-menus".into(),
            json!(nonce(ctx, "customize-menus")?),
        );
        Ok(map)
    }

    fn register_controls(&mut self, ctx: &mut Ctx, admin: &mut Admin) -> Result<()> {
        // 1. Themes panel + sections + active_theme setting
        let p_themes = self.next_panel_instance();
        self.panels.push(Panel {
            id: "themes".into(),
            panel_type: "themes".into(),
            title: self.theme_name.clone(),
            description: "<p>Looking for a theme? You can search or browse the WPRS theme directory, install and preview themes, then activate them right here.</p><p>While previewing a new theme, you can continue to tailor things like widgets and menus, and explore theme-specific options.</p>".into(),
            priority: 0,
            capability: "switch_themes",
            active: true,
            instance_number: p_themes,
            auto_expand_sole_section: false,
        });

        let s_installed = self.next_section_instance();
        self.sections.push(Section {
            id: "installed_themes".into(),
            section_type: "themes".into(),
            title: "Installed themes".into(),
            description: String::new(),
            description_hidden: false,
            priority: 0,
            panel: "themes".into(),
            capability: "switch_themes",
            theme_supports: None,
            active: true,
            instance_number: s_installed,
            action: Some("installed"),
            filter_type: Some("local"),
            menu_id: None,
        });

        let s_wporg = self.next_section_instance();
        self.sections.push(Section {
            id: "wporg_themes".into(),
            section_type: "themes".into(),
            title: "WPRS themes".into(),
            description: String::new(),
            description_hidden: false,
            priority: 5,
            panel: "themes".into(),
            capability: "install_themes",
            theme_supports: None,
            active: true,
            instance_number: s_wporg,
            action: Some("wporg"),
            filter_type: Some("remote"),
            menu_id: None,
        });

        self.settings.push(Setting {
            id: "active_theme".into(),
            setting_type: "theme_mod".into(),
            capability: "switch_themes",
            theme_supports: None,
            transport: "refresh".into(),
            value: json!(""),
            dirty: false,
        });

        // 2. Site Identity (title_tagline)
        let s_title = self.next_section_instance();
        self.sections.push(Section {
            id: "title_tagline".into(),
            section_type: "default".into(),
            title: "Site Identity".into(),
            description: String::new(),
            description_hidden: false,
            priority: 20,
            panel: String::new(),
            capability: "edit_theme_options",
            theme_supports: None,
            active: true,
            instance_number: s_title,
            action: None,
            filter_type: None,
            menu_id: None,
        });

        let blogname = lossy(&option_bytes(ctx, "blogname")?);
        self.settings.push(Setting {
            id: "blogname".into(),
            setting_type: "option".into(),
            capability: "manage_options",
            theme_supports: None,
            transport: "refresh".into(),
            value: json!(blogname),
            dirty: false,
        });
        let c_blogname = self.next_control_instance();
        let blogname_attr = esc_attr(ctx, blogname.as_bytes())?;
        self.controls.push(Control {
            id: "blogname".into(),
            control_type: "text".into(),
            section: "title_tagline".into(),
            priority: 10,
            capability: "manage_options",
            theme_supports: None,
            active: true,
            instance_number: c_blogname,
            label: "Site Title".into(),
            description: String::new(),
            settings: default_setting_map("blogname"),
            content: format!(
                "<li id=\"customize-control-blogname\" class=\"customize-control customize-control-text\">\t\t\t\t\t\t\t\t\t<label for=\"_customize-input-blogname\" class=\"customize-control-title\">Site Title</label>\n\t\t\t\t\t\t\t\t\t\t\t\t<input\n\t\t\t\t\tid=\"_customize-input-blogname\"\n\t\t\t\t\ttype=\"text\"\n\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\tvalue=\"{blogname_attr}\"\n\t\t\t\t\t\t\t\t\t\tdata-customize-setting-link=\"blogname\"\t\t\t\t\t/>\n\t\t\t\t</li>"
            ),
            extra: Map::new(),
        });

        let blogdesc = lossy(&option_bytes(ctx, "blogdescription")?);
        self.settings.push(Setting {
            id: "blogdescription".into(),
            setting_type: "option".into(),
            capability: "manage_options",
            theme_supports: None,
            transport: "refresh".into(),
            value: json!(blogdesc),
            dirty: false,
        });
        let c_blogdesc = self.next_control_instance();
        let blogdesc_attr = esc_attr(ctx, blogdesc.as_bytes())?;
        self.controls.push(Control {
            id: "blogdescription".into(),
            control_type: "text".into(),
            section: "title_tagline".into(),
            priority: 10,
            capability: "manage_options",
            theme_supports: None,
            active: true,
            instance_number: c_blogdesc,
            label: "Tagline".into(),
            description: String::new(),
            settings: default_setting_map("blogdescription"),
            content: format!(
                "<li id=\"customize-control-blogdescription\" class=\"customize-control customize-control-text\">\t\t\t\t\t\t\t\t\t<label for=\"_customize-input-blogdescription\" class=\"customize-control-title\">Tagline</label>\n\t\t\t\t\t\t\t\t\t\t\t\t<input\n\t\t\t\t\tid=\"_customize-input-blogdescription\"\n\t\t\t\t\ttype=\"text\"\n\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\tvalue=\"{blogdesc_attr}\"\n\t\t\t\t\t\t\t\t\t\tdata-customize-setting-link=\"blogdescription\"\t\t\t\t\t/>\n\t\t\t\t</li>"
            ),
            extra: Map::new(),
        });

        // header_text (gated on !custom-header:header-text, requires custom-logo:header-text)
        let _c_header_text = self.next_control_instance();

        // site_icon
        let site_icon = option_bytes(ctx, "site_icon")?;
        let site_icon_val = if site_icon.is_empty() {
            json!("0")
        } else {
            json!(lossy(&site_icon))
        };
        self.settings.push(Setting {
            id: "site_icon".into(),
            setting_type: "option".into(),
            capability: "manage_options",
            theme_supports: None,
            transport: "postMessage".into(),
            value: site_icon_val,
            dirty: false,
        });
        let c_site_icon = self.next_control_instance();
        let can_upload = admin.can(ctx, "upload_files")?;
        let mut site_icon_extra = Map::new();
        site_icon_extra.insert("mime_type".into(), json!("image"));
        site_icon_extra.insert(
            "button_labels".into(),
            json!({
                "select": "Select image",
                "site_icon": "Select Site Icon",
                "change": "Change image",
                "default": "Default",
                "remove": "Remove",
                "placeholder": "No image selected",
                "frame_title": "Select image",
                "frame_button": "Choose image",
            }),
        );
        site_icon_extra.insert("canUpload".into(), json!(can_upload));
        site_icon_extra.insert("width".into(), json!(512));
        site_icon_extra.insert("height".into(), json!(512));
        site_icon_extra.insert("flex_width".into(), json!(0));
        site_icon_extra.insert("flex_height".into(), json!(0));
        self.controls.push(Control {
            id: "site_icon".into(),
            control_type: "site_icon".into(),
            section: "title_tagline".into(),
            priority: 60,
            capability: "manage_options",
            theme_supports: None,
            active: true,
            instance_number: c_site_icon,
            label: "Site Icon".into(),
            description: "<p>The Site Icon is what you see in browser tabs, bookmark bars, and within the WPRS mobile apps. It should be square and at least <strong>512 by 512</strong> pixels.</p>".into(),
            settings: default_setting_map("site_icon"),
            content: "<li id=\"customize-control-site_icon\" class=\"customize-control customize-control-site_icon\"></li>".into(),
            extra: site_icon_extra,
        });

        // custom_logo (gated on custom-logo)
        let _c_custom_logo = self.next_control_instance();

        // 3. Colors section + display_header_text, header_textcolor, background_color (gated)
        let s_colors = self.next_section_instance();
        self.sections.push(Section {
            id: "colors".into(),
            section_type: "default".into(),
            title: "Colors".into(),
            description: String::new(),
            description_hidden: false,
            priority: 40,
            panel: String::new(),
            capability: "edit_theme_options",
            theme_supports: None,
            active: true,
            instance_number: s_colors,
            action: None,
            filter_type: None,
            menu_id: None,
        });
        let _c_display_header_text = self.next_control_instance();
        let _c_header_textcolor = self.next_control_instance();
        let _c_background_color = self.next_control_instance();

        // 4. Custom Header section + 3 controls (gated on custom-header)
        let _s_header_image = self.next_section_instance();
        let _c_header_video = self.next_control_instance();
        let _c_external_header_video = self.next_control_instance();
        let _c_header_image = self.next_control_instance();

        // 5. Custom Background section + 6 controls (gated on custom-background)
        let _s_background_image = self.next_section_instance();
        let _c_bg_image = self.next_control_instance();
        let _c_bg_preset = self.next_control_instance();
        let _c_bg_pos = self.next_control_instance();
        let _c_bg_size = self.next_control_instance();
        let _c_bg_repeat = self.next_control_instance();
        let _c_bg_attach = self.next_control_instance();

        // 6. Static Front Page (static_front_page)
        let pages = published_pages(ctx)?;
        let has_pages = !pages.is_empty();
        let s_front = self.next_section_instance();
        self.sections.push(Section {
            id: "static_front_page".into(),
            section_type: "default".into(),
            title: "Homepage Settings".into(),
            description: "You can choose what&#8217;s displayed on the homepage of your site. It can be posts in reverse chronological order (classic blog), or a fixed/static page. To set a static homepage, you first need to create two Pages. One will become the homepage, and the other will be where your posts are displayed.".into(),
            description_hidden: false,
            priority: 120,
            panel: String::new(),
            capability: "edit_theme_options",
            theme_supports: None,
            active: has_pages,
            instance_number: s_front,
            action: None,
            filter_type: None,
            menu_id: None,
        });

        let show_on_front = lossy(&option_bytes(ctx, "show_on_front")?);
        self.settings.push(Setting {
            id: "show_on_front".into(),
            setting_type: "option".into(),
            capability: "manage_options",
            theme_supports: None,
            transport: "refresh".into(),
            value: json!(show_on_front),
            dirty: false,
        });
        let c_show_on_front = self.next_control_instance();
        let posts_checked = if show_on_front == "posts" {
            " checked='checked'"
        } else {
            ""
        };
        let page_checked = if show_on_front == "page" {
            " checked='checked'"
        } else {
            ""
        };
        self.controls.push(Control {
            id: "show_on_front".into(),
            control_type: "radio".into(),
            section: "static_front_page".into(),
            priority: 10,
            capability: "manage_options",
            theme_supports: None,
            active: true,
            instance_number: c_show_on_front,
            label: "Your homepage displays".into(),
            description: String::new(),
            settings: default_setting_map("show_on_front"),
            content: format!(
                "<li id=\"customize-control-show_on_front\" class=\"customize-control customize-control-radio\">\t\t\t\t\t\t\t\t\t<span class=\"customize-control-title\">Your homepage displays</span>\n\t\t\t\t\t\t\t\t\n\t\t\t\t\t\t\t\t\t<span class=\"customize-inside-control-row\">\n\t\t\t\t\t\t<input\n\t\t\t\t\t\t\tid=\"_customize-input-show_on_front-radio-posts\"\n\t\t\t\t\t\t\ttype=\"radio\"\n\t\t\t\t\t\t\t\t\t\t\t\t\t\tvalue=\"posts\"\n\t\t\t\t\t\t\tname=\"_customize-radio-show_on_front\"\n\t\t\t\t\t\t\tdata-customize-setting-link=\"show_on_front\"\t\t\t\t\t\t\t{posts_checked}\t\t\t\t\t\t\t/>\n\t\t\t\t\t\t<label for=\"_customize-input-show_on_front-radio-posts\">Your latest posts</label>\n\t\t\t\t\t</span>\n\t\t\t\t\t\t\t\t\t<span class=\"customize-inside-control-row\">\n\t\t\t\t\t\t<input\n\t\t\t\t\t\t\tid=\"_customize-input-show_on_front-radio-page\"\n\t\t\t\t\t\t\ttype=\"radio\"\n\t\t\t\t\t\t\t\t\t\t\t\t\t\tvalue=\"page\"\n\t\t\t\t\t\t\tname=\"_customize-radio-show_on_front\"\n\t\t\t\t\t\t\tdata-customize-setting-link=\"show_on_front\"\t\t\t\t\t\t\t{page_checked}\t\t\t\t\t\t\t/>\n\t\t\t\t\t\t<label for=\"_customize-input-show_on_front-radio-page\">A static page</label>\n\t\t\t\t\t</span>\n\t\t\t\t\t\t\t\t</li>"
            ),
            extra: Map::new(),
        });

        let can_publish_pages = admin.can(ctx, "publish_pages")?;
        for (id, label) in [
            ("page_on_front", "Homepage"),
            ("page_for_posts", "Posts page"),
        ] {
            let val = lossy(&option_bytes(ctx, id)?);
            let selected_id: i64 = val.parse().unwrap_or(0);
            self.settings.push(Setting {
                id: id.into(),
                setting_type: "option".into(),
                capability: "manage_options",
                theme_supports: None,
                transport: "refresh".into(),
                value: json!(if val.is_empty() { "0" } else { &val }),
                dirty: false,
            });
            let c_num = self.next_control_instance();
            let dropdown = render_dropdown_pages(ctx, id, &pages, selected_id)?;
            let add_new = if can_publish_pages {
                format!(
                    "\t\t\t\t\t<button type=\"button\" class=\"button-link add-new-toggle\">\n\t\t\t\t\t\t+ Add Page\t\t\t\t\t</button>\n\t\t\t\t\t<div class=\"new-content-item-wrapper\">\n\t\t\t\t\t\t<label for=\"create-input-{id}\">New page title</label>\n\t\t\t\t\t\t<div class=\"new-content-item\">\n\t\t\t\t\t\t\t<input type=\"text\" id=\"create-input-{id}\" class=\"create-item-input form-required\">\n\t\t\t\t\t\t\t<button type=\"button\" class=\"button add-content\">Add</button>\n\t\t\t\t\t\t</div>\n\t\t\t\t\t\t<span id=\"create-input-{id}-error\" class=\"create-item-error error-message\" style=\"display: none;\">Please enter a page title</span>\n\n\t\t\t\t\t</div>\n\t\t\t\t"
                )
            } else {
                String::new()
            };
            let mut extra = Map::new();
            extra.insert("allow_addition".into(), json!(true));
            self.controls.push(Control {
                id: id.into(),
                control_type: "dropdown-pages".into(),
                section: "static_front_page".into(),
                priority: 10,
                capability: "manage_options",
                theme_supports: None,
                active: true,
                instance_number: c_num,
                label: label.into(),
                description: String::new(),
                settings: default_setting_map(id),
                content: format!(
                    "<li id=\"customize-control-{id}\" class=\"customize-control customize-control-dropdown-pages\">\t\t\t\t\t\t\t\t\t<label for=\"_customize-input-{id}\" class=\"customize-control-title\">{label}</label>\n\t\t\t\t\t\t\t\t\n\t\t\t\t{dropdown}\t\t\t\t{add_new}\t\t\t\t</li>"
                ),
                extra,
            });
        }

        // 7. Additional CSS (custom_css)
        let syntax_highlighting = !matches!(
            page::user_option(ctx, admin.user_id, "syntax_highlighting")?,
            Value::String(ref s) if s == b"false"
        );
        let profile_raw = login::admin_url(ctx, "profile.php", "admin")?;
        let profile_url = esc_url(ctx, &profile_raw)?;
        let mut css_desc = String::from(
            "<p>Add your own CSS code here to customize the appearance and layout of your site. <a href=\"https://wprs.dev/\" class=\"external-link\" target=\"_blank\">Learn more about CSS<span class=\"screen-reader-text\"> (opens in a new tab)</span></a></p><p id=\"editor-keyboard-trap-help-1\">When using a keyboard to navigate:</p><ul><li id=\"editor-keyboard-trap-help-2\">In the editing area, the Tab key enters a tab character.</li><li id=\"editor-keyboard-trap-help-3\">To move away from this area, press the Esc key followed by the Tab key.</li><li id=\"editor-keyboard-trap-help-4\">Screen reader users: when in forms mode, you may need to press the Esc key twice.</li></ul>",
        );
        if syntax_highlighting {
            css_desc.push_str(&format!(
                "<p>The edit field automatically highlights code syntax. You can disable this in your <a href=\"{profile_url}\" class=\"external-link\" target=\"_blank\">user profile<span class=\"screen-reader-text\"> (opens in a new tab)</span></a> to work in plain text mode.</p>"
            ));
        }
        css_desc.push_str("<p class=\"section-description-buttons\"><button type=\"button\" class=\"button-link section-description-close\">Close</button></p>");

        let s_css = self.next_section_instance();
        self.sections.push(Section {
            id: "custom_css".into(),
            section_type: "default".into(),
            title: "Additional CSS".into(),
            description: css_desc,
            description_hidden: true,
            priority: 200,
            panel: String::new(),
            capability: "edit_theme_options",
            theme_supports: None,
            active: true,
            instance_number: s_css,
            action: None,
            filter_type: None,
            menu_id: None,
        });

        let css_setting_id = format!("custom_css[{}]", self.stylesheet);
        let custom_css_val = custom_css_content(ctx, &self.stylesheet)?;
        self.settings.push(Setting {
            id: css_setting_id.clone(),
            setting_type: "custom_css".into(),
            capability: "edit_css",
            theme_supports: None,
            transport: "postMessage".into(),
            value: json!(custom_css_val),
            dirty: false,
        });
        let c_css = self.next_control_instance();
        let mut css_extra = Map::new();
        if syntax_highlighting {
            css_extra.insert("editor_settings".into(), css_editor_settings(ctx)?);
        } else {
            css_extra.insert("editor_settings".into(), json!(false));
        }
        css_extra.insert(
            "input_attrs".into(),
            json!({
                "aria-describedby": "editor-keyboard-trap-help-1 editor-keyboard-trap-help-2 editor-keyboard-trap-help-3 editor-keyboard-trap-help-4"
            }),
        );
        self.controls.push(Control {
            id: "custom_css".into(),
            control_type: "code_editor".into(),
            section: "custom_css".into(),
            priority: 10,
            capability: "edit_css",
            theme_supports: None,
            active: true,
            instance_number: c_css,
            label: "CSS code".into(),
            description: String::new(),
            settings: default_setting_map(&css_setting_id),
            content: "<li id=\"customize-control-custom_css\" class=\"customize-control customize-control-code_editor\"></li>".into(),
            extra: css_extra,
        });

        Ok(())
    }

    /// `WP_Customize_Nav_Menus::customize_register()`.
    fn register_nav_menus(&mut self, ctx: &mut Ctx) -> Result<()> {
        let p_menus = self.next_panel_instance();
        self.panels.push(Panel {
            id: "nav_menus".into(),
            panel_type: "nav_menus".into(),
            title: "Menus".into(),
            description: "<p>This panel is used for managing navigation menus for content you have already published on your site. You can create menus and add items for existing content such as pages, posts, categories, tags, formats, or custom links.</p><p>Menus can be displayed in locations defined by your theme.</p>".into(),
            priority: 100,
            capability: "edit_theme_options",
            active: false, // Block themes have 0 registered nav menu locations and no classic menus/widgets support.
            instance_number: p_menus,
            auto_expand_sole_section: false,
        });

        let s_locations = self.next_section_instance();
        self.sections.push(Section {
            id: "menu_locations".into(),
            section_type: "default".into(),
            title: "View All Locations".into(),
            description: "<p>Your theme can display menus in 0 locations. Select which menu appears in each location.</p>".into(),
            description_hidden: false,
            priority: 30,
            panel: "nav_menus".into(),
            capability: "edit_theme_options",
            theme_supports: None,
            active: true,
            instance_number: s_locations,
            action: None,
            filter_type: None,
            menu_id: None,
        });

        let auto_add_ids = nav_menu_auto_add_ids(ctx)?;
        let menus = load_nav_menus(ctx)?;
        for menu in &menus {
            let section_id = format!("nav_menu[{}]", menu.term_id);
            let s_num = self.next_section_instance();
            let decoded_name = menu
                .name
                .replace("&amp;", "&")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&#039;", "'");
            self.sections.push(Section {
                id: section_id.clone(),
                section_type: "nav_menu".into(),
                title: decoded_name,
                description: String::new(),
                description_hidden: false,
                priority: 10,
                panel: "nav_menus".into(),
                capability: "edit_theme_options",
                theme_supports: None,
                active: true,
                instance_number: s_num,
                action: None,
                filter_type: None,
                menu_id: Some(menu.term_id),
            });
            self.settings.push(Setting {
                id: section_id,
                setting_type: "nav_menu".into(),
                capability: "edit_theme_options",
                theme_supports: None,
                transport: "postMessage".into(),
                value: json!({
                    "name": menu.name,
                    "description": menu.description,
                    "parent": menu.parent,
                    "auto_add": auto_add_ids.contains(&menu.term_id),
                }),
                dirty: false,
            });
        }
        self.nav_menus = menus;

        let s_add = self.next_section_instance();
        self.sections.push(Section {
            id: "add_menu".into(),
            section_type: "new_menu".into(),
            title: "New Menu".into(),
            description: String::new(),
            description_hidden: false,
            priority: 20,
            panel: "nav_menus".into(),
            capability: "edit_theme_options",
            theme_supports: None,
            active: true,
            instance_number: s_add,
            action: None,
            filter_type: None,
            menu_id: None,
        });

        self.settings.push(Setting {
            id: "nav_menus_created_posts".into(),
            setting_type: "option".into(),
            capability: "edit_theme_options",
            theme_supports: None,
            transport: "postMessage".into(),
            value: json!([]),
            dirty: false,
        });

        Ok(())
    }

    fn prepare_controls(&mut self) {
        self.controls
            .sort_by_key(|c| (c.priority, c.instance_number));
        self.sections
            .sort_by_key(|s| (s.priority, s.instance_number));
        self.panels.sort_by_key(|p| (p.priority, p.instance_number));
    }

    fn render_pane_settings(&self, ctx: &mut Ctx, admin: &mut Admin) -> Result<String> {
        let login_base = login::site_url(ctx, "wp-login.php", Some("login"))?;
        let login_url = login::add_query_arg(
            ctx,
            &[
                ("interim-login", text(b"1")),
                ("customize-login", text(b"1")),
            ],
            &login_base,
        )?;
        let login_url = esc_url_raw_string(ctx, login_url)?;

        let current_user_can_publish = admin.can(ctx, "customize")?;
        let mut status_choices = Vec::new();
        if current_user_can_publish {
            status_choices.push(json!({"status": "publish", "label": "Publish"}));
        }
        status_choices.push(json!({"status": "draft", "label": "Save Draft"}));
        if current_user_can_publish {
            status_choices.push(json!({"status": "future", "label": "Schedule"}));
        }

        let current_time =
            wprs_theme::date::current_time_mysql(ctx, false).map_err(|e| e.to_string())?;
        let initial_date = match &self.changeset_date {
            Some(d) if d.as_str() >= current_time.as_str() => d.clone(),
            _ => current_time.clone(),
        };

        let server_ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;

        let home_raw = login::home_url(ctx, "/")?;
        let home_url = esc_url_raw_string(ctx, home_raw)?;
        let admin_raw = login::admin_url(ctx, "", "admin")?;
        let admin_url = esc_url_raw_string(ctx, admin_raw)?;
        let ajax_raw = login::admin_url(ctx, "admin-ajax.php", "relative")?;
        let ajax_url = esc_url_raw_string(ctx, ajax_raw)?;
        let preview_url = esc_url_raw_string(ctx, self.preview_url.as_bytes().to_vec())?;
        let return_url = esc_url_raw_string(ctx, self.return_url.as_bytes().to_vec())?;

        let mut sections_json = Map::new();
        // Top-level sections first (panel == "")
        for s in &self.sections {
            if s.panel.is_empty() && self.check_cap(ctx, admin, s.capability, s.theme_supports)? {
                sections_json.insert(s.id.clone(), section_to_json(s, None));
            }
        }
        // Panels and their child sections
        let mut panels_json = Map::new();
        for p in &self.panels {
            if self.check_cap(ctx, admin, p.capability, None)? {
                panels_json.insert(
                    p.id.clone(),
                    json!({
                        "id": p.id,
                        "description": p.description,
                        "priority": p.priority,
                        "type": p.panel_type,
                        "title": p.title,
                        "content": "",
                        "active": p.active,
                        "instanceNumber": p.instance_number,
                        "autoExpandSoleSection": p.auto_expand_sole_section,
                    }),
                );
                for s in &self.sections {
                    if s.panel == p.id
                        && self.check_cap(ctx, admin, s.capability, s.theme_supports)?
                    {
                        sections_json.insert(s.id.clone(), section_to_json(s, Some(&p.title)));
                    }
                }
            }
        }

        let autofocus_json = if self.autofocus.is_empty() {
            json!([])
        } else {
            let mut m = Map::new();
            for (k, v) in &self.autofocus {
                m.insert(k.clone(), json!(v));
            }
            Json::Object(m)
        };

        let date_format = lossy(&option_bytes(ctx, "date_format")?);
        let time_format = lossy(&option_bytes(ctx, "time_format")?);
        let can_install = admin.can(ctx, "install_themes")?;
        let nonces = self.get_nonces(ctx)?;
        let latest_auto_draft_uuid = if self.changeset_date.is_none() && !self.autosaved {
            latest_auto_draft_uuid(ctx, admin.user_id)?
        } else {
            None
        };

        let settings_obj = json!({
            "changeset": {
                "uuid": self.changeset_uuid,
                "branching": self.branching,
                "autosaved": self.autosaved,
                "hasAutosaveRevision": false,
                "latestAutoDraftUuid": latest_auto_draft_uuid,
                "status": self.changeset_status,
                "currentUserCanPublish": current_user_can_publish,
                "publishDate": initial_date,
                "statusChoices": status_choices,
                "lockUser": self.changeset_lock_user,
            },
            "initialServerDate": current_time,
            "dateFormat": date_format,
            "timeFormat": time_format,
            "initialServerTimestamp": server_ts,
            "initialClientTimestamp": -1,
            "timeouts": {
                "windowRefresh": 250,
                "changesetAutoSave": 60000,
                "keepAliveCheck": 2500,
                "reflowPaneContents": 100,
                "previewFrameSensitivity": 2000,
            },
            "theme": {
                "stylesheet": self.stylesheet,
                "active": self.is_theme_active(),
                "_canInstall": can_install,
            },
            "url": {
                "preview": preview_url,
                "return": return_url,
                "parent": admin_url,
                "activated": home_url,
                "ajax": ajax_url,
                "allowed": [home_url],
                "isCrossDomain": false,
                "home": home_url,
                "login": login_url,
            },
            "browser": {
                "mobile": ctx.theme_state().mobile,
                "ios": false,
            },
            "panels": panels_json,
            "sections": sections_json,
            "nonce": nonces,
            "autofocus": autofocus_json,
            "documentTitleTmpl": if self.is_theme_active() { "Customize: %s" } else { "Live Preview: %s" },
            "previewableDevices": {
                "desktop": {"label": "Desktop", "default": true},
                "tablet": {"label": "Tablet"},
                "mobile": {"label": "Mobile"},
            },
            "l10n": {
                "confirmDeleteTheme": "Are you sure you want to delete this theme?",
                "themeSearchResults": "%d themes found",
                "announceThemeCount": "Displaying %d themes",
                "announceThemeDetails": "Theme details: %s",
            },
        });

        let mut js = String::new();
        js.push_str("\t\t\tvar _wpCustomizeSettings = ");
        js.push_str(&wp_json_hex_tag(&settings_obj));
        js.push_str(";\n\t\t\t_wpCustomizeSettings.initialClientTimestamp = _.now();\n\t\t\t_wpCustomizeSettings.controls = {};\n\t\t\t_wpCustomizeSettings.settings = {};\n\t\t\t(function ( s ){\n");
        for setting in &self.settings {
            if self.check_cap(ctx, admin, setting.capability, setting.theme_supports)? {
                let id_json = wp_json_hex_tag(&json!(setting.id));
                let val_json = wp_json_hex_tag(&json!({
                    "value": setting.value,
                    "transport": setting.transport,
                    "dirty": setting.dirty,
                    "type": setting.setting_type,
                }));
                js.push_str(&format!("s[{id_json}] = {val_json};\n"));
            }
        }
        js.push_str("})( _wpCustomizeSettings.settings );\n(function ( c ){\n");
        for control in &self.controls {
            if self.check_cap(ctx, admin, control.capability, control.theme_supports)? {
                let id_json = wp_json_hex_tag(&json!(control.id));
                let mut obj = Map::new();
                obj.insert("settings".into(), Json::Object(control.settings.clone()));
                obj.insert("type".into(), json!(control.control_type));
                obj.insert("priority".into(), json!(control.priority));
                obj.insert("active".into(), json!(control.active));
                obj.insert("section".into(), json!(control.section));
                obj.insert("content".into(), json!(control.content));
                obj.insert("label".into(), json!(control.label));
                obj.insert("description".into(), json!(control.description));
                obj.insert("instanceNumber".into(), json!(control.instance_number));
                for (k, v) in &control.extra {
                    obj.insert(k.clone(), v.clone());
                }
                let val_json = wp_json_hex_tag(&Json::Object(obj));
                js.push_str(&format!("c[{id_json}] = {val_json};\n"));
            }
        }
        js.push_str("})( _wpCustomizeSettings.controls );\n\t\t");
        Ok(format!(
            "<script>\n{js}\n//# sourceURL=WP_Customize_Manager%3A%3Acustomize_pane_settings\n</script>\n"
        ))
    }
}

fn default_setting_map(id: &str) -> Map<String, Json> {
    let mut m = Map::new();
    m.insert("default".into(), json!(id));
    m
}

fn section_to_json(s: &Section, panel_title: Option<&str>) -> Json {
    let customize_action = match panel_title {
        Some(title) => format!("Customizing &#9656; {title}"),
        None => "Customizing".to_string(),
    };
    let mut m = Map::new();
    m.insert("id".into(), json!(s.id));
    m.insert("description".into(), json!(s.description));
    m.insert("priority".into(), json!(s.priority));
    m.insert("panel".into(), json!(s.panel));
    m.insert("type".into(), json!(s.section_type));
    m.insert("description_hidden".into(), json!(s.description_hidden));
    m.insert("title".into(), json!(s.title));
    m.insert("content".into(), json!(""));
    m.insert("active".into(), json!(s.active));
    m.insert("instanceNumber".into(), json!(s.instance_number));
    m.insert("customizeAction".into(), json!(customize_action));
    if let Some(action) = s.action {
        m.insert("action".into(), json!(action));
    }
    if let Some(ft) = s.filter_type {
        m.insert("filter_type".into(), json!(ft));
    }
    if let Some(mid) = s.menu_id {
        m.insert("menu_id".into(), json!(mid));
    }
    Json::Object(m)
}

fn esc_url_raw_string(ctx: &mut Ctx, raw: Vec<u8>) -> Result<String> {
    let val = wprs_formatting::url::esc_url_raw(ctx, Value::String(raw), Value::Null)
        .map_err(|e| e.to_string())?;
    Ok(match val {
        Value::String(b) => lossy(&b),
        _ => String::new(),
    })
}

pub fn sql_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

fn published_pages(ctx: &mut Ctx) -> Result<Vec<(i64, String)>> {
    let p = ctx.table_prefix();
    let rows = ctx
        .query_rows(&format!(
            "SELECT ID, post_title FROM {p}posts WHERE post_type = 'page' AND post_status = 'publish' ORDER BY post_title ASC"
        ))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        let id = row_i64(&row, "ID");
        let title = row_string(&row, "post_title");
        out.push((id, title));
    }
    Ok(out)
}

fn render_dropdown_pages(
    ctx: &mut Ctx,
    control_id: &str,
    pages: &[(i64, String)],
    selected: i64,
) -> Result<String> {
    let mut out = format!(
        "<select data-customize-setting-link=\"{control_id}\" id=\"_customize-input-{control_id}\"  name='_customize-dropdown-pages-{control_id}' id='_customize-dropdown-pages-{control_id}'>\n\t<option value=\"0\">&mdash; Select &mdash;</option>\n"
    );
    for (id, title) in pages {
        let sel = if *id == selected {
            " selected=\"selected\""
        } else {
            ""
        };
        let label = if title.is_empty() {
            format!("#{id} (no title)")
        } else {
            esc_html(ctx, title.as_bytes())?
        };
        out.push_str(&format!(
            "\t<option class=\"level-0\" value=\"{id}\"{sel}>{label}</option>\n"
        ));
    }
    out.push_str("</select>\n");
    Ok(out)
}

/// `wp_get_custom_css_post( $stylesheet )` (wp-includes/theme.php), caching
/// `custom_css_post_id` in `theme_mods_<stylesheet>`.
fn custom_css_content(ctx: &mut Ctx, stylesheet: &str) -> Result<String> {
    let opt_name = format!("theme_mods_{stylesheet}");
    let mut mods = match option(ctx, &opt_name)? {
        Value::Array(arr) => arr,
        _ => PhpArray::new(),
    };
    let key = Key::from_bytes(b"custom_css_post_id".to_vec());
    let cached_id = mods.get(&key).map(|v| v.to_int());
    let p = ctx.table_prefix();
    if let Some(id) = cached_id {
        if id == -1 {
            return Ok(String::new());
        }
        if id > 0 {
            let rows = ctx
                .query_rows(&format!(
                    "SELECT post_content FROM {p}posts WHERE ID = {id} LIMIT 1"
                ))
                .map_err(|e| e.to_string())?;
            if let Some(row) = rows.first() {
                return Ok(row_string(row, "post_content"));
            }
        }
    }
    let slug = sql_escape(stylesheet);
    let rows = ctx
        .query_rows(&format!(
            "SELECT ID, post_content FROM {p}posts WHERE post_type = 'custom_css' AND post_name = '{slug}' AND post_status IN ('publish', 'future', 'draft', 'pending', 'private') ORDER BY ID ASC LIMIT 1"
        ))
        .map_err(|e| e.to_string())?;
    let (post_id, content) = match rows.first() {
        Some(r) => (row_i64(r, "ID"), row_string(r, "post_content")),
        None => (-1, String::new()),
    };
    mods.insert(key, Value::Int(post_id));
    wprs_options::update(ctx, &opt_name, Value::Array(mods), &Value::Null)
        .map_err(|e| e.to_string())?;
    Ok(content)
}

fn load_nav_menus(ctx: &mut Ctx) -> Result<Vec<NavMenuTerm>> {
    let p = ctx.table_prefix();
    let rows = ctx
        .query_rows(&format!(
            "SELECT t.term_id, t.name, t.slug, t.term_group, tt.term_taxonomy_id, tt.description, tt.parent, tt.count \
             FROM {p}terms AS t INNER JOIN {p}term_taxonomy AS tt ON t.term_id = tt.term_id \
             WHERE tt.taxonomy = 'nav_menu' ORDER BY t.name ASC"
        ))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(NavMenuTerm {
            term_id: row_i64(&row, "term_id"),
            name: row_string(&row, "name"),
            slug: row_string(&row, "slug"),
            term_group: row_i64(&row, "term_group"),
            term_taxonomy_id: row_i64(&row, "term_taxonomy_id"),
            description: row_string(&row, "description"),
            parent: row_i64(&row, "parent"),
            count: row_i64(&row, "count"),
        });
    }
    Ok(out)
}

fn nav_menu_auto_add_ids(ctx: &mut Ctx) -> Result<Vec<i64>> {
    let opt = option(ctx, "nav_menu_options")?;
    let Value::Array(arr) = opt else {
        return Ok(Vec::new());
    };
    let Some(Value::Array(auto_add)) = arr.get(&Key::from_bytes(b"auto_add".to_vec())) else {
        return Ok(Vec::new());
    };
    Ok(auto_add.iter().map(|(_, v)| v.to_int()).collect())
}

fn css_editor_settings(ctx: &mut Ctx) -> Result<Json> {
    let data: Json = serde_json::from_str(CODE_EDITOR_JSON).map_err(|e| e.to_string())?;
    let raw = data["types"]["css"]["settings"]
        .as_str()
        .ok_or_else(|| "missing css code editor settings".to_string())?;
    let siteurl = lossy(&option_bytes(ctx, "siteurl")?);
    let expanded = raw.replace("http://127.0.0.1:8081", &siteurl);
    let mut parsed: Json = serde_json::from_str(&expanded).map_err(|e| e.to_string())?;
    let mut editor = parsed
        .as_object_mut()
        .and_then(|o| o.remove("codeEditor"))
        .ok_or_else(|| "missing codeEditor object".to_string())?;
    if let Some(cm) = editor.get_mut("codemirror").and_then(|v| v.as_object_mut()) {
        cm.insert("indentUnit".into(), json!(2));
        cm.insert("tabSize".into(), json!(2));
    }
    Ok(editor)
}

fn enqueue_css_code_editor(ctx: &mut Ctx, admin: &mut Admin) -> Result<()> {
    let settings = css_editor_settings(ctx)?;
    admin.enqueue_script("code-editor")?;
    admin.enqueue_style("code-editor")?;
    let js = format!(
        "jQuery.extend( wp.codeEditor.defaultSettings, {} );",
        serde_json::to_string(&settings).map_err(|e| e.to_string())?
    );
    admin.scripts.add_inline_script("code-editor", &js, true);
    Ok(())
}

fn localize_customize_controls(ctx: &mut Ctx, admin: &mut Admin) -> Result<()> {
    let theme_install = lossy(&login::admin_url(ctx, "theme-install.php", "admin")?);
    let site_editor = lossy(&login::admin_url(ctx, "site-editor.php", "admin")?);
    let mut m = Map::new();
    for (k, v) in [
        ("activate", "Activate & Publish"),
        ("save", "Save & Publish"),
        ("publish", "Publish"),
        ("published", "Published"),
        ("saveDraft", "Save Draft"),
        ("draftSaved", "Draft Saved"),
        ("updating", "Updating"),
        ("schedule", "Schedule"),
        ("scheduled", "Scheduled"),
        ("invalid", "Invalid"),
        (
            "saveBeforeShare",
            "Please save your changes in order to share the preview.",
        ),
        (
            "futureDateError",
            "You must supply a future date to schedule.",
        ),
        (
            "saveAlert",
            "The changes you made will be lost if you navigate away from this page.",
        ),
        ("saved", "Saved"),
        ("cancel", "Cancel"),
        ("close", "Close"),
        ("action", "Action"),
        ("discardChanges", "Discard changes"),
        ("cheatin", "An error occurred. Please try again later."),
        (
            "notAllowedHeading",
            "You need a higher level of permission.",
        ),
        (
            "notAllowed",
            "Sorry, you are not allowed to customize this site.",
        ),
        ("previewIframeTitle", "Site Preview"),
        ("loginIframeTitle", "Session expired"),
        ("collapseSidebar", "Hide Controls"),
        ("expandSidebar", "Show Controls"),
        ("untitledBlogName", "(Untitled)"),
        (
            "unknownRequestFail",
            "Looks like something\u{2019}s gone wrong. Wait a couple seconds, and then try again.",
        ),
        ("themeDownloading", "Downloading your new theme\u{2026}"),
        (
            "themePreviewWait",
            "Setting up your live preview. This may take a bit.",
        ),
        ("revertingChanges", "Reverting unpublished changes\u{2026}"),
        (
            "trashConfirm",
            "Are you sure you want to discard your unpublished changes?",
        ),
        (
            "takenOverMessage",
            "%s has taken over and is currently customizing.",
        ),
        (
            "autosaveNotice",
            "There is a more recent autosave of your changes than the one you are previewing. <a href=\"%s\">Restore the autosave</a>",
        ),
        (
            "videoHeaderNotice",
            "This theme does not support video headers on this page. Navigate to the front page or another page that supports video headers.",
        ),
        ("allowedFiles", "Allowed Files"),
    ] {
        m.insert(k.into(), json!(v));
    }
    m.insert(
        "customCssError".into(),
        json!({
            "singular": "There is %d error which must be fixed before you can save.",
            "plural": "There are %d errors which must be fixed before you can save.",
        }),
    );
    m.insert(
        "pageOnFrontError".into(),
        json!("Homepage and posts page must be different."),
    );
    m.insert(
        "saveBlockedError".into(),
        json!({
            "singular": "Unable to save due to %s invalid setting.",
            "plural": "Unable to save due to %s invalid settings.",
        }),
    );
    m.insert(
        "scheduleDescription".into(),
        json!("Schedule your customization changes to publish (\"go live\") at a future date."),
    );
    m.insert("themePreviewUnavailable".into(), json!("Sorry, you cannot preview new themes when you have changes scheduled or saved as a draft. Please publish your changes, or wait until they publish to preview new themes."));
    m.insert(
        "themeInstallUnavailable".into(),
        json!(format!("You will not be able to install new themes from here yet since your install requires SFTP credentials. For now, please <a href=\"{theme_install}\">add themes in the admin</a>.")),
    );
    m.insert("publishSettings".into(), json!("Publish Settings"));
    m.insert("invalidDate".into(), json!("Invalid date."));
    m.insert("invalidValue".into(), json!("Invalid value."));
    m.insert(
        "blockThemeNotification".into(),
        json!(format!("Hurray! Your theme supports site editing with blocks. <a href=\"https://wprs.dev/\">Tell me more</a>. <button type=\"button\" data-action=\"{site_editor}\" class=\"button switch-to-editor\">Use Site Editor</button>")),
    );
    let l10n = Json::Object(m);
    admin.scripts.localize_raw(
        "customize-controls",
        "_wpCustomizeControlsL10n",
        &wp_json_hex_tag(&l10n),
    );
    Ok(())
}

fn localize_nav_menus(
    admin: &mut Admin,
    menus: &[NavMenuTerm],
    has_post_formats: bool,
) -> Result<()> {
    let all_menus: Vec<Json> = menus
        .iter()
        .map(|m| {
            json!({
                "term_id": m.term_id,
                "name": m.name,
                "slug": m.slug,
                "term_group": m.term_group,
                "term_taxonomy_id": m.term_taxonomy_id,
                "taxonomy": "nav_menu",
                "description": m.description,
                "parent": m.parent,
                "count": m.count,
                "filter": "raw",
            })
        })
        .collect();
    let mut item_types = vec![
        json!({"title": "Posts", "type_label": "Post", "type": "post_type", "object": "post"}),
        json!({"title": "Pages", "type_label": "Page", "type": "post_type", "object": "page"}),
        json!({"title": "Categories", "type_label": "Category", "type": "taxonomy", "object": "category"}),
        json!({"title": "Tags", "type_label": "Tag", "type": "taxonomy", "object": "post_tag"}),
    ];
    if has_post_formats {
        item_types.push(json!({"title": "Formats", "type_label": "Format", "type": "taxonomy", "object": "post_format"}));
    }
    let settings = json!({
        "allMenus": all_menus,
        "itemTypes": item_types,
        "l10n": {
            "untitled": "(no label)",
            "unnamed": "(unnamed)",
            "custom_label": "Custom Link",
            "page_label": "Page",
            "menuLocation": "(Currently set to: %s)",
            "locationsTitle": "Menu Locations",
            "locationsDescription": "Your theme can display menus in 0 locations.",
            "menuNameLabel": "Menu Name",
            "newMenuNameDescription": "If your theme has multiple menus, giving them clear names will help you manage them.",
            "itemAdded": "Menu item added",
            "itemDeleted": "Menu item deleted",
            "menuAdded": "Menu created",
            "menuDeleted": "Menu deleted",
            "movedUp": "Menu item moved up",
            "movedDown": "Menu item moved down",
            "movedLeft": "Menu item moved out of submenu",
            "movedRight": "Menu item is now a sub-item",
            "customizingMenus": "Customizing &#9656; Menus",
            "invalidTitleTpl": "%s (Invalid)",
            "pendingTitleTpl": "%s (Pending)",
            "itemsFound": "Number of items found: %d",
            "itemsFoundMore": "Additional items found: %d",
            "itemsLoadingMore": "Loading more results... please wait.",
            "reorderModeOn": "Reorder mode enabled",
            "reorderModeOff": "Reorder mode closed",
            "reorderLabelOn": "Reorder menu items",
            "reorderLabelOff": "Close reorder mode",
        },
        "settingTransport": "postMessage",
        "phpIntMax": i64::MAX,
        "defaultSettingValues": {
            "nav_menu": {"name": "", "description": "", "parent": 0, "auto_add": false},
            "nav_menu_item": {
                "object_id": 0,
                "object": "",
                "menu_item_parent": 0,
                "position": 0,
                "type": "custom",
                "title": "",
                "url": "",
                "target": "",
                "attr_title": "",
                "description": "",
                "classes": "",
                "xfn": "",
                "status": "publish",
                "nav_menu_term_id": 0,
                "_invalid": false,
            },
        },
        "locationSlugMappedToName": [],
    });
    admin.scripts.localize_raw(
        "customize-nav-menus",
        "_wpCustomizeNavMenusSettings",
        &wp_json_hex_tag(&settings),
    );
    // `customize-nav-menus` depends on `nav-menu`, whose wp_default_scripts localization is `menus`.
    let nav_menu_l10n = json!({
        "oneThemeLocationNoMenus": Json::Null,
        "moveUp": "Move up one",
        "moveDown": "Move down one",
        "moveToTop": "Move to the top",
        "moveUnder": "Move under %s",
        "moveOutFrom": "Move out from under %s",
        "under": "Under %s",
        "outFrom": "Out from under %s",
        "menuFocus": "Edit %1$s (%2$s, %3$d of %4$d)",
        "subMenuFocus": "Edit %1$s (%2$s, sub-item %3$d of %4$d under %5$s)",
        "subMenuMoreDepthFocus": "Edit %1$s (%2$s, sub-item %3$d of %4$d under %5$s, level %6$d)",
    });
    admin
        .scripts
        .localize_raw("nav-menu", "menus", &wp_json_hex_tag(&nav_menu_l10n));
    Ok(())
}

fn render_available_menu_items(
    ctx: &mut Ctx,
    admin: &mut Admin,
    has_post_formats: bool,
) -> Result<String> {
    let can_publish_pages = admin.can(ctx, "publish_pages")?;
    let can_publish_posts = admin.can(ctx, "publish_posts")?;
    let mut out = String::from(
        "\t\t\t\t<div id=\"available-menu-items\" class=\"accordion-container\">\n\t\t\t<div class=\"customize-section-title\">\n\t\t\t\t<button type=\"button\" class=\"customize-section-back\" tabindex=\"-1\">\n\t\t\t\t\t<span class=\"screen-reader-text\">\n\t\t\t\t\t\tBack\t\t\t\t\t</span>\n\t\t\t\t</button>\n\t\t\t\t<h3>\n\t\t\t\t\t<span class=\"customize-action\">\n\t\t\t\t\t\tCustomizing &#9656; Menus\t\t\t\t\t</span>\n\t\t\t\t\tAdd Menu Items\t\t\t\t</h3>\n\t\t\t</div>\n\t\t\t<div id=\"available-menu-items-search\" class=\"accordion-section cannot-expand\">\n\t\t\t\t<div class=\"accordion-section-title\">\n\t\t\t\t\t<label for=\"menu-items-search\">Search Menu Items</label>\n\t\t\t\t\t<input type=\"text\" id=\"menu-items-search\" aria-describedby=\"menu-items-search-desc\" />\n\t\t\t\t\t<p class=\"screen-reader-text\" id=\"menu-items-search-desc\">\n\t\t\t\t\t\tThe search results will be updated as you type.\t\t\t\t\t</p>\n\t\t\t\t\t<span class=\"spinner\"></span>\n\t\t\t\t\t<div class=\"search-icon\" aria-hidden=\"true\"></div>\n\t\t\t\t\t<button type=\"button\" class=\"clear-results\"><span class=\"screen-reader-text\">\n\t\t\t\t\t\tClear Results\t\t\t\t\t</span></button>\n\t\t\t\t</div>\n\t\t\t\t<ul class=\"accordion-section-content available-menu-items-list\" data-type=\"search\"></ul>\n\t\t\t</div>\n\t\t\t\t\t<div id=\"new-custom-menu-item\" class=\"accordion-section\">\n\t\t\t<h4 class=\"accordion-section-title\">\n\t\t\t\t<button type=\"button\" class=\"accordion-trigger\" aria-expanded=\"false\" aria-controls=\"new-custom-menu-item-content\">\n\t\t\t\t\tCustom Links\t\t\t\t\t<span class=\"toggle-indicator\" aria-hidden=\"true\"></span>\n\t\t\t\t</button>\n\t\t\t</h4>\n\t\t\t<div class=\"accordion-section-content customlinkdiv\" id=\"new-custom-menu-item-content\">\n\t\t\t\t<input type=\"hidden\" value=\"custom\" id=\"custom-menu-item-type\" name=\"menu-item[-1][menu-item-type]\" />\n\t\t\t\t<p id=\"menu-item-url-wrap\" class=\"wp-clearfix\">\n\t\t\t\t\t<label class=\"howto\" for=\"custom-menu-item-url\">URL</label>\n\t\t\t\t\t<input id=\"custom-menu-item-url\" name=\"menu-item[-1][menu-item-url]\" type=\"text\" class=\"code menu-item-textbox\" placeholder=\"https://\">\n\t\t\t\t\t<span id=\"custom-url-error\" class=\"error-message\" style=\"display: none;\">Please provide a valid link.</span>\n\t\t\t\t</p>\n\t\t\t\t<p id=\"menu-item-name-wrap\" class=\"wp-clearfix\">\n\t\t\t\t\t<label class=\"howto\" for=\"custom-menu-item-name\">Link Text</label>\n\t\t\t\t\t<input id=\"custom-menu-item-name\" name=\"menu-item[-1][menu-item-title]\" type=\"text\" class=\"regular-text menu-item-textbox\">\n\t\t\t\t\t<span id=\"custom-name-error\" class=\"error-message\" style=\"display: none;\">The link text cannot be empty.</span>\n\t\t\t\t</p>\n\t\t\t\t<p class=\"button-controls\">\n\t\t\t\t\t<span class=\"add-to-menu\">\n\t\t\t\t\t\t<input type=\"submit\" class=\"button submit-add-to-menu right\" value=\"Add to Menu\" name=\"add-custom-menu-item\" id=\"custom-menu-item-submit\">\n\t\t\t\t\t\t<span class=\"spinner\"></span>\n\t\t\t\t\t</span>\n\t\t\t\t</p>\n\t\t\t</div>\n\t\t</div>\n",
    );
    struct AvailableMenuSection {
        kind: &'static str,
        object: &'static str,
        title: &'static str,
        type_label: &'static str,
        add_label: Option<(&'static str, bool)>,
    }
    let mut sections = vec![
        AvailableMenuSection {
            kind: "post_type",
            object: "page",
            title: "Pages",
            type_label: "Page",
            add_label: Some(("Add Page", can_publish_pages)),
        },
        AvailableMenuSection {
            kind: "post_type",
            object: "post",
            title: "Posts",
            type_label: "Post",
            add_label: Some(("Add Post", can_publish_posts)),
        },
        AvailableMenuSection {
            kind: "taxonomy",
            object: "category",
            title: "Categories",
            type_label: "Category",
            add_label: None,
        },
        AvailableMenuSection {
            kind: "taxonomy",
            object: "post_tag",
            title: "Tags",
            type_label: "Tag",
            add_label: None,
        },
    ];
    if has_post_formats {
        sections.push(AvailableMenuSection {
            kind: "taxonomy",
            object: "post_format",
            title: "Formats",
            type_label: "Format",
            add_label: None,
        });
    }
    for AvailableMenuSection {
        kind,
        object,
        title,
        type_label,
        add_label,
    } in sections
    {
        let id = format!("available-menu-items-{kind}-{object}");
        out.push_str(&format!(
            "\t\t\t\t<div id=\"{id}\" class=\"accordion-section\">\n\t\t\t<h4 class=\"accordion-section-title\">\n\t\t\t\t<button type=\"button\" class=\"accordion-trigger\" aria-expanded=\"false\" aria-controls=\"{id}-content\">\n\t\t\t\t\t{title}\t\t\t\t\t<span class=\"spinner\"></span>\n\t\t\t\t\t<span class=\"no-items\">No items</span>\n\t\t\t\t\t<span class=\"toggle-indicator\" aria-hidden=\"true\"></span>\n\t\t\t\t</button>\n\t\t\t</h4>\n\t\t\t<div class=\"accordion-section-content\" id=\"{id}-content\">\n"
        ));
        if let Some((label, true)) = add_label {
            out.push_str(&format!(
                "\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t<div class=\"new-content-item-wrapper\">\n\t\t\t\t\t\t\t<label for=\"create-item-input-{object}\">{label}</label>\n\t\t\t\t\t\t\t<div class=\"new-content-item\">\n\t\t\t\t\t\t\t\t<input type=\"text\" id=\"create-item-input-{object}\" class=\"create-item-input form-required\">\n\t\t\t\t\t\t\t\t<button type=\"button\" class=\"button add-content\">Add</button>\n\t\t\t\t\t\t\t</div>\n\t\t\t\t\t\t\t<span id=\"create-input-{object}-error\" class=\"create-item-error error-message\" style=\"display: none;\">Please enter an item title</span>\n\n\t\t\t\t\t\t</div>\n\t\t\t\t\t\t\t\t\t\t\t\t\t"
            ));
        } else {
            out.push_str("\t\t\t\t\t\t\t\t");
        }
        out.push_str(&format!(
            "<ul class=\"available-menu-items-list\" data-type=\"{kind}\" data-object=\"{object}\" data-type_label=\"{type_label}\"></ul>\n\t\t\t</div>\n\t\t</div>\n"
        ));
    }
    out.push_str("\t\t\t\t</div><!-- #available-menu-items -->\n");
    Ok(out)
}

fn validate_same_host_redirect(ctx: &mut Ctx, raw: &str, fallback: &str) -> Result<String> {
    let cleaned = esc_url_raw_string(ctx, raw.as_bytes().to_vec())?;
    if cleaned.is_empty() {
        return Ok(fallback.to_string());
    }
    // Browsers read a backslash as a slash, so `/\host` leaves the site.
    if cleaned.contains('\\') {
        return Ok(fallback.to_string());
    }
    let home = lossy(&login::home_url(ctx, "/")?);
    let home_host = extract_host(&home);
    if cleaned.starts_with('/') && !cleaned.starts_with("//") {
        return Ok(cleaned);
    }
    if let Some(h) = extract_host(&cleaned)
        && Some(h) == home_host
    {
        return Ok(cleaned);
    }
    Ok(fallback.to_string())
}

fn extract_host(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    // With userinfo the text before the first colon is not the host.
    if authority.contains('@') {
        return None;
    }
    let host = authority.split(':').next()?;
    Some(host.to_ascii_lowercase())
}

/// WP_Customize_Manager::get_changeset_posts() for the restore prompt.
fn latest_auto_draft_uuid(ctx: &mut Ctx, user_id: u64) -> Result<Option<String>> {
    let p = ctx.table_prefix();
    let rows = ctx
        .query_rows(&format!(
            "SELECT changeset.post_name FROM {p}posts AS changeset \
             WHERE changeset.post_type = 'customize_changeset' \
               AND changeset.post_status = 'auto-draft' AND changeset.post_author = {user_id} \
               AND NOT EXISTS (SELECT 1 FROM {p}postmeta AS meta \
                 WHERE meta.post_id = changeset.ID AND meta.meta_key = '_customize_restore_dismissed') \
             ORDER BY changeset.post_date DESC LIMIT 1"
        ))
        .map_err(|e| e.to_string())?;
    Ok(rows.first().map(|row| row_string(row, "post_name")))
}

fn serve(ctx: &mut Ctx, pagenow: &'static str, query: &str) -> Result<Response> {
    for hook in [
        "customize_loaded_components",
        "customize_register",
        "customize_controls_init",
        "customize_controls_enqueue_scripts",
        "customize_controls_print_styles",
        "customize_controls_print_scripts",
        "customize_controls_head",
        "customize_controls_print_footer_scripts",
        "customize_changeset_branching",
        "customize_allowed_urls",
        "customize_refresh_nonces",
        "customize_previewable_devices",
        "wp_code_editor_settings",
        "wp_enqueue_code_editor",
    ] {
        require_unhooked(ctx, hook)?;
    }

    let mut admin = Admin::new(ctx, pagenow)?;

    // 1. Permission check (WP_Customize_Manager::setup_theme & customize.php).
    if !admin.can(ctx, "customize")? {
        return screens::die(
            ctx,
            &admin,
            "<h1>You need a higher level of permission.</h1><p>Sorry, you are not allowed to customize this site.</p>",
            None,
            403,
        );
    }

    let request = Request::from(ctx, query);

    // 2. Changeset UUID validation.
    let provided_uuid = request.string("changeset_uuid");
    if let Some(ref u) = provided_uuid
        && !wp_is_uuid(u)
    {
        return screens::die(ctx, &admin, "Invalid changeset UUID", None, 500);
    }
    let changeset_uuid = match provided_uuid {
        Some(u) => u,
        None => wp_generate_uuid4(),
    };

    // 3. Theme resolution (active or previewed via ?theme= / ?customize_theme=).
    let original_stylesheet = lossy(&option_bytes(ctx, "stylesheet")?);
    let requested_theme = request
        .non_empty("customize_theme")
        .or_else(|| request.non_empty("theme"));
    let (stylesheet, theme_name, theme_is_block) = if let Some(req_slug) = requested_theme {
        if req_slug != original_stylesheet {
            if !admin.can(ctx, "switch_themes")? {
                return screens::die(
                    ctx,
                    &admin,
                    "Sorry, you are not allowed to edit theme options on this site.",
                    None,
                    500,
                );
            }
            let Some(found) = themes::named_theme(ctx, req_slug.as_bytes())? else {
                let escaped = esc_html(ctx, req_slug.as_bytes())?;
                return screens::die(
                    ctx,
                    &admin,
                    &format!("The theme directory \"{escaped}\" does not exist."),
                    None,
                    500,
                );
            };
            let data = themes::theme_data(ctx, found)?;
            let is_block = !INSTALLED_CLASSIC_THEMES
                .get()
                .is_some_and(|v| v.iter().any(|s| s == data.theme.stylesheet));
            (data.theme.stylesheet.to_string(), data.name, is_block)
        } else {
            active_theme_info(ctx, &original_stylesheet)?
        }
    } else {
        active_theme_info(ctx, &original_stylesheet)?
    };

    let _ = theme_is_block;

    // 4. Look up existing customize_changeset post by UUID (post_name).
    let p = ctx.table_prefix();
    let esc_uuid = sql_escape(&changeset_uuid);
    let cs_rows = ctx
        .query_rows(&format!(
            "SELECT ID, post_status, post_date, post_date_gmt FROM {p}posts WHERE post_type = 'customize_changeset' AND post_name = '{esc_uuid}' LIMIT 1"
        ))
        .map_err(|e| e.to_string())?;
    let mut changeset_status = String::new();
    let mut changeset_date = None;
    if let Some(row) = cs_rows.first() {
        let id = row_i64(row, "ID");
        let status = row_string(row, "post_status");
        let date = row_string(row, "post_date");
        // WP_Customize_Manager::establish_loaded_changeset() calls set_changeset_lock()
        // at after_setup_theme, before customize.php checks publish/trash status.
        set_changeset_lock(ctx, id, admin.user_id)?;
        if matches!(status.as_str(), "publish" | "trash") {
            let clean_url = remove_changeset_uuid_arg(ctx)?;
            return screens::die(
                ctx,
                &admin,
                &format!(
                    "<h1>An error occurred while saving your changeset.</h1><p>Please try again or start a new changeset. This changeset cannot be further modified.</p><p><a href=\"{clean_url}\">Customize New Changes</a></p>"
                ),
                None,
                403,
            );
        }
        changeset_status = status;
        changeset_date = Some(date);
    }

    // 5. Preview URL, Return URL, Autofocus.
    let home = lossy(&login::home_url(ctx, "/")?);
    let preview_url = match request.non_empty("url") {
        Some(u) => validate_same_host_redirect(ctx, &u, &home)?,
        None => home.clone(),
    };
    let return_url = match request.non_empty("return") {
        Some(r) => {
            let validated = validate_same_host_redirect(ctx, &r, "")?;
            if validated.is_empty() {
                preview_url.clone()
            } else {
                validated
            }
        }
        None => preview_url.clone(),
    };
    let autofocus = request.autofocus(ctx)?;

    // 6. Build WP_Customize_Manager and register controls + nav menus.
    let mut manager = CustomizeManager {
        stylesheet,
        original_stylesheet,
        theme_name,
        theme_compatible_wp: true,
        theme_compatible_php: true,
        changeset_uuid,
        changeset_status,
        changeset_date,
        changeset_lock_user: None,
        branching: false,
        autosaved: false,
        preview_url,
        return_url,
        autofocus,
        panels: Vec::new(),
        sections: Vec::new(),
        settings: Vec::new(),
        controls: Vec::new(),
        panel_count: 0,
        section_count: 0,
        control_count: 0,
        nav_menus: Vec::new(),
    };
    manager.register_controls(ctx, &mut admin)?;
    manager.register_nav_menus(ctx)?;
    manager.prepare_controls();

    // 7. User settings cookie & script/style enqueues.
    page::wp_user_settings(ctx, &mut admin)?;
    let scheme_name = page::set_colors_style(ctx, &mut admin)?;
    page::localize(ctx, &mut admin)?;
    localize_customize_controls(ctx, &mut admin)?;
    let has_post_formats = manager.stylesheet == "twentytwentyfive";
    localize_nav_menus(&mut admin, &manager.nav_menus, has_post_formats)?;

    admin.enqueue_script("heartbeat")?;
    admin.enqueue_script("customize-controls")?;
    admin.enqueue_style("customize-controls")?;

    // WP_Customize_Nav_Menus::enqueue_scripts()
    admin.enqueue_style("customize-nav-menus")?;
    admin.enqueue_script("customize-nav-menus")?;

    // WP_Customize_Code_Editor_Control::enqueue() (custom_css)
    let syntax_highlighting = !matches!(
        page::user_option(ctx, admin.user_id, "syntax_highlighting")?,
        Value::String(ref s) if s == b"false"
    );
    if syntax_highlighting {
        enqueue_css_code_editor(ctx, &mut admin)?;
    }

    // WP_Customize_Site_Icon_Control::enqueue() -> WP_Customize_Cropped_Image_Control::enqueue()
    // enqueues customize-views before parent WP_Customize_Media_Control::enqueue() calls wp_enqueue_media().
    admin.enqueue_script("customize-views")?;
    super::media_enqueue::wp_enqueue_media(ctx, &mut admin, None)?;

    // WP_Customize_Manager::enqueue_control_scripts() -> updates
    let show_updates = admin.can(ctx, "install_themes")?
        || admin.can(ctx, "update_themes")?
        || admin.can(ctx, "delete_themes")?;
    if show_updates {
        admin.enqueue_script("updates")?;
        themes::update_localizations(ctx, &mut admin)?;
    }

    // 8. Render HTML document.
    let charset = lossy(&option_bytes(ctx, "blog_charset")?);
    let ajaxurl = wp_json_hex_tag(&json!(lossy(&login::admin_url(
        ctx,
        "admin-ajax.php",
        "relative"
    )?)));
    let mut out = String::new();
    out.push_str("<!DOCTYPE html>\n<html class=\"\"\n\tlang=\"en-US\">\n<head>\n");
    out.push_str(&format!(
        "<meta http-equiv=\"Content-Type\" content=\"text/html; charset={charset}\" />\n"
    ));
    let doc_title = if manager.is_theme_active() {
        "Customize: Loading&hellip;"
    } else {
        "Live Preview: Loading&hellip;"
    };
    out.push_str(&format!("\t<title>{doc_title}</title>\n\n"));
    out.push_str(&format!(
        "<script>\nvar ajaxurl = {ajaxurl},\n\tpagenow = 'customize';\n</script>\n\n"
    ));

    // customize_controls_print_styles: print_admin_styles (20) + wp_site_icon
    let concat_settings =
        wprs_scripts::script_concat_settings(ctx, true).map_err(|e| e.to_string())?;
    let mut head_buf = Vec::new();
    wprs_scripts::print_admin_styles(ctx, &mut admin.styles, &concat_settings, &mut head_buf)
        .map_err(|e| e.to_string())?;
    // wp_site_icon(): in the customizer, serves default /favicon.ico when no site_icon option is set.
    let site_icon_opt = option_bytes(ctx, "site_icon")?;
    if site_icon_opt.is_empty() || site_icon_opt == b"0" {
        head_buf
            .extend_from_slice(b"<link rel=\"icon\" href=\"/favicon.ico\" sizes=\"32x32\" />\n");
    }
    // customize_controls_print_scripts: print_head_scripts (20)
    wprs_scripts::wp_print_head_scripts(ctx, &mut admin.scripts, &concat_settings, &mut head_buf)
        .map_err(|e| e.to_string())?;
    out.push_str(&lossy(&head_buf));
    // customize_controls_head: wp_admin_viewport_meta()
    out.push_str("\t<meta name=\"viewport\" content=\"width=device-width,initial-scale=1.0\">\n");
    out.push_str("</head>\n");

    let mut body_class = String::from("wp-core-ui wp-customizer js");
    if ctx.theme_state().mobile {
        body_class.push_str(" mobile");
    }
    body_class.push_str(" locale-en-us");
    let color_class = sanitize_html_class(ctx, scheme_name.as_bytes(), "modern")?;
    body_class.push_str(&format!(" admin-color-{color_class}"));
    body_class.push_str(" wp-embed-responsive");

    let save_text = if manager.is_theme_active() {
        "Publish"
    } else {
        "Activate &amp; Publish"
    };
    let close_href = esc_url(ctx, manager.return_url.as_bytes())?;
    let blogname_raw = option_bytes(ctx, "blogname")?;
    let blogname_display = esc_html(ctx, &blogname_raw)?;

    out.push_str(&format!(
        "<body class=\"{}\">\n",
        esc_attr(ctx, body_class.as_bytes())?
    ));
    out.push_str("<div class=\"wp-full-overlay expanded\">\n\t<form id=\"customize-controls\" class=\"wrap wp-full-overlay-sidebar\">\n\t\t<div id=\"customize-header-actions\" class=\"wp-full-overlay-header\">\n\t\t\t");
    if manager.theme_compatible_wp && manager.theme_compatible_php {
        out.push_str(&format!(
            "\t\t\t\t\t\t\t\t<div id=\"customize-save-button-wrapper\" class=\"customize-save-button-wrapper\" >\n\t\t\t\t\t<input type=\"submit\" name=\"save\" id=\"save\" class=\"button button-primary button-compact save\" value=\"{save_text}\"  />\t\t\t\t\t<button id=\"publish-settings\" class=\"publish-settings button-primary button-compact button dashicons dashicons-admin-generic\" aria-label=\"Publish Settings\" aria-expanded=\"false\" disabled></button>\n\t\t\t\t</div>\n\t\t\t"
        ));
    }
    out.push_str(&format!(
        "\t\t\t<span class=\"spinner\"></span>\n\t\t\t<button type=\"button\" class=\"customize-controls-preview-toggle\">\n\t\t\t\t<span class=\"controls\">Customize</span>\n\t\t\t\t<span class=\"preview\">Preview</span>\n\t\t\t</button>\n\t\t\t<a class=\"customize-controls-close\" href=\"{close_href}\">\n\t\t\t\t<span class=\"screen-reader-text\">\n\t\t\t\t\tClose the Customizer and go back to the previous page\t\t\t\t</span>\n\t\t\t</a>\n\t\t</div>\n\n\t\t<div id=\"customize-sidebar-outer-content\">\n\t\t\t<div id=\"customize-outer-theme-controls\">\n\t\t\t\t<ul class=\"customize-outer-pane-parent\"></ul>\n\t\t\t</div>\n\t\t</div>\n\n\t\t<div id=\"widgets-right\" class=\"wp-clearfix\"><!-- For Widget Customizer, many widgets try to look for instances under div#widgets-right, so we have to add that ID to a container div in the Customizer for compat -->\n\t\t\t<div id=\"customize-notifications-area\" class=\"customize-control-notifications-container\">\n\t\t\t\t<ul></ul>\n\t\t\t</div>\n\t\t\t<div class=\"wp-full-overlay-sidebar-content\" tabindex=\"-1\">\n\t\t\t\t<div id=\"customize-info\" class=\"accordion-section customize-info\" data-block-theme=\"1\">\n\t\t\t\t\t<div class=\"accordion-section-title\">\n\t\t\t\t\t\t<h2 class=\"preview-notice\">\n\t\t\t\t\t\tYou are customizing <strong class=\"panel-title site-title\">{blogname_display}</strong>\t\t\t\t\t\t</h2>\n\t\t\t\t\t\t<button type=\"button\" class=\"customize-help-toggle dashicons dashicons-editor-help\" aria-expanded=\"false\"><span class=\"screen-reader-text\">\n\t\t\t\t\t\t\tHelp\t\t\t\t\t\t</span></button>\n\t\t\t\t\t</div>\n\t\t\t\t\t<div class=\"customize-panel-description\">\n\t\t\t\t\t\t<p>\n\t\t\t\t\t\t\tThe Customizer allows you to preview changes to your site before publishing them. You can navigate to different pages on your site within the preview. Edit shortcuts are shown for some editable elements. The Customizer is intended for use with non-block themes.\t\t\t\t\t\t</p>\n\t\t\t\t\t\t<p>\n\t\t\t\t\t\t\t<a href=\"https://wprs.dev/\">Documentation on Customizer</a>\t\t\t\t\t\t</p>\n\t\t\t\t\t</div>\n\t\t\t\t</div>\n\n\t\t\t\t<div id=\"customize-theme-controls\">\n\t\t\t\t\t<ul class=\"customize-pane-parent\"></ul>\n\t\t\t\t</div>\n\t\t\t</div>\n\t\t</div>\n\n\t\t<div id=\"customize-footer-actions\" class=\"wp-full-overlay-footer\">\n\t\t\t<button type=\"button\" class=\"collapse-sidebar button\" aria-expanded=\"true\" aria-label=\"Hide Controls\">\n\t\t\t\t<span class=\"collapse-sidebar-arrow\" aria-hidden=\"true\"></span>\n\t\t\t\t<span class=\"collapse-sidebar-label\">Hide Controls</span>\n\t\t\t</button>\n\t\t\t\t\t\t\t\t\t<div class=\"devices-wrapper\" role=\"group\" aria-label=\"Responsive Views\">\n\t\t\t\t<div class=\"devices\">\n\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t<button type=\"button\" class=\"preview-desktop active\" aria-pressed=\"1\" data-device=\"desktop\">\n\t\t\t\t\t\t\t<span class=\"devices__preview-label\">Desktop</span>\n\t\t\t\t\t\t</button>\n\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t<button type=\"button\" class=\"preview-tablet\" aria-pressed=\"\" data-device=\"tablet\">\n\t\t\t\t\t\t\t<span class=\"devices__preview-label\">Tablet</span>\n\t\t\t\t\t\t</button>\n\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t<button type=\"button\" class=\"preview-mobile\" aria-pressed=\"\" data-device=\"mobile\">\n\t\t\t\t\t\t\t<span class=\"devices__preview-label\">Mobile</span>\n\t\t\t\t\t\t</button>\n\t\t\t\t\t\t\t\t\t</div>\n\t\t\t</div>\n\t\t\t\t\t</div>\n\t</form>\n\t<div id=\"customize-preview\" class=\"wp-full-overlay-main\"></div>\n\t"
    ));

    // customize_controls_print_footer_scripts:
    // 1. Panel, section, control, and nav-menu JS templates.
    let update_core_raw = login::admin_url(ctx, "update-core.php", "admin")?;
    let update_core_url = esc_url(ctx, &update_core_raw)?;
    let locked_allow = if manager.branching {
        "{{ data.lockUser.name }} is already customizing this changeset. Do you want to take over?"
    } else {
        "{{ data.lockUser.name }} is already customizing this site. Do you want to take over?"
    };
    let locked = if manager.branching {
        "{{ data.lockUser.name }} is already customizing this changeset. Please wait until they are done to try customizing. Your latest changes have been autosaved."
    } else {
        "{{ data.lockUser.name }} is already customizing this site. Please wait until they are done to try customizing. Your latest changes have been autosaved."
    };
    let theme_action_label = if manager.is_theme_active() {
        "Active theme"
    } else {
        "Previewing theme"
    };
    let screen_option_nonce = nonce(ctx, "screen-options-nonce")?;
    let date_fields = render_date_time_fields(&option_bytes(ctx, "date_format")?)?;
    let timezone_info = WpCustomizeDateTimeControl::get_timezone_info(ctx)?;
    let timezone_description = timezone_info
        .get_bytes(b"description")
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    out.push_str(
        &CUSTOMIZE_TEMPLATES
            .replace("{UPDATE_CORE_URL}", &update_core_url)
            .replace("{THEME_ACTION_LABEL}", theme_action_label)
            .replace("{LOCKED_ALLOW_OVERRIDE}", locked_allow)
            .replace("{LOCKED}", locked)
            .replace("{SCREEN_OPTION_NONCE}", &screen_option_nonce)
            .replace("{DATE_TIME_FIELDS}", &date_fields)
            .replace("{DATE_TIME_TIMEZONE}", &lossy(&timezone_description)),
    );

    // 2. #available-menu-items markup (WP_Customize_Nav_Menus::available_items_template)
    out.push_str(&render_available_menu_items(
        ctx,
        &mut admin,
        has_post_formats,
    )?);

    // 3. wp_print_admin_notice_templates() (only the two notice templates, not update-row templates)
    if admin.can(ctx, "install_themes")? || admin.can(ctx, "update_themes")? {
        let notices_only = UPDATE_NOTICES_TEMPLATE
            .split("\t<script id=\"tmpl-item-update-row\"")
            .next()
            .unwrap_or(UPDATE_NOTICES_TEMPLATE);
        out.push_str(notices_only);
    }

    // 4. tmpl-customize-themes-details-view (WP_Customize_Themes_Section::render_template)
    out.push_str(&THEMES_DETAILS_TEMPLATE.replace("{UPDATE_CORE_URL}", &update_core_url));

    // 5. _wp_footer_scripts()
    let mut footer_buf = Vec::new();
    wprs_scripts::print_late_styles(ctx, &mut admin.styles, &concat_settings, &mut footer_buf)
        .map_err(|e| e.to_string())?;
    wprs_scripts::print_footer_scripts(ctx, &mut admin.scripts, &concat_settings, &mut footer_buf)
        .map_err(|e| e.to_string())?;
    out.push_str(&lossy(&footer_buf));

    // 6. wp_print_media_templates()
    out.push_str(&super::media_enqueue::print_media_templates(ctx, false)?);

    // 7. WP_Customize_Manager::customize_pane_settings()
    out.push_str(&manager.render_pane_settings(ctx, &mut admin)?);

    out.push_str("</div>\n</body>\n</html>\n");

    let headers = page::response_headers(ctx, &admin)?;
    Ok(Response {
        status: 200,
        headers,
        body: out.into_bytes(),
    })
}

pub fn set_changeset_lock(ctx: &mut Ctx, post_id: i64, user_id: u64) -> Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let lock_val = format!("{now}:{user_id}");
    let p = ctx.table_prefix();
    let existing = ctx
        .query_rows(&format!(
            "SELECT meta_id FROM {p}postmeta WHERE post_id = {post_id} AND meta_key = '_edit_lock' ORDER BY meta_id ASC LIMIT 1"
        ))
        .map_err(|e| e.to_string())?;
    let esc_lock = sql_escape(&lock_val);
    if let Some(row) = existing.first() {
        let meta_id = row_i64(row, "meta_id");
        ctx.database
            .execute(
                &mut ctx.connection,
                &format!(
                    "UPDATE {p}postmeta SET meta_value = '{esc_lock}' WHERE meta_id = {meta_id}"
                ),
            )
            .map_err(|e| e.to_string())?;
    } else {
        ctx.database
            .execute(
                &mut ctx.connection,
                &format!("INSERT INTO {p}postmeta (post_id, meta_key, meta_value) VALUES ({post_id}, '_edit_lock', '{esc_lock}')"),
            )
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn active_theme_info(ctx: &mut Ctx, stylesheet: &str) -> Result<(String, String, bool)> {
    let Some(found) = themes::named_theme(ctx, stylesheet.as_bytes())? else {
        return Err(format!("active theme {stylesheet} not found"));
    };
    let data = themes::theme_data(ctx, found)?;
    let is_block = !INSTALLED_CLASSIC_THEMES
        .get()
        .is_some_and(|v| v.iter().any(|s| s == data.theme.stylesheet));
    Ok((data.theme.stylesheet.to_string(), data.name, is_block))
}

fn remove_changeset_uuid_arg(ctx: &mut Ctx) -> Result<String> {
    let uri = ctx.request_uri.clone();
    let cleaned = wprs_formatting::query_arg::add_query_arg(
        ctx,
        &[(b"changeset_uuid".to_vec(), Value::Bool(false))],
        &uri,
    )
    .map_err(|e| e.to_string())?;
    esc_url(ctx, &cleaned)
}

pub fn row_i64(row: &Row, col: &str) -> i64 {
    row.iter()
        .find(|(k, _)| k == col)
        .and_then(|(_, v)| v.as_deref())
        .and_then(|v| std::str::from_utf8(v).ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

pub fn row_string(row: &Row, col: &str) -> String {
    row.iter()
        .find(|(k, _)| k == col)
        .and_then(|(_, v)| v.as_deref())
        .map(lossy)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::extract_host;

    #[test]
    fn extract_host_refuses_userinfo() {
        assert_eq!(
            extract_host("https://Example.test:8080/a"),
            Some("example.test".to_string())
        );
        assert_eq!(extract_host("http://example.test:x@evil.test/"), None);
        assert_eq!(extract_host("http://example.test@evil.test/"), None);
    }
}
