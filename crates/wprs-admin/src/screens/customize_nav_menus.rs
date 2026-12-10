//! Direct ports of:
//! - `wp-includes/customize/class-wp-customize-nav-menu-setting.php` (`WP_Customize_Nav_Menu_Setting`)
//! - `wp-includes/customize/class-wp-customize-nav-menu-item-setting.php` (`WP_Customize_Nav_Menu_Item_Setting`)

#![allow(dead_code)]

use super::nav_menu_api::{wp_delete_nav_menu, wp_get_nav_menu_object, wp_update_nav_menu_object};
use crate::Ctx;
use wprs_hooks::apply_filters;
use wprs_model::taxonomy_api::TaxonomyRegistry;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::QueryContext as _;

type Result<T> = std::result::Result<T, String>;

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn bytes(b: &[u8]) -> Value {
    Value::String(b.to_vec())
}

fn put(arr: &mut PhpArray, k: &str, v: Value) {
    arr.insert(key(k), v);
}

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn prop_str(v: &Value, name: &str) -> String {
    match v {
        Value::Object { properties, .. } | Value::Array(properties) => properties
            .get_bytes(name.as_bytes())
            .map(|x| lossy(&x.to_string_bytes()))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn prop_i64(v: &Value, name: &str) -> i64 {
    match v {
        Value::Object { properties, .. } | Value::Array(properties) => properties
            .get_bytes(name.as_bytes())
            .map_or(0, Value::to_int),
        _ => 0,
    }
}

fn wp_error(code: &str, message: &str) -> Value {
    let mut errors = PhpArray::new();
    let mut msgs = PhpArray::new();
    msgs.insert(Key::Int(0), text(message));
    put(&mut errors, code, Value::Array(msgs));
    let mut props = PhpArray::new();
    put(&mut props, "errors", Value::Array(errors));
    put(&mut props, "error_data", Value::Array(PhpArray::new()));
    Value::Object {
        class: "WP_Error".into(),
        properties: props,
    }
}

fn is_wp_error(v: &Value) -> bool {
    matches!(v, Value::Object { class, .. } if class == "WP_Error")
}

fn wp_error_code(v: &Value) -> Option<String> {
    if let Value::Object { class, properties } = v
        && class == "WP_Error"
        && let Some(Value::Array(errs)) = properties.get_bytes(b"errors")
        && let Some((k, _)) = errs.iter().next()
    {
        return Some(match k {
            Key::String(b) => lossy(b),
            Key::Int(n) => n.to_string(),
        });
    }
    None
}

fn parse_bracket_id(id: &str, prefix: &str) -> Option<i64> {
    let rest = id
        .strip_prefix(prefix)?
        .strip_prefix('[')?
        .strip_suffix(']')?;
    if rest.is_empty() {
        return None;
    }
    let bytes = rest.as_bytes();
    let digits = if bytes[0] == b'-' { &bytes[1..] } else { bytes };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    rest.parse::<i64>().ok()
}

fn sanitize_slug(ctx: &mut Ctx, name: &str) -> String {
    let s = wprs_formatting::slug::sanitize_title::<_, std::convert::Infallible>(
        ctx,
        name.as_bytes(),
        b"",
    )
    .unwrap_or_default();
    lossy(&s)
}

// ============================================================================
// 1. WP_Customize_Nav_Menu_Setting
// ============================================================================

/// `wp-includes/customize/class-wp-customize-nav-menu-setting.php`.
#[derive(Clone, Debug)]
pub struct WpCustomizeNavMenuSetting {
    pub id: String,
    pub term_id: i64,
    pub previous_term_id: Option<i64>,
    pub is_previewed: bool,
    pub original_value: Option<Value>,
    pub post_value: Option<Value>,
    pub is_updated: bool,
    pub update_status: Option<String>,
    pub update_error: Option<Value>,
    pub current_menus_sort_orderby: String,
    pub widget_nav_menu_updates: PhpArray,
}

impl WpCustomizeNavMenuSetting {
    pub const TAXONOMY: &'static str = "nav_menu";
    pub const TYPE: &'static str = "nav_menu";

    /// `WP_Customize_Nav_Menu_Setting::__construct( $manager, $id, $args )`.
    pub fn new(id: &str) -> Result<Self> {
        let Some(term_id) = parse_bracket_id(id, "nav_menu") else {
            return Err(format!("Illegal widget setting ID: {id}"));
        };
        Ok(Self {
            id: id.to_string(),
            term_id,
            previous_term_id: None,
            is_previewed: false,
            original_value: None,
            post_value: None,
            is_updated: false,
            update_status: None,
            update_error: None,
            current_menus_sort_orderby: "name".to_string(),
            widget_nav_menu_updates: PhpArray::new(),
        })
    }

    pub fn default_value() -> PhpArray {
        let mut d = PhpArray::new();
        put(&mut d, "name", text(""));
        put(&mut d, "description", text(""));
        put(&mut d, "parent", Value::Int(0));
        put(&mut d, "auto_add", Value::Bool(false));
        d
    }

    /// `WP_Customize_Nav_Menu_Setting::value()`.
    pub fn value(&self, ctx: &mut Ctx) -> Result<Value> {
        if self.is_previewed {
            if let Some(pv) = &self.post_value {
                return Ok(pv.clone());
            }
            return Ok(self
                .original_value
                .clone()
                .unwrap_or_else(|| Value::Array(Self::default_value())));
        }
        if self.term_id > 0 {
            let term = wp_get_nav_menu_object(ctx, &Value::Int(self.term_id))?;
            if term.to_bool() {
                let mut val = PhpArray::new();
                put(&mut val, "name", text(&prop_str(&term, "name")));
                put(
                    &mut val,
                    "description",
                    text(&prop_str(&term, "description")),
                );
                put(&mut val, "parent", Value::Int(prop_i64(&term, "parent")));
                let opt =
                    wprs_options::get(ctx, "nav_menu_options", Some(Value::Array(PhpArray::new())))
                        .map_err(|e| format!("{e:?}"))?;
                let auto_add = match opt {
                    Value::Array(a) => match a.get_bytes(b"auto_add") {
                        Some(Value::Array(ids)) => {
                            ids.iter().any(|(_, v)| *v == Value::Int(self.term_id))
                        }
                        _ => false,
                    },
                    _ => false,
                };
                put(&mut val, "auto_add", Value::Bool(auto_add));
                return Ok(Value::Array(val));
            }
        }
        Ok(Value::Array(Self::default_value()))
    }

    /// `WP_Customize_Nav_Menu_Setting::preview()`.
    pub fn preview(&mut self, ctx: &mut Ctx) -> Result<bool> {
        if self.is_previewed {
            return Ok(false);
        }
        let is_placeholder = self.term_id < 0;
        let is_dirty = self.post_value.is_some();
        if !is_placeholder && !is_dirty {
            return Ok(false);
        }
        self.original_value = Some(self.value(ctx)?);
        self.is_previewed = true;
        Ok(true)
    }

    /// `WP_Customize_Nav_Menu_Setting::filter_wp_get_nav_menus( $menus, $args )`.
    pub fn filter_wp_get_nav_menus(
        &self,
        ctx: &mut Ctx,
        menus: &PhpArray,
        args: &PhpArray,
    ) -> Result<PhpArray> {
        let setting_val = self.value(ctx)?;
        let is_delete = setting_val == Value::Bool(false);
        let mut list: Vec<Value> = menus.iter().map(|(_, v)| v.clone()).collect();
        let idx = list.iter().position(|m| {
            let tid = prop_i64(m, "term_id");
            tid == self.term_id || self.previous_term_id.is_some_and(|p| p == tid)
        });

        if is_delete {
            if let Some(i) = idx {
                list.remove(i);
            }
        } else if let Value::Array(sv) = &setting_val {
            let menu_obj = self.build_preview_menu_object(ctx, sv);
            if let Some(i) = idx {
                list[i] = menu_obj;
            } else {
                list.push(menu_obj);
            }
        }

        if !is_delete && let Some(ob_val) = args.get_bytes(b"orderby") {
            let ob = lossy(&ob_val.to_string_bytes());
            if !ob.is_empty() {
                list.sort_by_key(|a| prop_str(a, &ob));
            }
        }

        let mut out = PhpArray::new();
        for (i, m) in list.into_iter().enumerate() {
            out.insert(Key::Int(i as i64), m);
        }
        Ok(out)
    }

    /// `WP_Customize_Nav_Menu_Setting::_sort_menus_by_orderby( $menu1, $menu2 )`.
    pub fn sort_menus_by_orderby(&self, menu1: &Value, menu2: &Value) -> i64 {
        let k = &self.current_menus_sort_orderby;
        match prop_str(menu1, k).cmp(&prop_str(menu2, k)) {
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Greater => 1,
        }
    }

    fn build_preview_menu_object(&self, ctx: &mut Ctx, sv: &PhpArray) -> Value {
        let name = sv
            .get_bytes(b"name")
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_default();
        let mut props = PhpArray::new();
        put(&mut props, "term_id", Value::Int(self.term_id));
        put(&mut props, "term_taxonomy_id", Value::Int(self.term_id));
        put(&mut props, "slug", text(&sanitize_slug(ctx, &name)));
        put(&mut props, "count", Value::Int(0));
        put(&mut props, "term_group", Value::Int(0));
        put(&mut props, "taxonomy", text(Self::TAXONOMY));
        put(&mut props, "filter", text("raw"));
        for (k, v) in sv.iter() {
            props.insert(k.clone(), v.clone());
        }
        Value::Object {
            class: "stdClass".into(),
            properties: props,
        }
    }

    /// `WP_Customize_Nav_Menu_Setting::filter_wp_get_nav_menu_object( $menu_obj, $menu_id )`.
    pub fn filter_wp_get_nav_menu_object(
        &self,
        ctx: &mut Ctx,
        menu_obj: Value,
        menu_id: &Value,
    ) -> Result<Value> {
        let Value::Int(mid) = menu_id else {
            return Ok(menu_obj);
        };
        if *mid != self.term_id {
            return Ok(menu_obj);
        }
        let setting_val = self.value(ctx)?;
        if setting_val == Value::Bool(false) {
            return Ok(Value::Bool(false));
        }
        if setting_val == Value::Null {
            return Ok(menu_obj);
        }
        if let Value::Array(sv) = &setting_val {
            return Ok(self.build_preview_menu_object(ctx, sv));
        }
        Ok(menu_obj)
    }

    /// `WP_Customize_Nav_Menu_Setting::filter_nav_menu_options( $nav_menu_options )`.
    pub fn filter_nav_menu_options(
        &self,
        ctx: &mut Ctx,
        nav_menu_options: &PhpArray,
    ) -> Result<PhpArray> {
        let menu = self.value(ctx)?;
        let auto_add = match &menu {
            Value::Bool(false) => false,
            Value::Array(a) => a.get_bytes(b"auto_add").is_some_and(Value::to_bool),
            _ => false,
        };
        Ok(self.filter_nav_menu_options_value(nav_menu_options, self.term_id, auto_add))
    }

    /// `WP_Customize_Nav_Menu_Setting::filter_nav_menu_options_value( $nav_menu_options, $menu_id, $auto_add )`.
    pub fn filter_nav_menu_options_value(
        &self,
        nav_menu_options: &PhpArray,
        menu_id: i64,
        auto_add: bool,
    ) -> PhpArray {
        let mut opts = nav_menu_options.clone();
        let mut ids: Vec<Value> = match opts.get_bytes(b"auto_add") {
            Some(Value::Array(a)) => a.iter().map(|(_, v)| v.clone()).collect(),
            _ => Vec::new(),
        };
        let pos = ids.iter().position(|v| *v == Value::Int(menu_id));
        if auto_add && pos.is_none() {
            ids.push(Value::Int(self.term_id));
        } else if !auto_add && let Some(i) = pos {
            ids.remove(i);
        }
        let mut new_ids = PhpArray::new();
        for (i, v) in ids.into_iter().enumerate() {
            new_ids.insert(Key::Int(i as i64), v);
        }
        put(&mut opts, "auto_add", Value::Array(new_ids));
        opts
    }

    /// `WP_Customize_Nav_Menu_Setting::sanitize( $value )`.
    pub fn sanitize(&self, ctx: &mut Ctx, value: &Value) -> Result<Value> {
        if *value == Value::Bool(false) {
            return Ok(Value::Bool(false));
        }
        let Value::Array(arr) = value else {
            return Ok(Value::Null);
        };
        let mut merged = Self::default_value();
        for k_name in ["name", "description", "parent", "auto_add"] {
            if let Some(v) = arr.get_bytes(k_name.as_bytes()) {
                put(&mut merged, k_name, v.clone());
            }
        }
        let raw_name = merged
            .get_bytes(b"name")
            .cloned()
            .unwrap_or_else(|| text(""));
        let esc_name = crate::login::esc_html(ctx, &raw_name.to_string_bytes())?;
        let mut name_str = lossy(&esc_name).trim().to_string();
        if name_str.is_empty() {
            name_str = "(unnamed)".to_string();
        }
        put(&mut merged, "name", text(&name_str));

        let raw_desc = merged
            .get_bytes(b"description")
            .cloned()
            .unwrap_or_else(|| text(""));
        let desc = wprs_formatting::text::sanitize_text_field(ctx, raw_desc)
            .map_err(|e| format!("{e:?}"))?;
        put(&mut merged, "description", desc);

        let parent = merged.get_bytes(b"parent").map_or(0, Value::to_int).max(0);
        put(&mut merged, "parent", Value::Int(parent));

        let auto_add = merged.get_bytes(b"auto_add").is_some_and(Value::to_bool);
        put(&mut merged, "auto_add", Value::Bool(auto_add));

        let self_obj = Value::Object {
            class: "WP_Customize_Nav_Menu_Setting".into(),
            properties: PhpArray::new(),
        };
        Ok(apply_filters(
            ctx,
            &format!("customize_sanitize_{}", self.id),
            Value::Array(merged),
            &[self_obj],
        ))
    }

    /// `WP_Customize_Nav_Menu_Setting::update( $value )`.
    pub fn update(&mut self, ctx: &mut Ctx, value: &Value) -> Result<bool> {
        if self.is_updated {
            return Ok(self.update_status.as_deref() != Some("error"));
        }
        self.is_updated = true;
        let is_placeholder = self.term_id < 0;
        let is_delete = *value == Value::Bool(false);
        let mut auto_add_opt: Option<bool> = None;

        if is_delete {
            if is_placeholder {
                self.update_status = Some("deleted".to_string());
            } else {
                let r = wp_delete_nav_menu(ctx, &Value::Int(self.term_id))?;
                if is_wp_error(&r) {
                    self.update_status = Some("error".to_string());
                    self.update_error = Some(r);
                } else {
                    self.update_status = Some("deleted".to_string());
                    auto_add_opt = Some(false);
                }
            }
        } else if let Value::Array(val) = value {
            let mut menu_data = PhpArray::new();
            if let Some(d) = val.get_bytes(b"description") {
                put(&mut menu_data, "description", d.clone());
            }
            if let Some(p) = val.get_bytes(b"parent") {
                put(&mut menu_data, "parent", p.clone());
            }
            let original_name = val
                .get_bytes(b"name")
                .map(|v| lossy(&v.to_string_bytes()))
                .unwrap_or_default();
            put(&mut menu_data, "menu-name", text(&original_name));

            let menu_id = if is_placeholder { 0 } else { self.term_id };
            let mut r = wp_update_nav_menu_object(ctx, menu_id, &menu_data)?;
            let mut suffix = 1i64;
            while wp_error_code(&r).as_deref() == Some("menu_exists") {
                suffix += 1;
                put(
                    &mut menu_data,
                    "menu-name",
                    text(&format!("{original_name} ({suffix})")),
                );
                r = wp_update_nav_menu_object(ctx, menu_id, &menu_data)?;
            }
            if is_wp_error(&r) {
                self.update_status = Some("error".to_string());
                self.update_error = Some(r);
            } else {
                if is_placeholder {
                    self.previous_term_id = Some(self.term_id);
                    self.term_id = r.to_int();
                    self.update_status = Some("inserted".to_string());
                } else {
                    self.update_status = Some("updated".to_string());
                }
                auto_add_opt = Some(val.get_bytes(b"auto_add").is_some_and(Value::to_bool));
            }
        }

        if let Some(aa) = auto_add_opt {
            let cur = match wprs_options::get(
                ctx,
                "nav_menu_options",
                Some(Value::Array(PhpArray::new())),
            )
            .map_err(|e| format!("{e:?}"))?
            {
                Value::Array(a) => a,
                _ => PhpArray::new(),
            };
            let updated_opts = self.filter_nav_menu_options_value(&cur, self.term_id, aa);
            wprs_options::update(
                ctx,
                "nav_menu_options",
                Value::Array(updated_opts),
                &Value::Null,
            )
            .map_err(|e| format!("{e:?}"))?;
        }
        Ok(self.update_status.as_deref() != Some("error"))
    }

    /// `WP_Customize_Nav_Menu_Setting::amend_customize_save_response( $data )`.
    pub fn amend_customize_save_response(
        &mut self,
        ctx: &mut Ctx,
        data: &PhpArray,
    ) -> Result<PhpArray> {
        let mut out = data.clone();
        let mut updates = match out.get_bytes(b"nav_menu_updates") {
            Some(Value::Array(a)) => a.clone(),
            _ => PhpArray::new(),
        };
        let next_idx = updates.iter().count() as i64;
        let saved_value = if self.update_status.as_deref() == Some("deleted") {
            Value::Null
        } else {
            self.value(ctx)?
        };
        let mut entry = PhpArray::new();
        put(&mut entry, "term_id", Value::Int(self.term_id));
        put(
            &mut entry,
            "previous_term_id",
            self.previous_term_id.map_or(Value::Null, Value::Int),
        );
        put(
            &mut entry,
            "error",
            self.update_error
                .as_ref()
                .and_then(wp_error_code)
                .map_or(Value::Null, |c| text(&c)),
        );
        put(
            &mut entry,
            "status",
            self.update_status.as_deref().map_or(Value::Null, text),
        );
        put(&mut entry, "saved_value", saved_value);
        updates.insert(Key::Int(next_idx), Value::Array(entry));
        put(&mut out, "nav_menu_updates", Value::Array(updates));

        let mut wupdates = match out.get_bytes(b"widget_nav_menu_updates") {
            Some(Value::Array(a)) => a.clone(),
            _ => PhpArray::new(),
        };
        for (k, v) in self.widget_nav_menu_updates.iter() {
            wupdates.insert(k.clone(), v.clone());
        }
        self.widget_nav_menu_updates = PhpArray::new();
        put(&mut out, "widget_nav_menu_updates", Value::Array(wupdates));
        Ok(out)
    }
}

// ============================================================================
// 2. WP_Customize_Nav_Menu_Item_Setting
// ============================================================================

/// `wp-includes/customize/class-wp-customize-nav-menu-item-setting.php`.
#[derive(Clone, Debug)]
pub struct WpCustomizeNavMenuItemSetting {
    pub id: String,
    pub post_id: i64,
    pub previous_post_id: Option<i64>,
    pub original_nav_menu_term_id: i64,
    pub cached_value: Option<Value>,
    pub is_previewed: bool,
    pub original_value: Option<Value>,
    pub post_value: Option<Value>,
    pub is_updated: bool,
    pub update_status: Option<String>,
    pub update_error: Option<Value>,
}

impl WpCustomizeNavMenuItemSetting {
    pub const POST_TYPE: &'static str = "nav_menu_item";
    pub const TYPE: &'static str = "nav_menu_item";

    /// `WP_Customize_Nav_Menu_Item_Setting::__construct( $manager, $id, $args )`.
    pub fn new(id: &str, initial_value: Option<PhpArray>) -> Result<Self> {
        let Some(post_id) = parse_bracket_id(id, "nav_menu_item") else {
            return Err(format!("Illegal widget setting ID: {id}"));
        };
        let mut s = Self {
            id: id.to_string(),
            post_id,
            previous_post_id: None,
            original_nav_menu_term_id: 0,
            cached_value: initial_value.map(Value::Array),
            is_previewed: false,
            original_value: None,
            post_value: None,
            is_updated: false,
            update_status: None,
            update_error: None,
        };
        if s.cached_value.is_some() {
            s.populate_value();
        }
        Ok(s)
    }

    pub fn default_value() -> PhpArray {
        let mut d = PhpArray::new();
        put(&mut d, "object_id", Value::Int(0));
        put(&mut d, "object", text(""));
        put(&mut d, "menu_item_parent", Value::Int(0));
        put(&mut d, "position", Value::Int(0));
        put(&mut d, "type", text("custom"));
        put(&mut d, "title", text(""));
        put(&mut d, "url", text(""));
        put(&mut d, "target", text(""));
        put(&mut d, "attr_title", text(""));
        put(&mut d, "description", text(""));
        put(&mut d, "classes", text(""));
        put(&mut d, "xfn", text(""));
        put(&mut d, "status", text("publish"));
        put(&mut d, "nav_menu_term_id", Value::Int(0));
        put(&mut d, "_invalid", Value::Bool(false));
        d
    }

    /// `WP_Customize_Nav_Menu_Item_Setting::flush_cached_value( $menu_id, $menu_item_id )`.
    pub fn flush_cached_value(&mut self, _menu_id: i64, menu_item_id: i64) {
        if menu_item_id == self.post_id {
            self.cached_value = None;
        }
    }

    /// `WP_Customize_Nav_Menu_Item_Setting::populate_value()`.
    pub fn populate_value(&mut self) {
        let Some(Value::Array(ref mut val)) = self.cached_value else {
            return;
        };
        if let Some(mo) = val.remove(&key("menu_order")) {
            put(val, "position", mo);
        }
        if let Some(ps) = val.remove(&key("post_status")) {
            put(val, "status", ps);
        }
        for k_name in ["object_id", "menu_item_parent", "nav_menu_term_id"] {
            if let Some(v) = val.get_bytes(k_name.as_bytes()).cloned() {
                put(val, k_name, Value::Int(v.to_int()));
            }
        }
        for k_name in ["classes", "xfn"] {
            if let Some(Value::Array(arr)) = val.get_bytes(k_name.as_bytes()).cloned() {
                let joined: Vec<String> = arr
                    .iter()
                    .map(|(_, v)| lossy(&v.to_string_bytes()))
                    .collect();
                put(val, k_name, text(&joined.join(" ")));
            }
        }
        if val.get_bytes(b"title").is_none() {
            put(val, "title", text(""));
        }
        if val.get_bytes(b"_invalid").is_none() {
            let item_type = val
                .get_bytes(b"type")
                .map(|v| lossy(&v.to_string_bytes()))
                .unwrap_or_default();
            let obj = val
                .get_bytes(b"object")
                .map(|v| lossy(&v.to_string_bytes()))
                .unwrap_or_default();
            let known_invalid = ((item_type == "post_type" || item_type == "post_type_archive")
                && !wprs_model::registry::POST_TYPES
                    .iter()
                    .any(|p| p.name == obj))
                || (item_type == "taxonomy"
                    && !matches!(
                        obj.as_str(),
                        "category" | "post_tag" | "nav_menu" | "link_category"
                    ));
            put(val, "_invalid", Value::Bool(known_invalid));
        }
        for irrelevant in [
            "ID",
            "comment_count",
            "comment_status",
            "db_id",
            "filter",
            "guid",
            "ping_status",
            "pinged",
            "post_author",
            "post_content",
            "post_content_filtered",
            "post_date",
            "post_date_gmt",
            "post_excerpt",
            "post_mime_type",
            "post_modified",
            "post_modified_gmt",
            "post_name",
            "post_parent",
            "post_password",
            "post_title",
            "post_type",
            "to_ping",
        ] {
            val.remove(&key(irrelevant));
        }
    }

    /// `WP_Customize_Nav_Menu_Item_Setting::get_type_label( $item )`.
    pub fn get_type_label(&self, reg: &TaxonomyRegistry, item: &Value) -> String {
        let ty = prop_str(item, "type");
        let obj = prop_str(item, "object");
        match ty.as_str() {
            "post_type" => match obj.as_str() {
                "post" => "Post".to_string(),
                "page" => "Page".to_string(),
                "attachment" => "Media".to_string(),
                _ => obj,
            },
            "taxonomy" => {
                if let Some(tax) = reg.get(obj.as_bytes())
                    && let Some(sn) = tax.labels.get_bytes(b"singular_name")
                {
                    return lossy(&sn.to_string_bytes());
                }
                obj
            }
            "post_type_archive" => "Post Type Archive".to_string(),
            _ => "Custom Link".to_string(),
        }
    }

    /// `WP_Customize_Nav_Menu_Item_Setting::get_original_title( $item )`.
    pub fn get_original_title(
        &self,
        ctx: &mut Ctx,
        reg: &TaxonomyRegistry,
        item: &Value,
    ) -> Result<String> {
        let ty = prop_str(item, "type");
        let obj = prop_str(item, "object");
        let obj_id = prop_i64(item, "object_id");
        if ty == "post_type" && obj_id != 0 {
            let p = ctx.table_prefix();
            let rows = ctx
                .query_rows(&format!(
                    "SELECT ID, post_title FROM {p}posts WHERE ID = {obj_id} LIMIT 1"
                ))
                .map_err(|e| e.to_string())?;
            if let Some(row) = rows.first() {
                let raw_title = wprs_feeds::content::field(row, "post_title");
                let filtered =
                    apply_filters(ctx, "the_title", bytes(&raw_title), &[Value::Int(obj_id)]);
                let t = lossy(&filtered.to_string_bytes());
                if t.is_empty() {
                    return Ok(format!("#{obj_id} (no title)"));
                }
                return Ok(t);
            }
        } else if ty == "taxonomy" && obj_id != 0 {
            let term = wprs_query::taxonomy_functions::get_term(
                ctx,
                reg,
                &Value::Int(obj_id),
                obj.as_bytes(),
                wprs_query::taxonomy_functions::Output::Object,
                b"raw",
            )
            .map_err(|e| format!("{e:?}"))?;
            if !is_wp_error(&term) && term.to_bool() {
                return Ok(prop_str(&term, "name"));
            }
        } else if ty == "post_type_archive" && obj == "post" {
            return Ok("Post Archives".to_string());
        }
        Ok(String::new())
    }

    /// `WP_Customize_Nav_Menu_Item_Setting::value()`.
    pub fn value(&mut self, ctx: &mut Ctx, reg: &TaxonomyRegistry) -> Result<Value> {
        let mut val = if self.is_previewed {
            if let Some(pv) = &self.post_value {
                pv.clone()
            } else {
                self.original_value
                    .clone()
                    .unwrap_or_else(|| Value::Array(Self::default_value()))
            }
        } else if let Some(cv) = &self.cached_value {
            cv.clone()
        } else {
            self.cached_value = Some(Value::Array(Self::default_value()));
            self.populate_value();
            self.cached_value.clone().unwrap_or(Value::Null)
        };

        if let Value::Array(ref mut arr) = val {
            let snapshot = Value::Array(arr.clone());
            let type_label = self.get_type_label(reg, &snapshot);
            let orig_title = self.get_original_title(ctx, reg, &snapshot)?;
            put(arr, "type_label", text(&type_label));
            put(arr, "original_title", text(&orig_title));
        }
        Ok(val)
    }

    /// `WP_Customize_Nav_Menu_Item_Setting::js_value()`.
    pub fn js_value(&mut self, ctx: &mut Ctx, reg: &TaxonomyRegistry) -> Result<Value> {
        let mut val = self.value(ctx, reg)?;
        if let Value::Array(ref mut arr) = val
            && let Some(orig) = arr.get_bytes(b"original_title").cloned()
        {
            let decoded =
                wprs_formatting::html401::html_entity_decode_quotes(&orig.to_string_bytes());
            put(arr, "original_title", bytes(&decoded));
        }
        Ok(val)
    }

    /// `WP_Customize_Nav_Menu_Item_Setting::preview()`.
    pub fn preview(&mut self, ctx: &mut Ctx, reg: &TaxonomyRegistry) -> Result<bool> {
        if self.is_previewed {
            return Ok(false);
        }
        let is_placeholder = self.post_id < 0;
        let is_dirty = self.post_value.is_some();
        if !is_placeholder && !is_dirty {
            return Ok(false);
        }
        let orig = self.value(ctx, reg)?;
        self.original_nav_menu_term_id = prop_i64(&orig, "nav_menu_term_id");
        self.original_value = Some(orig);
        self.is_previewed = true;
        Ok(true)
    }

    /// `WP_Customize_Nav_Menu_Item_Setting::value_as_wp_post_nav_menu_item()`.
    pub fn value_as_wp_post_nav_menu_item(
        &mut self,
        ctx: &mut Ctx,
        reg: &TaxonomyRegistry,
    ) -> Result<Value> {
        let val = self.value(ctx, reg)?;
        let Value::Array(mut item) = val else {
            return Ok(Value::Null);
        };
        item.remove(&key("nav_menu_term_id"));
        let status = item
            .remove(&key("status"))
            .unwrap_or_else(|| text("publish"));
        put(&mut item, "post_status", status);
        put(&mut item, "post_type", text("nav_menu_item"));
        let pos = item.remove(&key("position")).unwrap_or(Value::Int(0));
        put(&mut item, "menu_order", pos);

        let title_str = item
            .get_bytes(b"title")
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_default();
        let orig_str = item
            .get_bytes(b"original_title")
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_default();
        let effective_title = if title_str.is_empty() && !orig_str.is_empty() {
            put(&mut item, "title", text(&orig_str));
            orig_str
        } else {
            title_str
        };
        if !effective_title.is_empty() {
            put(&mut item, "post_title", text(&effective_title));
        }

        if let Some(cls) = item.get_bytes(b"classes").cloned()
            && !matches!(cls, Value::Array(_))
        {
            let cls_str = lossy(&cls.to_string_bytes());
            let mut cls_arr = PhpArray::new();
            for (i, part) in cls_str.split(' ').enumerate() {
                cls_arr.insert(Key::Int(i as i64), text(part));
            }
            put(&mut item, "classes", Value::Array(cls_arr));
        }

        put(&mut item, "ID", Value::Int(self.post_id));
        put(&mut item, "db_id", Value::Int(self.post_id));

        let attr_title = item
            .get_bytes(b"attr_title")
            .cloned()
            .unwrap_or_else(|| text(""));
        let attr_title = apply_filters(ctx, "nav_menu_attr_title", attr_title, &[]);
        put(&mut item, "attr_title", attr_title);

        let desc = item
            .get_bytes(b"description")
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        let trimmed = wprs_formatting::chars::wp_trim_words(ctx, &desc, 200, None)
            .map_err(|e| format!("{e:?}"))?;
        let desc_f = apply_filters(ctx, "nav_menu_description", bytes(&trimmed), &[]);
        put(&mut item, "description", desc_f);

        let post_obj = Value::Object {
            class: "WP_Post".into(),
            properties: item,
        };
        Ok(apply_filters(ctx, "wp_setup_nav_menu_item", post_obj, &[]))
    }

    /// `WP_Customize_Nav_Menu_Item_Setting::filter_wp_get_nav_menu_items( $items, $menu, $args )`.
    pub fn filter_wp_get_nav_menu_items(
        &mut self,
        ctx: &mut Ctx,
        reg: &TaxonomyRegistry,
        items: &PhpArray,
        menu_term_id: i64,
    ) -> Result<PhpArray> {
        let this_item = self.value(ctx, reg)?;
        let current_menu_id = match &this_item {
            Value::Array(a) => a.get_bytes(b"nav_menu_term_id").map(Value::to_int),
            _ => None,
        };
        let should_filter =
            menu_term_id == self.original_nav_menu_term_id || current_menu_id == Some(menu_term_id);
        if !should_filter {
            return Ok(items.clone());
        }

        let is_invalid = match &this_item {
            Value::Array(a) => a.get_bytes(b"_invalid") == Some(&Value::Bool(true)),
            _ => false,
        };
        let should_remove = this_item == Value::Bool(false)
            || is_invalid
            || (self.original_nav_menu_term_id == menu_term_id
                && current_menu_id != Some(self.original_nav_menu_term_id));
        if should_remove {
            let mut out = PhpArray::new();
            let mut idx = 0i64;
            for (_, it) in items.iter() {
                if prop_i64(it, "db_id") != self.post_id {
                    out.insert(Key::Int(idx), it.clone());
                    idx += 1;
                }
            }
            return Ok(out);
        }

        let mut list: Vec<Value> = items.iter().map(|(_, v)| v.clone()).collect();
        if matches!(this_item, Value::Array(_)) && current_menu_id == Some(menu_term_id) {
            let post_item = self.value_as_wp_post_nav_menu_item(ctx, reg)?;
            let mut mutated = false;
            for slot in &mut list {
                if prop_i64(slot, "db_id") == self.post_id {
                    *slot = post_item.clone();
                    mutated = true;
                }
            }
            if !mutated {
                list.push(post_item);
            }
        }
        let mut out = PhpArray::new();
        for (i, it) in list.into_iter().enumerate() {
            out.insert(Key::Int(i as i64), it);
        }
        Ok(out)
    }

    /// `WP_Customize_Nav_Menu_Item_Setting::sort_wp_get_nav_menu_items( $items, $menu, $args )`.
    pub fn sort_wp_get_nav_menu_items(
        items: &PhpArray,
        output: &str,
        output_key: &str,
        is_admin: bool,
    ) -> PhpArray {
        let mut list: Vec<Value> = items
            .iter()
            .map(|(_, v)| v.clone())
            .filter(|it| is_admin || prop_i64(it, "_invalid") == 0)
            .collect();
        if output == "ARRAY_A" {
            list.sort_by_key(|it| prop_i64(it, output_key));
            for (idx, it) in list.iter_mut().enumerate() {
                if let Value::Object { properties, .. } | Value::Array(properties) = it {
                    put(properties, output_key, Value::Int(idx as i64 + 1));
                }
            }
        }
        let mut out = PhpArray::new();
        for (i, it) in list.into_iter().enumerate() {
            out.insert(Key::Int(i as i64), it);
        }
        out
    }

    /// `WP_Customize_Nav_Menu_Item_Setting::sanitize( $value )`.
    pub fn sanitize(&self, ctx: &mut Ctx, value: &Value) -> Result<Value> {
        if *value == Value::Bool(false) {
            return Ok(Value::Bool(false));
        }
        let Value::Array(arr) = value else {
            return Ok(Value::Null);
        };
        let mut merged = Self::default_value();
        put(&mut merged, "original_title", text(""));
        for k_name in [
            "object_id",
            "object",
            "menu_item_parent",
            "position",
            "type",
            "title",
            "url",
            "target",
            "attr_title",
            "description",
            "classes",
            "xfn",
            "status",
            "original_title",
            "nav_menu_term_id",
            "_invalid",
        ] {
            if let Some(v) = arr.get_bytes(k_name.as_bytes()) {
                put(&mut merged, k_name, v.clone());
            }
        }

        for k_name in [
            "position",
            "object_id",
            "menu_item_parent",
            "nav_menu_term_id",
        ] {
            let n = merged.get_bytes(k_name.as_bytes()).map_or(0, Value::to_int);
            put(&mut merged, k_name, Value::Int(n));
        }
        for k_name in ["type", "object", "target"] {
            let raw = merged
                .get_bytes(k_name.as_bytes())
                .map(Value::to_string_bytes)
                .unwrap_or_default();
            let sk = wprs_formatting::strings::sanitize_key(ctx, &raw);
            put(&mut merged, k_name, sk);
        }
        for k_name in ["xfn", "classes"] {
            let parts: Vec<Vec<u8>> = match merged.get_bytes(k_name.as_bytes()) {
                Some(Value::Array(a)) => a.iter().map(|(_, v)| v.to_string_bytes()).collect(),
                Some(other) => lossy(&other.to_string_bytes())
                    .split(' ')
                    .map(|p| p.as_bytes().to_vec())
                    .collect(),
                None => vec![Vec::new()],
            };
            let mut sanitized = Vec::with_capacity(parts.len());
            for p in parts {
                sanitized.push(super::page::sanitize_html_class(ctx, &p, "")?);
            }
            put(&mut merged, k_name, text(&sanitized.join(" ")));
        }

        for (field, hook) in [
            ("title", "title_save_pre"),
            ("attr_title", "excerpt_save_pre"),
            ("description", "content_save_pre"),
        ] {
            let cur = merged
                .get_bytes(field.as_bytes())
                .cloned()
                .unwrap_or_else(|| text(""));
            let filtered = apply_filters(ctx, hook, cur, &[]);
            put(&mut merged, field, filtered);
        }

        let url_raw = merged
            .get_bytes(b"url")
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_default();
        if !url_raw.is_empty() {
            let clean = wprs_formatting::url::sanitize_url(ctx, text(&url_raw), Value::Null)
                .map_err(|e| format!("{e:?}"))?;
            let clean_str = lossy(&clean.to_string_bytes());
            if clean_str.is_empty() {
                return Ok(wp_error("invalid_url", "Invalid URL."));
            }
            put(&mut merged, "url", text(&clean_str));
        }

        let status = merged
            .get_bytes(b"status")
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_default();
        if status != "publish" {
            put(&mut merged, "status", text("draft"));
        }

        let inv = merged.get_bytes(b"_invalid").is_some_and(Value::to_bool);
        put(&mut merged, "_invalid", Value::Bool(inv));

        let self_obj = Value::Object {
            class: "WP_Customize_Nav_Menu_Item_Setting".into(),
            properties: PhpArray::new(),
        };
        Ok(apply_filters(
            ctx,
            &format!("customize_sanitize_{}", self.id),
            Value::Array(merged),
            &[self_obj],
        ))
    }

    /// `WP_Customize_Nav_Menu_Item_Setting::update( $value )`.
    pub fn update(&mut self, value: &Value, created_post_id: Option<i64>) -> bool {
        if self.is_updated {
            return self.update_status.as_deref() != Some("error");
        }
        self.is_updated = true;
        let is_placeholder = self.post_id < 0;
        let is_delete = *value == Value::Bool(false);
        self.cached_value = Some(value.clone());

        if is_delete {
            self.update_status = Some("deleted".to_string());
        } else if is_placeholder {
            self.previous_post_id = Some(self.post_id);
            if let Some(new_id) = created_post_id {
                self.post_id = new_id;
            }
            self.update_status = Some("inserted".to_string());
        } else {
            self.update_status = Some("updated".to_string());
        }
        self.update_status.as_deref() != Some("error")
    }

    /// `WP_Customize_Nav_Menu_Item_Setting::amend_customize_save_response( $data )`.
    pub fn amend_customize_save_response(&self, data: &PhpArray) -> PhpArray {
        let mut out = data.clone();
        let mut updates = match out.get_bytes(b"nav_menu_item_updates") {
            Some(Value::Array(a)) => a.clone(),
            _ => PhpArray::new(),
        };
        let next_idx = updates.iter().count() as i64;
        let mut entry = PhpArray::new();
        put(&mut entry, "post_id", Value::Int(self.post_id));
        put(
            &mut entry,
            "previous_post_id",
            self.previous_post_id.map_or(Value::Null, Value::Int),
        );
        put(
            &mut entry,
            "error",
            self.update_error
                .as_ref()
                .and_then(wp_error_code)
                .map_or(Value::Null, |c| text(&c)),
        );
        put(
            &mut entry,
            "status",
            self.update_status.as_deref().map_or(Value::Null, text),
        );
        updates.insert(Key::Int(next_idx), Value::Array(entry));
        put(&mut out, "nav_menu_item_updates", Value::Array(updates));
        out
    }
}

// ============================================================================
// 3. WP_Customize_Nav_Menus
// ============================================================================

fn php_serialize_value(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Null => out.extend_from_slice(b"N;"),
        Value::Bool(b) => {
            out.extend_from_slice(if *b { b"b:1;" } else { b"b:0;" });
        }
        Value::Int(i) => {
            out.extend_from_slice(format!("i:{i};").as_bytes());
        }
        Value::Float(f) => {
            out.extend_from_slice(format!("d:{f};").as_bytes());
        }
        Value::String(b) => {
            out.extend_from_slice(format!("s:{}:\"", b.len()).as_bytes());
            out.extend_from_slice(b);
            out.extend_from_slice(b"\";");
        }
        Value::Array(arr) => {
            out.extend_from_slice(format!("a:{}:{{", arr.iter().count()).as_bytes());
            for (k, val) in arr.iter() {
                match k {
                    Key::Int(i) => out.extend_from_slice(format!("i:{i};").as_bytes()),
                    Key::String(s) => {
                        out.extend_from_slice(format!("s:{}:\"", s.len()).as_bytes());
                        out.extend_from_slice(s);
                        out.extend_from_slice(b"\";");
                    }
                }
                php_serialize_value(val, out);
            }
            out.push(b'}');
        }
        Value::Object { class, properties } => {
            out.extend_from_slice(
                format!(
                    "O:{}:\"{}\":{}:{{",
                    class.len(),
                    class,
                    properties.iter().count()
                )
                .as_bytes(),
            );
            for (k, val) in properties.iter() {
                match k {
                    Key::Int(i) => out.extend_from_slice(format!("i:{i};").as_bytes()),
                    Key::String(s) => {
                        out.extend_from_slice(format!("s:{}:\"", s.len()).as_bytes());
                        out.extend_from_slice(s);
                        out.extend_from_slice(b"\";");
                    }
                }
                php_serialize_value(val, out);
            }
            out.push(b'}');
        }
    }
}

fn ksort_php_array(arr: &PhpArray) -> PhpArray {
    let mut entries: Vec<(Key, Value)> = arr.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    entries.sort_by(|(a, _), (b, _)| {
        let sa = match a {
            Key::Int(i) => i.to_string(),
            Key::String(s) => lossy(s),
        };
        let sb = match b {
            Key::Int(i) => i.to_string(),
            Key::String(s) => lossy(s),
        };
        sa.cmp(&sb)
    });
    let mut out = PhpArray::new();
    for (k, v) in entries {
        out.insert(k, v);
    }
    out
}

fn php_value_to_json(v: &Value) -> serde_json::Value {
    match v {
        Value::Null => serde_json::Value::Null,
        Value::Bool(b) => serde_json::Value::Bool(*b),
        Value::Int(i) => serde_json::Value::Number((*i).into()),
        Value::Float(f) => serde_json::Number::from_f64(*f)
            .map_or(serde_json::Value::Null, serde_json::Value::Number),
        Value::String(b) => serde_json::Value::String(lossy(b)),
        Value::Array(arr) => {
            let is_list = arr
                .iter()
                .enumerate()
                .all(|(idx, (k, _))| matches!(k, Key::Int(i) if *i == idx as i64));
            if is_list {
                serde_json::Value::Array(
                    arr.iter().map(|(_, val)| php_value_to_json(val)).collect(),
                )
            } else {
                let mut map = serde_json::Map::new();
                for (k, val) in arr.iter() {
                    let ks = match k {
                        Key::Int(i) => i.to_string(),
                        Key::String(s) => lossy(s),
                    };
                    map.insert(ks, php_value_to_json(val));
                }
                serde_json::Value::Object(map)
            }
        }
        Value::Object { properties, .. } => {
            let mut map = serde_json::Map::new();
            for (k, val) in properties.iter() {
                let ks = match k {
                    Key::Int(i) => i.to_string(),
                    Key::String(s) => lossy(s),
                };
                map.insert(ks, php_value_to_json(val));
            }
            serde_json::Value::Object(map)
        }
    }
}

fn wp_json_encode_hex_tag(v: &Value) -> String {
    let raw = serde_json::to_string(&php_value_to_json(v)).unwrap_or_else(|_| "null".to_string());
    raw.replace('<', "\\u003C").replace('>', "\\u003E")
}

fn is_hex_32(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn esc_attr_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            _ => out.push(ch),
        }
    }
    out
}

