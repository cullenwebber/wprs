//! The outgoing half of the IXR XML-RPC library: `IXR_Request` serialisation,
//! `WP_HTTP_IXR_Client::__construct` and `::query`, and the part of
//! `IXR_Message::parse` that decides whether a reply is accepted (preamble
//! stripping, root tag check, element limit, well-formedness, fault detection).
use crate::{HttpContext, RequestArgs, wp_remote_retrieve_body, wp_remote_retrieve_response_code};
use wprs_formatting::url_parse::php_parse_url;
use wprs_php::{Key, Value};

/// One IXR parameter as `IXR_Value::calculateType` sees it.
#[derive(Debug, Clone, PartialEq)]
pub enum Param {
    Str(Vec<u8>),
    Bool(bool),
    Int(i64),
}

impl Param {
    /// `IXR_Value::getXml()` for a scalar.
    fn xml(&self) -> Vec<u8> {
        match self {
            Param::Bool(b) => format!("<boolean>{}</boolean>", u8::from(*b)).into_bytes(),
            Param::Int(i) => format!("<int>{i}</int>").into_bytes(),
            Param::Str(bytes) => {
                let mut out = b"<string>".to_vec();
                // htmlspecialchars( $data ): ENT_QUOTES | ENT_SUBSTITUTE.
                for ch in String::from_utf8_lossy(bytes).chars() {
                    match ch {
                        '&' => out.extend(b"&amp;"),
                        '<' => out.extend(b"&lt;"),
                        '>' => out.extend(b"&gt;"),
                        '"' => out.extend(b"&quot;"),
                        '\'' => out.extend(b"&#039;"),
                        c => out.extend(c.to_string().as_bytes()),
                    }
                }
                out.extend(b"</string>");
                out
            }
        }
    }
}

/// `new IXR_Request( $method, $args )->getXml()`.
pub fn request_xml(method: &str, params: &[Param]) -> Vec<u8> {
    let mut xml = format!(
        "<?xml version=\"1.0\"?>\n<methodCall>\n<methodName>{method}</methodName>\n<params>\n"
    )
    .into_bytes();
    for param in params {
        xml.extend(b"<param><value>");
        xml.extend(param.xml());
        xml.extend(b"</value></param>\n");
    }
    xml.extend(b"</params></methodCall>");
    xml
}

pub(crate) fn php_trim(bytes: &[u8]) -> &[u8] {
    let is_space = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
    let start = bytes
        .iter()
        .position(|b| !is_space(b))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !is_space(b))
        .map_or(start, |i| i + 1);
    &bytes[start..end]
}

/// `preg_replace( '/<\?xml.*?\?>/s', '', $head, 1 )` on the first 100 bytes.
pub(crate) fn strip_xml_declaration(head: &[u8]) -> Vec<u8> {
    let Some(start) = head.windows(5).position(|w| w == b"<?xml") else {
        return head.to_vec();
    };
    let Some(close) = head[start + 5..].windows(2).position(|w| w == b"?>") else {
        return head.to_vec();
    };
    let end = start + 5 + close + 2;
    [&head[..start], &head[end..]].concat()
}

/// `preg_replace( '/^<!DOCTYPE[^>]*+>/i', '', $head, 1 )` on the first 200 bytes.
pub(crate) fn strip_doctype(head: &[u8]) -> Vec<u8> {
    if head.len() >= 9
        && head[..9].eq_ignore_ascii_case(b"<!DOCTYPE")
        && let Some(close) = head[9..].iter().position(|b| *b == b'>')
    {
        return head[9 + close + 1..].to_vec();
    }
    head.to_vec()
}

/// What `IXR_Message::parse()` made of a body.
#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    /// `parse()` returned false.
    Rejected,
    /// `parse()` returned true; the flag is `messageType == 'fault'`.
    Accepted { fault: bool },
}

