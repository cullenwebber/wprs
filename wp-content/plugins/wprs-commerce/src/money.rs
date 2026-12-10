//! Exact integer-minor-unit currency arithmetic, formatting, and parsing.
//!
//! All monetary amounts in WPRS Commerce are stored as signed `i64` minor units
//! (e.g., cents for USD/EUR/GBP/AUD/CAD, yen for JPY) to prevent floating-point
//! rounding discrepancies across cart totals, tax calculations, discounts, and refunds.

use serde::{Deserialize, Serialize};

/// Currency display position relative to the formatted amount.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CurrencyPosition {
    #[default]
    Left,
    Right,
    LeftSpace,
    RightSpace,
}

impl CurrencyPosition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::LeftSpace => "left_space",
            Self::RightSpace => "right_space",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "right" => Self::Right,
            "left_space" => Self::LeftSpace,
            "right_space" => Self::RightSpace,
            _ => Self::Left,
        }
    }
}

/// Currency descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurrencyInfo {
    pub code: &'static str,
    pub name: &'static str,
    pub symbol: &'static str,
    pub minor_units: u8,
}

pub const SUPPORTED_CURRENCIES: &[CurrencyInfo] = &[
    CurrencyInfo {
        code: "USD",
        name: "United States (US) dollar",
        symbol: "$",
        minor_units: 2,
    },
    CurrencyInfo {
        code: "EUR",
        name: "Euro",
        symbol: "€",
        minor_units: 2,
    },
    CurrencyInfo {
        code: "GBP",
        name: "Pound sterling",
        symbol: "£",
        minor_units: 2,
    },
    CurrencyInfo {
        code: "AUD",
        name: "Australian dollar",
        symbol: "A$",
        minor_units: 2,
    },
    CurrencyInfo {
        code: "CAD",
        name: "Canadian dollar",
        symbol: "C$",
        minor_units: 2,
    },
    CurrencyInfo {
        code: "NZD",
        name: "New Zealand dollar",
        symbol: "NZ$",
        minor_units: 2,
    },
    CurrencyInfo {
        code: "SGD",
        name: "Singapore dollar",
        symbol: "S$",
        minor_units: 2,
    },
    CurrencyInfo {
        code: "CHF",
        name: "Swiss franc",
        symbol: "CHF",
        minor_units: 2,
    },
    CurrencyInfo {
        code: "JPY",
        name: "Japanese yen",
        symbol: "¥",
        minor_units: 0,
    },
    CurrencyInfo {
        code: "KRW",
        name: "South Korean won",
        symbol: "₩",
        minor_units: 0,
    },
    CurrencyInfo {
        code: "INR",
        name: "Indian rupee",
        symbol: "₹",
        minor_units: 2,
    },
    CurrencyInfo {
        code: "BRL",
        name: "Brazilian real",
        symbol: "R$",
        minor_units: 2,
    },
    CurrencyInfo {
        code: "MXN",
        name: "Mexican peso",
        symbol: "MX$",
        minor_units: 2,
    },
    CurrencyInfo {
        code: "SEK",
        name: "Swedish krona",
        symbol: "kr",
        minor_units: 2,
    },
];

pub fn currency_info(code: &str) -> CurrencyInfo {
    let upper = code.trim().to_ascii_uppercase();
    SUPPORTED_CURRENCIES
        .iter()
        .copied()
        .find(|c| c.code == upper)
        .unwrap_or(SUPPORTED_CURRENCIES[0])
}

/// Format an integer minor-unit amount as a plain decimal string suitable for
/// WooCommerce REST API responses (e.g. `1999` -> `"19.99"`, `1200` JPY -> `"1200"`).
pub fn cents_to_decimal_str(cents: i64, currency_code: &str) -> String {
    let info = currency_info(currency_code);
    if info.minor_units == 0 {
        return cents.to_string();
    }
    let scale = 10_i64.pow(u32::from(info.minor_units));
    let neg = cents < 0;
    let abs = cents.unsigned_abs();
    let whole = abs / (scale as u64);
    let frac = abs % (scale as u64);
    let sign = if neg { "-" } else { "" };
    format!(
        "{sign}{whole}.{frac:0width$}",
        width = usize::from(info.minor_units)
    )
}