fn esc_html_str(s: &str) -> String {
    esc_attr_str(s)
}

/// `wp-includes/class-wp-customize-nav-menus.php` (`WP_Customize_Nav_Menus`).
#[derive(Clone, Debug, Default)]
pub struct WpCustomizeNavMenus {
    pub preview_nav_menu_instance_args: PhpArray,
    pub changeset_uuid: String,
    pub auto_draft_protected: bool,
    pub preview_script_enqueued: bool,
}

impl WpCustomizeNavMenus {
    pub fn new(changeset_uuid: &str) -> Self {
        Self {
            preview_nav_menu_instance_args: PhpArray::new(),
            changeset_uuid: changeset_uuid.to_string(),
            auto_draft_protected: false,
            preview_script_enqueued: false,
        }
    }

    /// `WP_Customize_Nav_Menus::filter_dynamic_setting_args( $setting_args, $setting_id )`.
    pub fn filter_dynamic_setting_args(setting_args: Value, setting_id: &str) -> Value {
        if parse_bracket_id(setting_id, "nav_menu").is_some() {
            let mut out = PhpArray::new();
            put(&mut out, "type", text("nav_menu"));
            put(&mut out, "transport", text("postMessage"));
            Value::Array(out)
        } else if parse_bracket_id(setting_id, "nav_menu_item").is_some() {
            let mut out = PhpArray::new();
            put(&mut out, "type", text("nav_menu_item"));
            put(&mut out, "transport", text("postMessage"));
            Value::Array(out)
        } else {
            setting_args
        }
    }

