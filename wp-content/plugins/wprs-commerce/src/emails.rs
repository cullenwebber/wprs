//! Responsive inline-styled HTML transactional emails for WPRS Commerce.
//!
//! Implements all 11 standard modern WooCommerce 9.x transactional emails
//! (`new_order`, `cancelled_order`, `failed_order`, `customer_on_hold_order`,
//! `customer_processing_order`, `customer_completed_order`,
//! `customer_refunded_order`, `customer_invoice`, `customer_note`,
//! `customer_reset_password`, `customer_new_account`) plus low-stock admin
//! alerts, live HTML preview rendering,
//! plain-text conversion, `woocommerce_email_*` filter hooks, and active-theme
//! template overrides (`wp-content/themes/<theme>/woocommerce/emails/<id>.html`).
//!
//! Every user, product, note, URL, and address field is HTML-escaped via
//! [`crate::storefront::esc`].

use crate::cart::Address;
use crate::orders::{Order, OrderFilter, OrderItem};
use crate::settings::CommerceSettings;
use crate::storefront::esc;
use serde::Serialize;
use std::fmt::Write as _;
use wprs_sdk::PluginHost;

const DEFAULT_BASE_COLOR: &str = "#7f54b3";
const DEFAULT_FOOTER_TEMPLATE: &str = "{site_title} — Powered by WPRS Commerce";

/// Metadata describing one of the 11 standard WooCommerce 9.x transactional emails.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EmailTemplateSpec {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub recipient_type: &'static str,
    pub enabled: bool,
    pub recipient_display: String,
    pub default_subject: &'static str,
    pub default_heading: &'static str,
}

/// Return metadata for all 11 standard WooCommerce 9.x transactional emails in
/// canonical WooCommerce settings order.
pub fn list_email_templates(settings: &CommerceSettings) -> Vec<EmailTemplateSpec> {
    let admin_recipient = admin_recipient_display(settings);
    let customer = "Customer".to_owned();

    vec![
        EmailTemplateSpec {
            id: "new_order",
            title: "New order",
            description: "New order emails are sent to chosen recipient(s) when a new order is received.",
            recipient_type: "admin",
            enabled: settings.email_new_order_enabled,
            recipient_display: admin_recipient.clone(),
            default_subject: "[{site_title}]: New order #{order_number}",
            default_heading: "New Order: #{order_number}",
        },
        EmailTemplateSpec {
            id: "cancelled_order",
            title: "Cancelled order",
            description: "Cancelled order emails are sent to chosen recipient(s) when orders have been marked cancelled.",
            recipient_type: "admin",
            enabled: settings.email_cancelled_order_enabled,
            recipient_display: admin_recipient.clone(),
            default_subject: "[{site_title}]: Order #{order_number} has been cancelled",
            default_heading: "Order Cancelled: #{order_number}",
        },
        EmailTemplateSpec {
            id: "failed_order",
            title: "Failed order",
            description: "Failed order emails are sent to chosen recipient(s) when orders have been marked failed.",
            recipient_type: "admin",
            enabled: settings.email_failed_order_enabled,
            recipient_display: admin_recipient,
            default_subject: "[{site_title}]: Order #{order_number} has failed",
            default_heading: "Order Failed: #{order_number}",
        },
        EmailTemplateSpec {
            id: "customer_on_hold_order",
            title: "Order on-hold",
            description: "This is an order notification sent to customers containing order details after an order is placed on-hold.",
            recipient_type: "customer",
            enabled: settings.email_customer_on_hold_enabled,
            recipient_display: customer.clone(),
            default_subject: "Your {site_title} order has been received!",
            default_heading: "Thank you for your order",
        },
        EmailTemplateSpec {
            id: "customer_processing_order",
            title: "Processing order",
            description: "This is an order notification sent to customers containing order details after payment.",
            recipient_type: "customer",
            enabled: settings.email_customer_processing_enabled,
            recipient_display: customer.clone(),
            default_subject: "Your {site_title} order has been received!",
            default_heading: "Thank you for your order",
        },
        EmailTemplateSpec {
            id: "customer_completed_order",
            title: "Completed order",
            description: "Order complete emails are sent to customers when their orders are marked completed and usually indicate that their orders have been shipped.",
            recipient_type: "customer",
            enabled: settings.email_customer_completed_enabled,
            recipient_display: customer.clone(),
            default_subject: "Your {site_title} order is now complete",
            default_heading: "Thanks for shopping with us",
        },
        EmailTemplateSpec {
            id: "customer_refunded_order",
            title: "Refunded order",
            description: "Order refunded emails are sent to customers when their orders are refunded.",
            recipient_type: "customer",
            enabled: settings.email_customer_refunded_enabled,
            recipient_display: customer.clone(),
            default_subject: "Your {site_title} order #{order_number} has been refunded",
            default_heading: "Order Refunded: #{order_number}",
        },
        EmailTemplateSpec {
            id: "customer_invoice",
            title: "Order details",
            description: "Order details / customer invoice emails can be sent to customers containing their order information and payment links.",
            recipient_type: "customer",
            enabled: settings.email_customer_invoice_enabled,
            recipient_display: customer.clone(),
            default_subject: "Details for order #{order_number} on {site_title}",
            default_heading: "Details for order #{order_number}",
        },
        EmailTemplateSpec {
            id: "customer_note",
            title: "Customer note",
            description: "Customer note emails are sent when you add a note to an order.",
            recipient_type: "customer",
            enabled: settings.email_customer_note_enabled,
            recipient_display: customer.clone(),
            default_subject: "Note added to your {site_title} order from {order_date}",
            default_heading: "A note has been added to your order",
        },
        EmailTemplateSpec {
            id: "customer_reset_password",
            title: "Reset password",
            description: "Customer \"reset password\" emails are sent when customers reset their passwords.",
            recipient_type: "customer",
            enabled: settings.email_customer_reset_password_enabled,
            recipient_display: customer.clone(),
            default_subject: "Password Reset Request for {site_title}",
            default_heading: "Password Reset Request",
        },
        EmailTemplateSpec {
            id: "customer_new_account",
            title: "New account",
            description: "Customer \"new account\" emails are sent to the customer when a customer signs up via checkout or account pages.",
            recipient_type: "customer",
            enabled: settings.email_customer_new_account_enabled,
            recipient_display: customer,
            default_subject: "Your {site_title} account has been created!",
            default_heading: "Welcome to {site_title}",
        },
    ]
}

fn admin_recipient_display(settings: &CommerceSettings) -> String {
    let configured = settings.email_new_order_recipient.trim();
    if !configured.is_empty() {
        return configured.to_owned();
    }
    let from = settings.email_from_address.trim();
    if !from.is_empty() {
        return from.to_owned();
    }
    "Store Admin".to_owned()
}

/// Build standard HTML email headers (`Content-Type: text/html; charset=UTF-8`
/// plus `From:` when configured in store settings).
fn html_mail_headers(settings: &CommerceSettings) -> Vec<String> {
    let mut headers = vec!["Content-Type: text/html; charset=UTF-8".to_owned()];
    let from_addr = sanitize_header_value(&settings.email_from_address);
    if !from_addr.is_empty() {
        let from_name = sanitize_header_value(&settings.email_from_name);
        if from_name.is_empty() {
            headers.push(format!("From: {from_addr}"));
        } else {
            headers.push(format!("From: {from_name} <{from_addr}>"));
        }
    }
    headers
}

fn sanitize_header_value(raw: &str) -> String {
    raw.chars()
        .filter(|&c| c != '\r' && c != '\n')
        .collect::<String>()
        .trim()
        .to_owned()
}

fn resolve_admin_recipients<C: PluginHost>(cx: &mut C, settings: &CommerceSettings) -> Vec<String> {
    let configured: Vec<String> = settings
        .email_new_order_recipient
        .split(',')
        .map(sanitize_header_value)
        .filter(|s| !s.is_empty())
        .collect();
    if !configured.is_empty() {
        return configured;
    }
    let admin = sanitize_header_value(&cx.host_admin_email());
    if admin.is_empty() {
        Vec::new()
    } else {
        vec![admin]
    }
}

fn dispatch_html_mail<C: PluginHost>(
    cx: &mut C,
    recipients: &[String],
    subject: &str,
    html: &str,
    settings: &CommerceSettings,
) -> bool {
    if recipients.is_empty() {
        return false;
    }
    let clean_subject = sanitize_header_value(subject);
    let headers = html_mail_headers(settings);
    let mut any_sent = false;
    for to in recipients {
        let trimmed = sanitize_header_value(to);
        if trimmed.is_empty() {
            continue;
        }
        if matches!(
            cx.host_send_mail(&trimmed, &clean_subject, html, &headers),
            Ok(true)
        ) {
            any_sent = true;
        }
    }
    any_sent
}

fn order_recipient_email(order: &Order) -> &str {
    let billing = order.billing.email.trim();
    if !billing.is_empty() {
        billing
    } else {
        order.customer_email.trim()
    }
}

fn customer_greeting_name(order: &Order) -> &str {
    let first = order.billing.first_name.trim();
    if first.is_empty() { "there" } else { first }
}

fn normalize_hex_color(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed.strip_prefix('#')
        && (hex.len() == 3 || hex.len() == 6)
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        trimmed
    } else {
        DEFAULT_BASE_COLOR
    }
}

fn parse_hex_rgb(hex: &str) -> Option<(u32, u32, u32)> {
    let digits = hex.strip_prefix('#')?;
    match digits.len() {
        3 => {
            let r = u32::from_str_radix(&digits[0..1], 16).ok()? * 17;
            let g = u32::from_str_radix(&digits[1..2], 16).ok()? * 17;
            let b = u32::from_str_radix(&digits[2..3], 16).ok()? * 17;
            Some((r, g, b))
        }
        6 => {
            let r = u32::from_str_radix(&digits[0..2], 16).ok()?;
            let g = u32::from_str_radix(&digits[2..4], 16).ok()?;
            let b = u32::from_str_radix(&digits[4..6], 16).ok()?;
            Some((r, g, b))
        }
        _ => None,
    }
}

fn header_contrast_colors(hex: &str) -> (&'static str, &'static str) {
    if let Some((r, g, b)) = parse_hex_rgb(hex) {
        let brightness = (299 * r + 587 * g + 114 * b) / 1000;
        if brightness >= 186 {
            return ("#111827", "rgba(17,24,39,0.72)");
        }
    }
    ("#ffffff", "rgba(255,255,255,0.84)")
}

fn safe_http_or_relative_url(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://")
        || lower.starts_with("http://")
        || (trimmed.starts_with('/') && !trimmed.starts_with("//"))
    {
        Some(trimmed)
    } else {
        None
    }
}

