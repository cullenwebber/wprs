//! Pure-stream (`ftp_pure`) and socket (`ftp_sockets`) PemFTP transports.
//! Ports `wp-admin/includes/class-ftp-pure.php`,
//! `wp-admin/includes/class-ftp-sockets.php`, and the `ftp` alias in
//! `wp-admin/includes/class-ftp.php`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

use crate::class_ftp::{ASCII, AUTO_ASCII, BINARY, FtpError, OS_MAC, OS_UNIX, OS_WINDOWS};

pub const CRLF: &str = "\r\n";

fn eol_for_os(os: &str) -> &'static str {
    match os {
        OS_MAC => "\r",
        OS_WINDOWS => "\r\n",
        _ => "\n",
    }
}

fn convert_eols(input: &[u8], target: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'\r' {
            if i + 1 < input.len() && input[i + 1] == b'\n' {
                i += 2;
            } else {
                i += 1;
            }
            out.extend_from_slice(target.as_bytes());
        } else if input[i] == b'\n' {
            i += 1;
            out.extend_from_slice(target.as_bytes());
        } else {
            out.push(input[i]);
            i += 1;
        }
    }
    out
}

fn parse_pasv_addr(message: &str) -> Option<(String, u16)> {
    let (replaced, _) = wprs_php::pcre::preg_replace(
        br"/^.+ \(?([0-9]{1,3},[0-9]{1,3},[0-9]{1,3},[0-9]{1,3},[0-9]+,[0-9]+)\)?.*$/s",
        b"$1",
        message.as_bytes(),
        None,
    )
    .ok()?;
    let text = String::from_utf8_lossy(&replaced);
    let parts: Vec<&str> = text.split(',').collect();
    if parts.len() < 6 {
        return None;
    }
    let host = format!("{}.{}.{}.{}", parts[0], parts[1], parts[2], parts[3]);
    let hi: u16 = parts[4].parse().ok()?;
    let lo: u16 = parts[5].parse().ok()?;
    Some((host, (hi << 8) + lo))
}

fn parse_pure_reply_code(message: &str) -> Option<i64> {
    let groups = wprs_php::pcre::preg_match(
        br"/^([0-9]{3})(-(.*[\r\n]{1,2})+\1)? [^\r\n]+[\r\n]{1,2}$/",
        message.as_bytes(),
    )
    .ok()??;
    let (s, e) = (*groups.get(1)?)?;
    message.get(s..e)?.parse::<i64>().ok()
}

fn parse_sockets_reply_code(message: &str) -> Option<i64> {
    let groups = wprs_php::pcre::preg_match(
        br"/^([0-9]{3})(-.+(?=\1)\1)? [^\r\n]+\r\n$/Us",
        message.as_bytes(),
    )
    .ok()??;
    let (s, e) = (*groups.get(1)?)?;
    message.get(s..e)?.parse::<i64>().ok()
}

/// Shared PemFTP state for `ftp_pure` and `ftp_sockets`.
pub struct FtpClientState {
    pub verbose: bool,
    pub local_echo: bool,
    pub port_available: bool,
    pub passive: bool,
    pub connected: bool,
    pub ready: bool,
    pub code: i64,
    pub message: String,
    pub timeout: i64,
    pub transfer_type: i64,
    pub current_type: Option<i64>,
    pub datahost: String,
    pub dataport: u16,
    pub os_local: String,
    pub os_remote: String,
    pub buff_size: usize,
    pub output: String,
    pub errors: Vec<FtpError>,
    pub now: i64,
}

impl FtpClientState {
    fn new(port_available: bool, verbose: bool, local_echo: bool, now: i64) -> Self {
        let mut s = Self {
            verbose,
            local_echo,
            port_available,
            passive: !port_available,
            connected: false,
            ready: false,
            code: 0,
            message: String::new(),
            timeout: 30,
            transfer_type: AUTO_ASCII,
            current_type: None,
            datahost: String::new(),
            dataport: 0,
            os_local: OS_UNIX.to_owned(),
            os_remote: OS_UNIX.to_owned(),
            buff_size: 4096,
            output: String::new(),
            errors: Vec::new(),
            now,
        };
        s.send_msg(
            if port_available {
                "Staring FTP client class"
            } else {
                "Staring FTP client class without PORT mode support"
            },
            true,
        );
        s.send_msg("UMASK 022", true);
        s.send_msg("Transfer type: auto ASCII", true);
        s.send_msg("Timeout 30", true);
        s.send_msg(
            if s.passive {
                "Passive mode on"
            } else {
                "Passive mode off"
            },
            true,
        );
        s
    }

