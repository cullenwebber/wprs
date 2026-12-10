//! Payment gateways (BACS, Check, Cash on Delivery, Stripe, PayPal, Square, Afterpay/Clearpay,
//! Klarna, Mollie, BTCPay Server), custom `PaymentGatewayProvider` registry integration,
//! gateway refunds, and webhook signature verification.

use crate::crypto::{
    constant_time_eq, hmac_sha256_hex, random_hex, sign_webhook_base64, verify_stripe_signature,
};
use crate::hooks::{find_custom_payment_gateway, list_custom_payment_gateways};
use crate::money::cents_to_decimal_str;
use crate::orders::{Order, add_order_note, get_order, update_order_status};
use crate::schema::{ensure_schema, now_utc_str, row_i64, row_str, sql_str};
use crate::settings::{CommerceSettings, load_settings_arc};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};
use wprs_sdk::PluginHost;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentGatewayInfo {
    pub id: String,
    pub title: String,
    pub description: String,
    pub instructions: String,
    pub enabled: bool,
    pub supports: Vec<String>,
}

/// Return all built-in payment gateways configured in store settings.
pub fn list_gateways(settings: &CommerceSettings) -> Vec<PaymentGatewayInfo> {
    vec![
        PaymentGatewayInfo {
            id: "bacs".into(),
            title: settings.bacs_title.clone(),
            description: settings.bacs_description.clone(),
            instructions: settings.bacs_instructions.clone(),
            enabled: settings.bacs_enabled,
            supports: vec!["products".into()],
        },
        PaymentGatewayInfo {
            id: "cheque".into(),
            title: settings.cheque_title.clone(),
            description: settings.cheque_description.clone(),
            instructions: settings.cheque_instructions.clone(),
            enabled: settings.cheque_enabled,
            supports: vec!["products".into()],
        },
        PaymentGatewayInfo {
            id: "cod".into(),
            title: settings.cod_title.clone(),
            description: settings.cod_description.clone(),
            instructions: settings.cod_instructions.clone(),
            enabled: settings.cod_enabled,
            supports: vec!["products".into()],
        },
        PaymentGatewayInfo {
            id: "stripe".into(),
            title: settings.stripe_title.clone(),
            description: settings.stripe_description.clone(),
            instructions: String::new(),
            enabled: settings.stripe_enabled,
            supports: vec!["products".into(), "refunds".into()],
        },
        PaymentGatewayInfo {
            id: "paypal".into(),
            title: settings.paypal_title.clone(),
            description: settings.paypal_description.clone(),
            instructions: String::new(),
            enabled: settings.paypal_enabled,
            supports: vec!["products".into(), "refunds".into()],
        },
        PaymentGatewayInfo {
            id: "square".into(),
            title: settings.square_title.clone(),
            description: settings.square_description.clone(),
            instructions: String::new(),
            enabled: settings.square_enabled,
            supports: vec![
                "products".into(),
                "refunds".into(),
                "apple_pay".into(),
                "google_pay".into(),
            ],
        },
        PaymentGatewayInfo {
            id: "afterpay".into(),
            title: settings.afterpay_title.clone(),
            description: settings.afterpay_description.clone(),
            instructions: String::new(),
            enabled: settings.afterpay_enabled,
            supports: vec!["products".into(), "refunds".into(), "bnpl".into()],
        },
        PaymentGatewayInfo {
            id: "klarna".into(),
            title: settings.klarna_title.clone(),
            description: settings.klarna_description.clone(),
            instructions: String::new(),
            enabled: settings.klarna_enabled,
            supports: vec!["products".into(), "refunds".into(), "bnpl".into()],
        },
        PaymentGatewayInfo {
            id: "mollie".into(),
            title: settings.mollie_title.clone(),
            description: settings.mollie_description.clone(),
            instructions: String::new(),
            enabled: settings.mollie_enabled,
            supports: vec![
                "products".into(),
                "refunds".into(),
                "ideal".into(),
                "bancontact".into(),
                "sepa".into(),
            ],
        },
        PaymentGatewayInfo {
            id: "btcpay".into(),
            title: settings.btcpay_title.clone(),
            description: settings.btcpay_description.clone(),
            instructions: String::new(),
            enabled: settings.btcpay_enabled,
            supports: vec!["products".into(), "bitcoin".into(), "lightning".into()],
        },
    ]
}

fn build_builtin_gateway(settings: &CommerceSettings, id: &str) -> Option<PaymentGatewayInfo> {
    match id {
        "bacs" => Some(PaymentGatewayInfo {
            id: "bacs".into(),
            title: settings.bacs_title.clone(),
            description: settings.bacs_description.clone(),
            instructions: settings.bacs_instructions.clone(),
            enabled: settings.bacs_enabled,
            supports: vec!["products".into()],
        }),
        "cheque" => Some(PaymentGatewayInfo {
            id: "cheque".into(),
            title: settings.cheque_title.clone(),
            description: settings.cheque_description.clone(),
            instructions: settings.cheque_instructions.clone(),
            enabled: settings.cheque_enabled,
            supports: vec!["products".into()],
        }),
        "cod" => Some(PaymentGatewayInfo {
            id: "cod".into(),
            title: settings.cod_title.clone(),
            description: settings.cod_description.clone(),
            instructions: settings.cod_instructions.clone(),
            enabled: settings.cod_enabled,
            supports: vec!["products".into()],
        }),
        "stripe" => Some(PaymentGatewayInfo {
            id: "stripe".into(),
            title: settings.stripe_title.clone(),
            description: settings.stripe_description.clone(),
            instructions: String::new(),
            enabled: settings.stripe_enabled,
            supports: vec!["products".into(), "refunds".into()],
        }),
        "paypal" => Some(PaymentGatewayInfo {
            id: "paypal".into(),
            title: settings.paypal_title.clone(),
            description: settings.paypal_description.clone(),
            instructions: String::new(),
            enabled: settings.paypal_enabled,
            supports: vec!["products".into(), "refunds".into()],
        }),
        "square" => Some(PaymentGatewayInfo {
            id: "square".into(),
            title: settings.square_title.clone(),
            description: settings.square_description.clone(),
            instructions: String::new(),
            enabled: settings.square_enabled,
            supports: vec![
                "products".into(),
                "refunds".into(),
                "apple_pay".into(),
                "google_pay".into(),
            ],
        }),
        "afterpay" => Some(PaymentGatewayInfo {
            id: "afterpay".into(),
            title: settings.afterpay_title.clone(),
            description: settings.afterpay_description.clone(),
            instructions: String::new(),
            enabled: settings.afterpay_enabled,
            supports: vec!["products".into(), "refunds".into(), "bnpl".into()],
        }),
        "klarna" => Some(PaymentGatewayInfo {
            id: "klarna".into(),
            title: settings.klarna_title.clone(),
            description: settings.klarna_description.clone(),
            instructions: String::new(),
            enabled: settings.klarna_enabled,
            supports: vec!["products".into(), "refunds".into(), "bnpl".into()],
        }),
        "mollie" => Some(PaymentGatewayInfo {
            id: "mollie".into(),
            title: settings.mollie_title.clone(),
            description: settings.mollie_description.clone(),
            instructions: String::new(),
            enabled: settings.mollie_enabled,
            supports: vec![
                "products".into(),
                "refunds".into(),
                "ideal".into(),
                "bancontact".into(),
                "sepa".into(),
            ],
        }),
        "btcpay" => Some(PaymentGatewayInfo {
            id: "btcpay".into(),
            title: settings.btcpay_title.clone(),
            description: settings.btcpay_description.clone(),
            instructions: String::new(),
            enabled: settings.btcpay_enabled,
            supports: vec!["products".into(), "bitcoin".into(), "lightning".into()],
        }),
        _ => None,
    }
}