fn format_footer_text(settings: &CommerceSettings) -> String {
    let template = settings.email_footer_text.trim();
    let base = if template.is_empty() {
        DEFAULT_FOOTER_TEMPLATE
    } else {
        template
    };
    base.replace("{site_title}", settings.store_name.trim())
}

fn status_badge_colors(status: &str) -> (&'static str, &'static str) {
    match status.trim().to_ascii_lowercase().as_str() {
        "completed" | "active" => ("#ecfdf5", "#065f46"),
        "processing" | "trialing" => ("#eff6ff", "#1d4ed8"),
        "on-hold" | "pending" | "pending-cancel" => ("#fffbeb", "#92400e"),
        "cancelled" | "failed" | "expired" => ("#fef2f2", "#991b1b"),
        "refunded" => ("#f3f4f6", "#374151"),
        _ => ("#f3f4f6", "#374151"),
    }
}

fn render_address_block(addr: &Address) -> String {
    let mut lines: Vec<String> = Vec::new();
    let name = addr.full_name();
    if !name.is_empty() {
        lines.push(format!("<strong>{}</strong>", esc(&name)));
    }
    if !addr.company.trim().is_empty() {
        lines.push(esc(addr.company.trim()));
    }
    if !addr.address_1.trim().is_empty() {
        lines.push(esc(addr.address_1.trim()));
    }
    if !addr.address_2.trim().is_empty() {
        lines.push(esc(addr.address_2.trim()));
    }
    let city_state_zip = {
        let mut parts = Vec::new();
        if !addr.city.trim().is_empty() {
            parts.push(addr.city.trim().to_owned());
        }
        if !addr.state.trim().is_empty() {
            parts.push(addr.state.trim().to_owned());
        }
        let mut line = parts.join(", ");
        if !addr.postcode.trim().is_empty() {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(addr.postcode.trim());
        }
        line
    };
    if !city_state_zip.is_empty() {
        lines.push(esc(&city_state_zip));
    }
    if !addr.country.trim().is_empty() {
        lines.push(esc(addr.country.trim()));
    }
    if !addr.email.trim().is_empty() {
        lines.push(esc(addr.email.trim()));
    }
    if !addr.phone.trim().is_empty() {
        lines.push(esc(addr.phone.trim()));
    }
    if lines.is_empty() {
        return "<span style=\"color:#6b7280;\">Not provided</span>".to_owned();
    }
    lines.join("<br/>")
}

fn render_store_footer_address(settings: &CommerceSettings) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for field in [
        settings.store_address.trim(),
        settings.store_city.trim(),
        settings.store_state.trim(),
        settings.store_postcode.trim(),
        settings.store_country.trim(),
    ] {
        if !field.is_empty() {
            parts.push(field);
        }
    }
    esc(&parts.join(", "))
}

fn wrap_email_layout(
    settings: &CommerceSettings,
    heading: &str,
    preheader: &str,
    body_html: &str,
) -> String {
    let store_name = esc(&settings.store_name);
    let heading_esc = esc(heading);
    let preheader_esc = esc(preheader);
    let base_color = normalize_hex_color(&settings.email_base_color);
    let (header_fg, eyebrow_fg) = header_contrast_colors(base_color);
    let footer_text_esc = esc(&format_footer_text(settings));
    let header_logo_block = match safe_http_or_relative_url(&settings.email_header_image) {
        Some(url) => format!(
            "<div style=\"text-align:center;margin:0 0 18px;\">\
             <img src=\"{url_esc}\" alt=\"{store_name}\" style=\"max-width:240px;max-height:80px;height:auto;border:0;display:inline-block;\"/>\
             </div>",
            url_esc = esc(url),
        ),
        None => String::new(),
    };
    let store_addr = render_store_footer_address(settings);
    let addr_line = if store_addr.is_empty() {
        String::new()
    } else {
        format!("<p style=\"margin:6px 0 0;font-size:12px;color:#6b7280;\">{store_addr}</p>")
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8"/>
<meta name="viewport" content="width=device-width,initial-scale=1.0"/>
<title>{heading_esc} — {store_name}</title>
</head>
<body style="margin:0;padding:0;background-color:#f7f7f7;color:#3c3c3c;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;-webkit-font-smoothing:antialiased;">
<div style="display:none;max-height:0;overflow:hidden;opacity:0;color:transparent;">{preheader_esc}</div>
<table role="presentation" width="100%" cellspacing="0" cellpadding="0" border="0" style="background-color:#f7f7f7;padding:28px 12px;">
  <tr>
    <td align="center">
      {header_logo_block}
      <table role="presentation" width="100%" cellspacing="0" cellpadding="0" border="0" style="max-width:600px;background-color:#ffffff;border:1px solid #dedede;border-radius:6px;overflow:hidden;box-shadow:0 1px 4px rgba(0,0,0,0.06);">
        <tr>
          <td style="background-color:{base_color};padding:28px 32px;">
            <div style="font-size:12px;font-weight:600;letter-spacing:0.06em;text-transform:uppercase;color:{eyebrow_fg};margin-bottom:6px;">{store_name}</div>
            <h1 style="margin:0;font-size:24px;line-height:1.3;font-weight:700;color:{header_fg};">{heading_esc}</h1>
          </td>
        </tr>
        <tr>
          <td style="padding:32px;">
            {body_html}
          </td>
        </tr>
        <tr>
          <td style="background-color:#f9fafb;border-top:1px solid #e5e7eb;padding:18px 28px;text-align:center;">
            <p style="margin:0;font-size:13px;color:#6b7280;">{footer_text_esc}</p>
            {addr_line}
          </td>
        </tr>
      </table>
    </td>
  </tr>
</table>
</body>
</html>"#
    )
}

fn render_cta_button(label: &str, url: &str, settings: &CommerceSettings) -> String {
    let Some(safe_url) = safe_http_or_relative_url(url) else {
        return String::new();
    };
    let base_color = normalize_hex_color(&settings.email_base_color);
    let (btn_fg, _) = header_contrast_colors(base_color);
    format!(
        "<div style=\"margin:22px 0;\">\
         <a href=\"{href}\" style=\"display:inline-block;padding:12px 24px;background-color:{base_color};color:{btn_fg};text-decoration:none;font-size:14px;font-weight:600;border-radius:6px;\">{text}</a>\
         </div>",
        href = esc(safe_url),
        text = esc(label),
    )
}