    pub fn send_msg(&mut self, msg: &str, crlf: bool) -> bool {
        if self.verbose {
            self.output.push_str(msg);
            if crlf {
                self.output.push_str(CRLF);
            }
        }
        true
    }

    pub fn push_error(&mut self, action: &str, msg: &str, desc: Option<&str>) -> usize {
        self.errors.push(FtpError {
            time: self.now,
            action: action.to_owned(),
            message: msg.to_owned(),
            description: desc.map(str::to_owned),
        });
        let suffix = desc
            .filter(|d| !d.is_empty() && *d != "0")
            .map_or_else(String::new, |d| format!(" ({d})"));
        self.send_msg(&format!("{action}: {msg}{suffix}"), true);
        self.errors.len()
    }

    pub fn check_code(&self) -> bool {
        (1..400).contains(&self.code)
    }
}

/// `class ftp_pure extends ftp_base` (`wp-admin/includes/class-ftp-pure.php`).
pub struct FtpPure {
    pub state: FtpClientState,
    control: Option<BufReader<TcpStream>>,
    data: Option<TcpStream>,
}

impl FtpPure {
    /// `ftp_pure::__construct( $verb = false, $le = false )`.
    pub fn new(verbose: bool, local_echo: bool, now: i64) -> Self {
        Self {
            state: FtpClientState::new(false, verbose, local_echo, now),
            control: None,
            data: None,
        }
    }

    /// `ftp_pure::_settimeout( $sock )`.
    pub fn set_timeout_sock(&mut self) -> bool {
        let Some(reader) = self.control.as_ref() else {
            self.state
                .push_error("_settimeout", "socket set send timeout", None);
            self.quit_transport(false);
            return false;
        };
        let dur = if self.state.timeout > 0 {
            Some(Duration::from_secs(self.state.timeout as u64))
        } else {
            None
        };
        if reader.get_ref().set_read_timeout(dur).is_err()
            || reader.get_ref().set_write_timeout(dur).is_err()
        {
            self.state
                .push_error("_settimeout", "socket set send timeout", None);
            self.quit_transport(false);
            return false;
        }
        true
    }

    /// `ftp_pure::_connect( $host, $port )`.
    pub fn connect_transport(&mut self, host: &str, port: u16) -> bool {
        self.state.send_msg("Creating socket", true);
        let addr = format!("{host}:{port}");
        let timeout = Duration::from_secs(self.state.timeout.max(1) as u64);
        let stream = addr
            .parse::<SocketAddr>()
            .ok()
            .and_then(|sa| TcpStream::connect_timeout(&sa, timeout).ok())
            .or_else(|| TcpStream::connect(&addr).ok());
        let Some(stream) = stream else {
            self.state.push_error(
                "_connect",
                "socket connect failed",
                Some("Connection refused"),
            );
            return false;
        };
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
        self.control = Some(BufReader::new(stream));
        self.state.connected = true;
        true
    }

