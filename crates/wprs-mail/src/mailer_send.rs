//! Send, transport, SMTP/OAuth integration, and DKIM signing methods for
//! `PHPMailer\PHPMailer\PHPMailer` (`wp-includes/PHPMailer/PHPMailer.php`).

use crate::mailer_mime::is_valid_host;
use crate::mailer_obj::{EXCEPTION, MailerObject};
use crate::oauth::StaticOAuthProvider;
use crate::phpmailer::php_trim;
use crate::phpmailer_lib::{self as lib, Thrown};
use crate::smtp_state::Smtp;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::process::{Command, Stdio};
use wprs_php::{Key, PhpArray, Value, pcre};

type R<T> = Result<T, Thrown>;

const STD_LINE_LENGTH: usize = 76;
const CRLF: &[u8] = b"\r\n";
const FWS: &[u8] = b" ";

/// One recorded call to `mail()` (used by `mailPassthru` / `mailSend` in tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailCall {
    pub to: Vec<u8>,
    pub subject: Vec<u8>,
    pub body: Vec<u8>,
    pub header: Vec<u8>,
    pub params: Option<Vec<u8>>,
}

/// Stateful session around `MailerObject` adding SMTP, OAuth, debug capture,
/// and deterministic `mail()` / `time()` hooks for `send()`, `preSend()`,
/// `postSend()`, `smtpConnect()`, `smtpSend()`, `sendmailSend()`, `mailSend()`,
/// `mailPassthru()`, `DKIM_Sign()`, and `DKIM_Add()`.
pub struct MailerSession {
    pub mailer: MailerObject,
    pub smtp: Option<Smtp>,
    pub oauth: Option<StaticOAuthProvider>,
    pub output: Vec<u8>,
    pub mail_calls: Vec<MailCall>,
    /// Scripted return value for `mail()` (None = fail).
    pub mail_result: bool,
    pub now: i64,
}

fn s(bytes: &[u8]) -> Value {
    Value::String(bytes.to_vec())
}

fn is_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Bool(b) => !*b,
        Value::Int(i) => *i == 0,
        Value::Float(f) => *f == 0.0,
        Value::String(b) => b.is_empty() || b == b"0",
        Value::Array(a) => a.is_empty(),
        Value::Object { .. } => false,
    }
}

fn array_len(v: &Value) -> usize {
    match v {
        Value::Array(a) => a.iter().count(),
        _ => 0,
    }
}

fn chunk_split(data: &[u8], chunklen: usize, end: &[u8]) -> Vec<u8> {
    if data.is_empty() {
        return end.to_vec();
    }
    let mut out = Vec::with_capacity(data.len() + (data.len() / chunklen + 1) * end.len());
    let mut i = 0;
    while i < data.len() {
        let next = (i + chunklen).min(data.len());
        out.extend_from_slice(&data[i..next]);
        out.extend_from_slice(end);
        i = next;
    }
    out
}

fn escapeshellcmd(cmd: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(cmd.len() + 8);
    let mut single_open = false;
    let mut double_open = false;
    for &b in cmd {
        if b == b'\'' {
            single_open = !single_open;
        } else if b == b'"' {
            double_open = !double_open;
        }
    }
    for &b in cmd {
        let escape = match b {
            b'#' | b'&' | b';' | b'`' | b'|' | b'*' | b'?' | b'~' | b'<' | b'>' | b'^' | b'('
            | b')' | b'[' | b']' | b'{' | b'}' | b'$' | b'\\' | b'\x0a' | b'\xff' => true,
            b'\'' if single_open => true,
            b'"' if double_open => true,
            _ => false,
        };
        if escape {
            out.push(b'\\');
        }
        out.push(b);
    }
    out
}

fn is_shell_safe(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    if escapeshellcmd(bytes) != bytes {
        return false;
    }
    for &b in bytes {
        if !(b.is_ascii_alphanumeric() || matches!(b, b'@' | b'_' | b'-' | b'.')) {
            return false;
        }
    }
    true
}

fn php_err(message: Vec<u8>) -> Thrown {
    Thrown {
        class: EXCEPTION,
        message: String::from_utf8_lossy(&message).into_owned(),
    }
}

impl MailerSession {
    pub fn new(exceptions: &Value, now: i64) -> Self {
        Self {
            mailer: MailerObject::new(exceptions),
            smtp: None,
            oauth: None,
            output: Vec::new(),
            mail_calls: Vec::new(),
            mail_result: true,
            now,
        }
    }

    fn exceptions(&self) -> bool {
        self.mailer.get("exceptions").to_bool()
    }

    fn set_error(&mut self, message: &[u8]) {
        let mut msg = message.to_vec();
        if self.mailer.get("Mailer").to_string_bytes() == b"smtp"
            && let Some(ref smtp) = self.smtp
            && let Value::Array(lasterror) = smtp.get_error()
        {
            let err = lasterror
                .get_bytes(b"error")
                .map(Value::to_string_bytes)
                .unwrap_or_default();
            if !err.is_empty() && err != b"0" {
                msg.push(b' ');
                msg.extend_from_slice(&self.mailer.lang(b"smtp_error"));
                msg.extend_from_slice(&err);
                for (field, lang_key) in [
                    (&b"detail"[..], &b"smtp_detail"[..]),
                    (&b"smtp_code"[..], &b"smtp_code"[..]),
                    (&b"smtp_code_ex"[..], &b"smtp_code_ex"[..]),
                ] {
                    let val = lasterror
                        .get_bytes(field)
                        .map(Value::to_string_bytes)
                        .unwrap_or_default();
                    if !val.is_empty() && val != b"0" {
                        msg.push(b' ');
                        msg.extend_from_slice(&self.mailer.lang(lang_key));
                        msg.extend_from_slice(&val);
                    }
                }
            }
        }
        self.mailer.set_error(&msg);
    }

    fn encode_header(&self, text: &[u8]) -> R<Vec<u8>> {
        let charset = self.mailer.get("CharSet");
        let mailer = self.mailer.get("Mailer");
        let use_smtputf8 = self.mailer.get("UseSMTPUTF8");
        let props = lib::HeaderProps {
            charset: &charset,
            mailer: &mailer,
            use_smtputf8: &use_smtputf8,
        };
        lib::encode_header(&s(text), &s(b"text"), &props)
    }