fn render_order_details_section(order: &Order, settings: &CommerceSettings) -> String {
    let mut out = String::with_capacity(2048);
    let (badge_bg, badge_fg) = status_badge_colors(&order.status);
    let payment_label = if !order.payment_method_title.trim().is_empty() {
        order.payment_method_title.as_str()
    } else if !order.payment_method.trim().is_empty() {
        order.payment_method.as_str()
    } else {
        "—"
    };

    let _ = write!(
        out,
        "<table role=\"presentation\" width=\"100%\" cellspacing=\"0\" cellpadding=\"0\" border=\"0\" \
         style=\"background-color:#f9fafb;border:1px solid #e5e7eb;border-radius:8px;margin-bottom:22px;\">\
         <tr><td style=\"padding:14px 16px;font-size:13px;line-height:1.6;color:#374151;\">\
         <div style=\"margin-bottom:6px;\"><strong style=\"color:#111827;\">Order:</strong> {order_num} \
         &nbsp;<span style=\"display:inline-block;padding:2px 9px;border-radius:9999px;font-size:11px;font-weight:600;\
         text-transform:uppercase;letter-spacing:0.04em;background-color:{badge_bg};color:{badge_fg};\">{status}</span></div>",
        order_num = esc(&order.order_number),
        status = esc(&order.status),
    );
    if !order.created_at.trim().is_empty() {
        let _ = write!(
            out,
            "<div><strong style=\"color:#111827;\">Date:</strong> {}</div>",
            esc(&order.created_at)
        );
    }
    let _ = write!(
        out,
        "<div><strong style=\"color:#111827;\">Payment Method:</strong> {}</div>",
        esc(payment_label)
    );
    if !order.transaction_id.trim().is_empty() {
        let _ = write!(
            out,
            "<div><strong style=\"color:#111827;\">Transaction ID:</strong> <span style=\"font-family:monospace;\">{}</span></div>",
            esc(&order.transaction_id)
        );
    }
    out.push_str("</td></tr></table>");

    // Line items table
    out.push_str(
        "<table role=\"presentation\" width=\"100%\" cellspacing=\"0\" cellpadding=\"0\" border=\"0\" \
         style=\"border-collapse:collapse;margin-bottom:20px;font-size:14px;\">\
         <thead><tr>\
         <th align=\"left\" style=\"padding:10px 8px;border-bottom:2px solid #e5e7eb;font-size:12px;text-transform:uppercase;letter-spacing:0.04em;color:#6b7280;\">Item</th>\
         <th align=\"center\" style=\"padding:10px 8px;border-bottom:2px solid #e5e7eb;font-size:12px;text-transform:uppercase;letter-spacing:0.04em;color:#6b7280;\">Qty</th>\
         <th align=\"right\" style=\"padding:10px 8px;border-bottom:2px solid #e5e7eb;font-size:12px;text-transform:uppercase;letter-spacing:0.04em;color:#6b7280;\">Total</th>\
         </tr></thead><tbody>",
    );
    if order.items.is_empty() {
        out.push_str(
            "<tr><td colspan=\"3\" style=\"padding:12px 8px;border-bottom:1px solid #e5e7eb;color:#6b7280;\">No line items.</td></tr>",
        );
    } else {
        for item in &order.items {
            let sku_html = if item.sku.trim().is_empty() {
                String::new()
            } else {
                format!(
                    "<div style=\"font-size:12px;color:#6b7280;margin-top:2px;\">SKU: {}</div>",
                    esc(&item.sku)
                )
            };
            let _ = write!(
                out,
                "<tr>\
                 <td style=\"padding:11px 8px;border-bottom:1px solid #e5e7eb;color:#111827;vertical-align:top;\">{name}{sku_html}</td>\
                 <td align=\"center\" style=\"padding:11px 8px;border-bottom:1px solid #e5e7eb;color:#374151;vertical-align:top;\">{qty}</td>\
                 <td align=\"right\" style=\"padding:11px 8px;border-bottom:1px solid #e5e7eb;color:#111827;font-weight:500;vertical-align:top;white-space:nowrap;\">{price}</td>\
                 </tr>",
                name = esc(&item.name),
                qty = item.quantity,
                price = esc(&settings.format_price(item.total_cents)),
            );
        }
    }
    out.push_str("</tbody></table>");

    // Totals summary table
    out.push_str(
        "<table role=\"presentation\" width=\"100%\" cellspacing=\"0\" cellpadding=\"0\" border=\"0\" \
         style=\"border-collapse:collapse;margin-bottom:22px;font-size:14px;\">",
    );
    let _ = write!(
        out,
        "<tr><td style=\"padding:6px 8px;color:#4b5563;\">Subtotal</td>\
         <td align=\"right\" style=\"padding:6px 8px;color:#111827;white-space:nowrap;\">{}</td></tr>",
        esc(&settings.format_price(order.subtotal_cents))
    );
    if order.discount_total_cents > 0 {
        let coupon_note = if order.coupons.is_empty() {
            String::new()
        } else {
            format!(" ({})", esc(&order.coupons.join(", ")))
        };
        let _ = write!(
            out,
            "<tr><td style=\"padding:6px 8px;color:#4b5563;\">Discount{coupon_note}</td>\
             <td align=\"right\" style=\"padding:6px 8px;color:#059669;white-space:nowrap;\">-{}</td></tr>",
            esc(&settings.format_price(order.discount_total_cents))
        );
    }
    let ship_label = if order.shipping_method_title.trim().is_empty() {
        "Shipping".to_owned()
    } else {
        format!("Shipping ({})", esc(&order.shipping_method_title))
    };
    let _ = write!(
        out,
        "<tr><td style=\"padding:6px 8px;color:#4b5563;\">{ship_label}</td>\
         <td align=\"right\" style=\"padding:6px 8px;color:#111827;white-space:nowrap;\">{}</td></tr>",
        esc(&settings.format_price(order.shipping_total_cents))
    );
    if order.tax_total_cents > 0 {
        let _ = write!(
            out,
            "<tr><td style=\"padding:6px 8px;color:#4b5563;\">Tax</td>\
             <td align=\"right\" style=\"padding:6px 8px;color:#111827;white-space:nowrap;\">{}</td></tr>",
            esc(&settings.format_price(order.tax_total_cents))
        );
    }
    if order.refunded_total_cents > 0 {
        let _ = write!(
            out,
            "<tr><td style=\"padding:6px 8px;color:#991b1b;\">Refunded</td>\
             <td align=\"right\" style=\"padding:6px 8px;color:#991b1b;white-space:nowrap;\">-{}</td></tr>",
            esc(&settings.format_price(order.refunded_total_cents))
        );
    }
    let _ = write!(
        out,
        "<tr><td style=\"padding:12px 8px 6px;border-top:2px solid #111827;font-size:16px;font-weight:700;color:#111827;\">Total</td>\
         <td align=\"right\" style=\"padding:12px 8px 6px;border-top:2px solid #111827;font-size:16px;font-weight:700;color:#111827;white-space:nowrap;\">{}</td></tr>",
        esc(&settings.format_price(order.total_cents))
    );
    out.push_str("</table>");

    if !order.customer_note.trim().is_empty() {
        let _ = write!(
            out,
            "<div style=\"background-color:#fffbeb;border:1px solid #fde68a;border-radius:8px;padding:12px 14px;margin-bottom:22px;font-size:13px;color:#78350f;\">\
             <strong style=\"display:block;margin-bottom:4px;\">Customer Note</strong>{}\
             </div>",
            esc(&order.customer_note)
        );
    }

    // Addresses (Billing & Shipping)
    let billing_html = render_address_block(&order.billing);
    let shipping_addr = if order.shipping.is_empty() {
        &order.billing
    } else {
        &order.shipping
    };
    let shipping_html = render_address_block(shipping_addr);
    let _ = write!(
        out,
        "<table role=\"presentation\" width=\"100%\" cellspacing=\"0\" cellpadding=\"0\" border=\"0\">\
         <tr>\
         <td valign=\"top\" width=\"50%\" style=\"padding:12px 12px 12px 0;font-size:13px;line-height:1.55;color:#374151;\">\
           <div style=\"font-size:12px;font-weight:700;text-transform:uppercase;letter-spacing:0.05em;color:#6b7280;margin-bottom:6px;\">Billing Address</div>\
           <div style=\"padding:12px;background-color:#f9fafb;border:1px solid #e5e7eb;border-radius:8px;\">{billing_html}</div>\
         </td>\
         <td valign=\"top\" width=\"50%\" style=\"padding:12px 0 12px 12px;font-size:13px;line-height:1.55;color:#374151;\">\
           <div style=\"font-size:12px;font-weight:700;text-transform:uppercase;letter-spacing:0.05em;color:#6b7280;margin-bottom:6px;\">Shipping Address</div>\
           <div style=\"padding:12px;background-color:#f9fafb;border:1px solid #e5e7eb;border-radius:8px;\">{shipping_html}</div>\
         </td>\
         </tr></table>"
    );

    out
}

struct EmailDraft<'a> {
    template_id: &'a str,
    order_id: i64,
    order_number: &'a str,
    order_status: &'a str,
    order_total: String,
    customer_name: String,
    customer_email: &'a str,
    subject: String,
    heading: String,
    preheader: String,
    body_html: String,
}

fn finalize_email<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    draft: EmailDraft<'_>,
) -> (String, String) {
    let subject =
        crate::hooks::filter_email_subject(cx, draft.template_id, draft.subject, draft.order_id);
    let heading =
        crate::hooks::filter_email_heading(cx, draft.template_id, draft.heading, draft.order_id);
    let default_html = wrap_email_layout(settings, &heading, &draft.preheader, &draft.body_html);

    let base_color = normalize_hex_color(&settings.email_base_color);
    let store_name_esc = esc(&settings.store_name);
    let subject_esc = esc(&subject);
    let heading_esc = esc(&heading);
    let footer_text_esc = esc(&format_footer_text(settings));
    let header_image_esc = safe_http_or_relative_url(&settings.email_header_image)
        .map(esc)
        .unwrap_or_default();
    let order_number_esc = esc(draft.order_number);
    let order_status_esc = esc(draft.order_status);
    let order_total_esc = esc(&draft.order_total);
    let customer_name_esc = esc(&draft.customer_name);
    let customer_email_esc = esc(draft.customer_email);

    let tokens: [(&str, &str); 13] = [
        ("template_id", draft.template_id),
        ("subject", &subject_esc),
        ("heading", &heading_esc),
        ("store_name", &store_name_esc),
        ("base_color", base_color),
        ("header_image", &header_image_esc),
        ("footer_text", &footer_text_esc),
        ("body", &draft.body_html),
        ("order_number", &order_number_esc),
        ("order_status", &order_status_esc),
        ("order_total", &order_total_esc),
        ("customer_name", &customer_name_esc),
        ("customer_email", &customer_email_esc),
    ];
    let rel_path = format!("emails/{}.html", draft.template_id);
    let html = crate::hooks::render_template_with_override(cx, &rel_path, &tokens, &default_html);
    (subject, html)
}

fn order_body_with_intro(order: &Order, settings: &CommerceSettings, intro: &str) -> String {
    let mut body = String::with_capacity(2560);
    let _ = write!(
        body,
        "<p style=\"margin:0 0 20px;font-size:15px;line-height:1.6;color:#374151;\">{}</p>",
        esc(intro)
    );
    body.push_str(&render_order_details_section(order, settings));
    body
}

fn order_draft<'a>(
    template_id: &'a str,
    order: &'a Order,
    settings: &CommerceSettings,
    subject: String,
    heading: String,
    preheader: String,
    body_html: String,
) -> EmailDraft<'a> {
    EmailDraft {
        template_id,
        order_id: order.id,
        order_number: &order.order_number,
        order_status: &order.status,
        order_total: settings.format_price(order.total_cents),
        customer_name: order.billing.full_name(),
        customer_email: order_recipient_email(order),
        subject,
        heading,
        preheader,
        body_html,
    }
}

fn build_new_order_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> (String, String) {
    let subject = format!(
        "[{}] New order {} ({})",
        settings.store_name,
        order.order_number,
        settings.format_price(order.total_cents)
    );
    let customer_name = order.billing.full_name();
    let heading = format!("New Order {}", order.order_number);
    let intro = format!(
        "You have received a new order from {} ({}) for {}.",
        if customer_name.is_empty() {
            "a customer"
        } else {
            customer_name.as_str()
        },
        order_recipient_email(order),
        settings.format_price(order.total_cents),
    );
    let body = order_body_with_intro(order, settings, &intro);
    finalize_email(
        cx,
        settings,
        order_draft("new_order", order, settings, subject, heading, intro, body),
    )
}

fn build_cancelled_order_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> (String, String) {
    let customer_name = order.billing.full_name();
    let who = if customer_name.is_empty() {
        order_recipient_email(order)
    } else {
        customer_name.as_str()
    };
    let subject = format!(
        "[{}]: Order {} has been cancelled",
        settings.store_name, order.order_number
    );
    let heading = format!("Order Cancelled: {}", order.order_number);
    let intro = format!(
        "Notification to let you know — order {} belonging to {} has been cancelled.",
        order.order_number,
        if who.is_empty() { "a customer" } else { who },
    );
    let mut body = String::with_capacity(2800);
    let _ = write!(
        body,
        "<p style=\"margin:0 0 18px;font-size:15px;line-height:1.6;color:#374151;\">{}</p>\
         <div style=\"background-color:#fef2f2;border:1px solid #fecaca;border-radius:8px;padding:14px 16px;margin-bottom:22px;font-size:13px;color:#991b1b;\">\
         <strong>Status:</strong> Order {} is now cancelled. Any reserved inventory has been returned if applicable.\
         </div>",
        esc(&intro),
        esc(&order.order_number),
    );
    body.push_str(&render_order_details_section(order, settings));
    finalize_email(
        cx,
        settings,
        order_draft(
            "cancelled_order",
            order,
            settings,
            subject,
            heading,
            intro,
            body,
        ),
    )
}

fn build_failed_order_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> (String, String) {
    let customer_name = order.billing.full_name();
    let who = if customer_name.is_empty() {
        order_recipient_email(order)
    } else {
        customer_name.as_str()
    };
    let subject = format!(
        "[{}]: Order {} has failed",
        settings.store_name, order.order_number
    );
    let heading = format!("Order Failed: {}", order.order_number);
    let intro = format!(
        "Payment for order {} from {} has failed. Please review the order details below.",
        order.order_number,
        if who.is_empty() { "a customer" } else { who },
    );
    let mut body = String::with_capacity(2800);
    let _ = write!(
        body,
        "<p style=\"margin:0 0 18px;font-size:15px;line-height:1.6;color:#374151;\">{}</p>\
         <div style=\"background-color:#fef2f2;border:1px solid #fecaca;border-radius:8px;padding:14px 16px;margin-bottom:22px;font-size:13px;color:#991b1b;\">\
         <strong>Payment Failed:</strong> Order {} requires attention before fulfillment.\
         </div>",
        esc(&intro),
        esc(&order.order_number),
    );
    body.push_str(&render_order_details_section(order, settings));
    finalize_email(
        cx,
        settings,
        order_draft(
            "failed_order",
            order,
            settings,
            subject,
            heading,
            intro,
            body,
        ),
    )
}

