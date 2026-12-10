//! Static mailer catalogue: slugs, labels, settings fields and `WPMS_*`
//! constants. The settings screen, REST schema, constant overrides and
//! secret encryption are all driven from these definitions.

/// How a settings field is rendered and parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    Email,
    Password,
    Number,
    Checkbox,
    Select(&'static [(&'static str, &'static str)]),
    /// Stored state (OAuth tokens): never rendered as an input.
    Hidden,
}

/// One mailer settings field (`wp_mail_smtp[<group>][<key>]`).
#[derive(Debug, Clone, Copy)]
pub struct FieldDef {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: FieldKind,
    pub default: &'static str,
    pub description: &'static str,
    /// `wp-config.php` constant overriding this field when `WPMS_ON` is true.
    pub constant: Option<&'static str>,
    /// Encrypted at rest and never echoed back to the browser or REST.
    pub secret: bool,
    /// Required for the mailer to be considered configured.
    pub required: bool,
}

#[allow(clippy::too_many_arguments)]
const fn field(
    key: &'static str,
    label: &'static str,
    kind: FieldKind,
    default: &'static str,
    description: &'static str,
    constant: Option<&'static str>,
    secret: bool,
    required: bool,
) -> FieldDef {
    FieldDef {
        key,
        label,
        kind,
        default,
        description,
        constant,
        secret,
        required,
    }
}

/// A delivery method selectable as the primary, backup or routed connection.
#[derive(Debug, Clone, Copy)]
pub struct MailerDef {
    /// Mailer slug stored in `wp_mail_smtp[mail][mailer]` and the settings group name.
    pub slug: &'static str,
    pub title: &'static str,
    /// Short initials shown on the mailer picker card (no third-party logos).
    pub badge: &'static str,
    pub description: &'static str,
    pub fields: &'static [FieldDef],
    /// Mailer authenticates with an OAuth 2.0 authorization-code flow.
    pub oauth: bool,
}

const ENCRYPTION: &[(&str, &str)] = &[("none", "None"), ("ssl", "SSL"), ("tls", "TLS")];
const US_EU: &[(&str, &str)] = &[("US", "US"), ("EU", "EU")];
const SES_REGIONS: &[(&str, &str)] = &[
    ("us-east-1", "US East (N. Virginia)"),
    ("us-east-2", "US East (Ohio)"),
    ("us-west-1", "US West (N. California)"),
    ("us-west-2", "US West (Oregon)"),
    ("ca-central-1", "Canada (Central)"),
    ("eu-west-1", "EU (Ireland)"),
    ("eu-west-2", "EU (London)"),
    ("eu-west-3", "EU (Paris)"),
    ("eu-central-1", "EU (Frankfurt)"),
    ("eu-north-1", "EU (Stockholm)"),
    ("eu-south-1", "EU (Milan)"),
    ("ap-south-1", "Asia Pacific (Mumbai)"),
    ("ap-northeast-1", "Asia Pacific (Tokyo)"),
    ("ap-northeast-2", "Asia Pacific (Seoul)"),
    ("ap-northeast-3", "Asia Pacific (Osaka)"),
    ("ap-southeast-1", "Asia Pacific (Singapore)"),
    ("ap-southeast-2", "Asia Pacific (Sydney)"),
    ("me-south-1", "Middle East (Bahrain)"),
    ("sa-east-1", "South America (São Paulo)"),
    ("af-south-1", "Africa (Cape Town)"),
];

const SMTP_FIELDS: &[FieldDef] = &[
    field(
        "host",
        "SMTP Host",
        FieldKind::Text,
        "",
        "The SMTP server hostname, e.g. smtp.example.com.",
        Some("WPMS_SMTP_HOST"),
        false,
        true,
    ),
    field(
        "encryption",
        "Encryption",
        FieldKind::Select(ENCRYPTION),
        "tls",
        "For most servers TLS is the recommended option. If your SMTP provider offers both SSL and TLS options, we recommend using TLS.",
        Some("WPMS_SSL"),
        false,
        false,
    ),
    field(
        "port",
        "SMTP Port",
        FieldKind::Number,
        "587",
        "Usually 587 for TLS, 465 for SSL and 25 for no encryption.",
        Some("WPMS_SMTP_PORT"),
        false,
        true,
    ),
    field(
        "autotls",
        "Auto TLS",
        FieldKind::Checkbox,
        "1",
        "By default, TLS encryption is automatically used if the server supports it (recommended). In some cases, due to server misconfigurations, this can cause issues and may need to be disabled.",
        Some("WPMS_SMTP_AUTOTLS"),
        false,
        false,
    ),
    field(
        "auth",
        "Authentication",
        FieldKind::Checkbox,
        "1",
        "Authenticate with the SMTP server using a username and password.",
        Some("WPMS_SMTP_AUTH"),
        false,
        false,
    ),
    field(
        "user",
        "SMTP Username",
        FieldKind::Text,
        "",
        "",
        Some("WPMS_SMTP_USER"),
        false,
        false,
    ),
    field(
        "pass",
        "SMTP Password",
        FieldKind::Password,
        "",
        "The password is encrypted in the database. For extra security you can define it in wp-config.php as WPMS_SMTP_PASS.",
        Some("WPMS_SMTP_PASS"),
        true,
        false,
    ),
];