    fn addr_format(&self, addr: &Value) -> R<Vec<u8>> {
        let charset = self.mailer.get("CharSet");
        let mailer = self.mailer.get("Mailer");
        let use_smtputf8 = self.mailer.get("UseSMTPUTF8");
        let props = lib::HeaderProps {
            charset: &charset,
            mailer: &mailer,
            use_smtputf8: &use_smtputf8,
        };
        lib::addr_format(addr, &props)
    }

    fn addr_append(&self, kind: &[u8], addr: &Value) -> R<Vec<u8>> {
        let charset = self.mailer.get("CharSet");
        let mailer = self.mailer.get("Mailer");
        let use_smtputf8 = self.mailer.get("UseSMTPUTF8");
        let props = lib::HeaderProps {
            charset: &charset,
            mailer: &mailer,
            use_smtputf8: &use_smtputf8,
        };
        lib::addr_append(&s(kind), addr, &props)
    }

    fn edebug(&mut self, text: &[u8]) {
        if self.mailer.get("SMTPDebug").to_int() <= 0 {
            return;
        }
        let mut tmp = Smtp::new();
        tmp.do_debug = self.mailer.get("SMTPDebug");
        tmp.debugoutput = self.mailer.get("Debugoutput");
        tmp.edebug(text, 1, self.now);
        self.output.extend_from_slice(&tmp.output);
    }

    /// `__destruct()`
    pub fn destruct(&mut self) {
        self.smtp_close();
    }

    /// `setOAuth( OAuthTokenProvider $oauth )`
    pub fn set_oauth(&mut self, oauth: StaticOAuthProvider) {
        self.oauth = Some(oauth);
        self.mailer.assign("oauth", Value::Bool(true));
    }

    /// `getSMTPInstance()`
    pub fn get_smtp_instance(&mut self) -> &mut Smtp {
        if self.smtp.is_none() {
            self.smtp = Some(Smtp::new());
            self.mailer.assign("smtp", Value::Bool(true));
        }
        self.smtp.as_mut().expect("smtp initialized")
    }

    /// `setSMTPInstance( SMTP $smtp )`
    pub fn set_smtp_instance(&mut self, smtp: Smtp) {
        self.smtp = Some(smtp);
        self.mailer.assign("smtp", Value::Bool(true));
    }

    /// `smtpClose()`
    pub fn smtp_close(&mut self) {
        let now = self.now;
        if let Some(ref mut smtp) = self.smtp
            && smtp.connected(now)
        {
            smtp.quit(true, now);
            smtp.close(now);
            self.output
                .extend_from_slice(&std::mem::take(&mut smtp.output));
        }
    }

    /// `getSmtpErrorMessage( $base_key )`
    pub fn get_smtp_error_message(&mut self, base_key: &[u8]) -> Vec<u8> {
        let mut msg = self.mailer.lang(base_key);
        let err = self
            .smtp
            .as_ref()
            .map(Smtp::get_error)
            .unwrap_or(Value::Null);
        if let Value::Array(arr) = err {
            let e = arr
                .get_bytes(b"error")
                .map(Value::to_string_bytes)
                .unwrap_or_default();
            if !e.is_empty() && e != b"0" {
                msg.push(b' ');
                msg.extend_from_slice(&e);
                let d = arr
                    .get_bytes(b"detail")
                    .map(Value::to_string_bytes)
                    .unwrap_or_default();
                if !d.is_empty() && d != b"0" {
                    msg.push(b' ');
                    msg.extend_from_slice(&d);
                }
            }
        }
        msg
    }

    /// `DKIM_Sign( $signHeader )`
    pub fn dkim_sign(&mut self, sign_header: &[u8]) -> R<Vec<u8>> {
        let priv_str = self.mailer.get("DKIM_private_string").to_string_bytes();
        let key_bytes = if !priv_str.is_empty() && priv_str != b"0" {
            priv_str
        } else {
            let path = self.mailer.get("DKIM_private").to_string_bytes();
            match std::fs::read(String::from_utf8_lossy(&path).as_ref()) {
                Ok(b) => b,
                Err(_) => return Ok(Vec::new()),
            }
        };
        let Ok(key_file) = TempKeyFile::create(&key_bytes) else {
            return Ok(Vec::new());
        };
        let pass = self.mailer.get("DKIM_passphrase").to_string_bytes();
        let mut cmd = Command::new("openssl");
        cmd.arg("dgst")
            .arg("-sha256")
            .arg("-sign")
            .arg(key_file.path());
        if !pass.is_empty() {
            cmd.arg("-passin").arg("env:WPRS_DKIM_PASS");
            cmd.env("WPRS_DKIM_PASS", String::from_utf8_lossy(&pass).as_ref());
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let sig = match cmd.spawn() {
            Ok(mut child) => {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(sign_header);
                }
                match child.wait_with_output() {
                    Ok(out) if out.status.success() => STANDARD.encode(&out.stdout).into_bytes(),
                    _ => Vec::new(),
                }
            }
            Err(_) => Vec::new(),
        };
        drop(key_file);
        Ok(sig)
    }