    /// `ftp_pure::_readmsg( $fnction = '_readmsg' )`.
    pub fn readmsg(&mut self, action: &str) -> bool {
        if !self.state.connected {
            self.state.push_error(action, "Connect first", None);
            return false;
        }
        self.state.message.clear();
        self.state.code = 0;
        let mut result = true;
        let mut code = 0;
        loop {
            let Some(reader) = self.control.as_mut() else {
                self.state.push_error(action, "Read failed", None);
                return false;
            };
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => {
                    result = false;
                    self.state.push_error(action, "Read failed", None);
                    break;
                }
                Ok(_) => {
                    self.state.message.push_str(&line);
                    if let Some(c) = parse_pure_reply_code(&self.state.message) {
                        code = c;
                        break;
                    }
                }
            }
        }
        if self.state.local_echo {
            let trimmed = self.state.message.trim_end_matches(['\r', '\n']);
            self.state
                .output
                .push_str(&format!("GET < {trimmed}{CRLF}"));
        }
        self.state.code = code;
        result
    }

    /// `ftp_pure::_exec( $cmd, $fnction = '_exec' )`.
    pub fn exec(&mut self, cmd: &str, action: &str) -> bool {
        if !self.state.ready {
            self.state.push_error(action, "Connect first", None);
            return false;
        }
        // Prevent FTP command injection via CR/LF/NUL in credentials or paths.
        if cmd.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0)) {
            self.state.push_error(action, "Invalid FTP command", None);
            return false;
        }
        if self.state.local_echo {
            self.state.output.push_str(&format!("PUT > {cmd}{CRLF}"));
        }
        let Some(reader) = self.control.as_mut() else {
            self.state.push_error(action, "socket write failed", None);
            return false;
        };
        if reader
            .get_mut()
            .write_all(format!("{cmd}{CRLF}").as_bytes())
            .is_err()
        {
            self.state.push_error(action, "socket write failed", None);
            return false;
        }
        self.readmsg(action)
    }

    fn set_current_type(&mut self, mode: i64) -> bool {
        if !self.state.ready {
            return false;
        }
        let (m, cmd) = if mode == BINARY {
            (BINARY, "TYPE I")
        } else {
            (ASCII, "TYPE A")
        };
        if self.state.current_type != Some(m) {
            if !self.exec(cmd, "SetType") {
                return false;
            }
            self.state.current_type = Some(m);
        }
        true
    }

    /// `ftp_pure::_data_prepare( $mode = FTP_ASCII )`.
    pub fn data_prepare(&mut self, mode: i64) -> bool {
        if !self.set_current_type(mode) {
            return false;
        }
        if !self.state.passive {
            self.state
                .send_msg("Only passive connections available!", true);
            return false;
        }
        if !self.exec("PASV", "pasv") || !self.state.check_code() {
            self.data_close();
            return false;
        }
        let Some((_advertised_host, port)) = parse_pasv_addr(&self.state.message) else {
            self.data_close();
            return false;
        };
        // Always pin PASV data sockets to the control connection's peer IP
        // (ignoring the server-advertised IPv4 address to prevent PASV SSRF/bounce).
        let Some(peer_ip) = self
            .control
            .as_ref()
            .and_then(|r| r.get_ref().peer_addr().ok())
            .map(|a| a.ip())
        else {
            self.data_close();
            return false;
        };
        let dur = Duration::from_secs(self.state.timeout.max(1) as u64);
        let sa = SocketAddr::new(peer_ip, port);
        self.state.datahost = peer_ip.to_string();
        self.state.dataport = port;
        self.state
            .send_msg(&format!("Connecting to {peer_ip}:{port}"), true);
        let Ok(stream) = TcpStream::connect_timeout(&sa, dur) else {
            self.state.push_error(
                "_data_prepare",
                "fsockopen fails",
                Some("Connection refused"),
            );
            self.data_close();
            return false;
        };
        let _ = stream.set_read_timeout(Some(dur));
        let _ = stream.set_write_timeout(Some(dur));
        self.data = Some(stream);
        true
    }

    /// `ftp_pure::_data_read( $mode = FTP_ASCII, $fp = null )`.
    pub fn data_read(&mut self, mode: i64) -> Option<Vec<u8>> {
        if !self.state.passive {
            self.state
                .send_msg("Only passive connections available!", true);
            return None;
        }
        let stream = self.data.as_mut()?;
        let mut out = Vec::new();
        let mut buf = vec![0u8; self.state.buff_size];
        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if mode != BINARY {
                        out.extend_from_slice(&convert_eols(
                            &buf[..n],
                            eol_for_os(&self.state.os_local),
                        ));
                    } else {
                        out.extend_from_slice(&buf[..n]);
                    }
                }
                Err(_) => break,
            }
        }
        Some(out)
    }

    /// `ftp_pure::_data_write( $mode = FTP_ASCII, $fp = null )`.
    pub fn data_write(&mut self, mode: i64, data: &[u8]) -> bool {
        if !self.state.passive {
            self.state
                .send_msg("Only passive connections available!", true);
            return false;
        }
        self.data_write_block(mode, data)
    }

    /// `ftp_pure::_data_write_block( $mode, $block )`.
    pub fn data_write_block(&mut self, mode: i64, block: &[u8]) -> bool {
        let converted;
        let payload = if mode != BINARY {
            converted = convert_eols(block, eol_for_os(&self.state.os_remote));
            converted.as_slice()
        } else {
            block
        };
        let Some(stream) = self.data.as_mut() else {
            self.state
                .push_error("_data_write", "Can't write to socket", None);
            return false;
        };
        if stream.write_all(payload).is_err() {
            self.state
                .push_error("_data_write", "Can't write to socket", None);
            return false;
        }
        true
    }

    /// `ftp_pure::_data_close()`.
    pub fn data_close(&mut self) -> bool {
        self.data = None;
        self.state
            .send_msg("Disconnected data from remote host", true)
    }

    /// `ftp_pure::_quit( $force = false )`.
    pub fn quit_transport(&mut self, force: bool) {
        if self.state.connected || force {
            self.control = None;
            self.state.connected = false;
            self.state.send_msg("Socket closed", true);
        }
    }
}