/// `IXR_Message::parse()` with the default `xmlrpc_element_limit` (30000).
pub fn parse_message(message: &[u8]) -> Parsed {
    let head_len = message.len().min(100);
    let mut next = strip_xml_declaration(&message[..head_len]);
    next.extend(&message[head_len..]);
    let message = php_trim(&next).to_vec();
    if message.is_empty() {
        return Parsed::Rejected;
    }
    let head_len = message.len().min(200);
    let mut next = strip_doctype(&message[..head_len]);
    next.extend(&message[head_len..]);
    let message = php_trim(&next).to_vec();
    if message.is_empty() {
        return Parsed::Rejected;
    }
    let first = &message[..message.len().min(20)];
    let root_len = first
        .iter()
        .position(|b| matches!(b, b'>' | b' ' | b'\t' | b'\r' | b'\n'))
        .unwrap_or(first.len());
    let root = &message[..root_len];
    if !matches!(root, b"<methodCall" | b"<methodResponse" | b"<fault") {
        return Parsed::Rejected;
    }
    if 2 * 30_000 < message.iter().filter(|b| **b == b'<').count() {
        return Parsed::Rejected;
    }
    match xml_well_formed(&message) {
        Some(message_type) => Parsed::Accepted {
            fault: message_type == b"fault",
        },
        None => Parsed::Rejected,
    }
}

fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && c != '\u{FFFE}' && c != '\u{FFFF}')
}

fn name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == ':' || (c as u32) >= 0xC0
}

fn name_char(c: char) -> bool {
    name_start(c) || c.is_ascii_digit() || c == '-' || c == '.' || c == '\u{B7}'
}

struct Scanner<'a> {
    text: &'a str,
    pos: usize,
}

