//! Port of `wp-includes/class-snoopy.php` (deprecated Snoopy v1.2.4 HTTP client).

use base64::Engine as _;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;
use wprs_php::{functions::md5_hex, pcre};

/// Form variable value for `Snoopy::_prepare_post_body`.
#[derive(Debug, Clone)]
pub enum SnoopyFormVal {
    Scalar(String),
    List(Vec<String>),
}

/// Rust port of `Snoopy` (`wp-includes/class-snoopy.php`).
#[derive(Debug, Clone)]
pub struct Snoopy {
    pub host: String,
    pub port: u16,
    pub proxy_host: String,
    pub proxy_port: String,
    pub proxy_user: String,
    pub proxy_pass: String,
    pub agent: String,
    pub referer: String,
    pub cookies: BTreeMap<String, String>,
    pub rawheaders: BTreeMap<String, String>,
    pub maxredirs: usize,
    pub lastredirectaddr: String,
    pub offsiteok: bool,
    pub maxframes: usize,
    pub expandlinks: bool,
    pub passcookies: bool,
    pub user: String,
    pub pass: String,
    pub accept: String,
    pub results: String,
    pub error: String,
    pub response_code: String,
    pub headers: Vec<String>,
    pub maxlength: usize,
    pub read_timeout: u64,
    pub timed_out: bool,
    pub status: i64,
    pub temp_dir: String,
    pub curl_path: Option<String>,
    pub maxlinelen: usize,
    pub httpmethod: String,
    pub httpversion: String,
    pub submit_method: String,
    pub submit_type: String,
    pub mime_boundary: String,
    pub redirectaddr: Option<String>,
    pub redirectdepth: usize,
    pub frameurls: Vec<String>,
    pub framedepth: usize,
    pub isproxy: bool,
    pub fp_timeout: u64,
}

impl Default for Snoopy {
    fn default() -> Self {
        Self {
            host: "www.php.net".to_string(),
            port: 80,
            proxy_host: String::new(),
            proxy_port: String::new(),
            proxy_user: String::new(),
            proxy_pass: String::new(),
            agent: "Snoopy v1.2.4".to_string(),
            referer: String::new(),
            cookies: BTreeMap::new(),
            rawheaders: BTreeMap::new(),
            maxredirs: 5,
            lastredirectaddr: String::new(),
            offsiteok: true,
            maxframes: 0,
            expandlinks: true,
            passcookies: true,
            user: String::new(),
            pass: String::new(),
            accept: "image/gif, image/x-xbitmap, image/jpeg, image/pjpeg, */*".to_string(),
            results: String::new(),
            error: String::new(),
            response_code: String::new(),
            headers: Vec::new(),
            maxlength: 500_000,
            read_timeout: 0,
            timed_out: false,
            status: 0,
            temp_dir: "/tmp".to_string(),
            curl_path: Some("/usr/local/bin/curl".to_string()),
            maxlinelen: 4096,
            httpmethod: "GET".to_string(),
            httpversion: "HTTP/1.0".to_string(),
            submit_method: "POST".to_string(),
            submit_type: "application/x-www-form-urlencoded".to_string(),
            mime_boundary: String::new(),
            redirectaddr: None,
            redirectdepth: 0,
            frameurls: Vec::new(),
            framedepth: 0,
            isproxy: false,
            fp_timeout: 30,
        }
    }
}

impl Snoopy {
    /// `Snoopy::set_submit_multipart()`
    pub fn set_submit_multipart(&mut self) {
        self.submit_type = "multipart/form-data".to_string();
    }

    /// `Snoopy::set_submit_normal()`
    pub fn set_submit_normal(&mut self) {
        self.submit_type = "application/x-www-form-urlencoded".to_string();
    }

    /// `Snoopy::setcookies()`
    pub fn setcookies(&mut self) {
        let re = pcre::compile(b"/^set-cookie:[\\s]+([^=]+)=([^;]+)/i").ok();
        let headers = self.headers.clone();
        for h in headers {
            if let Some(ref regex) = re
                && let Ok(Some(caps)) = regex.captures(h.as_bytes())
                && let (Some(k), Some(v)) = (caps.get(1), caps.get(2))
            {
                let key = String::from_utf8_lossy(k.as_bytes()).into_owned();
                let val = url_decode(&String::from_utf8_lossy(v.as_bytes()));
                self.cookies.insert(key, val);
            }
        }
    }

