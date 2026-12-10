//! Data model, 17 field types, location rules, and ACF/SCF JSON parsing.

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

/// All 17 supported Custom Field types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    Text,
    Textarea,
    Number,
    Email,
    Url,
    Wysiwyg,
    Select,
    Checkbox,
    Radio,
    TrueFalse,
    Date,
    Color,
    Image,
    Link,
    PostObject,
    Group,
    Repeater,
}

impl FieldType {
    /// All 17 field types in display order.
    pub const ALL: &'static [FieldType] = &[
        Self::Text,
        Self::Textarea,
        Self::Number,
        Self::Email,
        Self::Url,
        Self::Wysiwyg,
        Self::Select,
        Self::Checkbox,
        Self::Radio,
        Self::TrueFalse,
        Self::Date,
        Self::Color,
        Self::Image,
        Self::Link,
        Self::PostObject,
        Self::Group,
        Self::Repeater,
    ];

    /// Canonical slug string used in JSON and form selects.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Textarea => "textarea",
            Self::Number => "number",
            Self::Email => "email",
            Self::Url => "url",
            Self::Wysiwyg => "wysiwyg",
            Self::Select => "select",
            Self::Checkbox => "checkbox",
            Self::Radio => "radio",
            Self::TrueFalse => "true_false",
            Self::Date => "date",
            Self::Color => "color",
            Self::Image => "image",
            Self::Link => "link",
            Self::PostObject => "post_object",
            Self::Group => "group",
            Self::Repeater => "repeater",
        }
    }

    /// Human-readable label for the wp-admin field builder.
    pub fn label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Textarea => "Text Area",
            Self::Number => "Number",
            Self::Email => "Email",
            Self::Url => "URL",
            Self::Wysiwyg => "WYSIWYG Editor",
            Self::Select => "Select",
            Self::Checkbox => "Checkbox",
            Self::Radio => "Radio Button",
            Self::TrueFalse => "True / False",
            Self::Date => "Date Picker",
            Self::Color => "Color Picker",
            Self::Image => "Image",
            Self::Link => "Link",
            Self::PostObject => "Post Object",
            Self::Group => "Group",
            Self::Repeater => "Repeater",
        }
    }

    /// Parse a field type string, accepting both canonical WPRS-CF names and
    /// ACF/SCF aliases (`date_picker`, `color_picker`, `date_time_picker`).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "text" => Some(Self::Text),
            "textarea" => Some(Self::Textarea),
            "number" | "range" => Some(Self::Number),
            "email" => Some(Self::Email),
            "url" => Some(Self::Url),
            "wysiwyg" => Some(Self::Wysiwyg),
            "select" => Some(Self::Select),
            "checkbox" => Some(Self::Checkbox),
            "radio" | "button_group" => Some(Self::Radio),
            "true_false" | "truefalse" | "boolean" => Some(Self::TrueFalse),
            "date" | "date_picker" | "date_time_picker" => Some(Self::Date),
            "color" | "color_picker" => Some(Self::Color),
            "image" => Some(Self::Image),
            "link" => Some(Self::Link),
            "post_object" | "postobject" | "page_link" => Some(Self::PostObject),
            "group" => Some(Self::Group),
            "repeater" => Some(Self::Repeater),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for FieldType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("unknown field type: {s}")))
    }
}

/// Output format for `Image`, `PostObject`, `Select`, `Radio`, `Checkbox`, and `Link` fields.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReturnFormat {
    #[default]
    Value,
    Array,
    Url,
    Id,
    Object,
    Label,
    Both,
}

impl ReturnFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Value => "value",
            Self::Array => "array",
            Self::Url => "url",
            Self::Id => "id",
            Self::Object => "object",
            Self::Label => "label",
            Self::Both => "both",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "array" => Self::Array,
            "url" => Self::Url,
            "id" => Self::Id,
            "object" => Self::Object,
            "label" => Self::Label,
            "both" => Self::Both,
            _ => Self::Value,
        }
    }
}

impl<'de> Deserialize<'de> for ReturnFormat {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let opt = Option::<String>::deserialize(deserializer)?;
        Ok(opt.as_deref().map(Self::parse).unwrap_or_default())
    }
}