fn builtin_gateway_enabled_flags(settings: &CommerceSettings) -> [(&'static str, bool); 10] {
    [
        ("bacs", settings.bacs_enabled),
        ("cheque", settings.cheque_enabled),
        ("cod", settings.cod_enabled),
        ("stripe", settings.stripe_enabled),
        ("paypal", settings.paypal_enabled),
        ("square", settings.square_enabled),
        ("afterpay", settings.afterpay_enabled),
        ("klarna", settings.klarna_enabled),
        ("mollie", settings.mollie_enabled),
        ("btcpay", settings.btcpay_enabled),
    ]
}

pub fn enabled_gateways(settings: &CommerceSettings) -> Vec<PaymentGatewayInfo> {
    let mut out = Vec::with_capacity(4);
    for (id, enabled) in builtin_gateway_enabled_flags(settings) {
        if enabled && let Some(info) = build_builtin_gateway(settings, id) {
            out.push(info);
        }
    }
    out
}

pub fn find_gateway(settings: &CommerceSettings, id: &str) -> Option<PaymentGatewayInfo> {
    let key = id.trim().to_ascii_lowercase();
    build_builtin_gateway(settings, &key)
}

/// Return all built-in payment gateways merged with any registered custom
/// [`crate::hooks::PaymentGatewayProvider`] extensions.
///
/// If a custom provider uses the same ID (case-insensitively) as a built-in gateway,
/// its metadata replaces the built-in entry; otherwise it is appended in registration order.
pub fn list_gateways_with_custom<C: PluginHost>(
    cx: &C,
    settings: &CommerceSettings,
) -> Vec<PaymentGatewayInfo> {
    let mut gateways = list_gateways(settings);
    for provider in list_custom_payment_gateways(cx) {
        let spec = provider.spec(settings);
        let info = PaymentGatewayInfo {
            id: spec.id,
            title: spec.title,
            description: spec.description,
            instructions: String::new(),
            enabled: spec.enabled,
            supports: spec.supports,
        };
        if let Some(existing) = gateways
            .iter_mut()
            .find(|g| g.id.eq_ignore_ascii_case(&info.id))
        {
            *existing = info;
        } else {
            gateways.push(info);
        }
    }
    let ext_reg = cx
        .host_shared_state()
        .get_or_init(wprs_sdk::ExternalGatewayRegistry::default);
    if let Ok(ext_list) = ext_reg.gateways.read() {
        for spec in ext_list.iter() {
            let info = PaymentGatewayInfo {
                id: spec.id.clone(),
                title: spec.title.clone(),
                description: spec.description.clone(),
                instructions: String::new(),
                enabled: spec.enabled,
                supports: spec.supports.clone(),
            };
            if let Some(existing) = gateways
                .iter_mut()
                .find(|g| g.id.eq_ignore_ascii_case(&info.id))
            {
                *existing = info;
            } else {
                gateways.push(info);
            }
        }
    }
    gateways
}

/// Return all enabled payment gateways (built-in plus registered custom providers).
pub fn enabled_gateways_with_custom<C: PluginHost>(
    cx: &C,
    settings: &CommerceSettings,
) -> Vec<PaymentGatewayInfo> {
    let mut gateways = list_gateways_with_custom(cx, settings);
    gateways.retain(|g| g.enabled);
    gateways
}

/// Fast path returning only enabled gateway IDs (built-in plus registered custom providers)
/// without allocating titles, descriptions, instructions, or capability vectors.
pub fn enabled_gateway_ids_with_custom<C: PluginHost>(
    cx: &C,
    settings: &CommerceSettings,
) -> Vec<String> {
    let custom = list_custom_payment_gateways(cx);
    if custom.is_empty() {
        let mut ids = Vec::with_capacity(4);
        for (id, enabled) in builtin_gateway_enabled_flags(settings) {
            if enabled {
                ids.push(id.to_owned());
            }
        }
        return ids;
    }
    enabled_gateways_with_custom(cx, settings)
        .into_iter()
        .map(|g| g.id)
        .collect()
}

/// Find a payment gateway by ID across built-in gateways and registered custom providers.
pub fn find_gateway_with_custom<C: PluginHost>(
    cx: &C,
    settings: &CommerceSettings,
    id: &str,
) -> Option<PaymentGatewayInfo> {
    for provider in list_custom_payment_gateways(cx) {
        let spec = provider.spec(settings);
        if spec.id.eq_ignore_ascii_case(id) {
            return Some(PaymentGatewayInfo {
                id: spec.id,
                title: spec.title,
                description: spec.description,
                instructions: String::new(),
                enabled: spec.enabled,
                supports: spec.supports,
            });
        }
    }
    find_gateway(settings, id)
}

#[derive(Debug, Clone)]
pub struct PaymentOutcome {
    pub next_status: String,
    pub transaction_id: String,
    pub redirect_url: Option<String>,
    pub note: String,
    pub paid: bool,
}

/// Process a newly created order with the chosen payment gateway.
pub fn process_payment<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> Result<PaymentOutcome, String> {
    let base = cx.host_site_url().trim_end_matches('/').to_owned();
    let receipt_url = format!(
        "{base}/checkout/order-received/{}/?key={}",
        order.id, order.order_key
    );

    if order.total_cents <= 0 {
        return Ok(PaymentOutcome {
            next_status: "processing".into(),
            transaction_id: format!("free_{}", random_hex(6)),
            redirect_url: Some(receipt_url),
            note: "Zero-total order marked processing automatically.".into(),
            paid: true,
        });
    }

    match order.payment_method.trim().to_ascii_lowercase().as_str() {
        "bacs" => Ok(PaymentOutcome {
            next_status: "on-hold".into(),
            transaction_id: String::new(),
            redirect_url: Some(receipt_url),
            note: "Awaiting direct bank transfer (BACS) payment.".into(),
            paid: false,
        }),
        "cheque" => Ok(PaymentOutcome {
            next_status: "on-hold".into(),
            transaction_id: String::new(),
            redirect_url: Some(receipt_url),
            note: "Awaiting check payment.".into(),
            paid: false,
        }),
        "cod" => Ok(PaymentOutcome {
            next_status: "on-hold".into(),
            transaction_id: String::new(),
            redirect_url: Some(receipt_url),
            note: "Payment to be made upon delivery (COD); awaiting payment confirmation.".into(),
            paid: false,
        }),
        "stripe" => process_stripe_payment(cx, order, settings, &receipt_url),
        "paypal" => process_paypal_payment(cx, order, settings),
        "square" => process_square_payment(cx, order, settings, &receipt_url),
        "afterpay" => process_afterpay_payment(cx, order, settings, &receipt_url),
        "klarna" => process_klarna_payment(cx, order, settings, &receipt_url),
        "mollie" => process_mollie_payment(cx, order, settings, &receipt_url),
        "btcpay" => process_btcpay_payment(cx, order, settings, &receipt_url),
        other => {
            if let Some(custom) = find_custom_payment_gateway(cx, other) {
                let res = custom.process_payment(order, settings)?;
                let next_status = if res.next_status.trim().is_empty() {
                    if res.paid { "processing" } else { "pending" }.to_owned()
                } else {
                    res.next_status
                };
                let note = if res.note.trim().is_empty() {
                    format!("Payment processed via {}.", custom.title(settings))
                } else {
                    res.note
                };
                Ok(PaymentOutcome {
                    next_status,
                    transaction_id: res.transaction_id,
                    redirect_url: res.redirect_url.or(Some(receipt_url)),
                    note,
                    paid: res.paid,
                })
            } else {
                // Check drop-in WASM payment gateway hook (`wprs_commerce_process_gateway_<id>`).
                let hook_name = format!("wprs_commerce_process_gateway_{other}");
                let order_json = serde_json::to_string(order).unwrap_or_else(|_| "{}".into());
                let raw = wprs_sdk::hooks::apply_filters_dynamic(
                    cx,
                    &hook_name,
                    wprs_php::Value::Null,
                    &[wprs_php::Value::String(order_json.into_bytes())],
                );
                if let wprs_php::Value::String(bytes) = raw
                    && let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(&bytes)
                {
                    if parsed.get("ok").and_then(serde_json::Value::as_bool) == Some(true) {
                        let res = parsed.get("result").cloned().unwrap_or_default();
                        let paid = res
                            .get("paid")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false);
                        let next_status = res
                            .get("next_status")
                            .and_then(serde_json::Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(if paid { "processing" } else { "pending" })
                            .to_owned();
                        let transaction_id = res
                            .get("transaction_id")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("")
                            .to_owned();
                        let redirect_url = res
                            .get("redirect_url")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_owned)
                            .or(Some(receipt_url));
                        let note = res
                            .get("note")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("Payment processed via external gateway.")
                            .to_owned();
                        return Ok(PaymentOutcome {
                            next_status,
                            transaction_id,
                            redirect_url,
                            note,
                            paid,
                        });
                    }
                    let err = parsed
                        .get("error")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("External payment gateway failed");
                    return Err(err.to_owned());
                }
                Err(format!("Unsupported payment method: '{other}'"))
            }
        }
    }
}

/// Client parameters returned when creating an embedded Stripe PaymentIntent.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StripeIntentResult {
    pub client_secret: String,
    pub payment_intent_id: String,
    pub publishable_key: String,
}

/// Create a Stripe PaymentIntent for the embedded Stripe Payment Element.
pub fn create_stripe_payment_intent<C: PluginHost>(
    cx: &mut C,
    amount_cents: i64,
    currency: &str,
    customer_email: &str,
    order_id: Option<i64>,
    settings: &CommerceSettings,
) -> Result<StripeIntentResult, String> {
    if !settings.stripe_enabled {
        return Err("Stripe payment gateway is not enabled in Commerce Settings".into());
    }
    if amount_cents <= 0 {
        return Err("Payment amount must be greater than zero".into());
    }
    let secret = settings.stripe_secret_key.trim();
    let publishable = settings.stripe_publishable_key.trim();
    if secret.is_empty() || publishable.is_empty() {
        return Err(
            "Stripe publishable key and secret key must be configured in Commerce Settings".into(),
        );
    }

    let cur_lower = if currency.trim().is_empty() {
        settings.currency.to_ascii_lowercase()
    } else {
        currency.trim().to_ascii_lowercase()
    };
    let mut form_pairs: Vec<(String, String)> = vec![
        ("amount".into(), amount_cents.to_string()),
        ("currency".into(), cur_lower),
        ("automatic_payment_methods[enabled]".into(), "true".into()),
        ("setup_future_usage".into(), "off_session".into()),
    ];
    if !customer_email.trim().is_empty() {
        form_pairs.push(("receipt_email".into(), customer_email.trim().to_owned()));
    }
    if let Some(oid) = order_id
        && oid > 0
    {
        form_pairs.push(("metadata[order_id]".into(), oid.to_string()));
    }

    let encoded_body = encode_form_pairs(&form_pairs);
    let headers = stripe_form_headers(secret);
    let (status, resp_body) = cx.host_http_post(
        "https://api.stripe.com/v1/payment_intents",
        &headers,
        encoded_body.as_bytes(),
    )?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&resp_body);
        return Err(format!(
            "Stripe PaymentIntent creation failed (HTTP {status}): {snippet}"
        ));
    }
    let parsed: JsonValue = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("Invalid Stripe PaymentIntent JSON response: {e}"))?;
    if let Some(err_obj) = parsed.get("error").filter(|v| !v.is_null()) {
        let msg = err_obj
            .get("message")
            .and_then(JsonValue::as_str)
            .unwrap_or("Stripe PaymentIntent returned an error");
        return Err(format!("Stripe PaymentIntent error: {msg}"));
    }
    let payment_intent_id = parsed
        .get("id")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Stripe PaymentIntent response missing id".to_string())?
        .to_owned();
    let client_secret = parsed
        .get("client_secret")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Stripe PaymentIntent response missing client_secret".to_string())?
        .to_owned();

    Ok(StripeIntentResult {
        client_secret,
        payment_intent_id,
        publishable_key: publishable.to_owned(),
    })
}

fn is_valid_stripe_pi_id(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("pi_") else {
        return false;
    };
    !rest.is_empty()
        && rest.len() <= 120
        && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn process_stripe_payment<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
    receipt_url: &str,
) -> Result<PaymentOutcome, String> {
    let existing_tx = order.transaction_id.trim();
    let secret = settings.stripe_secret_key.trim();
    if !existing_tx.is_empty() {
        if !is_valid_stripe_pi_id(existing_tx) {
            return Err("Invalid Stripe PaymentIntent identifier".into());
        }
        // Prevent PaymentIntent replay across orders.
        let p = cx.host_table_prefix();
        let replay = cx.host_db_query(&format!(
            "SELECT id FROM {p}wc_orders WHERE transaction_id = {} AND id != {} LIMIT 1",
            sql_str(cx, existing_tx),
            order.id
        ))?;
        if !replay.is_empty() {
            return Err("This Stripe PaymentIntent has already been used for another order".into());
        }

        if !secret.is_empty() {
            let url = format!("https://api.stripe.com/v1/payment_intents/{existing_tx}");
            let headers = vec![("Authorization".into(), format!("Bearer {secret}"))];
            let (status, resp_body) = cx.host_http_get(&url, &headers)?;
            if !(200..300).contains(&status) {
                return Err(format!(
                    "Stripe PaymentIntent verification failed (HTTP {status})"
                ));
            }
            let parsed: JsonValue = serde_json::from_slice(&resp_body)
                .map_err(|e| format!("Invalid Stripe PaymentIntent verification JSON: {e}"))?;
            let verified_id = parsed.get("id").and_then(JsonValue::as_str).unwrap_or("");
            if !constant_time_eq(verified_id.as_bytes(), existing_tx.as_bytes()) {
                return Err("Stripe PaymentIntent ID mismatch".into());
            }
            let pi_status = parsed
                .get("status")
                .and_then(JsonValue::as_str)
                .unwrap_or("");
            if pi_status != "succeeded" {
                return Err(format!(
                    "Stripe PaymentIntent has not succeeded (status: {pi_status})"
                ));
            }
            let amount_received = parsed
                .get("amount_received")
                .and_then(JsonValue::as_i64)
                .unwrap_or(0);
            if amount_received < order.total_cents {
                return Err(format!(
                    "Stripe PaymentIntent amount_received ({amount_received}) is less than order total ({})",
                    order.total_cents
                ));
            }
            let pi_currency = parsed
                .get("currency")
                .and_then(JsonValue::as_str)
                .map(str::trim)
                .unwrap_or("");
            let expected_currency = if order.currency.trim().is_empty() {
                settings.currency.trim()
            } else {
                order.currency.trim()
            };
            if pi_currency.is_empty() || !pi_currency.eq_ignore_ascii_case(expected_currency) {
                return Err(format!(
                    "Stripe PaymentIntent currency '{pi_currency}' does not match order currency '{expected_currency}'"
                ));
            }
            if let Some(meta_oid) = parsed.pointer("/metadata/order_id") {
                let meta_oid_str = match meta_oid {
                    JsonValue::String(s) => s.trim().to_owned(),
                    JsonValue::Number(n) => n.to_string(),
                    _ => String::new(),
                };
                if !meta_oid_str.is_empty() && meta_oid_str != order.id.to_string() {
                    return Err(
                        "Stripe PaymentIntent metadata order_id does not match this order".into(),
                    );
                }
            }
            return Ok(PaymentOutcome {
                next_status: "processing".into(),
                transaction_id: existing_tx.to_owned(),
                redirect_url: Some(receipt_url.to_owned()),
                note: format!("Stripe PaymentIntent verified and confirmed ({existing_tx})."),
                paid: true,
            });
        }

        if settings.stripe_test_mode && existing_tx.starts_with("pi_test_") {
            return Ok(PaymentOutcome {
                next_status: "processing".into(),
                transaction_id: existing_tx.to_owned(),
                redirect_url: Some(receipt_url.to_owned()),
                note: format!("Stripe test-mode PaymentIntent confirmed inline ({existing_tx})."),
                paid: true,
            });
        }
        return Err(
            "Stripe PaymentIntent cannot be verified without a configured Stripe secret key".into(),
        );
    }

    if secret.is_empty() {
        if settings.stripe_test_mode {
            let tx = format!("pi_test_{}", random_hex(12));
            return Ok(PaymentOutcome {
                next_status: "processing".into(),
                transaction_id: tx.clone(),
                redirect_url: Some(receipt_url.to_owned()),
                note: format!("Stripe test-mode payment captured ({tx})."),
                paid: true,
            });
        }
        return Err("Stripe secret key is not configured in Commerce Settings".into());
    }

    let base = cx.host_site_url().trim_end_matches('/').to_owned();
    let cancel_url = format!("{base}/checkout/?cancelled={}", order.id);
    let mut form_pairs: Vec<(String, String)> = vec![
        ("mode".into(), "payment".into()),
        ("customer_creation".into(), "always".into()),
        (
            "payment_intent_data[setup_future_usage]".into(),
            "off_session".into(),
        ),
        ("success_url".into(), receipt_url.to_owned()),
        ("cancel_url".into(), cancel_url),
        ("client_reference_id".into(), order.id.to_string()),
        ("metadata[order_id]".into(), order.id.to_string()),
        ("metadata[order_key]".into(), order.order_key.clone()),
    ];
    if !order.billing.email.is_empty() {
        form_pairs.push(("customer_email".into(), order.billing.email.clone()));
    }
    let currency_lower = order.currency.to_ascii_lowercase();
    form_pairs.push(("line_items[0][price_data][currency]".into(), currency_lower));
    form_pairs.push((
        "line_items[0][price_data][product_data][name]".into(),
        format!("Order {}", order.order_number),
    ));
    form_pairs.push((
        "line_items[0][price_data][unit_amount]".into(),
        order.total_cents.to_string(),
    ));
    form_pairs.push(("line_items[0][quantity]".into(), "1".into()));

    let encoded_body = encode_form_pairs(&form_pairs);
    let headers = stripe_form_headers(secret);

    let (status, resp_body) = cx.host_http_post(
        "https://api.stripe.com/v1/checkout/sessions",
        &headers,
        encoded_body.as_bytes(),
    )?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&resp_body);
        return Err(format!(
            "Stripe Checkout Session failed (HTTP {status}): {snippet}"
        ));
    }
    let parsed: JsonValue = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("Invalid Stripe API JSON response: {e}"))?;
    let session_id = parsed
        .get("id")
        .and_then(JsonValue::as_str)
        .unwrap_or_default()
        .to_owned();
    let checkout_url = parsed
        .get("url")
        .and_then(JsonValue::as_str)
        .map(str::to_owned);

    Ok(PaymentOutcome {
        next_status: "pending".into(),
        transaction_id: session_id.clone(),
        redirect_url: checkout_url.or_else(|| Some(receipt_url.to_owned())),
        note: format!(
            "Stripe Checkout Session created ({session_id}). Awaiting webhook confirmation."
        ),
        paid: false,
    })
}