    /// `Snoopy::_striplinks( $document )`
    pub fn striplinks(&self, document: &str) -> Vec<String> {
        let pattern = br#"'<\s*a\s.*?href\s*=\s*([\"\'])?(?(1) (.*?)\1 | ([^\s\>]+))'isx"#;
        let Ok(re) = pcre::compile(pattern) else {
            return Vec::new();
        };
        let mut g2 = Vec::new();
        let mut g3 = Vec::new();
        for caps in re.captures_iter(document.as_bytes()).flatten() {
            if let Some(m) = caps.get(2) {
                let s = String::from_utf8_lossy(m.as_bytes()).into_owned();
                if !s.is_empty() && s != "0" {
                    g2.push(s);
                }
            }
            if let Some(m) = caps.get(3) {
                let s = String::from_utf8_lossy(m.as_bytes()).into_owned();
                if !s.is_empty() && s != "0" {
                    g3.push(s);
                }
            }
        }
        g2.extend(g3);
        g2
    }

    /// `Snoopy::_stripform( $document )`
    pub fn stripform(&self, document: &str) -> String {
        let pattern = br#"'<\/?(FORM|INPUT|SELECT|TEXTAREA|(OPTION))[^<>]*>(?(2)(.*(?=<\/?(option|select)[^<>]*>[\r\n]*)|(?=[\r\n]*))|(?=[\r\n]*))'Usi"#;
        let Ok(re) = pcre::compile(pattern) else {
            return String::new();
        };
        let mut out = Vec::new();
        for m in re.find_iter(document.as_bytes()).flatten() {
            out.push(String::from_utf8_lossy(m.as_bytes()).into_owned());
        }
        out.join("\r\n")
    }

    /// `Snoopy::_striptext( $document )`
    pub fn striptext(&self, document: &str) -> String {
        let rules: &[(&[u8], &[u8])] = &[
            (b"'<script[^>]*?>.*?</script>'si", b""),
            (b"'<[\\/\\!]*?[^<>]*?>'si", b""),
            (b"'([\\r\\n])[\\s]+'", b"\\1"),
            (b"'&(quot|#34|#034|#x22);'i", b"\""),
            (b"'&(amp|#38|#038|#x26);'i", b"&"),
            (b"'&(lt|#60|#060|#x3c);'i", b"<"),
            (b"'&(gt|#62|#062|#x3e);'i", b">"),
            (b"'&(nbsp|#160|#xa0);'i", b" "),
            (b"'&(iexcl|#161);'i", &[161]),
            (b"'&(cent|#162);'i", &[162]),
            (b"'&(pound|#163);'i", &[163]),
            (b"'&(copy|#169);'i", &[169]),
            (b"'&(reg|#174);'i", &[174]),
            (b"'&(deg|#176);'i", &[176]),
            (b"'&(#39|#039|#x27);'", b"'"),
            (b"'&(euro|#8364);'i", &[128]),
            (b"'&a(uml|UML);'", &[0xE4]),
            (b"'&o(uml|UML);'", &[0xF6]),
            (b"'&u(uml|UML);'", &[0xFC]),
            (b"'&A(uml|UML);'", &[0xC4]),
            (b"'&O(uml|UML);'", &[0xD6]),
            (b"'&U(uml|UML);'", &[0xDC]),
            (b"'&szlig;'i", &[0xDF]),
        ];
        let mut cur = document.as_bytes().to_vec();
        for (pat, rep) in rules {
            if let Ok((next, _)) = pcre::preg_replace(pat, rep, &cur, None) {
                cur = next;
            }
        }
        String::from_utf8_lossy(&cur).into_owned()
    }

