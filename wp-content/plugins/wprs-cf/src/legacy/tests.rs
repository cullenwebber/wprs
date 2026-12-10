use super::*;
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use wprs_formatting::{
    entities::EntityTables,
    escaping::EscapeContext,
    kses::{KsesContext, KsesState},
    protocols::{ProtocolContext, ProtocolState},
    url::UrlContext,
    utf8::Utf8Context,
};
use wprs_hooks::{HookContext, Hooks};
use wprs_options::{Flags, OptionError, OptionsContext, OptionsWriteContext, Rows};
use wprs_php::{Key, PhpArray, Value as PhpValue};
use wprs_sdk::cache::ObjectCache;
use wprs_sdk::{
    AdminPageRequest, AdminPageResponse, ExtensionContext, ExtensionRegistry, HostAttachmentInfo,
    HostPostSummary, MetaBoxPost, PluginHost, SharedStateMap,
};

struct TestCtx {
    hooks: Hooks<Self>,
    ext: ExtensionRegistry<Self>,
    cache: ObjectCache,
    entities: EntityTables,
    utf8_charset: Option<bool>,
    protocols: ProtocolState,
    kses: KsesState<OptionError>,
    options: HashMap<Vec<u8>, Vec<u8>>,
    postmeta: HashMap<(i64, String), String>,
    posts: HashMap<i64, PostSummary>,
    post_passwords: HashMap<i64, String>,
    page_templates: HashMap<i64, String>,
    attachments: HashMap<i64, AttachmentInfo>,
    current_post: Option<i64>,
    theme_dirs: Vec<PathBuf>,
    caps: HashSet<String>,
    shortcode_tags: Vec<String>,
    shared_state: SharedStateMap,
    post_type_calls: usize,
    post_meta_calls: usize,
    theme_dir_calls: usize,
}

impl Default for TestCtx {
    fn default() -> Self {
        let mut posts = HashMap::new();
        posts.insert(
            1,
            PostSummary {
                id: 1,
                title: "Hello world!".into(),
                url: "http://example.com/?p=1".into(),
                post_type: "post".into(),
                status: "publish".into(),
            },
        );
        posts.insert(
            2,
            PostSummary {
                id: 2,
                title: "Sample Page".into(),
                url: "http://example.com/?page_id=2".into(),
                post_type: "page".into(),
                status: "publish".into(),
            },
        );
        let mut attachments = HashMap::new();
        attachments.insert(
            42,
            AttachmentInfo {
                id: 42,
                url: "http://example.com/wp-content/uploads/hero.jpg".into(),
                alt: "Hero Banner".into(),
                title: "Hero Image".into(),
                width: 1200,
                height: 630,
            },
        );
        let mut caps = HashSet::new();
        caps.insert("manage_options".into());
        caps.insert("edit_posts".into());
        caps.insert("edit_pages".into());

        Self {
            hooks: Hooks::default(),
            ext: ExtensionRegistry::new(),
            cache: ObjectCache::default(),
            entities: EntityTables::default(),
            utf8_charset: Some(true),
            protocols: ProtocolState::default(),
            kses: KsesState::default(),
            options: HashMap::new(),
            postmeta: HashMap::new(),
            posts,
            post_passwords: HashMap::new(),
            page_templates: HashMap::new(),
            attachments,
            current_post: Some(1),
            theme_dirs: Vec::new(),
            caps,
            shortcode_tags: Vec::new(),
            shared_state: SharedStateMap::new(),
            post_type_calls: 0,
            post_meta_calls: 0,
            theme_dir_calls: 0,
        }
    }
}

impl ExtensionContext for TestCtx {
    fn extensions(&mut self) -> &mut ExtensionRegistry<Self> {
        &mut self.ext
    }
    fn extensions_ref(&self) -> &ExtensionRegistry<Self> {
        &self.ext
    }
    fn on_register_shortcode(&mut self, tag: &str) {
        self.shortcode_tags.push(tag.to_owned());
    }
}

impl HookContext for TestCtx {
    fn hooks(&mut self) -> &mut Hooks<Self> {
        &mut self.hooks
    }
}

impl Utf8Context for TestCtx {
    type Error = OptionError;
    fn blog_charset(&mut self) -> Result<PhpValue, Self::Error> {
        Ok(PhpValue::String(b"UTF-8".to_vec()))
    }
    fn cached_utf8_charset(&mut self) -> &mut Option<bool> {
        &mut self.utf8_charset
    }
}

impl EscapeContext for TestCtx {
    fn entity_tables(&self) -> &EntityTables {
        &self.entities
    }
}

impl ProtocolContext for TestCtx {
    fn protocol_state(&mut self) -> &mut ProtocolState {
        &mut self.protocols
    }
}

impl UrlContext for TestCtx {
    fn url_entity_tables(&self) -> &EntityTables {
        &self.entities
    }
}

impl KsesContext for TestCtx {
    fn kses_state(&mut self) -> &mut KsesState<Self::Error> {
        &mut self.kses
    }
}

impl wprs_formatting::OptionSanitizeContext for TestCtx {}