impl Scanner<'_> {
    fn rest(&self) -> &str {
        &self.text[self.pos..]
    }
    fn starts_with(&self, prefix: &str) -> bool {
        self.rest().starts_with(prefix)
    }
    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }
    fn skip_space(&mut self) -> bool {
        let before = self.pos;
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.pos += 1;
        }
        self.pos > before
    }
    fn name(&mut self) -> Option<&str> {
        let start = self.pos;
        let first = self.peek()?;
        if !name_start(first) {
            return None;
        }
        self.pos += first.len_utf8();
        while let Some(c) = self.peek() {
            if !name_char(c) {
                break;
            }
            self.pos += c.len_utf8();
        }
        Some(&self.text[start..self.pos])
    }
    /// A reference after `&`: `lt gt amp quot apos`, `#N`, `#xH`; its text, or `None` when invalid.
    fn reference(&mut self) -> Option<String> {
        debug_assert!(self.starts_with("&"));
        self.pos += 1;
        let rest = self.rest();
        let semi = rest.find(';')?;
        let body = &rest[..semi];
        let decoded: Option<String> = match body {
            "lt" => Some("<".into()),
            "gt" => Some(">".into()),
            "amp" => Some("&".into()),
            "quot" => Some("\"".into()),
            "apos" => Some("'".into()),
            _ if body.starts_with("#x") => {
                if !body[2..].is_empty() && body[2..].chars().all(|c| c.is_ascii_hexdigit()) {
                    u32::from_str_radix(&body[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                        .filter(|c| is_xml_char(*c))
                        .map(String::from)
                } else {
                    None
                }
            }
            _ if body.starts_with('#') => {
                if !body[1..].is_empty() && body[1..].chars().all(|c| c.is_ascii_digit()) {
                    body[1..]
                        .parse::<u32>()
                        .ok()
                        .and_then(char::from_u32)
                        .filter(|c| is_xml_char(*c))
                        .map(String::from)
                } else {
                    None
                }
            }
            _ => None,
        };
        self.pos += semi + 1;
        decoded
    }
}

/// What the expat handlers of `IXR_Message` receive.
pub trait XmlHandler {
    fn open(&mut self, name: &str);
    fn text(&mut self, text: &[u8]);
    fn close(&mut self, name: &str);
}

struct LastType(Vec<u8>);

impl XmlHandler for LastType {
    fn open(&mut self, name: &str) {
        if matches!(name, "methodCall" | "methodResponse" | "fault") {
            self.0 = name.as_bytes().to_vec();
        }
    }
    fn text(&mut self, _: &[u8]) {}
    fn close(&mut self, _: &str) {}
}

/// Whether `message` is a well-formed XML document the way expat reads it, with
/// no DTD (so only the five predefined entities exist). Returns the final
/// `messageType` (the last `methodCall`, `methodResponse` or `fault` element
/// opened) when it is.
fn xml_well_formed(message: &[u8]) -> Option<Vec<u8>> {
    let mut last = LastType(Vec::new());
    scan_xml(message, &mut last).then_some(last.0)
}

/// Maximum XML element nesting depth accepted by [`scan_xml`].
const MAX_XML_ELEMENT_DEPTH: usize = 256;

/// Parses `message` the way expat does, calling `handler` for every start tag, end tag and run of
/// character data it reads before an error; returns whether the document is well formed.
pub fn scan_xml(message: &[u8], handler: &mut dyn XmlHandler) -> bool {
    // Everything up to the first byte that is not valid UTF-8 or not an XML character is read; the
    // bad byte is an error.
    let (valid, cut) = match std::str::from_utf8(message) {
        Ok(text) => (text, false),
        Err(e) => (
            std::str::from_utf8(&message[..e.valid_up_to()]).unwrap_or(""),
            true,
        ),
    };
    let mut chars_end = valid.len();
    let mut cut = cut;
    if let Some((at, _)) = valid.char_indices().find(|(_, c)| !is_xml_char(*c)) {
        chars_end = at;
        cut = true;
    }
    let text = &valid[..chars_end];
    let mut scan = Scanner { text, pos: 0 };
    let mut stack: Vec<String> = Vec::new();
    let mut roots = 0;
    let mut buffer: Vec<u8> = Vec::new();
    macro_rules! flush {
        () => {
            if !buffer.is_empty() {
                handler.text(&buffer);
                buffer.clear();
            }
        };
    }
    macro_rules! fail {
        () => {{
            flush!();
            return false;
        }};
    }
    loop {
        if scan.pos >= text.len() {
            break;
        }
        if scan.starts_with("<!--") {
            let Some(end) = scan.rest()[4..].find("--") else {
                fail!()
            };
            if !scan.rest()[4 + end..].starts_with("-->") {
                fail!()
            }
            scan.pos += 4 + end + 3;
        } else if scan.starts_with("<![CDATA[") {
            if stack.is_empty() {
                fail!()
            }
            let Some(end) = scan.rest().find("]]>") else {
                fail!()
            };
            let raw = &scan.rest()[9..end];
            push_normalized(&mut buffer, raw);
            scan.pos += end + 3;
        } else if scan.starts_with("<?") {
            scan.pos += 2;
            let Some(target) = scan.name().map(str::to_owned) else {
                fail!()
            };
            if target.eq_ignore_ascii_case("xml") {
                fail!()
            }
            let Some(end) = scan.rest().find("?>") else {
                fail!()
            };
            if !scan.rest()[..end].is_empty() && !scan.rest().starts_with([' ', '\t', '\r', '\n']) {
                fail!()
            }
            scan.pos += end + 2;
        } else if scan.starts_with("</") {
            scan.pos += 2;
            let Some(name) = scan.name().map(str::to_owned) else {
                fail!()
            };
            scan.skip_space();
            if !scan.starts_with(">") {
                fail!()
            }
            scan.pos += 1;
            if stack.last() != Some(&name) {
                fail!()
            }
            flush!();
            stack.pop();
            handler.close(&name);
        } else if scan.starts_with("<!") {
            fail!()
        } else if scan.starts_with("<") {
            scan.pos += 1;
            let Some(name) = scan.name().map(str::to_owned) else {
                fail!()
            };
            if stack.is_empty() {
                roots += 1;
                if roots > 1 {
                    fail!()
                }
            }
            let mut seen: Vec<String> = Vec::new();
            let self_closing;
            loop {
                let spaced = scan.skip_space();
                if scan.starts_with("/>") {
                    scan.pos += 2;
                    self_closing = true;
                    break;
                }
                if scan.starts_with(">") {
                    scan.pos += 1;
                    self_closing = false;
                    break;
                }
                if !spaced {
                    fail!()
                }
                let Some(attr) = scan.name().map(str::to_owned) else {
                    fail!()
                };
                if seen.contains(&attr) {
                    fail!()
                }
                seen.push(attr);
                scan.skip_space();
                if !scan.starts_with("=") {
                    fail!()
                }
                scan.pos += 1;
                scan.skip_space();
                let Some(quote) = scan.peek().filter(|c| matches!(c, '"' | '\'')) else {
                    fail!()
                };
                scan.pos += 1;
                loop {
                    match scan.peek() {
                        None => fail!(),
                        Some(c) if c == quote => {
                            scan.pos += 1;
                            break;
                        }
                        Some('<') => fail!(),
                        Some('&') => {
                            if scan.reference().is_none() {
                                fail!()
                            }
                        }
                        Some(c) => scan.pos += c.len_utf8(),
                    }
                }
            }
            flush!();
            if !self_closing && stack.len() >= MAX_XML_ELEMENT_DEPTH {
                fail!()
            }
            handler.open(&name);
            if self_closing {
                handler.close(&name);
            } else {
                stack.push(name);
            }
        } else {
            // Character data.
            let Some(c) = scan.peek() else { fail!() };
            if stack.is_empty() {
                if matches!(c, ' ' | '\t' | '\n' | '\r') {
                    scan.pos += 1;
                    continue;
                }
                fail!()
            }
            if scan.starts_with("]]>") {
                fail!()
            }
            if c == '&' {
                match scan.reference() {
                    Some(decoded) => buffer.extend(decoded.as_bytes()),
                    None => fail!(),
                }
            } else if c == '\r' {
                buffer.push(b'\n');
                scan.pos += 1;
                if scan.starts_with("\n") {
                    scan.pos += 1;
                }
            } else {
                let mut tmp = [0u8; 4];
                buffer.extend(c.encode_utf8(&mut tmp).as_bytes());
                scan.pos += c.len_utf8();
            }
        }
    }
    flush!();
    !(cut || !stack.is_empty() || roots != 1)
}

/// Literal text with `\r\n` and `\r` read as `\n`.
fn push_normalized(buffer: &mut Vec<u8>, raw: &str) {
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' {
            buffer.push(b'\n');
            if bytes.get(i + 1) == Some(&b'\n') {
                i += 1;
            }
        } else {
            buffer.push(bytes[i]);
        }
        i += 1;
    }
}