/// Supported location rule parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LocationParam {
    PostType,
    PageTemplate,
    OptionsPage,
}

impl LocationParam {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PostType => "post_type",
            Self::PageTemplate => "page_template",
            Self::OptionsPage => "options_page",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "post_type" => Some(Self::PostType),
            "page_template" => Some(Self::PageTemplate),
            "options_page" => Some(Self::OptionsPage),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for LocationParam {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(&s)
            .ok_or_else(|| serde::de::Error::custom(format!("unsupported location param: {s}")))
    }
}

/// Supported location rule comparison operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum LocationOperator {
    #[serde(rename = "==")]
    Equals,
    #[serde(rename = "!=")]
    NotEquals,
}

impl LocationOperator {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Equals => "==",
            Self::NotEquals => "!=",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "!=" => Self::NotEquals,
            _ => Self::Equals,
        }
    }
}

impl<'de> Deserialize<'de> for LocationOperator {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(Self::parse(&s))
    }
}

/// Single location rule inside an AND group (`post_type == post`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocationRule {
    pub param: LocationParam,
    #[serde(default = "default_equals")]
    pub operator: LocationOperator,
    #[serde(default)]
    pub value: String,
}

fn default_equals() -> LocationOperator {
    LocationOperator::Equals
}

/// Evaluation target when checking whether a [`FieldGroup`] applies to a screen or post.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocationTarget {
    pub post_type: Option<String>,
    pub page_template: Option<String>,
    pub options_page: Option<String>,
}

impl LocationTarget {
    pub fn for_post(post_type: impl Into<String>, page_template: impl Into<String>) -> Self {
        let tpl = page_template.into();
        let tpl = if tpl.is_empty() {
            "default".to_owned()
        } else {
            tpl
        };
        Self {
            post_type: Some(post_type.into()),
            page_template: Some(tpl),
            options_page: None,
        }
    }

    pub fn for_options_page(slug: impl Into<String>) -> Self {
        Self {
            post_type: None,
            page_template: None,
            options_page: Some(slug.into()),
        }
    }
}

impl LocationRule {
    pub fn matches(&self, target: &LocationTarget) -> bool {
        let actual = match self.param {
            LocationParam::PostType => target.post_type.as_deref(),
            LocationParam::PageTemplate => target.page_template.as_deref(),
            LocationParam::OptionsPage => target.options_page.as_deref(),
        };
        let Some(actual) = actual else {
            return false;
        };
        let eq = if self.value == "all" {
            true
        } else {
            actual == self.value
        };
        match self.operator {
            LocationOperator::Equals => eq,
            LocationOperator::NotEquals => !eq,
        }
    }
}

/// Where a field group was loaded from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum GroupSource {
    #[default]
    Database,
    ThemeJson(String),
}

impl GroupSource {
    pub fn is_read_only(&self) -> bool {
        matches!(self, Self::ThemeJson(_))
    }
}

/// Deserialize a boolean from JSON `bool`, integer (`0`/`1`), or string (`"0"`/`"1"`/`"true"`).
fn de_bool_flexible<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    let val = serde_json::Value::deserialize(deserializer)?;
    Ok(match val {
        serde_json::Value::Bool(b) => b,
        serde_json::Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
        serde_json::Value::String(s) => {
            matches!(
                s.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        }
        _ => false,
    })
}

fn default_true() -> bool {
    true
}

fn de_string_or_empty<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let val = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match val {
        Some(serde_json::Value::String(s)) => s,
        Some(serde_json::Value::Number(n)) => n.to_string(),
        _ => String::new(),
    })
}

fn de_choices<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, String>, D::Error> {
    let val = Option::<serde_json::Value>::deserialize(deserializer)?;
    let mut map = BTreeMap::new();
    match val {
        Some(serde_json::Value::Object(obj)) => {
            for (k, v) in obj {
                let label = match v {
                    serde_json::Value::String(s) => s,
                    other => other.to_string(),
                };
                map.insert(k, label);
            }
        }
        Some(serde_json::Value::Array(arr)) => {
            for item in arr {
                if let Some(s) = item.as_str() {
                    map.insert(s.to_owned(), s.to_owned());
                }
            }
        }
        _ => {}
    }
    Ok(map)
}