impl OptionsContext for TestCtx {
    fn cache(&mut self) -> &mut ObjectCache {
        &mut self.cache
    }
    fn option_flags(&self) -> Flags {
        Flags::default()
    }
    fn option_rows(&mut self, _autoload: Option<&[Vec<u8>]>) -> Result<Rows, OptionError> {
        Ok(self
            .options
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect())
    }
    fn option_rows_named(&mut self, names: &[Vec<u8>]) -> Result<Rows, OptionError> {
        Ok(names
            .iter()
            .filter_map(|n| self.options.get(n).map(|v| (n.clone(), v.clone())))
            .collect())
    }
    fn option_value(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>, OptionError> {
        Ok(self.options.get(name).cloned())
    }
}

impl OptionsWriteContext for TestCtx {
    fn insert_option_row(
        &mut self,
        name: &[u8],
        value: &[u8],
        _autoload: &[u8],
    ) -> Result<bool, OptionError> {
        if self.options.contains_key(name) {
            return Ok(false);
        }
        self.options.insert(name.to_vec(), value.to_vec());
        Ok(true)
    }
    fn update_option_row(
        &mut self,
        name: &[u8],
        value: &[u8],
        _autoload: Option<&[u8]>,
    ) -> Result<bool, OptionError> {
        let changed = self.options.get(name).map(Vec::as_slice) != Some(value);
        self.options.insert(name.to_vec(), value.to_vec());
        Ok(changed)
    }
    fn delete_option_row(&mut self, name: &[u8]) -> Result<bool, OptionError> {
        Ok(self.options.remove(name).is_some())
    }
    fn option_autoload(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>, OptionError> {
        Ok(self.options.contains_key(name).then(|| b"auto".to_vec()))
    }
    fn autoload_candidates(
        &mut self,
        names: &[Vec<u8>],
        _values: &[Vec<u8>],
    ) -> Result<Vec<Vec<u8>>, OptionError> {
        Ok(names
            .iter()
            .filter(|n| self.options.contains_key(*n))
            .cloned()
            .collect())
    }
    fn set_autoload_rows(
        &mut self,
        _names: &[Vec<u8>],
        _autoload: &[u8],
    ) -> Result<bool, OptionError> {
        Ok(true)
    }
}

impl PluginHost for TestCtx {
    fn host_site_url(&mut self) -> String {
        "http://example.com".into()
    }
    fn host_admin_url(&mut self, path: &str) -> String {
        format!("http://example.com/wp-admin/{path}")
    }
    fn host_current_user_can(&mut self, cap: &str) -> bool {
        self.caps.contains(cap)
    }
    fn host_create_nonce(&mut self, action: &str) -> String {
        format!("nonce:{action}")
    }
    fn host_verify_nonce(&mut self, nonce: &str, action: &str) -> bool {
        nonce == format!("nonce:{action}")
    }
    fn host_shared_state(&self) -> &SharedStateMap {
        &self.shared_state
    }
    fn host_current_post_id(&mut self) -> Option<i64> {
        self.current_post
    }
    fn host_post_type(&mut self, post_id: i64) -> Option<String> {
        self.post_type_calls += 1;
        self.posts.get(&post_id).map(|p| p.post_type.clone())
    }
    fn host_get_post_meta(&mut self, post_id: i64, key: &str) -> Option<String> {
        self.post_meta_calls += 1;
        if key == "_wp_page_template"
            && let Some(tpl) = self.page_templates.get(&post_id)
        {
            return Some(tpl.clone());
        }
        self.postmeta.get(&(post_id, key.to_owned())).cloned()
    }
    fn host_update_post_meta(
        &mut self,
        post_id: i64,
        key: &str,
        value: &str,
    ) -> Result<(), String> {
        self.postmeta
            .insert((post_id, key.to_owned()), value.to_owned());
        Ok(())
    }
    fn host_delete_post_meta(&mut self, post_id: i64, key: &str) -> Result<(), String> {
        self.postmeta.remove(&(post_id, key.to_owned()));
        Ok(())
    }
    fn host_attachment_info(&mut self, attachment_id: i64) -> Option<HostAttachmentInfo> {
        self.attachments
            .get(&attachment_id)
            .map(|a| HostAttachmentInfo {
                id: a.id,
                url: a.url.clone(),
                alt: a.alt.clone(),
                title: a.title.clone(),
                width: a.width,
                height: a.height,
            })
    }
    fn host_post_summary(&mut self, post_id: i64) -> Option<HostPostSummary> {
        self.posts.get(&post_id).map(|p| HostPostSummary {
            id: p.id,
            title: p.title.clone(),
            url: p.url.clone(),
            post_type: p.post_type.clone(),
            status: p.status.clone(),
        })
    }
    fn host_get_post(&mut self, post_id: i64) -> Option<PhpValue> {
        let pw = self.post_passwords.get(&post_id)?;
        let summary = self.posts.get(&post_id)?;
        let mut arr = PhpArray::new();
        arr.insert(Key::from_bytes(b"ID".to_vec()), PhpValue::Int(summary.id));
        arr.insert(
            Key::from_bytes(b"post_type".to_vec()),
            PhpValue::String(summary.post_type.as_bytes().to_vec()),
        );
        arr.insert(
            Key::from_bytes(b"post_status".to_vec()),
            PhpValue::String(summary.status.as_bytes().to_vec()),
        );
        arr.insert(
            Key::from_bytes(b"post_password".to_vec()),
            PhpValue::String(pw.as_bytes().to_vec()),
        );
        Some(PhpValue::Array(arr))
    }
    fn host_list_posts(&mut self, limit: usize) -> Vec<HostPostSummary> {
        let mut list: Vec<HostPostSummary> = self
            .posts
            .values()
            .map(|p| HostPostSummary {
                id: p.id,
                title: p.title.clone(),
                url: p.url.clone(),
                post_type: p.post_type.clone(),
                status: p.status.clone(),
            })
            .collect();
        list.sort_by_key(|p| p.id);
        list.truncate(limit);
        list
    }
    fn host_theme_json_dirs(&mut self) -> Vec<PathBuf> {
        self.theme_dir_calls += 1;
        self.theme_dirs.clone()
    }
}

fn all_17_fields_group() -> FieldGroup {
    let mut choices = BTreeMap::new();
    choices.insert("red".into(), "Red".into());
    choices.insert("blue".into(), "Blue".into());

    let mut f_select = FieldDef::new("color_select", "Color Select", FieldType::Select);
    f_select.choices = choices.clone();

    let mut f_checkbox = FieldDef::new("tags_check", "Tags", FieldType::Checkbox);
    f_checkbox.choices = choices.clone();

    let mut f_radio = FieldDef::new("priority", "Priority", FieldType::Radio);
    f_radio.choices = choices;

    let mut f_post = FieldDef::new("related_post", "Related Post", FieldType::PostObject);
    f_post.return_format = ReturnFormat::Object;

    let mut f_group = FieldDef::new("hero", "Hero", FieldType::Group);
    f_group.sub_fields = vec![
        FieldDef::new("title", "Hero Title", FieldType::Text),
        FieldDef::new("banner", "Hero Banner", FieldType::Image),
    ];

    let mut f_repeater = FieldDef::new("slides", "Slides", FieldType::Repeater);
    f_repeater.sub_fields = vec![
        FieldDef::new("caption", "Caption", FieldType::Text),
        FieldDef::new("active", "Active", FieldType::TrueFalse),
    ];

    FieldGroup::new(
        "All Seventeen Types",
        vec![
            FieldDef::new("subtitle", "Subtitle", FieldType::Text),
            FieldDef::new("summary", "Summary", FieldType::Textarea),
            FieldDef::new("price", "Price", FieldType::Number),
            FieldDef::new("contact_email", "Contact Email", FieldType::Email),
            FieldDef::new("website", "Website", FieldType::Url),
            FieldDef::new("rich_bio", "Rich Bio", FieldType::Wysiwyg),
            f_select,
            f_checkbox,
            f_radio,
            FieldDef::new("featured", "Featured", FieldType::TrueFalse),
            FieldDef::new("launch_date", "Launch Date", FieldType::Date),
            FieldDef::new("accent_color", "Accent Color", FieldType::Color),
            FieldDef::new("cover_image", "Cover Image", FieldType::Image),
            FieldDef::new("cta_link", "CTA Link", FieldType::Link),
            f_post,
            f_group,
            f_repeater,
        ],
    )
}

#[test]
fn all_17_field_types_round_trip_and_postmeta_conventions() {
    assert_eq!(FieldType::ALL.len(), 17);
    let mut cx = TestCtx::default();
    upsert_field_group(&mut cx, all_17_fields_group()).unwrap();

    update_field(&mut cx, "subtitle", &json!("Rust-Powered WP"), 1).unwrap();
    update_field(&mut cx, "summary", &json!("Line 1\nLine 2"), 1).unwrap();
    update_field(&mut cx, "price", &json!(49.95), 1).unwrap();
    update_field(&mut cx, "contact_email", &json!("hello@example.com"), 1).unwrap();
    update_field(&mut cx, "website", &json!("https://wordpress.org/"), 1).unwrap();
    update_field(
        &mut cx,
        "rich_bio",
        &json!("<p>Safe <strong>HTML</strong></p><script>alert(1)</script>"),
        1,
    )
    .unwrap();
    update_field(&mut cx, "color_select", &json!("blue"), 1).unwrap();
    update_field(&mut cx, "tags_check", &json!(["red", "blue"]), 1).unwrap();
    update_field(&mut cx, "priority", &json!("red"), 1).unwrap();
    update_field(&mut cx, "featured", &json!(true), 1).unwrap();
    update_field(&mut cx, "launch_date", &json!("2026-12-02"), 1).unwrap();
    update_field(&mut cx, "accent_color", &json!("#2271b1"), 1).unwrap();
    update_field(&mut cx, "cover_image", &json!(42), 1).unwrap();
    update_field(
        &mut cx,
        "cta_link",
        &json!({"title": "Read More", "url": "https://example.com/go", "target": "_blank"}),
        1,
    )
    .unwrap();
    update_field(&mut cx, "related_post", &json!(2), 1).unwrap();
    update_field(
        &mut cx,
        "hero",
        &json!({"title": "Welcome Home", "banner": 42}),
        1,
    )
    .unwrap();
    update_field(
        &mut cx,
        "slides",
        &json!([
            {"caption": "Slide One", "active": true},
            {"caption": "Slide Two", "active": false}
        ]),
        1,
    )
    .unwrap();

    // Verify ACF/SCF postmeta reference keys exist.
    assert_eq!(
        cx.cf_get_post_meta(1, "_subtitle").as_deref(),
        Some("field_subtitle")
    );
    assert_eq!(
        cx.cf_get_post_meta(1, "hero_title").as_deref(),
        Some("Welcome Home")
    );
    assert_eq!(cx.cf_get_post_meta(1, "slides").as_deref(), Some("2"));
    assert_eq!(
        cx.cf_get_post_meta(1, "slides_1_caption").as_deref(),
        Some("Slide Two")
    );

    // Verify typed retrieval for every field type.
    assert_eq!(
        get_field(&mut cx, "subtitle", 1),
        Some(json!("Rust-Powered WP"))
    );
    assert_eq!(
        get_field(&mut cx, "summary", 1),
        Some(json!("Line 1\nLine 2"))
    );
    assert_eq!(get_field(&mut cx, "price", 1), Some(json!(49.95)));
    assert_eq!(
        get_field(&mut cx, "contact_email", 1),
        Some(json!("hello@example.com"))
    );
    assert_eq!(
        get_field(&mut cx, "website", 1),
        Some(json!("https://wordpress.org/"))
    );
    let bio = get_field(&mut cx, "rich_bio", 1).unwrap();
    assert!(bio.as_str().unwrap().contains("<strong>HTML</strong>"));
    assert!(!bio.as_str().unwrap().contains("<script>"));
    assert_eq!(get_field(&mut cx, "color_select", 1), Some(json!("blue")));
    assert_eq!(
        get_field(&mut cx, "tags_check", 1),
        Some(json!(["red", "blue"]))
    );
    assert_eq!(get_field(&mut cx, "priority", 1), Some(json!("red")));
    assert_eq!(get_field(&mut cx, "featured", 1), Some(json!(true)));
    assert_eq!(
        get_field(&mut cx, "launch_date", 1),
        Some(json!("2026-12-02"))
    );
    assert_eq!(
        get_field(&mut cx, "accent_color", 1),
        Some(json!("#2271b1"))
    );
    assert_eq!(
        get_field(&mut cx, "cover_image", 1),
        Some(json!({
            "id": 42,
            "url": "http://example.com/wp-content/uploads/hero.jpg",
            "alt": "Hero Banner",
            "title": "Hero Image",
            "width": 1200,
            "height": 630
        }))
    );
    assert_eq!(
        get_field(&mut cx, "cta_link", 1),
        Some(json!({
            "title": "Read More",
            "url": "https://example.com/go",
            "target": "_blank"
        }))
    );
    assert_eq!(
        get_field(&mut cx, "related_post", 1),
        Some(json!({
            "id": 2,
            "title": "Sample Page",
            "url": "http://example.com/?page_id=2",
            "post_type": "page",
            "status": "publish"
        }))
    );
    assert_eq!(
        get_field(&mut cx, "hero.title", 1),
        Some(json!("Welcome Home"))
    );
    assert_eq!(
        get_field(&mut cx, "slides.0.caption", 1),
        Some(json!("Slide One"))
    );
    assert_eq!(get_field(&mut cx, "slides.1.active", 1), Some(json!(false)));

    // Shrinking repeater cleans up stale row meta.
    update_field(
        &mut cx,
        "slides",
        &json!([{"caption": "Only Slide", "active": true}]),
        1,
    )
    .unwrap();
    assert_eq!(cx.cf_get_post_meta(1, "slides_1_caption"), None);
    assert_eq!(
        get_field(&mut cx, "slides.0.caption", 1),
        Some(json!("Only Slide"))
    );

    // Delete field removes value & reference key.
    delete_field(&mut cx, "subtitle", 1).unwrap();
    assert_eq!(get_field(&mut cx, "subtitle", 1), None);
    assert_eq!(cx.cf_get_post_meta(1, "_subtitle"), None);
}

#[test]
fn acf_json_import_and_theme_json_discovery() {
    let acf_json = r#"{
        "key": "group_acf_demo",
        "title": "ACF Imported Group",
        "fields": [
            {
                "key": "field_event_date",
                "label": "Event Date",
                "name": "event_date",
                "type": "date_picker",
                "required": 1
            },
            {
                "key": "field_brand_hex",
                "label": "Brand Color",
                "name": "brand_hex",
                "type": "color_picker",
                "required": 0
            }
        ],
        "location": [
            [{"param": "post_type", "operator": "==", "value": "page"}]
        ],
        "menu_order": 5,
        "active": 1,
        "show_in_rest": 1
    }"#;
    let parsed = parse_acf_json(acf_json).unwrap();
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].key, "group_acf_demo");
    assert_eq!(parsed[0].fields[0].field_type, FieldType::Date);
    assert!(parsed[0].fields[0].required);
    assert_eq!(parsed[0].fields[1].field_type, FieldType::Color);
    assert!(!parsed[0].fields[1].required);

    // Theme JSON discovery from a temporary directory.
    let tmp = std::env::temp_dir().join(format!("wprs_cf_theme_json_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join("group_acf_demo.json"), acf_json).unwrap();

    let mut cx = TestCtx::default();
    cx.theme_dirs.push(tmp.clone());
    let loaded = load_all_field_groups(&mut cx);
    assert_eq!(loaded.len(), 1);
    assert!(loaded[0].source.is_read_only());
    assert_eq!(loaded[0].title, "ACF Imported Group");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn location_rules_post_type_page_template_and_options_page() {
    let mut g = FieldGroup::new(
        "Landing Page",
        vec![FieldDef::new("cta", "CTA", FieldType::Text)],
    );
    g.location = vec![
        vec![
            LocationRule {
                param: LocationParam::PostType,
                operator: LocationOperator::Equals,
                value: "page".into(),
            },
            LocationRule {
                param: LocationParam::PageTemplate,
                operator: LocationOperator::Equals,
                value: "template-landing.php".into(),
            },
        ],
        vec![LocationRule {
            param: LocationParam::PostType,
            operator: LocationOperator::NotEquals,
            value: "post".into(),
        }],
    ];

    assert!(!g.matches(&LocationTarget::for_post("post", "default")));
    assert!(g.matches(&LocationTarget::for_post("page", "template-landing.php")));
    assert!(g.matches(&LocationTarget::for_post("product", "default")));

    let mut opt_g = FieldGroup::new(
        "Site Options",
        vec![FieldDef::new("footer_note", "Footer Note", FieldType::Text)],
    );
    opt_g.location = vec![vec![LocationRule {
        param: LocationParam::OptionsPage,
        operator: LocationOperator::Equals,
        value: "theme-settings".into(),
    }]];
    assert!(opt_g.matches(&LocationTarget::for_options_page("theme-settings")));
    assert!(!opt_g.matches(&LocationTarget::for_post("post", "default")));

    let mut cx = TestCtx::default();
    upsert_field_group(&mut cx, opt_g).unwrap();
    update_field(
        &mut cx,
        "footer_note",
        &json!("Copyright 2026"),
        OPTIONS_POST_ID,
    )
    .unwrap();
    assert_eq!(
        get_field(&mut cx, "footer_note", OPTIONS_POST_ID),
        Some(json!("Copyright 2026"))
    );
}

#[test]
fn block_bindings_shortcodes_and_xss_escaping() {
    let mut cx = TestCtx::default();
    super::register(&mut cx);
    upsert_field_group(&mut cx, all_17_fields_group()).unwrap();

    update_field(
        &mut cx,
        "subtitle",
        &json!("Hello <script>evil()</script>"),
        1,
    )
    .unwrap();
    update_field(
        &mut cx,
        "rich_bio",
        &json!("<p>Ok <em>italic</em></p><img src=x onerror=alert(1)>"),
        1,
    )
    .unwrap();
    update_field(
        &mut cx,
        "hero",
        &json!({"title": "Hero <b>Text</b>", "banner": 42}),
        1,
    )
    .unwrap();
    update_field(
        &mut cx,
        "cta_link",
        &json!({"title": "Click", "url": "https://example.com", "target": "_blank"}),
        1,
    )
    .unwrap();

    // Block Binding wprs-cf/field & acf/field
    let src = cx
        .extensions_ref()
        .find_block_binding_source("wprs-cf/field")
        .unwrap();
    let mut args = PhpArray::new();
    args.insert(
        Key::from_bytes(b"key".to_vec()),
        PhpValue::String(b"hero.title".to_vec()),
    );
    let mut bctx = PhpArray::new();
    bctx.insert(Key::from_bytes(b"postId".to_vec()), PhpValue::Int(1));
    let bound = (src.get_value)(&mut cx, &args, &bctx, "content").unwrap();
    assert_eq!(
        bound,
        PhpValue::String(b"Hero &lt;b&gt;Text&lt;/b&gt;".to_vec())
    );

    // Image URL & alt binding
    let mut img_args = PhpArray::new();
    img_args.insert(
        Key::from_bytes(b"key".to_vec()),
        PhpValue::String(b"hero.banner".to_vec()),
    );
    assert_eq!(
        (src.get_value)(&mut cx, &img_args, &bctx, "url"),
        Some(PhpValue::String(
            b"http://example.com/wp-content/uploads/hero.jpg".to_vec()
        ))
    );
    assert_eq!(
        (src.get_value)(&mut cx, &img_args, &bctx, "alt"),
        Some(PhpValue::String(b"Hero Banner".to_vec()))
    );

    // Link button url & text binding
    let acf_src = cx
        .extensions_ref()
        .find_block_binding_source("acf/field")
        .unwrap();
    let mut link_args = PhpArray::new();
    link_args.insert(
        Key::from_bytes(b"key".to_vec()),
        PhpValue::String(b"cta_link".to_vec()),
    );
    assert_eq!(
        (acf_src.get_value)(&mut cx, &link_args, &bctx, "url"),
        Some(PhpValue::String(b"https://example.com".to_vec()))
    );
    assert_eq!(
        (acf_src.get_value)(&mut cx, &link_args, &bctx, "text"),
        Some(PhpValue::String(b"Click".to_vec()))
    );

    // Shortcodes [wprs_cf] and [acf]: XSS-escaped text, KSES-sanitized wysiwyg.
    let sc = cx.extensions_ref().find_shortcode("wprs_cf").unwrap();
    let mut sc_atts = PhpArray::new();
    sc_atts.insert(
        Key::from_bytes(b"field".to_vec()),
        PhpValue::String(b"subtitle".to_vec()),
    );
    let rendered = (sc.callback)(&mut cx, &sc_atts, None, "wprs_cf");
    assert_eq!(rendered, "Hello &lt;script&gt;evil()&lt;/script&gt;");

    let acf_sc = cx.extensions_ref().find_shortcode("acf").unwrap();
    let mut bio_atts = PhpArray::new();
    bio_atts.insert(
        Key::from_bytes(b"field".to_vec()),
        PhpValue::String(b"rich_bio".to_vec()),
    );
    bio_atts.insert(
        Key::from_bytes(b"post_id".to_vec()),
        PhpValue::String(b"1".to_vec()),
    );
    let bio_html = (acf_sc.callback)(&mut cx, &bio_atts, None, "acf");
    assert!(bio_html.contains("<em>italic</em>"));
    assert!(!bio_html.contains("onerror"));
}

#[test]
fn rest_fields_respect_show_in_rest_and_accept_updates() {
    let mut cx = TestCtx::default();
    super::register(&mut cx);
    let mut g = FieldGroup::new(
        "Post Meta",
        vec![FieldDef::new("subtitle", "Subtitle", FieldType::Text)],
    );
    g.show_in_rest = true;
    upsert_field_group(&mut cx, g).unwrap();

    let fields = cx.extensions_ref().rest_post_fields_for("post");
    let wprs_cf_field = fields.iter().find(|f| f.field_name == "wprs_cf").unwrap();
    let update_cb = wprs_cf_field.update_callback.as_ref().unwrap();

    let mut payload = PhpArray::new();
    payload.insert(
        Key::from_bytes(b"subtitle".to_vec()),
        PhpValue::String(b"Updated via REST".to_vec()),
    );
    update_cb(&mut cx, 1, "post", &PhpValue::Array(payload)).unwrap();

    let read_val = (wprs_cf_field.get_callback)(&mut cx, 1, "post").unwrap();
    assert_eq!(
        integrations::php_to_json(&read_val),
        json!({"subtitle": "Updated via REST"})
    );

    // Setting show_in_rest = false hides the group from REST.
    let mut hidden = FieldGroup::new(
        "Post Meta",
        vec![FieldDef::new("subtitle", "Subtitle", FieldType::Text)],
    );
    hidden.key = "group_post_meta".into();
    hidden.show_in_rest = false;
    upsert_field_group(&mut cx, hidden).unwrap();
    assert!((wprs_cf_field.get_callback)(&mut cx, 1, "post").is_none());
}

#[test]
fn admin_ui_enforces_capabilities_csrf_nonces_and_escaping() {
    let mut cx = TestCtx::default();
    super::register(&mut cx);
    let page = cx.extensions_ref().find_admin_page("wprs-cf").unwrap();

    // Missing capability -> 403
    cx.caps.remove("manage_options");
    let denied = (page.handler)(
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

    // Restore capability; bad CSRF nonce on POST -> 403
    cx.caps.insert("manage_options".into());
    let mut bad_post = PhpArray::new();
    bad_post.insert(
        Key::from_bytes(b"_wpnonce".to_vec()),
        PhpValue::String(b"wrong".to_vec()),
    );
    bad_post.insert(
        Key::from_bytes(b"wprs_cf_action".to_vec()),
        PhpValue::String(b"save_group".to_vec()),
    );
    let bad_resp = (page.handler)(
        &mut cx,
        &AdminPageRequest {
            method: "POST".into(),
            post: bad_post,
            ..Default::default()
        },
    );
    assert!(matches!(
        bad_resp,
        AdminPageResponse::Error { status: 403, .. }
    ));

    // Valid CSRF nonce creates group with XSS title -> escaped in HTML output
    let nonce = cx.cf_create_nonce(admin_ui::ADMIN_NONCE_ACTION);
    let post = wprs_php::functions::parse_str_arrays(
        format!(
            "_wpnonce={nonce}&wprs_cf_action=save_group&group_title=Hero+%3Cscript%3Ex%3C%2Fscript%3E&group_active=1&group_show_in_rest=1&fields[0][label]=Tagline&fields[0][name]=tagline&fields[0][type]=text&location[0][0][param]=post_type&location[0][0][operator]=%3D%3D&location[0][0][value]=post"
        )
        .as_bytes(),
    );
    let saved = (page.handler)(
        &mut cx,
        &AdminPageRequest {
            method: "POST".into(),
            post,
            ..Default::default()
        },
    );
    assert!(matches!(saved, AdminPageResponse::Redirect(_)));

    let list = (page.handler)(
        &mut cx,
        &AdminPageRequest {
            method: "GET".into(),
            ..Default::default()
        },
    );
    let AdminPageResponse::Html(html) = list else {
        panic!("expected HTML list");
    };
    assert!(html.contains("&lt;script&gt;x&lt;/script&gt;"));
    assert!(!html.contains("<script>x</script>"));
}

#[test]
fn meta_box_renders_and_saves_with_nonce_check() {
    let mut cx = TestCtx::default();
    super::register(&mut cx);
    upsert_field_group(&mut cx, all_17_fields_group()).unwrap();

    let mb = cx.extensions_ref().meta_boxes_for("post").pop().unwrap();
    let html = (mb.render)(
        &mut cx,
        &MetaBoxPost {
            id: 1,
            post_type: "post".into(),
            post_status: "publish".into(),
            post_title: "Hello world!".into(),
            page_template: String::new(),
        },
    );
    assert!(html.contains("name=\"wprs_cf_nonce\""));
    assert!(html.contains("name=\"wprs_cf[subtitle]\""));
    assert!(html.contains("wprs-cf-repeater"));

    // Reject save with wrong nonce.
    let bad = wprs_php::functions::parse_str_arrays(b"wprs_cf_nonce=bad&wprs_cf[subtitle]=Nope");
    assert!(meta_box::handle_save_post(&mut cx, 1, &bad).is_err());

    // Accept save with valid nonce.
    let nonce = cx.cf_create_nonce(&meta_box::save_nonce_action(1));
    let good = wprs_php::functions::parse_str_arrays(
        format!("wprs_cf_nonce={nonce}&wprs_cf[subtitle]=SavedFromMetaBox&wprs_cf[featured]=1")
            .as_bytes(),
    );
    assert!(meta_box::handle_save_post(&mut cx, 1, &good).unwrap());
    assert_eq!(
        get_field(&mut cx, "subtitle", 1),
        Some(json!("SavedFromMetaBox"))
    );
    assert_eq!(get_field(&mut cx, "featured", 1), Some(json!(true)));
}

#[test]
fn return_formats_get_fields_and_admin_import_export_delete() {
    let mut cx = TestCtx::default();
    super::register(&mut cx);

    let mut img_url = FieldDef::new("thumb_url", "Thumb URL", FieldType::Image);
    img_url.return_format = ReturnFormat::Url;
    let mut img_id = FieldDef::new("thumb_id", "Thumb ID", FieldType::Image);
    img_id.return_format = ReturnFormat::Id;
    let mut post_id_only = FieldDef::new("ref_id", "Ref ID", FieldType::PostObject);
    post_id_only.return_format = ReturnFormat::Id;
    let mut sel_label = FieldDef::new("mood", "Mood", FieldType::Select);
    sel_label
        .choices
        .insert("happy".into(), "Very Happy".into());
    sel_label.return_format = ReturnFormat::Label;

    let g = FieldGroup::new("Formats", vec![img_url, img_id, post_id_only, sel_label]);
    upsert_field_group(&mut cx, g).unwrap();
    update_field(&mut cx, "thumb_url", &json!(42), 1).unwrap();
    update_field(&mut cx, "thumb_id", &json!(42), 1).unwrap();
    update_field(&mut cx, "ref_id", &json!(2), 1).unwrap();
    update_field(&mut cx, "mood", &json!("happy"), 1).unwrap();

    let all = get_fields(&mut cx, 1);
    assert_eq!(
        all.get("thumb_url"),
        Some(&json!("http://example.com/wp-content/uploads/hero.jpg"))
    );
    assert_eq!(all.get("thumb_id"), Some(&json!(42)));
    assert_eq!(all.get("ref_id"), Some(&json!(2)));
    assert_eq!(all.get("mood"), Some(&json!("Very Happy")));

    // Admin Export JSON download
    let page = cx.extensions_ref().find_admin_page("wprs-cf").unwrap();
    let export_resp = (page.handler)(
        &mut cx,
        &AdminPageRequest {
            method: "GET".into(),
            query: wprs_php::functions::parse_str_arrays(
                b"page=wprs-cf&action=export&key=group_formats",
            ),
            ..Default::default()
        },
    );
    let AdminPageResponse::Download {
        content_type,
        filename,
        body,
    } = export_resp
    else {
        panic!("expected Download response");
    };
    assert!(content_type.contains("application/json"));
    assert_eq!(filename, "group_formats.json");
    let exported = String::from_utf8(body).unwrap();
    assert!(exported.contains("\"group_formats\""));

    // Admin Delete Group
    let nonce = cx.cf_create_nonce(admin_ui::ADMIN_NONCE_ACTION);
    let del_resp = (page.handler)(
        &mut cx,
        &AdminPageRequest {
            method: "POST".into(),
            post: wprs_php::functions::parse_str_arrays(
                format!("_wpnonce={nonce}&wprs_cf_action=delete_group&group_key=group_formats")
                    .as_bytes(),
            ),
            ..Default::default()
        },
    );
    assert!(matches!(del_resp, AdminPageResponse::Redirect(_)));
    assert!(load_db_field_groups(&mut cx).is_empty());

    // Admin Import JSON re-imports the exported group cleanly
    let import_body = format!(
        "_wpnonce={nonce}&wprs_cf_action=import_json&import_json={}",
        String::from_utf8_lossy(&wprs_formatting::query_arg::urlencode(exported.as_bytes()))
    );
    let imp_resp = (page.handler)(
        &mut cx,
        &AdminPageRequest {
            method: "POST".into(),
            post: wprs_php::functions::parse_str_arrays(import_body.as_bytes()),
            ..Default::default()
        },
    );
    assert!(matches!(imp_resp, AdminPageResponse::Redirect(_)));
    assert_eq!(load_db_field_groups(&mut cx).len(), 1);
}

#[test]
fn admin_ui_tools_duplicate_and_toggle_work() {
    let mut cx = TestCtx::default();
    super::register(&mut cx);
    upsert_field_group(
        &mut cx,
        FieldGroup::new(
            "Hero Banner",
            vec![FieldDef::new("eyebrow", "Eyebrow", FieldType::Text)],
        ),
    )
    .unwrap();

    let page = cx.extensions_ref().find_admin_page("wprs-cf").unwrap();
    let nonce = cx.cf_create_nonce(admin_ui::ADMIN_NONCE_ACTION);

    // Tools screen renders Export & Import cards
    let tools_resp = (page.handler)(
        &mut cx,
        &AdminPageRequest {
            method: "GET".into(),
            query: wprs_php::functions::parse_str_arrays(b"page=wprs-cf&action=tools"),
            ..Default::default()
        },
    );
    let AdminPageResponse::Html(tools_html) = tools_resp else {
        panic!("expected HTML tools page");
    };
    assert!(tools_html.contains("Export Field Groups"));
    assert!(tools_html.contains("Import Field Groups"));
    assert!(tools_html.contains("Hero Banner"));

    // Duplicate group
    let dup_resp = (page.handler)(
        &mut cx,
        &AdminPageRequest {
            method: "POST".into(),
            post: wprs_php::functions::parse_str_arrays(
                format!(
                    "_wpnonce={nonce}&wprs_cf_action=duplicate_group&group_key=group_hero_banner"
                )
                .as_bytes(),
            ),
            ..Default::default()
        },
    );
    assert!(matches!(dup_resp, AdminPageResponse::Redirect(_)));
    let groups = load_db_field_groups(&mut cx);
    assert_eq!(groups.len(), 2);
    assert!(groups.iter().any(|g| g.title == "Hero Banner (Copy)"));

    // Toggle group active -> inactive
    let tog_resp = (page.handler)(
        &mut cx,
        &AdminPageRequest {
            method: "POST".into(),
            post: wprs_php::functions::parse_str_arrays(
                format!("_wpnonce={nonce}&wprs_cf_action=toggle_group&group_key=group_hero_banner")
                    .as_bytes(),
            ),
            ..Default::default()
        },
    );
    assert!(matches!(tog_resp, AdminPageResponse::Redirect(_)));
    let updated = load_db_field_groups(&mut cx)
        .into_iter()
        .find(|g| g.key == "group_hero_banner")
        .unwrap();
    assert!(!updated.active);
}

#[test]
fn security_blocks_protected_meta_and_private_post_reads() {
    let mut cx = TestCtx::default();
    super::register(&mut cx);
    let mut g = FieldGroup::new(
        "Public Group",
        vec![FieldDef::new("subtitle", "Subtitle", FieldType::Text)],
    );
    g.show_in_rest = true;
    upsert_field_group(&mut cx, g).unwrap();

    let mut hidden_g = FieldGroup::new(
        "Internal Group",
        vec![FieldDef::new(
            "internal_note",
            "Internal Note",
            FieldType::Text,
        )],
    );
    hidden_g.show_in_rest = false;
    upsert_field_group(&mut cx, hidden_g).unwrap();

    // Seed protected meta on post 1 and a private + draft post.
    cx.postmeta
        .insert((1, "_secret_token".into()), "top-secret".into());
    cx.postmeta
        .insert((1, "_wp_page_template".into()), "default".into());
    cx.posts.insert(
        10,
        PostSummary {
            id: 10,
            title: "Private Post".into(),
            url: "http://example.com/?p=10".into(),
            post_type: "post".into(),
            status: "private".into(),
        },
    );
    cx.posts.insert(
        11,
        PostSummary {
            id: 11,
            title: "Draft Post".into(),
            url: "http://example.com/?p=11".into(),
            post_type: "post".into(),
            status: "draft".into(),
        },
    );
    update_field(&mut cx, "subtitle", &json!("Private Secret"), 10).unwrap();
    update_field(&mut cx, "subtitle", &json!("Draft Secret"), 11).unwrap();
    update_field(
        &mut cx,
        "site_secret",
        &json!("Opt Secret"),
        OPTIONS_POST_ID,
    )
    .unwrap();

    // 1. Direct get_field / update_field / delete_field reject `_`-prefixed protected meta.
    assert_eq!(get_field(&mut cx, "_secret_token", 1), None);
    assert!(update_field(&mut cx, "_wp_page_template", &json!("evil.php"), 1).is_err());
    assert_eq!(
        cx.cf_get_post_meta(1, "_wp_page_template").as_deref(),
        Some("default")
    );
    assert!(delete_field(&mut cx, "_secret_token", 1).is_err());

    // 2. REST update_rest_fields rejects protected meta, unregistered keys, and non-REST groups.
    let mut bad_protected = PhpArray::new();
    bad_protected.insert(
        Key::from_bytes(b"_wp_page_template".to_vec()),
        PhpValue::String(b"evil.php".to_vec()),
    );
    assert!(
        integrations::update_rest_fields(&mut cx, 1, "post", &PhpValue::Array(bad_protected))
            .is_err()
    );

    let mut bad_unregistered = PhpArray::new();
    bad_unregistered.insert(
        Key::from_bytes(b"unregistered_meta".to_vec()),
        PhpValue::String(b"injected".to_vec()),
    );
    assert!(
        integrations::update_rest_fields(&mut cx, 1, "post", &PhpValue::Array(bad_unregistered))
            .is_err()
    );

    let mut bad_hidden_group = PhpArray::new();
    bad_hidden_group.insert(
        Key::from_bytes(b"internal_note".to_vec()),
        PhpValue::String(b"tampered".to_vec()),
    );
    assert!(
        integrations::update_rest_fields(&mut cx, 1, "post", &PhpValue::Array(bad_hidden_group))
            .is_err()
    );

    // 3. Unauthorized user cannot read private/draft posts or options via shortcode or block binding.
    cx.caps.clear();
    let mut sc_private = PhpArray::new();
    sc_private.insert(
        Key::from_bytes(b"field".to_vec()),
        PhpValue::String(b"subtitle".to_vec()),
    );
    sc_private.insert(
        Key::from_bytes(b"post_id".to_vec()),
        PhpValue::String(b"10".to_vec()),
    );
    assert_eq!(integrations::render_shortcode(&mut cx, &sc_private), "");

    let mut sc_draft = PhpArray::new();
    sc_draft.insert(
        Key::from_bytes(b"field".to_vec()),
        PhpValue::String(b"subtitle".to_vec()),
    );
    sc_draft.insert(
        Key::from_bytes(b"post_id".to_vec()),
        PhpValue::String(b"11".to_vec()),
    );
    assert_eq!(integrations::render_shortcode(&mut cx, &sc_draft), "");

    let mut sc_options = PhpArray::new();
    sc_options.insert(
        Key::from_bytes(b"field".to_vec()),
        PhpValue::String(b"site_secret".to_vec()),
    );
    sc_options.insert(
        Key::from_bytes(b"post_id".to_vec()),
        PhpValue::String(b"0".to_vec()),
    );
    assert_eq!(integrations::render_shortcode(&mut cx, &sc_options), "");

    let mut bb_args = PhpArray::new();
    bb_args.insert(
        Key::from_bytes(b"key".to_vec()),
        PhpValue::String(b"subtitle".to_vec()),
    );
    bb_args.insert(Key::from_bytes(b"post_id".to_vec()), PhpValue::Int(10));
    assert_eq!(
        integrations::resolve_block_binding(&mut cx, &bb_args, &PhpArray::new(), "content"),
        None
    );

    // Authorized user with read_private_posts CAN read private post via shortcode/block binding.
    cx.caps.insert("read_private_posts".into());
    assert_eq!(
        integrations::render_shortcode(&mut cx, &sc_private),
        "Private Secret"
    );
}

#[test]
fn legacy_field_group_cache_skips_io_when_empty_and_reuses_rest_post_type() {
    let mut cx = TestCtx::default();

    // First call populates the shared cache (0 legacy groups).
    assert_eq!(get_rest_fields_for_post_type(&mut cx, 1, "post"), None);
    assert_eq!(cx.theme_dir_calls, 1);
    assert_eq!(cx.post_type_calls, 0);
    assert_eq!(cx.post_meta_calls, 0);

    // Subsequent REST calls across many posts do zero theme-dir scans, zero post_type queries, and zero postmeta queries.
    cx.theme_dir_calls = 0;
    for post_id in [1, 2, 1, 2] {
        assert_eq!(
            get_rest_fields_for_post_type(&mut cx, post_id, "post"),
            None
        );
        assert_eq!(get_rest_fields(&mut cx, post_id), None);
    }
    assert_eq!(cx.theme_dir_calls, 0);
    assert_eq!(cx.post_type_calls, 0);
    assert_eq!(cx.post_meta_calls, 0);

    // Upserting a REST-visible group invalidates the cache immediately.
    let mut g = FieldGroup::new(
        "REST Cached",
        vec![FieldDef::new("subtitle", "Subtitle", FieldType::Text)],
    );
    g.show_in_rest = true;
    let saved = upsert_field_group(&mut cx, g).unwrap();
    update_field(&mut cx, "subtitle", &json!("Cached Hello"), 1).unwrap();

    // Passing `post_type` directly avoids querying `cf_post_type` and skips `_wp_page_template`.
    cx.post_type_calls = 0;
    cx.post_meta_calls = 0;
    let map = get_rest_fields_for_post_type(&mut cx, 1, "post").expect("rest fields returned");
    assert_eq!(map.get("subtitle"), Some(&json!("Cached Hello")));
    assert_eq!(cx.post_type_calls, 0);
    assert_eq!(
        cx.post_meta_calls, 1,
        "only the actual field postmeta key is read (no _wp_page_template)"
    );

    // Deleting the group invalidates the cache back to empty.
    assert!(delete_field_group(&mut cx, &saved.key).unwrap());
    assert_eq!(get_rest_fields_for_post_type(&mut cx, 1, "post"), None);

    // Compat registration uses shared shortcodes (not per-request individual registrations).
    register_compat(&mut cx);
    assert!(cx.extensions_ref().shortcodes.is_empty());
    assert!(cx.extensions_ref().has_shortcode("wprs_cf"));
}

#[test]
fn legacy_compat_enforces_allow_in_bindings_blocks_raw_postmeta_and_post_password() {
    let mut cx = TestCtx::default();
    super::register(&mut cx);

    let pub_field = FieldDef::new("pub_field", "Public Field", FieldType::Text);
    let mut hidden_field = FieldDef::new("hidden_field", "Hidden Field", FieldType::Text);
    hidden_field.allow_in_bindings = false;
    let g = FieldGroup::new("Compat Security Group", vec![pub_field, hidden_field]);
    upsert_field_group(&mut cx, g).unwrap();

    update_field(&mut cx, "pub_field", &json!("Public Value"), 1).unwrap();
    update_field(&mut cx, "hidden_field", &json!("No Bindings Secret"), 1).unwrap();
    // Unregistered non-`_` raw postmeta key (e.g. from another plugin or SCF field with allow_in_bindings=0).
    cx.postmeta
        .insert((1, "unregistered_secret".into()), "Raw Meta Secret".into());

    // Password-protected published post.
    cx.posts.insert(
        20,
        PostSummary {
            id: 20,
            title: "Password Protected".into(),
            url: "http://example.com/?p=20".into(),
            post_type: "post".into(),
            status: "publish".into(),
        },
    );
    cx.post_passwords.insert(20, "pw123".into());
    update_field(&mut cx, "pub_field", &json!("Locked Post Value"), 20).unwrap();

    // Unauthenticated visitor.
    cx.caps.clear();
    let sc_atts = |field: &str, post_id: &str| {
        let mut a = PhpArray::new();
        a.insert(
            Key::from_bytes(b"field".to_vec()),
            PhpValue::String(field.as_bytes().to_vec()),
        );
        a.insert(
            Key::from_bytes(b"post_id".to_vec()),
            PhpValue::String(post_id.as_bytes().to_vec()),
        );
        a
    };
    let bb_atts = |key: &str, post_id: i64| {
        let mut a = PhpArray::new();
        a.insert(
            Key::from_bytes(b"key".to_vec()),
            PhpValue::String(key.as_bytes().to_vec()),
        );
        a.insert(Key::from_bytes(b"post_id".to_vec()), PhpValue::Int(post_id));
        a
    };

    // Allowed registered field on public post works.
    assert_eq!(
        integrations::render_shortcode(&mut cx, &sc_atts("pub_field", "1")),
        "Public Value"
    );
    // allow_in_bindings=false is blocked in both [wprs_cf] and wprs-cf/field.
    assert_eq!(
        integrations::render_shortcode(&mut cx, &sc_atts("hidden_field", "1")),
        ""
    );
    assert_eq!(
        integrations::resolve_block_binding(
            &mut cx,
            &bb_atts("hidden_field", 1),
            &PhpArray::new(),
            "content"
        ),
        None
    );
    // Unregistered non-`_` raw postmeta is NOT readable via [wprs_cf], wprs-cf/field, or get_field.
    assert_eq!(get_field(&mut cx, "unregistered_secret", 1), None);
    assert_eq!(
        integrations::render_shortcode(&mut cx, &sc_atts("unregistered_secret", "1")),
        ""
    );
    assert_eq!(
        integrations::resolve_block_binding(
            &mut cx,
            &bb_atts("unregistered_secret", 1),
            &PhpArray::new(),
            "content"
        ),
        None
    );
    // Password-protected published post is blocked for unauthenticated visitors.
    assert_eq!(
        integrations::render_shortcode(&mut cx, &sc_atts("pub_field", "20")),
        ""
    );
    assert_eq!(
        integrations::resolve_block_binding(
            &mut cx,
            &bb_atts("pub_field", 20),
            &PhpArray::new(),
            "content"
        ),
        None
    );

    // Editor with edit_others_posts can read password-protected post, but allow_in_bindings=false stays blocked.
    cx.caps.insert("edit_others_posts".into());
    assert_eq!(
        integrations::render_shortcode(&mut cx, &sc_atts("pub_field", "20")),
        "Locked Post Value"
    );
    assert_eq!(
        integrations::render_shortcode(&mut cx, &sc_atts("hidden_field", "1")),
        ""
    );
}