/// Parse a decimal string (e.g. `"19.99"`, `"$20"`, `"1,234.50"`, `""`) into
/// integer minor units for `currency_code`.
pub fn parse_decimal_to_cents(raw: &str, currency_code: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let cleaned: String = trimmed
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect();
    if cleaned.is_empty() || cleaned == "-" || cleaned == "." {
        return None;
    }
    let info = currency_info(currency_code);
    let neg = cleaned.starts_with('-');
    let unsigned = cleaned.strip_prefix('-').unwrap_or(&cleaned);
    let mut parts = unsigned.split('.');
    let whole_str = parts.next().unwrap_or("0");
    let frac_str = parts.next().unwrap_or("");
    if parts.next().is_some() {
        return None;
    }
    let whole: i64 = if whole_str.is_empty() {
        0
    } else {
        whole_str.parse().ok()?
    };
    let decimals = usize::from(info.minor_units);
    if decimals == 0 {
        // Round half up if a fractional part was passed for a 0-decimal currency.
        let round_up = frac_str.chars().next().is_some_and(|c| c >= '5');
        let val = whole + i64::from(round_up);
        return Some(if neg { -val } else { val });
    }
    let scale = 10_i64.pow(decimals as u32);
    let mut frac_digits: Vec<u8> = frac_str
        .bytes()
        .filter(|b| b.is_ascii_digit())
        .map(|b| b - b'0')
        .collect();
    let round_up = frac_digits.get(decimals).is_some_and(|&d| d >= 5);
    frac_digits.truncate(decimals);
    while frac_digits.len() < decimals {
        frac_digits.push(0);
    }
    let mut frac: i64 = 0;
    for d in frac_digits {
        frac = frac * 10 + i64::from(d);
    }
    let mut total = whole.checked_mul(scale)?.checked_add(frac)?;
    if round_up {
        total = total.checked_add(1)?;
    }
    Some(if neg { -total } else { total })
}

/// Format an integer minor-unit amount with currency symbol, separators, and placement.
pub fn format_money(
    cents: i64,
    currency_code: &str,
    position: CurrencyPosition,
    thousand_sep: &str,
    decimal_sep: &str,
) -> String {
    let info = currency_info(currency_code);
    let neg = cents < 0;
    let abs = cents.unsigned_abs();
    let decimals = usize::from(info.minor_units);
    let number = if decimals == 0 {
        format_with_thousands(abs, thousand_sep)
    } else {
        let scale = 10_u64.pow(decimals as u32);
        let whole = abs / scale;
        let frac = abs % scale;
        format!(
            "{}{decimal_sep}{frac:0decimals$}",
            format_with_thousands(whole, thousand_sep)
        )
    };
    let sym = info.symbol;
    let sign = if neg { "-" } else { "" };
    match position {
        CurrencyPosition::Left => format!("{sign}{sym}{number}"),
        CurrencyPosition::Right => format!("{sign}{number}{sym}"),
        CurrencyPosition::LeftSpace => format!("{sign}{sym} {number}"),
        CurrencyPosition::RightSpace => format!("{sign}{number} {sym}"),
    }
}

fn format_with_thousands(value: u64, sep: &str) -> String {
    let digits = value.to_string();
    if sep.is_empty() || digits.len() <= 3 {
        return digits;
    }
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    let rem = digits.len() % 3;
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (idx == rem || (idx > rem && (idx - rem).is_multiple_of(3))) {
            out.push_str(sep);
        }
        out.push(ch);
    }
    out
}

/// Compute `amount * rate_bps / 10_000` rounded to nearest integer (half-away-from-zero).
/// `rate_bps = 825` represents `8.25%`.
pub fn apply_bps(amount_cents: i64, rate_bps: i64) -> i64 {
    if amount_cents == 0 || rate_bps == 0 {
        return 0;
    }
    let num = i128::from(amount_cents) * i128::from(rate_bps);
    let rounded = if num >= 0 {
        (num + 5_000) / 10_000
    } else {
        (num - 5_000) / 10_000
    };
    rounded as i64
}

/// Extract tax embedded in a tax-inclusive price:
/// `tax = amount - round(amount * 10_000 / (10_000 + rate_bps))`.
pub fn extract_inclusive_tax_bps(gross_cents: i64, rate_bps: i64) -> i64 {
    if gross_cents <= 0 || rate_bps <= 0 {
        return 0;
    }
    let denom = 10_000_i128 + i128::from(rate_bps);
    let net = (i128::from(gross_cents) * 10_000 + denom / 2) / denom;
    gross_cents - (net as i64)
}

/// Parse a percentage string (e.g. `"8.25"` or `"15"`) into basis points (`825`, `1500`).
pub fn parse_percent_to_bps(raw: &str) -> Option<i64> {
    parse_decimal_to_cents(raw, "USD")
}

/// Format basis points (`825`) as a percentage string (`"8.25"`).
pub fn bps_to_percent_str(bps: i64) -> String {
    cents_to_decimal_str(bps, "USD")
}
