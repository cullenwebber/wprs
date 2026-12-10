//! Common imports for WPRS plugins and themes (`use wprs_sdk::prelude::*;`).

pub use crate::extensions::{
    AdminPageMeta, AdminPageRegistration, AdminPageRequest, AdminPageResponse, BlockBindingSource,
    CliCommandRegistration, CronTaskRegistration, DynamicBlockRegistration, DynamicBlockRenderFn,
    ExtensionContext, ExtensionRegistry, FrontendRouteRegistration, HostUserInfo, MetaBoxPost,
    MetaBoxRegistration, PluginFrontendRequest, PluginFrontendResponse, PluginHost,
    PluginRestRequest, PluginRestResponse, RestPostFieldRegistration, RestRouteRegistration,
    SharedDynamicBlockGroup, SharedShortcodeGroup, ShortcodeRegistration, register_admin_page,
    register_block_bindings_source, register_cli_command, register_cron_task,
    register_dynamic_block, register_frontend_route, register_frontend_route_matching,
    register_meta_box, register_rest_post_field, register_rest_route,
    register_shared_dynamic_blocks, register_shared_shortcodes, register_shortcode,
};
pub use crate::formatting::{
    absint, esc_attr, esc_html, esc_textarea, esc_url, sanitize_key, sanitize_text_field,
    sanitize_title, str_word_count, wp_strip_all_tags,
};
pub use crate::hooks::{
    self, ActionHook, FilterHook, HookHandle, HookValue, add_action, add_action_dynamic,
    add_action_with_args, add_filter, add_filter_dynamic, add_filter_with_args, apply_filters,
    apply_filters_dynamic, current_filter, did_action, did_filter, do_action, do_action_dynamic,
    doing_filter, has_action, has_filter, remove_action, remove_filter, remove_hook,
};
pub use crate::options::{
    add_option, delete_option, delete_transient, get_option, get_option_as, get_transient,
    set_transient, update_option,
};
pub use crate::plugin::{Plugin, PluginError, PluginMeta, PluginRegistry, SDK_VERSION};
pub use crate::{define_action_hook, define_filter_hook};
pub use wprs_php::{Key, PhpArray, Value};
