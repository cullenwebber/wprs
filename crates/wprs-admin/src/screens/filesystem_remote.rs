//! Remote WordPress filesystem abstractions:
//! - `WP_Filesystem_FTPext` (`wp-admin/includes/class-wp-filesystem-ftpext.php`)
//! - `WP_Filesystem_ftpsockets` (`wp-admin/includes/class-wp-filesystem-ftpsockets.php`)
//! - `WP_Filesystem_SSH2` (`wp-admin/includes/class-wp-filesystem-ssh2.php`)

use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{Datelike, NaiveDate};
use wprs_admin::class_ftp::{
    ASCII, BINARY, FtpBase, Listing, ListingEntry, ListingVal, Reply, Transport,
};
use wprs_admin::class_ftp_transports::FtpSockets;
use wprs_formatting::strings::{trailingslashit, untrailingslashit};
use wprs_php::{Key, PhpArray, Value};

use crate::admin::filesystem_direct::{gethchmod_from, getnumchmodfromh};

pub(crate) const FS_CHMOD_FILE: i64 = 0o644;
pub(crate) const FS_CHMOD_DIR: i64 = 0o755;
pub(crate) const FS_CONNECT_TIMEOUT: i64 = 30;
pub(crate) const FS_TIMEOUT: i64 = 4 * 60;

fn put(array: &mut PhpArray, key: &str, value: Value) {
    array.insert(Key::from_bytes(key.as_bytes().to_vec()), value);
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn php_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Bool(b) => !*b,
        Value::Int(i) => *i == 0,
        Value::Float(f) => *f == 0.0,
        Value::String(s) => s.is_empty() || s.as_slice() == b"0",
        Value::Array(a) => a.is_empty(),
        Value::Object { .. } => false,
    }
}

fn php_basename(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    let trimmed = if trimmed.is_empty() && !path.is_empty() {
        "/"
    } else {
        trimmed
    };
    match trimmed.rfind('/') {
        Some(at) if trimmed.len() > 1 => trimmed[at + 1..].to_owned(),
        _ => trimmed.to_owned(),
    }
}

fn php_dirname(path: &str) -> String {
    let mut end = path.len();
    while end > 1 && path.as_bytes()[end - 1] == b'/' {
        end -= 1;
    }
    let trimmed = &path[..end];
    match trimmed.rfind('/') {
        Some(0) => "/".to_owned(),
        Some(at) => {
            let mut e = at;
            while e > 1 && trimmed.as_bytes()[e - 1] == b'/' {
                e -= 1;
            }
            trimmed[..e].to_owned()
        }
        None => ".".to_owned(),
    }
}

fn trail_slash(s: &str) -> String {
    String::from_utf8_lossy(&trailingslashit(s.as_bytes())).into_owned()
}

fn untrail_slash(s: &str) -> String {
    String::from_utf8_lossy(&untrailingslashit(s.as_bytes())).into_owned()
}

fn parse_month_abbrev(m: &str) -> Option<u32> {
    match m.to_ascii_lowercase().as_str() {
        "jan" => Some(1),
        "feb" => Some(2),
        "mar" => Some(3),
        "apr" => Some(4),
        "may" => Some(5),
        "jun" => Some(6),
        "jul" => Some(7),
        "aug" => Some(8),
        "sep" => Some(9),
        "oct" => Some(10),
        "nov" => Some(11),
        "dec" => Some(12),
        _ => None,
    }
}

fn utc_timestamp(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> Option<i64> {
    // Handle hour >= 24 (e.g. PHP mktime with 12PM -> 12 + 12 = 24) by adding seconds.
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    let base = date.and_hms_opt(0, 0, 0)?.and_utc().timestamp();
    Some(base + i64::from(hour) * 3600 + i64::from(min) * 60 + i64::from(sec))
}

fn current_utc_year() -> i32 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    chrono::DateTime::from_timestamp(secs, 0).map_or(1970, |dt| dt.year())
}

fn strip_symlink_target(name: &str) -> String {
    let (replaced, _) =
        wprs_php::pcre::preg_replace(br"/(\s*->\s*.*)$/", b"", name.as_bytes(), None)
            .unwrap_or_else(|_| (name.as_bytes().to_vec(), 0));
    String::from_utf8_lossy(&replaced).into_owned()
}

fn escapeshellarg(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Ordered `WP_Error`-compatible error bag for `WP_Filesystem_*`.
#[derive(Debug, Default, Clone)]
pub(crate) struct FsErrors {
    entries: Vec<(String, Vec<String>)>,
}

impl FsErrors {
    pub(crate) fn add(&mut self, code: &str, message: String) {
        if let Some((_, msgs)) = self.entries.iter_mut().find(|(c, _)| c == code) {
            msgs.push(message);
        } else {
            self.entries.push((code.to_owned(), vec![message]));
        }
    }

    pub(crate) fn has_errors(&self) -> bool {
        !self.entries.is_empty()
    }

    pub(crate) fn get_error_codes(&self) -> Vec<&str> {
        self.entries.iter().map(|(c, _)| c.as_str()).collect()
    }

    pub(crate) fn has_non_connect_auth_error(&self) -> bool {
        self.has_errors()
            && !self
                .get_error_codes()
                .iter()
                .any(|c| *c == "connect" || *c == "auth")
    }

    pub(crate) fn to_php_array(&self) -> Value {
        let mut out = PhpArray::new();
        for (code, msgs) in &self.entries {
            let mut list = PhpArray::new();
            for (i, m) in msgs.iter().enumerate() {
                list.insert(Key::Int(i as i64), text(m));
            }
            put(&mut out, code, Value::Array(list));
        }
        Value::Array(out)
    }
}

// ---------------------------------------------------------------------------
// 1. Minimal passive FTP client backing WP_Filesystem_FTPext
// ---------------------------------------------------------------------------

struct FtpExtLink {
    control: BufReader<TcpStream>,
    timeout_secs: u64,
    passive: bool,
}

impl FtpExtLink {
    fn connect(host: &str, port: u16, timeout_secs: u64) -> Option<Self> {
        let addr = format!("{host}:{port}");
        let dur = Duration::from_secs(timeout_secs.max(1));
        let stream = addr
            .parse::<SocketAddr>()
            .ok()
            .and_then(|sa| TcpStream::connect_timeout(&sa, dur).ok())
            .or_else(|| TcpStream::connect(&addr).ok())?;
        let _ = stream.set_read_timeout(Some(dur));
        let _ = stream.set_write_timeout(Some(dur));
        let mut link = Self {
            control: BufReader::new(stream),
            timeout_secs: timeout_secs.max(1),
            passive: false,
        };
        let (code, _) = link.read_reply()?;
        if code == 220 { Some(link) } else { None }
    }

    fn set_timeout(&mut self, secs: u64) {
        self.timeout_secs = secs.max(1);
        let dur = Some(Duration::from_secs(self.timeout_secs));
        let _ = self.control.get_ref().set_read_timeout(dur);
        let _ = self.control.get_ref().set_write_timeout(dur);
    }

    fn read_reply(&mut self) -> Option<(i64, String)> {
        let mut first_line = String::new();
        if self.control.read_line(&mut first_line).ok()? == 0 {
            return None;
        }
        let code: i64 = first_line.get(0..3)?.parse().ok()?;
        let mut full = first_line.clone();
        if first_line.as_bytes().get(3) == Some(&b'-') {
            let prefix = format!("{code:03} ");
            loop {
                let mut next = String::new();
                if self.control.read_line(&mut next).ok()? == 0 {
                    break;
                }
                full.push_str(&next);
                if next.starts_with(&prefix) {
                    break;
                }
            }
        }
        Some((code, full))
    }

    fn cmd(&mut self, line: &str) -> Option<(i64, String)> {
        // Prevent FTP command injection via CR/LF/NUL in credentials or paths.
        if line.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0)) {
            return None;
        }
        let stream = self.control.get_mut();
        stream.write_all(format!("{line}\r\n").as_bytes()).ok()?;
        stream.flush().ok()?;
        self.read_reply()
    }

    fn login(&mut self, user: &str, pass: &str) -> bool {
        let Some((code, _)) = self.cmd(&format!("USER {user}")) else {
            return false;
        };
        if code == 230 {
            return true;
        }
        if code != 331 {
            return false;
        }
        matches!(self.cmd(&format!("PASS {pass}")), Some((230, _)))
    }

    fn open_pasv_data(&mut self) -> Option<TcpStream> {
        let (code, msg) = self.cmd("PASV")?;
        if code != 227 {
            return None;
        }
        let start = msg.find('(')? + 1;
        let end = msg[start..].find(')')? + start;
        let parts: Vec<&str> = msg[start..end].split(',').collect();
        if parts.len() != 6 {
            return None;
        }
        let hi: u16 = parts[4].trim().parse().ok()?;
        let lo: u16 = parts[5].trim().parse().ok()?;
        let port = (hi << 8) | lo;
        let dur = Duration::from_secs(self.timeout_secs);
        // Always connect PASV data sockets to the control connection's peer IP
        // (ignoring the server-advertised IPv4 address to prevent FTP PASV SSRF/bounce).
        let peer_ip = self.control.get_ref().peer_addr().ok()?.ip();
        let sa = SocketAddr::new(peer_ip, port);
        let stream = TcpStream::connect_timeout(&sa, dur).ok()?;
        let _ = stream.set_read_timeout(Some(dur));
        let _ = stream.set_write_timeout(Some(dur));
        Some(stream)
    }

    fn pwd(&mut self) -> Option<String> {
        let (code, msg) = self.cmd("PWD")?;
        if code != 257 {
            return None;
        }
        let start = msg.find('"')? + 1;
        let rest = &msg[start..];
        let mut out = String::new();
        let bytes = rest.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'"' {
                if bytes.get(i + 1) == Some(&b'"') {
                    out.push('"');
                    i += 2;
                    continue;
                }
                break;
            }
            out.push(bytes[i] as char);
            i += 1;
        }
        Some(out)
    }

    fn chdir(&mut self, dir: &str) -> bool {
        matches!(self.cmd(&format!("CWD {dir}")), Some((250, _)))
    }

    fn chmod(&mut self, mode: i64, file: &str) -> bool {
        matches!(
            self.cmd(&format!("SITE CHMOD {mode:o} {file}")),
            Some((200..=299, _))
        )
    }

    fn fget(&mut self, file: &str) -> Option<Vec<u8>> {
        let (tc, _) = self.cmd("TYPE I")?;
        if !(200..300).contains(&tc) {
            return None;
        }
        let mut data = self.open_pasv_data()?;
        let (rc, _) = self.cmd(&format!("RETR {file}"))?;
        if rc != 150 && rc != 125 {
            drop(data);
            return None;
        }
        let mut buf = Vec::new();
        let _ = data.read_to_end(&mut buf);
        drop(data);
        let (fc, _) = self.read_reply()?;
        if (200..300).contains(&fc) {
            Some(buf)
        } else {
            None
        }
    }

    fn fput(&mut self, file: &str, contents: &[u8]) -> bool {
        let Some((tc, _)) = self.cmd("TYPE I") else {
            return false;
        };
        if !(200..300).contains(&tc) {
            return false;
        }
        let Some(mut data) = self.open_pasv_data() else {
            return false;
        };
        let Some((rc, _)) = self.cmd(&format!("STOR {file}")) else {
            return false;
        };
        if rc != 150 && rc != 125 {
            drop(data);
            return false;
        }
        if data.write_all(contents).is_err() {
            drop(data);
            return false;
        }
        drop(data);
        matches!(self.read_reply(), Some((200..=299, _)))
    }

    fn rename(&mut self, src: &str, dst: &str) -> bool {
        if !matches!(self.cmd(&format!("RNFR {src}")), Some((350, _))) {
            return false;
        }
        matches!(self.cmd(&format!("RNTO {dst}")), Some((250, _)))
    }

    fn delete(&mut self, file: &str) -> bool {
        matches!(self.cmd(&format!("DELE {file}")), Some((250, _)))
    }

    fn rmdir(&mut self, dir: &str) -> bool {
        matches!(self.cmd(&format!("RMD {dir}")), Some((250, _)))
    }

    fn mkdir(&mut self, dir: &str) -> bool {
        matches!(self.cmd(&format!("MKD {dir}")), Some((257, _)))
    }

    fn nlist(&mut self, path: &str) -> Option<Vec<String>> {
        let (tc, _) = self.cmd("TYPE A")?;
        if !(200..300).contains(&tc) {
            return None;
        }
        let mut data = self.open_pasv_data()?;
        let cmd = if path.is_empty() {
            "NLST".to_owned()
        } else {
            format!("NLST {path}")
        };
        let (rc, _) = self.cmd(&cmd)?;
        if rc != 150 && rc != 125 {
            drop(data);
            return None;
        }
        let mut raw = String::new();
        let _ = data.read_to_string(&mut raw);
        drop(data);
        let (fc, _) = self.read_reply()?;
        if !(200..300).contains(&fc) {
            return None;
        }
        let lines: Vec<String> = raw
            .split('\n')
            .map(|l| l.trim_end_matches('\r').to_owned())
            .filter(|l| !l.is_empty())
            .collect();
        Some(lines)
    }

    fn rawlist(&mut self, args: &str) -> Option<Vec<String>> {
        let (tc, _) = self.cmd("TYPE A")?;
        if !(200..300).contains(&tc) {
            return None;
        }
        let mut data = self.open_pasv_data()?;
        let cmd = if args.is_empty() {
            "LIST".to_owned()
        } else {
            format!("LIST {args}")
        };
        let (rc, _) = self.cmd(&cmd)?;
        if rc != 150 && rc != 125 {
            drop(data);
            return None;
        }
        let mut raw = String::new();
        let _ = data.read_to_string(&mut raw);
        drop(data);
        let (fc, _) = self.read_reply()?;
        if !(200..300).contains(&fc) {
            return None;
        }
        let lines: Vec<String> = raw
            .split('\n')
            .map(|l| l.trim_end_matches('\r').to_owned())
            .filter(|l| !l.is_empty())
            .collect();
        Some(lines)
    }

    fn mdtm(&mut self, file: &str) -> i64 {
        let Some((213, msg)) = self.cmd(&format!("MDTM {file}")) else {
            return -1;
        };
        let ts = msg.get(4..).unwrap_or("").trim();
        if ts.len() < 14 {
            return -1;
        }
        let Ok(y) = ts[0..4].parse::<i32>() else {
            return -1;
        };
        let Ok(mo) = ts[4..6].parse::<u32>() else {
            return -1;
        };
        let Ok(d) = ts[6..8].parse::<u32>() else {
            return -1;
        };
        let Ok(h) = ts[8..10].parse::<u32>() else {
            return -1;
        };
        let Ok(mi) = ts[10..12].parse::<u32>() else {
            return -1;
        };
        let Ok(s) = ts[12..14].parse::<u32>() else {
            return -1;
        };
        utc_timestamp(y, mo, d, h, mi, s).unwrap_or(-1)
    }

    fn size(&mut self, file: &str) -> i64 {
        let _ = self.cmd("TYPE I");
        let Some((213, msg)) = self.cmd(&format!("SIZE {file}")) else {
            return -1;
        };
        msg.get(4..)
            .unwrap_or("")
            .trim()
            .parse::<i64>()
            .unwrap_or(-1)
    }

    fn systype(&mut self) -> String {
        let Some((215, msg)) = self.cmd("SYST") else {
            return String::new();
        };
        msg.get(4..)
            .unwrap_or("")
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_owned()
    }

    fn close(&mut self) {
        let _ = self.cmd("QUIT");
    }
}

