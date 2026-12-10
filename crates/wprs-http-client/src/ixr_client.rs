//! Outbound IXR XML-RPC clients (`IXR_Client`, `IXR_ClientMulticall`,
//! `WP_HTTP_IXR_Client`) and `IXR_IntrospectionServer`.
//!
//! Ports:
//! - `wp-includes/IXR/class-IXR-client.php`
//! - `wp-includes/IXR/class-IXR-clientmulticall.php`
//! - `wp-includes/class-wp-http-ixr-client.php`
//! - `wp-includes/IXR/class-IXR-introspectionserver.php`

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use crate::ixr_classes::{Message, htmlspecialchars, new_base64, new_date, new_error, new_request};
use crate::{HttpContext, RequestArgs, wp_remote_retrieve_body, wp_remote_retrieve_response_code};
use wprs_formatting::url_parse::php_parse_url;
use wprs_hooks::apply_filters;
use wprs_php::{Key, PhpArray, Value};

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn php_str(v: &Value) -> String {
    String::from_utf8_lossy(&v.to_string_bytes()).into_owned()
}

fn is_falsy_path(path: &Value) -> bool {
    !path.to_bool()
}

/// Parse URL parts identically to `IXR_Client::__construct` / `WP_HTTP_IXR_Client::__construct`.
fn parse_server_url(server: &str) -> (String, String, Option<Value>, String) {
    let bits = php_parse_url(server.as_bytes());
    let get = |name: &str| match &bits {
        Value::Array(a) => a.get(&key(name)).cloned(),
        _ => None,
    };
    let get_str = |name: &str| match get(name) {
        Some(v) if !matches!(v, Value::Null) => php_str(&v),
        _ => String::new(),
    };
    let scheme = get_str("scheme");
    let host = get_str("host");
    let port = get("port").filter(|v| !matches!(v, Value::Null));
    let mut path = match get("path") {
        Some(v) if v.to_bool() => php_str(&v),
        _ => "/".to_owned(),
    };
    let query = get("query");
    if let Some(q) = query
        && q.to_bool()
    {
        path.push('?');
        path.push_str(&php_str(&q));
    }
    (scheme, host, port, path)
}

fn make_ixr_error(code: Value, message: impl AsRef<[u8]>) -> Value {
    new_error(&code, &Value::String(message.as_ref().to_vec())).unwrap_or_else(|_| {
        let mut props = PhpArray::new();
        props.insert(key("code"), code);
        props.insert(
            key("message"),
            Value::String(htmlspecialchars(message.as_ref())),
        );
        Value::Object {
            class: "IXR_Error".to_owned(),
            properties: props,
        }
    })
}

fn error_prop(error: &Value, name: &str) -> Value {
    match error {
        Value::Object { properties, .. } => {
            properties.get(&key(name)).cloned().unwrap_or(Value::Null)
        }
        _ => Value::Null,
    }
}

const IXR_USER_AGENT: &str = "The Incutio XML-RPC PHP Library";
const IXR_MULTICALL_USER_AGENT: &str = "The Incutio XML-RPC PHP Library (multicall client)";

fn client_endpoint(server: &str, path: &Value, port: Value) -> (String, Value, String) {
    if is_falsy_path(path) {
        let (_, host, url_port, url_path) = parse_server_url(server);
        (host, url_port.unwrap_or(Value::Int(80)), url_path)
    } else {
        (server.to_owned(), port, php_str(path))
    }
}

/// `IXR_Client` (`wp-includes/IXR/class-IXR-client.php`).
#[derive(Debug, Clone)]
pub struct IxrClient {
    pub server: String,
    pub port: Value,
    pub path: String,
    pub useragent: String,
    pub response: Value,
    pub message: Option<Message>,
    pub debug: bool,
    pub timeout: Value,
    pub headers: PhpArray,
    pub error: Value,
    /// Captured `echo` output when `debug` is true.
    pub debug_output: Vec<u8>,
}