fn paypal_base_url(settings: &CommerceSettings) -> &'static str {
    if settings.paypal_sandbox {
        "https://api-m.sandbox.paypal.com"
    } else {
        "https://api-m.paypal.com"
    }
}

/// Obtain a PayPal OAuth2 Bearer access token using Client Credentials flow.
pub fn paypal_get_access_token<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
) -> Result<String, String> {
    let client_id = settings.paypal_client_id.trim();
    let client_secret = settings.paypal_client_secret.trim();
    if client_id.is_empty() || client_secret.is_empty() {
        return Err(
            "PayPal client ID and client secret are not configured in Commerce Settings".into(),
        );
    }
    let base = paypal_base_url(settings);
    let auth =
        base64::engine::general_purpose::STANDARD.encode(format!("{client_id}:{client_secret}"));
    let headers = vec![
        ("Authorization".into(), format!("Basic {auth}")),
        (
            "Content-Type".into(),
            "application/x-www-form-urlencoded".into(),
        ),
        ("Accept".into(), "application/json".into()),
    ];
    let (status, resp_body) = cx.host_http_post(
        &format!("{base}/v1/oauth2/token"),
        &headers,
        b"grant_type=client_credentials",
    )?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&resp_body);
        return Err(format!(
            "PayPal OAuth token request failed (HTTP {status}): {snippet}"
        ));
    }
    let parsed: JsonValue = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("Invalid PayPal OAuth JSON response: {e}"))?;
    parsed
        .get("access_token")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "PayPal OAuth response missing access_token".to_string())
}

fn process_paypal_payment<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> Result<PaymentOutcome, String> {
    let site = cx.host_site_url().trim_end_matches('/').to_owned();
    let receipt_url = format!(
        "{site}/checkout/order-received/{}/?key={}",
        order.id, order.order_key
    );

    if settings.paypal_client_id.trim().is_empty()
        || settings.paypal_client_secret.trim().is_empty()
    {
        return Ok(PaymentOutcome {
            next_status: "on-hold".into(),
            transaction_id: String::new(),
            redirect_url: Some(receipt_url),
            note: "PayPal API credentials are not configured in Commerce Settings. Order placed on hold — configure PayPal Client ID and Secret to enable checkout redirects.".into(),
            paid: false,
        });
    }

    let access_token = paypal_get_access_token(cx, settings)?;
    let base = paypal_base_url(settings);
    let currency = if order.currency.trim().is_empty() {
        settings.currency.to_ascii_uppercase()
    } else {
        order.currency.trim().to_ascii_uppercase()
    };
    let value = cents_to_decimal_str(order.total_cents, &currency);
    let return_url = format!(
        "{site}/wprs-commerce/paypal/return?order_id={}&key={}",
        order.id,
        url_encode(&order.order_key)
    );
    let cancel_url = format!("{site}/checkout/?paypal_cancelled=1");

    let payload = json!({
        "intent": "CAPTURE",
        "purchase_units": [{
            "reference_id": order.order_number,
            "custom_id": order.id.to_string(),
            "amount": {
                "currency_code": currency,
                "value": value,
            },
        }],
        "application_context": {
            "brand_name": settings.store_name,
            "return_url": return_url,
            "cancel_url": cancel_url,
        },
    });
    let body_bytes =
        serde_json::to_vec(&payload).map_err(|e| format!("Failed to encode PayPal order: {e}"))?;
    let headers = paypal_json_headers(&access_token);
    let (status, resp_body) =
        cx.host_http_post(&format!("{base}/v2/checkout/orders"), &headers, &body_bytes)?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&resp_body);
        return Err(format!(
            "PayPal Order creation failed (HTTP {status}): {snippet}"
        ));
    }
    let parsed: JsonValue = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("Invalid PayPal Order JSON response: {e}"))?;
    let paypal_id = parsed
        .get("id")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "PayPal Order response missing id".to_string())?
        .to_owned();
    let approve_url = parsed
        .get("links")
        .and_then(JsonValue::as_array)
        .and_then(|links| {
            links.iter().find_map(|link| {
                let rel = link.get("rel").and_then(JsonValue::as_str)?;
                if rel == "approve" || rel == "payer-action" {
                    link.get("href")
                        .and_then(JsonValue::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                } else {
                    None
                }
            })
        });

    Ok(PaymentOutcome {
        next_status: "pending".into(),
        transaction_id: paypal_id.clone(),
        redirect_url: approve_url.or(Some(receipt_url)),
        note: format!("PayPal Order created ({paypal_id}). Awaiting customer approval."),
        paid: false,
    })
}

/// Capture an approved PayPal Orders v2 payment and mark the order `processing`.
pub fn capture_paypal_order<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
    paypal_token: &str,
    settings: &CommerceSettings,
) -> Result<Order, String> {
    ensure_schema(cx)?;
    let token = paypal_token.trim();
    if token.is_empty() {
        return Err("PayPal order token is required for capture".into());
    }
    let order = get_order(cx, order_id)?.ok_or_else(|| format!("Order #{order_id} not found"))?;
    if !matches!(order.status.as_str(), "pending" | "on-hold") {
        return Err(format!(
            "Order #{order_id} cannot be captured in status '{}'",
            order.status
        ));
    }
    if !order.payment_method.eq_ignore_ascii_case("paypal") {
        return Err("Order is not configured for PayPal payment".into());
    }
    let expected_tx = order.transaction_id.trim();
    if expected_tx.is_empty() || !constant_time_eq(expected_tx.as_bytes(), token.as_bytes()) {
        return Err("PayPal token does not match this order".into());
    }

    let access_token = paypal_get_access_token(cx, settings)?;
    let base = paypal_base_url(settings);
    let headers = paypal_json_headers(&access_token);
    let (status, resp_body) = cx.host_http_post(
        &format!("{base}/v2/checkout/orders/{}/capture", url_encode(token)),
        &headers,
        b"{}",
    )?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&resp_body);
        return Err(format!("PayPal capture failed (HTTP {status}): {snippet}"));
    }
    let parsed: JsonValue = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("Invalid PayPal capture JSON response: {e}"))?;
    let order_status = parsed
        .get("status")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    let capture = parsed
        .pointer("/purchase_units/0/payments/captures/0")
        .ok_or_else(|| "PayPal capture response missing capture details".to_string())?;
    let cap_status = capture
        .get("status")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    if !order_status.eq_ignore_ascii_case("COMPLETED")
        || !cap_status.eq_ignore_ascii_case("COMPLETED")
    {
        return Err(format!(
            "PayPal capture did not complete (order={order_status}, capture={cap_status})"
        ));
    }
    let expected_currency = if order.currency.trim().is_empty() {
        settings.currency.trim()
    } else {
        order.currency.trim()
    };
    let cap_currency = capture
        .pointer("/amount/currency_code")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .unwrap_or("");
    if cap_currency.is_empty() || !cap_currency.eq_ignore_ascii_case(expected_currency) {
        return Err(format!(
            "PayPal captured currency '{cap_currency}' does not match order currency '{expected_currency}'"
        ));
    }
    let cap_value = capture
        .pointer("/amount/value")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .unwrap_or("");
    let cap_cents = crate::money::parse_decimal_to_cents(cap_value, expected_currency)
        .ok_or_else(|| "PayPal capture response missing valid captured amount".to_string())?;
    if cap_cents < order.total_cents {
        return Err(format!(
            "PayPal captured amount ({cap_cents}) is less than order total ({})",
            order.total_cents
        ));
    }
    let capture_id = capture
        .get("id")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(token)
        .to_owned();

    let p = cx.host_table_prefix();
    let tx_sql = sql_str(cx, &capture_id);
    cx.host_db_execute(&format!(
        "UPDATE {p}wc_orders SET transaction_id = {tx_sql} WHERE id = {order_id}"
    ))?;

    update_order_status(
        cx,
        order_id,
        "processing",
        Some(&format!("PayPal payment captured ({capture_id}).")),
        "PayPal",
    )
}

/// Issue a PayPal capture refund for an order paid via PayPal.
///
/// Returns `Ok(None)` when the order was not paid via PayPal, has no transaction ID,
/// or PayPal credentials are not configured.
pub fn refund_paypal_payment<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    amount_cents: i64,
    reason: &str,
    settings: &CommerceSettings,
) -> Result<Option<String>, String> {
    let txid = order.transaction_id.trim();
    if !order.payment_method.eq_ignore_ascii_case("paypal")
        || txid.is_empty()
        || settings.paypal_client_id.trim().is_empty()
        || settings.paypal_client_secret.trim().is_empty()
    {
        return Ok(None);
    }
    if amount_cents <= 0 {
        return Err("Refund amount must be greater than zero".into());
    }

    let access_token = paypal_get_access_token(cx, settings)?;
    let base = paypal_base_url(settings);
    let currency = if order.currency.trim().is_empty() {
        settings.currency.to_ascii_uppercase()
    } else {
        order.currency.trim().to_ascii_uppercase()
    };
    let value = cents_to_decimal_str(amount_cents, &currency);
    let mut payload = json!({
        "amount": {
            "currency_code": currency,
            "value": value,
        },
    });
    if !reason.trim().is_empty()
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("note_to_payer".into(), json!(reason.trim()));
    }
    let body_bytes =
        serde_json::to_vec(&payload).map_err(|e| format!("Failed to encode PayPal refund: {e}"))?;
    let headers = paypal_json_headers(&access_token);
    let (status, resp_body) = cx.host_http_post(
        &format!("{base}/v2/payments/captures/{}/refund", url_encode(txid)),
        &headers,
        &body_bytes,
    )?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&resp_body);
        return Err(format!("PayPal refund failed (HTTP {status}): {snippet}"));
    }
    let parsed: JsonValue = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("Invalid PayPal refund JSON response: {e}"))?;
    let refund_id = parsed
        .get("id")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("pp_ref_{}", random_hex(8)));
    Ok(Some(refund_id))
}