    /// `WP_Customize_Nav_Menus::filter_dynamic_setting_class( $setting_class, $setting_id, $setting_args )`.
    pub fn filter_dynamic_setting_class(
        setting_class: &str,
        _setting_id: &str,
        setting_args: &PhpArray,
    ) -> String {
        let ty = setting_args
            .get_bytes(b"type")
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_default();
        if ty == "nav_menu" {
            "WP_Customize_Nav_Menu_Setting".to_string()
        } else if ty == "nav_menu_item" {
            "WP_Customize_Nav_Menu_Item_Setting".to_string()
        } else {
            setting_class.to_string()
        }
    }

    /// `WP_Customize_Nav_Menus::intval_base10( $value )`.
    pub fn intval_base10(value: &Value) -> i64 {
        match value {
            Value::Int(i) => *i,
            Value::Float(f) => *f as i64,
            Value::Bool(b) => i64::from(*b),
            Value::Null => 0,
            Value::String(b) => {
                let s = lossy(b);
                let trimmed = s.trim_start();
                let mut sign = 1i64;
                let rest = if let Some(r) = trimmed.strip_prefix('-') {
                    sign = -1;
                    r
                } else if let Some(r) = trimmed.strip_prefix('+') {
                    r
                } else {
                    trimmed
                };
                let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
                digits.parse::<i64>().unwrap_or(0).saturating_mul(sign)
            }
            Value::Array(a) => i64::from(!a.is_empty()),
            Value::Object { .. } => 1,
        }
    }

