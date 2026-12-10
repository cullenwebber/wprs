//! Inline SVG brand logos for all supported mailers.
//!
//! Each logo is a crisp, self-contained `40×40` viewBox SVG rendered directly
//! inside the mailer picker card and section header.

/// Crisp inline SVG logo for a mailer slug (`40×40` viewBox).
pub fn mailer_logo_svg(slug: &str) -> &'static str {
    match slug {
        "mail" => LOGO_MAIL,
        "sendlayer" => LOGO_SENDLAYER,
        "smtp" => LOGO_SMTP,
        "brevo" => LOGO_BREVO,
        "amazonses" => LOGO_AMAZONSES,
        "cloudflare" => LOGO_CLOUDFLARE,
        "gmail" => LOGO_GMAIL,
        "mailgun" => LOGO_MAILGUN,
        "outlook" => LOGO_OUTLOOK,
        "postmark" => LOGO_POSTMARK,
        "resend" => LOGO_RESEND,
        "sendgrid" => LOGO_SENDGRID,
        "sparkpost" => LOGO_SPARKPOST,
        _ => LOGO_MAIL,
    }
}

/// Default (none): WordPress / WPRS blue mail emblem.
const LOGO_MAIL: &str = r##"<svg viewBox="0 0 40 40" width="40" height="40" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true" focusable="false"><circle cx="20" cy="20" r="18" fill="#2271B1"/><circle cx="20" cy="20" r="15.2" stroke="#72AEE6" stroke-width="1.2" opacity="0.65"/><rect x="10" y="13.5" width="20" height="13" rx="2" fill="#FFFFFF"/><path d="M11.2 15.1L20 21.4L28.8 15.1" stroke="#2271B1" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M11.6 24.9L16.4 20.6M28.4 24.9L23.6 20.6" stroke="#72AEE6" stroke-width="1.25" stroke-linecap="round"/></svg>"##;

/// SendLayer: layered blue paper-plane mark.
const LOGO_SENDLAYER: &str = r##"<svg viewBox="0 0 40 40" width="40" height="40" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true" focusable="false"><path d="M4.5 18.2L35.5 6L26.2 33.8L17.4 24.4L4.5 18.2Z" fill="#0073EA"/><path d="M4.5 18.2L35.5 6L17.4 24.4L4.5 18.2Z" fill="#38BDF8"/><path d="M17.4 24.4L35.5 6L21.8 27.6L17.4 33.2V24.4Z" fill="#0052B4"/><path d="M17.4 33.2L22.2 28.1L17.4 24.4V33.2Z" fill="#0073EA"/><path d="M6.5 27.4H13.2" stroke="#38BDF8" stroke-width="2.4" stroke-linecap="round"/><path d="M9.5 32.2H13.8" stroke="#0073EA" stroke-width="2.4" stroke-linecap="round"/></svg>"##;

/// Other SMTP: dark-slate server stack paired with a blue envelope badge.
const LOGO_SMTP: &str = r##"<svg viewBox="0 0 40 40" width="40" height="40" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true" focusable="false"><rect x="4" y="6" width="26" height="9.5" rx="2.2" fill="#2C3338"/><circle cx="9" cy="10.75" r="1.6" fill="#38BDF8"/><rect x="13.5" y="9.85" width="12.5" height="1.8" rx="0.9" fill="#646970"/><path d="M6.2 18H15.5V27.5H6.2C4.98 27.5 4 26.52 4 25.3V20.2C4 18.98 4.98 18 6.2 18Z" fill="#3C434A"/><circle cx="9" cy="22.75" r="1.6" fill="#72AEE6"/><rect x="17.5" y="19.5" width="18.5" height="13.5" rx="2.2" fill="#2271B1"/><path d="M19.2 21.6L26.75 27.2L34.3 21.6" stroke="#FFFFFF" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