    /// `Snoopy::_expandlinks( $links, $URI )`
    pub fn expandlinks(&self, links: &[String], uri: &str) -> Vec<String> {
        let base_no_q = uri.split('?').next().unwrap_or(uri);
        let m1 = pcre::preg_replace(
            b"|/[^\\/\\.]+\\.[^\\/\\.]+$|",
            b"",
            base_no_q.as_bytes(),
            None,
        )
        .map(|(b, _)| b)
        .unwrap_or_else(|_| base_no_q.as_bytes().to_vec());
        let m2 = pcre::preg_replace(b"|/$|", b"", &m1, None)
            .map(|(b, _)| b)
            .unwrap_or(m1);
        let match_str = String::from_utf8_lossy(&m2).into_owned();
        let match_root = if let Ok(parsed) = url::Url::parse(&match_str) {
            format!("{}://{}", parsed.scheme(), parsed.host_str().unwrap_or(""))
        } else {
            String::new()
        };

        let host_pat = format!("|^http://{}|i", pcre_quote(&self.host));
        let root_rep = format!("{match_root}/");
        let base_rep = format!("{match_str}/");
        let rules: Vec<(&[u8], &[u8])> = vec![
            (host_pat.as_bytes(), b""),
            (b"|^(\\/)|i", root_rep.as_bytes()),
            (b"|^(?!http://)(?!mailto:)|i", base_rep.as_bytes()),
            (b"|/\\./|", b"/"),
            (b"|/[^\\/]+/\\.\\./|", b"/"),
        ];

        links
            .iter()
            .map(|link| {
                let mut cur = link.as_bytes().to_vec();
                for (pat, rep) in &rules {
                    if let Ok((next, _)) = pcre::preg_replace(pat, rep, &cur, None) {
                        cur = next;
                    }
                }
                String::from_utf8_lossy(&cur).into_owned()
            })
            .collect()
    }

    /// `Snoopy::_prepare_post_body( $formvars, $formfiles )`
    pub fn prepare_post_body(
        &mut self,
        formvars: &[(String, SnoopyFormVal)],
        formfiles: &[(String, Vec<String>)],
    ) -> Option<String> {
        if formvars.is_empty() && formfiles.is_empty() {
            return None;
        }
        let mut postdata = String::new();
        match self.submit_type.as_str() {
            "application/x-www-form-urlencoded" => {
                for (key, val) in formvars {
                    match val {
                        SnoopyFormVal::List(items) => {
                            for item in items {
                                postdata.push_str(&format!(
                                    "{}[]={}&",
                                    url_encode(key),
                                    url_encode(item)
                                ));
                            }
                        }
                        SnoopyFormVal::Scalar(s) => {
                            postdata.push_str(&format!("{}={}&", url_encode(key), url_encode(s)));
                        }
                    }
                }
            }
            "multipart/form-data" => {
                if self.mime_boundary.is_empty() {
                    self.mime_boundary = format!("Snoopy{}", md5_hex(b"snoopy-boundary"));
                }
                for (key, val) in formvars {
                    match val {
                        SnoopyFormVal::List(items) => {
                            for item in items {
                                postdata.push_str(&format!("--{}\r\n", self.mime_boundary));
                                postdata.push_str(&format!(
                                    "Content-Disposition: form-data; name=\"{key}\\[\\]\"\r\n\r\n"
                                ));
                                postdata.push_str(&format!("{item}\r\n"));
                            }
                        }
                        SnoopyFormVal::Scalar(s) => {
                            postdata.push_str(&format!("--{}\r\n", self.mime_boundary));
                            postdata.push_str(&format!(
                                "Content-Disposition: form-data; name=\"{key}\"\r\n\r\n"
                            ));
                            postdata.push_str(&format!("{s}\r\n"));
                        }
                    }
                }
                for (field_name, files) in formfiles {
                    for file_name in files {
                        let Ok(content) = std::fs::read_to_string(file_name) else {
                            continue;
                        };
                        let base_name = std::path::Path::new(file_name)
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or(file_name);
                        postdata.push_str(&format!("--{}\r\n", self.mime_boundary));
                        postdata.push_str(&format!(
                            "Content-Disposition: form-data; name=\"{field_name}\"; filename=\"{base_name}\"\r\n\r\n"
                        ));
                        postdata.push_str(&format!("{content}\r\n"));
                    }
                }
                postdata.push_str(&format!("--{}--\r\n", self.mime_boundary));
            }
            _ => {}
        }
        Some(postdata)
    }