/// Definition of a single custom field (supports nesting via `sub_fields` for `Group` & `Repeater`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldDef {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub label: String,
    #[serde(rename = "type", alias = "field_type")]
    pub field_type: FieldType,
    #[serde(default, deserialize_with = "de_string_or_empty")]
    pub instructions: String,
    #[serde(default, deserialize_with = "de_bool_flexible")]
    pub required: bool,
    #[serde(default)]
    pub default_value: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "de_string_or_empty")]
    pub placeholder: String,
    #[serde(default, deserialize_with = "de_choices")]
    pub choices: BTreeMap<String, String>,
    #[serde(default)]
    pub sub_fields: Vec<FieldDef>,
    #[serde(default)]
    pub return_format: ReturnFormat,
    #[serde(default = "default_true", deserialize_with = "de_bool_flexible")]
    pub allow_in_bindings: bool,
}

impl FieldDef {
    /// Construct a new field definition with sensible defaults.
    pub fn new(name: impl Into<String>, label: impl Into<String>, field_type: FieldType) -> Self {
        let name = sanitize_field_name(&name.into());
        let key = format!("field_{name}");
        let return_format = match field_type {
            FieldType::Image | FieldType::Link => ReturnFormat::Array,
            FieldType::PostObject => ReturnFormat::Id,
            _ => ReturnFormat::Value,
        };
        Self {
            key,
            name,
            label: label.into(),
            field_type,
            instructions: String::new(),
            required: false,
            default_value: None,
            placeholder: String::new(),
            choices: BTreeMap::new(),
            sub_fields: Vec::new(),
            return_format,
            allow_in_bindings: true,
        }
    }

    /// Normalize missing keys/names recursively after deserialization or form submission.
    pub fn normalize(&mut self, prefix: &str) {
        if self.name.is_empty() && !self.label.is_empty() {
            self.name = sanitize_field_name(&self.label);
        } else {
            self.name = sanitize_field_name(&self.name);
        }
        if self.key.is_empty() {
            self.key = if prefix.is_empty() {
                format!("field_{}", self.name)
            } else {
                format!("field_{prefix}_{}", self.name)
            };
        }
        if self.label.is_empty() {
            self.label = self.name.clone();
        }
        let child_prefix = self.name.clone();
        for sub in &mut self.sub_fields {
            sub.normalize(&child_prefix);
        }
    }
}

/// A Custom Fields Group containing fields and OR-of-ANDs location rules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldGroup {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub fields: Vec<FieldDef>,
    #[serde(default)]
    pub location: Vec<Vec<LocationRule>>,
    #[serde(default = "default_true", deserialize_with = "de_bool_flexible")]
    pub active: bool,
    #[serde(default)]
    pub menu_order: i32,
    #[serde(default, deserialize_with = "de_string_or_empty")]
    pub description: String,
    #[serde(default = "default_true", deserialize_with = "de_bool_flexible")]
    pub show_in_rest: bool,
    #[serde(skip)]
    pub source: GroupSource,
}

impl FieldGroup {
    /// Create a new active field group targeting a single post type.
    pub fn new(title: impl Into<String>, fields: Vec<FieldDef>) -> Self {
        let title = title.into();
        let slug = sanitize_field_name(&title);
        let key = format!("group_{slug}");
        let mut group = Self {
            key,
            title,
            fields,
            location: vec![vec![LocationRule {
                param: LocationParam::PostType,
                operator: LocationOperator::Equals,
                value: "post".into(),
            }]],
            active: true,
            menu_order: 0,
            description: String::new(),
            show_in_rest: true,
            source: GroupSource::Database,
        };
        group.normalize();
        group
    }

    /// Normalize group key and every field's key/name recursively.
    pub fn normalize(&mut self) {
        if self.key.is_empty() {
            let slug = sanitize_field_name(&self.title);
            self.key = if slug.is_empty() {
                "group_custom".into()
            } else {
                format!("group_{slug}")
            };
        }
        for field in &mut self.fields {
            field.normalize("");
        }
    }

