//! `PHPMailer\PHPMailer\SMTP` (`wp-includes/PHPMailer/SMTP.php`).

use crate::oauth::OAuthTokenProvider;
use crate::phpmailer_lib::Thrown;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, Mac};
use md5::Md5;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;
use wprs_php::pcre;
use wprs_php::{Key, PhpArray, Value};

pub const LE: &[u8] = b"\r\n";
pub const DEFAULT_PORT: i64 = 25;
pub const DEFAULT_SECURE_PORT: i64 = 465;
pub const MAX_LINE_LENGTH: usize = 998;
pub const MAX_REPLY_LENGTH: usize = 512;
pub const DEBUG_OFF: i64 = 0;
pub const DEBUG_CLIENT: i64 = 1;
pub const DEBUG_SERVER: i64 = 2;
pub const DEBUG_CONNECTION: i64 = 3;
pub const DEBUG_LOWLEVEL: i64 = 4;

pub const XCLIENT_ALLOWED_ATTRIBUTES: &[&[u8]] = &[
    b"NAME",
    b"ADDR",
    b"PORT",
    b"PROTO",
    b"HELO",
    b"LOGIN",
    b"DESTADDR",
    b"DESTPORT",
];

/// `$smtp_transaction_id_patterns`
const TRANSACTION_ID_PATTERNS: &[&str] = &[
    r"/[\d]{3} OK id=(.*)/",
    r"/[\d]{3} 2\.0\.0 (.*) Message/",
    r"/[\d]{3} 2\.0\.0 Ok: queued as (.*)/",
    r"/[0-9]{3} 2\.[\d]\.0 (.*)@(?:.*) Queued mail for delivery/",
    r"/[\d]{3} Ok (.*)/",
    r"/[\d]{3} Ok: queued as (.*)/",
    r"/[\d]{3} 2\.0\.0 OK:([a-zA-Z\d]{48})/",
    r"/[\d]{3} Message Queued \((.*)\)/",
    r"/[\d]{3} Message queued as (.*)/",
    r"/[\d]{3} OK queued as (.*)/",
    r"/[\d]{3} 2\.0\.0 OK (.*) - gsmtp/",
];

/// An `SMTP` object's property state and optional TCP connection.
pub struct Smtp {
    pub do_debug: Value,
    pub debugoutput: Value,
    pub do_verp: Value,
    pub do_smtputf8: Value,
    pub timeout: Value,
    pub timelimit: Value,
    pub last_smtp_transaction_id: Value,
    pub error: Value,
    pub helo_rply: Value,
    pub server_caps: Value,
    pub last_reply: Value,
    /// Everything `edebug` echoed.
    pub output: Vec<u8>,
    conn: Option<BufReader<TcpStream>>,
    eof: bool,
}

impl Default for Smtp {
    fn default() -> Self {
        Self::new()
    }
}

fn s(text: &str) -> Value {
    Value::String(text.as_bytes().to_vec())
}

fn truthy(v: &Value) -> bool {
    v.to_bool()
}

fn php_trim(bytes: &[u8]) -> &[u8] {
    let is_ws = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
    let start = bytes.iter().position(|b| !is_ws(b)).unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !is_ws(b))
        .map_or(start, |i| i + 1);
    &bytes[start..end]
}

fn replace_all(subject: &[u8], search: &[u8], replace: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(subject.len());
    let mut i = 0;
    while i < subject.len() {
        if subject[i..].starts_with(search) {
            out.extend_from_slice(replace);
            i += search.len();
        } else {
            out.push(subject[i]);
            i += 1;
        }
    }
    out
}

impl Smtp {
    /// `new SMTP()`: the declared property defaults.
    pub fn new() -> Self {
        let mut error = PhpArray::new();
        for key in ["error", "detail", "smtp_code", "smtp_code_ex"] {
            error.insert(Key::String(key.as_bytes().to_vec()), s(""));
        }
        Self {
            do_debug: Value::Int(0),
            debugoutput: s("echo"),
            do_verp: Value::Bool(false),
            do_smtputf8: Value::Bool(false),
            timeout: Value::Int(300),
            timelimit: Value::Int(300),
            last_smtp_transaction_id: Value::Null,
            error: Value::Array(error),
            helo_rply: Value::Null,
            server_caps: Value::Null,
            last_reply: s(""),
            output: Vec::new(),
            conn: None,
            eof: false,
        }
    }

    pub fn set_debug_level(&mut self, level: Value) {
        self.do_debug = level;
    }

    pub fn get_debug_level(&self) -> Value {
        self.do_debug.clone()
    }

    pub fn set_debug_output(&mut self, method: Value) {
        self.debugoutput = method;
    }

    pub fn get_debug_output(&self) -> Value {
        self.debugoutput.clone()
    }

    pub fn set_verp(&mut self, enabled: Value) {
        self.do_verp = enabled;
    }

