use crate::*;

impl wprs_mail::MailContext for Ctx {
    fn mail_config(&self) -> Arc<wprs_mail::MailConfig> {
        Arc::clone(&self.mail)
    }
    /// network_home_url() is home_url() on a single site.
    fn network_home_url(&mut self) -> Result<Vec<u8>, wprs_mail::MailError> {
        login::home_url(self, "").map_err(wprs_mail::MailError::Context)
    }
    /// get_bloginfo( 'charset' ).
    fn blog_charset(&mut self) -> Result<Vec<u8>, wprs_mail::MailError> {
        let value = wprs_options::get(self, "blog_charset", None)
            .map_err(|e| wprs_mail::MailError::Context(e.to_string()))?;
        Ok(match value {
            wprs_php::Value::String(v) if !v.is_empty() => v,
            _ => b"UTF-8".to_vec(),
        })
    }
    fn mail_time(&mut self) -> i64 {
        wprs_auth::cookie::AuthContext::now(self)
    }
    /// The active compiled-in mailer plugin's `wp_mail()` delivery handler.
    fn mail_delivery_override(
        &mut self,
        mail: &wprs_mail::OutgoingMail,
    ) -> Option<wprs_mail::DeliveryResult> {
        let handler = self.plugin_extensions.mail_handler.clone()?;
        Some(handler(self, mail))
    }
    /// `$_SERVER['SERVER_NAME']`: the Host header without its port.
    fn server_name(&self) -> Vec<u8> {
        let host = &self.request_host;
        match host.iter().rposition(|b| *b == b':') {
            Some(at) if !host.starts_with(b"[") || host[..at].ends_with(b"]") => {
                host[..at].to_vec()
            }
            _ => host.clone(),
        }
    }
}