    /// `WP_Customize_Nav_Menus::customize_dynamic_partial_args( $partial_args, $partial_id )`.
    pub fn customize_dynamic_partial_args(partial_args: Value, partial_id: &str) -> Value {
        let matched = partial_id
            .strip_prefix("nav_menu_instance[")
            .and_then(|s| s.strip_suffix(']'))
            .is_some_and(is_hex_32);
        if !matched {
            return partial_args;
        }
        let mut out = match partial_args {
            Value::Array(a) => a,
            _ => PhpArray::new(),
        };
        put(&mut out, "type", text("nav_menu_instance"));
        put(&mut out, "container_inclusive", Value::Bool(true));
        put(&mut out, "settings", Value::Array(PhpArray::new()));
        put(&mut out, "capability", text("edit_theme_options"));
        Value::Array(out)
    }

    /// `WP_Customize_Nav_Menus::customize_preview_init()`.
    pub fn customize_preview_init(&self, ctx: &mut Ctx) {
        use std::sync::Arc;
        use wprs_hooks::Callback;

        let noop = |n| Callback {
            accepted_args: n,
            function: Arc::new(|_, args| args.first().cloned().unwrap_or(Value::Null)),
        };
        ctx.hooks.add(
            "wp_enqueue_scripts",
            "WP_Customize_Nav_Menus::customize_preview_enqueue_deps",
            10,
            noop(1),
        );
        ctx.hooks.add(
            "wp_nav_menu_args",
            "WP_Customize_Nav_Menus::filter_wp_nav_menu_args",
            1000,
            noop(1),
        );
        ctx.hooks.add(
            "wp_nav_menu",
            "WP_Customize_Nav_Menus::filter_wp_nav_menu",
            10,
            noop(2),
        );
        ctx.hooks.add(
            "wp_footer",
            "WP_Customize_Nav_Menus::export_preview_data",
            1,
            noop(1),
        );
        ctx.hooks.add(
            "customize_render_partials_response",
            "WP_Customize_Nav_Menus::export_partial_rendered_nav_menu_instances",
            10,
            noop(1),
        );
    }

