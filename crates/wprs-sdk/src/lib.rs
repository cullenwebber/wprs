#![forbid(unsafe_code)]
//! WPRS Plugin and Theme SDK (`wprs-sdk`, SPEC §9).
//!
//! Provides WordPress-named APIs with typed hooks, plugin lifecycle traits,
//! panic-isolated execution boundaries, and direct re-exports of core crates.

pub mod extensions;
pub mod formatting;
pub mod hooks;
pub mod options;
pub mod plugin;
pub mod prelude;

// Re-export core crates so plugins only need `wprs-sdk` in Cargo.toml.
pub use wprs_auth as auth;
pub use wprs_cache as cache;
pub use wprs_formatting as core_formatting;
pub use wprs_hooks as core_hooks;
pub use wprs_mail as mail;
pub use wprs_model as model;
pub use wprs_options as core_options;
pub use wprs_php as php;
pub use wprs_query as query;
pub use wprs_theme as theme;

pub use extensions::{
    AdminPageHandler, AdminPageMeta, AdminPageRegistration, AdminPageRequest, AdminPageResponse,
    AjaxActionRegistration, BlockBindingSource, BlockBindingValueFn, CliArgs, CliCommandHandler,
    CliCommandRegistration, CliOutcome, CronTaskHandler, CronTaskRegistration,
    DashboardWidgetRegistration, DashboardWidgetRenderFn, DiscoveredExtension,
    DynamicBlockRegistration, DynamicBlockRenderFn, ExtensionContext, ExtensionRegistry,
    ExternalCartFee, ExternalCartFeesRegistry, ExternalGatewayRegistry, ExternalGatewaySpec,
    FrontendRouteHandler, FrontendRouteRegistration, HostAttachmentInfo, HostDbField, HostDbRow,
    HostHttpRequest, HostHttpResponse, HostPostSummary, HostUserInfo, MailHandlerFn, MetaBoxPost,
    MetaBoxRegistration, MetaBoxRenderFn, MetaBoxSaveFn, PatternRestRouteHandler,
    PatternRestRouteRegistration, PluginAjaxHandler, PluginAjaxRequest, PluginFrontendRequest,
    PluginFrontendResponse, PluginHost, PluginRestRequest, PluginRestResponse, RequestSurface,
    RestPostFieldGetFn, RestPostFieldRegistration, RestPostFieldUpdateFn, RestRouteHandler,
    RestRouteRegistration, RestRouteRequest, RestRouteResponse, RouteCaptures,
    SecurityFailureOutcome, SecurityGate, SecurityPolicy, SharedDynamicBlockGroup,
    SharedShortcodeGroup, SharedStateMap, ShortcodeCallback, ShortcodeRegistration,
    StructuredCliCommandHandler, StructuredCliCommandRegistration, match_route_pattern,
    register_admin_page, register_ajax_action, register_block_bindings_source,
    register_cli_command, register_cron_task, register_dashboard_widget, register_dynamic_block,
    register_frontend_route, register_frontend_route_matching, register_meta_box,
    register_rest_pattern_route, register_rest_post_field, register_rest_route,
    register_shared_dynamic_blocks, register_shared_shortcodes, register_shortcode,
    register_structured_cli_command, set_mail_handler, set_security_gate, set_security_policy,
};
pub use plugin::{Plugin, PluginError, PluginMeta, PluginRegistry, SDK_VERSION, is_sdk_compatible};

#[cfg(test)]
mod tests {
    use super::prelude::*;
    use std::{collections::HashMap, sync::Arc};
    use wprs_cache::ObjectCache;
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
    use wprs_php::Value;

    /// Minimal in-memory request context used to exercise SDK plugins in tests.
    struct TestCtx {
        hooks: Hooks<Self>,
        cache: ObjectCache,
        entities: EntityTables,
        utf8_charset: Option<bool>,
        protocols: ProtocolState,
        kses: KsesState<OptionError>,
        options: HashMap<Vec<u8>, Vec<u8>>,
        is_singular_post: bool,
    }

    impl Default for TestCtx {
        fn default() -> Self {
            Self {
                hooks: Hooks::default(),
                cache: ObjectCache::default(),
                entities: EntityTables::default(),
                utf8_charset: Some(true),
                protocols: ProtocolState::default(),
                kses: KsesState::default(),
                options: HashMap::new(),
                is_singular_post: true,
            }
        }
    }

    impl HookContext for TestCtx {
        fn hooks(&mut self) -> &mut Hooks<Self> {
            &mut self.hooks
        }
    }

