//! The parts of PHPMailer 7.1.1 (wp-includes/PHPMailer/PHPMailer.php) that
//! wp_mail() drives: address lists, the From address, custom headers and a
//! single-part `plain` message (no attachments, embeds, alternative bodies,
//! DKIM or S/MIME), assembled byte for byte as PHPMailer assembles it.
//!
//! IDN domains and SMTPUTF8 local parts are refused explicitly.
use crate::MailError;

/// PHPMailer::VERSION, for the default X-Mailer header.
pub const VERSION: &str = "7.1.1";
const MAX_LINE_LENGTH: usize = 998;

/// How the message is handed on, which decides PHPMailer's line ending and
/// whether a Bcc header is written (sendmail reads recipients from headers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// `Mailer = 'smtp'`: CRLF line endings, no Bcc header.
    Smtp,
    /// `Mailer = 'sendmail'`: PHP_EOL ("\n") line endings and a Bcc header.
    Sendmail,
}

/// A PHPMailer exception: the message and its code (STOP_CRITICAL = 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exception {
    pub message: Vec<u8>,
    pub code: i64,
}
impl Exception {
    fn new(message: impl Into<Vec<u8>>) -> Self {
        Self {
            message: message.into(),
            code: 0,
        }
    }
    fn critical(message: impl Into<Vec<u8>>) -> Self {
        Self {
            message: message.into(),
            code: 2,
        }
    }
}

/// Errors while adding to a mailer: an exception wp_mail catches, or an
/// unported branch.
#[derive(Debug)]
pub enum AddError {
    Exception(Exception),
    Mail(MailError),
}
impl From<MailError> for AddError {
    fn from(error: MailError) -> Self {
        Self::Mail(error)
    }
}

/// One address: (address, name).
pub type Address = (Vec<u8>, Vec<u8>);

/// The message ready to hand to a transport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Built {
    /// SMTP MAIL FROM: `Sender`, or `From` when Sender is empty.
    pub envelope_from: Vec<u8>,
    /// SMTP RCPT TO, in PHPMailer's order: to, cc, bcc.
    pub recipients: Vec<Vec<u8>>,
    /// The header block (with its blank line) followed by the body, exactly
    /// as PHPMailer passes it to SMTP::data() or the sendmail pipe.
    pub message: Vec<u8>,
}

/// PHPMailer state that wp_mail() sets for each message.
#[derive(Debug, Default, Clone)]
pub struct Mailer {
    pub from: Vec<u8>,
    pub from_name: Vec<u8>,
    pub sender: Vec<u8>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub reply_to: Vec<Address>,
    all_recipients: Vec<Vec<u8>>,
    custom_headers: Vec<(Vec<u8>, Vec<u8>)>,
    pub subject: Vec<u8>,
    pub body: Vec<u8>,
    pub content_type: Vec<u8>,
    pub charset: Vec<u8>,
}

/// The validator wp_mail() installs: `(bool) is_email( $email )`.
pub trait Validator {
    fn is_email(&mut self, address: &[u8]) -> bool;
}

fn invalid_address(kind: &str, address: &[u8]) -> Exception {
    Exception::new([format!("Invalid address:  ({kind}): ").as_bytes(), address].concat())
}

pub(crate) fn php_trim(bytes: &[u8]) -> &[u8] {
    let strip = |c: &u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
    let start = bytes.iter().position(|c| !strip(c)).unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|c| !strip(c))
        .map_or(start, |i| i + 1);
    &bytes[start..end]
}