    /// `WP_Customize_Nav_Menus::customize_preview_enqueue_deps()`.
    pub fn customize_preview_enqueue_deps(&mut self) -> &'static str {
        self.preview_script_enqueued = true;
        "customize-preview-nav-menus"
    }

    /// `WP_Customize_Nav_Menus::make_auto_draft_status_previewable()`.
    pub fn make_auto_draft_status_previewable(&mut self) {
        self.auto_draft_protected = true;
    }

    /// `WP_Customize_Nav_Menus::hash_nav_menu_args( $args )`.
    pub fn hash_nav_menu_args(ctx: &mut Ctx, args: &PhpArray) -> String {
        let mut serialized = Vec::new();
        php_serialize_value(&Value::Array(args.clone()), &mut serialized);
        wprs_auth::cookie::wp_hash(ctx, &serialized, "auth").unwrap_or_default()
    }

    /// `WP_Customize_Nav_Menus::filter_wp_nav_menu_args( $args )`.
    pub fn filter_wp_nav_menu_args(&mut self, ctx: &mut Ctx, args: &PhpArray) -> PhpArray {
        let echo_truthy = args.get_bytes(b"echo").is_some_and(Value::to_bool);
        let fallback_ok = match args.get_bytes(b"fallback_cb") {
            None => true,
            Some(v) => !v.to_bool() || matches!(v, Value::String(_)),
        };
        let walker_ok = match args.get_bytes(b"walker") {
            None => true,
            Some(v) => !v.to_bool() || matches!(v, Value::String(_)),
        };
        let has_location = args
            .get_bytes(b"theme_location")
            .is_some_and(Value::to_bool);
        let has_menu = match args.get_bytes(b"menu") {
            Some(Value::Int(i)) => *i != 0,
            Some(Value::String(b)) => {
                let s = lossy(b);
                !s.is_empty() && s != "0" && s.parse::<f64>().is_ok()
            }
            Some(Value::Object { .. }) => true,
            _ => false,
        };
        let has_container = args.get_bytes(b"container").is_some_and(Value::to_bool);
        let has_items_wrap = args
            .get_bytes(b"items_wrap")
            .is_some_and(|v| v.to_string_bytes().starts_with(b"<"));

        let can_partial_refresh = echo_truthy
            && fallback_ok
            && walker_ok
            && (has_location || has_menu)
            && (has_container || has_items_wrap);

        let mut out = args.clone();
        put(
            &mut out,
            "can_partial_refresh",
            Value::Bool(can_partial_refresh),
        );

        let mut exported_args = out.clone();
        if !can_partial_refresh {
            put(&mut exported_args, "fallback_cb", text(""));
            put(&mut exported_args, "walker", text(""));
        }
        if let Some(Value::Object { properties, .. }) = exported_args.get_bytes(b"menu").cloned() {
            let tid = properties
                .get_bytes(b"term_id")
                .cloned()
                .unwrap_or(Value::Int(0));
            put(&mut exported_args, "menu", tid);
        }

        let mut sorted = ksort_php_array(&exported_args);
        let hmac = Self::hash_nav_menu_args(ctx, &sorted);
        put(&mut sorted, "args_hmac", text(&hmac));

        put(
            &mut out,
            "customize_preview_nav_menus_args",
            Value::Array(sorted.clone()),
        );
        self.preview_nav_menu_instance_args
            .insert(key(&hmac), Value::Array(sorted));
        out
    }

    /// `WP_Customize_Nav_Menus::filter_wp_nav_menu( $nav_menu_content, $args )`.
    pub fn filter_wp_nav_menu(nav_menu_content: &str, args: &PhpArray) -> String {
        let Some(Value::Array(preview_args)) = args.get_bytes(b"customize_preview_nav_menus_args")
        else {
            return nav_menu_content.to_string();
        };
        if !preview_args
            .get_bytes(b"can_partial_refresh")
            .is_some_and(Value::to_bool)
        {
            return nav_menu_content.to_string();
        }
        let hmac = preview_args
            .get_bytes(b"args_hmac")
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_default();
        let json = serde_json::to_string(&php_value_to_json(&Value::Array(preview_args.clone())))
            .unwrap_or_else(|_| "{}".to_string())
            .replace('/', "\\/");
        let attributes = format!(
            " data-customize-partial-id=\"{}\" data-customize-partial-type=\"nav_menu_instance\" data-customize-partial-placement-context=\"{}\"",
            esc_attr_str(&format!("nav_menu_instance[{hmac}]")),
            esc_attr_str(&json),
        );
        if let Some(rest) = nav_menu_content.strip_prefix('<') {
            let tag_len = rest
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                .count();
            if tag_len > 0 {
                let split_at = 1 + tag_len;
                return format!(
                    "{} {}{}",
                    &nav_menu_content[..split_at],
                    attributes,
                    &nav_menu_content[split_at..]
                );
            }
        }
        nav_menu_content.to_string()
    }

    /// `WP_Customize_Nav_Menus::export_preview_data()`.
    pub fn export_preview_data(&self) -> String {
        let mut exports = PhpArray::new();
        put(
            &mut exports,
            "navMenuInstanceArgs",
            Value::Array(self.preview_nav_menu_instance_args.clone()),
        );
        let json = wp_json_encode_hex_tag(&Value::Array(exports));
        format!(
            "<script>\nvar _wpCustomizePreviewNavMenusExports = {json};\n//# sourceURL=WP_Customize_Nav_Menus%3A%3Aexport_preview_data\n</script>\n"
        )
    }

    /// `WP_Customize_Nav_Menus::export_partial_rendered_nav_menu_instances( $response )`.
    pub fn export_partial_rendered_nav_menu_instances(&self, response: &PhpArray) -> PhpArray {
        let mut out = response.clone();
        put(
            &mut out,
            "nav_menu_instance_args",
            Value::Array(self.preview_nav_menu_instance_args.clone()),
        );
        out
    }

    /// `WP_Customize_Nav_Menus::render_nav_menu_partial( $partial, $nav_menu_args )`.
    pub fn render_nav_menu_partial(
        &self,
        ctx: &mut Ctx,
        _reg: &TaxonomyRegistry,
        nav_menu_args: &PhpArray,
    ) -> Value {
        let Some(hmac_val) = nav_menu_args.get_bytes(b"args_hmac") else {
            return Value::Bool(false);
        };
        let supplied_hmac = lossy(&hmac_val.to_string_bytes());
        let mut stripped = PhpArray::new();
        for (k, v) in nav_menu_args.iter() {
            if matches!(k, Key::String(b) if b == b"args_hmac") {
                continue;
            }
            stripped.insert(k.clone(), v.clone());
        }
        let sorted = ksort_php_array(&stripped);
        let expected = Self::hash_nav_menu_args(ctx, &sorted);
        if expected != supplied_hmac {
            return Value::Bool(false);
        }
        let mut render_args = sorted;
        put(&mut render_args, "echo", Value::Bool(false));
        let rendered = super::nav_menu_api::wp_nav_menu(
            ctx,
            &render_args,
            &super::nav_menu_api::NavMenuQueryContext::default(),
        )
        .unwrap_or(Value::Bool(false));
        match rendered {
            Value::String(_) => rendered,
            _ => text(""),
        }
    }

    /// `WP_Customize_Nav_Menus::insert_auto_draft_post( $postarr )`.
    pub fn insert_auto_draft_post(&self, ctx: &mut Ctx, postarr: &PhpArray) -> Value {
        let Some(pt_val) = postarr.get_bytes(b"post_type") else {
            return wp_error("unknown_post_type", "Invalid post type.");
        };
        let post_type = lossy(&pt_val.to_string_bytes());
        let post_title = postarr
            .get_bytes(b"post_title")
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_default();
        if post_title.is_empty() {
            return wp_error("empty_title", "Empty title.");
        }
        if postarr
            .get_bytes(b"post_status")
            .is_some_and(Value::to_bool)
        {
            return wp_error("status_forbidden", "Status is forbidden.");
        }
        let draft_post_name = postarr
            .get_bytes(b"post_name")
            .map(|v| lossy(&v.to_string_bytes()))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| sanitize_slug(ctx, &post_title));
        let post_content = postarr
            .get_bytes(b"post_content")
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_default();

        let esc_sql = |s: &str| s.replace('\\', "\\\\").replace('\'', "\\'");
        let prefix = ctx.table_prefix().to_string();
        let sql = format!(
            "INSERT INTO {prefix}posts (post_author, post_date, post_date_gmt, post_content, post_title, post_excerpt, post_status, comment_status, ping_status, post_password, post_name, to_ping, pinged, post_modified, post_modified_gmt, post_content_filtered, post_parent, guid, menu_order, post_type, post_mime_type, comment_count) \
             VALUES (1, '2025-01-01 00:00:00', '0000-00-00 00:00:00', '{}', '{}', '', 'auto-draft', 'closed', 'closed', '', '', '', '', '2025-01-01 00:00:00', '0000-00-00 00:00:00', '', 0, '', 0, '{}', '', 0)",
            esc_sql(&post_content),
            esc_sql(&post_title),
            esc_sql(&post_type),
        );
        if ctx.query_rows(&sql).is_err() {
            return wp_error(
                "db_insert_error",
                "Could not insert post into the database.",
            );
        }
        let post_id = ctx
            .query_column("SELECT LAST_INSERT_ID()")
            .ok()
            .and_then(|c| c.into_iter().next())
            .and_then(|b| lossy(&b).parse::<i64>().ok())
            .unwrap_or(0);

        let _ = ctx.query_rows(&format!(
            "INSERT INTO {prefix}postmeta (post_id, meta_key, meta_value) VALUES ({post_id}, '_customize_draft_post_name', '{}')",
            esc_sql(&draft_post_name)
        ));
        let _ = ctx.query_rows(&format!(
            "INSERT INTO {prefix}postmeta (post_id, meta_key, meta_value) VALUES ({post_id}, '_customize_changeset_uuid', '{}')",
            esc_sql(&self.changeset_uuid)
        ));

        let mut props = PhpArray::new();
        put(&mut props, "ID", Value::Int(post_id));
        put(&mut props, "post_title", text(&post_title));
        put(&mut props, "post_type", text(&post_type));
        put(&mut props, "post_status", text("auto-draft"));
        put(&mut props, "post_name", text(""));
        Value::Object {
            class: "WP_Post".into(),
            properties: props,
        }
    }

    /// `WP_Customize_Nav_Menus::ajax_insert_auto_draft_post()`.
    pub fn ajax_insert_auto_draft_post(
        &self,
        ctx: &mut Ctx,
        nonce_ok: bool,
        can_customize: bool,
        can_create_and_publish: bool,
        params: Option<&PhpArray>,
    ) -> PhpArray {
        let err_resp = |code: &str, status: i64| {
            let mut r = PhpArray::new();
            put(&mut r, "success", Value::Bool(false));
            put(&mut r, "data", text(code));
            put(&mut r, "status", Value::Int(status));
            r
        };
        if !nonce_ok {
            return err_resp("bad_nonce", 400);
        }
        if !can_customize {
            return err_resp("customize_not_allowed", 403);
        }
        let Some(params) = params else {
            return err_resp("missing_params", 400);
        };
        if params.is_empty() {
            return err_resp("missing_params", 400);
        }
        for (k, _) in params.iter() {
            let ks = match k {
                Key::String(b) => lossy(b),
                Key::Int(i) => i.to_string(),
            };
            if ks != "post_type" && ks != "post_title" {
                return err_resp("illegal_params", 400);
            }
        }
        let post_type = params
            .get_bytes(b"post_type")
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_default();
        if post_type.is_empty() || !matches!(post_type.as_str(), "post" | "page") {
            return err_resp("missing_post_type_param", 400);
        }
        if !can_create_and_publish {
            return err_resp("insufficient_post_permissions", 403);
        }
        let post_title = params
            .get_bytes(b"post_title")
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_default()
            .trim()
            .to_string();
        if post_title.is_empty() {
            return err_resp("missing_post_title", 400);
        }

        let mut postarr = PhpArray::new();
        put(&mut postarr, "post_type", text(&post_type));
        put(&mut postarr, "post_title", text(&post_title));
        let inserted = self.insert_auto_draft_post(ctx, &postarr);
        if is_wp_error(&inserted) {
            let mut data = PhpArray::new();
            put(
                &mut data,
                "message",
                text(&format!(
                    "{} could not be created",
                    if post_type == "page" { "Page" } else { "Post" }
                )),
            );
            let mut r = PhpArray::new();
            put(&mut r, "success", Value::Bool(false));
            put(&mut r, "data", Value::Array(data));
            put(&mut r, "status", Value::Int(200));
            return r;
        }
        let pid = prop_i64(&inserted, "ID");
        let home = wprs_options::get(ctx, "home", None)
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_else(|_| "http://localhost".to_string());
        let url = if post_type == "page" {
            format!("{}/?page_id={pid}", home.trim_end_matches('/'))
        } else {
            format!("{}/?p={pid}", home.trim_end_matches('/'))
        };
        let mut data = PhpArray::new();
        put(&mut data, "post_id", Value::Int(pid));
        put(&mut data, "url", text(&url));
        let mut r = PhpArray::new();
        put(&mut r, "success", Value::Bool(true));
        put(&mut r, "data", Value::Array(data));
        put(&mut r, "status", Value::Int(200));
        r
    }

    /// `WP_Customize_Nav_Menus::sanitize_nav_menus_created_posts( $value )`.
    pub fn sanitize_nav_menus_created_posts(
        ctx: &mut Ctx,
        value: &[i64],
        can_publish_and_edit: bool,
    ) -> Vec<i64> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let prefix = ctx.table_prefix().to_string();
        for &raw_id in value {
            let pid = raw_id.abs();
            if pid == 0 || !seen.insert(pid) {
                continue;
            }
            let sql = format!(
                "SELECT post_status, post_type FROM {prefix}posts WHERE ID = {pid} LIMIT 1"
            );
            let Ok(rows) = ctx.query_rows(&sql) else {
                continue;
            };
            let Some(row) = rows.first() else {
                continue;
            };
            let status = row
                .first()
                .and_then(|(_, v)| v.as_deref())
                .map(lossy)
                .unwrap_or_default();
            let ptype = row
                .get(1)
                .and_then(|(_, v)| v.as_deref())
                .map(lossy)
                .unwrap_or_default();
            if status != "auto-draft" && status != "draft" {
                continue;
            }
            if !matches!(ptype.as_str(), "post" | "page" | "attachment") {
                continue;
            }
            if !can_publish_and_edit {
                continue;
            }
            out.push(pid);
        }
        out
    }

    /// `WP_Customize_Nav_Menus::save_nav_menus_created_posts( $setting )`.
    pub fn save_nav_menus_created_posts(ctx: &mut Ctx, post_ids: &[i64]) {
        let esc_sql = |s: &str| s.replace('\\', "\\\\").replace('\'', "\\'");
        let prefix = ctx.table_prefix().to_string();
        for &pid in post_ids {
            let sql = format!(
                "SELECT post_status, post_type FROM {prefix}posts WHERE ID = {pid} LIMIT 1"
            );
            let Ok(rows) = ctx.query_rows(&sql) else {
                continue;
            };
            let Some(row) = rows.first() else {
                continue;
            };
            let status = row
                .first()
                .and_then(|(_, v)| v.as_deref())
                .map(lossy)
                .unwrap_or_default();
            let ptype = row
                .get(1)
                .and_then(|(_, v)| v.as_deref())
                .map(lossy)
                .unwrap_or_default();
            if status != "auto-draft" && status != "draft" {
                continue;
            }
            let target_status = if ptype == "attachment" {
                "inherit"
            } else {
                "publish"
            };
            let meta_sql = format!(
                "SELECT meta_value FROM {prefix}postmeta WHERE post_id = {pid} AND meta_key = '_customize_draft_post_name' LIMIT 1"
            );
            let post_name = ctx
                .query_column(&meta_sql)
                .ok()
                .and_then(|c| c.into_iter().next())
                .map(|b| lossy(&b))
                .unwrap_or_default();

            if !post_name.is_empty() {
                let _ = ctx.query_rows(&format!(
                    "UPDATE {prefix}posts SET post_status = '{target_status}', post_name = '{}' WHERE ID = {pid}",
                    esc_sql(&post_name)
                ));
            } else {
                let _ = ctx.query_rows(&format!(
                    "UPDATE {prefix}posts SET post_status = '{target_status}' WHERE ID = {pid}"
                ));
            }

            let _ = ctx.query_rows(&format!(
                "DELETE FROM {prefix}postmeta WHERE post_id = {pid} AND meta_key = '_customize_draft_post_name'"
            ));
        }
    }

    /// `WP_Customize_Nav_Menus::load_available_items_query( $object_type, $object_name, $page )`.
    pub fn load_available_items_query(
        ctx: &mut Ctx,
        reg: &TaxonomyRegistry,
        object_type: &str,
        object_name: &str,
        page: i64,
    ) -> Value {
        let mut items = PhpArray::new();
        let mut idx = 0i64;
        let prefix = ctx.table_prefix().to_string();
        let home = wprs_options::get(ctx, "home", None)
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_else(|_| "http://localhost".to_string());

        if object_type == "post_type" {
            if !matches!(object_name, "post" | "page") {
                return wp_error("nav_menus_invalid_post_type", "");
            }
            let type_label = if object_name == "page" {
                "Page"
            } else {
                "Post"
            };
            if page == 0 && object_name == "page" {
                let show_on_front = wprs_options::get(ctx, "show_on_front", None)
                    .map(|v| lossy(&v.to_string_bytes()))
                    .unwrap_or_default();
                let page_on_front = if show_on_front == "page" {
                    wprs_options::get(ctx, "page_on_front", None)
                        .map(|v| v.to_int())
                        .unwrap_or(0)
                } else {
                    0
                };
                if page_on_front == 0 {
                    let mut home_item = PhpArray::new();
                    put(&mut home_item, "id", text("home"));
                    put(&mut home_item, "title", text("Home"));
                    put(&mut home_item, "type", text("custom"));
                    put(&mut home_item, "type_label", text("Custom Link"));
                    put(&mut home_item, "object", text(""));
                    put(&mut home_item, "url", text(&home));
                    items.insert(Key::Int(idx), Value::Array(home_item));
                    idx += 1;
                }
            }
            let offset = 10 * page;
            let sql = format!(
                "SELECT ID, post_title, post_type FROM {prefix}posts WHERE post_type = '{object_name}' AND post_status = 'publish' ORDER BY post_date DESC, ID DESC LIMIT 10 OFFSET {offset}"
            );
            if let Ok(rows) = ctx.query_rows(&sql) {
                for row in rows {
                    let pid = row
                        .first()
                        .and_then(|(_, v)| v.as_deref())
                        .and_then(|b| lossy(b).parse::<i64>().ok())
                        .unwrap_or(0);
                    let raw_title = row
                        .get(1)
                        .and_then(|(_, v)| v.as_deref())
                        .map(lossy)
                        .unwrap_or_default();
                    let title = if raw_title.is_empty() {
                        format!("#{pid} (no title)")
                    } else {
                        raw_title
                    };
                    let url = if object_name == "page" {
                        format!("{}/?page_id={pid}", home.trim_end_matches('/'))
                    } else {
                        format!("{}/?p={pid}", home.trim_end_matches('/'))
                    };
                    let mut item = PhpArray::new();
                    put(&mut item, "id", text(&format!("post-{pid}")));
                    put(&mut item, "title", text(&title));
                    put(&mut item, "original_title", text(&title));
                    put(&mut item, "type", text("post_type"));
                    put(&mut item, "type_label", text(type_label));
                    put(&mut item, "object", text(object_name));
                    put(&mut item, "object_id", Value::Int(pid));
                    put(&mut item, "url", text(&url));
                    items.insert(Key::Int(idx), Value::Array(item));
                    idx += 1;
                }
            }
        } else if object_type == "taxonomy" {
            let Some(tax_obj) = reg.get(object_name.as_bytes()) else {
                return wp_error("invalid_taxonomy", "Invalid taxonomy.");
            };
            let singular = tax_obj
                .labels
                .get_bytes(b"singular_name")
                .map(|v| lossy(&v.to_string_bytes()))
                .unwrap_or_else(|| object_name.to_string());
            let offset = 10 * page;
            let sql = format!(
                "SELECT t.term_id, t.name FROM {prefix}terms t INNER JOIN {prefix}term_taxonomy tt ON t.term_id = tt.term_id WHERE tt.taxonomy = '{object_name}' ORDER BY tt.count DESC, t.name ASC LIMIT 10 OFFSET {offset}"
            );
            if let Ok(rows) = ctx.query_rows(&sql) {
                for row in rows {
                    let tid = row
                        .first()
                        .and_then(|(_, v)| v.as_deref())
                        .and_then(|b| lossy(b).parse::<i64>().ok())
                        .unwrap_or(0);
                    let title = row
                        .get(1)
                        .and_then(|(_, v)| v.as_deref())
                        .map(lossy)
                        .unwrap_or_default();
                    let mut item = PhpArray::new();
                    put(&mut item, "id", text(&format!("term-{tid}")));
                    put(&mut item, "title", text(&title));
                    put(&mut item, "original_title", text(&title));
                    put(&mut item, "type", text("taxonomy"));
                    put(&mut item, "type_label", text(&singular));
                    put(&mut item, "object", text(object_name));
                    put(&mut item, "object_id", Value::Int(tid));
                    put(
                        &mut item,
                        "url",
                        text(&format!(
                            "{}/?{object_name}={tid}",
                            home.trim_end_matches('/')
                        )),
                    );
                    items.insert(Key::Int(idx), Value::Array(item));
                    idx += 1;
                }
            }
        }

        apply_filters(
            ctx,
            "customize_nav_menu_available_items",
            Value::Array(items),
            &[text(object_type), text(object_name), Value::Int(page)],
        )
    }

    /// `WP_Customize_Nav_Menus::ajax_load_available_items()`.
    pub fn ajax_load_available_items(
        ctx: &mut Ctx,
        reg: &TaxonomyRegistry,
        item_types: Option<&[(String, String, i64)]>,
    ) -> PhpArray {
        let err_resp = |code: &str| {
            let mut r = PhpArray::new();
            put(&mut r, "success", Value::Bool(false));
            put(&mut r, "data", text(code));
            r
        };
        let Some(item_types) = item_types else {
            return err_resp("nav_menus_missing_type_or_object_parameter");
        };
        let mut all_items = PhpArray::new();
        for (ty, obj, page) in item_types {
            if ty.is_empty() || obj.is_empty() {
                return err_resp("nav_menus_missing_type_or_object_parameter");
            }
            let items = Self::load_available_items_query(ctx, reg, ty, obj, *page);
            if is_wp_error(&items) {
                let code = wp_error_code(&items).unwrap_or_default();
                return err_resp(&code);
            }
            put(&mut all_items, &format!("{ty}:{obj}"), items);
        }
        let mut data = PhpArray::new();
        put(&mut data, "items", Value::Array(all_items));
        let mut r = PhpArray::new();
        put(&mut r, "success", Value::Bool(true));
        put(&mut r, "data", Value::Array(data));
        r
    }

    /// `WP_Customize_Nav_Menus::search_available_items_query( $args )`.
    pub fn search_available_items_query(
        ctx: &mut Ctx,
        reg: &TaxonomyRegistry,
        search: &str,
        pagenum: i64,
    ) -> Value {
        let mut items = PhpArray::new();
        let mut idx = 0i64;
        let page = pagenum.max(1);
        let offset = 20 * (page - 1);
        let prefix = ctx.table_prefix().to_string();
        let home = wprs_options::get(ctx, "home", None)
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_else(|_| "http://localhost".to_string());
        let liked = wprs_db::helpers::esc_like(search.as_bytes());
        let escaped = String::from_utf8_lossy(&wprs_db::esc_sql(&liked)).into_owned();

        let sql = format!(
            "SELECT ID, post_title, post_type FROM {prefix}posts WHERE post_type IN ('post','page') AND post_status = 'publish' AND (post_title LIKE '%{escaped}%' OR post_content LIKE '%{escaped}%') ORDER BY post_date DESC, ID DESC LIMIT 20 OFFSET {offset}"
        );
        if let Ok(rows) = ctx.query_rows(&sql) {
            for row in rows {
                let pid = row
                    .first()
                    .and_then(|(_, v)| v.as_deref())
                    .and_then(|b| lossy(b).parse::<i64>().ok())
                    .unwrap_or(0);
                let raw_title = row
                    .get(1)
                    .and_then(|(_, v)| v.as_deref())
                    .map(lossy)
                    .unwrap_or_default();
                let ptype = row
                    .get(2)
                    .and_then(|(_, v)| v.as_deref())
                    .map(lossy)
                    .unwrap_or_default();
                let title = if raw_title.is_empty() {
                    format!("#{pid} (no title)")
                } else {
                    raw_title
                };
                let type_label = if ptype == "page" { "Page" } else { "Post" };
                let mut item = PhpArray::new();
                put(&mut item, "id", text(&format!("post-{pid}")));
                put(&mut item, "title", text(&title));
                put(&mut item, "type", text("post_type"));
                put(&mut item, "type_label", text(type_label));
                put(&mut item, "object", text(&ptype));
                put(&mut item, "object_id", Value::Int(pid));
                items.insert(Key::Int(idx), Value::Array(item));
                idx += 1;
            }
        }

        let tsql = format!(
            "SELECT t.term_id, t.name, tt.taxonomy FROM {prefix}terms t INNER JOIN {prefix}term_taxonomy tt ON t.term_id = tt.term_id WHERE tt.taxonomy IN ('category','post_tag') AND t.name LIKE '%{escaped}%' ORDER BY t.name ASC LIMIT 20 OFFSET {offset}"
        );
        if let Ok(rows) = ctx.query_rows(&tsql) {
            for row in rows {
                let tid = row
                    .first()
                    .and_then(|(_, v)| v.as_deref())
                    .and_then(|b| lossy(b).parse::<i64>().ok())
                    .unwrap_or(0);
                let title = row
                    .get(1)
                    .and_then(|(_, v)| v.as_deref())
                    .map(lossy)
                    .unwrap_or_default();
                let tax = row
                    .get(2)
                    .and_then(|(_, v)| v.as_deref())
                    .map(lossy)
                    .unwrap_or_default();
                let singular = reg
                    .get(tax.as_bytes())
                    .and_then(|t| t.labels.get_bytes(b"singular_name"))
                    .map(|v| lossy(&v.to_string_bytes()))
                    .unwrap_or_else(|| tax.clone());
                let mut item = PhpArray::new();
                put(&mut item, "id", text(&format!("term-{tid}")));
                put(&mut item, "title", text(&title));
                put(&mut item, "type", text("taxonomy"));
                put(&mut item, "type_label", text(&singular));
                put(&mut item, "object", text(&tax));
                put(&mut item, "object_id", Value::Int(tid));
                items.insert(Key::Int(idx), Value::Array(item));
                idx += 1;
            }
        }

        if !search.is_empty() && "home".contains(&search.to_ascii_lowercase()) {
            let show_on_front = wprs_options::get(ctx, "show_on_front", None)
                .map(|v| lossy(&v.to_string_bytes()))
                .unwrap_or_default();
            let page_on_front = if show_on_front == "page" {
                wprs_options::get(ctx, "page_on_front", None)
                    .map(|v| v.to_int())
                    .unwrap_or(0)
            } else {
                0
            };
            if page_on_front == 0 {
                let mut home_item = PhpArray::new();
                put(&mut home_item, "id", text("home"));
                put(&mut home_item, "title", text("Home"));
                put(&mut home_item, "type", text("custom"));
                put(&mut home_item, "type_label", text("Custom Link"));
                put(&mut home_item, "object", text(""));
                put(&mut home_item, "url", text(&home));
                items.insert(Key::Int(idx), Value::Array(home_item));
            }
        }

        let mut args_arr = PhpArray::new();
        put(&mut args_arr, "pagenum", Value::Int(page));
        put(&mut args_arr, "s", text(search));
        apply_filters(
            ctx,
            "customize_nav_menu_searched_items",
            Value::Array(items),
            &[Value::Array(args_arr)],
        )
    }

    /// `WP_Customize_Nav_Menus::ajax_search_available_items()`.
    pub fn ajax_search_available_items(
        ctx: &mut Ctx,
        reg: &TaxonomyRegistry,
        search: &str,
        page: i64,
    ) -> PhpArray {
        if search.is_empty() {
            let mut r = PhpArray::new();
            put(&mut r, "success", Value::Bool(false));
            put(&mut r, "data", text("nav_menus_missing_search_parameter"));
            return r;
        }
        let items = Self::search_available_items_query(ctx, reg, search, page.max(1));
        let empty = matches!(&items, Value::Array(a) if a.is_empty());
        if empty {
            let mut data = PhpArray::new();
            put(&mut data, "message", text("No results found."));
            let mut r = PhpArray::new();
            put(&mut r, "success", Value::Bool(false));
            put(&mut r, "data", Value::Array(data));
            return r;
        }
        let mut data = PhpArray::new();
        put(&mut data, "items", items);
        let mut r = PhpArray::new();
        put(&mut r, "success", Value::Bool(true));
        put(&mut r, "data", Value::Array(data));
        r
    }
}

