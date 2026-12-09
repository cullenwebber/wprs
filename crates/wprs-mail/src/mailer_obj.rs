//! The PHPMailer 7.1.1 object (wp-includes/PHPMailer/PHPMailer.php): its
//! properties as an ordered bag and the methods that change them without any
//! I/O: address lists, the From address, custom headers, attachment records,
//! languages, errors, and the message type.
//!
//! The properties keep the declaration order of the class so a dump of the bag
//! compares with `get_object_vars()` of the pinned object. The static
//! properties (`$validator`, `$language`) live beside the bag, one set per
//! object. Weak typing is kept: arguments are PHP values and reach the
//! builtins the way the pinned code passes them. `addAttachment` reads the
//! file system (`is_file`, `is_readable`) like the pinned code.
use crate::mailer_tables::{
    LANG_EN, PATTERN_EAI, PATTERN_FILTER_EMAIL, PATTERN_HTML5, PATTERN_PCRE8,
};
use crate::phpmailer::php_trim;
use crate::phpmailer_lib::{self as lib, Thrown};
use wprs_php::{Key, PhpArray, Value, pcre};

type R<T> = Result<T, Thrown>;

pub(crate) const EXCEPTION: &str = "PHPMailer\\PHPMailer\\Exception";
const LE: &[u8] = b"\r\n";