// ---------------------------------------------------------------------------
// 2. WP_Filesystem_FTPext
// ---------------------------------------------------------------------------

/// `WP_Filesystem_FTPext` (`wp-admin/includes/class-wp-filesystem-ftpext.php`).
pub(crate) struct FsFtpext {
    pub method: String,
    pub errors: FsErrors,
    pub options: PhpArray,
    link: Option<FtpExtLink>,
    is_windows: Option<bool>,
}

impl FsFtpext {
    /// `WP_Filesystem_FTPext::__construct( $opt = null )`.
    pub(crate) fn new(opt: Option<&Value>, ftp_ext_loaded: bool) -> Self {
        let mut options = PhpArray::new();
        put(&mut options, "port", Value::Int(21));
        put(&mut options, "hostname", text(""));
        put(&mut options, "username", text(""));
        put(&mut options, "password", text(""));
        put(&mut options, "ssl", Value::Bool(false));

        let mut errors = FsErrors::default();
        if !ftp_ext_loaded {
            errors.add(
                "no_ftp_ext",
                "The ftp PHP extension is not available".to_owned(),
            );
            return Self {
                method: "ftpext".to_owned(),
                errors,
                options,
                link: None,
                is_windows: None,
            };
        }

        let opt_arr = match opt {
            Some(Value::Array(a)) => Some(a),
            _ => None,
        };
        let get_opt =
            |k: &str| -> Option<&Value> { opt_arr?.get(&Key::from_bytes(k.as_bytes().to_vec())) };

        if let Some(port) = get_opt("port")
            && !php_empty(port)
        {
            put(&mut options, "port", port.clone());
        }

        match get_opt("hostname") {
            Some(v) if !php_empty(v) => put(&mut options, "hostname", v.clone()),
            _ => errors.add("empty_hostname", "FTP hostname is required".to_owned()),
        }

        match get_opt("username") {
            Some(v) if !php_empty(v) => put(&mut options, "username", v.clone()),
            _ => errors.add("empty_username", "FTP username is required".to_owned()),
        }

        match get_opt("password") {
            Some(v) if !php_empty(v) => put(&mut options, "password", v.clone()),
            _ => errors.add("empty_password", "FTP password is required".to_owned()),
        }

        if let Some(ct) = get_opt("connection_type")
            && matches!(ct, Value::String(s) if s.as_slice() == b"ftps")
        {
            put(&mut options, "ssl", Value::Bool(true));
        }

        Self {
            method: "ftpext".to_owned(),
            errors,
            options,
            link: None,
            is_windows: None,
        }
    }

    fn opt_str(&self, key: &str) -> String {
        self.options
            .get(&Key::from_bytes(key.as_bytes().to_vec()))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default()
    }

    fn opt_port(&self) -> u16 {
        self.options
            .get(&Key::from_bytes(b"port".to_vec()))
            .map(|v| v.to_int().clamp(0, u16::MAX as i64) as u16)
            .unwrap_or(21)
    }

    /// `WP_Filesystem_FTPext::connect()`.
    pub(crate) fn connect(&mut self) -> bool {
        if self.errors.has_non_connect_auth_error() {
            return false;
        }
        let host = self.opt_str("hostname");
        let port = self.opt_port();
        let user = self.opt_str("username");
        let pass = self.opt_str("password");

        let Some(mut link) = FtpExtLink::connect(&host, port, FS_CONNECT_TIMEOUT as u64) else {
            self.errors.add(
                "connect",
                format!("Failed to connect to FTP Server {host}:{port}"),
            );
            self.link = None;
            return false;
        };

        if !link.login(&user, &pass) {
            self.errors
                .add("auth", format!("Username/Password incorrect for {user}"));
            self.link = Some(link);
            return false;
        }

        link.passive = true;
        if (link.timeout_secs as i64) < FS_TIMEOUT {
            link.set_timeout(FS_TIMEOUT as u64);
        }
        self.link = Some(link);
        true
    }

    /// `WP_Filesystem_FTPext::get_contents( $file )`.
    pub(crate) fn get_contents(&mut self, file: &str) -> Value {
        let Some(link) = self.link.as_mut() else {
            return Value::Bool(false);
        };
        match link.fget(file) {
            Some(bytes) => Value::String(bytes),
            None => Value::Bool(false),
        }
    }

    /// `WP_Filesystem_FTPext::get_contents_array( $file )`.
    pub(crate) fn get_contents_array(&mut self, file: &str) -> Value {
        let Value::String(bytes) = self.get_contents(file) else {
            return Value::Bool(false);
        };
        let mut out = PhpArray::new();
        for (idx, part) in bytes.split(|&b| b == b'\n').enumerate() {
            out.insert(Key::Int(idx as i64), Value::String(part.to_vec()));
        }
        Value::Array(out)
    }

    /// `WP_Filesystem_FTPext::put_contents( $file, $contents, $mode = false )`.
    pub(crate) fn put_contents(&mut self, file: &str, contents: &[u8], mode: &Value) -> bool {
        let Some(link) = self.link.as_mut() else {
            return false;
        };
        let ret = link.fput(file, contents);
        self.chmod(file, mode, false);
        ret
    }

    /// `WP_Filesystem_FTPext::cwd()`.
    pub(crate) fn cwd(&mut self) -> Value {
        let Some(link) = self.link.as_mut() else {
            return Value::Bool(false);
        };
        match link.pwd() {
            Some(cwd) if !cwd.is_empty() => text(&trail_slash(&cwd)),
            Some(_) => text(""),
            None => Value::Bool(false),
        }
    }

    /// `WP_Filesystem_FTPext::chdir( $dir )`.
    pub(crate) fn chdir(&mut self, dir: &str) -> bool {
        self.link.as_mut().is_some_and(|l| l.chdir(dir))
    }

    /// `WP_Filesystem_FTPext::chmod( $file, $mode = false, $recursive = false )`.
    pub(crate) fn chmod(&mut self, file: &str, mode: &Value, recursive: bool) -> bool {
        let m = if php_empty(mode) {
            if self.is_file(file) {
                FS_CHMOD_FILE
            } else if self.is_dir(file) {
                FS_CHMOD_DIR
            } else {
                return false;
            }
        } else {
            mode.to_int()
        };

        if recursive
            && self.is_dir(file)
            && let Value::Array(filelist) = self.dirlist(file, true, false)
        {
            let names: Vec<String> = filelist
                .iter()
                .map(|(k, _)| match k {
                    Key::String(s) => String::from_utf8_lossy(s).into_owned(),
                    Key::Int(i) => i.to_string(),
                })
                .collect();
            for name in names {
                self.chmod(&format!("{file}/{name}"), &Value::Int(m), true);
            }
        }

        self.link.as_mut().is_some_and(|l| l.chmod(m, file))
    }