// ============================================================================
// 4. WP_Customize_Nav_Menu_Location_Control
// ============================================================================

/// `wp-includes/customize/class-wp-customize-nav-menu-location-control.php`.
#[derive(Clone, Debug)]
pub struct WpCustomizeNavMenuLocationControl {
    pub id: String,
    pub control_type: String,
    pub location_id: String,
    pub label: String,
    pub description: String,
    pub choices: Vec<(String, String)>,
    pub value: String,
    pub json: PhpArray,
}

impl WpCustomizeNavMenuLocationControl {
    pub fn new(id: &str, location_id: &str, label: &str, description: &str) -> Self {
        Self {
            id: id.to_string(),
            control_type: "nav_menu_location".to_string(),
            location_id: location_id.to_string(),
            label: label.to_string(),
            description: description.to_string(),
            choices: Vec::new(),
            value: String::new(),
            json: PhpArray::new(),
        }
    }

    /// `WP_Customize_Nav_Menu_Location_Control::to_json()`.
    #[allow(clippy::wrong_self_convention)]
    pub fn to_json(&mut self) {
        put(&mut self.json, "type", text(&self.control_type));
        put(&mut self.json, "label", text(&self.label));
        put(&mut self.json, "description", text(&self.description));
        put(&mut self.json, "locationId", text(&self.location_id));
    }

