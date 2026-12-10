//! Production operational CLI helpers: `wprs bench` (SPEC §12.1) and
//! `wprs restart` (SPEC §9.5), plus PID file management.

use crate::config;
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    error::Error,
    fs,
    io::{BufRead, BufReader, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// RAII guard that removes a PID file when `wprs serve` exits cleanly.
pub(crate) struct PidFileGuard {
    path: PathBuf,
}

impl PidFileGuard {
    pub(crate) fn create(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, format!("{}\n", std::process::id()))?;
        Ok(Self {
            path: path.to_path_buf(),
        })
    }
}

impl Drop for PidFileGuard {
    /// Remove the PID file only while it still names this process: after a
    /// handoff restart (ADR 0020) the new server has already rewritten it.
    fn drop(&mut self) {
        if read_pid_file(&self.path).ok().flatten() == Some(std::process::id()) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(crate) fn read_pid_file(path: &Path) -> Result<Option<u32>> {
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(path)?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let pid: u32 = trimmed
        .parse()
        .map_err(|_| format!("Invalid PID in {}: {trimmed:?}", path.display()))?;
    if pid == 0 {
        return Err(format!("Invalid PID 0 in {}", path.display()).into());
    }
    Ok(Some(pid))
}

fn free_loopback_addr() -> Result<SocketAddr> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?)
}

/// Minimal persistent HTTP/1.1 client over loopback/TCP with zero external
/// dependencies, reusing a single keep-alive socket across benchmark requests
/// so high-throughput benchmarks do not exhaust ephemeral TCP ports.
struct KeepAliveClient {
    addr: SocketAddr,
    timeout: Duration,
    reader: Option<BufReader<TcpStream>>,
}

impl KeepAliveClient {
    fn new(addr: SocketAddr, timeout: Duration) -> Self {
        Self {
            addr,
            timeout,
            reader: None,
        }
    }

    fn connect(&mut self) -> Result<&mut BufReader<TcpStream>> {
        if self.reader.is_none() {
            let stream = TcpStream::connect_timeout(&self.addr, self.timeout)?;
            let _ = stream.set_nodelay(true);
            stream.set_read_timeout(Some(self.timeout))?;
            stream.set_write_timeout(Some(self.timeout))?;
            self.reader = Some(BufReader::new(stream));
        }
        Ok(self.reader.as_mut().expect("reader initialized"))
    }

    fn get(&mut self, request_bytes: &[u8]) -> Result<(u16, Vec<u8>, f64)> {
        let start = Instant::now();
        for attempt in 0..2 {
            let reader = self.connect()?;
            if let Err(err) = reader
                .get_mut()
                .write_all(request_bytes)
                .and_then(|()| reader.get_mut().flush())
            {
                self.reader = None;
                if attempt == 0 {
                    continue;
                }
                return Err(err.into());
            }
            match read_http_response_buf(reader) {
                Ok((status, body, keep_alive)) => {
                    if !keep_alive {
                        self.reader = None;
                    }
                    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                    return Ok((status, body, elapsed_ms));
                }
                Err(err) => {
                    self.reader = None;
                    if attempt == 0 {
                        continue;
                    }
                    return Err(err);
                }
            }
        }
        Err("Keep-alive request failed after reconnect".into())
    }
}

/// Minimal HTTP/1.1 GET over loopback/TCP with zero external dependencies.
/// Returns `(status_code, body_bytes, elapsed_ms)`.
pub(crate) fn http_get(
    addr: SocketAddr,
    host_header: &str,
    path: &str,
    timeout: Duration,
) -> Result<(u16, Vec<u8>, f64)> {
    let start = Instant::now();
    let mut stream = TcpStream::connect_timeout(&addr, timeout)?;
    let _ = stream.set_nodelay(true);
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\nUser-Agent: wprs-ops/0.1\r\n\r\n"
    );
    stream.write_all(request.as_bytes())?;
    stream.flush()?;

    let mut buf = BufReader::new(stream);
    let (status, body, _) = read_http_response_buf(&mut buf)?;
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    Ok((status, body, elapsed_ms))
}