fn build_customer_cancelled_order_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> (String, String) {
    let subject = format!(
        "[{}]: Your order #{} has been cancelled",
        settings.store_name, order.order_number
    );
    let heading = format!("Order Cancelled: #{}", order.order_number);
    let intro = format!(
        "Hi {}, we're sorry to let you know that your order #{} at {} has been cancelled.",
        customer_greeting_name(order),
        order.order_number,
        settings.store_name,
    );
    let mut body = String::with_capacity(2800);
    let _ = write!(
        body,
        "<p style=\"margin:0 0 18px;font-size:15px;line-height:1.6;color:#374151;\">{}</p>\
         <div style=\"background-color:#fef2f2;border:1px solid #fecaca;border-radius:8px;padding:14px 16px;margin-bottom:22px;font-size:13px;color:#991b1b;\">\
         <strong>Order Cancelled:</strong> Order {} has been cancelled.\
         </div>",
        esc(&intro),
        esc(&order.order_number),
    );
    body.push_str(&render_order_details_section(order, settings));
    body.push_str(
        "<p style=\"margin:18px 0 0;font-size:14px;line-height:1.6;color:#6b7280;\">We hope to see you again soon.</p>",
    );
    finalize_email(
        cx,
        settings,
        order_draft(
            "customer_cancelled_order",
            order,
            settings,
            subject,
            heading,
            intro,
            body,
        ),
    )
}

fn build_customer_failed_order_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> (String, String) {
    let subject = format!("Your order at {} was unsuccessful", settings.store_name);
    let heading = "Sorry, your order was unsuccessful".to_owned();
    let intro = format!(
        "Hi {}, unfortunately we couldn't complete your order #{} due to an issue with your payment method.",
        customer_greeting_name(order),
        order.order_number,
    );
    let mut body = String::with_capacity(2900);
    let _ = write!(
        body,
        "<p style=\"margin:0 0 14px;font-size:15px;line-height:1.6;color:#374151;\">{}</p>\
         <p style=\"margin:0 0 18px;font-size:15px;line-height:1.6;color:#374151;\">If you'd like to continue with your purchase, please return to <strong>{}</strong> and try a different method of payment.</p>",
        esc(&intro),
        esc(&settings.store_name),
    );
    let base = cx.host_site_url().trim_end_matches('/').to_owned();
    if !base.is_empty() && order.id > 0 && !order.order_key.trim().is_empty() {
        let pay_url = format!(
            "{base}/checkout/order-pay/{}/?key={}",
            order.id, order.order_key
        );
        body.push_str(&render_cta_button("Pay for this order", &pay_url, settings));
    }
    body.push_str(&render_order_details_section(order, settings));
    let support_email = settings.email_from_address.trim();
    if !support_email.is_empty() {
        let _ = write!(
            body,
            "<p style=\"margin:18px 0 0;font-size:14px;line-height:1.6;color:#6b7280;\">If you need any help with your order, please contact us at {}.</p>",
            esc(support_email),
        );
    }
    finalize_email(
        cx,
        settings,
        order_draft(
            "customer_failed_order",
            order,
            settings,
            subject,
            heading,
            intro,
            body,
        ),
    )
}

fn build_customer_on_hold_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> (String, String) {
    let subject = format!("Your {} order has been received!", settings.store_name);
    let heading = format!("Order {} is on hold", order.order_number);
    let intro = format!(
        "Hi {}, thanks for your order at {}. It is currently on hold until we confirm that payment has been received.",
        customer_greeting_name(order),
        settings.store_name,
    );
    let body = order_body_with_intro(order, settings, &intro);
    finalize_email(
        cx,
        settings,
        order_draft(
            "customer_on_hold_order",
            order,
            settings,
            subject,
            heading,
            intro,
            body,
        ),
    )
}

fn build_customer_processing_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> (String, String) {
    let subject = format!("Your {} order has been received!", settings.store_name);
    let heading = format!("Thank you for your order {}", order.order_number);
    let intro = format!(
        "Hi {}, just to let you know — we have received your order {} at {} and it is now being processed.",
        customer_greeting_name(order),
        order.order_number,
        settings.store_name,
    );
    let body = order_body_with_intro(order, settings, &intro);
    finalize_email(
        cx,
        settings,
        order_draft(
            "customer_processing_order",
            order,
            settings,
            subject,
            heading,
            intro,
            body,
        ),
    )
}

fn build_customer_completed_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> (String, String) {
    let subject = format!("Your {} order is now complete", settings.store_name);
    let heading = "Thanks for shopping with us".to_owned();
    let intro = format!(
        "Hi {}, we have finished processing your order {} at {}.",
        customer_greeting_name(order),
        order.order_number,
        settings.store_name,
    );
    let body = order_body_with_intro(order, settings, &intro);
    finalize_email(
        cx,
        settings,
        order_draft(
            "customer_completed_order",
            order,
            settings,
            subject,
            heading,
            intro,
            body,
        ),
    )
}

fn build_refund_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    amount_cents: i64,
    reason: &str,
    settings: &CommerceSettings,
) -> (String, String) {
    let formatted_refund = settings.format_price(amount_cents);
    let heading = format!("Refund Issued for Order {}", order.order_number);
    let intro = format!(
        "Hi {}, we have processed a refund of {} for your order {} at {}.",
        customer_greeting_name(order),
        formatted_refund,
        order.order_number,
        settings.store_name,
    );

    let mut body = String::with_capacity(2560);
    let _ = write!(
        body,
        "<p style=\"margin:0 0 18px;font-size:15px;line-height:1.6;color:#374151;\">{}</p>",
        esc(&intro)
    );
    let reason_row = if reason.trim().is_empty() {
        String::new()
    } else {
        format!(
            "<div style=\"margin-top:6px;font-size:13px;color:#374151;\"><strong>Reason:</strong> {}</div>",
            esc(reason.trim())
        )
    };
    let _ = write!(
        body,
        "<div style=\"background-color:#fef2f2;border:1px solid #fecaca;border-radius:8px;padding:16px 18px;margin-bottom:22px;\">\
         <div style=\"font-size:12px;font-weight:700;text-transform:uppercase;letter-spacing:0.05em;color:#991b1b;\">Refund Amount</div>\
         <div style=\"font-size:24px;font-weight:700;color:#991b1b;margin-top:4px;\">{amt}</div>\
         {reason_row}\
         </div>",
        amt = esc(&formatted_refund),
    );
    body.push_str(&render_order_details_section(order, settings));

    let subject = format!(
        "[{}] Refund of {} for Order {}",
        settings.store_name, formatted_refund, order.order_number
    );
    finalize_email(
        cx,
        settings,
        order_draft(
            "customer_refunded_order",
            order,
            settings,
            subject,
            heading,
            intro,
            body,
        ),
    )
}

fn build_customer_invoice_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> (String, String) {
    let unpaid = matches!(
        order.status.trim().to_ascii_lowercase().as_str(),
        "pending" | "failed" | "on-hold"
    );
    let subject = format!(
        "Details for order {} on {}",
        order.order_number, settings.store_name
    );
    let heading = format!("Details for order {}", order.order_number);
    let intro = if unpaid {
        format!(
            "Hi {}, an order has been created for you on {}. Please review the details below and complete payment when ready.",
            customer_greeting_name(order),
            settings.store_name,
        )
    } else {
        format!(
            "Hi {}, here are the invoice and order details for your order {} on {}.",
            customer_greeting_name(order),
            order.order_number,
            settings.store_name,
        )
    };

    let mut body = String::with_capacity(2800);
    let _ = write!(
        body,
        "<p style=\"margin:0 0 18px;font-size:15px;line-height:1.6;color:#374151;\">{}</p>",
        esc(&intro)
    );
    if unpaid {
        let base = cx.host_site_url().trim_end_matches('/').to_owned();
        if !base.is_empty() && order.id > 0 {
            let pay_url = format!(
                "{base}/checkout/order-pay/{}/?key={}",
                order.id, order.order_key
            );
            body.push_str(&render_cta_button("Pay for this order", &pay_url, settings));
        }
    }
    body.push_str(&render_order_details_section(order, settings));

    finalize_email(
        cx,
        settings,
        order_draft(
            "customer_invoice",
            order,
            settings,
            subject,
            heading,
            intro,
            body,
        ),
    )
}

fn build_customer_note_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    note_content: &str,
    settings: &CommerceSettings,
) -> (String, String) {
    let date_part = if order.created_at.trim().is_empty() {
        order.order_number.as_str()
    } else {
        order.created_at.trim()
    };
    let subject = format!(
        "Note added to your {} order from {}",
        settings.store_name, date_part
    );
    let heading = "A note has been added to your order".to_owned();
    let intro = format!(
        "Hi {}, the following note has just been added to your order {} at {}:",
        customer_greeting_name(order),
        order.order_number,
        settings.store_name,
    );
    let base_color = normalize_hex_color(&settings.email_base_color);
    let escaped_note = esc(note_content.trim()).replace('\n', "<br/>");

    let mut body = String::with_capacity(2800);
    let _ = write!(
        body,
        "<p style=\"margin:0 0 16px;font-size:15px;line-height:1.6;color:#374151;\">{}</p>\
         <blockquote style=\"margin:0 0 22px;padding:16px 18px;background-color:#f9fafb;border-left:4px solid {base_color};border-radius:0 8px 8px 0;font-size:14px;line-height:1.6;color:#111827;\">{escaped_note}</blockquote>",
        esc(&intro),
    );
    body.push_str(&render_order_details_section(order, settings));

    finalize_email(
        cx,
        settings,
        order_draft(
            "customer_note",
            order,
            settings,
            subject,
            heading,
            intro,
            body,
        ),
    )
}