const SENDGRID_FIELDS: &[FieldDef] = &[
    field(
        "api_key",
        "API Key",
        FieldKind::Password,
        "",
        "Create an API key with Mail Send permission in your SendGrid account.",
        Some("WPMS_SENDGRID_API_KEY"),
        true,
        true,
    ),
    field(
        "domain",
        "Sending Domain",
        FieldKind::Text,
        "",
        "Optional. The authenticated domain used for link branding.",
        Some("WPMS_SENDGRID_DOMAIN"),
        false,
        false,
    ),
];

const MAILGUN_FIELDS: &[FieldDef] = &[
    field(
        "api_key",
        "Mailgun API Key",
        FieldKind::Password,
        "",
        "A Mailgun private API key or domain sending key.",
        Some("WPMS_MAILGUN_API_KEY"),
        true,
        true,
    ),
    field(
        "domain",
        "Domain Name",
        FieldKind::Text,
        "",
        "The verified sending domain, e.g. mg.example.com.",
        Some("WPMS_MAILGUN_DOMAIN"),
        false,
        true,
    ),
    field(
        "region",
        "Region",
        FieldKind::Select(US_EU),
        "US",
        "Choose EU if your Mailgun domain was created in the EU region.",
        Some("WPMS_MAILGUN_REGION"),
        false,
        false,
    ),
];

const POSTMARK_FIELDS: &[FieldDef] = &[
    field(
        "api_key",
        "Server API Token",
        FieldKind::Password,
        "",
        "The Server API Token from your Postmark server's API Tokens tab.",
        Some("WPMS_POSTMARK_SERVER_API_TOKEN"),
        true,
        true,
    ),
    field(
        "message_stream",
        "Message Stream ID",
        FieldKind::Text,
        "outbound",
        "Leave empty to use the default transactional stream (outbound).",
        Some("WPMS_POSTMARK_MESSAGE_STREAM"),
        false,
        false,
    ),
];

const BREVO_FIELDS: &[FieldDef] = &[
    field(
        "api_key",
        "API Key",
        FieldKind::Password,
        "",
        "A Brevo v3 API key from SMTP & API settings.",
        Some("WPMS_SENDINBLUE_API_KEY"),
        true,
        true,
    ),
    field(
        "domain",
        "Sending Domain",
        FieldKind::Text,
        "",
        "Optional. The domain verified in Brevo.",
        Some("WPMS_SENDINBLUE_DOMAIN"),
        false,
        false,
    ),
];

const RESEND_FIELDS: &[FieldDef] = &[field(
    "api_key",
    "API Key",
    FieldKind::Password,
    "",
    "A Resend API key with sending access.",
    Some("WPMS_RESEND_API_KEY"),
    true,
    true,
)];

const CLOUDFLARE_FIELDS: &[FieldDef] = &[
    field(
        "account_id",
        "Account ID",
        FieldKind::Text,
        "",
        "Your 32-character Cloudflare Account ID from the Cloudflare dashboard.",
        Some("WPMS_CLOUDFLARE_ACCOUNT_ID"),
        false,
        true,
    ),
    field(
        "api_token",
        "API Token",
        FieldKind::Password,
        "",
        "A Cloudflare API token with the Email Sending: Edit permission.",
        Some("WPMS_CLOUDFLARE_API_TOKEN"),
        true,
        true,
    ),
];

const SPARKPOST_FIELDS: &[FieldDef] = &[
    field(
        "api_key",
        "API Key",
        FieldKind::Password,
        "",
        "A SparkPost API key with Transmissions: Read/Write permission.",
        Some("WPMS_SPARKPOST_API_KEY"),
        true,
        true,
    ),
    field(
        "region",
        "Region",
        FieldKind::Select(US_EU),
        "US",
        "Choose EU if your account is hosted at sparkpost.eu.",
        Some("WPMS_SPARKPOST_REGION"),
        false,
        false,
    ),
];