    /// `WP_Customize_Nav_Menu_Location_Control::render_content()`.
    pub fn render_content(&self) -> String {
        if self.choices.is_empty() {
            return String::new();
        }
        let has_val = !self.value.is_empty() && self.value != "0";
        let value_hidden_class = if has_val { " hidden" } else { "" };
        let no_value_hidden_class = if has_val { "" } else { " hidden" };
        let mut out = String::new();
        out.push_str("\t\t<label>\n");
        if !self.label.is_empty() {
            out.push_str(&format!(
                "\t\t\t<span class=\"customize-control-title\">{}</span>\n",
                esc_html_str(&self.label)
            ));
        }
        if !self.description.is_empty() {
            out.push_str(&format!(
                "\t\t\t<span class=\"description customize-control-description\">{}</span>\n",
                self.description
            ));
        }
        out.push_str(&format!(
            "\t\t\t<select data-customize-setting-link=\"{}\">\n",
            esc_attr_str(&self.id)
        ));
        for (val, lbl) in &self.choices {
            let sel = if val == &self.value {
                " selected='selected'"
            } else {
                ""
            };
            out.push_str(&format!(
                "\t\t\t\t<option value=\"{}\"{}>{}</option>",
                esc_attr_str(val),
                sel,
                esc_html_str(lbl)
            ));
        }
        out.push_str("\n\t\t\t</select>\n\t\t</label>\n");
        out.push_str(&format!(
            "\t\t<button type=\"button\" class=\"button-link create-menu{value_hidden_class}\" data-location-id=\"{}\" aria-label=\"Create a menu for this location\">+ Create New Menu</button>\n",
            esc_attr_str(&self.location_id)
        ));
        out.push_str(&format!(
            "\t\t<button type=\"button\" class=\"button-link edit-menu{no_value_hidden_class}\" aria-label=\"Edit selected menu\">Edit Menu</button>\n"
        ));
        out
    }
}

