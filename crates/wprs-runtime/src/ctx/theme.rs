use crate::*;

impl wprs_theme::ThemeContext for Ctx {
    fn theme_state(&mut self) -> &mut wprs_theme::ThemeState {
        &mut self.theme
    }
    fn site_icon_attachment_url(
        &mut self,
        url: Vec<u8>,
    ) -> Result<Vec<u8>, wprs_theme::ThemeError> {
        if self.is_ssl() {
            login::set_url_scheme(self, &url, Some("https"))
                .map_err(wprs_theme::ThemeError::Unsupported)
        } else {
            Ok(url)
        }
    }
    fn public_icon_svg(&self, name: &str, class: &str, label: &str) -> Option<String> {
        let registry = wprs_admin::icons::default_icons_registry();
        let def = registry.get_registered_icon(name)?;
        if let Some(col) = registry.get_icon_collection(&def.collection)
            && !col.public
        {
            return None;
        }
        let svg = registry.render_icon(
            name,
            &wprs_admin::icons::IconRenderArgs {
                size: None,
                class: class.to_owned(),
                label: label.to_owned(),
            },
        );
        (!svg.is_empty()).then_some(svg)
    }
    fn navigation_fallback(&mut self) -> Result<Option<i64>, wprs_theme::ThemeError> {
        wprs_rest::navigation_fallback::get_fallback(self).map_err(|error| match error {
            wprs_rest::RestError::Unsupported(part) => wprs_theme::ThemeError::Unsupported(part),
            wprs_rest::RestError::Database => wprs_theme::ThemeError::Unsupported(
                "database error creating the navigation fallback".into(),
            ),
        })
    }
    fn install_root(&self) -> Option<Vec<u8>> {
        let root = crate::login::INSTALL_ROOT.get()?;
        let mut root = root.to_string_lossy().into_owned().into_bytes();
        if !root.ends_with(b"/") {
            root.push(b'/');
        }
        Some(root)
    }
    fn request_cookies(&self) -> Vec<(Vec<u8>, Vec<u8>)> {
        self.cookies.clone()
    }
    fn custom_login_slug(&self) -> Option<&str> {
        self.plugin_extensions
            .security_policy
            .as_ref()
            .and_then(|p| p.custom_login_slug.as_deref())
    }
    fn request_time(&self) -> Result<i64, wprs_theme::ThemeError> {
        wprs_options::transients::TransientContext::unix_time(self)
            .map_err(wprs_theme::ThemeError::Option)
    }
    fn theme_user_can_richedit(&mut self) -> Result<bool, wprs_theme::ThemeError> {
        let user_id = wprs_auth::capabilities::CapabilityContext::current_user_id(self);
        if user_id == 0 {
            return Err(wprs_theme::ThemeError::Unsupported(
                "user_can_richedit() for a logged-out request".into(),
            ));
        }
        crate::admin::edit_form_blocks::user_can_richedit_for(self, user_id)
            .map_err(|e| wprs_theme::ThemeError::Unsupported(e.to_string()))
    }
    fn theme_can(
        &mut self,
        cap: &str,
        args: &[wprs_php::Value],
    ) -> Result<bool, wprs_theme::ThemeError> {
        wprs_auth::capabilities::current_user_can(self, cap.as_bytes(), args)
            .map_err(|e| wprs_theme::ThemeError::Unsupported(e.to_string()))
    }
    fn theme_nonce(&mut self, action: &[u8]) -> Result<Vec<u8>, wprs_theme::ThemeError> {
        let site = option_text(self, "siteurl");
        let names = wprs_auth::cookie::CookieNames::new(&site);
        let cookie = self
            .cookies
            .iter()
            .find(|(n, _)| n == names.logged_in.as_bytes())
            .map(|(_, v)| v.clone());
        let token = wprs_auth::cookie::session_token(cookie.as_deref());
        wprs_auth::cookie::wp_create_nonce(
            self,
            &wprs_php::Value::String(action.to_vec()),
            self.current_user,
            &token,
        )
        .map_err(|e| wprs_theme::ThemeError::Unsupported(e.to_string()))
    }
    fn classic_themes(&self) -> &'static [&'static dyn wprs_theme::classic::Theme<Self>] {
        crate::classic_themes()
    }
    fn installed_classic_theme_names(&self) -> &[String] {
        crate::admin::INSTALLED_CLASSIC_THEMES
            .get()
            .map_or(&[], Vec::as_slice)
    }
    fn check_theme_switched(&mut self) -> Result<(), wprs_theme::ThemeError> {
        crate::admin::check_theme_switched(self).map_err(wprs_theme::ThemeError::Unsupported)
    }
    fn theme_hash(&mut self, data: &[u8]) -> Result<Vec<u8>, wprs_theme::ThemeError> {
        wprs_auth::cookie::wp_hash(self, data, "auth")
            .map(String::into_bytes)
            .map_err(|e| wprs_theme::ThemeError::Unsupported(e.to_string()))
    }
    fn styles_for_blocks_verified(&mut self, hash: &str) -> bool {
        self.runtime_cache.options_cache_enabled()
            && !self.installing
            && !self.local_option_writes
            && !self.connection.is_dirty_session()
            && self
                .runtime_cache
                .is_styles_for_blocks_verified(self.blog_id, hash)
    }
    fn mark_styles_for_blocks_verified(&mut self, hash: &str) {
        if self.runtime_cache.options_cache_enabled()
            && !self.installing
            && !self.local_option_writes
            && !self.connection.is_dirty_session()
        {
            let epoch = self.runtime_cache.options_gen();
            self.runtime_cache
                .mark_styles_for_blocks_verified(self.blog_id, epoch, hash);
        }
    }
}

#[cfg(test)]
mod tests {
    /// blocks::render takes the first table entry for a block name, so a
    /// second module registering the same block would never render.
    #[test]
    fn block_renderer_names_are_unique() {
        let mut names = wprs_theme::blocks::renderer_names::<crate::Ctx>();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count, "duplicate block in a renderers() table");
        assert!(names.iter().all(|n| n.starts_with(b"core/")));
    }
}