fn paypal_json_headers(access_token: &str) -> Vec<(String, String)> {
    bearer_json_headers(access_token)
}

// ---------------------------------------------------------------------------
// Square Payments API v2
// ---------------------------------------------------------------------------

/// Return the Square API base URL for sandbox or production.
pub fn square_base_url(settings: &CommerceSettings) -> &'static str {
    if settings.square_sandbox {
        "https://connect.squareupsandbox.com"
    } else {
        "https://connect.squareup.com"
    }
}

fn square_json_headers(access_token: &str) -> Vec<(String, String)> {
    let mut headers = bearer_json_headers(access_token);
    headers.push(("Square-Version".into(), "2024-10-17".into()));
    headers
}

/// Charge a payment source token (card nonce, Apple Pay, or Google Pay) via Square Payments API v2
/// (`POST /v2/payments`).
pub fn create_square_payment<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
    source_id: &str,
) -> Result<PaymentOutcome, String> {
    if order.total_cents <= 0 {
        return Err("Square payment amount must be greater than zero".into());
    }
    let access_token = settings.square_access_token.trim();
    let location_id = settings.square_location_id.trim();
    if access_token.is_empty() || location_id.is_empty() {
        return Err(
            "Square access token and location ID must be configured in Commerce Settings".into(),
        );
    }
    let source = source_id.trim();
    if source.is_empty() {
        return Err("Square source_id payment token is required".into());
    }

    let currency = resolve_currency_upper(&order.currency, settings);
    let idempotency_key = format!("wprs_sq_{}_{}", order.id, random_hex(6));
    let mut payload = json!({
        "idempotency_key": idempotency_key,
        "source_id": source,
        "amount_money": {
            "amount": order.total_cents,
            "currency": currency,
        },
        "location_id": location_id,
        "reference_id": order.order_number,
        "autocomplete": true,
    });
    if !order.billing.email.trim().is_empty()
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert(
            "buyer_email_address".into(),
            json!(order.billing.email.trim()),
        );
    }

    let body_bytes = serde_json::to_vec(&payload)
        .map_err(|e| format!("Failed to encode Square payment request: {e}"))?;
    let headers = square_json_headers(access_token);
    let url = format!("{}/v2/payments", square_base_url(settings));
    let (status, resp_body) = cx.host_http_post(&url, &headers, &body_bytes)?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&resp_body);
        return Err(format!("Square payment failed (HTTP {status}): {snippet}"));
    }
    let parsed: JsonValue = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("Invalid Square payment JSON response: {e}"))?;
    if let Some(first_err) = parsed
        .get("errors")
        .and_then(JsonValue::as_array)
        .and_then(|arr| arr.first())
    {
        let detail = first_err
            .get("detail")
            .or_else(|| first_err.get("code"))
            .and_then(JsonValue::as_str)
            .unwrap_or("Square payment returned an error");
        return Err(format!("Square payment error: {detail}"));
    }

    let payment_id = parsed
        .pointer("/payment/id")
        .or_else(|| parsed.get("id"))
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Square payment response missing payment.id".to_string())?
        .to_owned();
    let payment_status = parsed
        .pointer("/payment/status")
        .and_then(JsonValue::as_str)
        .unwrap_or("COMPLETED");
    let paid = matches!(payment_status, "COMPLETED" | "APPROVED");
    let next_status = if paid { "processing" } else { "pending" };

    let site = cx.host_site_url().trim_end_matches('/').to_owned();
    let receipt_url = format!(
        "{site}/checkout/order-received/{}/?key={}",
        order.id, order.order_key
    );

    Ok(PaymentOutcome {
        next_status: next_status.into(),
        transaction_id: payment_id.clone(),
        redirect_url: Some(receipt_url),
        note: format!("Square payment {payment_status} ({payment_id})."),
        paid,
    })
}

fn process_square_payment<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
    receipt_url: &str,
) -> Result<PaymentOutcome, String> {
    if settings.square_access_token.trim().is_empty()
        || settings.square_location_id.trim().is_empty()
    {
        if settings.square_sandbox {
            return Ok(PaymentOutcome {
                next_status: "on-hold".into(),
                transaction_id: String::new(),
                redirect_url: Some(receipt_url.to_owned()),
                note: "Square API credentials are not configured in Commerce Settings. Order placed on hold — configure Square Access Token and Location ID to process card and digital wallet payments.".into(),
                paid: false,
            });
        }
        return Err(
            "Square access token and location ID are not configured in Commerce Settings".into(),
        );
    }

    let existing_source = order.transaction_id.trim();
    let source_id = if !existing_source.is_empty() {
        existing_source
    } else if settings.square_sandbox {
        "cnon:card-nonce-ok"
    } else {
        return Ok(PaymentOutcome {
            next_status: "pending".into(),
            transaction_id: String::new(),
            redirect_url: Some(receipt_url.to_owned()),
            note: "Awaiting Square Web Payments SDK payment token confirmation.".into(),
            paid: false,
        });
    };

    create_square_payment(cx, order, settings, source_id)
}

/// Refund a Square payment via Square Refunds API v2 (`POST /v2/refunds`).
pub fn refund_square_payment<C: PluginHost>(
    cx: &mut C,
    payment_id: &str,
    amount_cents: i64,
    currency: &str,
    reason: &str,
    settings: &CommerceSettings,
) -> Result<String, String> {
    let pid = payment_id.trim();
    if pid.is_empty() {
        return Err("Square payment_id is required for refund".into());
    }
    if amount_cents <= 0 {
        return Err("Refund amount must be greater than zero".into());
    }
    let access_token = settings.square_access_token.trim();
    if access_token.is_empty() {
        return Err("Square access token is not configured in Commerce Settings".into());
    }

    let cur = resolve_currency_upper(currency, settings);
    let mut payload = json!({
        "idempotency_key": format!("wprs_sqref_{}", random_hex(10)),
        "payment_id": pid,
        "amount_money": {
            "amount": amount_cents,
            "currency": cur,
        },
    });
    if !reason.trim().is_empty()
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("reason".into(), json!(reason.trim()));
    }

    let body_bytes = serde_json::to_vec(&payload)
        .map_err(|e| format!("Failed to encode Square refund request: {e}"))?;
    let headers = square_json_headers(access_token);
    let url = format!("{}/v2/refunds", square_base_url(settings));
    let (status, resp_body) = cx.host_http_post(&url, &headers, &body_bytes)?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&resp_body);
        return Err(format!("Square refund failed (HTTP {status}): {snippet}"));
    }
    let parsed: JsonValue = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("Invalid Square refund JSON response: {e}"))?;
    if let Some(first_err) = parsed
        .get("errors")
        .and_then(JsonValue::as_array)
        .and_then(|arr| arr.first())
    {
        let detail = first_err
            .get("detail")
            .or_else(|| first_err.get("code"))
            .and_then(JsonValue::as_str)
            .unwrap_or("Square refund returned an error");
        return Err(format!("Square refund error: {detail}"));
    }

    let refund_id = parsed
        .pointer("/refund/id")
        .or_else(|| parsed.get("id"))
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("sq_ref_{}", random_hex(8)));
    Ok(refund_id)
}

/// Verify a Square webhook `x-square-hmacsha256-signature` header.
///
/// Per Square's webhook verification spec:
/// `base64(HMAC-SHA256(signature_key, notification_url || body))` checked in constant time.
pub fn verify_square_webhook_signature(
    notification_url: &str,
    body: &[u8],
    signature_header: &str,
    signature_key: &str,
) -> bool {
    let provided = signature_header.trim();
    if signature_key.is_empty() || provided.is_empty() {
        return false;
    }
    let mut signed = Vec::with_capacity(notification_url.len() + body.len());
    signed.extend_from_slice(notification_url.as_bytes());
    signed.extend_from_slice(body);
    let expected = sign_webhook_base64(signature_key, &signed);
    constant_time_eq(provided.as_bytes(), expected.as_bytes())
}

// ---------------------------------------------------------------------------
// Afterpay / Clearpay Global API v2
// ---------------------------------------------------------------------------

/// Return the Afterpay / Clearpay Global API v2 base URL for sandbox or live.
pub fn afterpay_base_url(settings: &CommerceSettings) -> &'static str {
    if settings.afterpay_sandbox {
        "https://global-api-sandbox.afterpay.com"
    } else {
        "https://global-api.afterpay.com"
    }
}

/// Checkout token and hosted redirect URL returned by Afterpay / Clearpay v2 (`POST /v2/checkouts`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AfterpayCheckoutResult {
    pub token: String,
    pub redirect_checkout_url: String,
    pub expires: String,
}

/// Create an Afterpay / Clearpay v2 checkout session (`POST /v2/checkouts`).
pub fn create_afterpay_checkout<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
    return_url: &str,
    cancel_url: &str,
) -> Result<AfterpayCheckoutResult, String> {
    if order.total_cents <= 0 {
        return Err("Afterpay checkout amount must be greater than zero".into());
    }
    let merchant_id = settings.afterpay_merchant_id.trim();
    let secret_key = settings.afterpay_secret_key.trim();
    if merchant_id.is_empty() || secret_key.is_empty() {
        return Err(
            "Afterpay merchant ID and secret key must be configured in Commerce Settings".into(),
        );
    }

    let currency = resolve_currency_upper(&order.currency, settings);
    let amount_str = cents_to_decimal_str(order.total_cents, &currency);
    let country_code = if order.billing.country.trim().is_empty() {
        settings.store_country.trim()
    } else {
        order.billing.country.trim()
    };

    let payload = json!({
        "amount": {
            "amount": amount_str,
            "currency": currency,
        },
        "consumer": {
            "givenNames": order.billing.first_name,
            "surname": order.billing.last_name,
            "email": order.billing.email,
            "phoneNumber": order.billing.phone,
        },
        "billing": {
            "name": order.billing.full_name(),
            "line1": order.billing.address_1,
            "line2": order.billing.address_2,
            "area1": order.billing.city,
            "region": order.billing.state,
            "postcode": order.billing.postcode,
            "countryCode": country_code,
        },
        "merchant": {
            "redirectConfirmUrl": return_url,
            "redirectCancelUrl": cancel_url,
        },
        "merchantReference": order.order_number,
    });

    let body_bytes = serde_json::to_vec(&payload)
        .map_err(|e| format!("Failed to encode Afterpay checkout request: {e}"))?;
    let mut headers = basic_json_headers(merchant_id, secret_key);
    headers.push(("User-Agent".into(), "WPRS-Commerce/1.0".into()));
    let url = format!("{}/v2/checkouts", afterpay_base_url(settings));
    let (status, resp_body) = cx.host_http_post(&url, &headers, &body_bytes)?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&resp_body);
        return Err(format!(
            "Afterpay checkout creation failed (HTTP {status}): {snippet}"
        ));
    }
    let parsed: JsonValue = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("Invalid Afterpay checkout JSON response: {e}"))?;
    let token = parsed
        .get("token")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Afterpay checkout response missing token".to_string())?
        .to_owned();
    let redirect_checkout_url = parsed
        .get("redirectCheckoutUrl")
        .or_else(|| parsed.get("redirect_checkout_url"))
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Afterpay checkout response missing redirectCheckoutUrl".to_string())?
        .to_owned();
    let expires = parsed
        .get("expires")
        .and_then(JsonValue::as_str)
        .unwrap_or_default()
        .to_owned();

    Ok(AfterpayCheckoutResult {
        token,
        redirect_checkout_url,
        expires,
    })
}