impl IxrClient {
    /// `IXR_Client::__construct( $server, $path = false, $port = 80, $timeout = 15 )`.
    pub fn new(server: &str, path: Value, port: Value, timeout: Value) -> Self {
        let (host, resolved_port, resolved_path) = client_endpoint(server, &path, port);
        Self {
            server: host,
            port: resolved_port,
            path: resolved_path,
            useragent: IXR_USER_AGENT.to_owned(),
            response: Value::Null,
            message: None,
            debug: false,
            timeout,
            headers: PhpArray::new(),
            error: Value::Bool(false),
            debug_output: Vec::new(),
        }
    }

    /// PHP4 constructor `IXR_Client::IXR_Client( $server, $path = false, $port = 80, $timeout = 15 )`.
    #[allow(non_snake_case)]
    pub fn IXR_Client(&mut self, server: &str, path: Value, port: Value, timeout: Value) {
        (self.server, self.port, self.path) = client_endpoint(server, &path, port);
        self.useragent = IXR_USER_AGENT.to_owned();
        self.timeout = timeout;
    }

    /// `IXR_Client::query( ...$args )`.
    pub fn query(&mut self, args: &[Value]) -> bool {
        let mut iter = args.iter();
        let method = iter.next().cloned().unwrap_or(Value::Null);
        let mut rest = PhpArray::new();
        for (i, arg) in iter.enumerate() {
            rest.insert(Key::Int(i as i64), arg.clone());
        }
        let Ok(req) = new_request(&method, &Value::Array(rest)) else {
            self.error = make_ixr_error(Value::Int(-32300), b"transport error - invalid request");
            return false;
        };
        let xml = match &req {
            Value::Object { properties, .. } => properties
                .get(&key("xml"))
                .map(Value::to_string_bytes)
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let length = xml.len() as i64;

        self.headers
            .insert(key("Host"), Value::String(self.server.as_bytes().to_vec()));
        self.headers.insert(key("Content-Type"), text("text/xml"));
        self.headers.insert(
            key("User-Agent"),
            Value::String(self.useragent.as_bytes().to_vec()),
        );
        self.headers
            .insert(key("Content-Length"), Value::Int(length));

        // Reject CRLF/NUL/whitespace injection in path, server, and headers, and enforce wordpress.org blocklist.
        if self.path.bytes().any(|b| b <= 0x20 || b == 0x7f)
            || self.server.bytes().any(|b| b <= 0x20 || b == 0x7f)
        {
            self.error = make_ixr_error(
                Value::Int(-32300),
                b"transport error - invalid request target",
            );
            return false;
        }
        let server_clean = self.server.trim_end_matches('.').to_ascii_lowercase();
        if server_clean == "wordpress.org"
            || server_clean.ends_with(".wordpress.org")
            || server_clean == "w.org"
            || server_clean.ends_with(".w.org")
        {
            self.error = make_ixr_error(
                Value::Int(-32300),
                b"transport error - blocked destination host",
            );
            return false;
        }
        let mut request = format!("POST {} HTTP/1.0\r\n", self.path).into_bytes();
        for (header, value) in self.headers.iter() {
            let h = match header {
                Key::Int(i) => i.to_string().into_bytes(),
                Key::String(s) => s.clone(),
            };
            let v = value.to_string_bytes();
            if h.iter().any(|&b| matches!(b, b'\r' | b'\n' | 0 | b':'))
                || v.iter().any(|&b| matches!(b, b'\r' | b'\n' | 0))
            {
                self.error =
                    make_ixr_error(Value::Int(-32300), b"transport error - invalid HTTP header");
                return false;
            }
            request.extend_from_slice(&h);
            request.extend_from_slice(b": ");
            request.extend_from_slice(&v);
            request.extend_from_slice(b"\r\n");
        }
        request.extend_from_slice(b"\r\n");
        request.extend_from_slice(&xml);

        if self.debug {
            self.debug_output
                .extend_from_slice(b"<pre class=\"ixr_request\">");
            self.debug_output
                .extend_from_slice(&htmlspecialchars(&request));
            self.debug_output.extend_from_slice(b"\n</pre>\n\n");
        }

        let port = u16::try_from(self.port.to_int()).unwrap_or(0);
        if self.server.is_empty() || port == 0 {
            self.error = make_ixr_error(
                Value::Int(-32300),
                b"transport error - could not open socket",
            );
            return false;
        }
        let addr_str = format!("{}:{port}", self.server);
        let timeout_secs = self.timeout.to_float();
        let stream = if self.timeout.to_bool() && timeout_secs > 0.0 {
            let dur = Duration::from_secs_f64(timeout_secs);
            addr_str
                .to_socket_addrs()
                .ok()
                .and_then(|mut addrs| addrs.next())
                .and_then(|addr| TcpStream::connect_timeout(&addr, dur).ok())
        } else {
            TcpStream::connect(&addr_str).ok()
        };
        let Some(mut stream) = stream else {
            self.error = make_ixr_error(
                Value::Int(-32300),
                b"transport error - could not open socket",
            );
            return false;
        };
        if self.timeout.to_bool() && timeout_secs > 0.0 {
            let dur = Duration::from_secs_f64(timeout_secs);
            let _ = stream.set_read_timeout(Some(dur));
            let _ = stream.set_write_timeout(Some(dur));
        }
        if stream.write_all(&request).is_err() {
            self.error = make_ixr_error(
                Value::Int(-32300),
                b"transport error - could not open socket",
            );
            return false;
        }

        const MAX_IXR_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
        let mut reader =
            std::io::Read::take(BufReader::new(stream), (MAX_IXR_RESPONSE_BYTES + 1) as u64);
        let mut contents: Vec<u8> = Vec::new();
        let mut debug_contents: Vec<u8> = Vec::new();
        let mut got_first_line = false;
        let mut getting_headers = true;
        let mut line: Vec<u8> = Vec::new();
        let mut total_read = 0usize;
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(n) => {
                    total_read = total_read.saturating_add(n);
                    if total_read > MAX_IXR_RESPONSE_BYTES {
                        self.error = make_ixr_error(
                            Value::Int(-32300),
                            b"transport error - response exceeded maximum size",
                        );
                        return false;
                    }
                    if !got_first_line {
                        if !line.windows(3).any(|w| w == b"200") {
                            self.error = make_ixr_error(
                                Value::Int(-32300),
                                b"transport error - HTTP status code was not 200",
                            );
                            return false;
                        }
                        got_first_line = true;
                    }
                    if crate::ixr::php_trim(&line).is_empty() {
                        getting_headers = false;
                    }
                    if !getting_headers {
                        contents.extend_from_slice(&line);
                    }
                    if self.debug {
                        debug_contents.extend_from_slice(&line);
                    }
                }
                Err(_) => break,
            }
        }
        if !got_first_line {
            self.error = make_ixr_error(
                Value::Int(-32300),
                b"transport error - HTTP status code was not 200",
            );
            return false;
        }
        if self.debug {
            self.debug_output
                .extend_from_slice(b"<pre class=\"ixr_response\">");
            self.debug_output
                .extend_from_slice(&htmlspecialchars(&debug_contents));
            self.debug_output.extend_from_slice(b"\n</pre>\n\n");
        }