    /// `WP_Filesystem_FTPext::owner( $file )`.
    pub(crate) fn owner(&mut self, file: &str) -> Value {
        if let Value::Array(dir) = self.dirlist(file, true, false)
            && let Some(Value::Array(entry)) = dir.get(&Key::from_bytes(file.as_bytes().to_vec()))
            && let Some(owner) = entry.get(&Key::from_bytes(b"owner".to_vec()))
        {
            return owner.clone();
        }
        text("")
    }

    /// `WP_Filesystem_FTPext::getchmod( $file )`.
    pub(crate) fn getchmod(&mut self, file: &str) -> Value {
        if let Value::Array(dir) = self.dirlist(file, true, false)
            && let Some(Value::Array(entry)) = dir.get(&Key::from_bytes(file.as_bytes().to_vec()))
            && let Some(permsn) = entry.get(&Key::from_bytes(b"permsn".to_vec()))
        {
            return permsn.clone();
        }
        text("")
    }

    /// `WP_Filesystem_FTPext::group( $file )`.
    pub(crate) fn group(&mut self, file: &str) -> Value {
        if let Value::Array(dir) = self.dirlist(file, true, false)
            && let Some(Value::Array(entry)) = dir.get(&Key::from_bytes(file.as_bytes().to_vec()))
            && let Some(group) = entry.get(&Key::from_bytes(b"group".to_vec()))
        {
            return group.clone();
        }
        text("")
    }

    /// `WP_Filesystem_FTPext::copy( $source, $destination, $overwrite = false, $mode = false )`.
    pub(crate) fn copy(
        &mut self,
        source: &str,
        destination: &str,
        overwrite: bool,
        mode: &Value,
    ) -> bool {
        if !overwrite && self.exists(destination) {
            return false;
        }
        let Value::String(content) = self.get_contents(source) else {
            return false;
        };
        self.put_contents(destination, &content, mode)
    }

    /// `WP_Filesystem_FTPext::move( $source, $destination, $overwrite = false )`.
    pub(crate) fn move_path(&mut self, source: &str, destination: &str, _overwrite: bool) -> bool {
        self.link
            .as_mut()
            .is_some_and(|l| l.rename(source, destination))
    }

    /// `WP_Filesystem_FTPext::delete( $file, $recursive = false, $type = false )`.
    pub(crate) fn delete(&mut self, file: &str, recursive: bool, file_type: &Value) -> bool {
        if file.is_empty() || file == "0" {
            return false;
        }
        let is_f = matches!(file_type, Value::String(s) if s.as_slice() == b"f");
        if is_f || self.is_file(file) {
            return self.link.as_mut().is_some_and(|l| l.delete(file));
        }
        if !recursive {
            return self.link.as_mut().is_some_and(|l| l.rmdir(file));
        }
        let prefix = trail_slash(file);
        if let Value::Array(filelist) = self.dirlist(&prefix, true, false) {
            let items: Vec<(String, Value)> = filelist
                .iter()
                .filter_map(|(_, v)| match v {
                    Value::Array(a) => {
                        let name = a
                            .get(&Key::from_bytes(b"name".to_vec()))
                            .map(|x| String::from_utf8_lossy(&x.to_string_bytes()).into_owned())?;
                        let ty = a
                            .get(&Key::from_bytes(b"type".to_vec()))
                            .cloned()
                            .unwrap_or(Value::Bool(false));
                        Some((name, ty))
                    }
                    _ => None,
                })
                .collect();
            for (name, ty) in items {
                self.delete(&format!("{prefix}{name}"), true, &ty);
            }
        }
        self.link.as_mut().is_some_and(|l| l.rmdir(file))
    }

    /// `WP_Filesystem_FTPext::exists( $path )`.
    pub(crate) fn exists(&mut self, path: &str) -> bool {
        if path.is_empty() {
            return false;
        }
        let list = self.link.as_mut().and_then(|l| l.nlist(path));
        let empty = list.as_ref().is_none_or(Vec::is_empty);
        if empty && self.is_dir(path) {
            return true;
        }
        !empty
    }

    /// `WP_Filesystem_FTPext::is_file( $file )`.
    pub(crate) fn is_file(&mut self, file: &str) -> bool {
        self.exists(file) && !self.is_dir(file)
    }

    /// `WP_Filesystem_FTPext::is_dir( $path )`.
    pub(crate) fn is_dir(&mut self, path: &str) -> bool {
        let Value::String(cwd_bytes) = self.cwd() else {
            return false;
        };
        let cwd = String::from_utf8_lossy(&cwd_bytes).into_owned();
        let target = trail_slash(path);
        let result = self.link.as_mut().is_some_and(|l| l.chdir(&target));
        if self.link.is_none() {
            return false;
        }
        let now_cwd = match self.cwd() {
            Value::String(b) => String::from_utf8_lossy(&b).into_owned(),
            _ => String::new(),
        };
        if (result && path == now_cwd) || now_cwd != cwd {
            if let Some(link) = self.link.as_mut() {
                link.chdir(&cwd);
            }
            return true;
        }
        false
    }

    /// `WP_Filesystem_FTPext::is_readable( $file )`.
    pub(crate) fn is_readable(&self, _file: &str) -> bool {
        true
    }

    /// `WP_Filesystem_FTPext::is_writable( $path )`.
    pub(crate) fn is_writable(&self, _path: &str) -> bool {
        true
    }

    /// `WP_Filesystem_FTPext::atime( $file )`.
    pub(crate) fn atime(&self, _file: &str) -> Value {
        Value::Bool(false)
    }

    /// `WP_Filesystem_FTPext::mtime( $file )`.
    pub(crate) fn mtime(&mut self, file: &str) -> Value {
        match self.link.as_mut() {
            Some(l) => Value::Int(l.mdtm(file)),
            None => Value::Bool(false),
        }
    }

    /// `WP_Filesystem_FTPext::size( $file )`.
    pub(crate) fn size(&mut self, file: &str) -> Value {
        let Some(link) = self.link.as_mut() else {
            return Value::Bool(false);
        };
        let sz = link.size(file);
        if sz > -1 {
            Value::Int(sz)
        } else {
            Value::Bool(false)
        }
    }

    /// `WP_Filesystem_FTPext::touch( $file, $time = 0, $atime = 0 )`.
    pub(crate) fn touch(&self, _file: &str, _time: i64, _atime: i64) -> bool {
        false
    }

    /// `WP_Filesystem_FTPext::mkdir( $path, $chmod = false, $chown = false, $chgrp = false )`.
    pub(crate) fn mkdir(&mut self, path: &str, chmod: &Value) -> bool {
        let path = untrail_slash(path);
        if path.is_empty() || path == "0" {
            return false;
        }
        if !self.link.as_mut().is_some_and(|l| l.mkdir(&path)) {
            return false;
        }
        self.chmod(&path, chmod, false);
        true
    }

    /// `WP_Filesystem_FTPext::rmdir( $path, $recursive = false )`.
    pub(crate) fn rmdir(&mut self, path: &str, recursive: bool) -> bool {
        self.delete(path, recursive, &Value::Bool(false))
    }

    /// `WP_Filesystem_FTPext::parselisting( $line )`.
    pub(crate) fn parselisting(&mut self, line: &str) -> Value {
        let is_windows = match self.is_windows {
            Some(v) => v,
            None => {
                let sys = self
                    .link
                    .as_mut()
                    .map(FtpExtLink::systype)
                    .unwrap_or_default();
                let v = sys.to_ascii_lowercase().contains("win");
                self.is_windows = Some(v);
                v
            }
        };
        Self::parselisting_with_os(line, is_windows, current_utc_year())
    }

    pub(crate) fn parselisting_with_os(line: &str, is_windows: bool, now_year: i32) -> Value {
        if is_windows {
            let pat = br"/([0-9]{2})-([0-9]{2})-([0-9]{2}) +([0-9]{2}):([0-9]{2})(AM|PM) +([0-9]+|<DIR>) +(.+)/";
            if let Ok(Some(groups)) = wprs_php::pcre::preg_match(pat, line.as_bytes()) {
                let g = |i: usize| -> &str {
                    groups
                        .get(i)
                        .and_then(|o| *o)
                        .and_then(|(s, e)| line.get(s..e))
                        .unwrap_or("")
                };
                let month: u32 = g(1).parse().unwrap_or(1);
                let day: u32 = g(2).parse().unwrap_or(1);
                let mut year: i32 = g(3).parse().unwrap_or(0);
                if year < 70 {
                    year += 2000;
                } else {
                    year += 1900;
                }
                let hour: u32 = g(4).parse::<u32>().unwrap_or(0)
                    + if g(6).eq_ignore_ascii_case("PM") {
                        12
                    } else {
                        0
                    };
                let min: u32 = g(5).parse().unwrap_or(0);
                let size_or_dir = g(7);
                let name = g(8);
                let isdir = size_or_dir == "<DIR>";
                let mut b = PhpArray::new();
                put(&mut b, "isdir", Value::Bool(isdir));
                put(&mut b, "type", text(if isdir { "d" } else { "f" }));
                put(&mut b, "size", text(size_or_dir));
                put(
                    &mut b,
                    "time",
                    utc_timestamp(year, month, day, hour, min, 0)
                        .map_or(Value::Bool(false), Value::Int),
                );
                put(&mut b, "name", text(name));
                return Value::Array(b);
            }
            return text("");
        }

        // Unix listing: preg_split( '/[ ]/', $line, 9, PREG_SPLIT_NO_EMPTY )
        let mut lucifer: Vec<&str> = Vec::with_capacity(9);
        let mut rest = line;
        for _ in 0..8 {
            rest = rest.trim_start_matches(' ');
            if rest.is_empty() {
                break;
            }
            match rest.find(' ') {
                Some(sp) => {
                    lucifer.push(&rest[..sp]);
                    rest = &rest[sp + 1..];
                }
                None => {
                    lucifer.push(rest);
                    rest = "";
                    break;
                }
            }
        }
        let rest_trimmed = rest.trim_start_matches(' ');
        if !rest_trimmed.is_empty() {
            lucifer.push(rest_trimmed);
        }

        let lcount = lucifer.len();
        if lcount < 8 {
            return text("");
        }

        let perms = lucifer[0];
        let first_char = perms.as_bytes().first().copied().unwrap_or(0);
        let isdir = first_char == b'd';
        let islink = first_char == b'l';
        let ftype = if isdir {
            "d"
        } else if islink {
            "l"
        } else {
            "f"
        };

        let mut b = PhpArray::new();
        put(&mut b, "isdir", Value::Bool(isdir));
        put(&mut b, "islink", Value::Bool(islink));
        put(&mut b, "type", text(ftype));
        put(&mut b, "perms", text(perms));
        put(&mut b, "permsn", text(&getnumchmodfromh(perms.as_bytes())));
        put(&mut b, "number", text(lucifer[1]));
        put(&mut b, "owner", text(lucifer[2]));
        put(&mut b, "group", text(lucifer[3]));
        put(&mut b, "size", text(lucifer[4]));

        let (time_val, raw_name) = if lcount == 8 {
            let mut dparts = lucifer[5].split('-');
            let year: i32 = dparts.next().and_then(|s| s.parse().ok()).unwrap_or(1970);
            let month: u32 = dparts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
            let day: u32 = dparts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
            let mut tparts = lucifer[6].split(':');
            let hour: u32 = tparts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let min: u32 = tparts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            (
                utc_timestamp(year, month, day, hour, min, 0)
                    .map_or(Value::Bool(false), Value::Int),
                lucifer[7],
            )
        } else {
            let month_str = lucifer[5];
            let day: u32 = lucifer[6].parse().unwrap_or(1);
            let (year, hour, min) = if let Ok(Some(g)) =
                wprs_php::pcre::preg_match(br"/([0-9]{2}):([0-9]{2})/", lucifer[7].as_bytes())
            {
                let h = g
                    .get(1)
                    .and_then(|o| *o)
                    .and_then(|(s, e)| lucifer[7].get(s..e))
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                let m = g
                    .get(2)
                    .and_then(|o| *o)
                    .and_then(|(s, e)| lucifer[7].get(s..e))
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                (now_year, h, m)
            } else {
                (lucifer[7].parse::<i32>().unwrap_or(now_year), 0, 0)
            };
            let ts = parse_month_abbrev(month_str)
                .and_then(|mo| utc_timestamp(year, mo, day, hour, min, 0))
                .map_or(Value::Bool(false), Value::Int);
            (ts, lucifer[8])
        };

        let final_name = if islink {
            strip_symlink_target(raw_name)
        } else {
            raw_name.to_owned()
        };
        put(&mut b, "time", time_val);
        put(&mut b, "name", text(&final_name));
        Value::Array(b)
    }