fn has_8bit(text: &[u8]) -> bool {
    text.iter().any(|b| *b >= 0x80)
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

/// PHPMailer::secureHeader.
pub fn secure_header(text: &[u8]) -> Vec<u8> {
    let stripped: Vec<u8> = text
        .iter()
        .copied()
        .filter(|b| *b != b'\r' && *b != b'\n')
        .collect();
    php_trim(&stripped).to_vec()
}

/// PHPMailer::normalizeBreaks.
pub fn normalize_breaks(text: &[u8], le: &[u8]) -> Vec<u8> {
    let mut lf = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i] == b'\r' {
            lf.push(b'\n');
            if text.get(i + 1) == Some(&b'\n') {
                i += 1;
            }
        } else {
            lf.push(text[i]);
        }
        i += 1;
    }
    if le == b"\n" {
        return lf;
    }
    let mut out = Vec::with_capacity(lf.len());
    for byte in lf {
        if byte == b'\n' {
            out.extend_from_slice(le);
        } else {
            out.push(byte);
        }
    }
    out
}

/// PHPMailer::stripTrailingWSP: `rtrim( $text, " \r\n\t" )`.
fn strip_trailing_wsp(text: &[u8]) -> &[u8] {
    let end = text
        .iter()
        .rposition(|b| !matches!(b, b' ' | b'\r' | b'\n' | b'\t'))
        .map_or(0, |i| i + 1);
    &text[..end]
}

fn hex_upper(byte: u8) -> [u8; 2] {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    [HEX[(byte >> 4) as usize], HEX[(byte & 15) as usize]]
}

/// PHP's quoted_printable_encode (ext/standard/quot_print.c).
pub fn quoted_printable_encode(input: &[u8]) -> Vec<u8> {
    const MAXL: usize = 75;
    let mut out = Vec::with_capacity(input.len() * 3);
    let mut lp = 0usize;
    let mut i = 0;
    while i < input.len() {
        let c = input[i];
        let next = input.get(i + 1).copied();
        if c == b'\r' && next == Some(b'\n') && i + 1 < input.len() {
            out.extend_from_slice(b"\r\n");
            i += 2;
            lp = 0;
            continue;
        }
        if c.is_ascii_control()
            || c == 0x7f
            || c & 0x80 != 0
            || c == b'='
            || (c == b' ' && next == Some(b'\r'))
        {
            lp += 3;
            if (lp > MAXL && c <= 0x7f)
                || (c > 0x7f && c <= 0xdf && lp > MAXL)
                || (c > 0xdf && c <= 0xef && lp + 3 > MAXL)
                || (c > 0xef && c <= 0xf4 && lp + 6 > MAXL)
            {
                out.extend_from_slice(b"=\r\n");
                lp = 3;
            }
            out.push(b'=');
            out.extend_from_slice(&hex_upper(c));
        } else {
            lp += 1;
            if lp > MAXL {
                out.extend_from_slice(b"=\r\n");
                lp = 1;
            }
            out.push(c);
        }
        i += 1;
    }
    out
}

fn base64(bytes: &[u8]) -> Vec<u8> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .encode(bytes)
        .into_bytes()
}

/// PHP chunk_split( $body, $len, $end ).
fn chunk_split(body: &[u8], len: usize, end: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in body.chunks(len) {
        out.extend_from_slice(chunk);
        out.extend_from_slice(end);
    }
    out
}

/// Whether a charset is one whose mb_strlen is the byte length.
fn single_byte_charset(charset: &[u8]) -> bool {
    let lower = charset.to_ascii_lowercase();
    matches!(
        lower.as_slice(),
        b"us-ascii"
            | b"ascii"
            | b"iso-8859-1"
            | b"iso-8859-2"
            | b"iso-8859-3"
            | b"iso-8859-4"
            | b"iso-8859-5"
            | b"iso-8859-6"
            | b"iso-8859-7"
            | b"iso-8859-8"
            | b"iso-8859-9"
            | b"iso-8859-10"
            | b"iso-8859-11"
            | b"iso-8859-13"
            | b"iso-8859-14"
            | b"iso-8859-15"
            | b"iso-8859-16"
            | b"windows-1250"
            | b"windows-1251"
            | b"windows-1252"
            | b"windows-1253"
            | b"windows-1254"
            | b"windows-1255"
            | b"windows-1256"
            | b"windows-1257"
            | b"windows-1258"
    )
}