/// `WP_HTTP_IXR_Client`.
#[derive(Debug, Clone)]
pub struct Client {
    pub scheme: String,
    pub server: String,
    pub port: Option<i64>,
    pub path: String,
    pub useragent: String,
    pub timeout: Option<f64>,
}

impl Client {
    /// `new WP_HTTP_IXR_Client( $server, $path )`; `path` is `false` when `None`.
    pub fn new(server: &str, path: Option<&str>) -> Self {
        let (scheme, host, port, path) = match path {
            Some(path) if !(path.is_empty() || path == "0") => {
                ("http".to_owned(), server.to_owned(), None, path.to_owned())
            }
            _ => {
                let bits = php_parse_url(server.as_bytes());
                let get = |name: &str| match &bits {
                    Value::Array(a) => a.get(&Key::String(name.as_bytes().to_vec())).cloned(),
                    _ => None,
                };
                let text = |name: &str| match get(name) {
                    Some(Value::String(s)) => String::from_utf8_lossy(&s).into_owned(),
                    _ => String::new(),
                };
                let port = match get("port") {
                    Some(Value::Int(p)) => Some(p),
                    _ => None,
                };
                let mut path = match get("path") {
                    Some(Value::String(s)) => String::from_utf8_lossy(&s).into_owned(),
                    _ => "/".to_owned(),
                };
                if path.is_empty() || path == "0" {
                    path = "/".to_owned();
                }
                let query = text("query");
                if !(query.is_empty() || query == "0") {
                    path.push('?');
                    path.push_str(&query);
                }
                (text("scheme"), text("host"), port, path)
            }
        };
        Client {
            scheme,
            server: host,
            port,
            path,
            useragent: "The Incutio XML-RPC PHP Library".to_owned(),
            timeout: Some(15.0),
        }
    }