    /// `WP_Filesystem_FTPext::dirlist( $path = '.', $include_hidden = true, $recursive = false )`.
    pub(crate) fn dirlist(&mut self, path: &str, include_hidden: bool, recursive: bool) -> Value {
        if self.link.is_none() {
            return Value::Bool(false);
        }
        let (dir_path, limit_file) = if self.is_file(path) {
            (format!("{}/", php_dirname(path)), Some(php_basename(path)))
        } else {
            (path.to_owned(), None)
        };

        let Some(pwd) = self.link.as_mut().and_then(FtpExtLink::pwd) else {
            return Value::Bool(false);
        };
        if !self.link.as_mut().is_some_and(|l| l.chdir(&dir_path)) {
            return Value::Bool(false);
        }
        let list = self.link.as_mut().and_then(|l| l.rawlist("-a"));
        if let Some(l) = self.link.as_mut() {
            l.chdir(&pwd);
        }
        let Some(lines) = list else {
            return Value::Bool(false);
        };
        if lines.is_empty() {
            return Value::Bool(false);
        }

        let mut entries: Vec<(String, PhpArray)> = Vec::new();
        for line in lines {
            let Value::Array(entry) = self.parselisting(&line) else {
                continue;
            };
            let name = entry
                .get(&Key::from_bytes(b"name".to_vec()))
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            if name == "." || name == ".." {
                continue;
            }
            if !include_hidden && name.starts_with('.') {
                continue;
            }
            if let Some(ref lim) = limit_file
                && &name != lim
            {
                continue;
            }
            entries.push((name, entry));
        }

        let prefix = trail_slash(&dir_path);
        let mut ret = PhpArray::new();
        for (name, mut struc) in entries {
            let is_dir = matches!(
                struc.get(&Key::from_bytes(b"type".to_vec())),
                Some(Value::String(s)) if s.as_slice() == b"d"
            );
            if is_dir {
                let files = if recursive {
                    self.dirlist(&format!("{prefix}{name}"), include_hidden, true)
                } else {
                    Value::Array(PhpArray::new())
                };
                put(&mut struc, "files", files);
            }
            put(&mut ret, &name, Value::Array(struc));
        }
        Value::Array(ret)
    }

    /// `WP_Filesystem_FTPext::__destruct()`.
    pub(crate) fn destruct(&mut self) {
        if let Some(mut link) = self.link.take() {
            link.close();
        }
    }
}

impl Drop for FsFtpext {
    fn drop(&mut self) {
        self.destruct();
    }
}

// ---------------------------------------------------------------------------
// 3. WP_Filesystem_ftpsockets (backed by wprs_admin::class_ftp::FtpBase)
// ---------------------------------------------------------------------------

struct SocketsTransport {
    inner: FtpSockets,
    now: i64,
}

impl SocketsTransport {
    fn new() -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let mut inner = FtpSockets::new(false, false, now);
        inner.state.passive = true;
        Self { inner, now }
    }
}

impl Transport for SocketsTransport {
    fn execute(&mut self, command: &str, action: &str) -> Option<Reply> {
        self.inner.state.ready = true;
        if !self.inner.exec(command, action) {
            return None;
        }
        Some(Reply {
            code: self.inner.state.code,
            message: self.inner.state.message.clone(),
        })
    }

    fn read_reply(&mut self, action: &str) -> Option<Reply> {
        if !self.inner.readmsg(action) {
            return None;
        }
        Some(Reply {
            code: self.inner.state.code,
            message: self.inner.state.message.clone(),
        })
    }

    fn prepare_data(&mut self) -> bool {
        self.prepare_data_mode(ASCII)
    }

    fn prepare_data_mode(&mut self, mode: i64) -> bool {
        self.inner.state.ready = true;
        self.inner.state.passive = true;
        self.inner.data_prepare(mode)
    }

    fn read_data(&mut self) -> Option<String> {
        let bytes = self.inner.data_read(ASCII)?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn read_data_to_writer(&mut self, mode: i64, writer: &mut dyn Write) -> Option<usize> {
        let bytes = self.inner.data_read(mode)?;
        writer.write_all(&bytes).ok()?;
        Some(bytes.len())
    }

    fn write_data_from_reader(&mut self, mode: i64, reader: &mut dyn Read) -> bool {
        let mut buf = Vec::new();
        if reader.read_to_end(&mut buf).is_err() {
            return false;
        }
        self.inner.data_write(mode, &buf)
    }

    fn close_data(&mut self) {
        self.inner.data_close();
    }

    fn close(&mut self) {
        self.inner.quit_transport();
    }

    fn set_timeout(&mut self, seconds: i64) -> bool {
        self.inner.state.timeout = seconds;
        self.inner.set_timeout_sock()
    }

    fn message(&mut self, _text: &str) {}

    fn timestamp(&self) -> i64 {
        self.now
    }

    fn connect(&mut self, host: &str, port: i64) -> bool {
        let p = port.clamp(0, u16::MAX as i64) as u16;
        self.inner.connect_transport(host, p)
    }
}

fn listing_entry_to_php(entry: ListingEntry) -> PhpArray {
    let mut out = PhpArray::new();
    for (k, v) in entry {
        let pv = match v {
            ListingVal::Bool(b) => Value::Bool(b),
            ListingVal::Int(i) => Value::Int(i),
            ListingVal::Str(s) => text(&s),
            ListingVal::Null => Value::Null,
        };
        put(&mut out, &k, pv);
    }
    out
}

/// `WP_Filesystem_ftpsockets` (`wp-admin/includes/class-wp-filesystem-ftpsockets.php`).
pub(crate) struct FsFtpsockets {
    pub method: String,
    pub errors: FsErrors,
    pub options: PhpArray,
    ftp: FtpBase<SocketsTransport>,
}

impl FsFtpsockets {
    /// `WP_Filesystem_ftpsockets::__construct( $opt = null )`.
    pub(crate) fn new(opt: Option<&Value>) -> Self {
        let mut options = PhpArray::new();
        put(&mut options, "port", Value::Int(21));
        put(&mut options, "hostname", text(""));
        put(&mut options, "username", text(""));
        put(&mut options, "password", text(""));

        let mut errors = FsErrors::default();
        let ftp = FtpBase::construct(SocketsTransport::new(), false, false, false);

        let opt_arr = match opt {
            Some(Value::Array(a)) => Some(a),
            _ => None,
        };
        let get_opt =
            |k: &str| -> Option<&Value> { opt_arr?.get(&Key::from_bytes(k.as_bytes().to_vec())) };

        if let Some(port) = get_opt("port")
            && !php_empty(port)
        {
            put(&mut options, "port", Value::Int(port.to_int()));
        }

        match get_opt("hostname") {
            Some(v) if !php_empty(v) => put(&mut options, "hostname", v.clone()),
            _ => errors.add("empty_hostname", "FTP hostname is required".to_owned()),
        }

        match get_opt("username") {
            Some(v) if !php_empty(v) => put(&mut options, "username", v.clone()),
            _ => errors.add("empty_username", "FTP username is required".to_owned()),
        }

        match get_opt("password") {
            Some(v) if !php_empty(v) => put(&mut options, "password", v.clone()),
            _ => errors.add("empty_password", "FTP password is required".to_owned()),
        }

        Self {
            method: "ftpsockets".to_owned(),
            errors,
            options,
            ftp,
        }
    }

    fn opt_str(&self, key: &str) -> String {
        self.options
            .get(&Key::from_bytes(key.as_bytes().to_vec()))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default()
    }

    fn opt_port(&self) -> i64 {
        self.options
            .get(&Key::from_bytes(b"port".to_vec()))
            .map_or(21, Value::to_int)
    }

    /// `WP_Filesystem_ftpsockets::connect()`.
    pub(crate) fn connect(&mut self) -> bool {
        if self.errors.has_non_connect_auth_error() {
            return false;
        }
        let host = self.opt_str("hostname");
        let port = self.opt_port();
        let user = self.opt_str("username");
        let pass = self.opt_str("password");

        self.ftp.set_timeout(FS_CONNECT_TIMEOUT);

        if !self.ftp.set_server(&host, Some(port), false) {
            self.errors.add(
                "connect",
                format!("Failed to connect to FTP Server {host}:{port}"),
            );
            return false;
        }

        if !self.ftp.connect(None) {
            self.errors.add(
                "connect",
                format!("Failed to connect to FTP Server {host}:{port}"),
            );
            return false;
        }

        if !self.ftp.login(Some(&user), Some(&pass)) {
            self.errors
                .add("auth", format!("Username/Password incorrect for {user}"));
            return false;
        }

        self.ftp.set_type(BINARY);
        self.ftp.set_passive(Some(true));
        self.ftp.set_timeout(FS_TIMEOUT);
        true
    }