fn is_utf8(charset: &[u8]) -> bool {
    charset.eq_ignore_ascii_case(b"utf-8")
}

impl Mailer {
    /// PHPMailer::setFrom( $address, $name, false ).
    pub fn set_from(
        &mut self,
        validator: &mut impl Validator,
        address: &[u8],
        name: &[u8],
    ) -> Result<(), AddError> {
        let address = php_trim(address).to_vec();
        let name = clean_name(name);
        let Some(at) = address.iter().rposition(|b| *b == b'@') else {
            return Err(AddError::Exception(invalid_address("From", &address)));
        };
        if has_8bit(&address[at + 1..]) {
            return Err(MailError::Unsupported("internationalized (IDN) From domains").into());
        }
        if !validator.is_email(&address) {
            return Err(AddError::Exception(invalid_address("From", &address)));
        }
        self.from = address;
        self.from_name = name;
        Ok(())
    }

    /// addAddress/addCC/addBCC/addReplyTo through addOrEnqueueAnAddress and
    /// addAnAddress. Ok(false) is a duplicate address.
    pub fn add_address(
        &mut self,
        validator: &mut impl Validator,
        kind: &str,
        address: &[u8],
        name: &[u8],
    ) -> Result<bool, AddError> {
        let address = php_trim(address).to_vec();
        let Some(at) = address.iter().rposition(|b| *b == b'@') else {
            return Err(AddError::Exception(invalid_address(kind, &address)));
        };
        let name = clean_name(name);
        if has_8bit(&address[at + 1..]) {
            return Err(MailError::Unsupported("internationalized (IDN) recipient domains").into());
        }
        if !validator.is_email(&address) {
            return Err(AddError::Exception(invalid_address(kind, &address)));
        }
        if kind == "Reply-To" {
            if self
                .reply_to
                .iter()
                .any(|(existing, _)| existing.eq_ignore_ascii_case(&address))
            {
                return Ok(false);
            }
            self.reply_to.push((address, name));
            return Ok(true);
        }
        let lower = address.to_ascii_lowercase();
        if self.all_recipients.contains(&lower) {
            return Ok(false);
        }
        self.all_recipients.push(lower);
        match kind {
            "to" => self.to.push((address, name)),
            "cc" => self.cc.push((address, name)),
            _ => self.bcc.push((address, name)),
        }
        Ok(true)
    }

    /// PHPMailer::addCustomHeader( "$name: $value" ).
    pub fn add_custom_header(&mut self, line: &[u8]) -> Result<(), Exception> {
        let (name, value) = match line.iter().position(|b| *b == b':') {
            Some(at) => (&line[..at], &line[at + 1..]),
            None => (line, &b""[..]),
        };
        let name = php_trim(name).to_vec();
        let value = php_trim(value).to_vec();
        if name.is_empty()
            || name == b"0"
            || name
                .iter()
                .chain(value.iter())
                .any(|b| *b == b'\r' || *b == b'\n')
        {
            return Err(Exception::new(b"Invalid header name or value".to_vec()));
        }
        self.custom_headers.push((name, value));
        Ok(())
    }