    /// Evaluate ACF/SCF OR-of-ANDs location rules against `target`.
    pub fn matches(&self, target: &LocationTarget) -> bool {
        if !self.active || self.location.is_empty() {
            return false;
        }
        self.location.iter().any(|and_group| {
            !and_group.is_empty() && and_group.iter().all(|rule| rule.matches(target))
        })
    }

    /// Human-readable summary of location rules for the wp-admin table.
    pub fn location_summary(&self) -> String {
        if self.location.is_empty() {
            return "None".into();
        }
        self.location
            .iter()
            .filter(|g| !g.is_empty())
            .map(|and_group| {
                and_group
                    .iter()
                    .map(|r| format!("{} {} {}", r.param.as_str(), r.operator.as_str(), r.value))
                    .collect::<Vec<_>>()
                    .join(" AND ")
            })
            .collect::<Vec<_>>()
            .join(" OR ")
    }

    /// Find a top-level field by `name` or `key`.
    pub fn find_field(&self, name_or_key: &str) -> Option<&FieldDef> {
        self.fields
            .iter()
            .find(|f| f.name == name_or_key || f.key == name_or_key)
    }
}

/// Resolved attachment metadata for `Image` fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentInfo {
    pub id: i64,
    pub url: String,
    pub alt: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
}

/// Summary of a WordPress post for `PostObject` fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostSummary {
    pub id: i64,
    pub title: String,
    pub url: String,
    pub post_type: String,
    pub status: String,
}

/// Sanitize a field or group name into a lowercase ASCII identifier (`[a-z0-9_]`).
pub fn sanitize_field_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_underscore = false;
    for ch in raw.trim().chars() {
        let c = ch.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() {
            out.push(c);
            prev_underscore = false;
        } else if (c == '_' || c == '-' || c.is_whitespace()) && !prev_underscore && !out.is_empty()
        {
            out.push('_');
            prev_underscore = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    out
}

/// Parse choices entered as `"key : Label"` lines in the wp-admin builder.
pub fn parse_choices_text(raw: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            if !k.is_empty() {
                out.insert(
                    k.to_owned(),
                    if v.is_empty() {
                        k.to_owned()
                    } else {
                        v.to_owned()
                    },
                );
            }
        } else {
            out.insert(line.to_owned(), line.to_owned());
        }
    }
    out
}

/// Format choices map back to `"key : Label"` lines for editing in wp-admin.
pub fn format_choices_text(choices: &BTreeMap<String, String>) -> String {
    choices
        .iter()
        .map(|(k, v)| {
            if k == v {
                k.clone()
            } else {
                format!("{k} : {v}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parse either a single ACF/WPRS-CF JSON field group object or a JSON array of groups.
///
/// Tolerates extra ACF metadata properties (`position`, `style`, `label_placement`,
/// `instruction_placement`, `hide_on_screen`, `modified`, etc.) seamlessly.
pub fn parse_acf_json(raw: &str) -> Result<Vec<FieldGroup>, String> {
    let val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("Invalid JSON: {e}"))?;
    let mut groups: Vec<FieldGroup> = match val {
        serde_json::Value::Array(_) => {
            serde_json::from_value(val).map_err(|e| format!("Invalid field group array: {e}"))?
        }
        serde_json::Value::Object(_) => {
            let group: FieldGroup =
                serde_json::from_value(val).map_err(|e| format!("Invalid field group: {e}"))?;
            vec![group]
        }
        _ => return Err("Expected a JSON object or array of field groups.".into()),
    };
    for g in &mut groups {
        g.normalize();
        // Set ACF-style default return_format when Image/Link wasn't explicitly specified.
        fix_default_return_formats(&mut g.fields);
    }
    Ok(groups)
}

fn fix_default_return_formats(fields: &mut [FieldDef]) {
    for f in fields {
        if matches!(f.field_type, FieldType::Image | FieldType::Link)
            && f.return_format == ReturnFormat::Value
        {
            f.return_format = ReturnFormat::Array;
        }
        fix_default_return_formats(&mut f.sub_fields);
    }
}

/// Export a single [`FieldGroup`] as pretty-printed ACF-compatible JSON.
pub fn export_group_json(group: &FieldGroup) -> Result<String, String> {
    serde_json::to_string_pretty(group).map_err(|e| e.to_string())
}