    /// `WP_Filesystem_ftpsockets::get_contents( $file )`.
    pub(crate) fn get_contents(&mut self, file: &str) -> Value {
        if !self.exists(file) {
            return Value::Bool(false);
        }
        let mut cursor = Cursor::new(Vec::new());
        if self.ftp.fget(&mut cursor, file, 0).is_none() {
            return text("");
        }
        Value::String(cursor.into_inner())
    }

    /// `WP_Filesystem_ftpsockets::get_contents_array( $file )`.
    pub(crate) fn get_contents_array(&mut self, file: &str) -> Value {
        let Value::String(bytes) = self.get_contents(file) else {
            return Value::Bool(false);
        };
        let mut out = PhpArray::new();
        for (idx, part) in bytes.split(|&b| b == b'\n').enumerate() {
            out.insert(Key::Int(idx as i64), Value::String(part.to_vec()));
        }
        Value::Array(out)
    }

    /// `WP_Filesystem_ftpsockets::put_contents( $file, $contents, $mode = false )`.
    pub(crate) fn put_contents(&mut self, file: &str, contents: &[u8], mode: &Value) -> bool {
        let mut cursor = Cursor::new(contents);
        let ret = self.ftp.fput(file, &mut cursor, 0);
        self.chmod(file, mode, false);
        ret
    }

    /// `WP_Filesystem_ftpsockets::cwd()`.
    pub(crate) fn cwd(&mut self) -> Value {
        match self.ftp.pwd() {
            Some(s) if !s.is_empty() => text(&trail_slash(s)),
            Some(_) => text(""),
            None => Value::Bool(false),
        }
    }

    /// `WP_Filesystem_ftpsockets::chdir( $dir )`.
    pub(crate) fn chdir(&mut self, dir: &str) -> bool {
        self.ftp.chdir(dir)
    }

    /// `WP_Filesystem_ftpsockets::chmod( $file, $mode = false, $recursive = false )`.
    pub(crate) fn chmod(&mut self, file: &str, mode: &Value, recursive: bool) -> bool {
        let m = if php_empty(mode) {
            if self.is_file(file) {
                FS_CHMOD_FILE
            } else if self.is_dir(file) {
                FS_CHMOD_DIR
            } else {
                return false;
            }
        } else {
            mode.to_int()
        };

        if recursive
            && self.is_dir(file)
            && let Value::Array(filelist) = self.dirlist(file, true, false)
        {
            let names: Vec<String> = filelist
                .iter()
                .map(|(k, _)| match k {
                    Key::String(s) => String::from_utf8_lossy(s).into_owned(),
                    Key::Int(i) => i.to_string(),
                })
                .collect();
            for name in names {
                self.chmod(&format!("{file}/{name}"), &Value::Int(m), true);
            }
        }

        self.ftp.chmod(file, m)
    }

    /// `WP_Filesystem_ftpsockets::owner( $file )`.
    pub(crate) fn owner(&mut self, file: &str) -> Value {
        if let Value::Array(dir) = self.dirlist(file, true, false)
            && let Some(Value::Array(entry)) = dir.get(&Key::from_bytes(file.as_bytes().to_vec()))
            && let Some(owner) = entry.get(&Key::from_bytes(b"owner".to_vec()))
        {
            return owner.clone();
        }
        text("")
    }

    /// `WP_Filesystem_ftpsockets::getchmod( $file )`.
    pub(crate) fn getchmod(&mut self, file: &str) -> Value {
        if let Value::Array(dir) = self.dirlist(file, true, false)
            && let Some(Value::Array(entry)) = dir.get(&Key::from_bytes(file.as_bytes().to_vec()))
            && let Some(permsn) = entry.get(&Key::from_bytes(b"permsn".to_vec()))
        {
            return permsn.clone();
        }
        text("")
    }

    /// `WP_Filesystem_ftpsockets::group( $file )`.
    pub(crate) fn group(&mut self, file: &str) -> Value {
        if let Value::Array(dir) = self.dirlist(file, true, false)
            && let Some(Value::Array(entry)) = dir.get(&Key::from_bytes(file.as_bytes().to_vec()))
            && let Some(group) = entry.get(&Key::from_bytes(b"group".to_vec()))
        {
            return group.clone();
        }
        text("")
    }

    /// `WP_Filesystem_ftpsockets::copy( $source, $destination, $overwrite = false, $mode = false )`.
    pub(crate) fn copy(
        &mut self,
        source: &str,
        destination: &str,
        overwrite: bool,
        mode: &Value,
    ) -> bool {
        if !overwrite && self.exists(destination) {
            return false;
        }
        let Value::String(content) = self.get_contents(source) else {
            return false;
        };
        self.put_contents(destination, &content, mode)
    }

    /// `WP_Filesystem_ftpsockets::move( $source, $destination, $overwrite = false )`.
    pub(crate) fn move_path(&mut self, source: &str, destination: &str, _overwrite: bool) -> bool {
        self.ftp.rename(source, destination)
    }

    /// `WP_Filesystem_ftpsockets::delete( $file, $recursive = false, $type = false )`.
    pub(crate) fn delete(&mut self, file: &str, recursive: bool, file_type: &Value) -> bool {
        if file.is_empty() || file == "0" {
            return false;
        }
        let is_f = matches!(file_type, Value::String(s) if s.as_slice() == b"f");
        if is_f || self.is_file(file) {
            return self.ftp.delete(file);
        }
        if !recursive {
            return self.ftp.rmdir(file);
        }
        self.ftp.mdel(file, false)
    }

    /// `WP_Filesystem_ftpsockets::exists( $path )`.
    pub(crate) fn exists(&mut self, path: &str) -> bool {
        if path.is_empty() {
            return false;
        }
        let empty = match self.ftp.nlist(path, "") {
            Some(Listing::Lines(lines)) => lines.is_empty(),
            Some(Listing::Immediate) | None => true,
        };
        if empty && self.is_dir(path) {
            return true;
        }
        !empty
    }

    /// `WP_Filesystem_ftpsockets::is_file( $file )`.
    pub(crate) fn is_file(&mut self, file: &str) -> bool {
        if self.is_dir(file) {
            return false;
        }
        self.exists(file)
    }

    /// `WP_Filesystem_ftpsockets::is_dir( $path )`.
    pub(crate) fn is_dir(&mut self, path: &str) -> bool {
        let Value::String(cwd_bytes) = self.cwd() else {
            return false;
        };
        let cwd = String::from_utf8_lossy(&cwd_bytes).into_owned();
        if cwd.is_empty() {
            return false;
        }
        if self.chdir(path) {
            self.chdir(&cwd);
            return true;
        }
        false
    }

    /// `WP_Filesystem_ftpsockets::is_readable( $file )`.
    pub(crate) fn is_readable(&self, _file: &str) -> bool {
        true
    }

    /// `WP_Filesystem_ftpsockets::is_writable( $path )`.
    pub(crate) fn is_writable(&self, _path: &str) -> bool {
        true
    }

    /// `WP_Filesystem_ftpsockets::atime( $file )`.
    pub(crate) fn atime(&self, _file: &str) -> Value {
        Value::Bool(false)
    }

    /// `WP_Filesystem_ftpsockets::mtime( $file )`.
    pub(crate) fn mtime(&mut self, file: &str) -> Value {
        match self.ftp.mdtm(file) {
            Some(ts) => Value::Int(ts),
            None => Value::Bool(false),
        }
    }

    /// `WP_Filesystem_ftpsockets::size( $file )`.
    pub(crate) fn size(&mut self, file: &str) -> Value {
        match self.ftp.filesize(file) {
            Some(s) => Value::Int(s.trim().parse::<i64>().unwrap_or(0)),
            None => Value::Bool(false),
        }
    }

    /// `WP_Filesystem_ftpsockets::touch( $file, $time = 0, $atime = 0 )`.
    pub(crate) fn touch(&self, _file: &str, _time: i64, _atime: i64) -> bool {
        false
    }

    /// `WP_Filesystem_ftpsockets::mkdir( $path, $chmod = false, $chown = false, $chgrp = false )`.
    pub(crate) fn mkdir(&mut self, path: &str, chmod: &Value) -> bool {
        let path = untrail_slash(path);
        if path.is_empty() || path == "0" {
            return false;
        }
        if !self.ftp.mkdir(&path) {
            return false;
        }
        let mode = if php_empty(chmod) {
            Value::Int(FS_CHMOD_DIR)
        } else {
            chmod.clone()
        };
        self.chmod(&path, &mode, false);
        true
    }

    /// `WP_Filesystem_ftpsockets::rmdir( $path, $recursive = false )`.
    pub(crate) fn rmdir(&mut self, path: &str, recursive: bool) -> bool {
        self.delete(path, recursive, &Value::Bool(false))
    }

    /// `WP_Filesystem_ftpsockets::dirlist( $path = '.', $include_hidden = true, $recursive = false )`.
    pub(crate) fn dirlist(&mut self, path: &str, include_hidden: bool, recursive: bool) -> Value {
        let (dir_path, limit_file) = if self.is_file(path) {
            (format!("{}/", php_dirname(path)), Some(php_basename(path)))
        } else {
            (path.to_owned(), None)
        };

        let Some(list) = self.ftp.dirlist(&dir_path) else {
            return Value::Bool(false);
        };
        if list.is_empty() && !self.exists(&dir_path) {
            return Value::Bool(false);
        }

        let prefix = trail_slash(&dir_path);
        let mut ret = PhpArray::new();
        for (_, raw_entry) in list {
            let mut struc = listing_entry_to_php(raw_entry);
            let mut name = struc
                .get(&Key::from_bytes(b"name".to_vec()))
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            if name == "." || name == ".." {
                continue;
            }
            if !include_hidden && name.starts_with('.') {
                continue;
            }
            if let Some(ref lim) = limit_file
                && &name != lim
            {
                continue;
            }
            let is_dir = matches!(
                struc.get(&Key::from_bytes(b"type".to_vec())),
                Some(Value::String(s)) if s.as_slice() == b"d"
            );
            if is_dir {
                let files = if recursive {
                    self.dirlist(&format!("{prefix}{name}"), include_hidden, true)
                } else {
                    Value::Array(PhpArray::new())
                };
                put(&mut struc, "files", files);
            }
            if struc
                .get(&Key::from_bytes(b"islink".to_vec()))
                .is_some_and(Value::to_bool)
            {
                name = strip_symlink_target(&name);
                put(&mut struc, "name", text(&name));
            }
            if let Some(perms) = struc.get(&Key::from_bytes(b"perms".to_vec())) {
                let permsn = getnumchmodfromh(&perms.to_string_bytes());
                put(&mut struc, "permsn", text(&permsn));
            }
            put(&mut ret, &name, Value::Array(struc));
        }
        Value::Array(ret)
    }

