//! Smart Routing (conditional mailer selection), the Backup Connection
//! chain, and Email Controls (suppressing individual core notifications).

use crate::mailers::defs::{mailer_def, normalize_slug};
use crate::settings::Settings;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use wprs_mail::OutgoingMail;

/// Message property a routing condition inspects.
pub const PROPERTIES: &[(&str, &str)] = &[
    ("subject", "Subject"),
    ("message", "Message"),
    ("from_email", "From Email"),
    ("from_name", "From Name"),
    ("to", "To"),
    ("cc", "CC"),
    ("bcc", "BCC"),
    ("reply_to", "Reply-To"),
    ("header", "Header"),
];

/// Comparison operators.
pub const OPERATORS: &[(&str, &str)] = &[
    ("contains", "Contains"),
    ("not_contains", "Does not contain"),
    ("is", "Is"),
    ("is_not", "Is not"),
    ("starts", "Starts with"),
    ("ends", "Ends with"),
];

/// One condition (`property operator value`). For `header`, `value` is
/// `Header-Name: expected`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Condition {
    pub property: String,
    pub operator: String,
    pub value: String,
}

/// A route: when any condition group matches (OR), each group requiring all
/// of its conditions (AND), the message is sent with `mailer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Route {
    pub enabled: bool,
    pub mailer: String,
    pub groups: Vec<Vec<Condition>>,
}

fn compare(haystack: &str, operator: &str, needle: &str) -> bool {
    let h = haystack.to_lowercase();
    let n = needle.to_lowercase();
    match operator {
        "contains" => h.contains(&n),
        "not_contains" => !h.contains(&n),
        "is" => h.trim() == n.trim(),
        "is_not" => h.trim() != n.trim(),
        "starts" => h.starts_with(&n),
        "ends" => h.ends_with(&n),
        _ => false,
    }
}

fn addresses(list: &[(String, String)]) -> Vec<String> {
    list.iter().map(|(e, _)| e.clone()).collect()
}

impl Condition {
    /// True when `mail` satisfies this condition. List properties match when
    /// any address matches (negative operators require that none matches).
    pub fn matches(&self, mail: &OutgoingMail) -> bool {
        let list = |values: Vec<String>| {
            let negative = matches!(self.operator.as_str(), "not_contains" | "is_not");
            if negative {
                let positive = if self.operator == "is_not" {
                    "is"
                } else {
                    "contains"
                };
                !values.iter().any(|v| compare(v, positive, &self.value))
            } else {
                values
                    .iter()
                    .any(|v| compare(v, &self.operator, &self.value))
            }
        };
        match self.property.as_str() {
            "subject" => compare(&mail.subject, &self.operator, &self.value),
            "message" => compare(&mail.body, &self.operator, &self.value),
            "from_email" => compare(&mail.from_email, &self.operator, &self.value),
            "from_name" => compare(&mail.from_name, &self.operator, &self.value),
            "to" => list(addresses(&mail.to)),
            "cc" => list(addresses(&mail.cc)),
            "bcc" => list(addresses(&mail.bcc)),
            "reply_to" => list(addresses(&mail.reply_to)),
            "header" => {
                let (name, expected) = self
                    .value
                    .split_once(':')
                    .map(|(n, v)| (n.trim(), v.trim()))
                    .unwrap_or((self.value.trim(), ""));
                let values: Vec<String> = mail
                    .headers
                    .iter()
                    .filter(|(n, _)| n.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v.clone())
                    .collect();
                if expected.is_empty() {
                    // "Header exists" semantics.
                    return match self.operator.as_str() {
                        "not_contains" | "is_not" => values.is_empty(),
                        _ => !values.is_empty(),
                    };
                }
                let probe = Condition {
                    property: String::new(),
                    operator: self.operator.clone(),
                    value: expected.to_owned(),
                };
                let negative = matches!(probe.operator.as_str(), "not_contains" | "is_not");
                if negative {
                    let positive = if probe.operator == "is_not" {
                        "is"
                    } else {
                        "contains"
                    };
                    !values.iter().any(|v| compare(v, positive, expected))
                } else {
                    values.iter().any(|v| compare(v, &probe.operator, expected))
                }
            }
            _ => false,
        }
    }
}