fn build_reset_password_email<C: PluginHost>(
    cx: &mut C,
    email: &str,
    username: &str,
    reset_url: &str,
    settings: &CommerceSettings,
) -> (String, String) {
    let display_user = if username.trim().is_empty() {
        "there"
    } else {
        username.trim()
    };
    let subject = format!("Password Reset Request for {}", settings.store_name);
    let heading = "Password Reset Request".to_owned();
    let intro = format!(
        "Someone has requested a new password for your account on {}.",
        settings.store_name
    );

    let cta = render_cta_button("Click here to reset your password", reset_url, settings);
    let fallback_link = match safe_http_or_relative_url(reset_url) {
        Some(safe_url) => format!(
            "<p style=\"margin:0 0 18px;font-size:13px;line-height:1.5;color:#6b7280;word-break:break-all;\">\
             Or copy and paste this link into your browser:<br/>\
             <a href=\"{u}\" style=\"color:{color};\">{u}</a>\
             </p>",
            u = esc(safe_url),
            color = normalize_hex_color(&settings.email_base_color),
        ),
        None => String::new(),
    };

    let body = format!(
        "<p style=\"margin:0 0 14px;font-size:15px;line-height:1.6;color:#374151;\">Hi {user},</p>\
         <p style=\"margin:0 0 14px;font-size:15px;line-height:1.6;color:#374151;\">{intro_esc}</p>\
         <p style=\"margin:0 0 18px;font-size:14px;line-height:1.6;color:#374151;\"><strong>Username:</strong> {user}</p>\
         {cta}\
         {fallback_link}\
         <p style=\"margin:0;font-size:13px;line-height:1.6;color:#6b7280;\">If you did not make this request, just ignore this email. Your password will remain unchanged.</p>",
        user = esc(display_user),
        intro_esc = esc(&intro),
    );

    finalize_email(
        cx,
        settings,
        EmailDraft {
            template_id: "customer_reset_password",
            order_id: 0,
            order_number: "",
            order_status: "",
            order_total: String::new(),
            customer_name: display_user.to_owned(),
            customer_email: email.trim(),
            subject,
            heading,
            preheader: intro,
            body_html: body,
        },
    )
}

fn build_new_account_email<C: PluginHost>(
    cx: &mut C,
    email: &str,
    username: &str,
    account_url: &str,
    settings: &CommerceSettings,
) -> (String, String) {
    let display_user = if username.trim().is_empty() {
        "there"
    } else {
        username.trim()
    };
    let subject = format!("Your {} account has been created!", settings.store_name);
    let heading = format!("Welcome to {}", settings.store_name);
    let intro = format!(
        "Thanks for creating an account on {}. Your username is {}.",
        settings.store_name, display_user
    );
    let cta = render_cta_button("Access your account", account_url, settings);

    let body = format!(
        "<p style=\"margin:0 0 14px;font-size:15px;line-height:1.6;color:#374151;\">Hi {user},</p>\
         <p style=\"margin:0 0 14px;font-size:15px;line-height:1.6;color:#374151;\">Thanks for creating an account on <strong>{store}</strong>. Your username is <strong>{user}</strong>.</p>\
         <p style=\"margin:0 0 18px;font-size:15px;line-height:1.6;color:#374151;\">You can access your account area to view orders, change your password, and manage your saved addresses.</p>\
         {cta}\
         <p style=\"margin:0;font-size:14px;line-height:1.6;color:#6b7280;\">We look forward to seeing you soon.</p>",
        user = esc(display_user),
        store = esc(&settings.store_name),
    );

    finalize_email(
        cx,
        settings,
        EmailDraft {
            template_id: "customer_new_account",
            order_id: 0,
            order_number: "",
            order_status: "",
            order_total: String::new(),
            customer_name: display_user.to_owned(),
            customer_email: email.trim(),
            subject,
            heading,
            preheader: intro,
            body_html: body,
        },
    )
}

/// Render a full responsive HTML order email (also usable by the admin UI for email preview/testing).
pub fn render_order_email_html(
    order: &Order,
    settings: &CommerceSettings,
    heading: &str,
    intro: &str,
) -> String {
    let body = order_body_with_intro(order, settings, intro);
    wrap_email_layout(settings, heading, intro, &body)
}

/// Send the admin new-order notification email (`email_new_order_enabled`).
pub fn send_new_order_admin_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) {
    if !settings.email_new_order_enabled {
        return;
    }
    let recipients = resolve_admin_recipients(cx, settings);
    if recipients.is_empty() {
        return;
    }
    let (subject, html) = build_new_order_email(cx, order, settings);
    let _ = dispatch_html_mail(cx, &recipients, &subject, &html, settings);
}

/// Send the admin cancelled-order notification email (`email_cancelled_order_enabled`).
pub fn send_cancelled_order_admin_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> bool {
    if !settings.email_cancelled_order_enabled {
        return false;
    }
    let recipients = resolve_admin_recipients(cx, settings);
    if recipients.is_empty() {
        return false;
    }
    let (subject, html) = build_cancelled_order_email(cx, order, settings);
    dispatch_html_mail(cx, &recipients, &subject, &html, settings)
}

/// Send the admin failed-order notification email (`email_failed_order_enabled`).
pub fn send_failed_order_admin_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> bool {
    if !settings.email_failed_order_enabled {
        return false;
    }
    let recipients = resolve_admin_recipients(cx, settings);
    if recipients.is_empty() {
        return false;
    }
    let (subject, html) = build_failed_order_email(cx, order, settings);
    dispatch_html_mail(cx, &recipients, &subject, &html, settings)
}

/// Send the customer cancelled-order notification email (`customer_cancelled_order`,
/// matching WooCommerce 11.3.1 `WC_Email_Customer_Cancelled_Order`).
pub fn send_customer_cancelled_order_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> bool {
    if !settings.email_cancelled_order_enabled {
        return false;
    }
    let to = order_recipient_email(order);
    if to.is_empty() {
        return false;
    }
    let (subject, html) = build_customer_cancelled_order_email(cx, order, settings);
    dispatch_html_mail(cx, &[to.to_owned()], &subject, &html, settings)
}

/// Send the customer failed-order notification email (`customer_failed_order`,
/// matching WooCommerce 11.3.1 `WC_Email_Customer_Failed_Order`).
pub fn send_customer_failed_order_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> bool {
    if !settings.email_failed_order_enabled {
        return false;
    }
    let to = order_recipient_email(order);
    if to.is_empty() {
        return false;
    }
    let (subject, html) = build_customer_failed_order_email(cx, order, settings);
    dispatch_html_mail(cx, &[to.to_owned()], &subject, &html, settings)
}

/// Send the appropriate order status email based on `order.status`, honoring
/// per-email toggles in [`CommerceSettings`] (including admin alerts for
/// `"cancelled"` and `"failed"`).
pub fn send_order_status_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> bool {
    match order.status.trim().to_ascii_lowercase().as_str() {
        "cancelled" => send_cancelled_order_admin_email(cx, order, settings),
        "failed" => send_failed_order_admin_email(cx, order, settings),
        "on-hold" => {
            if !settings.email_customer_on_hold_enabled {
                return false;
            }
            let to = order_recipient_email(order);
            if to.is_empty() {
                return false;
            }
            let (subject, html) = build_customer_on_hold_email(cx, order, settings);
            dispatch_html_mail(cx, &[to.to_owned()], &subject, &html, settings)
        }
        "processing" => {
            if !settings.email_customer_processing_enabled {
                return false;
            }
            let to = order_recipient_email(order);
            if to.is_empty() {
                return false;
            }
            let (subject, html) = build_customer_processing_email(cx, order, settings);
            dispatch_html_mail(cx, &[to.to_owned()], &subject, &html, settings)
        }
        "completed" => {
            if !settings.email_customer_completed_enabled {
                return false;
            }
            let to = order_recipient_email(order);
            if to.is_empty() {
                return false;
            }
            let (subject, html) = build_customer_completed_email(cx, order, settings);
            dispatch_html_mail(cx, &[to.to_owned()], &subject, &html, settings)
        }
        "refunded" => {
            if !settings.email_customer_refunded_enabled {
                return false;
            }
            let to = order_recipient_email(order);
            if to.is_empty() {
                return false;
            }
            let refund_cents = if order.refunded_total_cents > 0 {
                order.refunded_total_cents
            } else {
                order.total_cents
            };
            let (subject, html) = build_refund_email(cx, order, refund_cents, "", settings);
            dispatch_html_mail(cx, &[to.to_owned()], &subject, &html, settings)
        }
        _ => false,
    }
}

/// Send a customer order email (processing, completed, on-hold, or invoice).
pub fn send_customer_order_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
    heading: &str,
    intro: &str,
) {
    let (template_id, enabled) = if heading.to_ascii_lowercase().contains("invoice") {
        ("customer_invoice", settings.email_customer_invoice_enabled)
    } else {
        match order.status.trim().to_ascii_lowercase().as_str() {
            "on-hold" => (
                "customer_on_hold_order",
                settings.email_customer_on_hold_enabled,
            ),
            "processing" => (
                "customer_processing_order",
                settings.email_customer_processing_enabled,
            ),
            "completed" => (
                "customer_completed_order",
                settings.email_customer_completed_enabled,
            ),
            "refunded" => (
                "customer_refunded_order",
                settings.email_customer_refunded_enabled,
            ),
            _ => ("customer_processing_order", true),
        }
    };
    if !enabled {
        return;
    }
    let to = order_recipient_email(order);
    if to.is_empty() {
        return;
    }
    let default_subject = format!(
        "[{}] {} — Order {}",
        settings.store_name, heading, order.order_number
    );
    let body = order_body_with_intro(order, settings, intro);
    let (subject, html) = finalize_email(
        cx,
        settings,
        order_draft(
            template_id,
            order,
            settings,
            default_subject,
            heading.to_owned(),
            intro.to_owned(),
            body,
        ),
    );
    let _ = dispatch_html_mail(cx, &[to.to_owned()], &subject, &html, settings);
}

/// Send a customer refund confirmation email (`email_customer_refunded_enabled`).
pub fn send_refund_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    amount_cents: i64,
    reason: &str,
    settings: &CommerceSettings,
) {
    if !settings.email_customer_refunded_enabled {
        return;
    }
    let to = order_recipient_email(order);
    if to.is_empty() {
        return;
    }
    let (subject, html) = build_refund_email(cx, order, amount_cents, reason, settings);
    let _ = dispatch_html_mail(cx, &[to.to_owned()], &subject, &html, settings);
}

/// Send the customer invoice / order details email (`email_customer_invoice_enabled`).
pub fn send_customer_invoice_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> bool {
    if !settings.email_customer_invoice_enabled {
        return false;
    }
    let to = order_recipient_email(order);
    if to.is_empty() {
        return false;
    }
    let (subject, html) = build_customer_invoice_email(cx, order, settings);
    dispatch_html_mail(cx, &[to.to_owned()], &subject, &html, settings)
}

/// Send the customer order note email (`email_customer_note_enabled`).
pub fn send_customer_note_email<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    note_content: &str,
    settings: &CommerceSettings,
) -> bool {
    if !settings.email_customer_note_enabled || note_content.trim().is_empty() {
        return false;
    }
    let to = order_recipient_email(order);
    if to.is_empty() {
        return false;
    }
    let (subject, html) = build_customer_note_email(cx, order, note_content, settings);
    dispatch_html_mail(cx, &[to.to_owned()], &subject, &html, settings)
}