    /// `Snoopy::_check_timeout( $fp )`
    pub fn check_timeout(&mut self, stream_timed_out: bool) -> bool {
        if self.read_timeout > 0 && stream_timed_out {
            self.timed_out = true;
            return true;
        }
        false
    }

    /// `Snoopy::_connect( &$fp )`
    pub fn connect(&mut self) -> Option<TcpStream> {
        let (host, port) = if !self.proxy_host.is_empty() && !self.proxy_port.is_empty() {
            self.isproxy = true;
            (
                self.proxy_host.clone(),
                self.proxy_port.parse::<u16>().unwrap_or(80),
            )
        } else {
            (self.host.clone(), self.port)
        };
        let host_clean = host.trim_end_matches('.').to_ascii_lowercase();
        if host_clean == "wordpress.org"
            || host_clean.ends_with(".wordpress.org")
            || host_clean == "w.org"
            || host_clean.ends_with(".w.org")
        {
            self.status = -1;
            self.error = "connection blocked: destination host is forbidden".to_owned();
            return None;
        }
        self.status = 0;
        match TcpStream::connect((host.as_str(), port)) {
            Ok(s) => {
                let _ = s.set_read_timeout(Some(Duration::from_secs(self.fp_timeout.max(1))));
                Some(s)
            }
            Err(e) => {
                let errno = e.raw_os_error().unwrap_or(-5) as i64;
                self.status = errno;
                self.error = format!("connection failed ({errno})");
                None
            }
        }
    }

    /// `Snoopy::_disconnect( $fp )`
    pub fn disconnect(&self, stream: Option<TcpStream>) -> bool {
        drop(stream);
        true
    }