/// `class ftp_sockets extends ftp_base` (`wp-admin/includes/class-ftp-sockets.php`).
pub struct FtpSockets {
    pub state: FtpClientState,
    control: Option<TcpStream>,
    data_listener: Option<TcpListener>,
    data_stream: Option<TcpStream>,
}

impl FtpSockets {
    /// `ftp_sockets::__construct( $verb = false, $le = false )`.
    pub fn new(verbose: bool, local_echo: bool, now: i64) -> Self {
        Self {
            state: FtpClientState::new(true, verbose, local_echo, now),
            control: None,
            data_listener: None,
            data_stream: None,
        }
    }

    /// `ftp_sockets::_settimeout( $sock )`.
    pub fn set_timeout_sock(&mut self) -> bool {
        let Some(sock) = self.control.as_ref() else {
            self.state.push_error(
                "_connect",
                "socket set receive timeout",
                Some("Bad file descriptor"),
            );
            return false;
        };
        let dur = if self.state.timeout > 0 {
            Some(Duration::from_secs(self.state.timeout as u64))
        } else {
            None
        };
        if sock.set_read_timeout(dur).is_err() {
            self.state
                .push_error("_connect", "socket set receive timeout", None);
            self.control = None;
            return false;
        }
        if sock.set_write_timeout(dur).is_err() {
            self.state
                .push_error("_connect", "socket set send timeout", None);
            self.control = None;
            return false;
        }
        true
    }

    /// `ftp_sockets::_connect( $host, $port )`.
    pub fn connect_transport(&mut self, host: &str, port: u16) -> bool {
        self.state.send_msg("Creating socket", true);
        self.state
            .send_msg(&format!("Connecting to \"{host}:{port}\""), true);
        let addr = format!("{host}:{port}");
        let timeout = Duration::from_secs(self.state.timeout.max(1) as u64);
        let stream = addr
            .parse::<SocketAddr>()
            .ok()
            .and_then(|sa| TcpStream::connect_timeout(&sa, timeout).ok())
            .or_else(|| TcpStream::connect(&addr).ok());
        let Some(stream) = stream else {
            self.state.push_error(
                "_connect",
                "socket connect failed",
                Some("Connection refused"),
            );
            return false;
        };
        self.control = Some(stream);
        if !self.set_timeout_sock() {
            return false;
        }
        self.state.connected = true;
        true
    }