fn process_afterpay_payment<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
    receipt_url: &str,
) -> Result<PaymentOutcome, String> {
    if settings.afterpay_merchant_id.trim().is_empty()
        || settings.afterpay_secret_key.trim().is_empty()
    {
        if settings.afterpay_sandbox {
            return Ok(PaymentOutcome {
                next_status: "on-hold".into(),
                transaction_id: String::new(),
                redirect_url: Some(receipt_url.to_owned()),
                note: "Afterpay / Clearpay API credentials are not configured in Commerce Settings. Order placed on hold — configure Merchant ID and Secret Key to enable installment checkout.".into(),
                paid: false,
            });
        }
        return Err(
            "Afterpay / Clearpay merchant ID and secret key are not configured in Commerce Settings"
                .into(),
        );
    }

    let site = cx.host_site_url().trim_end_matches('/').to_owned();
    let return_url = format!(
        "{site}/wprs-commerce/afterpay/return?order_id={}&key={}",
        order.id,
        url_encode(&order.order_key)
    );
    let cancel_url = format!("{site}/checkout/?afterpay_cancelled=1");
    let checkout = create_afterpay_checkout(cx, order, settings, &return_url, &cancel_url)?;

    Ok(PaymentOutcome {
        next_status: "pending".into(),
        transaction_id: checkout.token.clone(),
        redirect_url: Some(checkout.redirect_checkout_url),
        note: format!(
            "Afterpay checkout created ({}). Awaiting customer installment approval.",
            checkout.token
        ),
        paid: false,
    })
}

/// Capture an approved Afterpay / Clearpay v2 payment (`POST /v2/payments/capture`).
///
/// Returns the Afterpay payment `id` for future refunds.
pub fn capture_afterpay_payment<C: PluginHost>(
    cx: &mut C,
    token: &str,
    order_number: &str,
    settings: &CommerceSettings,
) -> Result<String, String> {
    let tok = token.trim();
    if tok.is_empty() {
        return Err("Afterpay order token is required for capture".into());
    }
    let merchant_id = settings.afterpay_merchant_id.trim();
    let secret_key = settings.afterpay_secret_key.trim();
    if merchant_id.is_empty() || secret_key.is_empty() {
        return Err(
            "Afterpay merchant ID and secret key must be configured in Commerce Settings".into(),
        );
    }

    let payload = json!({
        "token": tok,
        "merchantReference": order_number.trim(),
    });
    let body_bytes = serde_json::to_vec(&payload)
        .map_err(|e| format!("Failed to encode Afterpay capture request: {e}"))?;
    let mut headers = basic_json_headers(merchant_id, secret_key);
    headers.push(("User-Agent".into(), "WPRS-Commerce/1.0".into()));
    let url = format!("{}/v2/payments/capture", afterpay_base_url(settings));
    let (status, resp_body) = cx.host_http_post(&url, &headers, &body_bytes)?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&resp_body);
        return Err(format!(
            "Afterpay capture failed (HTTP {status}): {snippet}"
        ));
    }
    let parsed: JsonValue = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("Invalid Afterpay capture JSON response: {e}"))?;
    if let Some(ap_status) = parsed.get("status").and_then(JsonValue::as_str)
        && ap_status.eq_ignore_ascii_case("DECLINED")
    {
        return Err("Afterpay payment capture was declined".into());
    }
    let payment_id = parsed
        .get("id")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(tok)
        .to_owned();
    Ok(payment_id)
}

/// Refund a captured Afterpay / Clearpay v2 payment (`POST /v2/payments/{token}/refund`).
pub fn refund_afterpay_payment<C: PluginHost>(
    cx: &mut C,
    order_token: &str,
    amount_cents: i64,
    currency: &str,
    settings: &CommerceSettings,
) -> Result<String, String> {
    let token = order_token.trim();
    if token.is_empty() {
        return Err("Afterpay payment ID/token is required for refund".into());
    }
    if amount_cents <= 0 {
        return Err("Refund amount must be greater than zero".into());
    }
    let merchant_id = settings.afterpay_merchant_id.trim();
    let secret_key = settings.afterpay_secret_key.trim();
    if merchant_id.is_empty() || secret_key.is_empty() {
        return Err(
            "Afterpay merchant ID and secret key must be configured in Commerce Settings".into(),
        );
    }

    let cur = resolve_currency_upper(currency, settings);
    let amount_str = cents_to_decimal_str(amount_cents, &cur);
    let payload = json!({
        "requestId": format!("wprs_apref_{}", random_hex(8)),
        "amount": {
            "amount": amount_str,
            "currency": cur,
        },
    });
    let body_bytes = serde_json::to_vec(&payload)
        .map_err(|e| format!("Failed to encode Afterpay refund request: {e}"))?;
    let mut headers = basic_json_headers(merchant_id, secret_key);
    headers.push(("User-Agent".into(), "WPRS-Commerce/1.0".into()));
    let url = format!(
        "{}/v2/payments/{}/refund",
        afterpay_base_url(settings),
        url_encode(token)
    );
    let (status, resp_body) = cx.host_http_post(&url, &headers, &body_bytes)?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&resp_body);
        return Err(format!("Afterpay refund failed (HTTP {status}): {snippet}"));
    }
    let parsed: JsonValue = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("Invalid Afterpay refund JSON response: {e}"))?;
    let refund_id = parsed
        .get("refundId")
        .or_else(|| parsed.get("id"))
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("ap_ref_{}", random_hex(8)));
    Ok(refund_id)
}

// ---------------------------------------------------------------------------
// Klarna Payments v1 & Order Management v1
// ---------------------------------------------------------------------------

/// Return the Klarna API regional endpoint for `US`, `EU`, or `OC` (sandbox playground vs live).
pub fn klarna_base_url(region: &str, sandbox: bool) -> &'static str {
    match region.trim().to_ascii_uppercase().as_str() {
        "EU" => {
            if sandbox {
                "https://api.eu.playground.klarna.com"
            } else {
                "https://api.eu.klarna.com"
            }
        }
        "OC" => {
            if sandbox {
                "https://api.oc.playground.klarna.com"
            } else {
                "https://api.oc.klarna.com"
            }
        }
        _ => {
            if sandbox {
                "https://api.playground.klarna.com"
            } else {
                "https://api.klarna.com"
            }
        }
    }
}

fn klarna_locale_for_country(country: &str) -> &'static str {
    match country.trim().to_ascii_uppercase().as_str() {
        "GB" => "en-GB",
        "AU" => "en-AU",
        "NZ" => "en-NZ",
        "CA" => "en-CA",
        "DE" => "de-DE",
        "AT" => "de-AT",
        "CH" => "de-CH",
        "FR" => "fr-FR",
        "NL" => "nl-NL",
        "SE" => "sv-SE",
        "NO" => "nb-NO",
        "DK" => "da-DK",
        "FI" => "fi-FI",
        "ES" => "es-ES",
        "IT" => "it-IT",
        _ => "en-US",
    }
}

/// Session credentials returned by Klarna Payments v1 (`POST /payments/v1/sessions`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KlarnaSessionResult {
    pub session_id: String,
    pub client_token: String,
}

/// Create a Klarna Payments v1 session (`POST /payments/v1/sessions`).
pub fn create_klarna_session<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> Result<KlarnaSessionResult, String> {
    if order.total_cents <= 0 {
        return Err("Klarna payment amount must be greater than zero".into());
    }
    let username = settings.klarna_username.trim();
    let password = settings.klarna_password.trim();
    if username.is_empty() || password.is_empty() {
        return Err("Klarna username and password must be configured in Commerce Settings".into());
    }

    let currency = resolve_currency_upper(&order.currency, settings);
    let purchase_country = if !order.billing.country.trim().is_empty() {
        order.billing.country.trim().to_ascii_uppercase()
    } else if !settings.store_country.trim().is_empty() {
        settings.store_country.trim().to_ascii_uppercase()
    } else {
        "US".to_owned()
    };
    let locale = klarna_locale_for_country(&purchase_country);

    let mut order_lines: Vec<JsonValue> = order
        .items
        .iter()
        .map(|item| {
            json!({
                "name": item.name,
                "quantity": item.quantity.max(1),
                "unit_price": item.unit_price_cents,
                "total_amount": item.total_cents,
                "total_tax_amount": item.tax_cents,
            })
        })
        .collect();
    let lines_sum: i64 = order.items.iter().map(|item| item.total_cents).sum();
    if order_lines.is_empty() {
        order_lines.push(json!({
            "name": format!("Order {}", order.order_number),
            "quantity": 1,
            "unit_price": order.total_cents,
            "total_amount": order.total_cents,
            "total_tax_amount": order.tax_total_cents,
        }));
    } else if lines_sum != order.total_cents {
        let diff = order.total_cents - lines_sum;
        order_lines.push(json!({
            "type": if diff >= 0 { "shipping_fee" } else { "discount" },
            "name": if diff >= 0 { "Shipping & Tax" } else { "Discount" },
            "quantity": 1,
            "unit_price": diff,
            "total_amount": diff,
            "total_tax_amount": 0,
        }));
    }

    let payload = json!({
        "intent": "buy",
        "purchase_country": purchase_country,
        "purchase_currency": currency,
        "locale": locale,
        "order_amount": order.total_cents,
        "order_tax_amount": order.tax_total_cents,
        "merchant_reference1": order.order_number,
        "order_lines": order_lines,
    });
    let body_bytes = serde_json::to_vec(&payload)
        .map_err(|e| format!("Failed to encode Klarna session request: {e}"))?;
    let headers = basic_json_headers(username, password);
    let url = format!(
        "{}/payments/v1/sessions",
        klarna_base_url(&settings.klarna_region, settings.klarna_sandbox)
    );
    let (status, resp_body) = cx.host_http_post(&url, &headers, &body_bytes)?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&resp_body);
        return Err(format!(
            "Klarna session creation failed (HTTP {status}): {snippet}"
        ));
    }
    let parsed: JsonValue = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("Invalid Klarna session JSON response: {e}"))?;
    let session_id = parsed
        .get("session_id")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Klarna session response missing session_id".to_string())?
        .to_owned();
    let client_token = parsed
        .get("client_token")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Klarna session response missing client_token".to_string())?
        .to_owned();

    Ok(KlarnaSessionResult {
        session_id,
        client_token,
    })
}

fn process_klarna_payment<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
    receipt_url: &str,
) -> Result<PaymentOutcome, String> {
    if settings.klarna_username.trim().is_empty() || settings.klarna_password.trim().is_empty() {
        if settings.klarna_sandbox {
            return Ok(PaymentOutcome {
                next_status: "on-hold".into(),
                transaction_id: String::new(),
                redirect_url: Some(receipt_url.to_owned()),
                note: "Klarna API credentials are not configured in Commerce Settings. Order placed on hold — configure Klarna Username and Password to create payment sessions.".into(),
                paid: false,
            });
        }
        return Err("Klarna username and password are not configured in Commerce Settings".into());
    }

    let session = create_klarna_session(cx, order, settings)?;
    let redirect = format!(
        "{receipt_url}&klarna_session={}",
        url_encode(&session.session_id)
    );
    Ok(PaymentOutcome {
        next_status: "pending".into(),
        transaction_id: session.session_id.clone(),
        redirect_url: Some(redirect),
        note: format!(
            "Klarna payment session created ({}). Awaiting customer authorization.",
            session.session_id
        ),
        paid: false,
    })
}