/// Send the customer password reset email (`email_customer_reset_password_enabled`).
pub fn send_reset_password_email<C: PluginHost>(
    cx: &mut C,
    email: &str,
    username: &str,
    reset_url: &str,
    settings: &CommerceSettings,
) -> bool {
    if !settings.email_customer_reset_password_enabled {
        return false;
    }
    let to = sanitize_header_value(email);
    if to.is_empty() {
        return false;
    }
    let (subject, html) = build_reset_password_email(cx, &to, username, reset_url, settings);
    dispatch_html_mail(cx, &[to], &subject, &html, settings)
}

/// Send the customer new account welcome email (`email_customer_new_account_enabled`).
pub fn send_new_account_email<C: PluginHost>(
    cx: &mut C,
    email: &str,
    username: &str,
    account_url: &str,
    settings: &CommerceSettings,
) -> bool {
    if !settings.email_customer_new_account_enabled {
        return false;
    }
    let to = sanitize_header_value(email);
    if to.is_empty() {
        return false;
    }
    let (subject, html) = build_new_account_email(cx, &to, username, account_url, settings);
    dispatch_html_mail(cx, &[to], &subject, &html, settings)
}

/// Send an admin low-stock alert email when a managed product falls at or below threshold.
pub fn send_low_stock_email<C: PluginHost>(
    cx: &mut C,
    product_name: &str,
    sku: &str,
    stock_qty: i32,
    settings: &CommerceSettings,
) {
    let recipients = resolve_admin_recipients(cx, settings);
    if recipients.is_empty() {
        return;
    }
    let heading = "Low Stock Alert".to_owned();
    let intro = format!("{product_name} is running low on inventory ({stock_qty} remaining).");
    let sku_display = if sku.trim().is_empty() {
        "—"
    } else {
        sku.trim()
    };
    let (pill_bg, pill_fg) = if stock_qty <= 0 {
        ("#fef2f2", "#991b1b")
    } else {
        ("#fffbeb", "#92400e")
    };

    let body = format!(
        "<p style=\"margin:0 0 18px;font-size:15px;line-height:1.6;color:#374151;\">{intro_esc}</p>\
         <table role=\"presentation\" width=\"100%\" cellspacing=\"0\" cellpadding=\"0\" border=\"0\" \
         style=\"border-collapse:collapse;background-color:#f9fafb;border:1px solid #e5e7eb;border-radius:8px;font-size:14px;\">\
         <tr><td style=\"padding:12px 16px;border-bottom:1px solid #e5e7eb;color:#6b7280;width:40%;\">Product</td>\
             <td style=\"padding:12px 16px;border-bottom:1px solid #e5e7eb;font-weight:600;color:#111827;\">{name}</td></tr>\
         <tr><td style=\"padding:12px 16px;border-bottom:1px solid #e5e7eb;color:#6b7280;\">SKU</td>\
             <td style=\"padding:12px 16px;border-bottom:1px solid #e5e7eb;font-family:monospace;color:#111827;\">{sku_esc}</td></tr>\
         <tr><td style=\"padding:12px 16px;border-bottom:1px solid #e5e7eb;color:#6b7280;\">Current Stock</td>\
             <td style=\"padding:12px 16px;border-bottom:1px solid #e5e7eb;\">\
               <span style=\"display:inline-block;padding:3px 10px;border-radius:9999px;font-weight:700;background-color:{pill_bg};color:{pill_fg};\">{stock_qty}</span>\
             </td></tr>\
         <tr><td style=\"padding:12px 16px;color:#6b7280;\">Low Stock Threshold</td>\
             <td style=\"padding:12px 16px;color:#111827;\">{threshold}</td></tr>\
         </table>",
        intro_esc = esc(&intro),
        name = esc(product_name),
        sku_esc = esc(sku_display),
        threshold = settings.low_stock_threshold,
    );

    let default_subject = format!(
        "[{}] Low stock alert: {} ({} remaining)",
        settings.store_name, product_name, stock_qty
    );
    let (subject, html) = finalize_email(
        cx,
        settings,
        EmailDraft {
            template_id: "low_stock",
            order_id: 0,
            order_number: "",
            order_status: "",
            order_total: String::new(),
            customer_name: String::new(),
            customer_email: "",
            subject: default_subject,
            heading,
            preheader: intro,
            body_html: body,
        },
    );
    let _ = dispatch_html_mail(cx, &recipients, &subject, &html, settings);
}

fn sample_preview_order(settings: &CommerceSettings) -> Order {
    let billing = Address {
        first_name: "Ada".into(),
        last_name: "Lovelace".into(),
        company: "Analytical Studio".into(),
        address_1: "120 Market Street".into(),
        address_2: "Suite 400".into(),
        city: "San Francisco".into(),
        state: "CA".into(),
        postcode: "94105".into(),
        country: "US".into(),
        email: "ada@example.com".into(),
        phone: "(415) 555-0192".into(),
    };
    Order {
        id: 1042,
        order_number: format!("{}1042", settings.order_number_prefix),
        order_key: "wc_order_preview_demo".into(),
        status: "processing".into(),
        currency: settings.currency.clone(),
        customer_id: 42,
        customer_email: "ada@example.com".into(),
        billing: billing.clone(),
        shipping: billing,
        payment_method: "stripe".into(),
        payment_method_title: "Credit / Debit Card (Stripe)".into(),
        transaction_id: "pi_preview_3Qx9Lk2eZvKYlo2C".into(),
        shipping_method: "flat_rate:1".into(),
        shipping_method_title: "Flat rate".into(),
        subtotal_cents: 9200,
        discount_total_cents: 920,
        shipping_total_cents: 800,
        tax_total_cents: 749,
        total_cents: 9829,
        refunded_total_cents: 0,
        coupons: vec!["WELCOME10".into()],
        customer_note: "Please leave the package with the front desk concierge.".into(),
        created_via: "checkout".into(),
        date_paid: "2025-02-14 10:31:00".into(),
        date_completed: String::new(),
        created_at: "2025-02-14 10:30:00".into(),
        updated_at: "2025-02-14 10:31:00".into(),
        items: vec![
            OrderItem {
                id: 1,
                order_id: 1042,
                product_id: 101,
                variation_id: 0,
                name: "Artisan Ceramic Pour-Over".into(),
                sku: "CER-POUR-01".into(),
                quantity: 1,
                unit_price_cents: 4800,
                subtotal_cents: 4800,
                total_cents: 4800,
                tax_cents: 396,
                meta_json: "{}".into(),
            },
            OrderItem {
                id: 2,
                order_id: 1042,
                product_id: 102,
                variation_id: 0,
                name: "Single-Origin Espresso Beans (500g)".into(),
                sku: "BEAN-ESP-500".into(),
                quantity: 2,
                unit_price_cents: 2200,
                subtotal_cents: 4400,
                total_cents: 4400,
                tax_cents: 353,
                meta_json: "{}".into(),
            },
        ],
    }
}

/// Render a live `(subject, full_html)` preview for any of the 11 standard
/// WooCommerce email templates using the store's latest real order if one
/// exists, or a realistic sample order otherwise.
pub fn render_email_preview<C: PluginHost>(
    cx: &mut C,
    template_id: &str,
    settings: &CommerceSettings,
) -> (String, String) {
    let mut order = crate::orders::list_orders(
        cx,
        &OrderFilter {
            page: 1,
            per_page: 1,
            ..Default::default()
        },
    )
    .ok()
    .and_then(|page| page.orders.into_iter().next())
    .unwrap_or_else(|| sample_preview_order(settings));

    let site_url = cx.host_site_url().trim_end_matches('/').to_owned();
    let preview_email = if !order_recipient_email(&order).is_empty() {
        order_recipient_email(&order).to_owned()
    } else {
        "ada@example.com".to_owned()
    };
    let preview_username = if !order.billing.first_name.trim().is_empty() {
        order.billing.first_name.trim().to_ascii_lowercase()
    } else {
        "ada".to_owned()
    };

    match template_id.trim() {
        "new_order" => build_new_order_email(cx, &order, settings),
        "cancelled_order" => {
            order.status = "cancelled".into();
            build_cancelled_order_email(cx, &order, settings)
        }
        "failed_order" => {
            order.status = "failed".into();
            build_failed_order_email(cx, &order, settings)
        }
        "customer_cancelled_order" => {
            order.status = "cancelled".into();
            build_customer_cancelled_order_email(cx, &order, settings)
        }
        "customer_failed_order" => {
            order.status = "failed".into();
            build_customer_failed_order_email(cx, &order, settings)
        }
        "customer_on_hold_order" => {
            order.status = "on-hold".into();
            build_customer_on_hold_email(cx, &order, settings)
        }
        "customer_completed_order" => {
            order.status = "completed".into();
            build_customer_completed_email(cx, &order, settings)
        }
        "customer_refunded_order" => {
            order.status = "refunded".into();
            let refund_cents = if order.refunded_total_cents > 0 {
                order.refunded_total_cents
            } else {
                order.total_cents
            };
            order.refunded_total_cents = refund_cents;
            build_refund_email(
                cx,
                &order,
                refund_cents,
                "Customer requested a refund (preview).",
                settings,
            )
        }
        "customer_invoice" => {
            order.status = "pending".into();
            build_customer_invoice_email(cx, &order, settings)
        }
        "customer_note" => build_customer_note_email(
            cx,
            &order,
            "Your order has shipped via Priority Mail!\nTracking number: 1Z999AA10123456784.",
            settings,
        ),
        "customer_reset_password" => {
            let reset_url = format!(
                "{site_url}/my-account/lost-password/?key=preview-reset-token&login={preview_username}"
            );
            build_reset_password_email(cx, &preview_email, &preview_username, &reset_url, settings)
        }
        "customer_new_account" => {
            let account_url = format!("{site_url}/my-account/");
            build_new_account_email(
                cx,
                &preview_email,
                &preview_username,
                &account_url,
                settings,
            )
        }
        _ => {
            order.status = "processing".into();
            build_customer_processing_email(cx, &order, settings)
        }
    }
}

