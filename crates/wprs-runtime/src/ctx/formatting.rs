use crate::*;

impl wprs_formatting::protocols::ProtocolContext for Ctx {
    fn protocol_state(&mut self) -> &mut wprs_formatting::protocols::ProtocolState {
        &mut self.protocols
    }
}

impl wprs_formatting::url::UrlContext for Ctx {
    fn url_entity_tables(&self) -> &wprs_formatting::entities::EntityTables {
        &self.entities
    }
}

impl wprs_formatting::escaping::EscapeContext for Ctx {
    fn entity_tables(&self) -> &wprs_formatting::entities::EntityTables {
        &self.entities
    }
}

impl wprs_formatting::utf8::Utf8Context for Ctx {
    type Error = wprs_options::OptionError;
    fn cached_utf8_charset(&mut self) -> &mut Option<bool> {
        &mut self.utf8_charset
    }
    fn blog_charset(&mut self) -> Result<wprs_php::Value, Self::Error> {
        wprs_options::get(self, "blog_charset", None)
    }
}

impl wprs_formatting::kses::KsesContext for Ctx {
    fn kses_state(&mut self) -> &mut wprs_formatting::kses::KsesState<Self::Error> {
        &mut self.kses
    }
}

impl wprs_formatting::OptionSanitizeContext for Ctx {
    fn setting_role_exists(
        &mut self,
        role: &wprs_php::Value,
    ) -> Result<bool, wprs_formatting::SanitizeError<Self::Error>> {
        wprs_auth::roles::exists(self, role).map_err(wprs_formatting::SanitizeError::Context)
    }
    fn setting_stored_value(
        &mut self,
        option: &str,
    ) -> Result<wprs_php::Value, wprs_formatting::SanitizeError<Self::Error>> {
        wprs_options::get(self, option, None).map_err(wprs_formatting::SanitizeError::Context)
    }
}

impl wprs_formatting::texturize::TexturizeContext for Ctx {
    fn texturize_state(&mut self) -> &mut wprs_formatting::texturize::TexturizeState {
        &mut self.texturize
    }
    fn shortcode_tags(&self) -> Vec<Vec<u8>> {
        let mut tags = self.feed.shortcodes.registry.names();
        if self.plugin_extensions.has_shortcodes() {
            for sc in self.plugin_extensions.iter_shortcodes() {
                let bytes = sc.tag.as_bytes();
                if !tags.iter().any(|t| t.as_slice() == bytes) {
                    tags.push(bytes.to_vec());
                }
            }
        }
        tags
    }
    fn has_shortcode_tag(&self, tag: &[u8]) -> bool {
        if self.feed.shortcodes.registry.exists(tag) {
            return true;
        }
        self.plugin_extensions.has_shortcodes()
            && std::str::from_utf8(tag)
                .ok()
                .is_some_and(|s| self.plugin_extensions.has_shortcode(s))
    }
    fn texturize_locale(
        &mut self,
    ) -> Option<std::sync::Arc<wprs_formatting::texturize::TexturizeLocale>> {
        if let Some(cached) = &self.texturize.locale {
            return cached.clone();
        }
        if wprs_feeds::i18n::site_locale(self).ok().as_deref() == Some("en_US") {
            self.texturize.locale = Some(None);
            return None;
        }
        let Ok(loaded) = wprs_feeds::i18n::loaded_locale(self) else {
            self.texturize.locale = Some(None);
            return None;
        };
        let tx = |text: &str, ctx_str: &str| -> Vec<u8> {
            loaded
                .catalog
                .translate(text, Some(ctx_str))
                .as_bytes()
                .to_vec()
        };
        let cockney_raw = loaded.catalog.translate(
            "'tain't,'twere,'twas,'tis,'twill,'til,'bout,'nuff,'round,'cause,'em",
            Some("Comma-separated list of words to texturize in your language"),
        );
        let cockney_rep_raw = loaded.catalog.translate(
            "&#8217;tain&#8217;t,&#8217;twere,&#8217;twas,&#8217;tis,&#8217;twill,&#8217;til,&#8217;bout,&#8217;nuff,&#8217;round,&#8217;cause,&#8217;em",
            Some("Comma-separated list of replacement words in your language"),
        );
        let cockney = cockney_raw
            .split(',')
            .zip(cockney_rep_raw.split(','))
            .map(|(a, b)| (a.as_bytes().to_vec(), b.as_bytes().to_vec()))
            .collect();
        let loc = std::sync::Arc::new(wprs_formatting::texturize::TexturizeLocale {
            opening_quote: tx("&#8220;", "opening curly double quote"),
            closing_quote: tx("&#8221;", "closing curly double quote"),
            apos: tx("&#8217;", "apostrophe"),
            prime: tx("&#8242;", "prime"),
            double_prime: tx("&#8243;", "double prime"),
            opening_single_quote: tx("&#8216;", "opening curly single quote"),
            closing_single_quote: tx("&#8217;", "closing curly single quote"),
            en_dash: tx("&#8211;", "en dash"),
            em_dash: tx("&#8212;", "em dash"),
            cockney,
        });
        self.texturize.locale = Some(Some(loc.clone()));
        Some(loc)
    }
}

impl wprs_formatting::smilies::SmiliesContext for Ctx {
    fn smilies_state(&mut self) -> &mut wprs_formatting::smilies::SmiliesState {
        &mut self.smilies
    }
    fn use_smilies(&mut self) -> bool {
        wprs_options::get(self, "use_smilies", None).is_ok_and(|v| v.to_bool())
    }
    fn site_url(&mut self) -> Vec<u8> {
        option_text(self, "siteurl")
    }
    /// link-template.php::includes_url via get_site_url('wp-includes/').
    fn includes_url(&mut self, path: &[u8]) -> Vec<u8> {
        let url = [
            option_text(self, "siteurl").as_slice(),
            b"/wp-includes/",
            path,
        ]
        .concat();
        match wprs_hooks::apply_filters(
            self,
            "includes_url",
            wprs_php::Value::String(url.clone()),
            &[
                wprs_php::Value::String(path.to_vec()),
                wprs_php::Value::Null,
            ],
        ) {
            wprs_php::Value::String(s) => s,
            _ => url,
        }
    }
}