/// Issue a refund on a Klarna order via Klarna Order Management API v1
/// (`POST /ordermanagement/v1/orders/{id}/refunds`).
pub fn refund_klarna_order<C: PluginHost>(
    cx: &mut C,
    klarna_order_id: &str,
    amount_cents: i64,
    reason: &str,
    settings: &CommerceSettings,
) -> Result<String, String> {
    let oid = klarna_order_id.trim();
    if oid.is_empty() {
        return Err("Klarna order ID is required for refund".into());
    }
    if amount_cents <= 0 {
        return Err("Refund amount must be greater than zero".into());
    }
    let username = settings.klarna_username.trim();
    let password = settings.klarna_password.trim();
    if username.is_empty() || password.is_empty() {
        return Err("Klarna username and password must be configured in Commerce Settings".into());
    }

    let mut payload = json!({
        "refunded_amount": amount_cents,
    });
    if !reason.trim().is_empty()
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("description".into(), json!(reason.trim()));
    }

    let body_bytes = serde_json::to_vec(&payload)
        .map_err(|e| format!("Failed to encode Klarna refund request: {e}"))?;
    let headers = basic_json_headers(username, password);
    let url = format!(
        "{}/ordermanagement/v1/orders/{}/refunds",
        klarna_base_url(&settings.klarna_region, settings.klarna_sandbox),
        url_encode(oid)
    );
    let (status, resp_body) = cx.host_http_post(&url, &headers, &body_bytes)?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&resp_body);
        return Err(format!("Klarna refund failed (HTTP {status}): {snippet}"));
    }

    let refund_id = if resp_body.is_empty() {
        format!("kl_ref_{}", random_hex(8))
    } else {
        serde_json::from_slice::<JsonValue>(&resp_body)
            .ok()
            .and_then(|v| {
                v.get("refund_id")
                    .or_else(|| v.get("id"))
                    .and_then(JsonValue::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| format!("kl_ref_{}", random_hex(8)))
    };
    Ok(refund_id)
}

// ---------------------------------------------------------------------------
// Mollie Payments API v2
// ---------------------------------------------------------------------------

/// Payment ID and hosted checkout redirect URL returned by Mollie Payments v2.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MolliePaymentResult {
    pub payment_id: String,
    pub checkout_url: String,
    pub status: String,
}

/// Create a Mollie Payments v2 payment (`POST https://api.mollie.com/v2/payments`).
pub fn create_mollie_payment<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
    redirect_url: &str,
    webhook_url: &str,
) -> Result<MolliePaymentResult, String> {
    if order.total_cents <= 0 {
        return Err("Mollie payment amount must be greater than zero".into());
    }
    let api_key = settings.mollie_api_key.trim();
    if api_key.is_empty() {
        return Err("Mollie API key must be configured in Commerce Settings".into());
    }

    let currency = resolve_currency_upper(&order.currency, settings);
    let value = cents_to_decimal_str(order.total_cents, &currency);
    let mut payload = json!({
        "amount": {
            "currency": currency,
            "value": value,
        },
        "description": format!("{} - Order {}", settings.store_name, order.order_number),
        "redirectUrl": redirect_url,
        "metadata": {
            "order_id": order.id,
            "order_number": order.order_number,
        },
    });
    if !webhook_url.trim().is_empty()
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("webhookUrl".into(), json!(webhook_url.trim()));
    }

    let body_bytes = serde_json::to_vec(&payload)
        .map_err(|e| format!("Failed to encode Mollie payment request: {e}"))?;
    let headers = bearer_json_headers(api_key);
    let (status, resp_body) =
        cx.host_http_post("https://api.mollie.com/v2/payments", &headers, &body_bytes)?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&resp_body);
        return Err(format!(
            "Mollie payment creation failed (HTTP {status}): {snippet}"
        ));
    }
    let parsed: JsonValue = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("Invalid Mollie payment JSON response: {e}"))?;
    let payment_id = parsed
        .get("id")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Mollie payment response missing id".to_string())?
        .to_owned();
    let checkout_url = parsed
        .pointer("/_links/checkout/href")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Mollie payment response missing _links.checkout.href".to_string())?
        .to_owned();
    let payment_status = parsed
        .get("status")
        .and_then(JsonValue::as_str)
        .unwrap_or("open")
        .to_owned();

    Ok(MolliePaymentResult {
        payment_id,
        checkout_url,
        status: payment_status,
    })
}

fn process_mollie_payment<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
    receipt_url: &str,
) -> Result<PaymentOutcome, String> {
    if settings.mollie_api_key.trim().is_empty() {
        return Ok(PaymentOutcome {
            next_status: "on-hold".into(),
            transaction_id: String::new(),
            redirect_url: Some(receipt_url.to_owned()),
            note: "Mollie API key is not configured in Commerce Settings. Order placed on hold — configure Mollie API key (test_... or live_...) to enable checkout redirects.".into(),
            paid: false,
        });
    }

    let site = cx.host_site_url().trim_end_matches('/').to_owned();
    let webhook_url = format!("{site}/wprs-commerce/webhook/mollie");
    let payment = create_mollie_payment(cx, order, settings, receipt_url, &webhook_url)?;

    Ok(PaymentOutcome {
        next_status: "pending".into(),
        transaction_id: payment.payment_id.clone(),
        redirect_url: Some(payment.checkout_url),
        note: format!(
            "Mollie payment created ({}). Awaiting customer payment completion.",
            payment.payment_id
        ),
        paid: false,
    })
}

/// Issue a Mollie Payments v2 refund (`POST https://api.mollie.com/v2/payments/{id}/refunds`).
pub fn refund_mollie_payment<C: PluginHost>(
    cx: &mut C,
    payment_id: &str,
    amount_cents: i64,
    currency: &str,
    reason: &str,
    settings: &CommerceSettings,
) -> Result<String, String> {
    let pid = payment_id.trim();
    if pid.is_empty() {
        return Err("Mollie payment ID is required for refund".into());
    }
    if amount_cents <= 0 {
        return Err("Refund amount must be greater than zero".into());
    }
    let api_key = settings.mollie_api_key.trim();
    if api_key.is_empty() {
        return Err("Mollie API key must be configured in Commerce Settings".into());
    }

    let cur = resolve_currency_upper(currency, settings);
    let value = cents_to_decimal_str(amount_cents, &cur);
    let mut payload = json!({
        "amount": {
            "currency": cur,
            "value": value,
        },
    });
    if !reason.trim().is_empty()
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("description".into(), json!(reason.trim()));
    }

    let body_bytes = serde_json::to_vec(&payload)
        .map_err(|e| format!("Failed to encode Mollie refund request: {e}"))?;
    let headers = bearer_json_headers(api_key);
    let url = format!(
        "https://api.mollie.com/v2/payments/{}/refunds",
        url_encode(pid)
    );
    let (status, resp_body) = cx.host_http_post(&url, &headers, &body_bytes)?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&resp_body);
        return Err(format!("Mollie refund failed (HTTP {status}): {snippet}"));
    }
    let parsed: JsonValue = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("Invalid Mollie refund JSON response: {e}"))?;
    let refund_id = parsed
        .get("id")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("re_mollie_{}", random_hex(8)));
    Ok(refund_id)
}

// ---------------------------------------------------------------------------
// BTCPay Server Greenfield API v1
// ---------------------------------------------------------------------------

/// Invoice ID and hosted checkout link returned by BTCPay Server Greenfield API v1.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BtcPayInvoiceResult {
    pub invoice_id: String,
    pub checkout_link: String,
    pub status: String,
}

/// Create a BTCPay Server Greenfield v1 invoice
/// (`POST {server_url}/api/v1/stores/{store_id}/invoices`).
pub fn create_btcpay_invoice<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
    redirect_url: &str,
) -> Result<BtcPayInvoiceResult, String> {
    if order.total_cents <= 0 {
        return Err("BTCPay invoice amount must be greater than zero".into());
    }
    let server_url = settings.btcpay_server_url.trim().trim_end_matches('/');
    let store_id = settings.btcpay_store_id.trim();
    let api_key = settings.btcpay_api_key.trim();
    if server_url.is_empty() || store_id.is_empty() || api_key.is_empty() {
        return Err(
            "BTCPay Server URL, Store ID, and API key must be configured in Commerce Settings"
                .into(),
        );
    }

    let currency = resolve_currency_upper(&order.currency, settings);
    let amount_str = cents_to_decimal_str(order.total_cents, &currency);
    let payload = json!({
        "amount": amount_str,
        "currency": currency,
        "metadata": {
            "orderId": order.order_number,
            "wprsOrderId": order.id,
            "buyerEmail": order.billing.email,
        },
        "checkout": {
            "redirectURL": redirect_url,
            "redirectAutomatically": true,
        },
    });
    let body_bytes = serde_json::to_vec(&payload)
        .map_err(|e| format!("Failed to encode BTCPay invoice request: {e}"))?;
    let headers = vec![
        ("Authorization".into(), format!("token {api_key}")),
        ("Content-Type".into(), "application/json".into()),
        ("Accept".into(), "application/json".into()),
    ];
    let url = format!(
        "{server_url}/api/v1/stores/{}/invoices",
        url_encode(store_id)
    );
    let (status, resp_body) = cx.host_http_post(&url, &headers, &body_bytes)?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&resp_body);
        return Err(format!(
            "BTCPay invoice creation failed (HTTP {status}): {snippet}"
        ));
    }
    let parsed: JsonValue = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("Invalid BTCPay invoice JSON response: {e}"))?;
    let invoice_id = parsed
        .get("id")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "BTCPay invoice response missing id".to_string())?
        .to_owned();
    let checkout_link = parsed
        .get("checkoutLink")
        .or_else(|| parsed.get("checkout_link"))
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "BTCPay invoice response missing checkoutLink".to_string())?
        .to_owned();
    let inv_status = parsed
        .get("status")
        .and_then(JsonValue::as_str)
        .unwrap_or("New")
        .to_owned();

    Ok(BtcPayInvoiceResult {
        invoice_id,
        checkout_link,
        status: inv_status,
    })
}

fn process_btcpay_payment<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
    receipt_url: &str,
) -> Result<PaymentOutcome, String> {
    if settings.btcpay_server_url.trim().is_empty()
        || settings.btcpay_store_id.trim().is_empty()
        || settings.btcpay_api_key.trim().is_empty()
    {
        return Ok(PaymentOutcome {
            next_status: "on-hold".into(),
            transaction_id: String::new(),
            redirect_url: Some(receipt_url.to_owned()),
            note: "BTCPay Server credentials are not configured in Commerce Settings. Order placed on hold — configure Server URL, Store ID, and API Key to generate Bitcoin/Lightning invoices.".into(),
            paid: false,
        });
    }

    let invoice = create_btcpay_invoice(cx, order, settings, receipt_url)?;
    Ok(PaymentOutcome {
        next_status: "pending".into(),
        transaction_id: invoice.invoice_id.clone(),
        redirect_url: Some(invoice.checkout_link),
        note: format!(
            "BTCPay Server invoice created ({}). Awaiting Bitcoin / Lightning settlement.",
            invoice.invoice_id
        ),
        paid: false,
    })
}

/// Verify a BTCPay Server Greenfield `BTCPay-Sig` webhook header (`sha256=<hex>`).
///
/// Computes lowercase hex `HMAC-SHA256(webhook_secret, body)` and compares in constant time.
pub fn verify_btcpay_webhook_signature(
    body: &[u8],
    sig_header: &str,
    webhook_secret: &str,
) -> bool {
    if webhook_secret.is_empty() {
        return false;
    }
    let trimmed = sig_header.trim();
    let Some(hex_part) = trimmed
        .strip_prefix("sha256=")
        .or_else(|| trimmed.strip_prefix("SHA256="))
    else {
        return false;
    };
    let provided = hex_part.trim().to_ascii_lowercase();
    if provided.is_empty() {
        return false;
    }
    let expected = hmac_sha256_hex(webhook_secret, body);
    constant_time_eq(provided.as_bytes(), expected.as_bytes())
}

// ---------------------------------------------------------------------------
// Unified Gateway Refund Dispatcher
// ---------------------------------------------------------------------------