        let mut msg = Message::new(&Value::String(contents));
        let parsed = msg.parse().unwrap_or(false);
        if !parsed {
            self.message = Some(msg);
            self.error = make_ixr_error(Value::Int(-32700), b"parse error. not well formed");
            return false;
        }
        if msg.message_type == text("fault") {
            let fc = msg.fault_code.clone();
            let fs = msg.fault_string.to_string_bytes();
            self.message = Some(msg);
            self.error = make_ixr_error(fc, &fs);
            return false;
        }
        self.message = Some(msg);
        true
    }

    /// `IXR_Client::getResponse()`.
    pub fn get_response(&self) -> Value {
        self.message
            .as_ref()
            .and_then(|m| m.params.get(&Key::Int(0)).cloned())
            .unwrap_or(Value::Null)
    }

    /// `IXR_Client::isError()`.
    pub fn is_error(&self) -> bool {
        matches!(self.error, Value::Object { .. })
    }

    /// `IXR_Client::getErrorCode()`.
    pub fn get_error_code(&self) -> Value {
        error_prop(&self.error, "code")
    }

    /// `IXR_Client::getErrorMessage()`.
    pub fn get_error_message(&self) -> Value {
        error_prop(&self.error, "message")
    }
}

/// `IXR_ClientMulticall` (`wp-includes/IXR/class-IXR-clientmulticall.php`).
#[derive(Debug, Clone)]
pub struct IxrClientMulticall {
    pub base: IxrClient,
    pub calls: Vec<Value>,
}