/// Convert rendered HTML email content into clean readable plain text by
/// stripping `<head>`/`<style>`/`<script>` blocks, preserving line breaks and
/// table row structure, and decoding HTML entities in a single pass.
pub fn html_to_plain_text(html: &str) -> String {
    let mut raw_text = String::with_capacity(html.len() / 2);
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut skip_until_tag: Option<&'static str> = None;

    while i < len {
        if let Some(end_tag) = skip_until_tag {
            let Some(rel_lt) = html[i..].find('<') else {
                break;
            };
            let lt_pos = i + rel_lt;
            let Some(rel_gt) = html[lt_pos..].find('>') else {
                break;
            };
            let tag_inner = html[lt_pos + 1..lt_pos + rel_gt].trim();
            if let Some(closing) = tag_inner.strip_prefix('/') {
                let name = closing
                    .split(|c: char| c.is_ascii_whitespace() || c == '/')
                    .next()
                    .unwrap_or("");
                if name.eq_ignore_ascii_case(end_tag) {
                    skip_until_tag = None;
                }
            }
            i = lt_pos + rel_gt + 1;
            continue;
        }

        if bytes[i] == b'<' {
            let Some(rel_end) = html[i..].find('>') else {
                break;
            };
            let tag_inner = html[i + 1..i + rel_end].trim();
            let is_closing = tag_inner.starts_with('/');
            let name_raw = tag_inner
                .trim_start_matches('/')
                .split(|c: char| c.is_ascii_whitespace() || c == '/')
                .next()
                .unwrap_or("");
            let name = name_raw.to_ascii_lowercase();

            if !is_closing {
                match name.as_str() {
                    "head" => {
                        skip_until_tag = Some("head");
                        i += rel_end + 1;
                        continue;
                    }
                    "style" => {
                        skip_until_tag = Some("style");
                        i += rel_end + 1;
                        continue;
                    }
                    "script" => {
                        skip_until_tag = Some("script");
                        i += rel_end + 1;
                        continue;
                    }
                    "br" | "hr" => raw_text.push('\n'),
                    "li" => raw_text.push_str("\n- "),
                    _ => {}
                }
            } else {
                match name.as_str() {
                    "p" | "div" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li"
                    | "blockquote" | "table" => raw_text.push('\n'),
                    "td" | "th" => raw_text.push(' '),
                    _ => {}
                }
            }
            i += rel_end + 1;
            continue;
        }

        let next_lt = html[i..].find('<').map_or(len, |off| i + off);
        raw_text.push_str(&html[i..next_lt]);
        i = next_lt;
    }

    let decoded = decode_html_entities(&raw_text);
    normalize_plain_text_whitespace(&decoded)
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after_amp = &rest[amp + 1..];
        if let Some(semi) = after_amp.find(';')
            && semi > 0
            && semi <= 12
        {
            let entity = &after_amp[..semi];
            let replacement = match entity {
                "amp" => Some("&".to_owned()),
                "lt" => Some("<".to_owned()),
                "gt" => Some(">".to_owned()),
                "quot" => Some("\"".to_owned()),
                "#39" | "apos" => Some("'".to_owned()),
                "nbsp" => Some(" ".to_owned()),
                "mdash" => Some("—".to_owned()),
                "ndash" => Some("–".to_owned()),
                _ => {
                    if let Some(hex) = entity
                        .strip_prefix("#x")
                        .or_else(|| entity.strip_prefix("#X"))
                    {
                        u32::from_str_radix(hex, 16)
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string())
                    } else if let Some(dec) = entity.strip_prefix('#') {
                        dec.parse::<u32>()
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string())
                    } else {
                        None
                    }
                }
            };
            if let Some(decoded) = replacement {
                out.push_str(&decoded);
                rest = &after_amp[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after_amp;
    }
    out.push_str(rest);
    out
}