/// A default value in the property table.
enum D {
    S(&'static str),
    I(i64),
    B(bool),
    N,
    A,
}

/// Instance properties in declaration order, with their defaults.
const PROPS: [(&str, D); 75] = [
    ("Priority", D::N),
    ("CharSet", D::S("iso-8859-1")),
    ("ContentType", D::S("text/plain")),
    ("Encoding", D::S("8bit")),
    ("ErrorInfo", D::S("")),
    ("From", D::S("")),
    ("FromName", D::S("")),
    ("Sender", D::S("")),
    ("Subject", D::S("")),
    ("Body", D::S("")),
    ("AltBody", D::S("")),
    ("Ical", D::S("")),
    ("MIMEBody", D::S("")),
    ("MIMEHeader", D::S("")),
    ("mailHeader", D::S("")),
    ("WordWrap", D::I(0)),
    ("Mailer", D::S("mail")),
    ("Sendmail", D::S("/usr/sbin/sendmail")),
    ("UseSendmailOptions", D::B(true)),
    ("ConfirmReadingTo", D::S("")),
    ("Hostname", D::S("")),
    ("MessageID", D::S("")),
    ("MessageDate", D::S("")),
    ("Host", D::S("localhost")),
    ("Port", D::I(25)),
    ("Helo", D::S("")),
    ("SMTPSecure", D::S("")),
    ("SMTPAutoTLS", D::B(true)),
    ("SMTPAuth", D::B(false)),
    ("SMTPOptions", D::A),
    ("Username", D::S("")),
    ("Password", D::S("")),
    ("AuthType", D::S("")),
    ("SMTPXClient", D::A),
    ("oauth", D::N),
    ("Timeout", D::I(300)),
    ("dsn", D::S("")),
    ("SMTPDebug", D::I(0)),
    ("Debugoutput", D::S("echo")),
    ("SMTPKeepAlive", D::B(false)),
    ("SingleTo", D::B(false)),
    ("SingleToArray", D::A),
    ("do_verp", D::B(false)),
    ("AllowEmpty", D::B(false)),
    ("DKIM_selector", D::S("")),
    ("DKIM_identity", D::S("")),
    ("DKIM_passphrase", D::S("")),
    ("DKIM_domain", D::S("")),
    ("DKIM_copyHeaderFields", D::B(true)),
    ("DKIM_extraHeaders", D::A),
    ("DKIM_private", D::S("")),
    ("DKIM_private_string", D::S("")),
    ("action_function", D::S("")),
    ("XMailer", D::S("")),
    ("smtp", D::N),
    ("to", D::A),
    ("cc", D::A),
    ("bcc", D::A),
    ("ReplyTo", D::A),
    ("all_recipients", D::A),
    ("RecipientsQueue", D::A),
    ("ReplyToQueue", D::A),
    ("UseSMTPUTF8", D::B(false)),
    ("attachment", D::A),
    ("CustomHeader", D::A),
    ("lastMessageID", D::S("")),
    ("message_type", D::S("")),
    ("boundary", D::A),
    ("error_count", D::I(0)),
    ("sign_cert_file", D::S("")),
    ("sign_key_file", D::S("")),
    ("sign_extracerts_file", D::S("")),
    ("sign_key_pass", D::S("")),
    ("exceptions", D::B(false)),
    ("uniqueid", D::S("")),
];

pub(crate) fn key(name: &str) -> Key {
    Key::String(name.as_bytes().to_vec())
}

pub(crate) fn s(bytes: &[u8]) -> Value {
    Value::String(bytes.to_vec())
}

pub(crate) fn exception(message: impl Into<Vec<u8>>) -> Thrown {
    Thrown {
        class: EXCEPTION,
        message: String::from_utf8_lossy(&message.into()).into_owned(),
    }
}

fn type_error(builtin: &str, position: usize, name: &str, got: &str) -> Thrown {
    Thrown {
        class: "TypeError",
        message: format!(
            "{builtin}(): Argument #{position} (${name}) must be of type string, {got} given"
        ),
    }
}

/// A `string` parameter of an internal function, weakly typed.
pub(crate) fn sarg(builtin: &str, position: usize, name: &str, value: &Value) -> R<Vec<u8>> {
    match value {
        Value::Array(_) => Err(type_error(builtin, position, name, "array")),
        other => Ok(other.to_string_bytes()),
    }
}

/// `===`.
pub(crate) fn identical(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Float(x), Value::Float(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => x == y,
        _ => false,
    }
}

/// `empty( $value )`.
pub(crate) fn empty(value: &Value) -> bool {
    !value.to_bool()
}

fn strrpos(haystack: &[u8], needle: u8) -> Option<usize> {
    haystack.iter().rposition(|b| *b == needle)
}

fn has_8bit(bytes: &[u8]) -> bool {
    bytes.iter().any(|b| *b >= 0x80)
}

/// `$array[] = $value`.
pub(crate) fn push(array: &mut PhpArray, value: Value) {
    let next = array
        .iter()
        .filter_map(|(k, _)| match k {
            Key::Int(i) => Some(*i),
            Key::String(_) => None,
        })
        .max()
        .map_or(0, |m| m + 1);
    array.insert(Key::Int(next), value);
}

pub(crate) fn pair(a: Value, b: Value) -> Value {
    let mut out = PhpArray::new();
    out.insert(Key::Int(0), a);
    out.insert(Key::Int(1), b);
    Value::Array(out)
}

pub(crate) fn array_element(value: &Value, index: i64) -> Value {
    match value {
        Value::Array(a) => a.get(&Key::Int(index)).cloned().unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

/// `trim( preg_replace( '/[\r\n]+/', '', $name ) )`.
fn clean_name(name: &[u8]) -> Vec<u8> {
    let stripped: Vec<u8> = name
        .iter()
        .copied()
        .filter(|b| *b != b'\r' && *b != b'\n')
        .collect();
    php_trim(&stripped).to_vec()
}

fn lower(bytes: &[u8]) -> Vec<u8> {
    bytes.to_ascii_lowercase()
}

/// `preg_match( $pattern, $subject )` as a boolean.
pub(crate) fn matches(pattern: &str, subject: &[u8]) -> R<bool> {
    pcre::preg_match(pattern.as_bytes(), subject)
        .map(|m| m.is_some())
        .map_err(|e| Thrown {
            class: "Error",
            message: e.to_string(),
        })
}

/// `PHPMailer::fileIsAccessible( $path )`.
pub(crate) fn file_is_accessible(path_value: &Value) -> R<bool> {
    if !lib::is_permitted_path(path_value)? {
        return Ok(false);
    }
    let path = path_value.to_string_bytes();
    let path = path.as_slice();
    if path.contains(&0) {
        return Ok(false);
    }
    let Some(os) = wprs_php::os_str_from_bytes(path) else {
        return Ok(false);
    };
    let readable = std::fs::metadata(os).is_ok_and(|m| m.is_file());
    if !path.starts_with(b"\\\\") {
        return Ok(readable && std::fs::File::open(os).is_ok());
    }
    Ok(readable)
}

/// Properties declared `protected` (not visible to `get_object_vars()` from
/// outside the class).
const NON_PUBLIC: [&str; 26] = [
    "MIMEBody",
    "MIMEHeader",
    "mailHeader",
    "SMTPXClient",
    "oauth",
    "SingleToArray",
    "smtp",
    "to",
    "cc",
    "bcc",
    "ReplyTo",
    "all_recipients",
    "RecipientsQueue",
    "ReplyToQueue",
    "attachment",
    "CustomHeader",
    "lastMessageID",
    "message_type",
    "boundary",
    "error_count",
    "sign_cert_file",
    "sign_key_file",
    "sign_extracerts_file",
    "sign_key_pass",
    "exceptions",
    "uniqueid",
];

/// `PHPMailer::idnSupported()` of the reference build (intl and mbstring).
pub fn idn_supported() -> bool {
    true
}

/// A PHPMailer object: instance properties plus its static properties.
#[derive(Debug, Clone)]
pub struct MailerObject {
    props: PhpArray,
    /// `PHPMailer::$validator`.
    pub validator: Value,
    /// `PHPMailer::$language`.
    pub language: PhpArray,
    /// The next free integer key of `$CustomHeader` (it survives `unset()`).
    custom_next: i64,
    /// `ini_get( 'sendmail_path' )`.
    pub ini_sendmail_path: Vec<u8>,
    /// `PHPMailer::$LE`.
    pub le: Vec<u8>,
}

impl MailerObject {
    /// `new PHPMailer( $exceptions )`.
    pub fn new(exceptions: &Value) -> Self {
        let mut props = PhpArray::new();
        for (name, default) in &PROPS {
            let value = match default {
                D::S(text) => s(text.as_bytes()),
                D::I(i) => Value::Int(*i),
                D::B(b) => Value::Bool(*b),
                D::N => Value::Null,
                D::A => Value::Array(PhpArray::new()),
            };
            props.insert(key(name), value);
        }
        let mut object = Self {
            props,
            validator: s(b"php"),
            language: PhpArray::new(),
            custom_next: 0,
            ini_sendmail_path: b"/usr/sbin/sendmail -t -i".to_vec(),
            le: LE.to_vec(),
        };
        if !matches!(exceptions, Value::Null) {
            object.put("exceptions", Value::Bool(exceptions.to_bool()));
        }
        object
    }

    /// Instance property `$this->$name`.
    pub fn get(&self, name: &str) -> Value {
        self.props.get(&key(name)).cloned().unwrap_or(Value::Null)
    }

    pub(crate) fn put(&mut self, name: &str, value: Value) {
        self.props.insert(key(name), value);
    }

    /// Assigns a property from outside (the differential harness sets state).
    pub fn assign(&mut self, name: &str, value: Value) {
        if name == "CustomHeader" {
            self.custom_next = match &value {
                Value::Array(a) => a
                    .iter()
                    .filter_map(|(k, _)| match k {
                        Key::Int(i) => Some(*i),
                        Key::String(_) => None,
                    })
                    .max()
                    .map_or(0, |m| m + 1),
                _ => 0,
            };
        }
        self.put(name, value);
    }

    /// `count( PHPMailer::$language )`.
    pub fn language_count(&self) -> i64 {
        self.language.iter().count() as i64
    }

    /// `PHPMailer::$language[ $name ]` as text.
    pub fn language_entry(&self, name: &[u8]) -> Option<Vec<u8>> {
        self.language.get_bytes(name).map(Value::to_string_bytes)
    }

    /// `get_object_vars( $mailer )` from outside the class: the public properties.
    pub fn public_properties(&self) -> PhpArray {
        let mut out = PhpArray::new();
        for (k, v) in self.props.iter() {
            let hidden = matches!(k, Key::String(n) if NON_PUBLIC.iter().any(|h| h.as_bytes() == n.as_slice()));
            if !hidden {
                out.insert(k.clone(), v.clone());
            }
        }
        out
    }

    /// The instance properties in declaration order.
    pub fn properties(&self) -> PhpArray {
        self.props.clone()
    }

    pub(crate) fn array(&self, name: &str) -> PhpArray {
        match self.get(name) {
            Value::Array(a) => a,
            _ => PhpArray::new(),
        }
    }

    pub(crate) fn exceptions(&self) -> bool {
        self.get("exceptions").to_bool()
    }

    /// `PHPMailer::lang( $key )`.
    pub fn lang(&mut self, name: &[u8]) -> Vec<u8> {
        if self.language.is_empty() {
            let _ = self.set_language(&s(b"en"), &s(b""));
        }
        match self.language.get_bytes(name) {
            Some(text) => {
                let mut out = text.to_string_bytes();
                if name == b"smtp_connect_failed" {
                    out.extend_from_slice(
                        b" https://github.com/PHPMailer/PHPMailer/wiki/Troubleshooting",
                    );
                }
                out
            }
            None => name.to_vec(),
        }
    }

    /// `PHPMailer::setLanguage( $langcode, $lang_path )`. The pinned tree has no
    /// `language` directory, so no translation file is ever found there.
    pub fn set_language(&mut self, langcode: &Value, lang_path: &Value) -> R<Value> {
        let mut code = sarg("array_key_exists", 2, "array", langcode)?;
        let renamed: [(&[u8], &[u8]); 8] = [
            (b"br", b"pt_br"),
            (b"cz", b"cs"),
            (b"dk", b"da"),
            (b"no", b"nb"),
            (b"se", b"sv"),
            (b"rs", b"sr"),
            (b"tg", b"tl"),
            (b"am", b"hy"),
        ];
        let scalar_key = matches!(langcode, Value::String(_) | Value::Int(_) | Value::Null);
        if scalar_key
            && let Some((_, to)) = renamed.iter().find(|(from, _)| *from == code.as_slice())
        {
            code = to.to_vec();
        }
        let mut table = PhpArray::new();
        for (name, text) in &LANG_EN {
            table.insert(key(name), s(text.as_bytes()));
        }
        let mut found = true;
        let code = lower(&code);
        let matched = pcre::preg_match(
            br"/^(?P<lang>[a-z]{2})(?P<script>_[a-z]{4})?(?P<country>_[a-z]{2})?$/",
            &code,
        )
        .map_err(|e| Thrown {
            class: "Error",
            message: e.to_string(),
        })?;
        if matched.is_none() && code != b"en" {
            found = false;
        } else if code != b"en" {
            if !empty(lang_path) {
                return Err(Thrown {
                    class: "Error",
                    message: "Unsupported: setLanguage with an explicit language path".into(),
                });
            }
            found = false;
        }
        self.language = table;
        Ok(Value::Bool(found))
    }

    /// `getTranslations()`.
    pub fn get_translations(&mut self) -> Value {
        if self.language.is_empty() {
            self.set_language(&s(b"en"), &s(b""))
                .expect("the default language");
        }
        Value::Array(self.language.clone())
    }

    /// `setError( $msg )` (an SMTP connection is never open here).
    pub fn set_error(&mut self, message: &[u8]) {
        let count = self.get("error_count").to_int();
        self.put("error_count", Value::Int(count + 1));
        self.put("ErrorInfo", s(message));
    }

    /// The error an address method records, then throws or returns false.
    fn fail(&mut self, message: Vec<u8>) -> R<Value> {
        self.set_error(&message);
        if self.exceptions() {
            return Err(exception(message));
        }
        Ok(Value::Bool(false))
    }

    fn message(&mut self, key_name: &[u8], kind: &[u8], address: &[u8]) -> Vec<u8> {
        let mut out = self.lang(key_name);
        out.extend_from_slice(b" (");
        out.extend_from_slice(kind);
        out.extend_from_slice(b"): ");
        out.extend_from_slice(address);
        out
    }

    /// `PHPMailer::validateAddress( $address, $patternselect )`.
    pub fn validate_address(&self, address: &Value, patternselect: &Value) -> R<Value> {
        let select = if matches!(patternselect, Value::Null) {
            self.validator.clone()
        } else {
            patternselect.clone()
        };
        let bytes = sarg("strpos", 1, "haystack", address)?;
        if bytes.contains(&b'\n') || bytes.contains(&b'\r') {
            return Ok(Value::Bool(false));
        }
        let pattern = |text: &str| -> R<Value> { Ok(Value::Bool(matches(text, &bytes)?)) };
        let is = |name: &str| select.loose_eq(&s(name.as_bytes()));
        if is("pcre") || is("pcre8") {
            pattern(PATTERN_PCRE8)
        } else if is("html5") {
            pattern(PATTERN_HTML5)
        } else if is("eai") {
            pattern(PATTERN_EAI)
        } else {
            // filter_var( $address, FILTER_VALIDATE_EMAIL ) !== false
            if bytes.len() > 320 {
                return Ok(Value::Bool(false));
            }
            pattern(PATTERN_FILTER_EMAIL)
        }
    }

    /// `parseSendmailPath( $sendmailPath )`.
    pub fn parse_sendmail_path(&mut self, path: &Value) -> R<Vec<u8>> {
        let path = php_trim(&path.to_string_bytes()).to_vec();
        if path.is_empty() {
            return Ok(path);
        }
        let is_space = |b: &u8| matches!(b, b' ' | 9..=13);
        let mut parts: Vec<Vec<u8>> = Vec::new();
        let mut current = Vec::new();
        let mut i = 0;
        while i < path.len() {
            if is_space(&path[i]) {
                parts.push(std::mem::take(&mut current));
                while i < path.len() && is_space(&path[i]) {
                    i += 1;
                }
            } else {
                current.push(path[i]);
                i += 1;
            }
        }
        parts.push(current);
        let mut command = parts.remove(0);
        let mut remainder: Vec<Vec<u8>> = Vec::new();
        let mut i = 0;
        while i < parts.len() {
            let part = parts[i].clone();
            if matches!(part.as_slice(), b"-i" | b"-oi" | b"-t") {
                i += 1;
                continue;
            }
            if let Some(rest) = part.strip_prefix(b"-f") {
                let mut address = rest.to_vec();
                if address.is_empty()
                    && parts.get(i + 1).is_some_and(|next| !next.starts_with(b"-"))
                {
                    i += 1;
                    address = parts[i].clone();
                }
                self.put("Sender", Value::String(address));
                i += 1;
                continue;
            }
            remainder.push(part);
            i += 1;
        }
        if !remainder.is_empty() {
            command.push(b' ');
            command.extend_from_slice(&remainder.join(&b' '));
        }
        Ok(command)
    }

    fn ini_sendmail(&mut self, needle: &[u8], fallback: &[u8], mailer: &str) -> R<Value> {
        let mut path = self.ini_sendmail_path.clone();
        let found = lower(&path).windows(needle.len()).any(|w| w == needle);
        if !found {
            path = fallback.to_vec();
        }
        let command = self.parse_sendmail_path(&Value::String(path))?;
        self.put("Sendmail", Value::String(command));
        self.put("Mailer", s(mailer.as_bytes()));
        Ok(Value::Null)
    }

    /// `addOrEnqueueAnAddress( $kind, $address, $name )`.
    pub fn add_or_enqueue(&mut self, kind: &[u8], address: &Value, name: &Value) -> R<Value> {
        let mut address_bytes = Vec::new();
        let mut pos: Option<usize> = None;
        if !matches!(address, Value::Null) {
            address_bytes = php_trim(&sarg("trim", 1, "string", address)?).to_vec();
            pos = strrpos(&address_bytes, b'@');
        }
        let Some(pos) = pos else {
            let message = self.message(b"invalid_address", kind, &address_bytes);
            return self.fail(message);
        };
        let name = match name {
            Value::String(text) => clean_name(text),
            _ => Vec::new(),
        };
        if has_8bit(&address_bytes[pos + 1..]) {
            if idn_supported() {
                let params = {
                    let mut p = PhpArray::new();
                    p.insert(Key::Int(0), s(kind));
                    p.insert(Key::Int(1), s(&address_bytes));
                    p.insert(Key::Int(2), s(&name));
                    Value::Array(p)
                };
                let queue_name = if kind == b"Reply-To" {
                    "ReplyToQueue"
                } else {
                    "RecipientsQueue"
                };
                let mut queue = self.array(queue_name);
                if queue.get_bytes(&address_bytes).is_none() {
                    queue.insert(Key::from_bytes(address_bytes.clone()), params);
                    self.put(queue_name, Value::Array(queue));
                    return Ok(Value::Bool(true));
                }
            }
            return Ok(Value::Bool(false));
        }
        self.add_an_address(&s(kind), &s(&address_bytes), &s(&name))
    }

    /// `addAnAddress( $kind, $address, $name )`.
    pub fn add_an_address(&mut self, kind: &Value, address: &Value, name: &Value) -> R<Value> {
        if identical(&self.validator, &s(b"php"))
            && has_8bit(&sarg("preg_match", 2, "subject", address)?)
        {
            self.put("CharSet", s(b"utf-8"));
            self.validator = s(b"eai");
        }
        let kind_bytes = kind.to_string_bytes();
        if !matches!(kind_bytes.as_slice(), b"to" | b"cc" | b"bcc" | b"Reply-To") {
            let mut message = self.lang(b"Invalid recipient kind");
            message.extend_from_slice(b": ");
            message.extend_from_slice(&kind_bytes);
            return self.fail(message);
        }
        if !self.validate_address(address, &Value::Null)?.to_bool() {
            let message = self.message(b"invalid_address", &kind_bytes, &address.to_string_bytes());
            return self.fail(message);
        }
        let address_bytes = address.to_string_bytes();
        if kind_bytes != b"Reply-To" {
            let lowered = lower(&address_bytes);
            let mut all = self.array("all_recipients");
            if all.get_bytes(&lowered).is_none() {
                let property = String::from_utf8_lossy(&kind_bytes).into_owned();
                let mut list = self.array(&property);
                push(&mut list, pair(address.clone(), name.clone()));
                self.put(&property, Value::Array(list));
                all.insert(Key::from_bytes(lowered), Value::Bool(true));
                self.put("all_recipients", Value::Array(all));
                return Ok(Value::Bool(true));
            }
        } else {
            let mut reply_to = self.array("ReplyTo");
            for (_, entry) in reply_to.iter() {
                let existing = array_element(entry, 0).to_string_bytes();
                if lower(&existing) == lower(&address_bytes) {
                    return Ok(Value::Bool(false));
                }
            }
            push(&mut reply_to, pair(address.clone(), name.clone()));
            self.put("ReplyTo", Value::Array(reply_to));
            return Ok(Value::Bool(true));
        }
        Ok(Value::Bool(false))
    }

    /// `setFrom( $address, $name, $auto )`.
    pub fn set_from(&mut self, address: &Value, name: &Value, auto: &Value) -> R<Value> {
        let name = if matches!(name, Value::Null) {
            Vec::new()
        } else {
            clean_name(&sarg("preg_replace", 3, "subject", name)?)
        };
        let address = php_trim(&address.to_string_bytes()).to_vec();
        let pos = strrpos(&address, b'@');
        let invalid = match pos {
            None => true,
            Some(pos) => {
                (!has_8bit(&address[pos + 1..]) || !idn_supported())
                    && !self.validate_address(&s(&address), &Value::Null)?.to_bool()
            }
        };
        if invalid {
            let mut message = self.lang(b"invalid_address");
            message.extend_from_slice(b" (From): ");
            message.extend_from_slice(&address);
            return self.fail(message);
        }
        self.put("From", s(&address));
        self.put("FromName", s(&name));
        if auto.to_bool() && empty(&self.get("Sender")) {
            self.put("Sender", s(&address));
        }
        Ok(Value::Bool(true))
    }

    /// `punyencodeAddress( $address )`: an IDN domain needs ICU, which is refused.
    pub fn punyencode_address(&self, address: &Value) -> R<Value> {
        let bytes = sarg("strrpos", 1, "haystack", address)?;
        if !empty(&self.get("CharSet"))
            && let Some(pos) = strrpos(&bytes, b'@')
            && has_8bit(&bytes[pos + 1..])
        {
            return Err(Thrown {
                class: "Error",
                message: "Unsupported: IDN domains need idn_to_ascii".into(),
            });
        }
        Ok(s(&bytes))
    }

    /// `clearQueuedAddresses( $kind )`.
    pub fn clear_queued_addresses(&mut self, kind: &Value) {
        let queue = self.array("RecipientsQueue");
        let mut kept = PhpArray::new();
        for (k, params) in queue.iter() {
            if !identical(&array_element(params, 0), kind) {
                kept.insert(k.clone(), params.clone());
            }
        }
        self.put("RecipientsQueue", Value::Array(kept));
    }

    fn clear_kind(&mut self, property: &str) {
        let mut all = self.array("all_recipients");
        for (_, entry) in self.array(property).iter() {
            let address = array_element(entry, 0).to_string_bytes();
            all.remove(&Key::from_bytes(lower(&address)));
        }
        self.put("all_recipients", Value::Array(all));
        self.put(property, Value::Array(PhpArray::new()));
        self.clear_queued_addresses(&s(property.as_bytes()));
    }

    /// `PHPMailer::ENCODING_*` check.
    pub fn validate_encoding(&self, encoding: &Value) -> R<bool> {
        let text = lower(&sarg("strtolower", 1, "string", encoding)?);
        Ok(matches!(
            text.as_slice(),
            b"7bit" | b"quoted-printable" | b"base64" | b"8bit" | b"binary"
        ))
    }

    fn attachment_kind_exists(&self, disposition: &[u8]) -> bool {
        self.array("attachment")
            .iter()
            .any(|(_, a)| identical(&array_element(a, 6), &s(disposition)))
    }

    /// `setMessageType()`.
    pub fn set_message_type(&mut self) {
        let mut parts: Vec<&str> = Vec::new();
        if !empty(&self.get("AltBody")) {
            parts.push("alt");
        }
        if self.attachment_kind_exists(b"inline") {
            parts.push("inline");
        }
        if self.attachment_kind_exists(b"attachment") {
            parts.push("attach");
        }
        let mut message_type = parts.join("_");
        if message_type.is_empty() {
            message_type = "plain".into();
        }
        self.put("message_type", s(message_type.as_bytes()));
    }

    /// `addCustomHeader( $name, $value )`.
    pub fn add_custom_header(&mut self, name: &Value, value: &Value) -> R<Value> {
        let (name, value) = self.split_header(name, value)?;
        let value = value.map_or_else(Vec::new, |v| php_trim(&v).to_vec());
        let name = php_trim(&name).to_vec();
        let combined = [name.as_slice(), value.as_slice()].concat();
        let empty_name = name.is_empty() || name == b"0";
        if empty_name || combined.iter().any(|b| *b == b'\r' || *b == b'\n') {
            if self.exceptions() {
                return Err(exception(self.lang(b"invalid_header")));
            }
            return Ok(Value::Bool(false));
        }
        let mut headers = self.array("CustomHeader");
        let next = self.custom_next;
        headers.insert(Key::Int(next), pair(s(&name), s(&value)));
        self.custom_next = next + 1;
        self.put("CustomHeader", Value::Array(headers));
        Ok(Value::Bool(true))
    }

    /// `list( $name, $value ) = explode( ':', $name, 2 )` when no value was given.
    fn split_header(&self, name: &Value, value: &Value) -> R<(Vec<u8>, Option<Vec<u8>>)> {
        let name_bytes = sarg("strpos", 1, "haystack", name)?;
        if matches!(value, Value::Null) {
            if let Some(colon) = name_bytes.iter().position(|b| *b == b':') {
                return Ok((
                    name_bytes[..colon].to_vec(),
                    Some(name_bytes[colon + 1..].to_vec()),
                ));
            }
            return Ok((name_bytes, None));
        }
        Ok((name_bytes, Some(sarg("trim", 1, "string", value)?)))
    }

    /// `clearCustomHeader( $name, $value )`.
    pub fn clear_custom_header(&mut self, name: &Value, value: &Value) -> R<Value> {
        let (name, value) = self.split_header(name, value)?;
        let name = php_trim(&name).to_vec();
        let value = value.map(|v| php_trim(&v).to_vec());
        let mut headers = self.array("CustomHeader");
        let keys: Vec<Key> = headers.iter().map(|(k, _)| k.clone()).collect();
        for k in keys {
            let entry = headers.get(&k).cloned().unwrap_or(Value::Null);
            if array_element(&entry, 0).loose_eq(&s(&name)) {
                let drop = match &value {
                    None => true,
                    Some(v) => array_element(&entry, 1).loose_eq(&s(v)),
                };
                if drop {
                    headers.remove(&k);
                }
            }
        }
        self.put("CustomHeader", Value::Array(headers));
        Ok(Value::Bool(true))
    }

    /// `replaceCustomHeader( $name, $value )`.
    pub fn replace_custom_header(&mut self, name: &Value, value: &Value) -> R<Value> {
        let (name, value) = self.split_header(name, value)?;
        let name = php_trim(&name).to_vec();
        let value = value.map_or_else(Vec::new, |v| php_trim(&v).to_vec());
        let mut headers = self.array("CustomHeader");
        let keys: Vec<Key> = headers.iter().map(|(k, _)| k.clone()).collect();
        let mut replaced = false;
        for k in keys {
            let entry = headers.get(&k).cloned().unwrap_or(Value::Null);
            if !array_element(&entry, 0).loose_eq(&s(&name)) {
                continue;
            }
            if replaced {
                headers.remove(&k);
                continue;
            }
            let combined = [name.as_slice(), value.as_slice()].concat();
            if combined.iter().any(|b| *b == b'\r' || *b == b'\n') {
                self.put("CustomHeader", Value::Array(headers));
                if self.exceptions() {
                    return Err(exception(self.lang(b"invalid_header")));
                }
                return Ok(Value::Bool(false));
            }
            headers.insert(k, pair(s(&name), s(&value)));
            replaced = true;
        }
        self.put("CustomHeader", Value::Array(headers));
        Ok(Value::Bool(true))
    }

    /// `set( $name, $value )`.
    pub fn set(&mut self, name: &Value, value: &Value) -> R<Value> {
        let name = sarg("property_exists", 2, "property", name)?;
        let text = String::from_utf8_lossy(&name).into_owned();
        // property_exists() is true for the static properties too; writing a
        // public one through the instance makes a dynamic property, writing a
        // protected one changes nothing.
        let hidden_static = matches!(name.as_slice(), b"IcalMethods" | b"language" | b"LE");
        if self.props.get_bytes(&name).is_some() || name == b"validator" {
            self.assign(&text, value.clone());
            return Ok(Value::Bool(true));
        }
        if hidden_static {
            return Ok(Value::Bool(true));
        }
        let mut message = self.lang(b"variable_set");
        message.extend_from_slice(&name);
        self.set_error(&message);
        Ok(Value::Bool(false))
    }

    /// `getBoundary( $boundary, $charSet, $contentType, $encoding )`.
    pub fn get_boundary(
        &mut self,
        boundary: &Value,
        charset: &Value,
        content_type: &Value,
        encoding: &Value,
    ) -> R<Vec<u8>> {
        let boundary = sarg("concat", 1, "boundary", boundary)?;
        let pick = |given: &Value, property: &str, this: &Self| {
            if identical(given, &s(b"")) {
                this.get(property)
            } else {
                given.clone()
            }
        };
        let charset = pick(charset, "CharSet", self);
        let content_type = pick(content_type, "ContentType", self);
        let encoding = pick(encoding, "Encoding", self);
        let mut result = lib::text_line(&s(&[b"--".as_slice(), &boundary].concat()));
        result.extend_from_slice(b"Content-Type: ");
        result.extend_from_slice(&content_type.to_string_bytes());
        result.extend_from_slice(b"; charset=");
        result.extend_from_slice(&charset.to_string_bytes());
        result.extend_from_slice(LE);
        if !identical(&s(b"7bit"), &encoding) {
            result.extend_from_slice(&lib::header_line(
                &s(b"Content-Transfer-Encoding"),
                &encoding,
            ));
        }
        result.extend_from_slice(LE);
        Ok(result)
    }

    /// `endBoundary( $boundary )`.
    pub fn end_boundary(&self, boundary: &Value) -> R<Vec<u8>> {
        let boundary = sarg("concat", 1, "boundary", boundary)?;
        Ok([LE, b"--", &boundary, b"--", LE].concat())
    }

    /// The common tail of the four attachment methods: a caught `Exception`
    /// becomes the error state, anything else propagates.
    fn guarded(&mut self, body: impl FnOnce(&mut Self) -> R<()>) -> R<Value> {
        match body(self) {
            Ok(()) => Ok(Value::Bool(true)),
            Err(e) if e.class == EXCEPTION => {
                self.set_error(e.message.as_bytes());
                if self.exceptions() {
                    return Err(e);
                }
                Ok(Value::Bool(false))
            }
            Err(e) => Err(e),
        }
    }

    fn attachment_record(&mut self, fields: [Value; 8]) {
        let mut record = PhpArray::new();
        for (i, v) in fields.into_iter().enumerate() {
            record.insert(Key::Int(i as i64), v);
        }
        let mut list = self.array("attachment");
        push(&mut list, Value::Array(record));
        self.put("attachment", Value::Array(list));
    }

    fn check_encoding(&mut self, encoding: &Value) -> R<()> {
        if !self.validate_encoding(encoding)? {
            let mut message = self.lang(b"encoding");
            message.extend_from_slice(&encoding.to_string_bytes());
            return Err(exception(message));
        }
        Ok(())
    }

    /// `addAttachment( $path, $name, $encoding, $type, $disposition )`.
    pub fn add_attachment(
        &mut self,
        path: &Value,
        name: &Value,
        encoding: &Value,
        kind: &Value,
        disposition: &Value,
    ) -> R<Value> {
        self.guarded(|this| {
            if !file_is_accessible(path)? {
                let mut message = this.lang(b"file_access");
                message.extend_from_slice(&path.to_string_bytes());
                return Err(exception(message));
            }
            let mut kind = kind.clone();
            if identical(&kind, &s(b"")) {
                kind = Value::String(lib::filename_to_type(path)?);
            }
            let filename = lib::mb_pathinfo(path, &Value::Int(2))?;
            let filename = Value::String(filename.to_string_bytes());
            let mut name = name.clone();
            if identical(&name, &s(b"")) {
                name = filename.clone();
            }
            this.check_encoding(encoding)?;
            this.attachment_record([
                path.clone(),
                filename,
                name.clone(),
                encoding.clone(),
                kind,
                Value::Bool(false),
                disposition.clone(),
                name,
            ]);
            Ok(())
        })
    }

    /// `addStringAttachment( $string, $filename, $encoding, $type, $disposition )`.
    pub fn add_string_attachment(
        &mut self,
        string: &Value,
        filename: &Value,
        encoding: &Value,
        kind: &Value,
        disposition: &Value,
    ) -> R<Value> {
        self.guarded(|this| {
            let mut kind = kind.clone();
            if identical(&kind, &s(b"")) {
                kind = Value::String(lib::filename_to_type(filename)?);
            }
            this.check_encoding(encoding)?;
            let base = lib::mb_pathinfo(filename, &Value::Int(2))?;
            this.attachment_record([
                string.clone(),
                filename.clone(),
                base,
                encoding.clone(),
                kind,
                Value::Bool(true),
                disposition.clone(),
                Value::Int(0),
            ]);
            Ok(())
        })
    }

    /// `addEmbeddedImage( $path, $cid, $name, $encoding, $type, $disposition )`.
    pub fn add_embedded_image(
        &mut self,
        path: &Value,
        cid: &Value,
        name: &Value,
        encoding: &Value,
        kind: &Value,
        disposition: &Value,
    ) -> R<Value> {
        self.guarded(|this| {
            if !file_is_accessible(path)? {
                let mut message = this.lang(b"file_access");
                message.extend_from_slice(&path.to_string_bytes());
                return Err(exception(message));
            }
            let mut kind = kind.clone();
            if identical(&kind, &s(b"")) {
                kind = Value::String(lib::filename_to_type(path)?);
            }
            this.check_encoding(encoding)?;
            let filename = lib::mb_pathinfo(path, &Value::Int(2))?;
            let filename = Value::String(filename.to_string_bytes());
            let mut name = name.clone();
            if identical(&name, &s(b"")) {
                name = filename.clone();
            }
            this.attachment_record([
                path.clone(),
                filename,
                name,
                encoding.clone(),
                kind,
                Value::Bool(false),
                disposition.clone(),
                cid.clone(),
            ]);
            Ok(())
        })
    }

    /// `addStringEmbeddedImage( $string, $cid, $name, $encoding, $type, $disposition )`.
    pub fn add_string_embedded_image(
        &mut self,
        string: &Value,
        cid: &Value,
        name: &Value,
        encoding: &Value,
        kind: &Value,
        disposition: &Value,
    ) -> R<Value> {
        self.guarded(|this| {
            let mut kind = kind.clone();
            if identical(&kind, &s(b"")) && !empty(name) {
                kind = Value::String(lib::filename_to_type(name)?);
            }
            this.check_encoding(encoding)?;
            this.attachment_record([
                string.clone(),
                name.clone(),
                name.clone(),
                encoding.clone(),
                kind,
                Value::Bool(true),
                disposition.clone(),
                cid.clone(),
            ]);
            Ok(())
        })
    }

    /// `setWordWrap()`.
    pub fn set_word_wrap(&mut self) -> R<Value> {
        if self.get("WordWrap").to_float() < 1.0 {
            return Ok(Value::Null);
        }
        let property = match self.get("message_type").to_string_bytes().as_slice() {
            b"alt" | b"alt_inline" | b"alt_attach" | b"alt_inline_attach" => "AltBody",
            _ => "Body",
        };
        let wrapped = lib::wrap_text(
            &self.get(property),
            &self.get("WordWrap"),
            &Value::Bool(false),
            &self.get("CharSet"),
        )?;
        self.put(property, Value::String(wrapped));
        Ok(Value::Null)
    }

    /// One method call by its PHP name; `args` are the call's arguments.
    pub fn call(&mut self, method: &str, args: &[Value]) -> R<Value> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Null);
        let or = |i: usize, default: Value| args.get(i).cloned().unwrap_or(default);
        let blank = || s(b"");
        match method {
            "isHTML" => {
                let html = or(0, Value::Bool(true)).to_bool();
                let kind: &[u8] = if html { b"text/html" } else { b"text/plain" };
                self.put("ContentType", s(kind));
                Ok(Value::Null)
            }
            "isSMTP" => {
                self.put("Mailer", s(b"smtp"));
                Ok(Value::Null)
            }
            "isMail" => {
                self.put("Mailer", s(b"mail"));
                Ok(Value::Null)
            }
            "isSendmail" => self.ini_sendmail(b"sendmail", b"/usr/sbin/sendmail", "sendmail"),
            "isQmail" => self.ini_sendmail(b"qmail", b"/var/qmail/bin/qmail-inject", "qmail"),
            "parseSendmailPath" => self.parse_sendmail_path(&arg(0)).map(Value::String),
            "addAddress" => self.add_or_enqueue(b"to", &arg(0), &or(1, blank())),
            "addCC" => self.add_or_enqueue(b"cc", &arg(0), &or(1, blank())),
            "addBCC" => self.add_or_enqueue(b"bcc", &arg(0), &or(1, blank())),
            "addReplyTo" => self.add_or_enqueue(b"Reply-To", &arg(0), &or(1, blank())),
            "addOrEnqueueAnAddress" => {
                let kind = sarg("sprintf", 2, "values", &arg(0))?;
                self.add_or_enqueue(&kind, &arg(1), &arg(2))
            }
            "addAnAddress" => self.add_an_address(&arg(0), &arg(1), &or(2, blank())),
            "setFrom" => self.set_from(&arg(0), &or(1, blank()), &or(2, Value::Bool(true))),
            "getLastMessageID" => Ok(self.get("lastMessageID")),
            "validateAddress" => self.validate_address(&arg(0), &arg(1)),
            "idnSupported" => Ok(Value::Bool(idn_supported())),
            "punyencodeAddress" => self.punyencode_address(&arg(0)),
            "addressHasUnicodeLocalPart" => {
                let address = sarg("preg_match", 2, "subject", &arg(0))?;
                Ok(Value::Bool(matches(r"/[\x80-\xFF].*@/", &address)?))
            }
            "anyAddressHasUnicodeLocalPart" => {
                let Value::Array(list) = arg(0) else {
                    return Ok(Value::Bool(false));
                };
                for (_, address) in list.iter() {
                    let text = match address {
                        Value::Array(_) => array_element(address, 0),
                        other => other.clone(),
                    };
                    let bytes = sarg("preg_match", 2, "subject", &text)?;
                    if matches(r"/[\x80-\xFF].*@/", &bytes)? {
                        return Ok(Value::Bool(true));
                    }
                }
                Ok(Value::Bool(false))
            }
            "needsSMTPUTF8" => Ok(self.get("UseSMTPUTF8")),
            "clearQueuedAddresses" => {
                self.clear_queued_addresses(&arg(0));
                Ok(Value::Null)
            }
            "clearAddresses" => {
                self.clear_kind("to");
                Ok(Value::Null)
            }
            "clearCCs" => {
                self.clear_kind("cc");
                Ok(Value::Null)
            }
            "clearBCCs" => {
                self.clear_kind("bcc");
                Ok(Value::Null)
            }
            "clearReplyTos" => {
                self.put("ReplyTo", Value::Array(PhpArray::new()));
                self.put("ReplyToQueue", Value::Array(PhpArray::new()));
                Ok(Value::Null)
            }
            "clearAllRecipients" => {
                for property in ["to", "cc", "bcc", "all_recipients", "RecipientsQueue"] {
                    self.put(property, Value::Array(PhpArray::new()));
                }
                Ok(Value::Null)
            }
            "clearAttachments" => {
                self.put("attachment", Value::Array(PhpArray::new()));
                Ok(Value::Null)
            }
            "clearCustomHeaders" => {
                self.put("CustomHeader", Value::Array(PhpArray::new()));
                self.custom_next = 0;
                Ok(Value::Null)
            }
            "clearCustomHeader" => self.clear_custom_header(&arg(0), &arg(1)),
            "replaceCustomHeader" => self.replace_custom_header(&arg(0), &arg(1)),
            "addCustomHeader" => self.add_custom_header(&arg(0), &arg(1)),
            "getCustomHeaders" => Ok(self.get("CustomHeader")),
            "getToAddresses" => Ok(self.get("to")),
            "getCcAddresses" => Ok(self.get("cc")),
            "getBccAddresses" => Ok(self.get("bcc")),
            "getReplyToAddresses" => Ok(self.get("ReplyTo")),
            "getAllRecipientAddresses" => Ok(self.get("all_recipients")),
            "setError" => {
                let message = sarg("setError", 1, "msg", &arg(0))?;
                self.set_error(&message);
                Ok(Value::Null)
            }
            "isError" => Ok(Value::Bool(self.get("error_count").to_float() > 0.0)),
            "lang" => {
                let name = sarg("array_key_exists", 1, "key", &arg(0))?;
                Ok(Value::String(self.lang(&name)))
            }
            "setLanguage" => self.set_language(&or(0, s(b"en")), &or(1, blank())),
            "getTranslations" => Ok(self.get_translations()),
            "validateEncoding" => Ok(Value::Bool(self.validate_encoding(&arg(0))?)),
            "cidExists" => Ok(Value::Bool(self.array("attachment").iter().any(
                |(_, a)| {
                    identical(&array_element(a, 6), &s(b"inline"))
                        && identical(&arg(0), &array_element(a, 7))
                },
            ))),
            "inlineImageExists" => Ok(Value::Bool(self.attachment_kind_exists(b"inline"))),
            "attachmentExists" => Ok(Value::Bool(self.attachment_kind_exists(b"attachment"))),
            "alternativeExists" => Ok(Value::Bool(!empty(&self.get("AltBody")))),
            "setMessageType" => {
                self.set_message_type();
                Ok(Value::Null)
            }
            "getBoundary" => self
                .get_boundary(&arg(0), &arg(1), &arg(2), &arg(3))
                .map(Value::String),
            "endBoundary" => self.end_boundary(&arg(0)).map(Value::String),
            "set" => self.set(&arg(0), &or(1, blank())),
            "setWordWrap" => self.set_word_wrap(),
            "getAttachments" => Ok(self.get("attachment")),
            "addAttachment" => self.add_attachment(
                &arg(0),
                &or(1, blank()),
                &or(2, s(b"base64")),
                &or(3, blank()),
                &or(4, s(b"attachment")),
            ),
            "addStringAttachment" => self.add_string_attachment(
                &arg(0),
                &arg(1),
                &or(2, s(b"base64")),
                &or(3, blank()),
                &or(4, s(b"attachment")),
            ),
            "addEmbeddedImage" => self.add_embedded_image(
                &arg(0),
                &arg(1),
                &or(2, blank()),
                &or(3, s(b"base64")),
                &or(4, blank()),
                &or(5, s(b"inline")),
            ),
            "addStringEmbeddedImage" => self.add_string_embedded_image(
                &arg(0),
                &arg(1),
                &or(2, blank()),
                &or(3, s(b"base64")),
                &or(4, blank()),
                &or(5, s(b"inline")),
            ),
            "__construct" => {
                let exc = arg(0);
                if !matches!(exc, Value::Null) {
                    self.put("exceptions", Value::Bool(exc.to_bool()));
                }
                self.put("Debugoutput", s(b"echo"));
                Ok(Value::Null)
            }
            "createBody" => self.create_body().map(Value::String),
            "setBoundaries" => {
                self.set_boundaries();
                Ok(Value::Null)
            }
            "generateId" => Ok(Value::String(MailerObject::generate_id())),
            "rfcDate" => Ok(Value::String(crate::mailer_mime::rfc_date())),
            "getLE" => Ok(Value::String(self.le.clone())),
            "setLE" => {
                self.le = arg(0).to_string_bytes();
                Ok(Value::Null)
            }
            "fileIsAccessible" => Ok(Value::Bool(file_is_accessible(&arg(0))?)),
            "isValidHost" => Ok(Value::Bool(crate::mailer_mime::is_valid_host(&arg(0))?)),
            "serverHostname" => self.server_hostname().map(Value::String),
            "setSMTPXclientAttribute" => self.set_smtp_xclient_attribute(&arg(0), &arg(1)),
            "getSMTPXclientAttributes" => Ok(self.get("SMTPXClient")),
            "sign" => Ok(self.sign(&arg(0), &arg(1), &arg(2), &or(3, blank()))),
            "getBoundaries" => Ok(self.get_boundaries()),
            "getMailMIME" => self.get_mail_mime().map(Value::String),
            "getSentMIMEMessage" => self.get_sent_mime_message().map(Value::String),
            "encodeFile" => self
                .encode_file(&arg(0), &or(1, s(b"base64")))
                .map(Value::String),
            "attachAll" => self.attach_all(&arg(0), &arg(1)).map(Value::String),
            "sanitiseDate" => Ok(Value::String(crate::mailer_mime::sanitise_date(&arg(0)))),
            "createHeader" => self.create_header().map(Value::String),
            "decodeHeader" => crate::mailer_mime::decode_header(&arg(0), &or(1, s(b"iso-8859-1")))
                .map(Value::String),
            "parseEmailString" => crate::mailer_mime::parse_email_string(&arg(0)),
            "parseSimplerAddresses" => {
                self.parse_simpler_addresses(&arg(0), &or(1, s(b"iso-8859-1")))
            }
            "parseAddresses" => self.parse_addresses(&arg(0), &arg(1), &or(2, s(b"iso-8859-1"))),
            "html2text" => self
                .html2text(&arg(0), &or(1, Value::Bool(false)))
                .map(Value::String),
            "msgHTML" => self
                .msg_html(&arg(0), &or(1, blank()), &or(2, Value::Bool(false)))
                .map(Value::String),
            "getOAuth" => Ok(self.get("oauth")),
            "doCallback" => Ok(Value::Null),
            "edebug" => Ok(Value::Null),
            other => Err(Thrown {
                class: "Error",
                message: format!("Unsupported PHPMailer method {other}"),
            }),
        }
    }
}