const SENDLAYER_FIELDS: &[FieldDef] = &[field(
    "api_key",
    "API Key",
    FieldKind::Password,
    "",
    "The API key from your SendLayer account's Settings > API Keys page.",
    Some("WPMS_SENDLAYER_API_KEY"),
    true,
    true,
)];

const SES_FIELDS: &[FieldDef] = &[
    field(
        "client_id",
        "Access Key ID",
        FieldKind::Text,
        "",
        "An IAM access key ID with ses:SendEmail and ses:SendRawEmail permissions.",
        Some("WPMS_AMAZONSES_CLIENT_ID"),
        false,
        true,
    ),
    field(
        "client_secret",
        "Secret Access Key",
        FieldKind::Password,
        "",
        "",
        Some("WPMS_AMAZONSES_CLIENT_SECRET"),
        true,
        true,
    ),
    field(
        "region",
        "Region",
        FieldKind::Select(SES_REGIONS),
        "us-east-1",
        "The AWS region your SES identities are verified in.",
        Some("WPMS_AMAZONSES_REGION"),
        false,
        false,
    ),
];

const GMAIL_FIELDS: &[FieldDef] = &[
    field(
        "client_id",
        "Client ID",
        FieldKind::Text,
        "",
        "OAuth 2.0 Client ID of a Google Cloud web application with the Gmail API enabled.",
        Some("WPMS_GMAIL_CLIENT_ID"),
        false,
        true,
    ),
    field(
        "client_secret",
        "Client Secret",
        FieldKind::Password,
        "",
        "",
        Some("WPMS_GMAIL_CLIENT_SECRET"),
        true,
        true,
    ),
    field(
        "access_token",
        "",
        FieldKind::Hidden,
        "",
        "",
        None,
        true,
        false,
    ),
    field(
        "refresh_token",
        "",
        FieldKind::Hidden,
        "",
        "",
        None,
        true,
        false,
    ),
    field(
        "expires_at",
        "",
        FieldKind::Hidden,
        "0",
        "",
        None,
        false,
        false,
    ),
    field(
        "user_email",
        "",
        FieldKind::Hidden,
        "",
        "",
        None,
        false,
        false,
    ),
];

const OUTLOOK_FIELDS: &[FieldDef] = &[
    field(
        "client_id",
        "Application ID",
        FieldKind::Text,
        "",
        "The Application (client) ID of a Microsoft Entra app registration with Mail.Send permission.",
        Some("WPMS_OUTLOOK_CLIENT_ID"),
        false,
        true,
    ),
    field(
        "client_secret",
        "Application Password",
        FieldKind::Password,
        "",
        "A client secret value for the app registration.",
        Some("WPMS_OUTLOOK_CLIENT_SECRET"),
        true,
        true,
    ),
    field(
        "access_token",
        "",
        FieldKind::Hidden,
        "",
        "",
        None,
        true,
        false,
    ),
    field(
        "refresh_token",
        "",
        FieldKind::Hidden,
        "",
        "",
        None,
        true,
        false,
    ),
    field(
        "expires_at",
        "",
        FieldKind::Hidden,
        "0",
        "",
        None,
        false,
        false,
    ),
    field(
        "user_email",
        "",
        FieldKind::Hidden,
        "",
        "",
        None,
        false,
        false,
    ),
];