impl IxrClientMulticall {
    /// `IXR_ClientMulticall::__construct( $server, $path = false, $port = 80 )`.
    pub fn new(server: &str, path: Value, port: Value) -> Self {
        let mut base = IxrClient::new(server, path, port, Value::Int(15));
        base.useragent = IXR_MULTICALL_USER_AGENT.to_owned();
        Self {
            base,
            calls: Vec::new(),
        }
    }

    /// PHP4 constructor `IXR_ClientMulticall::IXR_ClientMulticall`.
    #[allow(non_snake_case)]
    pub fn IXR_ClientMulticall(&mut self, server: &str, path: Value, port: Value) {
        self.base.IXR_Client(server, path, port, Value::Int(15));
        self.base.useragent = IXR_MULTICALL_USER_AGENT.to_owned();
    }

    /// `IXR_ClientMulticall::addCall( ...$args )`.
    pub fn add_call(&mut self, args: &[Value]) {
        let mut iter = args.iter();
        let method_name = iter.next().cloned().unwrap_or(Value::Null);
        let mut params = PhpArray::new();
        for (i, arg) in iter.enumerate() {
            params.insert(Key::Int(i as i64), arg.clone());
        }
        let mut entry = PhpArray::new();
        entry.insert(key("methodName"), method_name);
        entry.insert(key("params"), Value::Array(params));
        self.calls.push(Value::Array(entry));
    }

    /// `IXR_ClientMulticall::query( ...$args )`.
    pub fn query(&mut self) -> bool {
        let mut calls_arr = PhpArray::new();
        for (i, call) in self.calls.iter().enumerate() {
            calls_arr.insert(Key::Int(i as i64), call.clone());
        }
        self.base
            .query(&[text("system.multicall"), Value::Array(calls_arr)])
    }
}

/// `WP_HTTP_IXR_Client` (`wp-includes/class-wp-http-ixr-client.php`).
#[derive(Debug, Clone)]
pub struct WpHttpIxrClient {
    pub scheme: String,
    pub server: String,
    pub port: Value,
    pub path: String,
    pub useragent: String,
    pub response: Value,
    pub message: Option<Message>,
    pub debug: bool,
    pub timeout: Value,
    pub headers: PhpArray,
    pub error: Value,
    /// Captured `echo` output when `debug` is true.
    pub debug_output: Vec<u8>,
}

impl WpHttpIxrClient {
    /// `WP_HTTP_IXR_Client::__construct( $server, $path = false, $port = false, $timeout = 15 )`.
    pub fn new(server: &str, path: Value, port: Value, timeout: Value) -> Self {
        let (scheme, host, resolved_port, resolved_path) = if is_falsy_path(&path) {
            let (scheme, host, url_port, url_path) = parse_server_url(server);
            (scheme, host, url_port.unwrap_or(port), url_path)
        } else {
            ("http".to_owned(), server.to_owned(), port, php_str(&path))
        };
        Self {
            scheme,
            server: host,
            port: resolved_port,
            path: resolved_path,
            useragent: IXR_USER_AGENT.to_owned(),
            response: Value::Null,
            message: None,
            debug: false,
            timeout,
            headers: PhpArray::new(),
            error: Value::Null,
            debug_output: Vec::new(),
        }
    }