    /// `WP_Filesystem_ftpsockets::__destruct()`.
    pub(crate) fn destruct(&mut self) {
        self.ftp.quit(false);
    }
}

impl Drop for FsFtpsockets {
    fn drop(&mut self) {
        self.destruct();
    }
}

// ---------------------------------------------------------------------------
// 4. WP_Filesystem_SSH2
// ---------------------------------------------------------------------------

/// Optional backend for `WP_Filesystem_SSH2` when an SSH2/SFTP transport is wired.
pub(crate) trait Ssh2Backend {
    fn connect(&mut self, host: &str, port: u16, hostkey: Option<&str>) -> bool;
    fn auth_password(&mut self, user: &str, pass: &str) -> bool;
    fn auth_pubkey_file(&mut self, user: &str, pubkey: &str, privkey: &str, pass: &str) -> bool;
    fn init_sftp(&mut self) -> Option<String>;
    fn exec(&mut self, command: &str) -> Option<String>;
    fn sftp_realpath(&mut self, path: &str) -> Option<String>;
    fn sftp_read(&mut self, path: &str) -> Option<Vec<u8>>;
    fn sftp_write(&mut self, path: &str, data: &[u8]) -> Option<usize>;
    fn sftp_rename(&mut self, src: &str, dst: &str) -> bool;
    fn sftp_unlink(&mut self, path: &str) -> bool;
    fn sftp_rmdir(&mut self, path: &str) -> bool;
    fn sftp_mkdir(&mut self, path: &str, mode: i64, recursive: bool) -> bool;
    fn sftp_chmod(&mut self, path: &str, mode: i64) -> bool;
    fn sftp_exists(&mut self, path: &str) -> bool;
    fn sftp_is_file(&mut self, path: &str) -> bool;
    fn sftp_is_dir(&mut self, path: &str) -> bool;
    fn sftp_is_readable(&mut self, path: &str) -> bool;
    fn sftp_atime(&mut self, path: &str) -> Option<i64>;
    fn sftp_mtime(&mut self, path: &str) -> Option<i64>;
    fn sftp_size(&mut self, path: &str) -> Option<i64>;
    fn sftp_perms(&mut self, path: &str) -> Option<i64>;
    fn sftp_owner(&mut self, path: &str) -> Option<Value>;
    fn sftp_group(&mut self, path: &str) -> Option<Value>;
    fn sftp_readdir(&mut self, path: &str) -> Option<Vec<String>>;
}

/// `WP_Filesystem_SSH2` (`wp-admin/includes/class-wp-filesystem-ssh2.php`).
pub(crate) struct FsSsh2 {
    pub method: String,
    pub errors: FsErrors,
    pub options: PhpArray,
    pub keys: bool,
    pub link: bool,
    pub sftp_link: Option<String>,
    backend: Option<Box<dyn Ssh2Backend>>,
}

impl FsSsh2 {
    /// `WP_Filesystem_SSH2::__construct( $opt = null )`.
    pub(crate) fn new(
        opt: Option<&Value>,
        ssh2_ext_loaded: bool,
        backend: Option<Box<dyn Ssh2Backend>>,
    ) -> Self {
        let mut options = PhpArray::new();
        put(&mut options, "port", Value::Int(22));
        put(&mut options, "hostname", text(""));
        put(&mut options, "username", text(""));
        put(&mut options, "password", Value::Null);

        let mut errors = FsErrors::default();
        if !ssh2_ext_loaded {
            errors.add(
                "no_ssh2_ext",
                "The ssh2 PHP extension is not available".to_owned(),
            );
            return Self {
                method: "ssh2".to_owned(),
                errors,
                options,
                keys: false,
                link: false,
                sftp_link: None,
                backend,
            };
        }

        let opt_arr = match opt {
            Some(Value::Array(a)) => Some(a),
            _ => None,
        };
        let get_opt =
            |k: &str| -> Option<&Value> { opt_arr?.get(&Key::from_bytes(k.as_bytes().to_vec())) };

        if let Some(port) = get_opt("port")
            && !php_empty(port)
        {
            put(&mut options, "port", port.clone());
        }

        match get_opt("hostname") {
            Some(v) if !php_empty(v) => put(&mut options, "hostname", v.clone()),
            _ => errors.add("empty_hostname", "SSH2 hostname is required".to_owned()),
        }

        let mut keys = false;
        if let (Some(pubk), Some(privk)) = (get_opt("public_key"), get_opt("private_key"))
            && !php_empty(pubk)
            && !php_empty(privk)
        {
            put(&mut options, "public_key", pubk.clone());
            put(&mut options, "private_key", privk.clone());
            let mut hk = PhpArray::new();
            put(&mut hk, "hostkey", text("ssh-rsa,ssh-ed25519"));
            put(&mut options, "hostkey", Value::Array(hk));
            keys = true;
        }

        match get_opt("username") {
            Some(v) if !php_empty(v) => put(&mut options, "username", v.clone()),
            _ => errors.add("empty_username", "SSH2 username is required".to_owned()),
        }

        if let Some(pw) = get_opt("password")
            && !php_empty(pw)
        {
            put(&mut options, "password", pw.clone());
        } else if !keys {
            errors.add("empty_password", "SSH2 password is required".to_owned());
        }

        Self {
            method: "ssh2".to_owned(),
            errors,
            options,
            keys,
            link: false,
            sftp_link: None,
            backend,
        }
    }

    fn opt_str(&self, key: &str) -> String {
        self.options
            .get(&Key::from_bytes(key.as_bytes().to_vec()))
            .map(|v| match v {
                Value::Null => String::new(),
                _ => String::from_utf8_lossy(&v.to_string_bytes()).into_owned(),
            })
            .unwrap_or_default()
    }

    fn opt_port(&self) -> u16 {
        self.options
            .get(&Key::from_bytes(b"port".to_vec()))
            .map(|v| v.to_int().clamp(0, u16::MAX as i64) as u16)
            .unwrap_or(22)
    }

    /// `WP_Filesystem_SSH2::connect()`.
    pub(crate) fn connect(&mut self) -> bool {
        if self.errors.has_non_connect_auth_error() {
            return false;
        }
        let host = self.opt_str("hostname");
        let port = self.opt_port();
        let user = self.opt_str("username");
        let pass = self.opt_str("password");
        let pubkey = self.opt_str("public_key");
        let privkey = self.opt_str("private_key");
        let hostkey = self
            .options
            .get(&Key::from_bytes(b"hostkey".to_vec()))
            .and_then(|v| match v {
                Value::Array(a) => a
                    .get(&Key::from_bytes(b"hostkey".to_vec()))
                    .map(|x| String::from_utf8_lossy(&x.to_string_bytes()).into_owned()),
                _ => None,
            });

        let connected = self
            .backend
            .as_mut()
            .is_some_and(|b| b.connect(&host, port, hostkey.as_deref()));
        self.link = connected;
        if !connected {
            self.errors.add(
                "connect",
                format!("Failed to connect to SSH2 Server {host}:{port}"),
            );
            return false;
        }

        if !self.keys {
            let ok = self
                .backend
                .as_mut()
                .is_some_and(|b| b.auth_password(&user, &pass));
            if !ok {
                self.errors
                    .add("auth", format!("Username/Password incorrect for {user}"));
                return false;
            }
        } else {
            let ok = self
                .backend
                .as_mut()
                .is_some_and(|b| b.auth_pubkey_file(&user, &pubkey, &privkey, &pass));
            if !ok {
                self.errors.add(
                    "auth",
                    format!("Public and Private keys incorrect for {user}"),
                );
                return false;
            }
        }

        let sftp = self.backend.as_mut().and_then(|b| b.init_sftp());
        if sftp.is_none() {
            self.errors.add(
                "connect",
                format!(
                    "Failed to initialize a SFTP subsystem session with the SSH2 Server {host}:{port}"
                ),
            );
            return false;
        }
        self.sftp_link = sftp;
        true
    }

    /// `WP_Filesystem_SSH2::sftp_path( $path )`.
    pub(crate) fn sftp_path(&self, path: &str) -> String {
        let p = if path == "/" { "/./" } else { path };
        let link = self.sftp_link.as_deref().unwrap_or("");
        format!("ssh2.sftp://{link}/{}", p.trim_start_matches('/'))
    }

    /// `WP_Filesystem_SSH2::run_command( $command, $returnbool = false )`.
    pub(crate) fn run_command(&mut self, command: &str, returnbool: bool) -> Value {
        if !self.link {
            return Value::Bool(false);
        }
        let Some(data) = self.backend.as_mut().and_then(|b| b.exec(command)) else {
            self.errors
                .add("command", format!("Unable to perform command: {command}"));
            return Value::Bool(false);
        };
        if returnbool {
            Value::Bool(!data.trim().is_empty())
        } else {
            text(&data)
        }
    }

    /// `WP_Filesystem_SSH2::get_contents( $file )`.
    pub(crate) fn get_contents(&mut self, file: &str) -> Value {
        match self.backend.as_mut().and_then(|b| b.sftp_read(file)) {
            Some(bytes) => Value::String(bytes),
            None => Value::Bool(false),
        }
    }

    /// `WP_Filesystem_SSH2::get_contents_array( $file )`.
    pub(crate) fn get_contents_array(&mut self, file: &str) -> Value {
        let Some(bytes) = self.backend.as_mut().and_then(|b| b.sftp_read(file)) else {
            return Value::Bool(false);
        };
        let mut lines = PhpArray::new();
        let mut start = 0;
        let mut index = 0;
        while start < bytes.len() {
            let end = bytes[start..]
                .iter()
                .position(|c| *c == b'\n')
                .map_or(bytes.len(), |p| start + p + 1);
            lines.insert(Key::Int(index), Value::String(bytes[start..end].to_vec()));
            index += 1;
            start = end;
        }
        Value::Array(lines)
    }

    /// `WP_Filesystem_SSH2::put_contents( $file, $contents, $mode = false )`.
    pub(crate) fn put_contents(&mut self, file: &str, contents: &[u8], mode: &Value) -> bool {
        let written = self
            .backend
            .as_mut()
            .and_then(|b| b.sftp_write(file, contents));
        if written != Some(contents.len()) {
            return false;
        }
        self.chmod(file, mode, false);
        true
    }

    /// `WP_Filesystem_SSH2::cwd()`.
    pub(crate) fn cwd(&mut self) -> Value {
        if self.sftp_link.is_none() {
            return Value::Bool(false);
        }
        match self.backend.as_mut().and_then(|b| b.sftp_realpath(".")) {
            Some(cwd) => text(&trail_slash(cwd.trim())),
            None => Value::Bool(false),
        }
    }

    /// `WP_Filesystem_SSH2::chdir( $dir )`.
    pub(crate) fn chdir(&mut self, dir: &str) -> bool {
        self.run_command(&format!("cd {dir}"), true).to_bool()
    }