    /// `DKIM_Add( $headers_line, $subject, $body )`
    pub fn dkim_add(&mut self, headers_line: &[u8], subject: &[u8], body: &[u8]) -> R<Vec<u8>> {
        let le = self.mailer.le.clone();
        let auto_sign: &[&[u8]] = &[
            b"from",
            b"to",
            b"cc",
            b"date",
            b"subject",
            b"reply-to",
            b"message-id",
            b"content-type",
            b"mime-version",
            b"x-mailer",
        ];
        let mut hline = headers_line.to_vec();
        let has_subject = hline.windows(7).any(|w| w.eq_ignore_ascii_case(b"subject"));
        if !has_subject {
            hline.extend_from_slice(b"Subject: ");
            hline.extend_from_slice(subject);
            hline.extend_from_slice(&le);
        }
        let header_lines = split_bytes(&hline, &le);
        let mut current_label: Vec<u8> = Vec::new();
        let mut current_value: Vec<u8> = Vec::new();
        let mut parsed: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        let count = header_lines.len();
        for (idx, line) in header_lines.iter().enumerate() {
            if let Ok(Some(g)) = pcre::preg_match(br"/^([^ \t]*?)(?::[ \t]*)(.*)$/", line) {
                if !current_label.is_empty() {
                    parsed.push((current_label.clone(), current_value.clone()));
                }
                current_label = g
                    .get(1)
                    .and_then(|x| *x)
                    .map(|(a, b)| line[a..b].to_vec())
                    .unwrap_or_default();
                current_value = g
                    .get(2)
                    .and_then(|x| *x)
                    .map(|(a, b)| line[a..b].to_vec())
                    .unwrap_or_default();
            } else if let Ok(Some(g)) = pcre::preg_match(br"/^[ \t]+(.*)$/", line)
                && let Some(Some((a, b))) = g.get(1)
            {
                current_value.push(b' ');
                current_value.extend_from_slice(&line[*a..*b]);
            }
            if idx + 1 >= count {
                parsed.push((current_label.clone(), current_value.clone()));
            }
        }

        let copy_fields = self.mailer.get("DKIM_copyHeaderFields").to_bool();
        let extra_headers: Vec<Vec<u8>> = match self.mailer.get("DKIM_extraHeaders") {
            Value::Array(a) => a.iter().map(|(_, v)| v.to_string_bytes()).collect(),
            _ => Vec::new(),
        };
        let custom_headers: Vec<Vec<u8>> = match self.mailer.get("CustomHeader") {
            Value::Array(a) => a
                .iter()
                .filter_map(|(_, v)| match v {
                    Value::Array(pair) => pair.get(&Key::Int(0)).map(Value::to_string_bytes),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };

        let mut copied: Vec<Vec<u8>> = Vec::new();
        let mut sign_keys: Vec<Vec<u8>> = Vec::new();
        let mut sign_vals: Vec<Vec<u8>> = Vec::new();

        for (label, value) in &parsed {
            let lower: Vec<u8> = label.iter().map(u8::to_ascii_lowercase).collect();
            let include = if auto_sign.contains(&lower.as_slice()) {
                true
            } else {
                extra_headers.contains(label) && custom_headers.contains(label)
            };
            if include {
                sign_keys.push(label.clone());
                let mut hv = label.clone();
                hv.extend_from_slice(b": ");
                hv.extend_from_slice(value);
                sign_vals.push(hv);
                if copy_fields {
                    let qp = lib::dkim_qp(&s(value))?;
                    let mut c = label.clone();
                    c.push(b':');
                    for &b in &qp {
                        if b == b'|' {
                            c.extend_from_slice(b"=7C");
                        } else {
                            c.push(b);
                        }
                    }
                    copied.push(c);
                }
            }
        }

        let mut copied_header_fields = Vec::new();
        if copy_fields && !copied.is_empty() {
            copied_header_fields.extend_from_slice(b" z=");
            let mut sep_fws = le.clone();
            sep_fws.extend_from_slice(FWS);
            for (i, ch) in copied.iter().enumerate() {
                if i > 0 {
                    copied_header_fields.extend_from_slice(&le);
                    copied_header_fields.extend_from_slice(b" |");
                }
                if ch.len() > STD_LINE_LENGTH - 3 {
                    let cs = chunk_split(ch, STD_LINE_LENGTH - 3, &sep_fws);
                    let trim_len = cs.len().saturating_sub(sep_fws.len());
                    copied_header_fields.extend_from_slice(&cs[..trim_len]);
                } else {
                    copied_header_fields.extend_from_slice(ch);
                }
            }
            copied_header_fields.push(b';');
            copied_header_fields.extend_from_slice(&le);
        }

        let mut header_keys = b" h=".to_vec();
        for (i, k) in sign_keys.iter().enumerate() {
            if i > 0 {
                header_keys.push(b':');
            }
            header_keys.extend_from_slice(k);
        }
        header_keys.push(b';');
        header_keys.extend_from_slice(&le);

        let mut header_values = Vec::new();
        for (i, hv) in sign_vals.iter().enumerate() {
            if i > 0 {
                header_values.extend_from_slice(&le);
            }
            header_values.extend_from_slice(hv);
        }

        let body_c = lib::dkim_body_c(&s(body))?;
        let dkim_b64 = STANDARD.encode(Sha256::digest(&body_c));
        let identity = self.mailer.get("DKIM_identity").to_string_bytes();
        let mut ident = Vec::new();
        if !identity.is_empty() {
            ident.extend_from_slice(b" i=");
            ident.extend_from_slice(&identity);
            ident.push(b';');
            ident.extend_from_slice(&le);
        }

        let mut dkim_sig_hdr = b"DKIM-Signature: v=1; d=".to_vec();
        dkim_sig_hdr.extend_from_slice(&self.mailer.get("DKIM_domain").to_string_bytes());
        dkim_sig_hdr.extend_from_slice(b"; s=");
        dkim_sig_hdr.extend_from_slice(&self.mailer.get("DKIM_selector").to_string_bytes());
        dkim_sig_hdr.push(b';');
        dkim_sig_hdr.extend_from_slice(&le);
        dkim_sig_hdr.extend_from_slice(
            format!(
                " a=rsa-sha256; q=dns/txt; t={}; c=relaxed/simple;",
                self.now
            )
            .as_bytes(),
        );
        dkim_sig_hdr.extend_from_slice(&le);
        dkim_sig_hdr.extend_from_slice(&header_keys);
        dkim_sig_hdr.extend_from_slice(&ident);
        dkim_sig_hdr.extend_from_slice(&copied_header_fields);
        dkim_sig_hdr.extend_from_slice(b" bh=");
        dkim_sig_hdr.extend_from_slice(dkim_b64.as_bytes());
        dkim_sig_hdr.push(b';');
        dkim_sig_hdr.extend_from_slice(&le);
        dkim_sig_hdr.extend_from_slice(b" b=");

        let mut to_canon = header_values;
        to_canon.extend_from_slice(&le);
        to_canon.extend_from_slice(&dkim_sig_hdr);
        let canon = lib::dkim_header_c(&s(&to_canon))?;
        let raw_sig = self.dkim_sign(&canon)?;
        let mut sep_fws = le.clone();
        sep_fws.extend_from_slice(FWS);
        let split_sig = chunk_split(&raw_sig, STD_LINE_LENGTH - 3, &sep_fws);
        let sig_trimmed = php_trim(&split_sig).to_vec();

        dkim_sig_hdr.extend_from_slice(&sig_trimmed);
        lib::normalize_breaks(&s(&dkim_sig_hdr), &s(&le))
    }

    /// `mailPassthru( $to, $subject, $body, $header, $params )`
    pub fn mail_passthru(
        &mut self,
        to: &[u8],
        subject: &[u8],
        body: &[u8],
        header: &[u8],
        params: Option<&[u8]>,
    ) -> R<bool> {
        let secured = lib::secure_header(&s(subject))?;
        let encoded_subject = self.encode_header(&secured)?;
        self.edebug(b"Sending with mail()");
        let sendmail_path = self.mailer.ini_sendmail_path.clone();
        let mut p_line = b"Sendmail path: ".to_vec();
        p_line.extend_from_slice(&sendmail_path);
        self.edebug(&p_line);
        let mut s_line = b"Envelope sender: ".to_vec();
        s_line.extend_from_slice(&self.mailer.get("Sender").to_string_bytes());
        self.edebug(&s_line);
        let mut t_line = b"To: ".to_vec();
        t_line.extend_from_slice(to);
        self.edebug(&t_line);
        let mut sub_line = b"Subject: ".to_vec();
        sub_line.extend_from_slice(&encoded_subject);
        self.edebug(&sub_line);
        let mut h_line = b"Headers: ".to_vec();
        h_line.extend_from_slice(header);
        self.edebug(&h_line);

        let use_opts = self.mailer.get("UseSendmailOptions").to_bool();
        let passed_params = match params {
            Some(p) if use_opts => {
                let mut ap = b"Additional params: ".to_vec();
                ap.extend_from_slice(p);
                self.edebug(&ap);
                Some(p.to_vec())
            }
            _ => None,
        };
        self.mail_calls.push(MailCall {
            to: to.to_vec(),
            subject: encoded_subject,
            body: body.to_vec(),
            header: header.to_vec(),
            params: passed_params,
        });
        let result = self.mail_result;
        self.edebug(if result {
            b"Result: true"
        } else {
            b"Result: false"
        });
        Ok(result)
    }

    /// `mailSend( $header, $body )`
    pub fn mail_send(&mut self, header: &[u8], body: &[u8]) -> R<bool> {
        let le = self.mailer.le.clone();
        let mut hdr = lib::strip_trailing_wsp(&s(header))?;
        hdr.extend_from_slice(&le);
        hdr.extend_from_slice(&le);

        let mut to_arr: Vec<Vec<u8>> = Vec::new();
        if let Value::Array(to_list) = self.mailer.get("to") {
            for (_, addr) in to_list.iter() {
                to_arr.push(self.addr_format(addr)?);
            }
        }
        let joined = join_bytes(&to_arr, b", ");
        let mut to = php_trim(&joined).to_vec();
        if to.is_empty() {
            to = b"undisclosed-recipients:;".to_vec();
        }

        let mut params: Option<Vec<u8>> = None;
        let sender = self.mailer.get("Sender").to_string_bytes();
        if !sender.is_empty()
            && sender != b"0"
            && self
                .mailer
                .validate_address(&Value::String(sender.clone()), &Value::Null)?
                .to_bool()
        {
            let sp = self.mailer.ini_sendmail_path.clone();
            if is_shell_safe(&sender) && !sp.windows(3).any(|w| w == b" -f") {
                let mut p = b"-f".to_vec();
                p.extend_from_slice(&sender);
                params = Some(p);
            }
        }

        let subject = self.mailer.get("Subject").to_string_bytes();
        let single_to = self.mailer.get("SingleTo").to_bool();
        let mut result = false;
        if single_to && to_arr.len() > 1 {
            for to_addr in &to_arr {
                result = self.mail_passthru(to_addr, &subject, body, &hdr, params.as_deref())?;
            }
        } else {
            result = self.mail_passthru(&to, &subject, body, &hdr, params.as_deref())?;
        }
        if !result {
            let msg = self.mailer.lang(b"instantiate");
            return Err(php_err(msg));
        }
        Ok(true)
    }

    /// `sendmailSend( $header, $body )`
    pub fn sendmail_send(&mut self, header: &[u8], body: &[u8]) -> R<bool> {
        let mailer_kind = self.mailer.get("Mailer").to_string_bytes();
        if mailer_kind == b"qmail" {
            self.edebug(b"Sending with qmail");
        } else {
            self.edebug(b"Sending with sendmail");
        }
        let le = self.mailer.le.clone();
        let mut hdr = lib::strip_trailing_wsp(&s(header))?;
        hdr.extend_from_slice(&le);
        hdr.extend_from_slice(&le);

        let sender = self.mailer.get("Sender").to_string_bytes();
        let mut sendmail_args: Vec<Vec<u8>> = Vec::new();
        if !sender.is_empty()
            && sender != b"0"
            && self
                .mailer
                .validate_address(&Value::String(sender.clone()), &Value::Null)?
                .to_bool()
            && is_shell_safe(&sender)
        {
            let mut a = b"-f".to_vec();
            a.extend_from_slice(&sender);
            sendmail_args.push(a);
        }
        if mailer_kind != b"qmail" {
            sendmail_args.push(b"-i".to_vec());
            sendmail_args.push(b"-t".to_vec());
        }
        let sendmail_bin = self.mailer.get("Sendmail").to_string_bytes();
        let mut cmd_bytes = escapeshellcmd(&sendmail_bin);
        if !sendmail_args.is_empty() {
            cmd_bytes.push(b' ');
            cmd_bytes.extend_from_slice(&join_bytes(&sendmail_args, b" "));
        }
        let sendmail_cmd = php_trim(&cmd_bytes).to_vec();

        let mut l1 = b"Sendmail path: ".to_vec();
        l1.extend_from_slice(&sendmail_bin);
        self.edebug(&l1);
        let mut l2 = b"Sendmail command: ".to_vec();
        l2.extend_from_slice(&sendmail_cmd);
        self.edebug(&l2);
        let mut l3 = b"Envelope sender: ".to_vec();
        l3.extend_from_slice(&sender);
        self.edebug(&l3);
        let mut l4 = b"Headers: ".to_vec();
        l4.extend_from_slice(&hdr);
        self.edebug(&l4);

        let run_one = |prefix: Option<&[u8]>| -> i32 {
            // Execute sendmail directly without a shell; split Sendmail path on whitespace
            // and pass flags as argv entries so shell metacharacters are never interpreted.
            let Some((program, argv)) = parse_sendmail_argv(&sendmail_bin, &sendmail_args) else {
                return -1;
            };
            let Ok(mut child) = Command::new(&program)
                .args(&argv)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            else {
                return -1;
            };
            if let Some(mut stdin) = child.stdin.take() {
                if let Some(p) = prefix {
                    let _ = stdin.write_all(p);
                }
                let _ = stdin.write_all(&hdr);
                let _ = stdin.write_all(body);
            }
            child.wait().ok().and_then(|s| s.code()).unwrap_or(-1)
        };

        if self.mailer.get("SingleTo").to_bool() {
            let list: Vec<Vec<u8>> = match self.mailer.get("SingleToArray") {
                Value::Array(a) => a.iter().map(|(_, v)| v.to_string_bytes()).collect(),
                _ => Vec::new(),
            };
            for to_addr in list {
                let mut to_line = b"To: ".to_vec();
                to_line.extend_from_slice(&to_addr);
                self.edebug(&to_line);
                to_line.push(b'\n');
                let code = run_one(Some(&to_line));
                self.edebug(if code == 0 {
                    b"Result: true"
                } else {
                    b"Result: false"
                });
                if code != 0 {
                    let mut msg = self.mailer.lang(b"execute");
                    msg.extend_from_slice(&sendmail_bin);
                    return Err(php_err(msg));
                }
            }
        } else {
            let code = run_one(None);
            self.edebug(if code == 0 {
                b"Result: true"
            } else {
                b"Result: false"
            });
            if code != 0 {
                let mut msg = self.mailer.lang(b"execute");
                msg.extend_from_slice(&sendmail_bin);
                return Err(php_err(msg));
            }
        }
        Ok(true)
    }

    /// `smtpConnect( $options = null )`
    pub fn smtp_connect(&mut self, _options: Option<&Value>) -> R<bool> {
        let now = self.now;
        self.get_smtp_instance();
        if self.smtp.as_mut().unwrap().connected(now) {
            return Ok(true);
        }
        let timeout = self.mailer.get("Timeout");
        let debug_lvl = self.mailer.get("SMTPDebug");
        let debug_out = self.mailer.get("Debugoutput");
        let do_verp = self.mailer.get("do_verp");
        let use_utf8 = self.mailer.get("UseSMTPUTF8");
        {
            let smtp = self.smtp.as_mut().unwrap();
            smtp.set_timeout(timeout);
            smtp.set_debug_level(debug_lvl);
            smtp.set_debug_output(debug_out);
            smtp.set_verp(do_verp);
            smtp.set_smtputf8(use_utf8);
        }
        if matches!(self.mailer.get("Host"), Value::Null) {
            self.mailer.assign("Host", s(b"localhost"));
        }
        let host_prop = self.mailer.get("Host").to_string_bytes();
        let default_port = self.mailer.get("Port").to_int();
        let timeout_i = self.mailer.get("Timeout").to_int();
        let smtp_secure = self.mailer.get("SMTPSecure").to_string_bytes();
        let auto_tls = self.mailer.get("SMTPAutoTLS").to_bool();
        let smtp_auth = self.mailer.get("SMTPAuth").to_bool();
        let username = self.mailer.get("Username").to_string_bytes();
        let password = self.mailer.get("Password").to_string_bytes();
        let auth_type = self.mailer.get("AuthType").to_string_bytes();
        let helo_prop = self.mailer.get("Helo").to_string_bytes();

        let mut last_exception: Option<Thrown> = None;
        for hostentry in host_prop.split(|&b| b == b';') {
            let trimmed = php_trim(hostentry);
            let Ok(Some(groups)) =
                pcre::preg_match(br"/^(?:(ssl|tls):\/\/)?(.+?)(?::(\d+))?$/", trimmed)
            else {
                let mut msg = self.mailer.lang(b"invalid_hostentry");
                msg.push(b' ');
                msg.extend_from_slice(trimmed);
                self.edebug(&msg);
                continue;
            };
            let scheme = groups
                .get(1)
                .and_then(|g| *g)
                .map(|(a, b)| &trimmed[a..b])
                .unwrap_or(b"");
            let host = groups
                .get(2)
                .and_then(|g| *g)
                .map(|(a, b)| &trimmed[a..b])
                .unwrap_or(b"");
            let port_bytes = groups.get(3).and_then(|g| *g).map(|(a, b)| &trimmed[a..b]);

            if !is_valid_host(&s(host))? {
                let mut msg = self.mailer.lang(b"invalid_host");
                msg.push(b' ');
                msg.extend_from_slice(host);
                self.edebug(&msg);
                continue;
            }
            let mut prefix: &[u8] = b"";
            let mut secure = smtp_secure.clone();
            let mut tls = smtp_secure == b"tls";
            if scheme == b"ssl" || (scheme.is_empty() && smtp_secure == b"ssl") {
                prefix = b"ssl://";
                tls = false;
                secure = b"ssl".to_vec();
            } else if scheme == b"tls" {
                tls = true;
                secure = b"tls".to_vec();
            }
            let mut port = default_port;
            if let Some(pb) = port_bytes
                && let Ok(p) = std::str::from_utf8(pb).unwrap_or("").parse::<i64>()
                && p > 0
                && p < 65536
            {
                port = p;
            }
            let mut full_host = prefix.to_vec();
            full_host.extend_from_slice(host);
            let connected =
                self.smtp
                    .as_mut()
                    .unwrap()
                    .connect(&full_host, Some(port), timeout_i, None, now);
            self.output
                .extend_from_slice(&std::mem::take(&mut self.smtp.as_mut().unwrap().output));
            if connected {
                let hello = if !helo_prop.is_empty() && helo_prop != b"0" {
                    helo_prop.clone()
                } else {
                    self.mailer.server_hostname()?
                };
                let step: R<()> = (|| {
                    self.smtp.as_mut().unwrap().hello(&hello, now);
                    if auto_tls
                        && host_prop != b"localhost"
                        && secure != b"ssl"
                        && self
                            .smtp
                            .as_mut()
                            .unwrap()
                            .get_server_ext(&s(b"STARTTLS"))
                            .to_bool()
                    {
                        tls = true;
                    }
                    if tls {
                        if !self.smtp.as_mut().unwrap().start_tls(now) {
                            let message = self.get_smtp_error_message(b"connect_host");
                            return Err(php_err(message));
                        }
                        self.smtp.as_mut().unwrap().hello(&hello, now);
                    }
                    if smtp_auth {
                        let at = if auth_type.is_empty() {
                            None
                        } else {
                            Some(auth_type.as_slice())
                        };
                        let oauth_ref = self
                            .oauth
                            .as_mut()
                            .map(|p| p as &mut dyn crate::oauth::OAuthTokenProvider);
                        let ok = self
                            .smtp
                            .as_mut()
                            .unwrap()
                            .authenticate(&username, &password, at, oauth_ref, now)?;
                        if !ok {
                            return Err(php_err(self.mailer.lang(b"authenticate")));
                        }
                    }
                    Ok(())
                })();
                self.output
                    .extend_from_slice(&std::mem::take(&mut self.smtp.as_mut().unwrap().output));
                match step {
                    Ok(()) => return Ok(true),
                    Err(exc) => {
                        self.edebug(exc.message.as_bytes());
                        last_exception = Some(exc);
                        self.smtp.as_mut().unwrap().quit(true, now);
                        self.output.extend_from_slice(&std::mem::take(
                            &mut self.smtp.as_mut().unwrap().output,
                        ));
                    }
                }
            }
        }
        self.smtp.as_mut().unwrap().close(now);
        self.output
            .extend_from_slice(&std::mem::take(&mut self.smtp.as_mut().unwrap().output));
        if self.exceptions() {
            if let Some(exc) = last_exception {
                return Err(exc);
            }
            let message = self.get_smtp_error_message(b"connect_host");
            return Err(php_err(message));
        }
        Ok(false)
    }

    /// `smtpSend( $header, $body )`
    pub fn smtp_send(&mut self, header: &[u8], body: &[u8]) -> R<bool> {
        let now = self.now;
        let le = self.mailer.le.clone();
        let mut hdr = lib::strip_trailing_wsp(&s(header))?;
        hdr.extend_from_slice(&le);
        hdr.extend_from_slice(&le);

        let opts = self.mailer.get("SMTPOptions");
        if !self.smtp_connect(Some(&opts))? {
            return Err(php_err(self.mailer.lang(b"smtp_connect_failed")));
        }
        if self.mailer.get("UseSMTPUTF8").to_bool()
            && !self
                .smtp
                .as_mut()
                .unwrap()
                .get_server_ext(&s(b"SMTPUTF8"))
                .to_bool()
        {
            return Err(php_err(self.mailer.lang(b"no_smtputf8")));
        }
        let sender = self.mailer.get("Sender").to_string_bytes();
        let smtp_from = if sender.is_empty() {
            self.mailer.get("From").to_string_bytes()
        } else {
            sender
        };
        if let Value::Array(xc) = self.mailer.get("SMTPXClient")
            && !xc.is_empty()
        {
            self.smtp.as_mut().unwrap().xclient(&xc, now);
        }
        if !self.smtp.as_mut().unwrap().mail(&smtp_from, now) {
            let err_arr = self.smtp.as_ref().unwrap().get_error();
            let joined = match err_arr {
                Value::Array(a) => {
                    let parts: Vec<Vec<u8>> = a.iter().map(|(_, v)| v.to_string_bytes()).collect();
                    join_bytes(&parts, b",")
                }
                _ => Vec::new(),
            };
            let mut msg = self.mailer.lang(b"from_failed");
            msg.extend_from_slice(&smtp_from);
            msg.extend_from_slice(b" : ");
            msg.extend_from_slice(&joined);
            self.set_error(&msg);
            self.output
                .extend_from_slice(&std::mem::take(&mut self.smtp.as_mut().unwrap().output));
            return Err(php_err(self.mailer.get("ErrorInfo").to_string_bytes()));
        }

        let dsn = self.mailer.get("dsn").to_string_bytes();
        let mut bad_rcpt: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        for group_name in ["to", "cc", "bcc"] {
            if let Value::Array(group) = self.mailer.get(group_name) {
                for (_, entry) in group.iter() {
                    if let Value::Array(pair) = entry {
                        let addr = pair
                            .get(&Key::Int(0))
                            .map(Value::to_string_bytes)
                            .unwrap_or_default();
                        if !self.smtp.as_mut().unwrap().recipient(&addr, &dsn, now) {
                            let detail = match self.smtp.as_ref().unwrap().get_error() {
                                Value::Array(a) => a
                                    .get_bytes(b"detail")
                                    .map(Value::to_string_bytes)
                                    .unwrap_or_default(),
                                _ => Vec::new(),
                            };
                            bad_rcpt.push((addr, detail));
                        }
                    }
                }
            }
        }

        let all_rcpt_count = array_len(&self.mailer.get("all_recipients"));
        if all_rcpt_count > bad_rcpt.len() {
            let mut full = hdr;
            full.extend_from_slice(body);
            if !self.smtp.as_mut().unwrap().data(&full, now) {
                self.output
                    .extend_from_slice(&std::mem::take(&mut self.smtp.as_mut().unwrap().output));
                return Err(php_err(self.mailer.lang(b"data_not_accepted")));
            }
        }

        if self.mailer.get("SMTPKeepAlive").to_bool() {
            self.smtp.as_mut().unwrap().reset(now);
        } else {
            self.smtp.as_mut().unwrap().quit(true, now);
            self.smtp.as_mut().unwrap().close(now);
        }
        self.output
            .extend_from_slice(&std::mem::take(&mut self.smtp.as_mut().unwrap().output));

        if !bad_rcpt.is_empty() {
            let mut errstr = Vec::new();
            for (addr, detail) in bad_rcpt {
                errstr.extend_from_slice(&addr);
                errstr.extend_from_slice(b": ");
                errstr.extend_from_slice(&detail);
            }
            let mut msg = self.mailer.lang(b"recipients_failed");
            msg.extend_from_slice(&errstr);
            return Err(php_err(msg));
        }
        Ok(true)
    }

    /// `preSend()`
    pub fn pre_send(&mut self) -> R<bool> {
        let mailer_kind = self.mailer.get("Mailer").to_string_bytes();
        if mailer_kind == b"smtp" || mailer_kind == b"mail" {
            self.mailer.le = CRLF.to_vec();
        } else {
            self.mailer.le = b"\n".to_vec();
        }

        let inner: R<bool> = (|| {
            self.mailer.assign("error_count", Value::Int(0));
            self.mailer.assign("mailHeader", s(b""));

            let charset_lower: Vec<u8> = self
                .mailer
                .get("CharSet")
                .to_string_bytes()
                .iter()
                .map(u8::to_ascii_lowercase)
                .collect();
            if charset_lower == b"utf-8" {
                let rq = self.mailer.get("RecipientsQueue");
                let rpq = self.mailer.get("ReplyToQueue");
                let all_keys = match self.mailer.get("all_recipients") {
                    Value::Array(a) => {
                        let mut karr = PhpArray::new();
                        for (i, (k, _)) in a.iter().enumerate() {
                            let kb = match k {
                                Key::String(b) => b.clone(),
                                Key::Int(n) => n.to_string().into_bytes(),
                            };
                            karr.insert(Key::Int(i as i64), Value::String(kb));
                        }
                        Value::Array(karr)
                    }
                    _ => Value::Array(PhpArray::new()),
                };
                let from = self.mailer.get("From");
                let has_u = self
                    .mailer
                    .call("anyAddressHasUnicodeLocalPart", &[rq])?
                    .to_bool()
                    || self
                        .mailer
                        .call("anyAddressHasUnicodeLocalPart", &[all_keys])?
                        .to_bool()
                    || self
                        .mailer
                        .call("anyAddressHasUnicodeLocalPart", &[rpq])?
                        .to_bool()
                    || self
                        .mailer
                        .call("addressHasUnicodeLocalPart", &[from])?
                        .to_bool();
                if has_u {
                    self.mailer.assign("UseSMTPUTF8", Value::Bool(true));
                }
            }

            let use_utf8 = self.mailer.get("UseSMTPUTF8").to_bool();
            let mut queued: Vec<(Value, Value, Value)> = Vec::new();
            for qname in ["RecipientsQueue", "ReplyToQueue"] {
                if let Value::Array(a) = self.mailer.get(qname) {
                    for (_, v) in a.iter() {
                        if let Value::Array(p) = v {
                            let p0 = p.get(&Key::Int(0)).cloned().unwrap_or(Value::Null);
                            let p1 = p.get(&Key::Int(1)).cloned().unwrap_or(Value::Null);
                            let p2 = p.get(&Key::Int(2)).cloned().unwrap_or(s(b""));
                            queued.push((p0, p1, p2));
                        }
                    }
                }
            }
            for (kind, mut addr, name) in queued {
                if !use_utf8 {
                    addr = self.mailer.punyencode_address(&addr)?;
                }
                self.mailer.add_an_address(&kind, &addr, &name)?;
            }

            let total_rcpts = array_len(&self.mailer.get("to"))
                + array_len(&self.mailer.get("cc"))
                + array_len(&self.mailer.get("bcc"));
            if total_rcpts < 1 {
                return Err(php_err(self.mailer.lang(b"provide_address")));
            }

            for kind in ["From", "Sender", "ConfirmReadingTo"] {
                let v = self.mailer.get(kind);
                if matches!(v, Value::Null) {
                    self.mailer.assign(kind, s(b""));
                    continue;
                }
                let trimmed = php_trim(&v.to_string_bytes()).to_vec();
                self.mailer.assign(kind, Value::String(trimmed.clone()));
                if trimmed.is_empty() || trimmed == b"0" {
                    continue;
                }
                let puny = self.mailer.punyencode_address(&Value::String(trimmed))?;
                self.mailer.assign(kind, puny.clone());
                if !self.mailer.validate_address(&puny, &Value::Null)?.to_bool() {
                    let mut msg = self.mailer.lang(b"invalid_address");
                    msg.extend_from_slice(b" (");
                    msg.extend_from_slice(kind.as_bytes());
                    msg.extend_from_slice(b"): ");
                    msg.extend_from_slice(&puny.to_string_bytes());
                    self.mailer.set_error(&msg);
                    self.edebug(&msg);
                    if self.exceptions() {
                        return Err(php_err(msg));
                    }
                    return Ok(false);
                }
            }

            if self.mailer.call("alternativeExists", &[])?.to_bool() {
                self.mailer
                    .assign("ContentType", s(b"multipart/alternative"));
            }
            self.mailer.set_message_type();

            if !self.mailer.get("AllowEmpty").to_bool() && is_empty(&self.mailer.get("Body")) {
                return Err(php_err(self.mailer.lang(b"empty_message")));
            }

            let subj = php_trim(&self.mailer.get("Subject").to_string_bytes()).to_vec();
            self.mailer.assign("Subject", Value::String(subj.clone()));

            self.mailer.assign("MIMEHeader", s(b""));
            let mime_body = self.mailer.create_body()?;
            self.mailer
                .assign("MIMEBody", Value::String(mime_body.clone()));
            let temp_headers = self.mailer.get("MIMEHeader").to_string_bytes();
            let mut mime_header = self.mailer.create_header()?;
            mime_header.extend_from_slice(&temp_headers);
            self.mailer
                .assign("MIMEHeader", Value::String(mime_header.clone()));

            let mut mail_header = Vec::new();
            if mailer_kind == b"mail" {
                let to_val = self.mailer.get("to");
                if array_len(&to_val) > 0 {
                    mail_header.extend_from_slice(&self.addr_append(b"To", &to_val)?);
                } else {
                    mail_header.extend_from_slice(&lib::header_line(
                        &s(b"To"),
                        &s(b"undisclosed-recipients:;"),
                    ));
                }
                let enc_sub = self.encode_header(&lib::secure_header(&s(&subj))?)?;
                mail_header
                    .extend_from_slice(&lib::header_line(&s(b"Subject"), &Value::String(enc_sub)));
                self.mailer
                    .assign("mailHeader", Value::String(mail_header.clone()));
            }

            let dkim_dom = self.mailer.get("DKIM_domain");
            let dkim_sel = self.mailer.get("DKIM_selector");
            let dkim_pstr = self.mailer.get("DKIM_private_string");
            let dkim_pfile = self.mailer.get("DKIM_private");
            let has_key = !is_empty(&dkim_pstr)
                || (!is_empty(&dkim_pfile)
                    && self
                        .mailer
                        .call("isPermittedPath", std::slice::from_ref(&dkim_pfile))?
                        .to_bool()
                    && std::path::Path::new(
                        String::from_utf8_lossy(&dkim_pfile.to_string_bytes()).as_ref(),
                    )
                    .exists());
            if !is_empty(&dkim_dom) && !is_empty(&dkim_sel) && has_key {
                let mut all_hdr = mime_header.clone();
                all_hdr.extend_from_slice(&mail_header);
                let enc_sub = self.encode_header(&lib::secure_header(&s(&subj))?)?;
                let header_dkim = self.dkim_add(&all_hdr, &enc_sub, &mime_body)?;
                let le = self.mailer.le.clone();
                let mut updated = lib::strip_trailing_wsp(&s(&mime_header))?;
                updated.extend_from_slice(&le);
                updated.extend_from_slice(&lib::normalize_breaks(&s(&header_dkim), &s(&le))?);
                updated.extend_from_slice(&le);
                self.mailer.assign("MIMEHeader", Value::String(updated));
            }
            Ok(true)
        })();

        match inner {
            Ok(v) => Ok(v),
            Err(exc) if exc.class == EXCEPTION => {
                self.set_error(exc.message.as_bytes());
                if self.exceptions() {
                    Err(exc)
                } else {
                    Ok(false)
                }
            }
            Err(other) => Err(other),
        }
    }

    /// `postSend()`
    pub fn post_send(&mut self) -> R<bool> {
        let mailer_kind = self.mailer.get("Mailer").to_string_bytes();
        let hdr = self.mailer.get("MIMEHeader").to_string_bytes();
        let body = self.mailer.get("MIMEBody").to_string_bytes();
        let res = match mailer_kind.as_slice() {
            b"sendmail" | b"qmail" => self.sendmail_send(&hdr, &body),
            b"smtp" => self.smtp_send(&hdr, &body),
            _ => self.mail_send(&hdr, &body),
        };
        match res {
            Ok(v) => Ok(v),
            Err(exc) if exc.class == EXCEPTION => {
                self.set_error(exc.message.as_bytes());
                self.edebug(exc.message.as_bytes());
                let now = self.now;
                if mailer_kind == b"smtp"
                    && self.mailer.get("SMTPKeepAlive").to_bool()
                    && let Some(ref mut smtp) = self.smtp
                    && smtp.connected(now)
                {
                    smtp.reset(now);
                    self.output
                        .extend_from_slice(&std::mem::take(&mut smtp.output));
                }
                if self.exceptions() {
                    Err(exc)
                } else {
                    Ok(false)
                }
            }
            Err(other) => Err(other),
        }
    }

    /// `send()`
    pub fn send(&mut self) -> R<bool> {
        let res: R<bool> = (|| {
            if !self.pre_send()? {
                return Ok(false);
            }
            self.post_send()
        })();
        match res {
            Ok(v) => Ok(v),
            Err(exc) if exc.class == EXCEPTION => {
                self.mailer.assign("mailHeader", s(b""));
                self.set_error(exc.message.as_bytes());
                if self.exceptions() {
                    Err(exc)
                } else {
                    Ok(false)
                }
            }
            Err(other) => Err(other),
        }
    }
}

fn split_bytes(haystack: &[u8], needle: &[u8]) -> Vec<Vec<u8>> {
    if needle.is_empty() {
        return vec![haystack.to_vec()];
    }
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i + needle.len() <= haystack.len() {
        if &haystack[i..i + needle.len()] == needle {
            out.push(haystack[start..i].to_vec());
            i += needle.len();
            start = i;
        } else {
            i += 1;
        }
    }
    out.push(haystack[start..].to_vec());
    out
}

fn join_bytes(parts: &[Vec<u8>], sep: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            out.extend_from_slice(sep);
        }
        out.extend_from_slice(p);
    }
    out
}