fn read_http_response_buf<R: BufRead>(buf: &mut R) -> Result<(u16, Vec<u8>, bool)> {
    let mut status_line = String::new();
    if buf.read_line(&mut status_line)? == 0 {
        return Err("Empty HTTP response".into());
    }
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .ok_or("Malformed HTTP status line")?
        .parse()
        .map_err(|_| format!("Invalid HTTP status code in {status_line:?}"))?;

    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    let mut keep_alive = true;
    loop {
        let mut line = String::new();
        let n = buf.read_line(&mut line)?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim();
            let value = value.trim();
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.parse::<usize>().ok();
            } else if name.eq_ignore_ascii_case("transfer-encoding")
                && value.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            } else if name.eq_ignore_ascii_case("connection") && value.eq_ignore_ascii_case("close")
            {
                keep_alive = false;
            }
        }
    }

    let body = if chunked {
        read_chunked_body(buf)?
    } else if let Some(len) = content_length {
        let mut body = vec![0u8; len];
        buf.read_exact(&mut body)?;
        body
    } else {
        keep_alive = false;
        let mut body = Vec::new();
        buf.read_to_end(&mut body)?;
        body
    };
    Ok((status, body, keep_alive))
}

fn read_chunked_body<R: BufRead>(buf: &mut R) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let mut size_line = String::new();
        if buf.read_line(&mut size_line)? == 0 {
            break;
        }
        let hex = size_line.split(';').next().unwrap_or("").trim();
        if hex.is_empty() {
            continue;
        }
        let size = usize::from_str_radix(hex, 16)
            .map_err(|_| format!("Invalid HTTP chunk size {hex:?}"))?;
        if size == 0 {
            break;
        }
        let start = out.len();
        out.resize(start + size, 0);
        buf.read_exact(&mut out[start..])?;
        let mut crlf = String::new();
        let _ = buf.read_line(&mut crlf);
    }
    Ok(out)
}

pub(crate) fn wait_for_health(
    addr: SocketAddr,
    timeout: Duration,
    mut child: Option<&mut Child>,
) -> Result<f64> {
    let start = Instant::now();
    let deadline = start + timeout;
    let host = addr.to_string();
    while Instant::now() < deadline {
        if let Some(proc) = child.as_deref_mut()
            && let Some(status) = proc.try_wait()?
        {
            return Err(format!("wprs server exited early with status {status}").into());
        }
        if let Ok((200, _, _)) = http_get(addr, &host, "/__wprs/health", Duration::from_secs(2)) {
            return Ok(start.elapsed().as_secs_f64() * 1000.0);
        }
        thread::sleep(Duration::from_millis(25));
    }
    Err(format!(
        "Timed out after {}s waiting for http://{addr}/__wprs/health",
        timeout.as_secs()
    )
    .into())
}

fn stop_child(child: &mut Child) {
    let _ = send_sigterm(child.id());
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        thread::sleep(Duration::from_millis(25));
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(unix)]
fn send_sigterm(pid: u32) -> bool {
    Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(not(unix))]
fn send_sigterm(_pid: u32) -> bool {
    false
}

#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(not(unix))]
fn process_alive(_pid: u32) -> bool {
    false
}

/// Measure resident set size (RSS) in MiB for `pid` without unsafe code.
fn process_rss_mb(pid: u32) -> Option<f64> {
    #[cfg(target_os = "linux")]
    if let Ok(status) = fs::read_to_string(format!("/proc/{pid}/status")) {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                let kb: f64 = rest.split_whitespace().next()?.parse().ok()?;
                return Some(kb / 1024.0);
            }
        }
    }
    #[cfg(unix)]
    {
        let output = Command::new("ps")
            .args(["-o", "rss=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        if output.status.success() {
            let kb: f64 = String::from_utf8_lossy(&output.stdout)
                .trim()
                .parse()
                .ok()?;
            return Some(kb / 1024.0);
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
    None
}

pub(crate) fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let clamped = p.clamp(0.0, 100.0);
    let idx = ((clamped / 100.0) * (sorted.len() - 1) as f64).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn median(mut values: Vec<f64>) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid]
    } else {
        (values[mid - 1] + values[mid]) / 2.0
    }
}

fn parse_target_url(url: &str) -> Result<(SocketAddr, String)> {
    let stripped = url
        .strip_prefix("http://")
        .ok_or("wprs bench --url only supports http:// URLs")?;
    let authority = stripped.split('/').next().unwrap_or("");
    let addr: SocketAddr = authority
        .parse()
        .map_err(|_| format!("Expected numeric host:port in --url (got {authority:?})"))?;
    Ok((addr, authority.to_owned()))
}