    /// `WP_Filesystem_SSH2::chgrp( $file, $group, $recursive = false )`.
    pub(crate) fn chgrp(&mut self, file: &str, group: &str, recursive: bool) -> bool {
        if !self.exists(file) {
            return false;
        }
        let cmd = if !recursive || !self.is_dir(file) {
            format!("chgrp {} {}", escapeshellarg(group), escapeshellarg(file))
        } else {
            format!(
                "chgrp -R {} {}",
                escapeshellarg(group),
                escapeshellarg(file)
            )
        };
        self.run_command(&cmd, true).to_bool()
    }

    /// `WP_Filesystem_SSH2::chmod( $file, $mode = false, $recursive = false )`.
    pub(crate) fn chmod(&mut self, file: &str, mode: &Value, recursive: bool) -> bool {
        if !self.exists(file) {
            return false;
        }
        let m = if php_empty(mode) {
            if self.is_file(file) {
                FS_CHMOD_FILE
            } else if self.is_dir(file) {
                FS_CHMOD_DIR
            } else {
                return false;
            }
        } else {
            mode.to_int()
        };
        let cmd = if !recursive || !self.is_dir(file) {
            format!("chmod {m:o} {}", escapeshellarg(file))
        } else {
            format!("chmod -R {m:o} {}", escapeshellarg(file))
        };
        self.run_command(&cmd, true).to_bool()
    }

    /// `WP_Filesystem_SSH2::chown( $file, $owner, $recursive = false )`.
    pub(crate) fn chown(&mut self, file: &str, owner: &str, recursive: bool) -> bool {
        if !self.exists(file) {
            return false;
        }
        let cmd = if !recursive || !self.is_dir(file) {
            format!("chown {} {}", escapeshellarg(owner), escapeshellarg(file))
        } else {
            format!(
                "chown -R {} {}",
                escapeshellarg(owner),
                escapeshellarg(file)
            )
        };
        self.run_command(&cmd, true).to_bool()
    }

    /// `WP_Filesystem_SSH2::owner( $file )`.
    pub(crate) fn owner(&mut self, file: &str) -> Value {
        self.backend
            .as_mut()
            .and_then(|b| b.sftp_owner(file))
            .unwrap_or(Value::Bool(false))
    }

    /// `WP_Filesystem_SSH2::getchmod( $file )`.
    pub(crate) fn getchmod(&mut self, file: &str) -> Value {
        let Some(perms) = self.backend.as_mut().and_then(|b| b.sftp_perms(file)) else {
            return text("");
        };
        let oct = format!("{perms:o}");
        let tail = if oct.len() >= 3 {
            &oct[oct.len() - 3..]
        } else {
            &oct
        };
        text(tail)
    }

    /// `WP_Filesystem_SSH2::group( $file )`.
    pub(crate) fn group(&mut self, file: &str) -> Value {
        self.backend
            .as_mut()
            .and_then(|b| b.sftp_group(file))
            .unwrap_or(Value::Bool(false))
    }

    /// `WP_Filesystem_SSH2::copy( $source, $destination, $overwrite = false, $mode = false )`.
    pub(crate) fn copy(
        &mut self,
        source: &str,
        destination: &str,
        overwrite: bool,
        mode: &Value,
    ) -> bool {
        if !overwrite && self.exists(destination) {
            return false;
        }
        let Value::String(content) = self.get_contents(source) else {
            return false;
        };
        self.put_contents(destination, &content, mode)
    }

    /// `WP_Filesystem_SSH2::move( $source, $destination, $overwrite = false )`.
    pub(crate) fn move_path(&mut self, source: &str, destination: &str, overwrite: bool) -> bool {
        if self.exists(destination) {
            if overwrite {
                self.delete(destination, false, &text("f"));
            } else {
                return false;
            }
        }
        if self.sftp_link.is_none() {
            return false;
        }
        self.backend
            .as_mut()
            .is_some_and(|b| b.sftp_rename(source, destination))
    }

    /// `WP_Filesystem_SSH2::delete( $file, $recursive = false, $type = false )`.
    pub(crate) fn delete(&mut self, file: &str, recursive: bool, file_type: &Value) -> bool {
        if self.sftp_link.is_none() {
            return false;
        }
        let is_f = matches!(file_type, Value::String(s) if s.as_slice() == b"f");
        if is_f || self.is_file(file) {
            return self.backend.as_mut().is_some_and(|b| b.sftp_unlink(file));
        }
        if !recursive {
            return self.backend.as_mut().is_some_and(|b| b.sftp_rmdir(file));
        }
        if let Value::Array(filelist) = self.dirlist(file, true, false) {
            let items: Vec<(String, Value)> = filelist
                .iter()
                .map(|(k, v)| {
                    let name = match k {
                        Key::String(s) => String::from_utf8_lossy(s).into_owned(),
                        Key::Int(i) => i.to_string(),
                    };
                    let ty = match v {
                        Value::Array(a) => a
                            .get(&Key::from_bytes(b"type".to_vec()))
                            .cloned()
                            .unwrap_or(Value::Bool(false)),
                        _ => Value::Bool(false),
                    };
                    (name, ty)
                })
                .collect();
            for (name, ty) in items {
                self.delete(&format!("{file}/{name}"), true, &ty);
            }
        }
        self.backend.as_mut().is_some_and(|b| b.sftp_rmdir(file))
    }

    /// `WP_Filesystem_SSH2::exists( $path )`.
    pub(crate) fn exists(&mut self, path: &str) -> bool {
        self.backend.as_mut().is_some_and(|b| b.sftp_exists(path))
    }

    /// `WP_Filesystem_SSH2::is_file( $file )`.
    pub(crate) fn is_file(&mut self, file: &str) -> bool {
        self.backend.as_mut().is_some_and(|b| b.sftp_is_file(file))
    }

    /// `WP_Filesystem_SSH2::is_dir( $path )`.
    pub(crate) fn is_dir(&mut self, path: &str) -> bool {
        self.backend.as_mut().is_some_and(|b| b.sftp_is_dir(path))
    }

    /// `WP_Filesystem_SSH2::is_readable( $file )`.
    pub(crate) fn is_readable(&mut self, file: &str) -> bool {
        self.backend
            .as_mut()
            .is_some_and(|b| b.sftp_is_readable(file))
    }

    /// `WP_Filesystem_SSH2::is_writable( $path )`.
    pub(crate) fn is_writable(&self, _path: &str) -> bool {
        true
    }

    /// `WP_Filesystem_SSH2::atime( $file )`.
    pub(crate) fn atime(&mut self, file: &str) -> Value {
        self.backend
            .as_mut()
            .and_then(|b| b.sftp_atime(file))
            .map_or(Value::Bool(false), Value::Int)
    }

    /// `WP_Filesystem_SSH2::mtime( $file )`.
    pub(crate) fn mtime(&mut self, file: &str) -> Value {
        self.backend
            .as_mut()
            .and_then(|b| b.sftp_mtime(file))
            .map_or(Value::Bool(false), Value::Int)
    }

    /// `WP_Filesystem_SSH2::size( $file )`.
    pub(crate) fn size(&mut self, file: &str) -> Value {
        self.backend
            .as_mut()
            .and_then(|b| b.sftp_size(file))
            .map_or(Value::Bool(false), Value::Int)
    }

    /// `WP_Filesystem_SSH2::touch( $file, $time = 0, $atime = 0 )`.
    pub(crate) fn touch(&self, _file: &str, _time: i64, _atime: i64) -> bool {
        false
    }

    /// `WP_Filesystem_SSH2::mkdir( $path, $chmod = false, $chown = false, $chgrp = false )`.
    pub(crate) fn mkdir(
        &mut self,
        path: &str,
        chmod: &Value,
        chown: &Value,
        chgrp: &Value,
    ) -> bool {
        if self.sftp_link.is_none() {
            return false;
        }
        let path = untrail_slash(path);
        if path.is_empty() || path == "0" {
            return false;
        }
        let m = if php_empty(chmod) {
            FS_CHMOD_DIR
        } else {
            chmod.to_int()
        };
        if !self
            .backend
            .as_mut()
            .is_some_and(|b| b.sftp_mkdir(&path, m, true))
        {
            return false;
        }
        if let Some(b) = self.backend.as_mut() {
            b.sftp_chmod(&path, m);
        }
        if !php_empty(chown) {
            let owner = String::from_utf8_lossy(&chown.to_string_bytes()).into_owned();
            self.chown(&path, &owner, false);
        }
        if !php_empty(chgrp) {
            let group = String::from_utf8_lossy(&chgrp.to_string_bytes()).into_owned();
            self.chgrp(&path, &group, false);
        }
        true
    }

    /// `WP_Filesystem_SSH2::rmdir( $path, $recursive = false )`.
    pub(crate) fn rmdir(&mut self, path: &str, recursive: bool) -> bool {
        self.delete(path, recursive, &Value::Bool(false))
    }