    pub fn get_verp(&self) -> Value {
        self.do_verp.clone()
    }

    pub fn set_smtputf8(&mut self, enabled: Value) {
        self.do_smtputf8 = enabled;
    }

    pub fn get_smtputf8(&self) -> Value {
        self.do_smtputf8.clone()
    }

    pub fn set_timeout(&mut self, timeout: Value) {
        self.timeout = timeout;
    }

    pub fn get_timeout(&self) -> Value {
        self.timeout.clone()
    }

    /// `setError($message, $detail, $smtp_code, $smtp_code_ex)`
    pub fn set_error(
        &mut self,
        message: Value,
        detail: Value,
        smtp_code: Value,
        smtp_code_ex: Value,
    ) {
        let mut error = PhpArray::new();
        error.insert(Key::String(b"error".to_vec()), message);
        error.insert(Key::String(b"detail".to_vec()), detail);
        error.insert(Key::String(b"smtp_code".to_vec()), smtp_code);
        error.insert(Key::String(b"smtp_code_ex".to_vec()), smtp_code_ex);
        self.error = Value::Array(error);
    }

    pub fn get_error(&self) -> Value {
        self.error.clone()
    }

    pub fn get_server_ext_list(&self) -> Value {
        self.server_caps.clone()
    }

    /// `getServerExt($name)`
    pub fn get_server_ext(&mut self, name: &Value) -> Value {
        let caps = match &self.server_caps {
            Value::Array(a) if truthy(&self.server_caps) => a.clone(),
            _ => {
                self.set_error(s("No HELO/EHLO was sent"), s(""), s(""), s(""));
                return Value::Null;
            }
        };
        let key = match name {
            Value::String(b) => Key::from_bytes(b.clone()),
            Value::Int(i) => Key::Int(*i),
            other => Key::from_bytes(other.to_string_bytes()),
        };
        match caps.get(&key) {
            Some(v) => v.clone(),
            None => {
                let ehlo = caps.get_bytes(b"EHLO");
                if matches!(name, Value::String(b) if b == b"HELO") {
                    return ehlo.cloned().unwrap_or(Value::Null);
                }
                if matches!(name, Value::String(b) if b == b"EHLO") || ehlo.is_some() {
                    return Value::Bool(false);
                }
                self.set_error(
                    s("HELO handshake was used; No information about server extensions available"),
                    s(""),
                    s(""),
                    s(""),
                );
                Value::Null
            }
        }
    }

    pub fn get_last_reply(&self) -> Value {
        self.last_reply.clone()
    }

    pub fn get_last_transaction_id(&self) -> Value {
        self.last_smtp_transaction_id.clone()
    }

    /// `recordLastTransactionID()`
    pub fn record_last_transaction_id(&mut self) -> Value {
        let reply = self.get_last_reply();
        let empty = match &reply {
            Value::String(b) => b.is_empty() || b == b"0",
            other => !truthy(other),
        };
        if empty {
            self.last_smtp_transaction_id = Value::Null;
        } else {
            self.last_smtp_transaction_id = Value::Bool(false);
            let reply = reply.to_string_bytes();
            for pattern in TRANSACTION_ID_PATTERNS {
                if let Ok(Some(groups)) = pcre::preg_match(pattern.as_bytes(), &reply)
                    && let Some(Some((start, end))) = groups.get(1)
                {
                    self.last_smtp_transaction_id =
                        Value::String(php_trim(&reply[*start..*end]).to_vec());
                    break;
                }
            }
        }
        self.last_smtp_transaction_id.clone()
    }

    /// `parseHelloFields($type)`
    pub fn parse_hello_fields(&mut self, kind: &Value) {
        let mut caps = PhpArray::new();
        let rply = self.helo_rply.to_string_bytes();
        for (n, line) in rply.split(|&b| b == b'\n').enumerate() {
            let rest = if line.len() > 4 { &line[4..] } else { &[][..] };
            let text = php_trim(rest);
            if text.is_empty() || text == b"0" {
                continue;
            }
            let mut fields: Vec<&[u8]> = text.split(|&b| b == b' ').collect();
            let (name, value): (Key, Value) = if n == 0 {
                let name = match kind {
                    Value::String(b) => Key::from_bytes(b.clone()),
                    Value::Int(i) => Key::Int(*i),
                    other => Key::from_bytes(other.to_string_bytes()),
                };
                (name, Value::String(fields[0].to_vec()))
            } else {
                let name_bytes = fields.remove(0);
                let value = match name_bytes {
                    b"SIZE" => {
                        if fields.is_empty() {
                            Value::Int(0)
                        } else {
                            Value::String(fields[0].to_vec())
                        }
                    }
                    b"AUTH" => {
                        let mut list = PhpArray::new();
                        for (i, f) in fields.iter().enumerate() {
                            list.insert(Key::Int(i as i64), Value::String(f.to_vec()));
                        }
                        Value::Array(list)
                    }
                    _ => Value::Bool(true),
                };
                (Key::from_bytes(name_bytes.to_vec()), value)
            };
            caps.insert(name, value);
        }
        self.server_caps = Value::Array(caps);
    }

