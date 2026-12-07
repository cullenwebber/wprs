use crate::*;

impl wprs_auth::roles::RoleContext for Ctx {
    fn role_state(&mut self) -> &mut wprs_auth::roles::RoleState {
        &mut self.roles
    }
    fn role_key(&self) -> String {
        format!("{}user_roles", self.database.prefix())
    }
}

impl wprs_auth::cookie::AuthContext for Ctx {
    fn secrets(&self) -> &wprs_auth::cookie::Secrets {
        &self.secrets
    }
    fn now(&self) -> i64 {
        use wprs_options::transients::TransientContext;
        self.unix_time().unwrap_or(0)
    }
    fn stored_secret(&mut self, name: &str) -> Option<Vec<u8>> {
        match wprs_options::get(self, name, None) {
            Ok(wprs_php::Value::String(secret)) if !secret.is_empty() => Some(secret),
            _ => None,
        }
    }
}

/// Build `CapConstants` from `[wordpress]` entries in `wprs.toml`.
pub(crate) fn cap_constants_from_map(
    wp_constants: &std::collections::BTreeMap<String, config::Constant>,
) -> wprs_auth::capabilities::CapConstants {
    let flag = |name: &str| {
        wp_constants
            .get(name)
            .is_some_and(config::Constant::to_bool)
    };
    wprs_auth::capabilities::CapConstants {
        wp_debug: flag("WP_DEBUG"),
        disallow_file_edit: flag("DISALLOW_FILE_EDIT"),
        disallow_file_mods: flag("DISALLOW_FILE_MODS"),
        allow_unfiltered_uploads: flag("ALLOW_UNFILTERED_UPLOADS"),
        disallow_unfiltered_html: flag("DISALLOW_UNFILTERED_HTML"),
    }
}

impl wprs_auth::capabilities::CapabilityContext for Ctx {
    fn cap_state(&mut self) -> &mut wprs_auth::capabilities::CapState {
        &mut self.caps
    }
    /// Read capability-affecting WordPress constants from `[wordpress]` in `wprs.toml`.
    fn cap_constants(&self) -> wprs_auth::capabilities::CapConstants {
        cap_constants_from_map(&self.wp_constants)
    }
    fn current_user_id(&self) -> u64 {
        self.current_user
    }
    fn cap_key(&self) -> String {
        format!("{}capabilities", self.database.prefix())
    }
    fn cap_post(
        &mut self,
        id: u64,
    ) -> Result<Option<wprs_auth::capabilities::CapPost>, wprs_auth::capabilities::CapError> {
        let row = wprs_query::cache::get_post(self, id as i64)
            .map_err(|_| wprs_auth::capabilities::CapError::Database)?;
        Ok(row.map(|row| {
            let field = |name: &str| {
                wprs_query::wp_query::post_field(&row, name)
                    .unwrap_or_default()
                    .to_vec()
            };
            let number = |name: &str| wprs_php::Value::String(field(name)).to_int().max(0) as u64;
            wprs_auth::capabilities::CapPost {
                id: number("ID"),
                post_author: field("post_author"),
                post_status: field("post_status"),
                post_type: field("post_type"),
                post_parent: number("post_parent"),
            }
        }))
    }
    fn cap_comment_post_id(
        &mut self,
        id: i64,
    ) -> Result<Option<Vec<u8>>, wprs_auth::capabilities::CapError> {
        if let Some(row) = self.cache.get_comment(id) {
            return Ok(Some(
                wprs_query::wp_query::post_field(&row, "comment_post_ID")
                    .unwrap_or_default()
                    .to_vec(),
            ));
        }
        let prefix = self.database.prefix();
        let rows = self
            .database
            .query_rows(
                &mut self.connection,
                &format!(
                    "SELECT comment_post_ID FROM {prefix}comments WHERE comment_ID = {id} LIMIT 1"
                ),
            )
            .map_err(|_| wprs_auth::capabilities::CapError::Database)?;
        Ok(rows.first().map(|row| {
            wprs_query::wp_query::post_field(row, "comment_post_ID")
                .unwrap_or_default()
                .to_vec()
        }))
    }
    fn cap_term_rows(
        &mut self,
        id: i64,
    ) -> Result<Vec<wprs_auth::capabilities::CapTerm>, wprs_auth::capabilities::CapError> {
        let prefix = self.database.prefix();
        let rows = self
            .database
            .query_rows(
                &mut self.connection,
                &format!(
                    "SELECT t.term_id, tt.taxonomy FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE t.term_id = {id}"
                ),
            )
            .map_err(|_| wprs_auth::capabilities::CapError::Database)?;
        Ok(rows
            .iter()
            .map(|row| wprs_auth::capabilities::CapTerm {
                term_id: wprs_query::wp_query::post_field(row, "term_id")
                    .and_then(|bytes| std::str::from_utf8(bytes).ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0),
                taxonomy: wprs_query::wp_query::post_field(row, "taxonomy")
                    .unwrap_or_default()
                    .to_vec(),
            })
            .collect())
    }
    fn cap_user_exists(&mut self, id: u64) -> Result<bool, wprs_auth::capabilities::CapError> {
        Ok(wprs_query::cache::get_user(self, id as i64)
            .map_err(|_| wprs_auth::capabilities::CapError::Database)?
            .is_some())
    }
    fn cap_meta(
        &mut self,
        kind: wprs_auth::capabilities::MetaKind,
        object_id: u64,
        key: &[u8],
    ) -> Result<Option<wprs_php::Value>, wprs_auth::capabilities::CapError> {
        let group = match kind {
            wprs_auth::capabilities::MetaKind::Post => wprs_query::cache::MetaGroup::Post,
            wprs_auth::capabilities::MetaKind::User => wprs_query::cache::MetaGroup::User,
        };
        let stored = wprs_query::cache::get_meta_single(self, group, object_id as i64, key)
            .map_err(|_| wprs_auth::capabilities::CapError::Database)?;
        Ok(stored.map(|bytes| wprs_php::decode_stored(&bytes)))
    }
    fn is_multisite(&self) -> bool {
        self.is_multisite
    }
    fn cap_user_login(
        &mut self,
        id: u64,
    ) -> Result<Option<Vec<u8>>, wprs_auth::capabilities::CapError> {
        let row = wprs_query::cache::get_user(self, id as i64)
            .map_err(|_| wprs_auth::capabilities::CapError::Database)?;
        Ok(
            row.and_then(|r| {
                wprs_query::wp_query::post_field(&r, "user_login").map(|b| b.to_vec())
            }),
        )
    }
}