#[derive(Debug, Serialize)]
pub(crate) struct RouteBenchResult {
    pub path: String,
    pub requests: usize,
    pub concurrency: usize,
    pub runs: usize,
    pub median_rps: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub body_bytes: usize,
    pub body_sha256: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct BenchReport {
    pub os: String,
    pub arch: String,
    pub cpu_cores: usize,
    pub workers: u16,
    pub cache_mode: String,
    pub cold_start_ms: Option<f64>,
    pub rss_mb: Option<f64>,
    pub routes: Vec<RouteBenchResult>,
}

pub(crate) struct BenchOptions {
    pub config: PathBuf,
    pub root: PathBuf,
    pub url: Option<String>,
    pub paths: Vec<String>,
    pub requests: usize,
    pub concurrency: usize,
    pub warmup: usize,
    pub runs: usize,
    pub workers: u16,
    pub host: Option<String>,
    pub json: bool,
}

pub(crate) fn run_bench_against(
    addr: SocketAddr,
    host_header: &str,
    path: &str,
    requests: usize,
    concurrency: usize,
    warmup: usize,
    runs: usize,
) -> Result<RouteBenchResult> {
    let timeout = Duration::from_secs(30);
    let mut expected_digest: Option<(usize, String)> = None;
    for _ in 0..warmup.max(1) {
        let (status, body, _) = http_get(addr, host_header, path, timeout)?;
        if status != 200 {
            return Err(format!("Warmup GET {path} returned HTTP {status} (expected 200)").into());
        }
        let digest = format!("{:x}", Sha256::digest(&body));
        expected_digest = Some((body.len(), digest));
    }
    let (body_bytes, body_sha256) = expected_digest.unwrap_or((0, String::new()));

    let mut run_rps = Vec::with_capacity(runs);
    let mut all_latencies = Vec::with_capacity(requests * runs);
    let threads = concurrency.max(1).min(requests.max(1));

    for _ in 0..runs.max(1) {
        let remaining = Arc::new(AtomicUsize::new(requests));
        let path_owned = path.to_owned();
        let request_bytes: Arc<[u8]> = format!(
            "GET {path} HTTP/1.1\r\nHost: {host_header}\r\nConnection: keep-alive\r\nUser-Agent: wprs-ops/0.1\r\n\r\n"
        )
        .into_bytes()
        .into();
        let start = Instant::now();
        let mut handles = Vec::with_capacity(threads);
        for _ in 0..threads {
            let remaining = Arc::clone(&remaining);
            let req = Arc::clone(&request_bytes);
            let path = path_owned.clone();
            handles.push(thread::spawn(
                move || -> std::result::Result<Vec<f64>, String> {
                    let mut local = Vec::new();
                    let mut client = KeepAliveClient::new(addr, timeout);
                    loop {
                        let prev =
                            remaining.try_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                                v.checked_sub(1)
                            });
                        if prev.is_err() {
                            break;
                        }
                        let (status, _, ms) = client.get(&req).map_err(|e| e.to_string())?;
                        if status != 200 {
                            return Err(format!("GET {path} returned HTTP {status}"));
                        }
                        local.push(ms);
                    }
                    Ok(local)
                },
            ));
        }
        for handle in handles {
            let local = handle
                .join()
                .map_err(|_| "Benchmark worker thread panicked")??;
            all_latencies.extend(local);
        }
        let elapsed = start.elapsed().as_secs_f64().max(1e-6);
        run_rps.push(requests as f64 / elapsed);
    }

    all_latencies.sort_by(|a, b| a.total_cmp(b));
    Ok(RouteBenchResult {
        path: path.to_owned(),
        requests,
        concurrency: threads,
        runs: runs.max(1),
        median_rps: median(run_rps),
        p50_ms: percentile(&all_latencies, 50.0),
        p95_ms: percentile(&all_latencies, 95.0),
        p99_ms: percentile(&all_latencies, 99.0),
        body_bytes,
        body_sha256,
    })
}

pub(crate) fn format_bench_table(report: &BenchReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "wprs bench — {} {} ({} CPU cores, {} workers, cache: {})\n",
        report.os, report.arch, report.cpu_cores, report.workers, report.cache_mode
    ));
    if let Some(ms) = report.cold_start_ms {
        out.push_str(&format!(
            "Cold start to first healthy request: {ms:.1} ms\n"
        ));
    }
    if let Some(rss) = report.rss_mb {
        out.push_str(&format!("Resident memory (RSS): {rss:.1} MiB\n"));
    }
    out.push_str(
        "\n| Route | Conc | Runs | Median req/s | p50 (ms) | p95 (ms) | p99 (ms) | Body (B) |\n",
    );
    out.push_str("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |\n");
    for row in &report.routes {
        out.push_str(&format!(
            "| {} | {} | {} | {:.1} | {:.2} | {:.2} | {:.2} | {} |\n",
            row.path,
            row.concurrency,
            row.runs,
            row.median_rps,
            row.p50_ms,
            row.p95_ms,
            row.p99_ms,
            row.body_bytes
        ));
    }
    out
}