    /// `WP_HTTP_IXR_Client::query( ...$args )`.
    pub fn query<C: HttpContext>(&mut self, ctx: &mut C, args: &[Value]) -> bool {
        let mut iter = args.iter();
        let method = iter.next().cloned().unwrap_or(Value::Null);
        let mut rest = PhpArray::new();
        for (i, arg) in iter.enumerate() {
            rest.insert(Key::Int(i as i64), arg.clone());
        }
        let Ok(req) = new_request(&method, &Value::Array(rest)) else {
            self.error = make_ixr_error(Value::Int(-32300), b"transport error: invalid request");
            return false;
        };
        let xml = match &req {
            Value::Object { properties, .. } => properties
                .get(&key("xml"))
                .map(Value::to_string_bytes)
                .unwrap_or_default(),
            _ => Vec::new(),
        };

        let port_str = if self.port.to_bool() {
            format!(":{}", php_str(&self.port))
        } else {
            String::new()
        };
        let url = format!("{}://{}{}{}", self.scheme, self.server, port_str, self.path);

        let mut hdrs = PhpArray::new();
        hdrs.insert(key("Content-Type"), text("text/xml"));
        for (h, v) in self.headers.iter() {
            hdrs.insert(h.clone(), v.clone());
        }
        let filtered_hdrs =
            apply_filters(ctx, "wp_http_ixr_client_headers", Value::Array(hdrs), &[]);

        let mut req_args = RequestArgs::default();
        if let Value::Array(map) = filtered_hdrs {
            for (h, v) in map.iter() {
                let name = match h {
                    Key::Int(i) => i.to_string(),
                    Key::String(s) => String::from_utf8_lossy(s).into_owned(),
                };
                req_args.headers.push((name, php_str(v)));
            }
        }
        req_args.user_agent = Some(self.useragent.clone());
        req_args.body = Some(xml.clone());
        if self.timeout != Value::Bool(false) {
            req_args.timeout = Some(self.timeout.to_float());
        }

        if self.debug {
            self.debug_output
                .extend_from_slice(b"<pre class=\"ixr_request\">");
            self.debug_output.extend_from_slice(&htmlspecialchars(&xml));
            self.debug_output.extend_from_slice(b"\n</pre>\n\n");
        }

        let response = match crate::wp_safe_remote_post(ctx, &url, req_args) {
            Ok(resp) => resp,
            Err(err) => {
                self.error = make_ixr_error(
                    Value::Int(-32300),
                    format!("transport error: {} {}", err.code, err.message).as_bytes(),
                );
                return false;
            }
        };

        let status = wp_remote_retrieve_response_code(&response);
        if status != 200 {
            self.error = make_ixr_error(
                Value::Int(-32301),
                format!("transport error - HTTP status code was not 200 ({status})").as_bytes(),
            );
            return false;
        }

        let body = wp_remote_retrieve_body(&response).to_vec();
        if self.debug {
            self.debug_output
                .extend_from_slice(b"<pre class=\"ixr_response\">");
            self.debug_output
                .extend_from_slice(&htmlspecialchars(&body));
            self.debug_output.extend_from_slice(b"\n</pre>\n\n");
        }

        let mut msg = Message::new(&Value::String(body));
        let parsed = msg.parse().unwrap_or(false);
        if !parsed {
            self.message = Some(msg);
            self.error = make_ixr_error(Value::Int(-32700), b"parse error. not well formed");
            return false;
        }
        if msg.message_type == text("fault") {
            let fc = msg.fault_code.clone();
            let fs = msg.fault_string.to_string_bytes();
            self.message = Some(msg);
            self.error = make_ixr_error(fc, &fs);
            return false;
        }
        self.message = Some(msg);
        true
    }

    /// Inherited `IXR_Client::getResponse()`.
    pub fn get_response(&self) -> Value {
        self.message
            .as_ref()
            .and_then(|m| m.params.get(&Key::Int(0)).cloned())
            .unwrap_or(Value::Null)
    }

    /// Inherited `IXR_Client::isError()`.
    pub fn is_error(&self) -> bool {
        matches!(self.error, Value::Object { .. })
    }

    /// Inherited `IXR_Client::getErrorCode()`.
    pub fn get_error_code(&self) -> Value {
        error_prop(&self.error, "code")
    }

    /// Inherited `IXR_Client::getErrorMessage()`.
    pub fn get_error_message(&self) -> Value {
        error_prop(&self.error, "message")
    }
}

/// `IXR_IntrospectionServer` (`wp-includes/IXR/class-IXR-introspectionserver.php`).
#[derive(Debug, Clone)]
pub struct IxrIntrospectionServer {
    pub callbacks: PhpArray,
    pub capabilities: PhpArray,
    pub signatures: PhpArray,
    pub help: PhpArray,
    pub message_method_name: String,
}

impl Default for IxrIntrospectionServer {
    fn default() -> Self {
        Self::new()
    }
}