    /// `ftp_sockets::_readmsg( $fnction = '_readmsg' )`.
    pub fn readmsg(&mut self, action: &str) -> bool {
        if !self.state.connected {
            self.state.push_error(action, "Connect first", None);
            return false;
        }
        self.state.message.clear();
        self.state.code = 0;
        let mut result = true;
        let mut code = 0;
        let mut buf = [0u8; 4096];
        loop {
            let Some(sock) = self.control.as_mut() else {
                self.state.push_error(action, "Read failed", None);
                return false;
            };
            match sock.read(&mut buf) {
                Ok(0) | Err(_) => {
                    result = false;
                    self.state.push_error(action, "Read failed", None);
                    break;
                }
                Ok(n) => {
                    self.state
                        .message
                        .push_str(&String::from_utf8_lossy(&buf[..n]));
                    if let Some(c) = parse_sockets_reply_code(&self.state.message) {
                        code = c;
                        break;
                    }
                }
            }
        }
        if self.state.local_echo {
            let trimmed = self.state.message.trim_end_matches(['\r', '\n']);
            self.state
                .output
                .push_str(&format!("GET < {trimmed}{CRLF}"));
        }
        self.state.code = code;
        result
    }

    /// `ftp_sockets::_exec( $cmd, $fnction = '_exec' )`.
    pub fn exec(&mut self, cmd: &str, action: &str) -> bool {
        if !self.state.ready {
            self.state.push_error(action, "Connect first", None);
            return false;
        }
        // Prevent FTP command injection via CR/LF/NUL in credentials or paths.
        if cmd.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0)) {
            self.state.push_error(action, "Invalid FTP command", None);
            return false;
        }
        if self.state.local_echo {
            self.state.output.push_str(&format!("PUT > {cmd}{CRLF}"));
        }
        let Some(sock) = self.control.as_mut() else {
            self.state.push_error(action, "socket write failed", None);
            return false;
        };
        if sock.write_all(format!("{cmd}{CRLF}").as_bytes()).is_err() {
            self.state.push_error(action, "socket write failed", None);
            return false;
        }
        self.readmsg(action)
    }

    fn set_current_type(&mut self, mode: i64) -> bool {
        if !self.state.ready {
            return false;
        }
        let (m, cmd) = if mode == BINARY {
            (BINARY, "TYPE I")
        } else {
            (ASCII, "TYPE A")
        };
        if self.state.current_type != Some(m) {
            if !self.exec(cmd, "SetType") {
                return false;
            }
            self.state.current_type = Some(m);
        }
        true
    }

    /// `ftp_sockets::_data_prepare( $mode = FTP_ASCII )`.
    pub fn data_prepare(&mut self, mode: i64) -> bool {
        if !self.set_current_type(mode) {
            return false;
        }
        self.state.send_msg("Creating data socket", true);
        if self.state.passive {
            if !self.exec("PASV", "pasv") || !self.state.check_code() {
                self.data_close();
                return false;
            }
            let Some((_advertised_host, port)) = parse_pasv_addr(&self.state.message) else {
                self.data_close();
                return false;
            };
            // Always pin PASV data sockets to the control connection's peer IP
            // (ignoring the server-advertised IPv4 address to prevent PASV SSRF/bounce).
            let Some(peer_ip) = self
                .control
                .as_ref()
                .and_then(|s| s.peer_addr().ok())
                .map(|a| a.ip())
            else {
                self.data_close();
                return false;
            };
            let dur = Duration::from_secs(self.state.timeout.max(1) as u64);
            let sa = SocketAddr::new(peer_ip, port);
            self.state.datahost = peer_ip.to_string();
            self.state.dataport = port;
            self.state
                .send_msg(&format!("Connecting to {peer_ip}:{port}"), true);
            let Ok(stream) = TcpStream::connect_timeout(&sa, dur) else {
                self.state.push_error(
                    "_data_prepare",
                    "socket_connect",
                    Some("Connection refused"),
                );
                self.data_close();
                return false;
            };
            let _ = stream.set_read_timeout(Some(dur));
            let _ = stream.set_write_timeout(Some(dur));
            self.data_stream = Some(stream);
        } else {
            let local_ip = self
                .control
                .as_ref()
                .and_then(|s| s.local_addr().ok())
                .map(|a| a.ip().to_string())
                .unwrap_or_else(|| "127.0.0.1".to_owned());
            let Ok(listener) = TcpListener::bind(format!("{local_ip}:0")) else {
                self.state
                    .push_error("_data_prepare", "cannot bind data socket", None);
                self.data_close();
                return false;
            };
            let Ok(bound) = listener.local_addr() else {
                self.state
                    .push_error("_data_prepare", "cannot get data socket information", None);
                self.data_close();
                return false;
            };
            self.state.datahost = bound.ip().to_string();
            self.state.dataport = bound.port();
            self.data_listener = Some(listener);
            let port_cmd = format!(
                "PORT {}",
                format!(
                    "{}.{}.{}",
                    self.state.datahost,
                    self.state.dataport >> 8,
                    self.state.dataport & 0x00FF
                )
                .replace('.', ",")
            );
            if !self.exec(&port_cmd, "_port") || !self.state.check_code() {
                self.data_close();
                return false;
            }
        }
        true
    }

    fn ensure_active_accepted(&mut self, action: &str) -> bool {
        if self.state.passive {
            return true;
        }
        self.state.send_msg(
            &format!(
                "Connecting to {}:{}",
                self.state.datahost, self.state.dataport
            ),
            true,
        );
        let Some(listener) = self.data_listener.as_ref() else {
            self.state.push_error(action, "socket_accept", None);
            self.data_close();
            return false;
        };
        let Ok((stream, _)) = listener.accept() else {
            self.state.push_error(action, "socket_accept", None);
            self.data_close();
            return false;
        };
        self.data_stream = Some(stream);
        true
    }

    /// `ftp_sockets::_data_read( $mode = FTP_ASCII, $fp = null )`.
    pub fn data_read(&mut self, mode: i64) -> Option<Vec<u8>> {
        if !self.ensure_active_accepted("_data_read") {
            return None;
        }
        let stream = self.data_stream.as_mut()?;
        let mut out = Vec::new();
        let mut buf = vec![0u8; self.state.buff_size];
        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if mode != BINARY {
                        out.extend_from_slice(&convert_eols(
                            &buf[..n],
                            eol_for_os(&self.state.os_local),
                        ));
                    } else {
                        out.extend_from_slice(&buf[..n]);
                    }
                }
                Err(_) => break,
            }
        }
        Some(out)
    }

    /// `ftp_sockets::_data_write( $mode = FTP_ASCII, $fp = null )`.
    pub fn data_write(&mut self, mode: i64, data: &[u8]) -> bool {
        if !self.ensure_active_accepted("_data_write") {
            return false;
        }
        self.data_write_block(mode, data)
    }

    /// `ftp_sockets::_data_write_block( $mode, $block )`.
    pub fn data_write_block(&mut self, mode: i64, block: &[u8]) -> bool {
        let converted;
        let payload = if mode != BINARY {
            converted = convert_eols(block, eol_for_os(&self.state.os_remote));
            converted.as_slice()
        } else {
            block
        };
        let Some(stream) = self.data_stream.as_mut() else {
            self.state.push_error("_data_write", "socket_write", None);
            self.data_close();
            return false;
        };
        if stream.write_all(payload).is_err() {
            self.state.push_error("_data_write", "socket_write", None);
            self.data_close();
            return false;
        }
        true
    }

    /// `ftp_sockets::_data_close()`.
    pub fn data_close(&mut self) -> bool {
        self.data_stream = None;
        self.data_listener = None;
        self.state
            .send_msg("Disconnected data from remote host", true)
    }

    /// `ftp_sockets::_quit()`.
    pub fn quit_transport(&mut self) {
        if self.state.connected {
            self.control = None;
            self.state.connected = false;
            self.state.send_msg("Socket closed", true);
        }
    }
}