/// CLI entry point for `wprs bench` (SPEC §12.1).
pub(crate) fn bench(opts: BenchOptions) -> Result<()> {
    if opts.requests == 0 {
        return Err("--requests must be at least 1".into());
    }
    let paths = if opts.paths.is_empty() {
        vec!["/".to_owned(), "/?rest_route=/wp/v2/posts".to_owned()]
    } else {
        opts.paths
    };

    let mut spawned: Option<Child> = None;
    let (addr, default_host, cold_start_ms, cache_mode) = if let Some(url) = &opts.url {
        let (addr, authority) = parse_target_url(url)?;
        (addr, authority, None, "external".to_owned())
    } else {
        // Validate config before spawning server.
        let cfg = config::Config::read(&opts.config)?;
        let mode = match (cfg.cache.shared, cfg.cache.page_cache) {
            (true, true) => "shared + page_cache",
            (true, false) => "shared (dynamic)",
            (false, true) => "page_cache",
            (false, false) => "unshared",
        }
        .to_owned();
        let addr = free_loopback_addr()?;
        let exe = std::env::current_exe()?;
        let mut child = Command::new(exe)
            .args([
                "serve",
                "--config",
                &opts.config.display().to_string(),
                "--listen",
                &addr.to_string(),
                "--workers",
                &opts.workers.to_string(),
                "--root",
                &opts.root.display().to_string(),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let cold_ms = match wait_for_health(addr, Duration::from_secs(30), Some(&mut child)) {
            Ok(ms) => ms,
            Err(err) => {
                stop_child(&mut child);
                return Err(err);
            }
        };
        spawned = Some(child);
        (addr, addr.to_string(), Some(cold_ms), mode)
    };

    let host_header = opts.host.unwrap_or(default_host);
    let mut routes = Vec::with_capacity(paths.len());
    let run_result = (|| -> Result<()> {
        for path in &paths {
            routes.push(run_bench_against(
                addr,
                &host_header,
                path,
                opts.requests,
                opts.concurrency,
                opts.warmup,
                opts.runs,
            )?);
        }
        Ok(())
    })();

    let rss_mb = spawned.as_ref().and_then(|c| process_rss_mb(c.id()));
    if let Some(mut child) = spawned {
        stop_child(&mut child);
    }
    run_result?;

    let report = BenchReport {
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        cpu_cores: thread::available_parallelism()
            .map(usize::from)
            .unwrap_or(1),
        workers: opts.workers,
        cache_mode,
        cold_start_ms,
        rss_mb,
        routes,
    };
    if opts.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", format_bench_table(&report));
    }
    Ok(())
}

pub(crate) struct RestartOptions {
    pub pid_file: PathBuf,
    pub binary: Option<PathBuf>,
    pub config: PathBuf,
    pub root: PathBuf,
    pub listen: SocketAddr,
    pub workers: u16,
    pub timeout_secs: u64,
    pub dry_run: bool,
}

/// CLI entry point for `wprs restart` (SPEC §9.5): validates config and
/// candidate binary on an ephemeral staging port before signaling the running
/// server via `SIGTERM` and starting the replacement.
pub(crate) fn restart(opts: RestartOptions) -> Result<()> {
    let binary = match opts.binary {
        Some(path) => path,
        None => std::env::current_exe()?,
    };
    if !binary.is_file() {
        return Err(format!("Candidate binary does not exist: {}", binary.display()).into());
    }
    let _ = config::Config::read(&opts.config)?;
    let timeout = Duration::from_secs(opts.timeout_secs.max(1));

    // Step 1: Pre-flight the candidate binary on a free loopback staging port
    // without touching any running server.
    let staging_addr = free_loopback_addr()?;
    let mut staging = Command::new(&binary)
        .args([
            "serve",
            "--config",
            &opts.config.display().to_string(),
            "--listen",
            &staging_addr.to_string(),
            "--workers",
            "1",
            "--root",
            &opts.root.display().to_string(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let staging_ms = match wait_for_health(staging_addr, timeout, Some(&mut staging)) {
        Ok(ms) => ms,
        Err(err) => {
            stop_child(&mut staging);
            return Err(format!(
                "Candidate binary failed staging health check; running server was not touched: {err}"
            )
            .into());
        }
    };
    stop_child(&mut staging);

    let old_pid = read_pid_file(&opts.pid_file)?;
    if opts.dry_run {
        println!(
            "{}",
            json!({
                "restarted": false,
                "dry_run": true,
                "binary": binary.display().to_string(),
                "staging_ready_ms": staging_ms,
                "existing_pid": old_pid,
            })
        );
        return Ok(());
    }

    // Step 2: Gracefully stop the existing server via SIGTERM and wait for it
    // to release the listen address.
    if let Some(pid) = old_pid
        && process_alive(pid)
    {
        if !send_sigterm(pid) {
            return Err(format!("Failed to send SIGTERM to PID {pid}").into());
        }
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline && process_alive(pid) {
            thread::sleep(Duration::from_millis(50));
        }
        if process_alive(pid) {
            return Err(format!("Existing wprs process {pid} did not exit within timeout").into());
        }
    }

    // Step 3: Start the new production binary on the target listen address and
    // wait until its health endpoint responds HTTP 200.
    let mut next = Command::new(&binary)
        .args([
            "serve",
            "--config",
            &opts.config.display().to_string(),
            "--listen",
            &opts.listen.to_string(),
            "--workers",
            &opts.workers.to_string(),
            "--root",
            &opts.root.display().to_string(),
            "--pid-file",
            &opts.pid_file.display().to_string(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let new_pid = next.id();
    let ready_ms = match wait_for_health(opts.listen, timeout, Some(&mut next)) {
        Ok(ms) => ms,
        Err(err) => {
            stop_child(&mut next);
            return Err(format!("New wprs server failed to become healthy: {err}").into());
        }
    };
    println!(
        "{}",
        json!({
            "restarted": true,
            "old_pid": old_pid,
            "new_pid": new_pid,
            "listen": opts.listen.to_string(),
            "staging_ready_ms": staging_ms,
            "ready_ms": ready_ms,
            "healthy": true,
        })
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Read};

    #[test]
    fn percentile_and_median_calculations() {
        let samples = vec![1.0, 2.0, 3.0, 4.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0];
        assert_eq!(percentile(&samples, 0.0), 1.0);
        assert_eq!(percentile(&samples, 50.0), 10.0);
        assert_eq!(percentile(&samples, 99.0), 200.0);
        assert_eq!(median(vec![30.0, 10.0, 20.0]), 20.0);
        assert_eq!(median(vec![40.0, 10.0, 30.0, 20.0]), 25.0);
    }

    #[test]
    fn http_response_parser_handles_content_length_and_chunked() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
        let (status, body, _) = read_http_response_buf(&mut Cursor::new(plain)).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, b"hello");

        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        let (status, body, _) = read_http_response_buf(&mut Cursor::new(chunked)).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, b"hello world");
    }

    #[test]
    fn bench_runner_and_health_probe_against_local_listener() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut req = [0u8; 512];
                let _ = stream.read(&mut req);
                let resp = if req.starts_with(b"GET /__wprs/health") {
                    "HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"status\":\"ok\"}"
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\npong"
                };
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let ready_ms = wait_for_health(addr, Duration::from_secs(2), None).unwrap();
        assert!(ready_ms < 2000.0);

        let result = run_bench_against(addr, &addr.to_string(), "/ping", 12, 3, 2, 2).unwrap();
        assert_eq!(result.requests, 12);
        assert_eq!(result.body_bytes, 4);
        assert!(result.median_rps > 0.0);
        assert!(result.p99_ms >= result.p50_ms);

        let report = BenchReport {
            os: "test".into(),
            arch: "test".into(),
            cpu_cores: 4,
            workers: 4,
            cache_mode: "shared (dynamic)".into(),
            cold_start_ms: Some(ready_ms),
            rss_mb: Some(12.5),
            routes: vec![result],
        };
        let table = format_bench_table(&report);
        assert!(table.contains("| /ping |"));
        assert!(table.contains("Median req/s"));
        drop(server);
    }

    #[test]
    fn pid_file_guard_and_restart_validation() {
        let dir = std::env::temp_dir().join(format!(
            "wprs-ops-test-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let pid_path = dir.join("wprs.pid");
        assert_eq!(read_pid_file(&pid_path).unwrap(), None);
        {
            let _guard = PidFileGuard::create(&pid_path).unwrap();
            assert_eq!(read_pid_file(&pid_path).unwrap(), Some(std::process::id()));
        }
        assert!(!pid_path.exists());

        // Restart refuses missing binary cleanly before touching anything.
        let err = restart(RestartOptions {
            pid_file: pid_path.clone(),
            binary: Some(dir.join("nonexistent-binary")),
            config: dir.join("wprs.toml"),
            root: dir.clone(),
            listen: "127.0.0.1:18080".parse().unwrap(),
            workers: 1,
            timeout_secs: 2,
            dry_run: true,
        })
        .unwrap_err();
        assert!(err.to_string().contains("Candidate binary does not exist"));

        let _ = fs::remove_dir_all(&dir);
    }
}