/// Dispatch an automatic gateway refund to the order's payment provider
/// (Stripe, PayPal, Square, Afterpay, Klarna, Mollie, or a registered custom
/// [`crate::hooks::PaymentGatewayProvider`]).
///
/// Returns `Ok(Some(refund_id))` when a remote refund succeeded, or `Ok(None)` when the
/// order uses an offline/manual gateway (`bacs`, `cheque`, `cod`, `btcpay`), lacks a
/// transaction ID, or has unconfigured gateway credentials.
pub fn refund_gateway_payment<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    amount_cents: i64,
    reason: &str,
    settings: &CommerceSettings,
) -> Result<Option<String>, String> {
    if amount_cents <= 0 {
        return Err("Refund amount must be greater than zero".into());
    }
    let txid = order.transaction_id.trim();
    match order.payment_method.trim().to_ascii_lowercase().as_str() {
        "stripe" => refund_stripe_payment(cx, order, amount_cents, reason, settings),
        "paypal" => refund_paypal_payment(cx, order, amount_cents, reason, settings),
        "square" => {
            if txid.is_empty() || settings.square_access_token.trim().is_empty() {
                return Ok(None);
            }
            let cur = resolve_currency_upper(&order.currency, settings);
            refund_square_payment(cx, txid, amount_cents, &cur, reason, settings).map(Some)
        }
        "afterpay" => {
            if txid.is_empty()
                || settings.afterpay_merchant_id.trim().is_empty()
                || settings.afterpay_secret_key.trim().is_empty()
            {
                return Ok(None);
            }
            let cur = resolve_currency_upper(&order.currency, settings);
            refund_afterpay_payment(cx, txid, amount_cents, &cur, settings).map(Some)
        }
        "klarna" => {
            if txid.is_empty()
                || settings.klarna_username.trim().is_empty()
                || settings.klarna_password.trim().is_empty()
            {
                return Ok(None);
            }
            refund_klarna_order(cx, txid, amount_cents, reason, settings).map(Some)
        }
        "mollie" => {
            if txid.is_empty() || settings.mollie_api_key.trim().is_empty() {
                return Ok(None);
            }
            let cur = resolve_currency_upper(&order.currency, settings);
            refund_mollie_payment(cx, txid, amount_cents, &cur, reason, settings).map(Some)
        }
        "bacs" | "cheque" | "cod" | "btcpay" | "" => Ok(None),
        other => {
            if let Some(custom) = find_custom_payment_gateway(cx, other) {
                custom
                    .process_refund(order, amount_cents, reason, settings)
                    .map(Some)
            } else {
                // Check drop-in WASM payment gateway refund hook (`wprs_commerce_refund_gateway_<id>`).
                let hook_name = format!("wprs_commerce_refund_gateway_{other}");
                let payload = json!({
                    "order": order,
                    "amount_cents": amount_cents,
                    "reason": reason,
                })
                .to_string();
                let raw = wprs_sdk::hooks::apply_filters_dynamic(
                    cx,
                    &hook_name,
                    wprs_php::Value::Null,
                    &[wprs_php::Value::String(payload.into_bytes())],
                );
                if let wprs_php::Value::String(bytes) = raw
                    && let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(&bytes)
                {
                    if parsed.get("ok").and_then(serde_json::Value::as_bool) == Some(true) {
                        let res = parsed.get("result").cloned().unwrap_or_default();
                        let refund_id = res
                            .get("refund_id")
                            .and_then(serde_json::Value::as_str)
                            .or_else(|| res.as_str())
                            .unwrap_or("wasm_refund")
                            .to_owned();
                        return Ok(Some(refund_id));
                    }
                    let err = parsed
                        .get("error")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("External gateway refund failed");
                    return Err(err.to_owned());
                }
                Ok(None)
            }
        }
    }
}

fn resolve_currency_upper(currency: &str, settings: &CommerceSettings) -> String {
    let trimmed = currency.trim();
    if trimmed.is_empty() {
        settings.currency.trim().to_ascii_uppercase()
    } else {
        trimmed.to_ascii_uppercase()
    }
}

fn bearer_json_headers(token: &str) -> Vec<(String, String)> {
    vec![
        ("Authorization".into(), format!("Bearer {token}")),
        ("Content-Type".into(), "application/json".into()),
        ("Accept".into(), "application/json".into()),
    ]
}

fn basic_json_headers(username: &str, password: &str) -> Vec<(String, String)> {
    let auth = base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"));
    vec![
        ("Authorization".into(), format!("Basic {auth}")),
        ("Content-Type".into(), "application/json".into()),
        ("Accept".into(), "application/json".into()),
    ]
}

/// Atomically record an inbound webhook event ID so duplicate/replayed deliveries
/// are ignored across SQLite, PostgreSQL, and MySQL.
/// Returns `Ok(true)` if freshly claimed, `Ok(false)` if already processed.
pub fn claim_webhook_event<C: PluginHost>(
    cx: &mut C,
    provider: &str,
    event_id: &str,
    order_id: i64,
) -> Result<bool, String> {
    crate::schema::ensure_schema(cx)?;
    let eid = event_id.trim();
    if eid.is_empty() {
        return Err("Missing webhook event ID".into());
    }
    let truncated = if eid.len() > 191 { &eid[..191] } else { eid };
    let p = cx.host_table_prefix();
    let prov_sql = sql_str(cx, provider);
    let eid_sql = sql_str(cx, truncated);
    let now = cx.host_unix_time();
    let sql = match cx.host_db_driver() {
        "mysql" => format!(
            "INSERT IGNORE INTO {p}wc_processed_webhook_events (provider, event_id, order_id, processed_at) \
             VALUES ({prov_sql}, {eid_sql}, {order_id}, {now})"
        ),
        "postgres" => format!(
            "INSERT INTO {p}wc_processed_webhook_events (provider, event_id, order_id, processed_at) \
             VALUES ({prov_sql}, {eid_sql}, {order_id}, {now}) \
             ON CONFLICT (provider, event_id) DO NOTHING"
        ),
        _ => format!(
            "INSERT OR IGNORE INTO {p}wc_processed_webhook_events (provider, event_id, order_id, processed_at) \
             VALUES ({prov_sql}, {eid_sql}, {order_id}, {now})"
        ),
    };
    let affected = cx.host_db_execute(&sql)?;
    Ok(affected > 0)
}

/// Verify and process an inbound Stripe webhook payload (`POST /wprs-commerce/webhook/stripe`).
pub fn handle_stripe_webhook<C: PluginHost>(
    cx: &mut C,
    payload: &[u8],
    sig_header: &str,
) -> Result<JsonValue, String> {
    let settings = load_settings_arc(cx);
    verify_stripe_signature(
        sig_header,
        payload,
        &settings.stripe_webhook_secret,
        cx.host_unix_time(),
    )?;
    let event: JsonValue =
        serde_json::from_slice(payload).map_err(|e| format!("Invalid webhook JSON: {e}"))?;
    let event_type = event
        .get("type")
        .and_then(JsonValue::as_str)
        .unwrap_or_default();
    let event_id = event
        .get("id")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| crate::crypto::sha256_hex(payload));
    let obj = event
        .pointer("/data/object")
        .ok_or_else(|| "Missing data.object in Stripe event".to_string())?;

    let order_id = obj
        .pointer("/metadata/order_id")
        .and_then(|v| {
            v.as_str()
                .and_then(|s| s.parse::<i64>().ok())
                .or_else(|| v.as_i64())
        })
        .or_else(|| {
            obj.get("client_reference_id")
                .and_then(JsonValue::as_str)
                .and_then(|s| s.parse::<i64>().ok())
        })
        .unwrap_or(0);

    if order_id <= 0 {
        return Ok(json!({"received": true, "ignored": true, "event": event_type}));
    }

    let Some(order) = get_order(cx, order_id)? else {
        return Err(format!(
            "Order #{order_id} referenced in Stripe webhook not found"
        ));
    };

    match event_type {
        "checkout.session.completed"
        | "checkout.session.async_payment_succeeded"
        | "payment_intent.succeeded" => {
            if matches!(
                event_type,
                "checkout.session.completed" | "checkout.session.async_payment_succeeded"
            ) {
                let payment_status = obj
                    .get("payment_status")
                    .and_then(JsonValue::as_str)
                    .unwrap_or_default();
                if !payment_status.eq_ignore_ascii_case("paid") {
                    return Ok(json!({
                        "received": true,
                        "ignored": true,
                        "reason": "payment_not_paid",
                        "event": event_type,
                        "order_id": order_id
                    }));
                }
            }

            let paid_amount = if event_type == "payment_intent.succeeded" {
                obj.get("amount_received")
                    .and_then(JsonValue::as_i64)
                    .or_else(|| obj.get("amount").and_then(JsonValue::as_i64))
            } else {
                obj.get("amount_total").and_then(JsonValue::as_i64)
            };
            let paid_currency = obj
                .get("currency")
                .and_then(JsonValue::as_str)
                .unwrap_or("");
            if paid_amount != Some(order.total_cents) {
                return Err(format!(
                    "Stripe webhook amount {:?} does not match order #{} total {}",
                    paid_amount, order_id, order.total_cents
                ));
            }
            if !paid_currency.eq_ignore_ascii_case(&order.currency) {
                return Err(format!(
                    "Stripe webhook currency '{}' does not match order #{} currency '{}'",
                    paid_currency, order_id, order.currency
                ));
            }

            if !matches!(order.status.as_str(), "pending" | "on-hold" | "failed") {
                return Ok(json!({
                    "received": true,
                    "ignored": true,
                    "reason": "order_already_finalized",
                    "event": event_type,
                    "order_id": order_id,
                    "status": order.status
                }));
            }

            if !claim_webhook_event(cx, "stripe", &event_id, order_id)? {
                return Ok(json!({
                    "received": true,
                    "duplicate": true,
                    "event": event_type,
                    "order_id": order_id
                }));
            }

            let payment_intent = obj
                .get("payment_intent")
                .and_then(JsonValue::as_str)
                .or_else(|| obj.get("id").and_then(JsonValue::as_str))
                .unwrap_or_default();
            if !payment_intent.is_empty() {
                let p = cx.host_table_prefix();
                let tx_sql = sql_str(cx, payment_intent);
                cx.host_db_execute(&format!(
                    "UPDATE {p}wc_orders SET transaction_id = {tx_sql} WHERE id = {order_id}"
                ))?;
            }
            let stripe_customer = extract_stripe_id(obj.get("customer"));
            let stripe_pm = extract_stripe_id(obj.get("payment_method"))
                .or_else(|| extract_stripe_id(obj.pointer("/charges/data/0/payment_method")));
            if stripe_customer.is_some() || stripe_pm.is_some() {
                upsert_customer_stripe_ids(cx, &order, stripe_customer, stripe_pm)?;
            }
            update_order_status(
                cx,
                order_id,
                "processing",
                Some(&format!(
                    "Stripe webhook '{event_type}' confirmed payment ({payment_intent})."
                )),
                "Stripe",
            )?;
        }
        "payment_intent.payment_failed" => {
            if !matches!(order.status.as_str(), "pending" | "on-hold") {
                return Ok(json!({
                    "received": true,
                    "ignored": true,
                    "reason": "order_already_finalized",
                    "event": event_type,
                    "order_id": order_id
                }));
            }
            if !claim_webhook_event(cx, "stripe", &event_id, order_id)? {
                return Ok(json!({
                    "received": true,
                    "duplicate": true,
                    "event": event_type,
                    "order_id": order_id
                }));
            }
            update_order_status(
                cx,
                order_id,
                "failed",
                Some("Stripe webhook reported payment failure."),
                "Stripe",
            )?;
        }
        "charge.refunded" => {
            if !claim_webhook_event(cx, "stripe", &event_id, order_id)? {
                return Ok(json!({
                    "received": true,
                    "duplicate": true,
                    "event": event_type,
                    "order_id": order_id
                }));
            }
            add_order_note(
                cx,
                order_id,
                "Stripe",
                "Stripe webhook confirmed charge refund.",
                false,
            )?;
        }
        _ => {}
    }

    Ok(json!({"received": true, "event": event_type, "order_id": order_id}))
}

