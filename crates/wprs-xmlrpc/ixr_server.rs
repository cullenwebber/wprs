//! Port of `wp-includes/IXR/class-IXR-server.php`: XML-RPC message parsing,
//! response/fault encoding, HTTP output formatting, and `system.*` callbacks.

use wprs_feeds::Response;
use wprs_formatting::time::{SiteZone, get_gmt_from_date, mysql2date};
use wprs_http_client::ixr_classes::{
    Message, error_get_xml, htmlspecialchars, new_date, new_error, new_value, value_get_xml,
};
use wprs_php::{Key, PhpArray, Value};
use wprs_runtime::Ctx;

/// An `IXR_Error` instance (`code`, `message` — note `message` is stored
/// already escaped by `htmlspecialchars`, matching `IXR_Error::__construct`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IxrError {
    pub code: i64,
    pub message: Vec<u8>,
}

impl IxrError {
    /// `new IXR_Error( $code, $message )`.
    pub fn new(code: i64, message: impl AsRef<[u8]>) -> Self {
        Self {
            code,
            message: htmlspecialchars(message.as_ref()),
        }
    }

    /// Convert to a PHP `IXR_Error` `Value::Object`.
    pub fn to_value(&self) -> Value {
        let mut props = PhpArray::new();
        props.insert(Key::from_bytes(b"code".to_vec()), Value::Int(self.code));
        props.insert(
            Key::from_bytes(b"message".to_vec()),
            Value::String(self.message.clone()),
        );
        Value::Object {
            class: "IXR_Error".into(),
            properties: props,
        }
    }

    /// Extract from a PHP `IXR_Error` `Value::Object` (preserving already-escaped `message`).
    pub fn from_value(value: &Value) -> Option<Self> {
        let Value::Object { properties, .. } = value else {
            return None;
        };
        let code = properties
            .get(&Key::from_bytes(b"code".to_vec()))
            .map(Value::to_int)
            .unwrap_or(0);
        let message = properties
            .get(&Key::from_bytes(b"message".to_vec()))
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        Some(Self { code, message })
    }

    /// `IXR_Error::getXml()`.
    pub fn get_xml(&self) -> Result<Vec<u8>, String> {
        let obj = self.to_value();
        let xml = error_get_xml(&obj).map_err(|e| format!("{}: {}", e.class, e.message))?;
        Ok(xml.to_string_bytes())
    }
}

/// Outcome of dispatching a single XML-RPC method call.
pub enum CallOutcome {
    Value(Value),
    Fault(IxrError),
    Unsupported(String),
}

pub fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

pub fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

/// `IXR_Server::serve()` request parsing step: parse raw XML-RPC bytes into
/// `(methodName, params)` or an XML-RPC fault (`-32700` / `-32600`).
pub fn parse_request_with_hooks(
    ctx: &mut Ctx,
    data: &[u8],
) -> Result<(Vec<u8>, PhpArray), IxrError> {
    let mut message = Message::new(&Value::String(data.to_vec()));
    let ok = message
        .parse_with_hooks(ctx)
        .map_err(|_| IxrError::new(-32700, "parse error. not well formed"))?;
    if !ok {
        return Err(IxrError::new(-32700, "parse error. not well formed"));
    }
    if message.message_type != Value::String(b"methodCall".to_vec()) {
        return Err(IxrError::new(
            -32600,
            "server error. invalid xml-rpc. not conforming to spec. Request must be a methodCall",
        ));
    }
    Ok((message.method_name, message.params))
}

#[cfg(test)]
pub fn parse_request(data: &[u8]) -> Result<(Vec<u8>, PhpArray), IxrError> {
    let mut message = Message::new(&Value::String(data.to_vec()));
    let ok = message
        .parse()
        .map_err(|_| IxrError::new(-32700, "parse error. not well formed"))?;
    if !ok {
        return Err(IxrError::new(-32700, "parse error. not well formed"));
    }
    if message.message_type != Value::String(b"methodCall".to_vec()) {
        return Err(IxrError::new(
            -32600,
            "server error. invalid xml-rpc. not conforming to spec. Request must be a methodCall",
        ));
    }
    Ok((message.method_name, message.params))
}

/// `IXR_Server::call()` argument-unwrapping rule:
/// when `count($args) == 1`, pass `$args[0]` directly instead of the array.
pub fn unwrap_single_arg(params: PhpArray) -> Value {
    if params.iter().count() == 1
        && let Some(first) = params.get(&Key::Int(0)).cloned()
    {
        return first;
    }
    Value::Array(params)
}