    impl Utf8Context for TestCtx {
        type Error = OptionError;
        fn blog_charset(&mut self) -> Result<Value, Self::Error> {
            Ok(Value::String(b"UTF-8".to_vec()))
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

    /// Sample plugin from SPEC §9.4 (`ReadingTime`).
    struct ReadingTime;

    impl Plugin<TestCtx> for ReadingTime {
        fn meta(&self) -> PluginMeta {
            PluginMeta::new("reading-time", "Reading Time", "1.0.0")
                .with_description("Prepends an estimated reading time to posts.")
                .with_text_domain("reading-time")
        }

        fn activate(&self, cx: &mut TestCtx) {
            let _ = add_option(cx, "reading_time_wpm", 200u32);
        }

        fn load(&self, cx: &mut TestCtx) {
            add_filter(cx, hooks::THE_CONTENT, 20, |cx, content: String| {
                if !cx.is_singular_post {
                    return content;
                }
                let wpm: u32 = get_option_as(cx, "reading_time_wpm").unwrap_or(200);
                let words = str_word_count(&wp_strip_all_tags(&content, true)) as u32;
                let minutes = words.max(1).div_ceil(wpm.max(1));
                let label = if minutes == 1 {
                    "1 minute read".to_string()
                } else {
                    format!("{minutes} minutes read")
                };
                let escaped = esc_html(cx, &label).unwrap_or(label);
                format!("<p class=\"reading-time\">{escaped}</p>{content}")
            });
        }
    }

    #[test]
    fn reading_time_sample_plugin_end_to_end() {
        let mut registry = PluginRegistry::<TestCtx>::new();
        registry.register(Arc::new(ReadingTime)).unwrap();
        assert_eq!(registry.len(), 1);

        let mut cx = TestCtx::default();
        registry
            .activate("reading-time/reading-time.php", &mut cx)
            .unwrap();
        assert_eq!(
            get_option_as::<_, u32>(&mut cx, "reading_time_wpm"),
            Some(200)
        );

        let errors = registry.load_active(&["reading-time/reading-time.php".into()], &mut cx);
        assert!(errors.is_empty());

        let rendered = apply_filters(
            &mut cx,
            hooks::THE_CONTENT,
            "<p>Hello WPRS world!</p>".to_string(),
            &[],
        );
        assert_eq!(
            rendered,
            "<p class=\"reading-time\">1 minute read</p><p>Hello WPRS world!</p>"
        );
    }

    #[test]
    fn hook_handle_removal_and_priority_order() {
        let mut cx = TestCtx::default();
        let h1 = add_filter(&mut cx, hooks::THE_TITLE, 20, |_cx, title: String| {
            format!("{title} [late]")
        });
        let _h2 = add_filter(&mut cx, hooks::THE_TITLE, 5, |_cx, title: String| {
            format!("[early] {title}")
        });
        assert_eq!(
            apply_filters(&mut cx, hooks::THE_TITLE, "Post".into(), &[]),
            "[early] Post [late]"
        );
        assert!(remove_hook(&mut cx, &h1));
        assert_eq!(
            apply_filters(&mut cx, hooks::THE_TITLE, "Post".into(), &[]),
            "[early] Post"
        );
        assert_eq!(did_filter(&mut cx, hooks::THE_TITLE.name), 2);
    }

    #[test]
    fn plugin_registry_rejects_duplicates_and_incompatible_sdk() {
        struct BadSdk;
        impl Plugin<TestCtx> for BadSdk {
            fn meta(&self) -> PluginMeta {
                PluginMeta::new("bad-sdk", "Bad SDK", "1.0.0").with_sdk_version("9.0.0")
            }
            fn load(&self, _cx: &mut TestCtx) {}
        }

        let mut registry = PluginRegistry::<TestCtx>::new();
        assert!(matches!(
            registry.register(Arc::new(BadSdk)),
            Err(PluginError::IncompatibleSdk { .. })
        ));
        registry.register(Arc::new(ReadingTime)).unwrap();
        assert!(matches!(
            registry.register(Arc::new(ReadingTime)),
            Err(PluginError::DuplicateSlug(_))
        ));
    }

    #[test]
    fn plugin_panic_is_isolated() {
        struct Panicky;
        impl Plugin<TestCtx> for Panicky {
            fn meta(&self) -> PluginMeta {
                PluginMeta::new("panicky", "Panicky", "0.1.0")
            }
            fn load(&self, _cx: &mut TestCtx) {
                panic!("boom inside plugin load");
            }
        }

        let mut registry = PluginRegistry::<TestCtx>::new();
        registry.register(Arc::new(Panicky)).unwrap();
        registry.register(Arc::new(ReadingTime)).unwrap();

        let mut cx = TestCtx::default();
        let errors = registry.load_active(
            &[
                "panicky/panicky.php".into(),
                "reading-time/reading-time.php".into(),
            ],
            &mut cx,
        );
        assert_eq!(errors.len(), 1);
        assert!(matches!(
            &errors[0],
            PluginError::Panicked {
                slug,
                phase: "load",
                message,
            } if slug == "panicky" && message.contains("boom inside plugin load")
        ));
        // ReadingTime still loaded cleanly after Panicky panicked.
        assert!(has_filter(&mut cx, hooks::THE_CONTENT.name));
    }

    #[test]
    fn apply_filters_short_circuits_unobserved_hooks_and_string_from_value_handles_utf8() {
        #[derive(Debug, PartialEq, Eq)]
        struct MustNotMarshal(&'static str);

        impl hooks::HookValue for MustNotMarshal {
            fn from_value(_: Value) -> Self {
                panic!("from_value must not run when hook is unobserved");
            }
            fn into_value(self) -> Value {
                panic!("into_value must not run when hook is unobserved");
            }
        }

        const UNOBSERVED: hooks::FilterHook<MustNotMarshal> =
            hooks::FilterHook::new("wprs_unobserved_test_hook");

        let mut cx = TestCtx::default();
        let out = apply_filters(&mut cx, UNOBSERVED, MustNotMarshal("kept"), &[]);
        assert_eq!(out, MustNotMarshal("kept"));
        assert_eq!(did_filter(&mut cx, UNOBSERVED.name), 1);

        assert_eq!(
            <String as hooks::HookValue>::from_value(Value::String(b"hello world".to_vec())),
            "hello world"
        );
        assert_eq!(
            <String as hooks::HookValue>::from_value(Value::String(vec![b'a', 0xff, b'b'])),
            "a\u{FFFD}b"
        );
    }
}