    /// `WP_Filesystem_SSH2::dirlist( $path, $include_hidden = true, $recursive = false )`.
    pub(crate) fn dirlist(&mut self, path: &str, include_hidden: bool, recursive: bool) -> Value {
        let (dir_path, limit_file) = if self.is_file(path) {
            (php_dirname(path), Some(php_basename(path)))
        } else {
            (path.to_owned(), None)
        };
        if !self.is_dir(&dir_path) || !self.is_readable(&dir_path) {
            return Value::Bool(false);
        }
        let Some(entries) = self
            .backend
            .as_mut()
            .and_then(|b| b.sftp_readdir(&dir_path))
        else {
            return Value::Bool(false);
        };

        let prefix = trail_slash(&dir_path);
        let mut ret = PhpArray::new();
        for entry in entries {
            if entry == "." || entry == ".." {
                continue;
            }
            if !include_hidden && entry.starts_with('.') {
                continue;
            }
            if let Some(ref lim) = limit_file
                && &entry != lim
            {
                continue;
            }
            let full = format!("{prefix}{entry}");
            let mut struc = PhpArray::new();
            put(&mut struc, "name", text(&entry));
            let oct = match self.getchmod(&full) {
                Value::String(s) => String::from_utf8_lossy(&s).into_owned(),
                _ => String::new(),
            };
            let perms = gethchmod_from(&oct);
            let permsn = getnumchmodfromh(perms.as_bytes());
            put(&mut struc, "perms", text(&perms));
            put(&mut struc, "permsn", text(&permsn));
            put(&mut struc, "number", Value::Bool(false));
            let owner = self.owner(&full);
            put(&mut struc, "owner", owner);
            let group = self.group(&full);
            put(&mut struc, "group", group);
            let size = self.size(&full);
            put(&mut struc, "size", size);
            let mtime = self.mtime(&full);
            let (lastmod, time_str) = match mtime {
                Value::Int(t) => {
                    let (lm, tm) = gmdate_parts(t);
                    (text(&lm), text(&tm))
                }
                _ => (Value::Bool(false), Value::Bool(false)),
            };
            put(&mut struc, "lastmodunix", mtime);
            put(&mut struc, "lastmod", lastmod);
            put(&mut struc, "time", time_str);
            let is_dir = self.is_dir(&full);
            put(&mut struc, "type", text(if is_dir { "d" } else { "f" }));
            if is_dir {
                let files = if recursive {
                    self.dirlist(&full, include_hidden, true)
                } else {
                    Value::Array(PhpArray::new())
                };
                put(&mut struc, "files", files);
            }
            put(&mut ret, &entry, Value::Array(struc));
        }
        Value::Array(ret)
    }
}

fn gmdate_parts(t: i64) -> (String, String) {
    let dt = chrono::DateTime::from_timestamp(t, 0).unwrap_or_default();
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mon = months[(dt.month() - 1) as usize];
    let day = dt.day();
    let sec_of_day = t.rem_euclid(86_400);
    let hour = sec_of_day / 3600;
    let h12 = if hour % 12 == 0 { 12 } else { hour % 12 };
    (
        format!("{mon} {day}"),
        format!(
            "{:02}:{:02}:{:02}",
            h12,
            (sec_of_day / 60) % 60,
            sec_of_day % 60
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn ftpext_read_reply_buffers_pipelined_and_multiline_replies() {
        use std::net::{Shutdown, TcpListener};

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        server
            .write_all(
                b"150 Opening data connection\r\n226 Transfer complete\r\n\
                  211-Features:\r\n MDTM\r\n SIZE\r\n211 End\r\n250 OK\r\n",
            )
            .unwrap();
        server.shutdown(Shutdown::Write).unwrap();

        let mut link = FtpExtLink {
            control: BufReader::new(stream),
            timeout_secs: 30,
            passive: true,
        };
        assert_eq!(link.read_reply().unwrap().0, 150);
        assert_eq!(link.read_reply().unwrap().0, 226);
        let (code, feat) = link.read_reply().unwrap();
        assert_eq!(code, 211);
        assert!(feat.contains("MDTM") && feat.contains("211 End"));
        assert_eq!(link.read_reply().unwrap().0, 250);
    }

    #[test]
    fn parselisting_unix_and_windows() {
        // Unix 9-field with explicit year
        let v = FsFtpext::parselisting_with_os(
            "-rw-r--r-- 1 alice staff 1234 Jan 15 2024 hello.txt",
            false,
            2026,
        );
        let Value::Array(a) = v else {
            panic!("expected array");
        };
        assert_eq!(
            a.get(&Key::from_bytes(b"name".to_vec())),
            Some(&text("hello.txt"))
        );
        assert_eq!(
            a.get(&Key::from_bytes(b"permsn".to_vec())),
            Some(&text("0644"))
        );
        assert_eq!(a.get(&Key::from_bytes(b"type".to_vec())), Some(&text("f")));
        assert_eq!(
            a.get(&Key::from_bytes(b"time".to_vec())),
            Some(&Value::Int(utc_timestamp(2024, 1, 15, 0, 0, 0).unwrap()))
        );

        // Unix 9-field symlink
        let v = FsFtpext::parselisting_with_os(
            "lrwxrwxrwx 1 root wheel 11 Nov 14 10:30 link -> target.txt",
            false,
            2026,
        );
        let Value::Array(a) = v else {
            panic!("expected array");
        };
        assert_eq!(
            a.get(&Key::from_bytes(b"name".to_vec())),
            Some(&text("link"))
        );
        assert_eq!(a.get(&Key::from_bytes(b"type".to_vec())), Some(&text("l")));
        assert_eq!(
            a.get(&Key::from_bytes(b"islink".to_vec())),
            Some(&Value::Bool(true))
        );

        // Unix 8-field ISO date
        let v = FsFtpext::parselisting_with_os(
            "drwxr-xr-x 2 bob dev 4096 2025-03-20 14:05 subdir",
            false,
            2026,
        );
        let Value::Array(a) = v else {
            panic!("expected array");
        };
        assert_eq!(
            a.get(&Key::from_bytes(b"name".to_vec())),
            Some(&text("subdir"))
        );
        assert_eq!(a.get(&Key::from_bytes(b"type".to_vec())), Some(&text("d")));
        assert_eq!(
            a.get(&Key::from_bytes(b"time".to_vec())),
            Some(&Value::Int(utc_timestamp(2025, 3, 20, 14, 5, 0).unwrap()))
        );

        // Short line -> empty string
        assert_eq!(
            FsFtpext::parselisting_with_os("total 42", false, 2026),
            text("")
        );

        // Windows <DIR> and file
        let v = FsFtpext::parselisting_with_os(
            "03-15-24  02:30PM       <DIR>          docs",
            true,
            2026,
        );
        let Value::Array(a) = v else {
            panic!("expected array");
        };
        assert_eq!(
            a.get(&Key::from_bytes(b"isdir".to_vec())),
            Some(&Value::Bool(true))
        );
        assert_eq!(a.get(&Key::from_bytes(b"type".to_vec())), Some(&text("d")));
        assert_eq!(
            a.get(&Key::from_bytes(b"name".to_vec())),
            Some(&text("docs"))
        );
    }

    #[derive(Default)]
    struct MockSsh2 {
        files: BTreeMap<String, Vec<u8>>,
        dirs: BTreeMap<String, i64>,
        perms: BTreeMap<String, i64>,
        cmds: Vec<String>,
    }

    impl Ssh2Backend for MockSsh2 {
        fn connect(&mut self, _h: &str, _p: u16, _hk: Option<&str>) -> bool {
            self.dirs.insert("/".to_owned(), 0o755);
            true
        }
        fn auth_password(&mut self, u: &str, p: &str) -> bool {
            u == "wp" && p == "secret"
        }
        fn auth_pubkey_file(&mut self, u: &str, pubk: &str, privk: &str, _p: &str) -> bool {
            u == "wp" && !pubk.is_empty() && !privk.is_empty()
        }
        fn init_sftp(&mut self) -> Option<String> {
            Some("42".to_owned())
        }
        fn exec(&mut self, command: &str) -> Option<String> {
            self.cmds.push(command.to_owned());
            Some("ok\n".to_owned())
        }
        fn sftp_realpath(&mut self, _path: &str) -> Option<String> {
            Some("/home/wp".to_owned())
        }
        fn sftp_read(&mut self, path: &str) -> Option<Vec<u8>> {
            self.files.get(path).cloned()
        }
        fn sftp_write(&mut self, path: &str, data: &[u8]) -> Option<usize> {
            self.files.insert(path.to_owned(), data.to_vec());
            self.perms.entry(path.to_owned()).or_insert(0o100644);
            Some(data.len())
        }
        fn sftp_rename(&mut self, src: &str, dst: &str) -> bool {
            if let Some(d) = self.files.remove(src) {
                self.files.insert(dst.to_owned(), d);
                true
            } else {
                false
            }
        }
        fn sftp_unlink(&mut self, path: &str) -> bool {
            self.files.remove(path).is_some()
        }
        fn sftp_rmdir(&mut self, path: &str) -> bool {
            self.dirs.remove(path).is_some()
        }
        fn sftp_mkdir(&mut self, path: &str, mode: i64, _recursive: bool) -> bool {
            self.dirs.insert(path.to_owned(), mode);
            self.perms.insert(path.to_owned(), 0o40000 | mode);
            true
        }
        fn sftp_chmod(&mut self, path: &str, mode: i64) -> bool {
            self.perms.insert(path.to_owned(), mode);
            true
        }
        fn sftp_exists(&mut self, path: &str) -> bool {
            self.files.contains_key(path) || self.dirs.contains_key(path)
        }
        fn sftp_is_file(&mut self, path: &str) -> bool {
            self.files.contains_key(path)
        }
        fn sftp_is_dir(&mut self, path: &str) -> bool {
            self.dirs.contains_key(path)
        }
        fn sftp_is_readable(&mut self, path: &str) -> bool {
            self.sftp_exists(path)
        }
        fn sftp_atime(&mut self, path: &str) -> Option<i64> {
            self.sftp_exists(path).then_some(1_700_000_001)
        }
        fn sftp_mtime(&mut self, path: &str) -> Option<i64> {
            self.sftp_exists(path).then_some(1_700_000_000)
        }
        fn sftp_size(&mut self, path: &str) -> Option<i64> {
            self.files.get(path).map(|v| v.len() as i64)
        }
        fn sftp_perms(&mut self, path: &str) -> Option<i64> {
            self.perms.get(path).copied()
        }
        fn sftp_owner(&mut self, path: &str) -> Option<Value> {
            self.sftp_exists(path).then(|| text("wp"))
        }
        fn sftp_group(&mut self, path: &str) -> Option<Value> {
            self.sftp_exists(path).then(|| text("staff"))
        }
        fn sftp_readdir(&mut self, path: &str) -> Option<Vec<String>> {
            if !self.dirs.contains_key(path) {
                return None;
            }
            let prefix = trail_slash(path);
            let mut out = vec![".".to_owned(), "..".to_owned()];
            for k in self.files.keys().chain(self.dirs.keys()) {
                if let Some(rest) = k.strip_prefix(&prefix)
                    && !rest.is_empty()
                    && !rest.contains('/')
                {
                    out.push(rest.to_owned());
                }
            }
            Some(out)
        }
    }

    #[test]
    fn ssh2_connected_lifecycle() {
        let mut opt = PhpArray::new();
        put(&mut opt, "hostname", text("127.0.0.1"));
        put(&mut opt, "username", text("wp"));
        put(&mut opt, "password", text("secret"));
        let mut fs = FsSsh2::new(
            Some(&Value::Array(opt)),
            true,
            Some(Box::new(MockSsh2::default())),
        );
        assert!(!fs.errors.has_errors());
        assert!(fs.connect());
        assert_eq!(fs.sftp_path("/"), "ssh2.sftp://42/./");
        assert_eq!(fs.sftp_path("/a/b"), "ssh2.sftp://42/a/b");
        assert_eq!(fs.cwd(), text("/home/wp/"));
        assert!(fs.mkdir(
            "/sub",
            &Value::Bool(false),
            &Value::Bool(false),
            &Value::Bool(false)
        ));
        assert!(fs.put_contents("/sub/a.txt", b"hi\nthere", &Value::Int(0o644)));
        assert_eq!(fs.get_contents("/sub/a.txt"), text("hi\nthere"));
        assert_eq!(fs.size("/sub/a.txt"), Value::Int(8));
        assert_eq!(fs.getchmod("/sub/a.txt"), text("644"));
        assert_eq!(fs.owner("/sub/a.txt"), text("wp"));
        assert_eq!(fs.group("/sub/a.txt"), text("staff"));
        assert!(fs.copy("/sub/a.txt", "/sub/b.txt", false, &Value::Bool(false)));
        assert!(fs.move_path("/sub/b.txt", "/sub/c.txt", false));
        assert!(fs.chdir("/sub"));
        assert!(fs.chown("/sub/c.txt", "wp", false));
        assert!(fs.chgrp("/sub/c.txt", "staff", false));
        assert!(matches!(fs.dirlist("/sub", true, false), Value::Array(_)));
        assert!(fs.rmdir("/sub", true));
        assert!(!fs.exists("/sub"));
    }
}
