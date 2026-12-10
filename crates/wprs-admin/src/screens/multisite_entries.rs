//! Single-site behavior of multisite wp-admin entry points:
//! - wp-admin/ms-*.php (7 redirects to network_admin_url() == admin_url(), plus
//!   ms-delete-site.php which wp_die()s with "Multisite support is not enabled.")
//! - wp-admin/user/*.php (user/admin.php redirects to admin_url() on single-site)
//! - wp-admin/network/*.php (network/admin.php loads admin.php with network/menu.php
//!   capability checks, then wp_die()s with "Multisite support is not enabled.")
use super::Result;
use super::page;
use super::routes::Screen;
use crate::Ctx;
use wprs_feeds::Response;

pub(crate) const SCREENS: &[Screen] = &[
    // wp-admin/ms-*.php
    Screen::get("ms-admin.php", |ctx, p, _| ms_redirect(ctx, p, "")),
    Screen::get("ms-delete-site.php", |ctx, p, _| ms_disabled_die(ctx, p)),
    Screen::get("ms-edit.php", |ctx, p, _| ms_redirect(ctx, p, "")),
    Screen::get("ms-options.php", |ctx, p, _| {
        ms_redirect(ctx, p, "settings.php")
    }),
    Screen::get("ms-sites.php", |ctx, p, _| ms_redirect(ctx, p, "sites.php")),
    Screen::get("ms-themes.php", |ctx, p, _| {
        ms_redirect(ctx, p, "themes.php")
    }),
    Screen::get("ms-upgrade-network.php", |ctx, p, _| {
        ms_redirect(ctx, p, "upgrade.php")
    }),
    Screen::get("ms-users.php", |ctx, p, _| ms_redirect(ctx, p, "users.php")),
    // wp-admin/user/*.php (user/menu.php is in pre_admin::ENTRIES)
    Screen::get("user/about.php", |ctx, p, _| user_admin_redirect(ctx, p)),
    Screen::get("user/admin.php", |ctx, p, _| user_admin_redirect(ctx, p)),
    Screen::get("user/contribute.php", |ctx, p, _| {
        user_admin_redirect(ctx, p)
    }),
    Screen::get("user/credits.php", |ctx, p, _| user_admin_redirect(ctx, p)),
    Screen::get("user/freedoms.php", |ctx, p, _| user_admin_redirect(ctx, p)),
    Screen::get("user/index.php", |ctx, p, _| user_admin_redirect(ctx, p)),
    Screen::get("user/privacy.php", |ctx, p, _| user_admin_redirect(ctx, p)),
    Screen::get("user/profile.php", |ctx, p, _| user_admin_redirect(ctx, p)),
    Screen::get("user/user-edit.php", |ctx, p, _| {
        user_admin_redirect(ctx, p)
    }),
    // wp-admin/network/*.php (network/menu.php is in pre_admin::ENTRIES)
    Screen::get("network/about.php", network_admin),
    Screen::get("network/admin.php", network_admin),
    Screen::get("network/contribute.php", network_admin),
    Screen::get("network/credits.php", network_admin),
    Screen::get_post("network/edit.php", network_admin),
    Screen::get("network/freedoms.php", network_admin),
    Screen::get("network/index.php", network_admin),
    Screen::get("network/plugin-editor.php", network_admin),
    Screen::get("network/plugin-install.php", network_admin),
    Screen::get_post("network/plugins.php", network_admin),
    Screen::get("network/privacy.php", network_admin),
    Screen::get_post("network/profile.php", network_admin),
    Screen::get_post("network/settings.php", network_admin),
    Screen::get_post("network/setup.php", network_admin),
    Screen::get_post("network/site-info.php", network_admin),
    Screen::get_post("network/site-new.php", network_admin),
    Screen::get_post("network/site-settings.php", network_admin),
    Screen::get_post("network/site-themes.php", network_admin),
    Screen::get_post("network/site-users.php", network_admin),
    Screen::get_post("network/sites.php", network_admin),
    Screen::get("network/theme-editor.php", network_admin),
    Screen::get("network/theme-install.php", network_admin),
    Screen::get_post("network/themes.php", network_admin),
    Screen::get_post("network/update-core.php", network_admin),
    Screen::get("network/update.php", network_admin),
    Screen::get_post("network/upgrade.php", network_admin),
    Screen::get_post("network/user-edit.php", network_admin),
    Screen::get_post("network/user-new.php", network_admin),
    Screen::get_post("network/users.php", network_admin),
];