impl wprs_auth::cookie::SessionStore for Ctx {
    fn user_by_login(
        &mut self,
        login: &[u8],
    ) -> Result<Option<wprs_auth::cookie::CookieUser>, wprs_auth::cookie::AuthError> {
        use wprs_auth::cookie::AuthError;
        use wprs_query::QueryContext;
        // WP_User::get_data_by('login'): trim, sanitize_user, then the lookup.
        let login = wprs_auth::pluggable::php_trim(login);
        if login.is_empty() || login == b"0" {
            return Ok(None);
        }
        let plain = login.iter().all(|c| c.is_ascii_graphic() || *c == b' ')
            && !login.iter().any(|c| matches!(c, b'<' | b'>' | b'%' | b'&'))
            && !login.windows(2).any(|w| w == b"  ");
        if !plain {
            return Err(AuthError::Unsupported(
                "sanitize_user changes to cookie logins",
            ));
        }
        let filtered = match wprs_hooks::apply_filters(
            self,
            "sanitize_user",
            wprs_php::Value::String(login.to_vec()),
            &[
                wprs_php::Value::String(login.to_vec()),
                wprs_php::Value::Bool(false),
            ],
        ) {
            wprs_php::Value::String(s) => s,
            _ => return Err(AuthError::Unsupported("non-string sanitize_user")),
        };
        let escaped = String::from_utf8(wprs_db::esc_sql(&filtered))
            .map_err(|_| AuthError::Unsupported("non-UTF-8 cookie logins"))?;
        let prefix = self.base_prefix();
        let rows = self
            .query_rows(&format!(
                "SELECT ID, user_login, user_pass FROM {prefix}users WHERE user_login = '{escaped}' LIMIT 1"
            ))
            .map_err(|_| AuthError::Database)?;
        Ok(rows.first().map(|row| {
            let field = |name: &str| {
                wprs_query::wp_query::post_field(row, name)
                    .unwrap_or_default()
                    .to_vec()
            };
            wprs_auth::cookie::CookieUser {
                id: wprs_php::Value::String(field("ID")).to_int().max(0) as u64,
                login: field("user_login"),
                pass: field("user_pass"),
            }
        }))
    }
    fn session_tokens(
        &mut self,
        user_id: u64,
    ) -> Result<wprs_php::Value, wprs_auth::cookie::AuthError> {
        use wprs_query::QueryContext;
        let prefix = self.base_prefix();
        let rows = self
            .query_column(&format!(
                "SELECT meta_value FROM {prefix}usermeta WHERE user_id = {user_id} AND meta_key = 'session_tokens' ORDER BY umeta_id ASC LIMIT 1"
            ))
            .map_err(|_| wprs_auth::cookie::AuthError::Database)?;
        Ok(rows.first().map_or(wprs_php::Value::Null, |stored| {
            wprs_php::decode_stored(stored)
        }))
    }
}