    /// `hmac($data, $key)`: `hash_hmac('md5', ...)` as lowercase hex.
    pub fn hmac(data: &[u8], key: &[u8]) -> Vec<u8> {
        let mut mac = <Hmac<Md5> as Mac>::new_from_slice(key).expect("HMAC accepts any key length");
        mac.update(data);
        mac.finalize()
            .into_bytes()
            .iter()
            .flat_map(|b| format!("{b:02x}").into_bytes())
            .collect()
    }

    /// `iterateLines($s)` collected into a list.
    pub fn iterate_lines(s: &[u8]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut start = 0usize;
        let mut i = 0usize;
        while i < s.len() {
            let c = s[i];
            if c == b'\n' || c == b'\r' {
                out.push(s[start..i].to_vec());
                if c == b'\r' && i + 1 < s.len() && s[i + 1] == b'\n' {
                    i += 1;
                }
                start = i + 1;
            }
            i += 1;
        }
        out.push(s[start.min(s.len())..].to_vec());
        out
    }

    /// `errorHandler($errno, $errmsg, $errfile, $errline)`
    pub fn error_handler(
        &mut self,
        errno: &Value,
        errmsg: &Value,
        errfile: &Value,
        errline: &Value,
        now: i64,
    ) {
        let notice = "Connection failed.";
        self.set_error(
            s(notice),
            errmsg.clone(),
            Value::String(errno.to_string_bytes()),
            s(""),
        );
        let mut line = format!("{notice} Error #").into_bytes();
        line.extend_from_slice(&errno.to_string_bytes());
        line.extend_from_slice(b": ");
        line.extend_from_slice(&errmsg.to_string_bytes());
        line.extend_from_slice(b" [");
        line.extend_from_slice(&errfile.to_string_bytes());
        line.extend_from_slice(b" line ");
        line.extend_from_slice(&errline.to_string_bytes());
        line.push(b']');
        self.edebug(&line, DEBUG_CONNECTION, now);
    }

    /// `edebug($str, $level)` for the `echo` and `html` outputs (others write elsewhere).
    pub fn edebug(&mut self, text: &[u8], level: i64, now: i64) {
        if level > self.do_debug.to_int() {
            return;
        }
        let stamp = wprs_php::date::gmdate("Y-m-d H:i:s", now)
            .unwrap_or_default()
            .into_bytes();
        let html = matches!(&self.debugoutput, Value::String(b) if b == b"html");
        if html {
            let stripped: Vec<u8> = text
                .iter()
                .copied()
                .filter(|&b| b != b'\r' && b != b'\n')
                .collect();
            self.output.extend_from_slice(&stamp);
            self.output.push(b' ');
            self.output
                .extend_from_slice(&htmlentities_ascii(&stripped));
            self.output.extend_from_slice(b"<br>\n");
        } else if matches!(&self.debugoutput, Value::String(b) if b == b"error_log") {
            // error_log() goes to the PHP log, not to the output.
        } else {
            let normalized = replace_all(&replace_all(text, b"\r\n", b"\n"), b"\r", b"\n");
            let inner = replace_all(
                php_trim(&normalized),
                b"\n",
                b"\n                   \t                  ",
            );
            self.output.extend_from_slice(&stamp);
            self.output.push(b'\t');
            self.output.extend_from_slice(php_trim(&inner));
            self.output.push(b'\n');
        }
    }

    fn error_field_bytes(&self, field: &str) -> Vec<u8> {
        match &self.error {
            Value::Array(a) => a
                .get_bytes(field.as_bytes())
                .map(Value::to_string_bytes)
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// `connect($host, $port = null, $timeout = 30, $options = [])`
    pub fn connect(
        &mut self,
        host: &[u8],
        port: Option<i64>,
        timeout: i64,
        options_export: Option<&[u8]>,
        now: i64,
    ) -> bool {
        self.set_error(s(""), s(""), s(""), s(""));
        if self.connected(now) {
            self.set_error(s("Already connected to a server"), s(""), s(""), s(""));
            return false;
        }
        let port = match port {
            Some(p) if p != 0 => p,
            _ => DEFAULT_PORT,
        };
        let opts = options_export.unwrap_or(b"array()");
        let mut msg = b"Connection: opening to ".to_vec();
        msg.extend_from_slice(host);
        msg.extend_from_slice(format!(":{port}, timeout={timeout}, options=").as_bytes());
        msg.extend_from_slice(opts);
        self.edebug(&msg, DEBUG_CONNECTION, now);

        if !self.get_smtp_connection(host, port, timeout, now) {
            return false;
        }
        self.edebug(b"Connection: opened", DEBUG_CONNECTION, now);

        let reply = self.get_lines(now);
        self.last_reply = Value::String(reply.clone());
        let mut srv = b"SERVER -> CLIENT: ".to_vec();
        srv.extend_from_slice(&reply);
        self.edebug(&srv, DEBUG_SERVER, now);

        let code = parse_leading_int(&reply[..reply.len().min(3)]);
        if code == 220 {
            return true;
        }
        if code == 554 {
            self.quit(true, now);
        }
        self.edebug(b"Connection: closing due to error", DEBUG_CONNECTION, now);
        self.close(now);
        false
    }

    /// `getSMTPConnection($host, $port = null, $timeout = 30, $options = [])`
    pub fn get_smtp_connection(&mut self, host: &[u8], port: i64, timeout: i64, now: i64) -> bool {
        let host_str = String::from_utf8_lossy(host);
        let addr_str = format!("{host_str}:{port}");
        let timeout_secs = timeout.max(1) as u64;
        let connect_res = addr_str
            .to_socket_addrs()
            .and_then(|mut addrs| {
                addrs.next().ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::AddrNotAvailable, "no address")
                })
            })
            .and_then(|addr| TcpStream::connect_timeout(&addr, Duration::from_secs(timeout_secs)));

