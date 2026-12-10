//! PHP's `sprintf()` / `vsprintf()` (ext/standard/formatted_print.c) for the
//! conversions `s`, `d`, `u`, `f`, `F`, `c`, `x`, `X`, `o`, `b`, `e`, `E` and
//! `%%`, with argument numbers, flags (`-`, `+`, ` `, `0`, `'c`), width and
//! precision.
use crate::value::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SprintfError {
    /// ArgumentCountError: "%d arguments are required, %d given".
    TooFewArguments,
    /// ValueError: an unknown format specifier or a bad argument number.
    Format(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Right,
}

/// php_sprintf_appendstring(), with PHP's parameter list.
#[allow(clippy::too_many_arguments)]
fn append_string(
    out: &mut Vec<u8>,
    value: &[u8],
    min_width: usize,
    precision: Option<usize>,
    padding: u8,
    align: Align,
    neg: bool,
    expprec: bool,
    always_sign: bool,
) {
    let copy_len = if expprec {
        value.len().min(precision.unwrap_or(value.len()))
    } else {
        value.len()
    };
    let npad = min_width.saturating_sub(copy_len);
    if align == Align::Right {
        let mut value = &value[..copy_len];
        if (neg || always_sign) && padding == b'0' && !value.is_empty() {
            out.push(value[0]);
            value = &value[1..];
        }
        for _ in 0..npad {
            out.push(padding);
        }
        out.extend_from_slice(value);
    } else {
        out.extend_from_slice(&value[..copy_len]);
        for _ in 0..npad {
            out.push(padding);
        }
    }
}

/// zval_get_long()
fn to_long(value: &Value) -> i64 {
    value.to_int()
}

/// zval_get_double()
fn to_double(value: &Value) -> f64 {
    value.to_float()
}

/// php_fcvt()-style fixed notation with `precision` decimals.
fn fixed(value: f64, precision: usize) -> String {
    format!("{value:.precision$}")
}

/// php_sprintf_appenddouble() for `e`, `E`, `f`, `F`.
#[allow(clippy::too_many_arguments)]
fn append_double(
    out: &mut Vec<u8>,
    number: f64,
    width: usize,
    padding: u8,
    align: Align,
    precision: Option<usize>,
    always_sign: bool,
    fmt: u8,
) {
    let mut precision = precision.unwrap_or(6);
    // ADJ_PRECISION: PHP caps the precision at 53 digits.
    if precision > 53 {
        precision = 53;
    }
    // NaN and Inf ignore the width: PHP passes their own length as it.
    if number.is_nan() {
        append_string(
            out,
            b"NaN",
            3,
            None,
            padding,
            align,
            false,
            false,
            always_sign,
        );
        return;
    }
    if number.is_infinite() {
        let neg = number < 0.0;
        let s: Vec<u8> = if neg {
            b"-Inf".to_vec()
        } else if always_sign {
            b"+Inf".to_vec()
        } else {
            b"Inf".to_vec()
        };
        append_string(
            out,
            &s,
            s.len(),
            None,
            padding,
            align,
            neg,
            false,
            always_sign,
        );
        return;
    }
    let neg = number < 0.0;
    let mut body = match fmt {
        b'e' | b'E' => {
            let s = format!("{:.*e}", precision, number.abs());
            // Rust prints `1.5e3`; PHP prints `1.5e+3`.
            let (mantissa, exp) = s.split_once('e').unwrap_or((&s, "0"));
            let exp: i32 = exp.parse().unwrap_or(0);
            let sign = if exp < 0 { '-' } else { '+' };
            let e = if fmt == b'E' { 'E' } else { 'e' };
            format!("{mantissa}{e}{sign}{}", exp.abs())
        }
        _ => fixed(number.abs(), precision),
    };
    if neg {
        body.insert(0, '-');
    } else if always_sign {
        body.insert(0, '+');
    }
    append_string(
        out,
        body.as_bytes(),
        width,
        None,
        padding,
        align,
        neg,
        false,
        always_sign,
    );
}

/// php_sprintf_appendint()
fn append_int(
    out: &mut Vec<u8>,
    number: i64,
    width: usize,
    padding: u8,
    align: Align,
    always_sign: bool,
) {
    let neg = number < 0;
    let mut s = number.unsigned_abs().to_string();
    if neg {
        s.insert(0, '-');
    } else if always_sign {
        s.insert(0, '+');
    }
    append_string(
        out,
        s.as_bytes(),
        width,
        None,
        padding,
        align,
        neg,
        false,
        always_sign,
    );
}

/// vsprintf( $format, $values )
pub fn vsprintf(format: &[u8], args: &[Value]) -> Result<Vec<u8>, SprintfError> {
    let mut out = Vec::with_capacity(format.len());
    let mut at = 0;
    let mut currarg = 0usize;
    while at < format.len() {
        let c = format[at];
        if c != b'%' {
            out.push(c);
            at += 1;
            continue;
        }
        if format.get(at + 1) == Some(&b'%') {
            out.push(b'%');
            at += 2;
            continue;
        }
        at += 1;
        // Argument number: digits followed by `$`.
        let mut argnum: Option<usize> = None;
        let digits_end = at
            + format[at..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count();
        if digits_end > at && format.get(digits_end) == Some(&b'$') {
            let n: usize = std::str::from_utf8(&format[at..digits_end])
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            if n == 0 {
                return Err(SprintfError::Format(
                    "Argument number specifier must be greater than zero and less than 2147483647"
                        .into(),
                ));
            }
            argnum = Some(n - 1);
            at = digits_end + 1;
        }
        // Flags.
        let mut align = Align::Right;
        let mut always_sign = false;
        let mut padding = b' ';
        loop {
            match format.get(at) {
                Some(b'-') => {
                    align = Align::Left;
                    at += 1;
                }
                Some(b'+') => {
                    always_sign = true;
                    at += 1;
                }
                Some(b' ') | Some(b'0') => {
                    padding = format[at];
                    at += 1;
                }
                Some(b'\'') => {
                    if let Some(&p) = format.get(at + 1) {
                        padding = p;
                        at += 2;
                    } else {
                        return Err(SprintfError::Format("Missing padding character".into()));
                    }
                }
                _ => break,
            }
        }
        // Width.
        const MAX_SPRINTF_WIDTH: usize = 16 * 1024 * 1024;
        let mut width = 0usize;
        while let Some(d) = format.get(at).filter(|b| b.is_ascii_digit()) {
            width = width.saturating_mul(10).saturating_add((d - b'0') as usize);
            if width > MAX_SPRINTF_WIDTH {
                return Err(SprintfError::Format("Width too large".into()));
            }
            at += 1;
        }
        // Precision.
        let mut precision: Option<usize> = None;
        let mut expprec = false;
        if format.get(at) == Some(&b'.') {
            at += 1;
            let mut p = 0usize;
            let mut any = false;
            while let Some(d) = format.get(at).filter(|b| b.is_ascii_digit()) {
                p = p.saturating_mul(10).saturating_add((d - b'0') as usize);
                at += 1;
                any = true;
            }
            precision = Some(p);
            // Only an explicit digit string truncates strings.
            expprec = any;
        }
        // Length modifiers PHP ignores.
        if format.get(at) == Some(&b'l') {
            at += 1;
        }
        let Some(&spec) = format.get(at) else {
            return Err(SprintfError::Format(
                "Missing format specifier at end of string".into(),
            ));
        };
        at += 1;
        let index = match argnum {
            Some(n) => n,
            None => {
                let n = currarg;
                currarg += 1;
                n
            }
        };
        let Some(arg) = args.get(index) else {
            return Err(SprintfError::TooFewArguments);
        };
        match spec {
            b's' => {
                let s = arg.to_string_bytes();
                append_string(
                    &mut out, &s, width, precision, padding, align, false, expprec, false,
                );
            }
            b'd' => append_int(&mut out, to_long(arg), width, padding, align, always_sign),
            b'u' => {
                let n = to_long(arg) as u64;
                append_string(
                    &mut out,
                    n.to_string().as_bytes(),
                    width,
                    None,
                    padding,
                    align,
                    false,
                    false,
                    false,
                );
            }
            b'e' | b'E' | b'f' | b'F' => append_double(
                &mut out,
                to_double(arg),
                width,
                padding,
                align,
                precision,
                always_sign,
                spec,
            ),
            b'c' => out.push(to_long(arg) as u8),
            b'o' | b'x' | b'X' | b'b' => {
                let n = to_long(arg) as u64;
                let s = match spec {
                    b'o' => format!("{n:o}"),
                    b'x' => format!("{n:x}"),
                    b'X' => format!("{n:X}"),
                    _ => format!("{n:b}"),
                };
                append_string(
                    &mut out,
                    s.as_bytes(),
                    width,
                    None,
                    padding,
                    align,
                    false,
                    false,
                    false,
                );
            }
            b'%' => out.push(b'%'),
            other => {
                return Err(SprintfError::Format(format!(
                    "Unknown format specifier \"{}\"",
                    other as char
                )));
            }
        }
    }
    Ok(out)
}