fn parse_sendmail_argv(
    sendmail_bin: &[u8],
    extra_args: &[Vec<u8>],
) -> Option<(String, Vec<String>)> {
    if sendmail_bin.contains(&0) || extra_args.iter().any(|a| a.contains(&0)) {
        return None;
    }
    let bin_str = std::str::from_utf8(sendmail_bin).ok()?;
    let mut parts = bin_str.split_ascii_whitespace();
    let program = parts.next()?.to_string();
    let mut argv: Vec<String> = parts.map(str::to_string).collect();
    for arg in extra_args {
        argv.push(std::str::from_utf8(arg).ok()?.to_string());
    }
    Some((program, argv))
}

struct TempKeyFile {
    path: std::path::PathBuf,
}

impl TempKeyFile {
    fn create(contents: &[u8]) -> std::io::Result<Self> {
        let temp_dir = std::env::temp_dir();
        for _ in 0..16 {
            let mut rnd = [0u8; 16];
            getrandom::fill(&mut rnd)
                .map_err(|e| std::io::Error::other(format!("getrandom failed: {e}")))?;
            let mut hex = String::with_capacity(32);
            for b in rnd {
                use std::fmt::Write as _;
                let _ = write!(&mut hex, "{b:02x}");
            }
            let path = temp_dir.join(format!("wprs-dkim-{hex}.pem"));
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            match opts.open(&path) {
                Ok(mut file) => {
                    let guard = Self { path };
                    file.write_all(contents)?;
                    return Ok(guard);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "failed to allocate unique DKIM temp file",
        ))
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for TempKeyFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dkim_temp_key_file_is_random_0600_and_cleaned_up() {
        let f1 = TempKeyFile::create(b"PRIVATE KEY 1").expect("create f1");
        let f2 = TempKeyFile::create(b"PRIVATE KEY 2").expect("create f2");
        assert_ne!(f1.path(), f2.path());
        let p1 = f1.path().to_path_buf();
        let p2 = f2.path().to_path_buf();
        let pid_prefix = format!("wprs-dkim-{}-", std::process::id());
        assert!(
            !p1.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&pid_prefix)
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p1).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        assert!(p1.exists());
        drop(f1);
        assert!(!p1.exists());
        drop(f2);
        assert!(!p2.exists());
    }

    #[cfg(unix)]
    #[test]
    fn sendmail_does_not_execute_shell_metacharacters() {
        let mut rnd = [0u8; 8];
        getrandom::fill(&mut rnd).unwrap();
        let marker = std::env::temp_dir().join(format!(
            "wprs-sendmail-inj-{:016x}",
            u64::from_le_bytes(rnd)
        ));
        let _ = std::fs::remove_file(&marker);

        let mut session = MailerSession::new(&Value::Bool(true), 0);
        let injected = format!("/bin/echo ; touch {}", marker.display());
        session
            .mailer
            .assign("Sendmail", Value::String(injected.into_bytes()));
        session
            .mailer
            .assign("Mailer", Value::String(b"sendmail".to_vec()));

        let ok = session
            .sendmail_send(b"From: a@example.com\r\nSubject: Hi", b"Body")
            .expect("direct /bin/echo execution should succeed without invoking shell");
        assert!(ok);
        assert!(
            !marker.exists(),
            "shell metacharacters must never be executed"
        );
    }
}