        match connect_res {
            Ok(stream) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(timeout_secs)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(timeout_secs)));
                self.conn = Some(BufReader::new(stream));
                self.eof = false;
                true
            }
            Err(err) => {
                let errno = err.raw_os_error().unwrap_or(0);
                let errstr = err.to_string();
                self.set_error(
                    s("Failed to connect to server"),
                    s(""),
                    s(&errno.to_string()),
                    s(&errstr),
                );
                let mut dbg = b"SMTP ERROR: ".to_vec();
                dbg.extend_from_slice(&self.error_field_bytes("error"));
                dbg.extend_from_slice(format!(": {errstr} ({errno})").as_bytes());
                self.edebug(&dbg, DEBUG_CLIENT, now);
                false
            }
        }
    }

    /// `startTLS()`
    pub fn start_tls(&mut self, now: i64) -> bool {
        if !self.send_command(b"STARTTLS", b"STARTTLS", &[220], now) {
            return false;
        }
        // Without a TLS server on the peer, TLS negotiation fails.
        false
    }

    /// `authenticate($username, $password, $authtype = null, $OAuth = null)`
    pub fn authenticate(
        &mut self,
        username: &[u8],
        password: &[u8],
        authtype: Option<&[u8]>,
        oauth: Option<&mut dyn OAuthTokenProvider>,
        now: i64,
    ) -> Result<bool, Thrown> {
        let caps = match &self.server_caps {
            Value::Array(a) if truthy(&self.server_caps) => a.clone(),
            _ => {
                self.set_error(
                    s("Authentication is not allowed before HELO/EHLO"),
                    s(""),
                    s(""),
                    s(""),
                );
                return Ok(false);
            }
        };

        let mut chosen: Option<Vec<u8>> = authtype.map(|b| b.to_vec());
        if caps.get_bytes(b"EHLO").is_some() {
            let Some(Value::Array(auth_list)) = caps.get_bytes(b"AUTH") else {
                self.set_error(
                    s("Authentication is not allowed at this stage"),
                    s(""),
                    s(""),
                    s(""),
                );
                return Ok(false);
            };
            let auth_methods: Vec<Vec<u8>> =
                auth_list.iter().map(|(_, v)| v.to_string_bytes()).collect();
            let req_label = match &chosen {
                Some(b) if !b.is_empty() && b != b"0" => b.as_slice(),
                _ => b"UNSPECIFIED",
            };
            let mut m1 = b"Auth method requested: ".to_vec();
            m1.extend_from_slice(req_label);
            self.edebug(&m1, DEBUG_LOWLEVEL, now);

            let mut m2 = b"Auth methods available on the server: ".to_vec();
            for (i, m) in auth_methods.iter().enumerate() {
                if i > 0 {
                    m2.push(b',');
                }
                m2.extend_from_slice(m);
            }
            self.edebug(&m2, DEBUG_LOWLEVEL, now);

            if let Some(ref req) = chosen
                && !auth_methods.iter().any(|m| m == req)
            {
                let mut m3 = b"Requested auth method not available: ".to_vec();
                m3.extend_from_slice(req);
                self.edebug(&m3, DEBUG_LOWLEVEL, now);
                chosen = None;
            }

            if chosen.as_ref().is_none_or(|b| b.is_empty() || b == b"0") {
                chosen = None;
                for method in [
                    &b"CRAM-MD5"[..],
                    &b"LOGIN"[..],
                    &b"PLAIN"[..],
                    &b"XOAUTH2"[..],
                ] {
                    if auth_methods.iter().any(|m| m.as_slice() == method) {
                        chosen = Some(method.to_vec());
                        break;
                    }
                }
                if chosen.is_none() {
                    self.set_error(
                        s("No supported authentication methods found"),
                        s(""),
                        s(""),
                        s(""),
                    );
                    return Ok(false);
                }
                if let Some(ref sel) = chosen {
                    let mut m4 = b"Auth method selected: ".to_vec();
                    m4.extend_from_slice(sel);
                    self.edebug(&m4, DEBUG_LOWLEVEL, now);
                }
            }

            if let Some(ref sel) = chosen
                && !auth_methods.iter().any(|m| m == sel)
            {
                let sel_s = String::from_utf8_lossy(sel);
                self.set_error(
                    s(&format!(
                        "The requested authentication method \"{sel_s}\" is not supported by the server"
                    )),
                    s(""),
                    s(""),
                    s(""),
                );
                return Ok(false);
            }
        } else if chosen.as_ref().is_none_or(|b| b.is_empty() || b == b"0") {
            chosen = Some(b"LOGIN".to_vec());
        }

        let authtype_bytes = chosen.unwrap_or_default();
        match authtype_bytes.as_slice() {
            b"PLAIN" => {
                if !self.send_command(b"AUTH", b"AUTH PLAIN", &[334], now) {
                    return Ok(false);
                }
                let mut raw = Vec::with_capacity(2 + username.len() + password.len());
                raw.push(0);
                raw.extend_from_slice(username);
                raw.push(0);
                raw.extend_from_slice(password);
                let enc = STANDARD.encode(&raw);
                if !self.send_command(b"User & Password", enc.as_bytes(), &[235], now) {
                    return Ok(false);
                }
            }
            b"LOGIN" => {
                if !self.send_command(b"AUTH", b"AUTH LOGIN", &[334], now) {
                    return Ok(false);
                }
                let enc_u = STANDARD.encode(username);
                if !self.send_command(b"Username", enc_u.as_bytes(), &[334], now) {
                    return Ok(false);
                }
                let enc_p = STANDARD.encode(password);
                if !self.send_command(b"Password", enc_p.as_bytes(), &[235], now) {
                    return Ok(false);
                }
            }
            b"CRAM-MD5" => {
                if !self.send_command(b"AUTH CRAM-MD5", b"AUTH CRAM-MD5", &[334], now) {
                    return Ok(false);
                }
                let reply = self.last_reply.to_string_bytes();
                let b64 = if reply.len() > 4 {
                    &reply[4..]
                } else {
                    &[][..]
                };
                let cleaned: Vec<u8> = b64
                    .iter()
                    .copied()
                    .filter(|b| !b.is_ascii_whitespace())
                    .collect();
                let challenge = STANDARD.decode(&cleaned).unwrap_or_default();
                let mut resp = username.to_vec();
                resp.push(b' ');
                resp.extend_from_slice(&Self::hmac(&challenge, password));
                let enc = STANDARD.encode(&resp);
                return Ok(self.send_command(b"Username", enc.as_bytes(), &[235], now));
            }
            b"XOAUTH2" => {
                let Some(provider) = oauth else {
                    return Ok(false);
                };
                let token = match provider.get_oauth64() {
                    Ok(t) => t,
                    Err(_) => {
                        return Err(Thrown {
                            class: "PHPMailer\\PHPMailer\\Exception",
                            message: "SMTP authentication error".into(),
                        });
                    }
                };
                if token.is_empty() {
                    if !self.send_command(b"AUTH", b"AUTH XOAUTH2 =", &[235], now) {
                        return Ok(false);
                    }
                } else if token.len() <= 497 {
                    let mut cmd = b"AUTH XOAUTH2 ".to_vec();
                    cmd.extend_from_slice(&token);
                    if !self.send_command(b"AUTH", &cmd, &[235], now) {
                        return Ok(false);
                    }
                } else {
                    if !self.send_command(b"AUTH", b"AUTH XOAUTH2", &[334], now) {
                        return Ok(false);
                    }
                    if !self.send_command(b"OAuth TOKEN", &token, &[235, 334], now) {
                        return Ok(false);
                    }
                    let lr = self.last_reply.to_string_bytes();
                    if lr.starts_with(b"334") && self.send_command(b"AUTH End", b"", &[235], now) {
                        return Ok(false);
                    }
                }
            }
            other => {
                let name_s = String::from_utf8_lossy(other);
                self.set_error(
                    s(&format!(
                        "Authentication method \"{name_s}\" is not supported"
                    )),
                    s(""),
                    s(""),
                    s(""),
                );
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// `connected()`
    pub fn connected(&mut self, now: i64) -> bool {
        if self.conn.is_some() {
            if self.eof {
                self.edebug(
                    b"SMTP NOTICE: EOF caught while checking if connected",
                    DEBUG_CLIENT,
                    now,
                );
                self.close(now);
                return false;
            }
            return true;
        }
        false
    }

    /// `close()`
    pub fn close(&mut self, now: i64) {
        self.server_caps = Value::Null;
        self.helo_rply = Value::Null;
        if self.conn.take().is_some() {
            self.eof = false;
            self.edebug(b"Connection: closed", DEBUG_CONNECTION, now);
        }
    }

    /// `data($msg_data)`
    pub fn data(&mut self, msg_data: &[u8], now: i64) -> bool {
        if !self.send_command(b"DATA", b"DATA", &[354], now) {
            return false;
        }
        let lines = Self::iterate_lines(msg_data);
        let first_line = lines.first().map(Vec::as_slice).unwrap_or(b"");
        let field = match first_line.iter().position(|&b| b == b':') {
            Some(pos) => &first_line[..pos],
            None => b"",
        };
        let mut in_headers = !field.is_empty() && field != b"0" && !field.contains(&b' ');

        for mut line in lines {
            let mut lines_out: Vec<Vec<u8>> = Vec::new();
            if in_headers && line.is_empty() {
                in_headers = false;
            }
            while line.len() > MAX_LINE_LENGTH {
                let pos = line[..MAX_LINE_LENGTH].iter().rposition(|&b| b == b' ');
                match pos {
                    None | Some(0) => {
                        let cut = MAX_LINE_LENGTH - 1;
                        lines_out.push(line[..cut].to_vec());
                        line = line[cut..].to_vec();
                    }
                    Some(p) => {
                        lines_out.push(line[..p].to_vec());
                        line = line[p + 1..].to_vec();
                    }
                }
                if in_headers {
                    let mut cont = Vec::with_capacity(1 + line.len());
                    cont.push(b'\t');
                    cont.extend_from_slice(&line);
                    line = cont;
                }
            }
            lines_out.push(line);

            for mut line_out in lines_out {
                if !line_out.is_empty() && line_out[0] == b'.' {
                    line_out.insert(0, b'.');
                }
                line_out.extend_from_slice(LE);
                self.client_send(&line_out, b"DATA", now);
            }
        }

        let save_timelimit = self.timelimit.clone();
        self.timelimit = Value::Int(self.timelimit.to_int().wrapping_mul(2));
        let result = self.send_command(b"DATA END", b".", &[250], now);
        self.record_last_transaction_id();
        self.timelimit = save_timelimit;
        result
    }

    /// `hello($host = '')`
    pub fn hello(&mut self, host: &[u8], now: i64) -> bool {
        if self.send_hello(b"EHLO", host, now) {
            return true;
        }
        let rply = self.helo_rply.to_string_bytes();
        if rply.len() >= 3 && &rply[..3] == b"421" {
            return false;
        }
        self.send_hello(b"HELO", host, now)
    }

    /// `sendHello($hello, $host)`
    pub fn send_hello(&mut self, hello: &[u8], host: &[u8], now: i64) -> bool {
        let mut cmd = Vec::with_capacity(hello.len() + 1 + host.len());
        cmd.extend_from_slice(hello);
        cmd.push(b' ');
        cmd.extend_from_slice(host);
        let noerror = self.send_command(hello, &cmd, &[250], now);
        self.helo_rply = self.last_reply.clone();
        if noerror {
            self.parse_hello_fields(&Value::String(hello.to_vec()));
        } else {
            self.server_caps = Value::Null;
        }
        noerror
    }

    /// `mail($from)`
    pub fn mail(&mut self, from: &[u8], now: i64) -> bool {
        let mut cmd = b"MAIL FROM:<".to_vec();
        cmd.extend_from_slice(from);
        cmd.push(b'>');
        if truthy(&self.do_smtputf8) {
            cmd.extend_from_slice(b" SMTPUTF8");
        }
        if truthy(&self.do_verp) {
            cmd.extend_from_slice(b" XVERP");
        }
        self.send_command(b"MAIL FROM", &cmd, &[250], now)
    }

    /// `quit($close_on_error = true)`
    pub fn quit(&mut self, close_on_error: bool, now: i64) -> bool {
        let noerror = self.send_command(b"QUIT", b"QUIT", &[221], now);
        let err = self.error.clone();
        if noerror || close_on_error {
            self.close(now);
            self.error = err;
        }
        noerror
    }

    /// `recipient($address, $dsn = '')`
    pub fn recipient(&mut self, address: &[u8], dsn: &[u8], now: i64) -> bool {
        let mut rcpt = b"RCPT TO:<".to_vec();
        rcpt.extend_from_slice(address);
        rcpt.push(b'>');
        if !dsn.is_empty() && dsn != b"0" {
            let upper: Vec<u8> = dsn.iter().map(u8::to_ascii_uppercase).collect();
            let mut notify: Vec<&[u8]> = Vec::new();
            if upper.windows(5).any(|w| w == b"NEVER") {
                notify.push(b"NEVER");
            } else {
                for tok in [&b"SUCCESS"[..], &b"FAILURE"[..], &b"DELAY"[..]] {
                    if upper.windows(tok.len()).any(|w| w == tok) {
                        notify.push(tok);
                    }
                }
            }
            rcpt.extend_from_slice(b" NOTIFY=");
            for (i, n) in notify.iter().enumerate() {
                if i > 0 {
                    rcpt.push(b',');
                }
                rcpt.extend_from_slice(n);
            }
        }
        self.send_command(b"RCPT TO", &rcpt, &[250, 251], now)
    }

    /// `xclient(array $vars)`
    pub fn xclient(&mut self, vars: &PhpArray, now: i64) -> bool {
        let mut opts = Vec::new();
        for (k, v) in vars.iter() {
            let kb = match k {
                Key::String(b) => b.clone(),
                Key::Int(i) => i.to_string().into_bytes(),
            };
            if XCLIENT_ALLOWED_ATTRIBUTES.contains(&kb.as_slice()) {
                opts.push(b' ');
                opts.extend_from_slice(&kb);
                opts.push(b'=');
                opts.extend_from_slice(&v.to_string_bytes());
            }
        }
        if opts.is_empty() {
            return true;
        }
        let mut cmd = b"XCLIENT".to_vec();
        cmd.extend_from_slice(&opts);
        self.send_command(b"XCLIENT", &cmd, &[250], now)
    }

    /// `reset()`
    pub fn reset(&mut self, now: i64) -> bool {
        self.send_command(b"RSET", b"RSET", &[250], now)
    }

    /// `sendCommand($command, $commandstring, $expect)`
    pub fn send_command(
        &mut self,
        command: &[u8],
        commandstring: &[u8],
        expect: &[i64],
        now: i64,
    ) -> bool {
        if !self.connected(now) {
            let mut msg = b"Called ".to_vec();
            msg.extend_from_slice(command);
            msg.extend_from_slice(b" without being connected");
            self.set_error(Value::String(msg), s(""), s(""), s(""));
            return false;
        }
        if commandstring.contains(&b'\n') || commandstring.contains(&b'\r') {
            let mut msg = b"Command '".to_vec();
            msg.extend_from_slice(command);
            msg.extend_from_slice(b"' contained line breaks");
            self.set_error(Value::String(msg), s(""), s(""), s(""));
            return false;
        }
        let mut wire = Vec::with_capacity(commandstring.len() + 2);
        wire.extend_from_slice(commandstring);
        wire.extend_from_slice(LE);
        self.client_send(&wire, command, now);

        let reply = self.get_lines(now);
        self.last_reply = Value::String(reply.clone());

        let (code, code_ex, detail) = if let Ok(Some(groups)) =
            pcre::preg_match(br"/^([\d]{3})[ -](?:([\d]\.[\d]\.[\d]{1,2}) )?/", &reply)
        {
            let code = groups
                .get(1)
                .and_then(|g| *g)
                .map(|(a, b)| parse_leading_int(&reply[a..b]))
                .unwrap_or(0);
            let code_ex_bytes = groups
                .get(2)
                .and_then(|g| *g)
                .map(|(a, b)| reply[a..b].to_vec());
            let code_ex = match &code_ex_bytes {
                Some(b) => Value::String(b.clone()),
                None => Value::Null,
            };
            let pat = match &code_ex_bytes {
                Some(ex) => {
                    let ex_esc = String::from_utf8_lossy(ex).replace('.', "\\.");
                    format!("/{code}[ -]{ex_esc} /m")
                }
                None => format!("/{code}[ -]/m"),
            };
            let detail = pcre::preg_replace(pat.as_bytes(), b"", &reply, None)
                .map(|(out, _)| out)
                .unwrap_or_else(|_| reply.clone());
            (code, code_ex, detail)
        } else {
            let code = parse_leading_int(&reply[..reply.len().min(3)]);
            let detail = if reply.len() > 4 {
                reply[4..].to_vec()
            } else {
                Vec::new()
            };
            (code, Value::Null, detail)
        };

        let mut srv = b"SERVER -> CLIENT: ".to_vec();
        srv.extend_from_slice(&reply);
        self.edebug(&srv, DEBUG_SERVER, now);

        if !expect.contains(&code) {
            let mut err_msg = command.to_vec();
            err_msg.extend_from_slice(b" command failed");
            self.set_error(
                Value::String(err_msg),
                Value::String(detail),
                Value::Int(code),
                code_ex,
            );
            let mut dbg = b"SMTP ERROR: ".to_vec();
            dbg.extend_from_slice(&self.error_field_bytes("error"));
            dbg.extend_from_slice(b": ");
            dbg.extend_from_slice(&reply);
            self.edebug(&dbg, DEBUG_CLIENT, now);
            return false;
        }

        if command != b"RSET" {
            self.set_error(s(""), s(""), s(""), s(""));
        }
        true
    }

    /// `sendAndMail($from)`
    pub fn send_and_mail(&mut self, from: &[u8], now: i64) -> bool {
        let mut cmd = b"SAML FROM:".to_vec();
        cmd.extend_from_slice(from);
        self.send_command(b"SAML", &cmd, &[250], now)
    }

    /// `verify($name)`
    pub fn verify(&mut self, name: &[u8], now: i64) -> bool {
        let mut cmd = b"VRFY ".to_vec();
        cmd.extend_from_slice(name);
        self.send_command(b"VRFY", &cmd, &[250, 251], now)
    }

    /// `noop()`
    pub fn noop(&mut self, now: i64) -> bool {
        self.send_command(b"NOOP", b"NOOP", &[250], now)
    }

    /// `turn()`
    pub fn turn(&mut self, now: i64) -> bool {
        self.set_error(
            s("The SMTP TURN command is not implemented"),
            s(""),
            s(""),
            s(""),
        );
        let mut dbg = b"SMTP NOTICE: ".to_vec();
        dbg.extend_from_slice(&self.error_field_bytes("error"));
        self.edebug(&dbg, DEBUG_CLIENT, now);
        false
    }

    /// `client_send($data, $command = '')`
    pub fn client_send(&mut self, data: &[u8], command: &[u8], now: i64) -> Value {
        let is_secret_cmd = matches!(
            command,
            b"User & Password" | b"Username" | b"Password" | b"OAuth TOKEN"
        ) || (command == b"AUTH"
            && data.len() >= 12
            && data[..12].eq_ignore_ascii_case(b"AUTH XOAUTH2"));
        if self.do_debug.to_int() < DEBUG_LOWLEVEL && is_secret_cmd {
            self.edebug(b"CLIENT -> SERVER: [credentials hidden]", DEBUG_CLIENT, now);
        } else {
            let mut dbg = b"CLIENT -> SERVER: ".to_vec();
            dbg.extend_from_slice(data);
            self.edebug(&dbg, DEBUG_CLIENT, now);
        }
        let Some(reader) = self.conn.as_mut() else {
            return Value::Bool(false);
        };
        match reader.get_mut().write(data) {
            Ok(n) => Value::Int(n as i64),
            Err(_) => Value::Bool(false),
        }
    }

    /// `get_lines()`
    pub fn get_lines(&mut self, now: i64) -> Vec<u8> {
        if self.conn.is_none() {
            return Vec::new();
        }
        let timeout_secs = self.timeout.to_int().max(1) as u64;
        if let Some(reader) = self.conn.as_mut() {
            let _ = reader
                .get_mut()
                .set_read_timeout(Some(Duration::from_secs(timeout_secs)));
        }
        let mut data = Vec::new();
        loop {
            if self.eof {
                break;
            }
            let Some(reader) = self.conn.as_mut() else {
                break;
            };
            let mut line = Vec::new();
            let max_bytes = MAX_REPLY_LENGTH - 1;
            let mut hit_eof = false;
            while line.len() < max_bytes {
                let buf = match reader.fill_buf() {
                    Ok(&[]) | Err(_) => {
                        hit_eof = true;
                        break;
                    }
                    Ok(b) => b,
                };
                let take = (max_bytes - line.len()).min(buf.len());
                if let Some(nl) = buf[..take].iter().position(|&b| b == b'\n') {
                    line.extend_from_slice(&buf[..=nl]);
                    reader.consume(nl + 1);
                    break;
                }
                line.extend_from_slice(&buf[..take]);
                reader.consume(take);
            }
            if hit_eof {
                self.eof = true;
            }
            let mut dbg = b"SMTP INBOUND: \"".to_vec();
            dbg.extend_from_slice(php_trim(&line));
            dbg.push(b'"');
            self.edebug(&dbg, DEBUG_LOWLEVEL, now);
            data.extend_from_slice(&line);
            if line.len() <= 3 || matches!(line[3], b' ' | b'\r' | b'\n') {
                break;
            }
        }
        data
    }
}

fn parse_leading_int(bytes: &[u8]) -> i64 {
    let s = std::str::from_utf8(bytes).unwrap_or("");
    let trimmed = s.trim_start();
    let mut end = 0;
    for (i, ch) in trimmed.char_indices() {
        if (i == 0 && (ch == '+' || ch == '-')) || ch.is_ascii_digit() {
            end = i + ch.len_utf8();
        } else {
            break;
        }
    }
    trimmed[..end].parse::<i64>().unwrap_or(0)
}

/// `htmlentities($s, ENT_QUOTES, 'UTF-8')` for ASCII input.
fn htmlentities_ascii(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    for &b in s {
        match b {
            b'&' => out.extend_from_slice(b"&amp;"),
            b'<' => out.extend_from_slice(b"&lt;"),
            b'>' => out.extend_from_slice(b"&gt;"),
            b'"' => out.extend_from_slice(b"&quot;"),
            b'\'' => out.extend_from_slice(b"&#039;"),
            _ => out.push(b),
        }
    }
    out
}