/// `IXR_Server::setCapabilities()` / `getCapabilities()`.
pub fn capabilities() -> Value {
    let mut xmlrpc = PhpArray::new();
    xmlrpc.insert(key("specUrl"), text("https://xmlrpc.com/spec.md"));
    xmlrpc.insert(key("specVersion"), Value::Int(1));

    let mut faults = PhpArray::new();
    faults.insert(
        key("specUrl"),
        text(
            "https://web.archive.org/web/20240416231938/https://xmlrpc-epi.sourceforge.net/specs/rfc.fault_codes.php",
        ),
    );
    faults.insert(key("specVersion"), Value::Int(20010516));

    let mut multicall = PhpArray::new();
    multicall.insert(
        key("specUrl"),
        text(
            "https://web.archive.org/web/20060624230303/http://www.xmlrpc.com/discuss/msgReader$1208?mode=topic",
        ),
    );
    multicall.insert(key("specVersion"), Value::Int(1));

    let mut caps = PhpArray::new();
    caps.insert(key("xmlrpc"), Value::Array(xmlrpc));
    caps.insert(key("faults_interop"), Value::Array(faults));
    caps.insert(key("system.multicall"), Value::Array(multicall));
    Value::Array(caps)
}

/// `IXR_Server::listMethods()`: user-defined methods plus the three `system.*`
/// callbacks, reversed so server callbacks come first and user methods follow
/// in reverse registration order (exact PHP `array_reverse(array_keys($callbacks))`).
pub fn list_methods<S: AsRef<str>>(user_methods: &[S]) -> Value {
    let mut names: Vec<&str> = Vec::with_capacity(user_methods.len() + 3);
    for m in user_methods {
        names.push(m.as_ref());
    }
    names.push("system.getCapabilities");
    names.push("system.listMethods");
    names.push("system.multicall");
    names.reverse();
    let mut out = PhpArray::new();
    for (i, name) in names.into_iter().enumerate() {
        out.insert(Key::Int(i as i64), text(name));
    }
    Value::Array(out)
}

/// Encode a successful XML-RPC method return value using `IXR_Value::getXml()`.
pub fn encode_response_xml(value: &Value) -> Result<Vec<u8>, String> {
    let wrapped = new_value(value, None).map_err(|e| format!("{}: {}", e.class, e.message))?;
    let result_xml = value_get_xml(&wrapped)
        .map_err(|e| format!("{}: {}", e.class, e.message))?
        .to_string_bytes();
    let mut out = b"<methodResponse>\n  <params>\n    <param>\n      <value>\n      ".to_vec();
    out.extend_from_slice(&result_xml);
    out.extend_from_slice(b"\n      </value>\n    </param>\n  </params>\n</methodResponse>\n");
    Ok(out)
}

/// `IXR_Server::output($xml)` with HTTP status override for `wp_xmlrpc_server::error()`.
pub fn output(ctx: &mut Ctx, xml: &[u8], status: u16) -> Result<Response, String> {
    let charset = match wprs_options::get(ctx, "blog_charset", None).map_err(|e| e.to_string())? {
        Value::String(v) => v,
        Value::Null | Value::Bool(false) => Vec::new(),
        other => other.to_string_bytes(),
    };
    let charset_text = String::from_utf8_lossy(&charset).into_owned();
    let mut body = if charset_text.is_empty() {
        b"<?xml version=\"1.0\"?>\n".to_vec()
    } else {
        format!("<?xml version=\"1.0\" encoding=\"{charset_text}\"?>\n").into_bytes()
    };
    body.extend_from_slice(xml);

    let content_type = if charset_text.is_empty() {
        "text/xml".to_string()
    } else {
        format!("text/xml; charset={charset_text}")
    };

    Ok(Response {
        status,
        headers: vec![
            ("Connection".into(), "close".into()),
            ("Content-Type".into(), content_type),
        ],
        body,
    })
}

/// Build the site's [`SiteZone`] from `timezone_string` and `gmt_offset` options.
pub fn site_zone(ctx: &mut Ctx) -> Result<SiteZone, String> {
    let tz_string = wprs_options::get(ctx, "timezone_string", None)
        .map_err(|e| e.to_string())?
        .to_string_bytes();
    let tz_str = String::from_utf8_lossy(&tz_string);
    let offset = wprs_options::get(ctx, "gmt_offset", None)
        .map_err(|e| e.to_string())?
        .to_float();
    Ok(SiteZone::from_wp_options(&tz_str, offset).unwrap_or(SiteZone::Fixed(0)))
}

/// `wp_xmlrpc_server::_convert_date( $date )`.
pub fn convert_date(ctx: &mut Ctx, date: &[u8]) -> Result<Value, String> {
    if date == b"0000-00-00 00:00:00" {
        return new_date(&text("00000000T00:00:00Z"))
            .map_err(|e| format!("{}: {}", e.class, e.message));
    }
    let zone = site_zone(ctx)?;
    let formatted = mysql2date(ctx, b"Ymd\\TH:i:s", date, false, zone);
    new_date(&formatted).map_err(|e| format!("{}: {}", e.class, e.message))
}

