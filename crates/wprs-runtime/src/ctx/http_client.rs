use crate::*;

impl wprs_http_client::HttpContext for Ctx {
    fn home_url(&mut self) -> String {
        login::home_url(self, "")
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default()
    }

    fn site_url(&mut self) -> String {
        login::site_url(self, "", None)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default()
    }

    fn wp_version(&self) -> &str {
        "7.2"
    }

    fn http_config(&self) -> wprs_http_client::HttpConfig {
        let const_str = |name: &str| match self.wp_constants.get(name) {
            Some(config::Constant::String(s)) => Some(s.clone()),
            Some(config::Constant::Integer(n)) => Some(n.to_string()),
            _ => None,
        };
        let const_u16 = |name: &str| match self.wp_constants.get(name) {
            Some(config::Constant::Integer(n)) => u16::try_from(*n).ok(),
            Some(config::Constant::String(s)) => s.trim().parse::<u16>().ok(),
            _ => None,
        };
        wprs_http_client::HttpConfig {
            block_external: self.block_external_http,
            accessible_hosts: const_str("WP_ACCESSIBLE_HOSTS"),
            proxy_host: const_str("WP_PROXY_HOST"),
            proxy_port: const_u16("WP_PROXY_PORT"),
            proxy_username: const_str("WP_PROXY_USERNAME"),
            proxy_password: const_str("WP_PROXY_PASSWORD"),
            proxy_bypass_hosts: const_str("WP_PROXY_BYPASS_HOSTS"),
        }
    }

    fn temp_dir(&self) -> std::path::PathBuf {
        std::env::temp_dir()
    }

    fn pre_oembed_result(
        &mut self,
        url: &str,
        args: &wprs_http_client::oembed::OEmbedArgs,
    ) -> Option<String> {
        wprs_rest::oembed::wp_filter_pre_oembed_result(self, url, args)
            .ok()
            .flatten()
    }
}