    /// `WP_HTTP_IXR_Client::query( $method, ...$params )`.
    pub fn query<C: HttpContext>(&self, ctx: &mut C, method: &str, params: &[Param]) -> bool {
        let port = match self.port {
            Some(port) if port != 0 => format!(":{port}"),
            _ => String::new(),
        };
        let url = format!("{}://{}{}{}", self.scheme, self.server, port, self.path);
        let mut args = RequestArgs::default();
        args.headers
            .push(("Content-Type".to_owned(), "text/xml".to_owned()));
        args.user_agent = Some(self.useragent.clone());
        args.body = Some(request_xml(method, params));
        if let Some(timeout) = self.timeout {
            args.timeout = Some(timeout);
        }
        let Ok(response) = crate::wp_safe_remote_post(ctx, &url, args) else {
            return false;
        };
        if wp_remote_retrieve_response_code(&response) != 200 {
            return false;
        }
        matches!(
            parse_message(wp_remote_retrieve_body(&response)),
            Parsed::Accepted { fault: false }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_body_matches_ixr_request() {
        let xml = request_xml(
            "weblogUpdates.ping",
            &[Param::Str(b"A <&> \"b\" 'c'".to_vec()), Param::Bool(false)],
        );
        assert_eq!(
            String::from_utf8(xml).unwrap(),
            "<?xml version=\"1.0\"?>\n<methodCall>\n<methodName>weblogUpdates.ping</methodName>\n<params>\n\
             <param><value><string>A &lt;&amp;&gt; &quot;b&quot; &#039;c&#039;</string></value></param>\n\
             <param><value><boolean>0</boolean></value></param>\n</params></methodCall>"
        );
    }

    #[test]
    fn parse_accepts_and_rejects() {
        let ok = b"<?xml version=\"1.0\"?>\n<methodResponse><params/></methodResponse>\n";
        assert_eq!(parse_message(ok), Parsed::Accepted { fault: false });
        let fault = b"<methodResponse><fault><value/></fault></methodResponse>";
        assert_eq!(parse_message(fault), Parsed::Accepted { fault: true });
        for bad in [
            &b""[..],
            b"<response/>",
            b"<methodResponse><params>",
            b"<methodResponse/><methodResponse/>",
            b"<methodResponse>&nbsp;</methodResponse>",
            b"<!-- c --><methodResponse/>",
            b"<methodResponse/>junk",
        ] {
            assert_eq!(parse_message(bad), Parsed::Rejected, "{bad:?}");
        }
    }

    #[test]
    fn client_constructor_reads_urls() {
        let c = Client::new("https://h.example:8080/a/b?x=1", None);
        assert_eq!(
            (
                c.scheme.as_str(),
                c.server.as_str(),
                c.port,
                c.path.as_str()
            ),
            ("https", "h.example", Some(8080), "/a/b?x=1")
        );
        let c = Client::new("h.example", Some("/rpc"));
        assert_eq!(
            (c.scheme.as_str(), c.port, c.path.as_str()),
            ("http", None, "/rpc")
        );
    }
}