impl IxrIntrospectionServer {
    /// `IXR_IntrospectionServer::__construct()`.
    pub fn new() -> Self {
        let mut s = Self {
            callbacks: PhpArray::new(),
            capabilities: PhpArray::new(),
            signatures: PhpArray::new(),
            help: PhpArray::new(),
            message_method_name: String::new(),
        };
        s.set_callbacks();
        s.set_capabilities();

        let mut intro = PhpArray::new();
        intro.insert(
            key("specUrl"),
            text("https://web.archive.org/web/20050404090342/http://xmlrpc.usefulinc.com/doc/reserved.html"),
        );
        intro.insert(key("specVersion"), Value::Int(1));
        s.capabilities
            .insert(key("introspection"), Value::Array(intro));

        s.add_callback(
            "system.methodSignature",
            text("this:methodSignature"),
            &["array", "string"],
            "Returns an array describing the return type and required parameters of a method",
        );
        s.add_callback(
            "system.getCapabilities",
            text("this:getCapabilities"),
            &["struct"],
            "Returns a struct describing the XML-RPC specifications supported by this server",
        );
        s.add_callback(
            "system.listMethods",
            text("this:listMethods"),
            &["array"],
            "Returns an array of available methods on this server",
        );
        s.add_callback(
            "system.methodHelp",
            text("this:methodHelp"),
            &["string", "string"],
            "Returns a documentation string for the specified method",
        );
        s
    }

    /// PHP4 constructor `IXR_IntrospectionServer::IXR_IntrospectionServer()`.
    #[allow(non_snake_case)]
    pub fn IXR_IntrospectionServer(&mut self) {
        *self = Self::new();
    }

    fn set_callbacks(&mut self) {
        self.callbacks
            .insert(key("system.getCapabilities"), text("this:getCapabilities"));
        self.callbacks
            .insert(key("system.listMethods"), text("this:listMethods"));
        self.callbacks
            .insert(key("system.multicall"), text("this:multiCall"));
    }

    fn set_capabilities(&mut self) {
        let mut xmlrpc = PhpArray::new();
        xmlrpc.insert(key("specUrl"), text("https://xmlrpc.com/spec.md"));
        xmlrpc.insert(key("specVersion"), Value::Int(1));

        let mut faults = PhpArray::new();
        faults.insert(
            key("specUrl"),
            text("https://web.archive.org/web/20240416231938/https://xmlrpc-epi.sourceforge.net/specs/rfc.fault_codes.php"),
        );
        faults.insert(key("specVersion"), Value::Int(20010516));

        let mut multicall = PhpArray::new();
        multicall.insert(
            key("specUrl"),
            text("https://web.archive.org/web/20060624230303/http://www.xmlrpc.com/discuss/msgReader$1208?mode=topic"),
        );
        multicall.insert(key("specVersion"), Value::Int(1));

        let mut caps = PhpArray::new();
        caps.insert(key("xmlrpc"), Value::Array(xmlrpc));
        caps.insert(key("faults_interop"), Value::Array(faults));
        caps.insert(key("system.multicall"), Value::Array(multicall));
        self.capabilities = caps;
    }

    /// `IXR_IntrospectionServer::addCallback( $method, $callback, $args, $help )`.
    pub fn add_callback(&mut self, method: &str, callback: Value, args: &[&str], help: &str) {
        let mut sig = PhpArray::new();
        for (i, t) in args.iter().enumerate() {
            sig.insert(Key::Int(i as i64), text(t));
        }
        self.callbacks.insert(key(method), callback);
        self.signatures.insert(key(method), Value::Array(sig));
        self.help.insert(key(method), text(help));
    }

    /// `IXR_Server::hasMethod( $method )`.
    pub fn has_method(&self, method: &str) -> bool {
        self.callbacks.get(&key(method)).is_some()
    }

    /// `IXR_Server::getCapabilities( $args )`.
    pub fn get_capabilities(&self) -> Value {
        Value::Array(self.capabilities.clone())
    }

    /// `IXR_Server::listMethods( $args )`.
    pub fn list_methods(&self) -> Value {
        let mut keys: Vec<Value> = self
            .callbacks
            .iter()
            .map(|(k, _)| match k {
                Key::Int(i) => text(&i.to_string()),
                Key::String(s) => Value::String(s.clone()),
            })
            .collect();
        keys.reverse();
        let mut out = PhpArray::new();
        for (i, k) in keys.into_iter().enumerate() {
            out.insert(Key::Int(i as i64), k);
        }
        Value::Array(out)
    }