fn ms_redirect(ctx: &mut Ctx, pagenow: &'static str, target: &str) -> Result<Response> {
    let admin = match super::screens::bootstrap(ctx, pagenow, "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let headers = page::response_headers(ctx, &admin)?;
    let location = if ctx.is_multisite {
        super::multisite_ops::network_admin_url(ctx, target).into_bytes()
    } else {
        crate::login::admin_url(ctx, target, "admin")?
    };
    crate::login::redirect(ctx, headers, location, 302)
}

fn ms_disabled_die(ctx: &mut Ctx, pagenow: &'static str) -> Result<Response> {
    let admin = match super::screens::bootstrap(ctx, pagenow, "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    super::screens::die(ctx, &admin, "Multisite support is not enabled.", None, 500)
}

fn user_admin_redirect(ctx: &mut Ctx, pagenow: &'static str) -> Result<Response> {
    // wp-admin/user/menu.php grants 'exist' for index.php and profile.php and
    // registers no other pages, so user_can_access_admin_page() is always true
    // for any authenticated user. Passing the "user/..." pagenow keeps regular
    // wp-admin/menu.php from rejecting pages like user/index.php or user/profile.php.
    ms_redirect(ctx, pagenow, "")
}

fn can<C: wprs_auth::capabilities::CapabilityContext>(ctx: &mut C, cap: &str) -> Result<bool> {
    wprs_auth::capabilities::current_user_can(ctx, cap.as_bytes(), &[]).map_err(|e| e.to_string())
}

/// Capability check matching wp-admin/network/menu.php + wp-admin/includes/menu.php
/// (user_can_access_admin_page) on single-site before network/admin.php reaches
/// `if ( ! is_multisite() ) wp_die( ... )`.
fn network_menu_can_access<C: wprs_auth::capabilities::CapabilityContext>(
    ctx: &mut C,
    file: &str,
) -> Result<bool> {
    let base = file.strip_prefix("network/").unwrap_or(file);
    match base {
        "sites.php" | "site-info.php" | "site-users.php" | "site-themes.php"
        | "site-settings.php" => can(ctx, "manage_sites"),
        "site-new.php" => can(ctx, "create_sites"),
        "upgrade.php" => can(ctx, "upgrade_network"),
        "users.php" | "user-edit.php" => can(ctx, "manage_network_users"),
        "themes.php" => can(ctx, "manage_network_themes"),
        "plugins.php" => can(ctx, "manage_network_plugins"),
        "settings.php" | "edit.php" => can(ctx, "manage_network_options"),
        "setup.php" => {
            if ctx.is_multisite() {
                can(ctx, "manage_network")
            } else {
                can(ctx, "setup_network")
            }
        }
        "index.php" => {
            // wp-admin/network/menu.php + wp-admin/includes/menu.php:
            // $menu[2] requires 'manage_network'; $submenu['index.php'] has
            // 'index.php' ('read'), 'update-core.php' ($cap), and 'upgrade.php'
            // ('upgrade_network'). When 'index.php' is the only remaining submenu
            // item, includes/menu.php removes the redundant submenu and enforces
            // $menu[2]'s 'manage_network' capability instead.
            let has_other_sub = can(ctx, "update_core")?
                || can(ctx, "update_plugins")?
                || can(ctx, "update_themes")?
                || can(ctx, "update_languages")?
                || can(ctx, "upgrade_network")?;
            if has_other_sub {
                can(ctx, "read")
            } else {
                can(ctx, "manage_network")
            }
        }
        "update-core.php" => Ok(can(ctx, "update_core")?
            || can(ctx, "update_plugins")?
            || can(ctx, "update_themes")?
            || can(ctx, "update_languages")?),
        "user-new.php" => Ok(can(ctx, "manage_network_users")? && can(ctx, "create_users")?),
        "theme-install.php" => {
            let can_self = can(ctx, "install_themes")?;
            let has_other = can(ctx, "manage_network_themes")? || can(ctx, "edit_themes")?;
            Ok(can_self && has_other)
        }
        "theme-editor.php" => {
            let can_self = can(ctx, "edit_themes")?;
            let has_other = can(ctx, "manage_network_themes")? || can(ctx, "install_themes")?;
            Ok(can_self && has_other)
        }
        "plugin-install.php" => {
            let can_self = can(ctx, "install_plugins")?;
            let has_other = can(ctx, "manage_network_plugins")? || can(ctx, "edit_plugins")?;
            Ok(can_self && has_other)
        }
        "plugin-editor.php" => {
            let can_self = can(ctx, "edit_plugins")?;
            let has_other = can(ctx, "manage_network_plugins")? || can(ctx, "install_plugins")?;
            Ok(can_self && has_other)
        }
        _ => can(ctx, "manage_network"),
    }
}

fn network_admin(ctx: &mut Ctx, pagenow: &'static str, query: &str) -> Result<Response> {
    if !network_menu_can_access(ctx, pagenow)? {
        return super::screens::access_denied(ctx);
    }
    if ctx.is_multisite {
        return super::network_admin::serve_network_screen(ctx, pagenow, query);
    }
    ms_disabled_die(ctx, pagenow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use wprs_auth::capabilities::{
        CapConstants, CapError, CapPost, CapState, CapTerm, CapabilityContext, MetaKind,
    };
    use wprs_auth::roles::{RoleContext, RoleState};
    use wprs_cache::ObjectCache;
    use wprs_hooks::{HookContext, Hooks};
    use wprs_options::{Flags, OptionError, OptionsContext, Rows};
    use wprs_php::{Key, PhpArray, Value};

    struct MsCapCtx {
        hooks: Hooks<Self>,
        cache: ObjectCache,
        roles: RoleState,
        caps: CapState,
        options: HashMap<Vec<u8>, Vec<u8>>,
        sitemeta: HashMap<(i64, Vec<u8>), Vec<u8>>,
        user_meta: HashMap<(u64, Vec<u8>), Value>,
        logins: HashMap<u64, Vec<u8>>,
        current_user: u64,
        multisite: bool,
    }

    impl HookContext for MsCapCtx {
        fn hooks(&mut self) -> &mut Hooks<Self> {
            &mut self.hooks
        }
    }

    impl OptionsContext for MsCapCtx {
        fn cache(&mut self) -> &mut ObjectCache {
            &mut self.cache
        }
        fn option_flags(&self) -> Flags {
            Flags {
                multisite: self.multisite,
                ..Flags::default()
            }
        }
        fn option_rows(&mut self, _: Option<&[Vec<u8>]>) -> std::result::Result<Rows, OptionError> {
            Ok(self
                .options
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect())
        }
        fn option_rows_named(
            &mut self,
            names: &[Vec<u8>],
        ) -> std::result::Result<Rows, OptionError> {
            Ok(names
                .iter()
                .filter_map(|n| self.options.get(n).map(|v| (n.clone(), v.clone())))
                .collect())
        }
        fn option_value(
            &mut self,
            name: &[u8],
        ) -> std::result::Result<Option<Vec<u8>>, OptionError> {
            Ok(self.options.get(name).cloned())
        }
        fn network_option_value(
            &mut self,
            network_id: i64,
            name: &[u8],
        ) -> std::result::Result<Option<Vec<u8>>, OptionError> {
            Ok(self.sitemeta.get(&(network_id, name.to_vec())).cloned())
        }
    }

    impl RoleContext for MsCapCtx {
        fn role_state(&mut self) -> &mut RoleState {
            &mut self.roles
        }
        fn role_key(&self) -> String {
            "wp_user_roles".into()
        }
    }

    impl CapabilityContext for MsCapCtx {
        fn cap_state(&mut self) -> &mut CapState {
            &mut self.caps
        }
        fn cap_constants(&self) -> CapConstants {
            CapConstants::default()
        }
        fn current_user_id(&self) -> u64 {
            self.current_user
        }
        fn cap_key(&self) -> String {
            "wp_capabilities".into()
        }
        fn cap_post(&mut self, _id: u64) -> std::result::Result<Option<CapPost>, CapError> {
            Ok(None)
        }
        fn cap_comment_post_id(
            &mut self,
            _id: i64,
        ) -> std::result::Result<Option<Vec<u8>>, CapError> {
            Ok(None)
        }
        fn cap_term_rows(&mut self, _id: i64) -> std::result::Result<Vec<CapTerm>, CapError> {
            Ok(Vec::new())
        }
        fn cap_user_exists(&mut self, id: u64) -> std::result::Result<bool, CapError> {
            Ok(self.logins.contains_key(&id))
        }
        fn cap_meta(
            &mut self,
            kind: MetaKind,
            object_id: u64,
            meta_key: &[u8],
        ) -> std::result::Result<Option<Value>, CapError> {
            if kind == MetaKind::User {
                Ok(self.user_meta.get(&(object_id, meta_key.to_vec())).cloned())
            } else {
                Ok(None)
            }
        }
        fn is_multisite(&self) -> bool {
            self.multisite
        }
        fn cap_user_login(&mut self, id: u64) -> std::result::Result<Option<Vec<u8>>, CapError> {
            Ok(self.logins.get(&id).cloned())
        }
    }

    fn ms_test_ctx() -> MsCapCtx {
        let mut admin_caps = PhpArray::new();
        admin_caps.insert(
            Key::from_bytes(b"manage_options".to_vec()),
            Value::Bool(true),
        );
        admin_caps.insert(Key::from_bytes(b"read".to_vec()), Value::Bool(true));
        let mut admin_role = PhpArray::new();
        admin_role.insert(
            Key::from_bytes(b"name".to_vec()),
            Value::String(b"Administrator".to_vec()),
        );
        admin_role.insert(
            Key::from_bytes(b"capabilities".to_vec()),
            Value::Array(admin_caps),
        );

        let mut sub_caps = PhpArray::new();
        sub_caps.insert(Key::from_bytes(b"read".to_vec()), Value::Bool(true));
        let mut sub_role = PhpArray::new();
        sub_role.insert(
            Key::from_bytes(b"name".to_vec()),
            Value::String(b"Subscriber".to_vec()),
        );
        sub_role.insert(
            Key::from_bytes(b"capabilities".to_vec()),
            Value::Array(sub_caps),
        );

        let mut roles = PhpArray::new();
        roles.insert(
            Key::from_bytes(b"administrator".to_vec()),
            Value::Array(admin_role),
        );
        roles.insert(
            Key::from_bytes(b"subscriber".to_vec()),
            Value::Array(sub_role),
        );

        let mut options = HashMap::new();
        options.insert(
            b"wp_user_roles".to_vec(),
            wprs_php::encode_stored(&Value::Array(roles)).unwrap(),
        );

        let mut site_admins = PhpArray::new();
        site_admins.insert(Key::Int(0), Value::String(b"superadmin".to_vec()));
        let mut sitemeta = HashMap::new();
        sitemeta.insert(
            (1, b"site_admins".to_vec()),
            wprs_php::encode_stored(&Value::Array(site_admins)).unwrap(),
        );

        let mut logins = HashMap::new();
        logins.insert(1, b"superadmin".to_vec());
        logins.insert(2, b"siteadmin".to_vec());
        logins.insert(3, b"subscriber".to_vec());

        let mut u2_caps = PhpArray::new();
        u2_caps.insert(
            Key::from_bytes(b"administrator".to_vec()),
            Value::Bool(true),
        );
        let mut u3_caps = PhpArray::new();
        u3_caps.insert(Key::from_bytes(b"subscriber".to_vec()), Value::Bool(true));

        let mut user_meta = HashMap::new();
        user_meta.insert((2, b"wp_capabilities".to_vec()), Value::Array(u2_caps));
        user_meta.insert((3, b"wp_capabilities".to_vec()), Value::Array(u3_caps));

        MsCapCtx {
            hooks: Hooks::default(),
            cache: ObjectCache::default(),
            roles: RoleState::default(),
            caps: CapState::default(),
            options,
            sitemeta,
            user_meta,
            logins,
            current_user: 3,
            multisite: true,
        }
    }

    #[test]
    fn network_admin_denies_subscriber_and_site_admin_but_allows_super_admin() {
        let mut ctx = ms_test_ctx();
        let restricted_screens = [
            "network/user-edit.php",
            "network/edit.php",
            "network/site-info.php",
            "network/site-users.php",
            "network/site-themes.php",
            "network/site-settings.php",
            "network/setup.php",
            "network/profile.php",
            "network/admin.php",
            "network/upgrade.php",
        ];

        // Subscriber (user 3) denied on all network admin screens.
        ctx.current_user = 3;
        for screen in restricted_screens {
            assert!(
                !network_menu_can_access(&mut ctx, screen).unwrap(),
                "subscriber must be denied {screen}"
            );
        }

        // Regular site administrator (user 2, NOT super admin) denied on all network screens.
        ctx.current_user = 2;
        for screen in restricted_screens {
            assert!(
                !network_menu_can_access(&mut ctx, screen).unwrap(),
                "non-super-admin site administrator must be denied {screen}"
            );
        }

        // Super Admin (user 1) allowed on all network admin screens.
        ctx.current_user = 1;
        for screen in restricted_screens {
            assert!(
                network_menu_can_access(&mut ctx, screen).unwrap(),
                "super admin must be allowed {screen}"
            );
        }
    }
}