    /// `Snoopy::_httprequest( $url, $fp, $URI, $http_method, $content_type = "", $body = "" )`
    ///
    /// Runs over any `Read + Write` stream (real TCP socket or in-memory test buffer).
    pub fn httprequest<S: Read + Write>(
        &mut self,
        url_path: &str,
        stream: &mut S,
        uri: &str,
        http_method: &str,
        content_type: &str,
        body: &str,
    ) -> bool {
        if self.passcookies && self.redirectaddr.is_some() {
            self.setcookies();
        }
        let parsed = url::Url::parse(uri).ok();
        let scheme = parsed.as_ref().map_or("http", url::Url::scheme);
        let path = if url_path.is_empty() { "/" } else { url_path };

        let mut req = format!("{http_method} {path} {}\r\n", self.httpversion);
        if !self.agent.is_empty() {
            req.push_str(&format!("User-Agent: {}\r\n", self.agent));
        }
        if !self.host.is_empty() && !self.rawheaders.contains_key("Host") {
            req.push_str(&format!("Host: {}", self.host));
            if self.port != 0 && self.port != 80 {
                req.push_str(&format!(":{}", self.port));
            }
            req.push_str("\r\n");
        }
        if !self.accept.is_empty() {
            req.push_str(&format!("Accept: {}\r\n", self.accept));
        }
        if !self.referer.is_empty() {
            req.push_str(&format!("Referer: {}\r\n", self.referer));
        }
        if !self.cookies.is_empty() {
            let mut cookie_hdr = String::from("Cookie: ");
            for (k, v) in &self.cookies {
                cookie_hdr.push_str(&format!("{k}={}; ", url_encode(v)));
            }
            cookie_hdr.truncate(cookie_hdr.len().saturating_sub(2));
            req.push_str(&cookie_hdr);
            req.push_str("\r\n");
        }
        for (k, v) in &self.rawheaders {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        if !content_type.is_empty() {
            req.push_str(&format!("Content-Type: {content_type}"));
            if content_type == "multipart/form-data" {
                req.push_str(&format!("; boundary={}", self.mime_boundary));
            }
            req.push_str("\r\n");
        }
        if !body.is_empty() {
            req.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        if !self.user.is_empty() || !self.pass.is_empty() {
            let tok = base64::engine::general_purpose::STANDARD
                .encode(format!("{}:{}", self.user, self.pass));
            req.push_str(&format!("Authorization: Basic {tok}\r\n"));
        }
        if !self.proxy_user.is_empty() {
            let tok = base64::engine::general_purpose::STANDARD
                .encode(format!("{}:{}", self.proxy_user, self.proxy_pass));
            req.push_str(&format!("Proxy-Authorization: Basic {tok}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(body);

        self.timed_out = false;
        let _ = stream.write_all(req.as_bytes());
        let _ = stream.flush();

        self.redirectaddr = None;
        self.headers.clear();

        let mut reader = BufReader::new(stream);
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            if line == "\r\n" {
                break;
            }
            let lower = line.to_ascii_lowercase();
            if lower.starts_with("location:") || lower.starts_with("uri:") {
                let trimmed = line.trim_end_matches(['\r', '\n', ' ', '\t']);
                if let Some((_, loc)) = trimmed.split_once(':') {
                    let loc = loc.trim_start_matches(' ');
                    if !loc.contains("://") {
                        let mut addr = format!("{scheme}://{}:{}", self.host, self.port);
                        if !loc.starts_with('/') {
                            addr.push('/');
                        }
                        addr.push_str(loc);
                        self.redirectaddr = Some(addr);
                    } else {
                        self.redirectaddr = Some(loc.to_string());
                    }
                }
            }
            if line.starts_with("HTTP/") {
                if let Some(code_str) = line.split_whitespace().nth(1) {
                    self.status = code_str.parse().unwrap_or(0);
                }
                self.response_code = line.clone();
            }
            self.headers.push(line);
        }

        let mut body_buf = Vec::new();
        let _ = reader.read_to_end(&mut body_buf);
        self.results = String::from_utf8_lossy(&body_buf).into_owned();
        true
    }

    /// `Snoopy::_httpsrequest(...)`
    pub fn httpsrequest(
        &mut self,
        _url_path: &str,
        _uri: &str,
        _http_method: &str,
        _content_type: &str,
        _body: &str,
    ) -> bool {
        let Some(ref curl) = self.curl_path else {
            return false;
        };
        if curl.is_empty() || !std::path::Path::new(curl).exists() {
            return false;
        }
        false
    }

    /// `Snoopy::fetch( $URI )`
    pub fn fetch(&mut self, uri: &str) -> bool {
        let scheme = uri
            .split_once("://")
            .map(|(s, _)| s.to_ascii_lowercase())
            .unwrap_or_default();
        match scheme.as_str() {
            "http" => {
                let Ok(parsed) = url::Url::parse(uri) else {
                    return false;
                };
                if !parsed.username().is_empty() {
                    self.user = parsed.username().to_string();
                }
                if let Some(p) = parsed.password() {
                    self.pass = p.to_string();
                }
                self.host = parsed.host_str().unwrap_or("").to_string();
                if let Some(port) = parsed.port() {
                    self.port = port;
                }
                let Some(mut fp) = self.connect() else {
                    return false;
                };
                let path = match parsed.query() {
                    Some(q) => format!("{}?{q}", parsed.path()),
                    None => parsed.path().to_string(),
                };
                let method = self.httpmethod.clone();
                if self.isproxy {
                    self.httprequest(uri, &mut fp, uri, &method, "", "");
                } else {
                    self.httprequest(&path, &mut fp, uri, &method, "", "");
                }
                self.disconnect(Some(fp));
                true
            }
            "https" => {
                let Some(ref curl) = self.curl_path else {
                    return false;
                };
                if curl.is_empty() || !std::path::Path::new(curl).exists() {
                    return false;
                }
                let method = self.httpmethod.clone();
                self.httpsrequest(uri, uri, &method, "", "")
            }
            _ => {
                // Matches single-quoted literal `\n` in `class-snoopy.php:261`.
                let orig_scheme = uri.split_once("://").map_or("", |(s, _)| s);
                self.error = format!("Invalid protocol \"{orig_scheme}\"\\n");
                false
            }
        }
    }

    /// `Snoopy::submit( $URI, $formvars = "", $formfiles = "" )`
    pub fn submit(
        &mut self,
        uri: &str,
        formvars: &[(String, SnoopyFormVal)],
        formfiles: &[(String, Vec<String>)],
    ) -> bool {
        let postdata = self
            .prepare_post_body(formvars, formfiles)
            .unwrap_or_default();
        let scheme = uri
            .split_once("://")
            .map(|(s, _)| s.to_ascii_lowercase())
            .unwrap_or_default();
        match scheme.as_str() {
            "http" => {
                let Ok(parsed) = url::Url::parse(uri) else {
                    return false;
                };
                self.host = parsed.host_str().unwrap_or("").to_string();
                if let Some(port) = parsed.port() {
                    self.port = port;
                }
                let Some(mut fp) = self.connect() else {
                    return false;
                };
                let path = match parsed.query() {
                    Some(q) => format!("{}?{q}", parsed.path()),
                    None => parsed.path().to_string(),
                };
                let method = self.submit_method.clone();
                let stype = self.submit_type.clone();
                self.httprequest(&path, &mut fp, uri, &method, &stype, &postdata);
                self.disconnect(Some(fp));
                true
            }
            "https" => {
                let Some(ref curl) = self.curl_path else {
                    return false;
                };
                if curl.is_empty() || !std::path::Path::new(curl).exists() {
                    return false;
                }
                let method = self.submit_method.clone();
                let stype = self.submit_type.clone();
                self.httpsrequest(uri, uri, &method, &stype, &postdata)
            }
            _ => {
                let orig_scheme = uri.split_once("://").map_or("", |(s, _)| s);
                self.error = format!("Invalid protocol \"{orig_scheme}\"\\n");
                false
            }
        }
    }

    /// `Snoopy::fetchlinks( $URI )`
    pub fn fetchlinks(&mut self, uri: &str) -> Option<Vec<String>> {
        if !self.fetch(uri) {
            return None;
        }
        let target = if !self.lastredirectaddr.is_empty() {
            self.lastredirectaddr.clone()
        } else {
            uri.to_string()
        };
        let mut links = self.striplinks(&self.results);
        if self.expandlinks {
            links = self.expandlinks(&links, &target);
        }
        Some(links)
    }

    /// `Snoopy::fetchform( $URI )`
    pub fn fetchform(&mut self, uri: &str) -> bool {
        if !self.fetch(uri) {
            return false;
        }
        self.results = self.stripform(&self.results);
        true
    }

    /// `Snoopy::fetchtext( $URI )`
    pub fn fetchtext(&mut self, uri: &str) -> bool {
        if !self.fetch(uri) {
            return false;
        }
        self.results = self.striptext(&self.results);
        true
    }

    /// `Snoopy::submitlinks( $URI, $formvars = "", $formfiles = "" )`
    pub fn submitlinks(
        &mut self,
        uri: &str,
        formvars: &[(String, SnoopyFormVal)],
        formfiles: &[(String, Vec<String>)],
    ) -> Option<Vec<String>> {
        if !self.submit(uri, formvars, formfiles) {
            return None;
        }
        let target = if !self.lastredirectaddr.is_empty() {
            self.lastredirectaddr.clone()
        } else {
            uri.to_string()
        };
        let mut links = self.striplinks(&self.results);
        if self.expandlinks {
            links = self.expandlinks(&links, &target);
        }
        Some(links)
    }

    /// `Snoopy::submittext( $URI, $formvars = "", $formfiles = "" )`
    pub fn submittext(
        &mut self,
        uri: &str,
        formvars: &[(String, SnoopyFormVal)],
        formfiles: &[(String, Vec<String>)],
    ) -> bool {
        if !self.submit(uri, formvars, formfiles) {
            return false;
        }
        self.results = self.striptext(&self.results);
        true
    }
}

fn pcre_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if ".\\+*?[^]$(){}=!<>|:-#".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(b as char),
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
