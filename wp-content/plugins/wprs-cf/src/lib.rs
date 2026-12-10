#![forbid(unsafe_code)]
//! **Secure Custom Fields** (`wprs-plugin-cf`): a port of WordPress's Secure
//! Custom Fields 6.9.10 plugin to Rust.
//!
//! The module tree mirrors SCF's PHP tree: `includes/acf-field-functions.php`
//! is `includes::acf_field_functions`, `pro/options-page.php` is
//! `pro::options_page`. SCF's own `assets/` ship unchanged under this
//! plugin's `assets/`. `wp` holds the WordPress functions SCF calls, and
//! `legacy` the wprs-cf 1.x code that the upgrade migrates from. The plan,
//! lane split and decisions are in docs/scf-plan.md; the per-item status is
//! in docs/scf-parity.md.

pub mod includes;
pub mod legacy;
pub mod pro;
pub mod secure_custom_fields;
pub mod wp;

#[cfg(test)]
mod vectors;

pub use legacy::{
    AttachmentInfo, FieldDef, FieldGroup, FieldType, GroupSource, LocationOperator, LocationParam,
    LocationRule, LocationTarget, OPTION_FIELD_GROUPS, OPTIONS_POST_ID, OPTIONS_VALUE_PREFIX,
    PostSummary, ReturnFormat, WprsCfContext,
};

use wprs_sdk::{Plugin, PluginMeta};

/// Compiled-in Secure Custom Fields plugin (`wprs-cf/wprs-cf.php`).
#[derive(Debug, Default, Clone, Copy)]
pub struct WprsCfPlugin;

impl WprsCfPlugin {
    pub const SLUG: &'static str = "wprs-cf";
    pub const FILE: &'static str = "wprs-cf/wprs-cf.php";
    /// `ACF_VERSION`.
    pub const VERSION: &'static str = "6.9.10";
    pub const NAME: &'static str = "Secure Custom Fields";

    pub fn plugin_meta() -> PluginMeta {
        let mut meta = PluginMeta::new(Self::SLUG, Self::NAME, Self::VERSION)
            .with_file(Self::FILE)
            .with_upstream_slug(secure_custom_fields::UPSTREAM_DIR)
            .with_author("WordPress.org")
            .with_description(
                "Secure Custom Fields (SCF) offers an intuitive way for developers to enhance WordPress content management by adding extra fields and options without coding requirements.",
            )
            .with_text_domain("secure-custom-fields");
        meta.author_uri = "https://wordpress.org/".into();
        meta.plugin_uri = "https://developer.wordpress.org/secure-custom-fields/".into();
        meta
    }
}

impl<C: WprsCfContext + wp::ScfContext> Plugin<C> for WprsCfPlugin {
    fn meta(&self) -> PluginMeta {
        Self::plugin_meta()
    }

    fn load(&self, cx: &mut C) {
        secure_custom_fields::boot(cx);
        legacy::upgrade::maybe_migrate(cx);
        legacy::register_compat(cx);
    }
}