fn normalize_plain_text_whitespace(input: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut blank_run = 0usize;
    for raw_line in input.lines() {
        let mut collapsed = String::with_capacity(raw_line.len());
        let mut prev_space = false;
        for ch in raw_line.chars() {
            if ch.is_whitespace() {
                if !prev_space {
                    collapsed.push(' ');
                    prev_space = true;
                }
            } else {
                collapsed.push(ch);
                prev_space = false;
            }
        }
        let trimmed = collapsed.trim();
        if trimmed.is_empty() {
            if !lines.is_empty() && blank_run == 0 {
                lines.push(String::new());
            }
            blank_run += 1;
        } else {
            blank_run = 0;
            lines.push(trimmed.to_owned());
        }
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use wprs_formatting::{
        entities::EntityTables,
        escaping::EscapeContext,
        kses::{KsesContext, KsesState},
        protocols::{ProtocolContext, ProtocolState},
        url::UrlContext,
        utf8::Utf8Context,
    };
    use wprs_hooks::{HookContext, Hooks};
    use wprs_options::{Flags, OptionError, OptionsContext, OptionsWriteContext, Rows};
    use wprs_php::Value as PhpValue;
    use wprs_sdk::cache::ObjectCache;
    use wprs_sdk::{ExtensionContext, ExtensionRegistry, SharedStateMap};

    struct EmailTestHost {
        hooks: Hooks<Self>,
        ext: ExtensionRegistry<Self>,
        cache: ObjectCache,
        entities: EntityTables,
        utf8_charset: Option<bool>,
        protocols: ProtocolState,
        kses: KsesState<OptionError>,
        options: HashMap<Vec<u8>, Vec<u8>>,
        shared_state: SharedStateMap,
        install_root: Option<PathBuf>,
        sent: Vec<(String, String, String, Vec<String>)>,
    }

    impl EmailTestHost {
        fn new() -> Self {
            Self {
                hooks: Hooks::default(),
                ext: ExtensionRegistry::new(),
                cache: ObjectCache::default(),
                entities: EntityTables::default(),
                utf8_charset: Some(true),
                protocols: ProtocolState::default(),
                kses: KsesState::default(),
                options: HashMap::new(),
                shared_state: SharedStateMap::new(),
                install_root: None,
                sent: Vec::new(),
            }
        }
    }

    impl ExtensionContext for EmailTestHost {
        fn extensions(&mut self) -> &mut ExtensionRegistry<Self> {
            &mut self.ext
        }
        fn extensions_ref(&self) -> &ExtensionRegistry<Self> {
            &self.ext
        }
    }

    impl HookContext for EmailTestHost {
        fn hooks(&mut self) -> &mut Hooks<Self> {
            &mut self.hooks
        }
    }

    impl Utf8Context for EmailTestHost {
        type Error = OptionError;
        fn blog_charset(&mut self) -> Result<PhpValue, Self::Error> {
            Ok(PhpValue::String(b"UTF-8".to_vec()))
        }
        fn cached_utf8_charset(&mut self) -> &mut Option<bool> {
            &mut self.utf8_charset
        }
    }

    impl EscapeContext for EmailTestHost {
        fn entity_tables(&self) -> &EntityTables {
            &self.entities
        }
    }

    impl ProtocolContext for EmailTestHost {
        fn protocol_state(&mut self) -> &mut ProtocolState {
            &mut self.protocols
        }
    }

    impl UrlContext for EmailTestHost {
        fn url_entity_tables(&self) -> &EntityTables {
            &self.entities
        }
    }

    impl KsesContext for EmailTestHost {
        fn kses_state(&mut self) -> &mut KsesState<Self::Error> {
            &mut self.kses
        }
    }

    impl wprs_formatting::OptionSanitizeContext for EmailTestHost {}

    impl OptionsContext for EmailTestHost {
        fn cache(&mut self) -> &mut ObjectCache {
            &mut self.cache
        }
        fn option_flags(&self) -> Flags {
            Flags::default()
        }
        fn option_rows(&mut self, _autoload: Option<&[Vec<u8>]>) -> Result<Rows, OptionError> {
            Ok(self
                .options
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect())
        }
        fn option_rows_named(&mut self, names: &[Vec<u8>]) -> Result<Rows, OptionError> {
            Ok(names
                .iter()
                .filter_map(|n| self.options.get(n).map(|v| (n.clone(), v.clone())))
                .collect())
        }
        fn option_value(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>, OptionError> {
            Ok(self.options.get(name).cloned())
        }
    }

    impl OptionsWriteContext for EmailTestHost {
        fn insert_option_row(
            &mut self,
            name: &[u8],
            value: &[u8],
            _autoload: &[u8],
        ) -> Result<bool, OptionError> {
            if self.options.contains_key(name) {
                return Ok(false);
            }
            self.options.insert(name.to_vec(), value.to_vec());
            Ok(true)
        }
        fn update_option_row(
            &mut self,
            name: &[u8],
            value: &[u8],
            _autoload: Option<&[u8]>,
        ) -> Result<bool, OptionError> {
            self.options.insert(name.to_vec(), value.to_vec());
            Ok(true)
        }
        fn delete_option_row(&mut self, name: &[u8]) -> Result<bool, OptionError> {
            Ok(self.options.remove(name).is_some())
        }
        fn option_autoload(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>, OptionError> {
            Ok(self.options.contains_key(name).then(|| b"auto".to_vec()))
        }
        fn autoload_candidates(
            &mut self,
            names: &[Vec<u8>],
            _values: &[Vec<u8>],
        ) -> Result<Vec<Vec<u8>>, OptionError> {
            Ok(names
                .iter()
                .filter(|n| self.options.contains_key(*n))
                .cloned()
                .collect())
        }
        fn set_autoload_rows(
            &mut self,
            _names: &[Vec<u8>],
            _autoload: &[u8],
        ) -> Result<bool, OptionError> {
            Ok(true)
        }
    }

    impl PluginHost for EmailTestHost {
        fn host_site_url(&mut self) -> String {
            "https://shop.example.com".into()
        }
        fn host_admin_url(&mut self, path: &str) -> String {
            format!("https://shop.example.com/wp-admin/{path}")
        }
        fn host_current_user_can(&mut self, _cap: &str) -> bool {
            true
        }
        fn host_create_nonce(&mut self, action: &str) -> String {
            format!("nonce:{action}")
        }
        fn host_verify_nonce(&mut self, nonce: &str, action: &str) -> bool {
            nonce == format!("nonce:{action}")
        }
        fn host_shared_state(&self) -> &SharedStateMap {
            &self.shared_state
        }
        fn host_install_root(&self) -> Option<PathBuf> {
            self.install_root.clone()
        }
        fn host_admin_email(&mut self) -> String {
            "admin@shop.example.com".into()
        }
        fn host_send_mail(
            &mut self,
            to: &str,
            subject: &str,
            body: &str,
            headers: &[String],
        ) -> Result<bool, String> {
            self.sent.push((
                to.to_owned(),
                subject.to_owned(),
                body.to_owned(),
                headers.to_vec(),
            ));
            Ok(true)
        }
    }

    #[test]
    fn registry_lists_all_11_woocommerce_emails_in_order() {
        let settings = CommerceSettings {
            store_name: "Rust Goods".into(),
            email_new_order_recipient: "ops@example.com".into(),
            email_failed_order_enabled: false,
            email_customer_note_enabled: false,
            ..Default::default()
        };

        let specs = list_email_templates(&settings);
        let ids: Vec<&str> = specs.iter().map(|s| s.id).collect();
        assert_eq!(
            ids,
            vec![
                "new_order",
                "cancelled_order",
                "failed_order",
                "customer_on_hold_order",
                "customer_processing_order",
                "customer_completed_order",
                "customer_refunded_order",
                "customer_invoice",
                "customer_note",
                "customer_reset_password",
                "customer_new_account",
            ]
        );
        assert_eq!(specs[0].recipient_type, "admin");
        assert_eq!(specs[0].recipient_display, "ops@example.com");
        assert!(specs[0].enabled);
        assert!(!specs[2].enabled);
        assert!(!specs[8].enabled);
        assert_eq!(specs[3].recipient_type, "customer");
        assert_eq!(specs[3].recipient_display, "Customer");
    }

    #[test]
    fn all_11_email_previews_render_with_brand_styling_and_plain_text() {
        let mut cx = EmailTestHost::new();
        let settings = CommerceSettings {
            store_name: "Acme <Coffee>".into(),
            email_base_color: "#7f54b3".into(),
            email_header_image: "https://cdn.example.com/logo.png".into(),
            email_footer_text: "{site_title} — Craft Roasted Daily".into(),
            ..Default::default()
        };

        for spec in list_email_templates(&settings) {
            let (subject, html) = render_email_preview(&mut cx, spec.id, &settings);
            assert!(!subject.is_empty(), "empty subject for {}", spec.id);
            assert!(
                html.contains("<!DOCTYPE html>"),
                "missing doctype for {}",
                spec.id
            );
            assert!(
                html.contains("background-color:#7f54b3;"),
                "missing base color for {}",
                spec.id
            );
            assert!(
                html.contains("https://cdn.example.com/logo.png"),
                "missing header logo for {}",
                spec.id
            );
            assert!(
                html.contains("Acme &lt;Coffee&gt; — Craft Roasted Daily"),
                "missing escaped footer for {}",
                spec.id
            );
            assert!(
                !html.contains("<Coffee>"),
                "unescaped HTML tag leaked in {}",
                spec.id
            );
            let plain = html_to_plain_text(&html);
            assert!(
                plain.contains("Acme <Coffee>"),
                "plain text missing decoded store name for {}",
                spec.id
            );
            assert!(
                !plain.contains("<!DOCTYPE"),
                "plain text leaked markup for {}",
                spec.id
            );
        }
    }

    #[test]
    fn invalid_color_and_unsafe_urls_are_sanitized_and_xss_escaped() {
        let mut cx = EmailTestHost::new();
        let settings = CommerceSettings {
            store_name: "Shop & Co".into(),
            email_base_color: "red;background:url(evil)".into(),
            email_header_image: "javascript:alert(1)".into(),
            ..Default::default()
        };
        let mut order = sample_preview_order(&settings);
        order.billing.first_name = "<script>alert(1)</script>".into();
        order.items[0].name = "Mug \"Deluxe\" <img src=x onerror=alert(1)>".into();

        assert!(send_customer_note_email(
            &mut cx,
            &order,
            "<b>Note</b> & \"quote\"\nSecond line",
            &settings
        ));
        assert_eq!(cx.sent.len(), 1);
        let (_, _, html, _) = &cx.sent[0];
        assert!(html.contains("background-color:#7f54b3;"));
        assert!(!html.contains("javascript:alert(1)"));
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("&lt;b&gt;Note&lt;/b&gt; &amp; &quot;quote&quot;<br/>Second line"));

        // Reset password rejects javascript: URL
        assert!(send_reset_password_email(
            &mut cx,
            "user@example.com",
            "<b>ada</b>",
            "javascript:alert(1)",
            &settings
        ));
        let (_, _, reset_html, _) = &cx.sent[1];
        assert!(!reset_html.contains("javascript:alert(1)"));
        assert!(reset_html.contains("&lt;b&gt;ada&lt;/b&gt;"));
    }

    #[test]
    fn senders_honor_per_email_toggles_and_status_routing() {
        let mut cx = EmailTestHost::new();
        let mut settings = CommerceSettings::default();
        let mut order = sample_preview_order(&settings);

        // Cancelled & failed routed from send_order_status_email to admin
        order.status = "cancelled".into();
        assert!(send_order_status_email(&mut cx, &order, &settings));
        assert_eq!(cx.sent.last().unwrap().0, "admin@shop.example.com");

        order.status = "failed".into();
        assert!(send_order_status_email(&mut cx, &order, &settings));
        assert_eq!(cx.sent.last().unwrap().0, "admin@shop.example.com");

        // Disable toggles -> returns false and sends nothing
        let before = cx.sent.len();
        settings.email_cancelled_order_enabled = false;
        settings.email_failed_order_enabled = false;
        settings.email_customer_invoice_enabled = false;
        settings.email_customer_note_enabled = false;
        settings.email_customer_reset_password_enabled = false;
        settings.email_customer_new_account_enabled = false;
        settings.email_customer_on_hold_enabled = false;
        settings.email_customer_refunded_enabled = false;

        assert!(!send_cancelled_order_admin_email(
            &mut cx, &order, &settings
        ));
        assert!(!send_failed_order_admin_email(&mut cx, &order, &settings));
        assert!(!send_customer_invoice_email(&mut cx, &order, &settings));
        assert!(!send_customer_note_email(&mut cx, &order, "hi", &settings));
        assert!(!send_reset_password_email(
            &mut cx,
            "a@b.com",
            "ada",
            "https://shop.example.com/reset",
            &settings
        ));
        assert!(!send_new_account_email(
            &mut cx,
            "a@b.com",
            "ada",
            "https://shop.example.com/my-account",
            &settings
        ));
        order.status = "on-hold".into();
        assert!(!send_order_status_email(&mut cx, &order, &settings));
        send_refund_email(&mut cx, &order, 1000, "test", &settings);
        assert_eq!(cx.sent.len(), before);

        // Re-enable invoice + new account and verify delivery
        settings.email_customer_invoice_enabled = true;
        settings.email_customer_new_account_enabled = true;
        order.status = "pending".into();
        assert!(send_customer_invoice_email(&mut cx, &order, &settings));
        assert!(cx.sent.last().unwrap().2.contains("Pay for this order"));
        assert!(send_new_account_email(
            &mut cx,
            "ada@example.com",
            "ada",
            "https://shop.example.com/my-account/",
            &settings
        ));
        assert!(cx.sent.last().unwrap().2.contains("Access your account"));
    }

    #[test]
    fn hooks_and_theme_template_overrides_apply_to_emails() {
        let mut cx = EmailTestHost::new();
        wprs_sdk::hooks::add_filter(
            &mut cx,
            crate::hooks::FILTER_HOOK_EMAIL_SUBJECT,
            10,
            |_cx, subj| format!("[Filtered] {subj}"),
        );
        wprs_sdk::hooks::add_filter(
            &mut cx,
            crate::hooks::FILTER_HOOK_EMAIL_HEADING,
            10,
            |_cx, head| format!("Custom: {head}"),
        );

        // Create temporary theme override for emails/customer_new_account.html
        let unique = format!("wprs_email_override_test_{}", std::process::id());
        let tmp_root = std::env::temp_dir().join(unique);
        let emails_dir = tmp_root
            .join("wp-content")
            .join("themes")
            .join("my-theme")
            .join("woocommerce")
            .join("emails");
        std::fs::create_dir_all(&emails_dir).unwrap();
        std::fs::write(
            emails_dir.join("customer_new_account.html"),
            "<section data-theme=\"override\"><h1>{{heading}}</h1><div>{{body}}</div></section>",
        )
        .unwrap();

        cx.install_root = Some(tmp_root.clone());
        let _ = wprs_sdk::options::update_option(&mut cx, "stylesheet", "my-theme".to_owned());

        let settings = CommerceSettings::default();
        let (subject, html) = render_email_preview(&mut cx, "customer_new_account", &settings);
        assert!(subject.starts_with("[Filtered] "));
        assert!(html.contains("data-theme=\"override\""));
        assert!(html.contains("<h1>Custom: Welcome to WPRS Store</h1>"));

        let _ = std::fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn html_to_plain_text_decodes_entities_once_and_strips_style_blocks() {
        let html = "<!DOCTYPE html><html><head><title>Meta</title><style>.x{color:red}</style></head>\
                    <body><h1>Order #1042</h1><p>Hello &amp;lt;world&amp;gt; &mdash; &quot;Ada&quot;!</p>\
                    <table><tr><td>Mug</td><td>2</td><td>$40.00</td></tr></table></body></html>";
        let plain = html_to_plain_text(html);
        assert!(!plain.contains("Meta"));
        assert!(!plain.contains("color:red"));
        assert!(plain.contains("Order #1042"));
        assert!(plain.contains("Hello &lt;world&gt; — \"Ada\"!"));
        assert!(plain.contains("Mug 2 $40.00"));
    }

    #[test]
    fn customer_cancelled_and_failed_order_emails_send_and_preview() {
        let mut cx = EmailTestHost::new();
        let settings = CommerceSettings {
            store_name: "Rust Goods".into(),
            email_from_address: "support@rustgoods.example".into(),
            ..Default::default()
        };
        let mut order = sample_preview_order(&settings);

        order.status = "cancelled".into();
        assert!(send_customer_cancelled_order_email(
            &mut cx, &order, &settings
        ));
        let (to_c, subj_c, html_c, _) = cx.sent.last().unwrap();
        assert_eq!(to_c, "ada@example.com");
        assert!(subj_c.contains("has been cancelled"));
        assert!(html_c.contains("Order Cancelled"));
        assert!(html_c.contains("We hope to see you again soon."));

        order.status = "failed".into();
        assert!(send_customer_failed_order_email(&mut cx, &order, &settings));
        let (to_f, subj_f, html_f, _) = cx.sent.last().unwrap();
        assert_eq!(to_f, "ada@example.com");
        assert!(subj_f.contains("was unsuccessful"));
        assert!(html_f.contains("Sorry, your order was unsuccessful"));
        assert!(html_f.contains("/checkout/order-pay/"));
        assert!(html_f.contains("support@rustgoods.example"));

        let (prev_c_subj, prev_c_html) =
            render_email_preview(&mut cx, "customer_cancelled_order", &settings);
        assert!(prev_c_subj.contains("has been cancelled"));
        assert!(prev_c_html.contains("<!DOCTYPE html>"));

        let (prev_f_subj, prev_f_html) =
            render_email_preview(&mut cx, "customer_failed_order", &settings);
        assert!(prev_f_subj.contains("was unsuccessful"));
        assert!(prev_f_html.contains("<!DOCTYPE html>"));
    }
}