/// Brevo: emerald green rounded badge with stylized white B.
const LOGO_BREVO: &str = r##"<svg viewBox="0 0 40 40" width="40" height="40" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true" focusable="false"><circle cx="20" cy="20" r="18" fill="#0B996E"/><path d="M13 10.5H20.8C24.5 10.5 27 12.4 27 15.2C27 17.1 25.8 18.5 24 19.2C26.7 19.9 28.4 21.8 28.4 24.4C28.4 28.1 25.4 30.2 20.6 30.2H13V10.5ZM17.4 17.8H20.2C21.8 17.8 22.7 17 22.7 15.8C22.7 14.6 21.8 13.9 20.2 13.9H17.4V17.8ZM17.4 26.8H20.6C22.6 26.8 23.9 25.8 23.9 24.1C23.9 22.5 22.6 21.3 20.4 21.3H17.4V26.8Z" fill="#FFFFFF"/></svg>"##;

/// Amazon SES: dark navy tile with crisp envelope and AWS orange smile arrow.
const LOGO_AMAZONSES: &str = r##"<svg viewBox="0 0 40 40" width="40" height="40" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true" focusable="false"><rect x="2" y="2" width="36" height="36" rx="8" fill="#232F3E"/><rect x="9" y="8.5" width="22" height="14" rx="2" fill="#FFFFFF"/><path d="M10.5 10.6L20 17.3L29.5 10.6" stroke="#232F3E" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M9.5 27.6C14.8 31.4 23.5 31.7 29.3 28.2" stroke="#FF9900" stroke-width="2.5" stroke-linecap="round"/><path d="M27.1 26.6L31.3 27.4L29.6 31.2" stroke="#FF9900" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

/// Cloudflare Email: signature two-tone orange cloud horizon mark.
const LOGO_CLOUDFLARE: &str = r##"<svg viewBox="0 0 40 40" width="40" height="40" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true" focusable="false"><path d="M27.7 28.5H8.8C6.15 28.5 4 26.4 4 23.8C4 21.45 5.75 19.5 8.05 19.15C8.55 14.3 12.65 10.5 17.65 10.5C22.45 10.5 26.45 14 27.15 18.6C29.85 18.85 31.95 21.1 31.95 23.85C31.95 26.45 30.05 28.5 27.7 28.5Z" fill="#F38020"/><path d="M29.4 17.6C29.2 17.6 29 17.62 28.8 17.65C29.05 18.1 29.22 18.58 29.32 19.1C31.9 19.7 33.8 21.95 33.8 24.65C33.8 26.2 33.15 27.55 32.15 28.5H33.3C35.9 28.5 38 26.45 38 23.9C38 21.45 36.1 19.45 33.65 19.3C33.1 18.25 31.4 17.6 29.4 17.6Z" fill="#FAAE40"/></svg>"##;

/// Google / Gmail: authentic 4-color Gmail M envelope mark.
const LOGO_GMAIL: &str = r##"<svg viewBox="0 0 40 40" width="40" height="40" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true" focusable="false"><path d="M5 14.5V29C5 30.4 6.1 31.5 7.5 31.5H11.5V19.2L5 14.5Z" fill="#4285F4"/><path d="M28.5 31.5H32.5C33.9 31.5 35 30.4 35 29V14.5L28.5 19.2V31.5Z" fill="#34A853"/><path d="M11.5 19.2V10.6L20 17L28.5 10.6V19.2L20 25.5L11.5 19.2Z" fill="#EA4335"/><path d="M5 11.7V14.5L11.5 19.2V10.6L9.7 9.2C7.8 7.8 5 9.2 5 11.7Z" fill="#C5221F"/><path d="M28.5 10.6V19.2L35 14.5V11.7C35 9.2 32.2 7.8 30.3 9.2L28.5 10.6Z" fill="#FBBC05"/></svg>"##;

/// Mailgun: red concentric reticle target mark.
const LOGO_MAILGUN: &str = r##"<svg viewBox="0 0 40 40" width="40" height="40" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true" focusable="false"><circle cx="20" cy="20" r="13.5" stroke="#C02428" stroke-width="3.2"/><circle cx="20" cy="20" r="7.2" stroke="#F06B66" stroke-width="2.6"/><circle cx="20" cy="20" r="3" fill="#C02428"/><line x1="20" y1="2.5" x2="20" y2="9.5" stroke="#C02428" stroke-width="3" stroke-linecap="round"/><line x1="20" y1="30.5" x2="20" y2="37.5" stroke="#C02428" stroke-width="3" stroke-linecap="round"/><line x1="2.5" y1="20" x2="9.5" y2="20" stroke="#C02428" stroke-width="3" stroke-linecap="round"/><line x1="30.5" y1="20" x2="37.5" y2="20" stroke="#C02428" stroke-width="3" stroke-linecap="round"/></svg>"##;