/// `class ftp` alias (extends `ftp_sockets` when sockets are available, matching PHP).
pub type Ftp = FtpSockets;

#[cfg(test)]
mod security_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn spawn_mock_ftp(
        data_port: u16,
    ) -> (u16, Arc<Mutex<Vec<String>>>, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock ftp");
        let port = listener.local_addr().expect("local addr").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_bg = Arc::clone(&seen);

        let handle = std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut writer = stream;
                let _ = writer.write_all(b"220 mock ftp\r\n");
                let hi = data_port >> 8;
                let lo = data_port & 0xff;
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let trimmed = line.trim_end_matches(['\r', '\n']).to_owned();
                            seen_bg.lock().unwrap().push(trimmed.clone());
                            if trimmed.starts_with("TYPE ") {
                                let _ = writer.write_all(b"200 Type set\r\n");
                            } else if trimmed == "PASV" {
                                // Advertise a DIFFERENT IP (10.255.255.1) to test peer-IP pinning.
                                let resp = format!(
                                    "227 Entering Passive Mode (10,255,255,1,{hi},{lo})\r\n"
                                );
                                let _ = writer.write_all(resp.as_bytes());
                            } else {
                                let _ = writer.write_all(b"200 OK\r\n");
                            }
                        }
                    }
                }
            }
        });
        (port, seen, handle)
    }

    #[test]
    fn ftp_pure_rejects_crlf_nul_and_pins_pasv_peer_ip() {
        let data_listener = TcpListener::bind("127.0.0.1:0").expect("bind data");
        let data_port = data_listener.local_addr().expect("data addr").port();
        let data_handle = std::thread::spawn(move || data_listener.accept().is_ok());

        let (ctrl_port, seen, ctrl_handle) = spawn_mock_ftp(data_port);
        let mut ftp = FtpPure::new(false, false, 0);
        ftp.state.timeout = 2;
        assert!(ftp.connect_transport("127.0.0.1", ctrl_port));
        assert!(ftp.readmsg("connect"));
        ftp.state.ready = true;

        assert!(!ftp.exec("CWD /ok\r\nDELE /victim", "chdir"));
        assert!(!ftp.exec("CWD /ok\nDELE /victim", "chdir"));
        assert!(!ftp.exec("CWD /ok\0evil", "chdir"));
        assert!(
            seen.lock().unwrap().is_empty(),
            "injected commands must never be transmitted"
        );

        assert!(
            ftp.data_prepare(BINARY),
            "PASV must connect to pinned control peer IP 127.0.0.1 instead of advertised 10.255.255.1"
        );
        assert_eq!(ftp.state.datahost, "127.0.0.1");
        assert!(ftp.data.as_ref().unwrap().read_timeout().unwrap().is_some());
        assert!(
            ftp.data
                .as_ref()
                .unwrap()
                .write_timeout()
                .unwrap()
                .is_some()
        );
        ftp.data_close();
        ftp.quit_transport(true);
        assert!(data_handle.join().unwrap());
        let _ = ctrl_handle.join();
    }

    #[test]
    fn ftp_sockets_rejects_crlf_nul_and_pins_pasv_peer_ip() {
        let data_listener = TcpListener::bind("127.0.0.1:0").expect("bind data");
        let data_port = data_listener.local_addr().expect("data addr").port();
        let data_handle = std::thread::spawn(move || data_listener.accept().is_ok());

        let (ctrl_port, seen, ctrl_handle) = spawn_mock_ftp(data_port);
        let mut ftp = FtpSockets::new(false, false, 0);
        ftp.state.timeout = 2;
        ftp.state.passive = true;
        assert!(ftp.connect_transport("127.0.0.1", ctrl_port));
        assert!(ftp.readmsg("connect"));
        ftp.state.ready = true;

        assert!(!ftp.exec("CWD /ok\r\nDELE /victim", "chdir"));
        assert!(!ftp.exec("CWD /ok\nDELE /victim", "chdir"));
        assert!(!ftp.exec("CWD /ok\0evil", "chdir"));
        assert!(
            seen.lock().unwrap().is_empty(),
            "injected commands must never be transmitted"
        );

        assert!(
            ftp.data_prepare(BINARY),
            "PASV must connect to pinned control peer IP 127.0.0.1 instead of advertised 10.255.255.1"
        );
        assert_eq!(ftp.state.datahost, "127.0.0.1");
        assert!(
            ftp.data_stream
                .as_ref()
                .unwrap()
                .read_timeout()
                .unwrap()
                .is_some()
        );
        assert!(
            ftp.data_stream
                .as_ref()
                .unwrap()
                .write_timeout()
                .unwrap()
                .is_some()
        );
        ftp.data_close();
        ftp.quit_transport();
        assert!(data_handle.join().unwrap());
        let _ = ctrl_handle.join();
    }
}