    /// `IXR_IntrospectionServer::methodSignature( $method )`.
    pub fn method_signature(&self, method: &str, now_timestamp: i64) -> Value {
        if !self.has_method(method) {
            return make_ixr_error(
                Value::Int(-32601),
                format!("server error. requested method \"{method}\" not specified.").as_bytes(),
            );
        }
        let mut out = PhpArray::new();
        let mut idx = 0i64;
        if let Some(Value::Array(types)) = self.signatures.get(&key(method)) {
            for (_, t) in types.iter() {
                let sample = match t.to_string_bytes().as_slice() {
                    b"string" => Some(text("string")),
                    b"int" | b"i4" => Some(Value::Int(42)),
                    #[allow(clippy::approx_constant)]
                    b"double" => Some(Value::Float(3.1415)),
                    b"dateTime.iso8601" => new_date(&Value::Int(now_timestamp)).ok(),
                    b"boolean" => Some(Value::Bool(true)),
                    b"base64" => Some(new_base64(&text("base64"))),
                    b"array" => {
                        let mut a = PhpArray::new();
                        a.insert(Key::Int(0), text("array"));
                        Some(Value::Array(a))
                    }
                    b"struct" => {
                        let mut a = PhpArray::new();
                        a.insert(key("struct"), text("struct"));
                        Some(Value::Array(a))
                    }
                    _ => None,
                };
                if let Some(val) = sample {
                    out.insert(Key::Int(idx), val);
                    idx += 1;
                }
            }
        }
        Value::Array(out)
    }

    /// `IXR_IntrospectionServer::methodHelp( $method )`.
    pub fn method_help(&self, method: &str) -> Value {
        self.help.get(&key(method)).cloned().unwrap_or(Value::Null)
    }