impl Route {
    pub fn matches(&self, mail: &OutgoingMail) -> bool {
        self.enabled
            && self
                .groups
                .iter()
                .filter(|g| !g.is_empty())
                .any(|group| group.iter().all(|c| c.matches(mail)))
    }
}

/// Routes stored in `smart_routing.routes`.
pub fn routes(settings: &Settings) -> Vec<Route> {
    settings
        .get("smart_routing", "routes")
        .and_then(|v| serde_json::from_value::<Vec<Route>>(v.clone()).ok())
        .unwrap_or_default()
}

/// Store routes into settings.
pub fn set_routes(settings: &mut Settings, routes: &[Route]) {
    settings.set(
        "smart_routing",
        "routes",
        serde_json::to_value(routes).unwrap_or(Json::Array(Vec::new())),
    );
}

/// The ordered mailers to try for `mail`: the routed (or primary) mailer,
/// then the backup connection when it differs.
pub fn connection_chain(settings: &Settings, mail: &OutgoingMail) -> Vec<String> {
    let mut primary = settings.mailer();
    if settings.bool("smart_routing", "enabled")
        && let Some(route) = routes(settings).into_iter().find(|r| r.matches(mail))
    {
        let routed = normalize_slug(&route.mailer).to_owned();
        if mailer_def(&routed).is_some() {
            primary = routed;
        }
    }
    let mut chain = vec![primary.clone()];
    let backup = normalize_slug(&settings.str("backup_connection", "mailer")).to_owned();
    if !settings.str("backup_connection", "mailer").is_empty()
        && backup != primary
        && mailer_def(&backup).is_some()
    {
        chain.push(backup);
    }
    chain
}

/// Strip a leading `[Blog Name] ` from a subject.
fn strip_blog_prefix<'a>(subject: &'a str, blogname: &str) -> &'a str {
    let prefixed = format!("[{blogname}] ");
    if !blogname.is_empty()
        && let Some(rest) = subject.strip_prefix(&prefixed)
    {
        return rest;
    }
    if subject.starts_with('[')
        && let Some(end) = subject.find("] ")
    {
        return &subject[end + 2..];
    }
    subject
}

/// Identify a WordPress core notification by its subject template, returning
/// the Email Controls key that governs it.
pub fn classify_core_email(
    subject: &str,
    blogname: &str,
    to: &[String],
    admin_email: &str,
) -> Option<&'static str> {
    let s = strip_blog_prefix(subject.trim(), blogname);
    let to_admin = !admin_email.is_empty()
        && to
            .iter()
            .any(|t| t.trim().eq_ignore_ascii_case(admin_email));
    if s.starts_with("Please moderate: ") {
        return Some("dis_comments_awaiting_moderation");
    }
    if s.starts_with("Comment: ") || s.starts_with("Pingback: ") || s.starts_with("Trackback: ") {
        return Some("dis_comments_published");
    }
    match s {
        "New Admin Email Address" => return Some("dis_admin_email_attempt"),
        "Admin Email Changed" => return Some("dis_admin_email_changed"),
        "Email Changed" => return Some("dis_user_details_changed"),
        "Password Changed" if to_admin => return Some("dis_password_changed_admin"),
        "Password Changed" => return Some("dis_user_details_changed"),
        "Password Reset" => return Some("dis_password_reset"),
        "Erasure Request Fulfilled" => return Some("dis_personal_data_erased_data"),
        "New User Registration" => return Some("dis_new_user_created_to_admin"),
        "Login Details" => return Some("dis_new_user_created_to_user"),
        _ => {}
    }
    if s.starts_with("Action Confirmed: ") {
        return Some("dis_personal_data_user_confirmed");
    }
    let lower = s.to_ascii_lowercase();
    if lower.contains("some plugins") && lower.contains("updat") {
        return Some("dis_auto_updates_plugin_status");
    }
    if lower.contains("some themes") && lower.contains("updat") {
        return Some("dis_auto_updates_theme_status");
    }
    if lower.contains("your site has updated to")
        || lower.contains("background update")
        || lower.contains("urgent: your site may be down")
        || (lower.contains("update") && lower.contains("failed"))
    {
        return Some("dis_auto_updates_status");
    }
    None
}