// ============================================================================
// 5. WP_Customize_New_Menu_Control
// ============================================================================

/// `wp-includes/customize/class-wp-customize-new-menu-control.php`.
#[derive(Clone, Debug)]
pub struct WpCustomizeNewMenuControl {
    pub id: String,
    pub control_type: String,
}

impl WpCustomizeNewMenuControl {
    /// `WP_Customize_New_Menu_Control::__construct( $manager, $id, $args )`.
    pub fn new(id: &str) -> Self {
        Self {
            id: id.to_string(),
            control_type: "new_menu".to_string(),
        }
    }

    /// `WP_Customize_New_Menu_Control::render_content()`.
    pub fn render_content(&self) -> &'static str {
        "\t\t<button type=\"button\" class=\"button button-primary\" id=\"create-new-menu-submit\">Create Menu</button>\n\t\t<span class=\"spinner\"></span>\n"
    }
}

// ============================================================================
// 6. WP_Customize_Nav_Menu_Item_Control
// ============================================================================

/// `wp-includes/customize/class-wp-customize-nav-menu-item-control.php`.
#[derive(Clone, Debug)]
pub struct WpCustomizeNavMenuItemControl {
    pub id: String,
    pub control_type: String,
    pub setting_post_id: i64,
}

impl WpCustomizeNavMenuItemControl {
    /// `WP_Customize_Nav_Menu_Item_Control::__construct( $manager, $id, $args )`.
    pub fn new(id: &str, setting_post_id: i64) -> Self {
        Self {
            id: id.to_string(),
            control_type: "nav_menu_item".to_string(),
            setting_post_id,
        }
    }

    /// `WP_Customize_Nav_Menu_Item_Control::json()`.
    pub fn json(&self) -> PhpArray {
        let mut out = PhpArray::new();
        put(&mut out, "type", text(&self.control_type));
        put(&mut out, "menu_item_id", Value::Int(self.setting_post_id));
        out
    }

    /// `WP_Customize_Nav_Menu_Item_Control::content_template()`.
    pub fn content_template(&self, ctx: &mut Ctx) -> String {
        wprs_hooks::do_action(
            ctx,
            "wp_nav_menu_item_custom_fields_customize_template",
            &[],
        );
        "<div class=\"menu-item-bar\"></div><div class=\"menu-item-settings\" id=\"menu-item-settings-{{ data.menu_item_id }}\"></div>".to_string()
    }
}

// ============================================================================
// 7. WP_Customize_Nav_Menu_Control & WP_Customize_Nav_Menus_Panel helpers
// ============================================================================

/// `WP_Customize_Nav_Menu_Control::json()`.
pub fn nav_menu_control_json(term_id: i64) -> PhpArray {
    let mut out = PhpArray::new();
    put(&mut out, "type", text("nav_menu"));
    put(&mut out, "menu_id", Value::Int(term_id));
    out
}

/// `WP_Customize_Nav_Menus_Panel::wp_nav_menu_manage_columns()`.
pub fn nav_menus_panel_manage_columns() -> PhpArray {
    super::nav_menu_api::wp_nav_menu_manage_columns()
}