    /// `IXR_IntrospectionServer::call( $methodname, $args )`, with optional user-callback
    /// resolver for registered non-`this:` callbacks.
    pub fn call<F>(&self, methodname: &str, args: Value, now_timestamp: i64, mut invoke: F) -> Value
    where
        F: FnMut(&Value, Value) -> Option<Value>,
    {
        let args_vec: Vec<Value> = match args {
            Value::Array(a) => a.iter().map(|(_, v)| v.clone()).collect(),
            other if other.to_bool() => vec![other],
            _ => Vec::new(),
        };

        if !self.has_method(methodname) {
            return make_ixr_error(
                Value::Int(-32601),
                format!(
                    "server error. requested method \"{}\" not specified.",
                    self.message_method_name
                )
                .as_bytes(),
            );
        }

        let callback = self
            .callbacks
            .get(&key(methodname))
            .cloned()
            .unwrap_or(Value::Null);
        let mut sig_types: Vec<Vec<u8>> = match self.signatures.get(&key(methodname)) {
            Some(Value::Array(sig)) => sig.iter().map(|(_, v)| v.to_string_bytes()).collect(),
            _ => Vec::new(),
        };
        // Shift off return type.
        if !sig_types.is_empty() {
            sig_types.remove(0);
        }

        if args_vec.len() != sig_types.len() {
            return make_ixr_error(
                Value::Int(-32602),
                b"server error. wrong number of method parameters",
            );
        }

        for (arg, expected_type) in args_vec.iter().zip(sig_types.iter()) {
            let ok = match expected_type.as_slice() {
                b"int" | b"i4" => matches!(arg, Value::Int(_)),
                b"base64" | b"string" => matches!(arg, Value::String(_)),
                b"boolean" => matches!(arg, Value::Bool(_)),
                b"float" | b"double" => matches!(arg, Value::Float(_)),
                b"date" | b"dateTime.iso8601" => {
                    matches!(arg, Value::Object { class, .. } if class == "IXR_Date")
                }
                _ => true,
            };
            if !ok {
                return make_ixr_error(
                    Value::Int(-32602),
                    b"server error. invalid method parameters",
                );
            }
        }

        // parent::call($methodname, $argsbackup): unwrap single-element array.
        let passed = if args_vec.len() == 1 {
            args_vec[0].clone()
        } else {
            let mut a = PhpArray::new();
            for (i, v) in args_vec.into_iter().enumerate() {
                a.insert(Key::Int(i as i64), v);
            }
            Value::Array(a)
        };

        if let Value::String(cb_bytes) = &callback
            && let Some(method_bytes) = cb_bytes.strip_prefix(b"this:")
        {
            let m = String::from_utf8_lossy(method_bytes);
            return match m.as_ref() {
                "getCapabilities" => self.get_capabilities(),
                "listMethods" => self.list_methods(),
                "methodSignature" => self.method_signature(&php_str(&passed), now_timestamp),
                "methodHelp" => self.method_help(&php_str(&passed)),
                other => make_ixr_error(
                    Value::Int(-32601),
                    format!("server error. requested class method \"{other}\" does not exist.")
                        .as_bytes(),
                ),
            };
        }

        if let Some(res) = invoke(&callback, passed) {
            return res;
        }
        let fn_name = php_str(&callback);
        make_ixr_error(
            Value::Int(-32601),
            format!("server error. requested function \"{fn_name}\" does not exist.").as_bytes(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_constructors_match_php_defaults() {
        let c = IxrClient::new(
            "http://example.com:8080/rpc?a=1",
            Value::Bool(false),
            Value::Int(80),
            Value::Int(15),
        );
        assert_eq!(c.server, "example.com");
        assert_eq!(c.port, Value::Int(8080));
        assert_eq!(c.path, "/rpc?a=1");
        assert_eq!(c.useragent, "The Incutio XML-RPC PHP Library");
        assert!(!c.is_error());

        let mut mc =
            IxrClientMulticall::new("http://example.com/rpc", Value::Bool(false), Value::Int(80));
        assert_eq!(
            mc.base.useragent,
            "The Incutio XML-RPC PHP Library (multicall client)"
        );
        mc.add_call(&[text("demo.sayHello")]);
        mc.add_call(&[text("demo.addTwoNumbers"), Value::Int(2), Value::Int(3)]);
        assert_eq!(mc.calls.len(), 2);

        let hc = WpHttpIxrClient::new(
            "https://example.com/rpc",
            Value::Bool(false),
            Value::Bool(false),
            Value::Int(15),
        );
        assert_eq!(hc.scheme, "https");
        assert_eq!(hc.server, "example.com");
        assert_eq!(hc.port, Value::Bool(false));
        assert_eq!(hc.path, "/rpc");
        assert_eq!(hc.error, Value::Null);
    }

    #[test]
    fn introspection_server_defaults_and_checks() {
        let mut s = IxrIntrospectionServer::new();
        assert!(s.has_method("system.methodSignature"));
        assert!(s.has_method("system.methodHelp"));
        assert_eq!(
            s.method_help("system.listMethods"),
            text("Returns an array of available methods on this server")
        );

        s.add_callback(
            "demo.add",
            text("my_add"),
            &["int", "int", "int"],
            "Adds two ints",
        );
        // Wrong count
        let err = s.call("demo.add", Value::Int(1), 0, |_, _| None);
        assert_eq!(error_prop(&err, "code"), Value::Int(-32602));
        // Wrong type
        let mut bad_args = PhpArray::new();
        bad_args.insert(Key::Int(0), text("1"));
        bad_args.insert(Key::Int(1), Value::Int(2));
        let err2 = s.call("demo.add", Value::Array(bad_args), 0, |_, _| None);
        assert_eq!(error_prop(&err2, "code"), Value::Int(-32602));
        // Good call
        let mut ok_args = PhpArray::new();
        ok_args.insert(Key::Int(0), Value::Int(10));
        ok_args.insert(Key::Int(1), Value::Int(32));
        let res = s.call("demo.add", Value::Array(ok_args), 0, |_, args| {
            if let Value::Array(a) = args {
                let x = a.get(&Key::Int(0)).map(Value::to_int).unwrap_or(0);
                let y = a.get(&Key::Int(1)).map(Value::to_int).unwrap_or(0);
                return Some(Value::Int(x + y));
            }
            None
        });
        assert_eq!(res, Value::Int(42));
    }
}