    /// PHPMailer::send() through preSend() for a `plain` message. The Date
    /// value and the unique ID are inputs so callers own clocks and entropy.
    pub fn build(
        &mut self,
        mode: Mode,
        date: &[u8],
        unique_id: &[u8],
        hostname: &[u8],
    ) -> Result<Built, BuildError> {
        let le: &[u8] = match mode {
            Mode::Smtp => b"\r\n",
            Mode::Sendmail => b"\n",
        };
        if self.to.len() + self.cc.len() + self.bcc.len() < 1 {
            return Err(BuildError::Exception(Exception::critical(
                b"You must provide at least one recipient email address.".to_vec(),
            )));
        }
        if self.body.is_empty() || self.body == b"0" {
            return Err(BuildError::Exception(Exception::critical(
                b"Message body empty".to_vec(),
            )));
        }
        self.subject = php_trim(&self.subject).to_vec();
        if !is_utf8(&self.charset) && !single_byte_charset(&self.charset) {
            return Err(BuildError::Mail(MailError::Unsupported(
                "multibyte charsets other than UTF-8",
            )));
        }

        // createBody(), 'plain' message type, WordWrap 0, Encoding 8bit.
        let mut encoding: &str = if has_8bit(&self.body) { "8bit" } else { "7bit" };
        if has_line_longer_than_max(&self.body, le.len()) {
            encoding = "quoted-printable";
        }
        let body = match encoding {
            "quoted-printable" => normalize_breaks(&quoted_printable_encode(&self.body), le),
            _ => {
                let mut encoded = normalize_breaks(&self.body, le);
                if !encoded.ends_with(le) {
                    encoded.extend_from_slice(le);
                }
                encoded
            }
        };

        // createHeader().
        let mut h = Vec::new();
        let line = |h: &mut Vec<u8>, name: &str, value: &[u8]| {
            h.extend_from_slice(name.as_bytes());
            h.extend_from_slice(b": ");
            h.extend_from_slice(value);
            h.extend_from_slice(le);
        };
        line(&mut h, "Date", date);
        if !self.to.is_empty() {
            let value = self.addr_list(&self.to, le)?;
            line(&mut h, "To", &value);
        } else if self.cc.is_empty() {
            line(&mut h, "To", b"undisclosed-recipients:;");
        }
        let from = [(php_trim(&self.from).to_vec(), self.from_name.clone())];
        let value = self.addr_list(&from, le)?;
        line(&mut h, "From", &value);
        if !self.cc.is_empty() {
            let value = self.addr_list(&self.cc, le)?;
            line(&mut h, "Cc", &value);
        }
        if mode == Mode::Sendmail && !self.bcc.is_empty() {
            let value = self.addr_list(&self.bcc, le)?;
            line(&mut h, "Bcc", &value);
        }
        if !self.reply_to.is_empty() {
            let value = self.addr_list(&self.reply_to, le)?;
            line(&mut h, "Reply-To", &value);
        }
        let subject = self.encode_header(&secure_header(&self.subject), Position::Text, le)?;
        line(&mut h, "Subject", &subject);
        let safe_host = secure_header(hostname);
        let id_host: &[u8] = if !safe_host.is_empty()
            && safe_host
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'[' | b']' | b':'))
        {
            &safe_host
        } else {
            b"localhost.localdomain"
        };
        let message_id = [b"<".as_slice(), unique_id, b"@", id_host, b">"].concat();
        line(&mut h, "Message-ID", &message_id);
        line(
            &mut h,
            "X-Mailer",
            format!("PHPMailer {VERSION} (https://github.com/PHPMailer/PHPMailer)").as_bytes(),
        );
        for (name, value) in self.custom_headers.clone() {
            let value = self.encode_header(php_trim(&value), Position::Text, le)?;
            line(
                &mut h,
                std::str::from_utf8(php_trim(&name)).map_err(|_| {
                    BuildError::Mail(MailError::Unsupported("non-UTF-8 header names"))
                })?,
                &value,
            );
        }
        line(&mut h, "MIME-Version", b"1.0");
        // getMailMIME(), plain.
        h.extend_from_slice(b"Content-Type: ");
        h.extend_from_slice(&secure_header(&self.content_type));
        h.extend_from_slice(b"; charset=");
        h.extend_from_slice(&secure_header(&self.charset));
        h.extend_from_slice(le);
        if encoding != "7bit" {
            line(&mut h, "Content-Transfer-Encoding", encoding.as_bytes());
        }

        let mut message = strip_trailing_wsp(&h).to_vec();
        message.extend_from_slice(le);
        message.extend_from_slice(le);
        message.extend_from_slice(&body);
        let envelope_from = if self.sender.is_empty() {
            self.from.clone()
        } else {
            self.sender.clone()
        };
        let recipients = self
            .to
            .iter()
            .chain(&self.cc)
            .chain(&self.bcc)
            .map(|(address, _)| address.clone())
            .collect();
        Ok(Built {
            envelope_from,
            recipients,
            message,
        })
    }

    /// addrAppend's value: addrFormat for each address, joined by ", ".
    fn addr_list(&self, list: &[Address], le: &[u8]) -> Result<Vec<u8>, BuildError> {
        let mut parts = Vec::new();
        for (address, name) in list {
            if name.is_empty() {
                parts.push(secure_header(address));
            } else {
                let mut part = self.encode_header(&secure_header(name), Position::Phrase, le)?;
                part.extend_from_slice(b" <");
                part.extend_from_slice(&secure_header(address));
                part.push(b'>');
                parts.push(part);
            }
        }
        Ok(parts.join(&b", "[..]))
    }

    /// PHPMailer::encodeHeader (UseSMTPUTF8 is never set here).
    pub fn encode_header(
        &self,
        text: &[u8],
        position: Position,
        le: &[u8],
    ) -> Result<Vec<u8>, BuildError> {
        let matchcount = match position {
            Position::Phrase => {
                if !has_8bit(text) {
                    let encoded = addcslashes_header(text);
                    let special = text.iter().any(|b| {
                        !(b.is_ascii_alphanumeric() || b"!#$%&'*+/=?^_`{|}~ -".contains(b))
                    });
                    if encoded == text && !special {
                        return Ok(encoded);
                    }
                    return Ok([b"\"".as_slice(), &encoded, b"\""].concat());
                }
                text.iter()
                    .filter(|b| !matches!(**b, 0x20 | 0x21 | 0x23..=0x5b | 0x5d..=0x7e))
                    .count()
            }
            Position::Text => text
                .iter()
                .filter(|b| matches!(**b, 0..=8 | 0x0b | 0x0c | 0x0e..=0x1f | 0x7f..=0xff))
                .count(),
        };
        let charset: Vec<u8> = if has_8bit(text) {
            secure_header(&self.charset)
        } else {
            b"us-ascii".to_vec()
        };
        let overhead = 8 + charset.len();
        let mut maxlen = MAX_LINE_LENGTH - overhead;
        let encoding = if matchcount * 3 > text.len() {
            'B'
        } else if matchcount > 0 || text.len() > maxlen {
            'Q'
        } else {
            return Ok(text.to_vec());
        };
        let encoded = if encoding == 'B' {
            if self.has_multibytes(text)? {
                self.base64_encode_wrap_mb(text)?
            } else {
                maxlen -= maxlen % 4;
                php_trim(&chunk_split(&base64(text), maxlen, b"\n")).to_vec()
            }
        } else {
            let q = encode_q(text, position);
            let wrapped = self.wrap_text_qp(&q, maxlen, le);
            let trimmed = php_trim(&wrapped).to_vec();
            replace(&trimmed, &[b"=".as_slice(), le].concat(), b"\n")
        };
        // preg_replace( '/^(.*)$/m', ' =?charset?X?\1?=', $encoded )
        let mut out = Vec::new();
        for (index, line) in encoded.split(|b| *b == b'\n').enumerate() {
            if index > 0 {
                out.push(b'\n');
            }
            out.extend_from_slice(b" =?");
            out.extend_from_slice(&charset);
            out.push(b'?');
            out.push(encoding as u8);
            out.push(b'?');
            out.extend_from_slice(line);
            out.extend_from_slice(b"?=");
        }
        Ok(php_trim(&normalize_breaks(&out, le)).to_vec())
    }

    /// strlen( $str ) > mb_strlen( $str, $this->CharSet ).
    fn has_multibytes(&self, text: &[u8]) -> Result<bool, BuildError> {
        if single_byte_charset(&self.charset) {
            return Ok(false);
        }
        let chars = std::str::from_utf8(text)
            .map_err(|_| {
                BuildError::Mail(MailError::Unsupported("invalid UTF-8 in encoded headers"))
            })?
            .chars()
            .count();
        Ok(text.len() > chars)
    }

    /// PHPMailer::base64EncodeWrapMB( $str, "\n" ) for UTF-8.
    fn base64_encode_wrap_mb(&self, text: &[u8]) -> Result<Vec<u8>, BuildError> {
        let string = std::str::from_utf8(text).map_err(|_| {
            BuildError::Mail(MailError::Unsupported("invalid UTF-8 in encoded headers"))
        })?;
        let chars: Vec<&str> = string
            .char_indices()
            .map(|(i, c)| &string[i..i + c.len_utf8()])
            .collect();
        let start_len = format!("=?{}?B?", String::from_utf8_lossy(&self.charset)).len();
        let length = 75 - start_len - 2;
        let ratio = chars.len() as f64 / text.len() as f64;
        let avg = (length as f64 * ratio * 0.75).floor() as usize;
        let mut lines: Vec<Vec<u8>> = Vec::new();
        let mut i = 0;
        while i < chars.len() {
            let mut look_back = 0;
            let (offset, chunk) = loop {
                let offset = avg.saturating_sub(look_back).max(1);
                let end = (i + offset).min(chars.len());
                let chunk = base64(chars[i..end].concat().as_bytes());
                look_back += 1;
                if chunk.len() <= length || offset == 1 {
                    break (offset, chunk);
                }
            };
            lines.push(chunk);
            i += offset;
        }
        Ok(lines.join(&b"\n"[..]))
    }

    /// PHPMailer::wrapText( $message, $length, true ) on a Q-encoded word,
    /// which never contains spaces or line breaks.
    fn wrap_text_qp(&self, message: &[u8], length: usize, le: &[u8]) -> Vec<u8> {
        let utf8 = is_utf8(&self.charset);
        let mut out = Vec::new();
        let mut word = message.to_vec();
        let mut buf: Vec<u8> = Vec::new();
        if word.len() > length {
            // First word on its line: no leading buffer to flush.
            while !word.is_empty() {
                let mut len = length;
                if utf8 {
                    len = utf8_char_boundary(&word, len);
                } else if word.get(len.wrapping_sub(1)) == Some(&b'=') {
                    len -= 1;
                } else if word.get(len.wrapping_sub(2)) == Some(&b'=') {
                    len -= 2;
                }
                let len = len.min(word.len());
                let part = word[..len].to_vec();
                word = word[len..].to_vec();
                if !word.is_empty() {
                    out.extend_from_slice(&part);
                    out.push(b'=');
                    out.extend_from_slice(le);
                } else {
                    buf = part;
                }
            }
        } else {
            buf = word;
        }
        out.extend_from_slice(&buf);
        out.extend_from_slice(le);
        out
    }
}