/// Every supported mailer, in picker order.
pub static MAILERS: &[MailerDef] = &[
    MailerDef {
        slug: "mail",
        title: "Default (none)",
        badge: "WP",
        description: "Deliver through the server's configured [mail] transport in wprs.toml. Use another mailer for reliable delivery.",
        fields: &[],
        oauth: false,
    },
    MailerDef {
        slug: "sendlayer",
        title: "SendLayer",
        badge: "SL",
        description: "Send through the SendLayer transactional email API.",
        fields: SENDLAYER_FIELDS,
        oauth: false,
    },
    MailerDef {
        slug: "smtp",
        title: "Other SMTP",
        badge: "SMTP",
        description: "Relay through any SMTP server with optional TLS/SSL and authentication.",
        fields: SMTP_FIELDS,
        oauth: false,
    },
    MailerDef {
        slug: "brevo",
        title: "Brevo",
        badge: "BR",
        description: "Send with the Brevo (formerly Sendinblue) v3 transactional email API.",
        fields: BREVO_FIELDS,
        oauth: false,
    },
    MailerDef {
        slug: "amazonses",
        title: "Amazon SES",
        badge: "SES",
        description: "Send raw MIME through the Amazon SES v2 API with AWS Signature Version 4.",
        fields: SES_FIELDS,
        oauth: false,
    },
    MailerDef {
        slug: "cloudflare",
        title: "Cloudflare Email",
        badge: "CF",
        description: "Send through the Cloudflare Email Service Sending API using an Account ID and API token.",
        fields: CLOUDFLARE_FIELDS,
        oauth: false,
    },
    MailerDef {
        slug: "gmail",
        title: "Google / Gmail",
        badge: "G",
        description: "Send through the Gmail API with an OAuth 2.0 connected Google account.",
        fields: GMAIL_FIELDS,
        oauth: true,
    },
    MailerDef {
        slug: "mailgun",
        title: "Mailgun",
        badge: "MG",
        description: "Send through the Mailgun Messages API (US or EU region).",
        fields: MAILGUN_FIELDS,
        oauth: false,
    },
    MailerDef {
        slug: "outlook",
        title: "Microsoft 365 / Outlook",
        badge: "MS",
        description: "Send through Microsoft Graph with an OAuth 2.0 connected Microsoft account.",
        fields: OUTLOOK_FIELDS,
        oauth: true,
    },
    MailerDef {
        slug: "postmark",
        title: "Postmark",
        badge: "PM",
        description: "Send through the Postmark Email API using a server token and message stream.",
        fields: POSTMARK_FIELDS,
        oauth: false,
    },
    MailerDef {
        slug: "resend",
        title: "Resend",
        badge: "RS",
        description: "Send through the Resend Emails API.",
        fields: RESEND_FIELDS,
        oauth: false,
    },
    MailerDef {
        slug: "sendgrid",
        title: "SendGrid",
        badge: "SG",
        description: "Send through the SendGrid v3 Mail Send API.",
        fields: SENDGRID_FIELDS,
        oauth: false,
    },
    MailerDef {
        slug: "sparkpost",
        title: "SparkPost",
        badge: "SP",
        description: "Send through the SparkPost Transmissions API (US or EU region).",
        fields: SPARKPOST_FIELDS,
        oauth: false,
    },
];

/// Canonical mailer slug (`sendinblue` is the historic name of `brevo`).
pub fn normalize_slug(slug: &str) -> &str {
    match slug.trim() {
        "sendinblue" => "brevo",
        "" => "mail",
        other => other,
    }
}

/// Canonical settings group key (`sendinblue` normalizes to `brevo`).
pub fn normalize_group(group: &str) -> &str {
    match group.trim() {
        "sendinblue" => "brevo",
        other => other,
    }
}

/// Validate an AWS SES region against the strict AWS region format
/// `^[a-z]{2}(-[a-z]+)+-[0-9]$` (rejecting authority/path/query/fragment injection).
pub fn is_valid_ses_region(region: &str) -> bool {
    let r = region.trim();
    if r.is_empty() || r.len() > 32 || r != region {
        return false;
    }
    let parts: Vec<&str> = r.split('-').collect();
    if parts.len() < 3 || parts.len() > 5 {
        return false;
    }
    if parts[0].len() != 2 || !parts[0].bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    let last = parts[parts.len() - 1];
    if last.len() != 1 || !last.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    parts[1..parts.len() - 1]
        .iter()
        .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase()))
}

/// Validate a Mailgun sending domain as a strict RFC DNS hostname without
/// `/`, `@`, `?`, `#`, `:`, whitespace, `..`, or raw IP literals.
pub fn is_valid_mailgun_domain(domain: &str) -> bool {
    if domain.is_empty() || domain.len() > 253 || domain.chars().any(char::is_whitespace) {
        return false;
    }
    if domain.parse::<std::net::IpAddr>().is_ok() {
        return false;
    }
    if domain.starts_with('.') || domain.ends_with('.') || domain.contains("..") {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    if labels
        .last()
        .is_none_or(|tld| tld.len() < 2 || tld.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    labels.iter().all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

/// Validate a Cloudflare Email Account ID (ASCII alphanumerics, `_`, `-` only).
pub fn is_valid_cloudflare_account_id(account_id: &str) -> bool {
    !account_id.is_empty()
        && account_id.len() <= 128
        && account_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Look up a mailer definition by slug (aliases accepted).
pub fn mailer_def(slug: &str) -> Option<&'static MailerDef> {
    let slug = normalize_slug(slug);
    MAILERS.iter().find(|m| m.slug == slug)
}

/// Human label for a mailer slug.
pub fn mailer_title(slug: &str) -> String {
    mailer_def(slug)
        .map(|m| m.title.to_owned())
        .unwrap_or_else(|| slug.to_owned())
}