/// `wp_xmlrpc_server::_convert_date_gmt( $date_gmt, $date )`.
pub fn convert_date_gmt(ctx: &mut Ctx, date_gmt: &[u8], date: &[u8]) -> Result<Value, String> {
    if date != b"0000-00-00 00:00:00" && date_gmt == b"0000-00-00 00:00:00" {
        let zone = site_zone(ctx)?;
        let mysql = mysql2date(ctx, b"Y-m-d H:i:s", date, false, zone).to_string_bytes();
        let gmt = get_gmt_from_date(&mysql, "Ymd\\TH:i:s", zone).unwrap_or_default();
        return new_date(&Value::String(gmt)).map_err(|e| format!("{}: {}", e.class, e.message));
    }
    convert_date(ctx, date_gmt)
}

/// Check whether a [`Value`] is a `WP_Error` object.
pub fn is_wp_error(value: &Value) -> bool {
    matches!(value, Value::Object { class, .. } if class == "WP_Error")
}

/// Extract the first error code from a `WP_Error` object (`WP_Error::get_error_code()`).
pub fn wp_error_code(value: &Value) -> Option<Vec<u8>> {
    let Value::Object {
        class, properties, ..
    } = value
    else {
        return None;
    };
    if class != "WP_Error" {
        return None;
    }
    let Value::Array(errors) = properties.get(&key("errors"))? else {
        return None;
    };
    errors.iter().next().map(|(k, _)| match k {
        Key::String(s) => s.clone(),
        Key::Int(i) => i.to_string().into_bytes(),
    })
}

/// Extract the first error message from a `WP_Error` object (`WP_Error::get_error_message()`).
pub fn wp_error_message(value: &Value) -> Vec<u8> {
    let Value::Object {
        class, properties, ..
    } = value
    else {
        return Vec::new();
    };
    if class != "WP_Error" {
        return Vec::new();
    }
    let Some(Value::Array(errors)) = properties.get(&key("errors")) else {
        return Vec::new();
    };
    for (_, msgs) in errors.iter() {
        if let Value::Array(list) = msgs
            && let Some((_, msg)) = list.iter().next()
        {
            return msg.to_string_bytes();
        }
    }
    Vec::new()
}

/// Extract the error data for the first error code (`WP_Error::get_error_data()`).
pub fn wp_error_data(value: &Value) -> Option<Value> {
    let code = wp_error_code(value)?;
    let Value::Object { properties, .. } = value else {
        return None;
    };
    let Value::Array(data) = properties.get(&key("error_data"))? else {
        return None;
    };
    data.get(&Key::from_bytes(code)).cloned()
}

/// Helper used by tests / callers that construct an `IXR_Error` directly via `ixr_classes`.
#[allow(dead_code)]
pub fn error_from_value(code: i64, msg: &str) -> Result<Vec<u8>, String> {
    let err = new_error(&Value::Int(code), &text(msg))
        .map_err(|e| format!("{}: {}", e.class, e.message))?;
    let xml = error_get_xml(&err).map_err(|e| format!("{}: {}", e.class, e.message))?;
    Ok(xml.to_string_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_valid_method_call() {
        let xml = b"<?xml version=\"1.0\"?>\n<methodCall><methodName>demo.sayHello</methodName><params></params></methodCall>";
        let (name, params) = parse_request(xml).expect("valid call");
        assert_eq!(name, b"demo.sayHello");
        assert!(params.is_empty());
    }

    #[test]
    fn parse_empty_or_bad_xml_faults_32700() {
        let err = parse_request(b"").unwrap_err();
        assert_eq!(err.code, -32700);
        assert_eq!(err.message, b"parse error. not well formed");
    }

    #[test]
    fn parse_deeply_nested_xml_faults_32700_without_overflow() {
        let mut xml =
            b"<methodCall><methodName>pingback.ping</methodName><params><param><value>".to_vec();
        for _ in 0..500 {
            xml.extend_from_slice(b"<array><data><value>");
        }
        xml.extend_from_slice(b"<string>x</string>");
        for _ in 0..500 {
            xml.extend_from_slice(b"</value></data></array>");
        }
        xml.extend_from_slice(b"</value></param></params></methodCall>");
        let err = parse_request(&xml).unwrap_err();
        assert_eq!(err.code, -32700);
    }

    #[test]
    fn parse_method_response_faults_32600() {
        let err = parse_request(b"<methodResponse><params></params></methodResponse>").unwrap_err();
        assert_eq!(err.code, -32600);
    }

    #[test]
    fn list_methods_reverses_registration_order() {
        let Value::Array(list) = list_methods(&["wp.getUsersBlogs", "demo.addTwoNumbers"]) else {
            panic!("expected array");
        };
        let names: Vec<Vec<u8>> = list.iter().map(|(_, v)| v.to_string_bytes()).collect();
        assert_eq!(
            names,
            vec![
                b"system.multicall".to_vec(),
                b"system.listMethods".to_vec(),
                b"system.getCapabilities".to_vec(),
                b"demo.addTwoNumbers".to_vec(),
                b"wp.getUsersBlogs".to_vec(),
            ]
        );
    }
}