/// PHPMailer::utf8CharBoundary.
fn utf8_char_boundary(encoded: &[u8], max_length: usize) -> usize {
    let mut max_length = max_length;
    let mut look_back = 3usize;
    loop {
        let start = max_length.saturating_sub(look_back);
        let end = (start + look_back).min(encoded.len());
        let chunk = if start < encoded.len() {
            &encoded[start..end]
        } else {
            &[][..]
        };
        let Some(pos) = chunk.iter().position(|b| *b == b'=') else {
            return max_length;
        };
        let hex_start = start + pos + 1;
        let hex = &encoded[hex_start.min(encoded.len())..(hex_start + 2).min(encoded.len())];
        let dec = u32::from_str_radix(std::str::from_utf8(hex).unwrap_or("0"), 16).unwrap_or(0);
        if dec < 128 {
            if pos > 0 {
                max_length -= look_back - pos;
            }
            return max_length;
        } else if dec >= 192 {
            max_length -= look_back - pos;
            return max_length;
        }
        look_back += 3;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    Text,
    Phrase,
}

#[derive(Debug)]
pub enum BuildError {
    Exception(Exception),
    Mail(MailError),
}

/// `addcslashes( $str, "\0..\37\177\\\"" )`.
fn addcslashes_header(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for &c in text {
        if c < 0x20 || c == 0x7f {
            out.push(b'\\');
            match c {
                7 => out.push(b'a'),
                8 => out.push(b'b'),
                9 => out.push(b't'),
                10 => out.push(b'n'),
                11 => out.push(b'v'),
                12 => out.push(b'f'),
                13 => out.push(b'r'),
                _ => out.extend_from_slice(format!("{c:03o}").as_bytes()),
            }
        } else if c == b'\\' || c == b'"' {
            out.push(b'\\');
            out.push(c);
        } else {
            out.push(c);
        }
    }
    out
}

/// PHPMailer::encodeQ.
fn encode_q(text: &[u8], position: Position) -> Vec<u8> {
    let encoded: Vec<u8> = text
        .iter()
        .copied()
        .filter(|b| *b != b'\r' && *b != b'\n')
        .collect();
    let needs = |c: u8| match position {
        Position::Phrase => !(c.is_ascii_alphanumeric() || b"!*+/ -".contains(&c)),
        Position::Text => {
            matches!(c, 0..=9 | 0x0b | 0x0c | 0x0e..=0x1f | b'=' | b'?' | b'_' | 0x7f..=0xff)
        }
    };
    // Each matched character is replaced everywhere, '=' first; the result is
    // the same as encoding each matching byte once.
    let mut out = Vec::with_capacity(encoded.len() * 3);
    for c in encoded {
        if needs(c) {
            out.push(b'=');
            out.extend_from_slice(&hex_upper(c));
        } else if c == b' ' {
            out.push(b'_');
        } else {
            out.push(c);
        }
    }
    out
}

fn replace(haystack: &[u8], needle: &[u8], with: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(haystack.len());
    let mut i = 0;
    while i < haystack.len() {
        if haystack[i..].starts_with(needle) {
            out.extend_from_slice(with);
            i += needle.len();
        } else {
            out.push(haystack[i]);
            i += 1;
        }
    }
    out
}

/// PHPMailer::hasLineLongerThanMax: `/^(.{1000,})/m` with a CRLF $LE (`.`
/// matches anything but "\n").
fn has_line_longer_than_max(text: &[u8], le_len: usize) -> bool {
    let limit = MAX_LINE_LENGTH + le_len;
    text.split(|b| *b == b'\n').any(|line| line.len() >= limit)
}

/// PHPMailer::rfcDate in UTC (WordPress sets the default time zone to UTC).
pub fn rfc_date(timestamp: i64) -> Vec<u8> {
    // `O` is "+0000" in UTC.
    wprs_php::date::gmdate("D, j M Y H:i:s +0000", timestamp)
        .unwrap_or_default()
        .into_bytes()
}

/// PHPMailer::generateId from 32 random bytes.
pub fn generate_id(random: &[u8; 32]) -> Vec<u8> {
    use sha2::Digest;
    let hash = sha2::Sha256::digest(random);
    base64(&hash)
        .into_iter()
        .filter(|b| !matches!(b, b'=' | b'+' | b'/'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Loose;
    impl Validator for Loose {
        fn is_email(&mut self, address: &[u8]) -> bool {
            address.contains(&b'@') && address.contains(&b'.')
        }
    }

    #[test]
    fn plain_message_matches_phpmailer_layout() {
        let mut m = Mailer {
            content_type: b"text/plain".to_vec(),
            charset: b"UTF-8".to_vec(),
            subject: b"[Site] Password Reset".to_vec(),
            body: b"Line one\r\n\r\nLine two\r\n".to_vec(),
            ..Default::default()
        };
        m.set_from(&mut Loose, b"wordpress@example.test", b"WordPress")
            .unwrap();
        m.add_address(&mut Loose, "to", b"user@example.test", b"")
            .unwrap();
        let built = m
            .build(
                Mode::Smtp,
                b"Wed, 18 Nov 2026 10:00:00 +0000",
                b"ID",
                b"host",
            )
            .unwrap();
        let expected = "Date: Wed, 18 Nov 2026 10:00:00 +0000\r\nTo: user@example.test\r\nFrom: WordPress <wordpress@example.test>\r\nSubject: [Site] Password Reset\r\nMessage-ID: <ID@host>\r\nX-Mailer: PHPMailer 7.1.1 (https://github.com/PHPMailer/PHPMailer)\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=UTF-8\r\n\r\nLine one\r\n\r\nLine two\r\n";
        assert_eq!(String::from_utf8(built.message).unwrap(), expected);
        assert_eq!(built.envelope_from, b"wordpress@example.test");
    }

    #[test]
    fn rfc_date_matches_php_date_format() {
        assert_eq!(rfc_date(1_795_015_094), b"Wed, 18 Nov 2026 15:18:14 +0000");
        assert_eq!(rfc_date(1_794_528_000), b"Fri, 13 Nov 2026 00:00:00 +0000");
    }

    #[test]
    fn header_encodings() {
        let m = Mailer {
            charset: b"UTF-8".to_vec(),
            ..Default::default()
        };
        let le = b"\r\n";
        assert_eq!(
            m.encode_header(b"Caf\xc3\xa9", Position::Phrase, le)
                .unwrap(),
            b"=?UTF-8?B?Q2Fmw6k=?="
        );
        assert_eq!(
            m.encode_header(b"A, B", Position::Phrase, le).unwrap(),
            b"\"A, B\""
        );
        assert_eq!(
            m.encode_header(b"Re: caf\xc3\xa9 time", Position::Text, le)
                .unwrap(),
            b"=?UTF-8?Q?Re:_caf=C3=A9_time?="
        );
    }

    #[test]
    fn quoted_printable_matches_php() {
        assert_eq!(quoted_printable_encode(b"a=b\r\nc"), b"a=3Db\r\nc");
        assert_eq!(quoted_printable_encode(b"x\n"), b"x=0A");
        let long = vec![b'a'; 80];
        let out = quoted_printable_encode(&long);
        assert_eq!(&out[..78], [vec![b'a'; 75], b"=\r\n".to_vec()].concat());
    }

    #[test]
    fn charset_crlf_cannot_inject_email_headers() {
        let mut m = Mailer {
            content_type: b"text/plain".to_vec(),
            charset: b"iso-8859-1\r\nBcc: evil@example.test".to_vec(),
            subject: b"Hello".to_vec(),
            body: b"Body".to_vec(),
            ..Default::default()
        };
        m.set_from(&mut Loose, b"wordpress@example.test", b"WordPress")
            .unwrap();
        m.add_address(&mut Loose, "to", b"user@example.test", b"")
            .unwrap();
        // Exact single-byte charset allowlist rejects tainted charset names outright.
        assert!(
            m.build(
                Mode::Smtp,
                b"Wed, 18 Nov 2026 10:00:00 +0000",
                b"ID",
                b"host",
            )
            .is_err()
        );

        // With a valid charset, CRLF in the Message-ID host is stripped via secure_header.
        m.charset = b"UTF-8".to_vec();
        let built = m
            .build(
                Mode::Smtp,
                b"Wed, 18 Nov 2026 10:00:00 +0000",
                b"ID",
                b"host\r\nX-Injected: 1",
            )
            .unwrap();
        let raw = String::from_utf8(built.message).unwrap();
        assert!(!raw.contains("\r\nX-Injected:"));
    }
}