/// Microsoft 365 / Outlook: crisp 4-pane Microsoft brand mark.
const LOGO_OUTLOOK: &str = r##"<svg viewBox="0 0 40 40" width="40" height="40" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true" focusable="false"><rect x="4.5" y="4.5" width="14.5" height="14.5" rx="1" fill="#F25022"/><rect x="21" y="4.5" width="14.5" height="14.5" rx="1" fill="#7FBA00"/><rect x="4.5" y="21" width="14.5" height="14.5" rx="1" fill="#00A4EF"/><rect x="21" y="21" width="14.5" height="14.5" rx="1" fill="#FFB900"/></svg>"##;

/// Postmark: yellow square postal stamp with black envelope emblem.
const LOGO_POSTMARK: &str = r##"<svg viewBox="0 0 40 40" width="40" height="40" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true" focusable="false"><rect x="3" y="3" width="34" height="34" rx="4" fill="#FFDE00"/><rect x="6.5" y="6.5" width="27" height="27" rx="2" stroke="#111111" stroke-width="1.4" stroke-dasharray="2.6 2"/><rect x="10.5" y="13.5" width="19" height="13" rx="1.6" fill="#111111"/><path d="M12 15.2L20 21.2L28 15.2" stroke="#FFDE00" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

/// Resend: sleek black rounded square with white geometric R.
const LOGO_RESEND: &str = r##"<svg viewBox="0 0 40 40" width="40" height="40" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true" focusable="false"><rect x="2" y="2" width="36" height="36" rx="8" fill="#111111"/><path d="M13 10.5H22.2C26.1 10.5 28.6 12.8 28.6 16.2C28.6 18.8 27.1 20.8 24.6 21.6L29.2 29.5H24.3L20.3 22.3H17.3V29.5H13V10.5ZM17.3 18.7H21.7C23.4 18.7 24.4 17.8 24.4 16.3C24.4 14.8 23.4 14 21.7 14H17.3V18.7Z" fill="#FFFFFF"/></svg>"##;

/// SendGrid: iconic 3×3 blue mosaic square mark.
const LOGO_SENDGRID: &str = r##"<svg viewBox="0 0 40 40" width="40" height="40" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true" focusable="false"><rect x="15" y="5" width="10" height="10" fill="#99E1F4"/><rect x="25" y="5" width="10" height="10" fill="#1A82E2"/><rect x="5" y="15" width="10" height="10" fill="#99E1F4"/><rect x="15" y="15" width="10" height="10" fill="#1A82E2"/><rect x="25" y="15" width="10" height="10" fill="#48A9F8"/><rect x="5" y="25" width="10" height="10" fill="#1A82E2"/><rect x="15" y="25" width="10" height="10" fill="#48A9F8"/></svg>"##;

/// SparkPost: signature orange flame/spark mark.
const LOGO_SPARKPOST: &str = r##"<svg viewBox="0 0 40 40" width="40" height="40" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true" focusable="false"><path d="M21.2 4C21.2 4 19.6 9.8 14.8 14.6C10.5 18.9 9.5 22.2 9.5 25.4C9.5 31.3 14.2 36 20 36C25.8 36 30.5 31.3 30.5 25.4C30.5 18.5 24.8 14.2 23.8 10C23.4 8.2 23.8 6.4 24.6 5.2C23.5 4.6 22.3 4.2 21.2 4Z" fill="#FA6423"/><path d="M20 20.5C20 20.5 16.5 23.8 16.5 26.8C16.5 28.8 18.1 30.4 20 30.4C21.9 30.4 23.5 28.8 23.5 26.8C23.5 23.8 20 20.5 20 20.5Z" fill="#FFFFFF"/></svg>"##;