impl wprs_auth::sessions::SessionWriter for Ctx {
    fn save_sessions(
        &mut self,
        user_id: u64,
        sessions: wprs_php::Value,
    ) -> Result<(), wprs_auth::cookie::AuthError> {
        // WP_User_Meta_Session_Tokens::update_sessions: no sessions left
        // deletes the meta.
        if matches!(&sessions, wprs_php::Value::Array(a) if a.is_empty()) {
            wprs_model::meta::delete(
                self,
                wprs_model::meta::MetaType::User,
                user_id,
                b"session_tokens",
            )
            .map_err(|_| wprs_auth::cookie::AuthError::Database)?;
            return Ok(());
        }
        wprs_model::meta::update(
            self,
            wprs_model::meta::MetaType::User,
            user_id,
            b"session_tokens",
            sessions,
        )
        .map_err(|_| wprs_auth::cookie::AuthError::Database)?;
        Ok(())
    }
}

impl wprs_auth::error_protection::RecoveryContext for Ctx {
    fn recovery_constant_bool(&self, name: &str) -> Option<bool> {
        self.wp_constants.get(name).map(|v| match v {
            crate::config::Constant::Bool(b) => *b,
            crate::config::Constant::Integer(n) => *n != 0,
            crate::config::Constant::String(s) => !s.is_empty() && s != "0" && s != "false",
        })
    }

    fn recovery_constant_str(&self, name: &str) -> Option<String> {
        self.wp_constants.get(name).and_then(|v| match v {
            crate::config::Constant::String(s) => Some(s.clone()),
            _ => None,
        })
    }

    fn recovery_login_url(&mut self) -> String {
        crate::login::site_url(self, "wp-login.php", Some("login"))
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_else(|_| "/wp-login.php".to_string())
    }

    fn recovery_home_url(&mut self, path: &str) -> String {
        crate::login::home_url(self, path)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_else(|_| path.to_string())
    }

    fn recovery_plugin_dir(&self) -> String {
        if let Some(s) = self.recovery_constant_str("WP_PLUGIN_DIR") {
            return s;
        }
        if let Some(s) = self.recovery_constant_str("WP_CONTENT_DIR") {
            return format!("{}/plugins", s.trim_end_matches('/'));
        }
        if let Some(s) = self.recovery_constant_str("ABSPATH") {
            return format!("{}/wp-content/plugins", s.trim_end_matches('/'));
        }
        String::new()
    }

    fn recovery_theme_dirs(&self) -> Vec<String> {
        if let Some(s) = self.recovery_constant_str("WP_THEME_DIR") {
            return vec![s];
        }
        if let Some(s) = self.recovery_constant_str("WP_CONTENT_DIR") {
            return vec![format!("{}/themes", s.trim_end_matches('/'))];
        }
        if let Some(s) = self.recovery_constant_str("ABSPATH") {
            return vec![format!("{}/wp-content/themes", s.trim_end_matches('/'))];
        }
        Vec::new()
    }

    fn recovery_active_theme(&mut self) -> (String, String) {
        let slug = wprs_options::get(
            self,
            "stylesheet",
            Some(wprs_php::Value::String(Vec::new())),
        )
        .ok()
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_default();
        if slug.is_empty() {
            return (String::new(), String::new());
        }
        if let Ok(theme) = crate::wp_theme::wp_get_theme(self, slug.as_bytes()) {
            let name = theme
                .get(self, "Name")
                .ok()
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            let ver = theme
                .get(self, "Version")
                .ok()
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            return (name, ver);
        }
        (String::new(), String::new())
    }

    fn recovery_theme_name(&mut self, slug: &str) -> Option<String> {
        let theme = crate::wp_theme::wp_get_theme(self, slug.as_bytes()).ok()?;
        if !theme.exists() {
            return None;
        }
        let name = theme
            .get(self, "Name")
            .ok()
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();
        if name.is_empty() { None } else { Some(name) }
    }
}