/// Issue a real (or test-mode) Stripe refund for an order paid via Stripe.
///
/// Returns `Ok(None)` when the order was not paid via Stripe or has no transaction ID.
/// Returns `Ok(Some(refund_id))` (`re_...`) on success.
pub fn refund_stripe_payment<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    amount_cents: i64,
    reason: &str,
    settings: &CommerceSettings,
) -> Result<Option<String>, String> {
    if !order.payment_method.eq_ignore_ascii_case("stripe")
        || order.transaction_id.trim().is_empty()
    {
        return Ok(None);
    }
    if amount_cents <= 0 {
        return Err("Refund amount must be greater than zero".into());
    }
    let secret = settings.stripe_secret_key.trim();
    if secret.is_empty() {
        if settings.stripe_test_mode {
            return Ok(Some(format!("re_test_{}", random_hex(8))));
        }
        return Err("Stripe secret key is not configured in Commerce Settings".into());
    }

    let mut form_pairs: Vec<(String, String)> = vec![
        (
            "payment_intent".into(),
            order.transaction_id.trim().to_owned(),
        ),
        ("amount".into(), amount_cents.to_string()),
        ("reason".into(), "requested_by_customer".into()),
    ];
    if !reason.trim().is_empty() {
        form_pairs.push(("metadata[reason]".into(), reason.trim().to_owned()));
    }

    let encoded_body = encode_form_pairs(&form_pairs);
    let headers = stripe_form_headers(secret);
    let (status, resp_body) = cx.host_http_post(
        "https://api.stripe.com/v1/refunds",
        &headers,
        encoded_body.as_bytes(),
    )?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&resp_body);
        return Err(format!("Stripe refund failed (HTTP {status}): {snippet}"));
    }
    let parsed: JsonValue = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("Invalid Stripe refund JSON response: {e}"))?;
    if let Some(err_obj) = parsed.get("error").filter(|v| !v.is_null()) {
        let msg = err_obj
            .get("message")
            .and_then(JsonValue::as_str)
            .unwrap_or("Stripe refund returned an error");
        return Err(format!("Stripe refund error: {msg}"));
    }
    let refund_id = parsed
        .get("id")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("re_{}", random_hex(8)));
    Ok(Some(refund_id))
}

/// Upsert a customer's saved Stripe `customer` (`cus_...`) and/or `payment_method` (`pm_...`)
/// into `{p}wc_customer_profiles` keyed by `order.customer_email`.
pub fn upsert_customer_stripe_ids<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    stripe_customer_id: Option<&str>,
    stripe_payment_method_id: Option<&str>,
) -> Result<(), String> {
    let scid = stripe_customer_id.map(str::trim).filter(|s| !s.is_empty());
    let spmid = stripe_payment_method_id
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if scid.is_none() && spmid.is_none() {
        return Ok(());
    }
    let raw_email = if !order.customer_email.trim().is_empty() {
        order.customer_email.trim()
    } else {
        order.billing.email.trim()
    };
    let email = raw_email.to_ascii_lowercase();
    if email.is_empty() {
        return Ok(());
    }

    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let now = now_utc_str(cx);
    let email_sql = sql_str(cx, &email);

    let existing = cx.host_db_query(&format!(
        "SELECT id, stripe_customer_id, stripe_payment_method_id \
         FROM {p}wc_customer_profiles \
         WHERE LOWER(email) = {email_sql} LIMIT 1"
    ))?;

    if let Some(row) = existing.first() {
        let profile_id = row_i64(row, "id").unwrap_or(0);
        let merged_cid = scid
            .map(str::to_owned)
            .unwrap_or_else(|| row_str(row, "stripe_customer_id"));
        let merged_pmid = spmid
            .map(str::to_owned)
            .unwrap_or_else(|| row_str(row, "stripe_payment_method_id"));
        cx.host_db_execute(&format!(
            "UPDATE {p}wc_customer_profiles \
             SET stripe_customer_id = {cid}, stripe_payment_method_id = {pmid}, updated_at = {upd} \
             WHERE id = {profile_id}",
            cid = sql_str(cx, &merged_cid),
            pmid = sql_str(cx, &merged_pmid),
            upd = sql_str(cx, &now),
        ))?;
    } else {
        let billing_json = serde_json::to_string(&order.billing).unwrap_or_else(|_| "{}".into());
        let shipping_json = serde_json::to_string(&order.shipping).unwrap_or_else(|_| "{}".into());
        cx.host_db_execute(&format!(
            "INSERT INTO {p}wc_customer_profiles (
                user_id, email, first_name, last_name, username,
                stripe_customer_id, stripe_payment_method_id,
                billing_json, shipping_json, created_at, updated_at
            ) VALUES (
                {uid}, {email_sql}, {fnm}, {lnm}, '',
                {cid}, {pmid},
                {bj}, {sj}, {now_sql}, {now_sql}
            )",
            uid = order.customer_id,
            fnm = sql_str(cx, &order.billing.first_name),
            lnm = sql_str(cx, &order.billing.last_name),
            cid = sql_str(cx, scid.unwrap_or_default()),
            pmid = sql_str(cx, spmid.unwrap_or_default()),
            bj = sql_str(cx, &billing_json),
            sj = sql_str(cx, &shipping_json),
            now_sql = sql_str(cx, &now),
        ))?;
    }
    Ok(())
}

fn extract_stripe_id(val: Option<&JsonValue>) -> Option<&str> {
    let v = val?;
    v.as_str()
        .or_else(|| v.get("id").and_then(JsonValue::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn stripe_form_headers(secret: &str) -> Vec<(String, String)> {
    let auth = base64::engine::general_purpose::STANDARD.encode(format!("{secret}:"));
    vec![
        ("Authorization".into(), format!("Basic {auth}")),
        (
            "Content-Type".into(),
            "application/x-www-form-urlencoded".into(),
        ),
    ]
}

fn encode_form_pairs(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

pub fn gateway_to_wc_json(g: &PaymentGatewayInfo) -> JsonValue {
    json!({
        "id": g.id,
        "title": g.title,
        "description": g.description,
        "order": 0,
        "enabled": g.enabled,
        "method_title": g.title,
        "method_description": g.description,
        "method_supports": g.supports,
        "needs_setup": false,
        "post_install_scripts": [],
        "settings_url": format!("/wp-admin/admin.php?page=wc-settings&tab=checkout&section={}", g.id),
        "connection_url": JsonValue::Null,
        "setup_help_text": JsonValue::Null,
        "required_settings_keys": [],
    })
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_gateways_returns_all_ten_built_in_gateways_in_order() {
        let mut settings = CommerceSettings::default();
        let all = list_gateways(&settings);
        let ids: Vec<&str> = all.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "bacs", "cheque", "cod", "stripe", "paypal", "square", "afterpay", "klarna",
                "mollie", "btcpay",
            ]
        );

        let default_enabled: Vec<String> = enabled_gateways(&settings)
            .into_iter()
            .map(|g| g.id)
            .collect();
        assert_eq!(default_enabled, vec!["bacs"]);

        settings.cod_enabled = true;
        settings.square_enabled = true;
        settings.afterpay_enabled = true;
        settings.klarna_enabled = true;
        settings.mollie_enabled = true;
        settings.btcpay_enabled = true;

        let enabled_ids: Vec<String> = enabled_gateways(&settings)
            .into_iter()
            .map(|g| g.id)
            .collect();
        assert_eq!(
            enabled_ids,
            vec![
                "bacs", "cod", "square", "afterpay", "klarna", "mollie", "btcpay",
            ]
        );
        assert!(find_gateway(&settings, "BTCPAY").is_some_and(|g| g.enabled));
        assert!(
            find_gateway(&settings, "SQUARE")
                .is_some_and(|g| g.supports.iter().any(|s| s == "apple_pay"))
        );
    }

    #[test]
    fn square_hmac_sha256_webhook_signature_verification() {
        let url = "https://shop.wprs.dev/wprs-commerce/webhook/square";
        let body = br#"{"merchant_id":"ML123","type":"payment.updated","event_id":"evt_1"}"#;
        let key = "sq_sig_key_super_secret";

        let mut msg = Vec::with_capacity(url.len() + body.len());
        msg.extend_from_slice(url.as_bytes());
        msg.extend_from_slice(body);
        let valid_sig = sign_webhook_base64(key, &msg);

        assert!(verify_square_webhook_signature(url, body, &valid_sig, key));
        assert!(!verify_square_webhook_signature(
            "https://evil.example/webhook/square",
            body,
            &valid_sig,
            key
        ));
        assert!(!verify_square_webhook_signature(
            url,
            br#"{"tampered":true}"#,
            &valid_sig,
            key
        ));
        assert!(!verify_square_webhook_signature(
            url,
            body,
            &valid_sig,
            "wrong_key"
        ));
        assert!(!verify_square_webhook_signature(url, body, "", key));
        assert!(!verify_square_webhook_signature(url, body, &valid_sig, ""));
    }

    #[test]
    fn btcpay_greenfield_webhook_signature_verification() {
        let body = br#"{"type":"InvoiceSettled","invoiceId":"inv_btc_42"}"#;
        let secret = "btcpay_whsec_789";
        let digest_hex = hmac_sha256_hex(secret, body);
        let valid_hdr = format!("sha256={digest_hex}");
        let upper_hdr = format!("sha256={}", digest_hex.to_ascii_uppercase());

        assert!(verify_btcpay_webhook_signature(body, &valid_hdr, secret));
        assert!(verify_btcpay_webhook_signature(body, &upper_hdr, secret));
        assert!(!verify_btcpay_webhook_signature(body, &digest_hex, secret));
        assert!(!verify_btcpay_webhook_signature(
            body,
            "sha256=deadbeef",
            secret
        ));
        assert!(!verify_btcpay_webhook_signature(
            br#"{"type":"InvoiceSettled","invoiceId":"inv_other"}"#,
            &valid_hdr,
            secret
        ));
        assert!(!verify_btcpay_webhook_signature(body, &valid_hdr, "wrong"));
        assert!(!verify_btcpay_webhook_signature(body, &valid_hdr, ""));
    }

    #[test]
    fn klarna_regional_endpoints_and_sandbox_urls() {
        assert_eq!(
            klarna_base_url("US", true),
            "https://api.playground.klarna.com"
        );
        assert_eq!(klarna_base_url("US", false), "https://api.klarna.com");
        assert_eq!(
            klarna_base_url("EU", true),
            "https://api.eu.playground.klarna.com"
        );
        assert_eq!(klarna_base_url("eu", false), "https://api.eu.klarna.com");
        assert_eq!(
            klarna_base_url("OC", true),
            "https://api.oc.playground.klarna.com"
        );
        assert_eq!(klarna_base_url("oc", false), "https://api.oc.klarna.com");
        assert_eq!(
            klarna_base_url("unknown", true),
            "https://api.playground.klarna.com"
        );

        let mut settings = CommerceSettings {
            square_sandbox: true,
            afterpay_sandbox: true,
            ..CommerceSettings::default()
        };
        assert_eq!(
            square_base_url(&settings),
            "https://connect.squareupsandbox.com"
        );
        assert_eq!(
            afterpay_base_url(&settings),
            "https://global-api-sandbox.afterpay.com"
        );

        settings.square_sandbox = false;
        settings.afterpay_sandbox = false;
        assert_eq!(square_base_url(&settings), "https://connect.squareup.com");
        assert_eq!(
            afterpay_base_url(&settings),
            "https://global-api.afterpay.com"
        );
    }

    #[test]
    fn gateway_to_wc_json_maps_fields_correctly() {
        let settings = CommerceSettings {
            mollie_enabled: true,
            ..CommerceSettings::default()
        };
        let mollie = find_gateway(&settings, "mollie").expect("mollie gateway");
        let val = gateway_to_wc_json(&mollie);

        assert_eq!(val["id"], "mollie");
        assert_eq!(val["title"], settings.mollie_title);
        assert_eq!(val["description"], settings.mollie_description);
        assert_eq!(val["enabled"], true);
        assert_eq!(val["method_title"], settings.mollie_title);
        assert_eq!(val["method_description"], settings.mollie_description);
        let supports = val["method_supports"].as_array().expect("supports array");
        assert!(supports.iter().any(|v| v == "ideal"));
        assert!(supports.iter().any(|v| v == "refunds"));
    }
}
