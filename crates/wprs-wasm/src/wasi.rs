//! Strictly sandboxed WASI Preview 1 (`wasi_snapshot_preview1`) host layer.
//!
//! Supports two sandboxed execution modes:
//! 1. **Core / Reactor modules** (Go, TinyGo, Rust `wasip1`, C/C++, Zig,
//!    AssemblyScript): zero filesystem preopens, empty argv/environ, real clocks
//!    & CSPRNG, bounded stdout/stderr logging, isolated `proc_exit`.
//! 2. **WASI Command (`_start`) script interpreters** (e.g. stock PHP 8.x
//!    `php-cgi-8.2.6-slim.wasm`, `ruby.wasm`): mounts a strictly in-memory
//!    read-only virtual preopen `/wprs` containing ONLY the extension's own
//!    scripts plus three virtual IPC files:
//!    - `/wprs/request` (read-only): incoming JSON manifest/dispatch request
//!    - `/wprs/response` (write-only): outgoing JSON response (immune to stray
//!      `echo` / notices / CGI headers on stdout)
//!    - `/wprs/host_call` (read-write RPC): synchronous permission-checked
//!      `wprs_v1::host_call` bridge (`do_action`, `apply_filters`, options, SQL,
//!      SCF, Commerce, etc.)
//!
//! In BOTH modes, host filesystem paths, symlinks, raw sockets, and host
//! environment variables are unconditionally blocked.

use crate::engine::{StoreState, consume_fuel, execute_host_call_slice};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use wasmtime::{Caller, Linker, Memory};

const WASI_MODULE: &str = "wasi_snapshot_preview1";

// Standard WASI Preview 1 errno values.
const ESUCCESS: i32 = 0;
const EACCES: i32 = 2;
const EBADF: i32 = 8;
const EFAULT: i32 = 21;
const EINVAL: i32 = 28;
const EMFILE: i32 = 34;
const ENOENT: i32 = 44;
const ENOSYS: i32 = 52;
const EROFS: i32 = 69;

// WASI clock IDs.
const CLOCKID_REALTIME: i32 = 0;
const CLOCKID_MONOTONIC: i32 = 1;
const CLOCKID_PROCESS_CPUTIME_ID: i32 = 2;
const CLOCKID_THREAD_CPUTIME_ID: i32 = 3;

// WASI file types and rights.
const FILETYPE_CHARACTER_DEVICE: u8 = 2;
const FILETYPE_DIRECTORY: u8 = 3;
const FILETYPE_REGULAR_FILE: u8 = 4;

const RIGHT_FD_READ: u64 = 1 << 1;
const RIGHT_FD_SEEK: u64 = 1 << 2;
const RIGHT_FD_TELL: u64 = 1 << 5;
const RIGHT_FD_WRITE: u64 = 1 << 6;
const RIGHT_PATH_OPEN: u64 = 1 << 13;
const RIGHT_FD_FILESTAT_GET: u64 = 1 << 21;
const RIGHT_PATH_FILESTAT_GET: u64 = 1 << 18;

// WASI `oflags` bits.
const OFLAGS_CREAT: i32 = 1 << 0;
const OFLAGS_TRUNC: i32 = 1 << 3;

// WASI `whence` values for `fd_seek`.
const WHENCE_SET: i32 = 0;
const WHENCE_CUR: i32 = 1;
const WHENCE_END: i32 = 2;

// WASI subscription/event tags for `poll_oneoff`.
const EVENTTYPE_CLOCK: u8 = 0;
const EVENTTYPE_FD_READ: u8 = 1;
const EVENTTYPE_FD_WRITE: u8 = 2;

/// Fuel surcharge per WASI call that interacts with host clocks/random/IO.
const WASI_CALL_FUEL_COST: u64 = 2_000;
/// Maximum bytes filled in a single `random_get` call (64 KiB).
const MAX_RANDOM_BYTES: usize = 64 * 1024;
/// Maximum iovecs processed in one `fd_write` / `fd_read` call.
const MAX_IOVS: usize = 1024;
/// Maximum subscriptions processed in one `poll_oneoff` call.
const MAX_POLL_SUBSCRIPTIONS: usize = 1024;
/// Maximum bytes captured per dispatch for `stdout` and `stderr` diagnostics.
pub(crate) const MAX_STDIO_CAPTURE_BYTES: usize = 16 * 1024;
/// Maximum bytes accepted into `/wprs/response` or `/wprs/host_call` (16 MiB).
const MAX_VFS_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
/// Maximum concurrently open virtual FDs per guest store.
const MAX_OPEN_VFDS: usize = 32;
/// Preopened virtual mount path exposed at `fd = 3`.
const VFS_PREOPEN_FD: i32 = 3;
const VFS_PREOPEN_NAME: &[u8] = b"/wprs";

enum OpenVfd {
    ReadOnly {
        data: Arc<[u8]>,
        cursor: usize,
    },
    ResponseWriter,
    HostCallRpc {
        req_buf: Vec<u8>,
        resp_buf: Option<Vec<u8>>,
        resp_cursor: usize,
    },
}

/// Command sent from a caller thread to a warm WASI script worker thread.
pub(crate) enum WorkerCmd {
    Dispatch { req_bytes: Vec<u8>, fuel: u64 },
    Shutdown,
}

/// Message sent from a warm WASI script worker thread back to the active caller thread.
pub(crate) enum WorkerMsg {
    HostCall {
        call: crate::abi::HostCall,
        reply: std::sync::mpsc::SyncSender<crate::abi::HostResponse>,
    },
    Response(Vec<u8>),
    Exited {
        exit_code: Option<i32>,
        response_buf: Vec<u8>,
        stdout_log: String,
        stderr_log: String,
        trap_err: Option<String>,
    },
}

/// Persistent worker-loop channel attached to a warm WASI script store.
pub(crate) struct ScriptWorkerLink {
    pub(crate) cmd_rx: std::sync::mpsc::Receiver<WorkerCmd>,
    pub(crate) msg_tx: std::sync::mpsc::Sender<WorkerMsg>,
    pub(crate) sent_response: bool,
    pub(crate) max_memory_bytes: usize,
}

/// Strictly in-memory virtual filesystem mounted at `/wprs` (`fd = 3`) for WASI
/// Command (`_start`) interpreters such as PHP-in-WASM.
pub(crate) struct VirtualFs {
    /// Immutable script bytes shared across invocations.
    files: Arc<BTreeMap<String, Arc<[u8]>>>,
    request: Arc<[u8]>,
    /// Bytes written by the guest into `/wprs/response`.
    pub(crate) response_buf: Vec<u8>,
    open_fds: BTreeMap<i32, OpenVfd>,
    next_fd: i32,
    pub(crate) worker: Option<ScriptWorkerLink>,
}

impl VirtualFs {
    fn file(&self, path: &str) -> Option<&Arc<[u8]>> {
        if path == "request" {
            Some(&self.request)
        } else {
            self.files.get(path)
        }
    }

    pub(crate) fn new(files: Arc<BTreeMap<String, Arc<[u8]>>>, request: Vec<u8>) -> Self {
        Self {
            files,
            request: request.into(),
            response_buf: Vec::new(),
            open_fds: BTreeMap::new(),
            next_fd: VFS_PREOPEN_FD + 1,
            worker: None,
        }
    }

    pub(crate) fn new_worker(
        files: Arc<BTreeMap<String, Arc<[u8]>>>,
        request: Vec<u8>,
        worker: ScriptWorkerLink,
    ) -> Self {
        Self {
            files,
            request: request.into(),
            response_buf: Vec::new(),
            open_fds: BTreeMap::new(),
            next_fd: VFS_PREOPEN_FD + 1,
            worker: Some(worker),
        }
    }

    fn normalize_rel_path(raw: &str) -> Option<String> {
        if raw.contains('\0') {
            return None;
        }
        let trimmed = if let Some(rest) = raw.strip_prefix("/wprs/") {
            rest
        } else if raw == "/wprs" {
            ""
        } else if raw.starts_with('/') {
            // Reject absolute paths outside `/wprs` with `EACCES`.
            return None;
        } else {
            raw.strip_prefix("./").unwrap_or(raw)
        };
        if trimmed.is_empty() || trimmed == "." {
            return Some(String::new());
        }
        let mut parts = Vec::new();
        for seg in trimmed.split('/') {
            if seg.is_empty() || seg == "." {
                continue;
            }
            if seg == ".." || seg.contains('\\') {
                return None;
            }
            parts.push(seg);
        }
        Some(parts.join("/"))
    }
}

/// Per-store sandboxed WASI state (clocks, bounded stdio capture, optional VFS/args/env).
pub(crate) struct WasiState {
    monotonic_origin: Instant,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    exit_code: Option<i32>,
    args: Vec<String>,
    env: Vec<String>,
    pub(crate) vfs: Option<VirtualFs>,
}

impl Default for WasiState {
    fn default() -> Self {
        Self {
            monotonic_origin: Instant::now(),
            stdout: Vec::new(),
            stderr: Vec::new(),
            exit_code: None,
            args: Vec::new(),
            env: Vec::new(),
            vfs: None,
        }
    }
}

impl WasiState {
    pub(crate) fn for_command(
        args: Vec<String>,
        env: Vec<String>,
        files: Arc<BTreeMap<String, Arc<[u8]>>>,
        request: Vec<u8>,
    ) -> Self {
        Self {
            monotonic_origin: Instant::now(),
            stdout: Vec::new(),
            stderr: Vec::new(),
            exit_code: None,
            args,
            env,
            vfs: Some(VirtualFs::new(files, request)),
        }
    }

    pub(crate) fn for_command_worker(
        args: Vec<String>,
        env: Vec<String>,
        files: Arc<BTreeMap<String, Arc<[u8]>>>,
        request: Vec<u8>,
        worker: ScriptWorkerLink,
    ) -> Self {
        Self {
            monotonic_origin: Instant::now(),
            stdout: Vec::new(),
            stderr: Vec::new(),
            exit_code: None,
            args,
            env,
            vfs: Some(VirtualFs::new_worker(files, request, worker)),
        }
    }

    pub(crate) fn monotonic_nanos(&self) -> u64 {
        u64::try_from(self.monotonic_origin.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }

    pub(crate) fn push_stdout(&mut self, chunk: &[u8]) {
        let remaining = MAX_STDIO_CAPTURE_BYTES.saturating_sub(self.stdout.len());
        if remaining > 0 {
            let take = chunk.len().min(remaining);
            self.stdout.extend_from_slice(&chunk[..take]);
        }
    }

    pub(crate) fn push_stderr(&mut self, chunk: &[u8]) {
        let remaining = MAX_STDIO_CAPTURE_BYTES.saturating_sub(self.stderr.len());
        if remaining > 0 {
            let take = chunk.len().min(remaining);
            self.stderr.extend_from_slice(&chunk[..take]);
        }
    }

    pub(crate) fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).trim().to_owned()
    }

    pub(crate) fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).trim().to_owned()
    }

    pub(crate) fn exit_code(&self) -> Option<i32> {
        self.exit_code
    }

    pub(crate) fn reset_for_reuse(&mut self) {
        self.stdout.clear();
        self.stderr.clear();
        self.exit_code = None;
    }
}

/// Register the complete, strictly sandboxed `wasi_snapshot_preview1` surface
/// onto a Wasmtime `Linker`.
pub(crate) fn link_wasi_preview1(linker: &mut Linker<StoreState>) -> Result<(), String> {
    // --- Arguments & Environment (empty for reactors; synthetic only for WASI commands) ---
    linker
        .func_wrap(
            WASI_MODULE,
            "args_sizes_get",
            |mut caller: Caller<'_, StoreState>, argc_ptr: i32, argv_buf_size_ptr: i32| -> i32 {
                let argc = caller.data().wasi.args.len() as u32;
                let buf_size: u32 = caller
                    .data()
                    .wasi
                    .args
                    .iter()
                    .map(|s| s.len() as u32 + 1)
                    .sum();
                let Some(mem) = guest_memory(&mut caller) else {
                    return EFAULT;
                };
                if write_u32(&mut caller, &mem, argc_ptr, argc).is_err()
                    || write_u32(&mut caller, &mem, argv_buf_size_ptr, buf_size).is_err()
                {
                    return EFAULT;
                }
                ESUCCESS
            },
        )
        .map_err(|e| format!("link wasi args_sizes_get: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "args_get",
            |mut caller: Caller<'_, StoreState>, argv_ptr: i32, argv_buf_ptr: i32| -> i32 {
                let items = caller.data().wasi.args.clone();
                write_string_table(&mut caller, argv_ptr, argv_buf_ptr, &items)
            },
        )
        .map_err(|e| format!("link wasi args_get: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "environ_sizes_get",
            |mut caller: Caller<'_, StoreState>, count_ptr: i32, buf_size_ptr: i32| -> i32 {
                let count = caller.data().wasi.env.len() as u32;
                let buf_size: u32 = caller
                    .data()
                    .wasi
                    .env
                    .iter()
                    .map(|s| s.len() as u32 + 1)
                    .sum();
                let Some(mem) = guest_memory(&mut caller) else {
                    return EFAULT;
                };
                if write_u32(&mut caller, &mem, count_ptr, count).is_err()
                    || write_u32(&mut caller, &mem, buf_size_ptr, buf_size).is_err()
                {
                    return EFAULT;
                }
                ESUCCESS
            },
        )
        .map_err(|e| format!("link wasi environ_sizes_get: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "environ_get",
            |mut caller: Caller<'_, StoreState>, environ_ptr: i32, environ_buf_ptr: i32| -> i32 {
                let items = caller.data().wasi.env.clone();
                write_string_table(&mut caller, environ_ptr, environ_buf_ptr, &items)
            },
        )
        .map_err(|e| format!("link wasi environ_get: {e}"))?;

    // --- Clocks ---
    linker
        .func_wrap(
            WASI_MODULE,
            "clock_res_get",
            |mut caller: Caller<'_, StoreState>, clock_id: i32, res_ptr: i32| -> i32 {
                let resolution_ns: u64 = match clock_id {
                    CLOCKID_REALTIME
                    | CLOCKID_MONOTONIC
                    | CLOCKID_PROCESS_CPUTIME_ID
                    | CLOCKID_THREAD_CPUTIME_ID => 1_000,
                    _ => return EINVAL,
                };
                let Some(mem) = guest_memory(&mut caller) else {
                    return EFAULT;
                };
                if write_u64(&mut caller, &mem, res_ptr, resolution_ns).is_err() {
                    return EFAULT;
                }
                ESUCCESS
            },
        )
        .map_err(|e| format!("link wasi clock_res_get: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "clock_time_get",
            |mut caller: Caller<'_, StoreState>,
             clock_id: i32,
             _precision: i64,
             time_ptr: i32|
             -> i32 {
                let nanos: u64 = match clock_id {
                    CLOCKID_REALTIME => SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
                        .unwrap_or(0),
                    CLOCKID_MONOTONIC | CLOCKID_PROCESS_CPUTIME_ID | CLOCKID_THREAD_CPUTIME_ID => {
                        caller.data().wasi.monotonic_nanos()
                    }
                    _ => return EINVAL,
                };
                let Some(mem) = guest_memory(&mut caller) else {
                    return EFAULT;
                };
                if write_u64(&mut caller, &mem, time_ptr, nanos).is_err() {
                    return EFAULT;
                }
                ESUCCESS
            },
        )
        .map_err(|e| format!("link wasi clock_time_get: {e}"))?;

    // --- Cryptographically Secure Randomness ---
    linker
        .func_wrap(
            WASI_MODULE,
            "random_get",
            |mut caller: Caller<'_, StoreState>, buf_ptr: i32, buf_len: i32| -> i32 {
                if !consume_fuel(&mut caller, WASI_CALL_FUEL_COST) {
                    return EINVAL;
                }
                let Ok(len) = usize::try_from(buf_len) else {
                    return EINVAL;
                };
                if len == 0 {
                    return ESUCCESS;
                }
                if len > MAX_RANDOM_BYTES {
                    return EINVAL;
                }
                let Ok(start) = usize::try_from(buf_ptr) else {
                    return EFAULT;
                };
                let Some(mem) = guest_memory(&mut caller) else {
                    return EFAULT;
                };
                let mut tmp = vec![0u8; len];
                if getrandom::fill(&mut tmp).is_err() {
                    return EINVAL;
                }
                if mem.write(&mut caller, start, &tmp).is_err() {
                    return EFAULT;
                }
                ESUCCESS
            },
        )
        .map_err(|e| format!("link wasi random_get: {e}"))?;

    // --- Stdio & Virtual File Descriptors ---
    linker
        .func_wrap(
            WASI_MODULE,
            "fd_write",
            |mut caller: Caller<'_, StoreState>,
             fd: i32,
             iovs_ptr: i32,
             iovs_len: i32,
             nwritten_ptr: i32|
             -> i32 {
                if !consume_fuel(&mut caller, WASI_CALL_FUEL_COST) {
                    return EINVAL;
                }
                let Ok(count) = usize::try_from(iovs_len) else {
                    return EINVAL;
                };
                if count > MAX_IOVS {
                    return EINVAL;
                }
                let Ok(iovs_start) = usize::try_from(iovs_ptr) else {
                    return EFAULT;
                };
                let Some(mem) = guest_memory(&mut caller) else {
                    return EFAULT;
                };

                // Handle stdio fds 1 & 2.
                if fd == 1 || fd == 2 {
                    let mut total: u32 = 0;
                    let mut chunks: Vec<Vec<u8>> = Vec::with_capacity(count.min(16));
                    {
                        let data = mem.data(&caller);
                        for i in 0..count {
                            let Some(entry_off) = iovs_start.checked_add(i * 8) else {
                                return EFAULT;
                            };
                            let Some(entry) = data.get(entry_off..entry_off + 8) else {
                                return EFAULT;
                            };
                            let ptr = u32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]])
                                as usize;
                            let len = u32::from_le_bytes([entry[4], entry[5], entry[6], entry[7]])
                                as usize;
                            let Some(end) = ptr.checked_add(len) else {
                                return EFAULT;
                            };
                            let Some(slice) = data.get(ptr..end) else {
                                return EFAULT;
                            };
                            total = total.saturating_add(u32::try_from(len).unwrap_or(u32::MAX));
                            if !slice.is_empty() {
                                let capped = slice.len().min(MAX_STDIO_CAPTURE_BYTES);
                                chunks.push(slice[..capped].to_vec());
                            }
                        }
                    }
                    let wasi = &mut caller.data_mut().wasi;
                    for chunk in &chunks {
                        if fd == 1 {
                            wasi.push_stdout(chunk);
                        } else {
                            wasi.push_stderr(chunk);
                        }
                    }
                    if write_u32(&mut caller, &mem, nwritten_ptr, total).is_err() {
                        return EFAULT;
                    }
                    return ESUCCESS;
                }

                // Handle writable virtual files (`/wprs/response` and `/wprs/host_call`).
                let mut gathered = Vec::new();
                {
                    let data = mem.data(&caller);
                    for i in 0..count {
                        let Some(entry_off) = iovs_start.checked_add(i * 8) else {
                            return EFAULT;
                        };
                        let Some(entry) = data.get(entry_off..entry_off + 8) else {
                            return EFAULT;
                        };
                        let ptr =
                            u32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]) as usize;
                        let len =
                            u32::from_le_bytes([entry[4], entry[5], entry[6], entry[7]]) as usize;
                        if gathered.len().saturating_add(len) > MAX_VFS_PAYLOAD_BYTES {
                            return EINVAL;
                        }
                        let Some(end) = ptr.checked_add(len) else {
                            return EFAULT;
                        };
                        let Some(slice) = data.get(ptr..end) else {
                            return EFAULT;
                        };
                        gathered.extend_from_slice(slice);
                    }
                }

                let written = gathered.len() as u32;
                let res = match caller.data_mut().wasi.vfs.as_mut() {
                    Some(vfs) => match vfs.open_fds.get_mut(&fd) {
                        Some(OpenVfd::ResponseWriter) => {
                            if vfs.response_buf.len().saturating_add(gathered.len())
                                > MAX_VFS_PAYLOAD_BYTES
                            {
                                Err(EINVAL)
                            } else {
                                vfs.response_buf.extend_from_slice(&gathered);
                                Ok(())
                            }
                        }
                        Some(OpenVfd::HostCallRpc {
                            req_buf,
                            resp_buf,
                            resp_cursor,
                        }) => {
                            if resp_buf.is_some() {
                                // Starting a fresh host_call on the same handle.
                                req_buf.clear();
                                *resp_buf = None;
                                *resp_cursor = 0;
                            }
                            if req_buf.len().saturating_add(gathered.len()) > MAX_VFS_PAYLOAD_BYTES
                            {
                                Err(EINVAL)
                            } else {
                                req_buf.extend_from_slice(&gathered);
                                Ok(())
                            }
                        }
                        Some(OpenVfd::ReadOnly { .. }) => Err(EROFS),
                        None => Err(EBADF),
                    },
                    None => Err(EBADF),
                };
                if let Err(errno) = res {
                    return errno;
                }
                if write_u32(&mut caller, &mem, nwritten_ptr, written).is_err() {
                    return EFAULT;
                }
                ESUCCESS
            },
        )
        .map_err(|e| format!("link wasi fd_write: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "fd_read",
            |mut caller: Caller<'_, StoreState>,
             fd: i32,
             iovs_ptr: i32,
             iovs_len: i32,
             nread_ptr: i32|
             -> i32 {
                let Some(mem) = guest_memory(&mut caller) else {
                    return EFAULT;
                };
                if fd == 0 {
                    // Stdin is always immediate EOF inside the sandbox.
                    if write_u32(&mut caller, &mem, nread_ptr, 0).is_err() {
                        return EFAULT;
                    }
                    return ESUCCESS;
                }

                let Ok(count) = usize::try_from(iovs_len) else {
                    return EINVAL;
                };
                if count > MAX_IOVS {
                    return EINVAL;
                }
                let Ok(iovs_start) = usize::try_from(iovs_ptr) else {
                    return EFAULT;
                };

                // If this is a HostCallRpc fd with pending request bytes, execute host_call now!
                let pending_rpc_req: Option<Vec<u8>> = caller
                    .data_mut()
                    .wasi
                    .vfs
                    .as_mut()
                    .and_then(|vfs| vfs.open_fds.get_mut(&fd))
                    .and_then(|vfd| match vfd {
                        OpenVfd::HostCallRpc {
                            req_buf, resp_buf, ..
                        } if resp_buf.is_none() => Some(std::mem::take(req_buf)),
                        _ => None,
                    });
                if let Some(req_bytes) = pending_rpc_req {
                    let resp_bytes = execute_host_call_slice(&mut caller, &req_bytes);
                    if let Some(vfs) = caller.data_mut().wasi.vfs.as_mut()
                        && let Some(OpenVfd::HostCallRpc {
                            resp_buf,
                            resp_cursor,
                            ..
                        }) = vfs.open_fds.get_mut(&fd)
                    {
                        *resp_buf = Some(resp_bytes);
                        *resp_cursor = 0;
                    }
                }

                // Read iov descriptors first.
                let mut iovs = Vec::with_capacity(count.min(16));
                {
                    let data = mem.data(&caller);
                    for i in 0..count {
                        let Some(entry_off) = iovs_start.checked_add(i * 8) else {
                            return EFAULT;
                        };
                        let Some(entry) = data.get(entry_off..entry_off + 8) else {
                            return EFAULT;
                        };
                        let ptr =
                            u32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]) as usize;
                        let len =
                            u32::from_le_bytes([entry[4], entry[5], entry[6], entry[7]]) as usize;
                        iovs.push((ptr, len));
                    }
                }

                // Pull the requested byte slices from the open virtual file.
                let total_cap: usize = iovs.iter().map(|(_, l)| *l).sum();
                let chunk: Result<Vec<u8>, i32> = match caller.data_mut().wasi.vfs.as_mut() {
                    Some(vfs) => match vfs.open_fds.get_mut(&fd) {
                        Some(OpenVfd::ReadOnly { data, cursor }) => {
                            let avail = data.len().saturating_sub(*cursor);
                            let take = avail.min(total_cap);
                            let slice = data[*cursor..*cursor + take].to_vec();
                            *cursor += take;
                            Ok(slice)
                        }
                        Some(OpenVfd::HostCallRpc {
                            resp_buf: Some(data),
                            resp_cursor,
                            ..
                        }) => {
                            let avail = data.len().saturating_sub(*resp_cursor);
                            let take = avail.min(total_cap);
                            let slice = data[*resp_cursor..*resp_cursor + take].to_vec();
                            *resp_cursor += take;
                            Ok(slice)
                        }
                        Some(OpenVfd::HostCallRpc { resp_buf: None, .. }) => Ok(Vec::new()),
                        Some(OpenVfd::ResponseWriter) => Err(EBADF),
                        None => Err(EBADF),
                    },
                    None => Err(EBADF),
                };

                let bytes = match chunk {
                    Ok(b) => b,
                    Err(errno) => return errno,
                };

                let mut off = 0usize;
                for (ptr, len) in iovs {
                    if off >= bytes.len() {
                        break;
                    }
                    let take = len.min(bytes.len() - off);
                    if take > 0
                        && mem
                            .write(&mut caller, ptr, &bytes[off..off + take])
                            .is_err()
                    {
                        return EFAULT;
                    }
                    off += take;
                }

                if write_u32(&mut caller, &mem, nread_ptr, off as u32).is_err() {
                    return EFAULT;
                }
                ESUCCESS
            },
        )
        .map_err(|e| format!("link wasi fd_read: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "fd_fdstat_get",
            |mut caller: Caller<'_, StoreState>, fd: i32, stat_ptr: i32| -> i32 {
                let (filetype, rights_base, rights_inh) = match fd {
                    0 => (FILETYPE_CHARACTER_DEVICE, RIGHT_FD_READ, 0u64),
                    1 | 2 => (FILETYPE_CHARACTER_DEVICE, RIGHT_FD_WRITE, 0u64),
                    VFS_PREOPEN_FD if caller.data().wasi.vfs.is_some() => (
                        FILETYPE_DIRECTORY,
                        RIGHT_PATH_OPEN | RIGHT_FD_FILESTAT_GET | RIGHT_PATH_FILESTAT_GET,
                        RIGHT_FD_READ
                            | RIGHT_FD_WRITE
                            | RIGHT_FD_SEEK
                            | RIGHT_FD_TELL
                            | RIGHT_FD_FILESTAT_GET,
                    ),
                    _ => match caller
                        .data()
                        .wasi
                        .vfs
                        .as_ref()
                        .and_then(|v| v.open_fds.get(&fd))
                    {
                        Some(OpenVfd::ReadOnly { .. }) => (
                            FILETYPE_REGULAR_FILE,
                            RIGHT_FD_READ | RIGHT_FD_SEEK | RIGHT_FD_TELL | RIGHT_FD_FILESTAT_GET,
                            0u64,
                        ),
                        Some(OpenVfd::ResponseWriter) => (
                            FILETYPE_REGULAR_FILE,
                            RIGHT_FD_WRITE | RIGHT_FD_SEEK | RIGHT_FD_TELL | RIGHT_FD_FILESTAT_GET,
                            0u64,
                        ),
                        Some(OpenVfd::HostCallRpc { .. }) => (
                            FILETYPE_REGULAR_FILE,
                            RIGHT_FD_READ
                                | RIGHT_FD_WRITE
                                | RIGHT_FD_SEEK
                                | RIGHT_FD_TELL
                                | RIGHT_FD_FILESTAT_GET,
                            0u64,
                        ),
                        None => return EBADF,
                    },
                };
                let Some(mem) = guest_memory(&mut caller) else {
                    return EFAULT;
                };
                let Ok(start) = usize::try_from(stat_ptr) else {
                    return EFAULT;
                };
                let mut buf = [0u8; 24];
                buf[0] = filetype;
                buf[8..16].copy_from_slice(&rights_base.to_le_bytes());
                buf[16..24].copy_from_slice(&rights_inh.to_le_bytes());
                if mem.write(&mut caller, start, &buf).is_err() {
                    return EFAULT;
                }
                ESUCCESS
            },
        )
        .map_err(|e| format!("link wasi fd_fdstat_get: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "fd_filestat_get",
            |mut caller: Caller<'_, StoreState>, fd: i32, stat_ptr: i32| -> i32 {
                let (filetype, size) = match fd {
                    0..=2 => (FILETYPE_CHARACTER_DEVICE, 0u64),
                    VFS_PREOPEN_FD if caller.data().wasi.vfs.is_some() => {
                        (FILETYPE_DIRECTORY, 0u64)
                    }
                    _ => match caller
                        .data()
                        .wasi
                        .vfs
                        .as_ref()
                        .and_then(|v| v.open_fds.get(&fd))
                    {
                        Some(OpenVfd::ReadOnly { data, .. }) => {
                            (FILETYPE_REGULAR_FILE, data.len() as u64)
                        }
                        Some(OpenVfd::ResponseWriter) => (
                            FILETYPE_REGULAR_FILE,
                            caller
                                .data()
                                .wasi
                                .vfs
                                .as_ref()
                                .map(|v| v.response_buf.len() as u64)
                                .unwrap_or(0),
                        ),
                        Some(OpenVfd::HostCallRpc { resp_buf, .. }) => (
                            FILETYPE_REGULAR_FILE,
                            resp_buf.as_ref().map(|b| b.len() as u64).unwrap_or(0),
                        ),
                        None => return EBADF,
                    },
                };
                let Some(mem) = guest_memory(&mut caller) else {
                    return EFAULT;
                };
                write_filestat(&mut caller, &mem, stat_ptr, fd as u64, filetype, size)
            },
        )
        .map_err(|e| format!("link wasi fd_filestat_get: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "fd_close",
            |mut caller: Caller<'_, StoreState>, fd: i32| -> i32 {
                if (0..=2).contains(&fd) {
                    return ESUCCESS;
                }
                if let Some(vfs) = caller.data_mut().wasi.vfs.as_mut()
                    && let Some(closed) = vfs.open_fds.remove(&fd)
                {
                    if matches!(closed, OpenVfd::ResponseWriter)
                        && let Some(worker) = vfs.worker.as_mut()
                    {
                        let resp = std::mem::take(&mut vfs.response_buf);
                        worker.sent_response = true;
                        let _ = worker.msg_tx.send(WorkerMsg::Response(resp));
                    }
                    return ESUCCESS;
                }
                EBADF
            },
        )
        .map_err(|e| format!("link wasi fd_close: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "fd_seek",
            |mut caller: Caller<'_, StoreState>,
             fd: i32,
             offset: i64,
             whence: i32,
             newoffset_ptr: i32|
             -> i32 {
                let new_pos: Result<u64, i32> = match caller.data_mut().wasi.vfs.as_mut() {
                    Some(vfs) => match vfs.open_fds.get_mut(&fd) {
                        Some(OpenVfd::ReadOnly { data, cursor }) => {
                            let base: i64 = match whence {
                                WHENCE_SET => 0,
                                WHENCE_CUR => *cursor as i64,
                                WHENCE_END => data.len() as i64,
                                _ => return EINVAL,
                            };
                            let target = base.saturating_add(offset);
                            if target < 0 {
                                Err(EINVAL)
                            } else {
                                *cursor = (target as usize).min(data.len());
                                Ok(*cursor as u64)
                            }
                        }
                        Some(OpenVfd::HostCallRpc {
                            resp_buf,
                            resp_cursor,
                            ..
                        }) => {
                            let len = resp_buf.as_ref().map_or(0, Vec::len);
                            let base: i64 = match whence {
                                WHENCE_SET => 0,
                                WHENCE_CUR => *resp_cursor as i64,
                                WHENCE_END => len as i64,
                                _ => return EINVAL,
                            };
                            let target = base.saturating_add(offset);
                            if target < 0 {
                                Err(EINVAL)
                            } else {
                                *resp_cursor = (target as usize).min(len);
                                Ok(*resp_cursor as u64)
                            }
                        }
                        Some(OpenVfd::ResponseWriter) => Ok(vfs.response_buf.len() as u64),
                        None => Err(EBADF),
                    },
                    None => Err(EBADF),
                };
                let pos = match new_pos {
                    Ok(p) => p,
                    Err(e) => return e,
                };
                let Some(mem) = guest_memory(&mut caller) else {
                    return EFAULT;
                };
                if write_u64(&mut caller, &mem, newoffset_ptr, pos).is_err() {
                    return EFAULT;
                }
                ESUCCESS
            },
        )
        .map_err(|e| format!("link wasi fd_seek: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "fd_tell",
            |mut caller: Caller<'_, StoreState>, fd: i32, offset_ptr: i32| -> i32 {
                let pos = match caller
                    .data()
                    .wasi
                    .vfs
                    .as_ref()
                    .and_then(|v| v.open_fds.get(&fd))
                {
                    Some(OpenVfd::ReadOnly { cursor, .. }) => *cursor as u64,
                    Some(OpenVfd::HostCallRpc { resp_cursor, .. }) => *resp_cursor as u64,
                    Some(OpenVfd::ResponseWriter) => caller
                        .data()
                        .wasi
                        .vfs
                        .as_ref()
                        .map_or(0, |v| v.response_buf.len() as u64),
                    None => return EBADF,
                };
                let Some(mem) = guest_memory(&mut caller) else {
                    return EFAULT;
                };
                if write_u64(&mut caller, &mem, offset_ptr, pos).is_err() {
                    return EFAULT;
                }
                ESUCCESS
            },
        )
        .map_err(|e| format!("link wasi fd_tell: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "fd_fdstat_set_flags",
            |caller: Caller<'_, StoreState>, fd: i32, _flags: i32| -> i32 {
                if (0..=2).contains(&fd)
                    || (fd == VFS_PREOPEN_FD && caller.data().wasi.vfs.is_some())
                    || caller
                        .data()
                        .wasi
                        .vfs
                        .as_ref()
                        .is_some_and(|v| v.open_fds.contains_key(&fd))
                {
                    ESUCCESS
                } else {
                    EBADF
                }
            },
        )
        .map_err(|e| format!("link wasi fd_fdstat_set_flags: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "fd_fdstat_set_rights",
            |caller: Caller<'_, StoreState>, fd: i32, _base: i64, _inheriting: i64| -> i32 {
                if (0..=2).contains(&fd)
                    || (fd == VFS_PREOPEN_FD && caller.data().wasi.vfs.is_some())
                    || caller
                        .data()
                        .wasi
                        .vfs
                        .as_ref()
                        .is_some_and(|v| v.open_fds.contains_key(&fd))
                {
                    ESUCCESS
                } else {
                    EBADF
                }
            },
        )
        .map_err(|e| format!("link wasi fd_fdstat_set_rights: {e}"))?;

    // Preopened virtual directory `/wprs` at fd = 3 (only when VFS is mounted for
    // WASI Command scripts; core/reactor modules always get `EBADF`).
    linker
        .func_wrap(
            WASI_MODULE,
            "fd_prestat_get",
            |mut caller: Caller<'_, StoreState>, fd: i32, buf_ptr: i32| -> i32 {
                if fd != VFS_PREOPEN_FD || caller.data().wasi.vfs.is_none() {
                    return EBADF;
                }
                let Some(mem) = guest_memory(&mut caller) else {
                    return EFAULT;
                };
                let Ok(start) = usize::try_from(buf_ptr) else {
                    return EFAULT;
                };
                let mut buf = [0u8; 8];
                buf[0] = 0; // PREOPENTYPE_DIR
                buf[4..8].copy_from_slice(&(VFS_PREOPEN_NAME.len() as u32).to_le_bytes());
                if mem.write(&mut caller, start, &buf).is_err() {
                    return EFAULT;
                }
                ESUCCESS
            },
        )
        .map_err(|e| format!("link wasi fd_prestat_get: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "fd_prestat_dir_name",
            |mut caller: Caller<'_, StoreState>, fd: i32, path_ptr: i32, path_len: i32| -> i32 {
                if fd != VFS_PREOPEN_FD || caller.data().wasi.vfs.is_none() {
                    return EBADF;
                }
                let Ok(len) = usize::try_from(path_len) else {
                    return EINVAL;
                };
                let Ok(start) = usize::try_from(path_ptr) else {
                    return EFAULT;
                };
                let Some(mem) = guest_memory(&mut caller) else {
                    return EFAULT;
                };
                let take = len.min(VFS_PREOPEN_NAME.len());
                if mem
                    .write(&mut caller, start, &VFS_PREOPEN_NAME[..take])
                    .is_err()
                {
                    return EFAULT;
                }
                ESUCCESS
            },
        )
        .map_err(|e| format!("link wasi fd_prestat_dir_name: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "path_filestat_get",
            |mut caller: Caller<'_, StoreState>,
             dir_fd: i32,
             _flags: i32,
             path_ptr: i32,
             path_len: i32,
             buf_ptr: i32|
             -> i32 {
                if dir_fd != VFS_PREOPEN_FD || caller.data().wasi.vfs.is_none() {
                    return EBADF;
                }
                let Some(mem) = guest_memory(&mut caller) else {
                    return EFAULT;
                };
                let Some(rel) = read_vfs_path(&caller, &mem, path_ptr, path_len) else {
                    return EACCES;
                };
                let info = {
                    let vfs = caller.data().wasi.vfs.as_ref().unwrap();
                    if rel.is_empty() {
                        Some((FILETYPE_DIRECTORY, 0u64, 3u64))
                    } else if rel == "response" {
                        Some((FILETYPE_REGULAR_FILE, vfs.response_buf.len() as u64, 100u64))
                    } else if rel == "host_call" {
                        Some((FILETYPE_REGULAR_FILE, 0u64, 101u64))
                    } else if rel == "next_request" && vfs.worker.is_some() {
                        Some((FILETYPE_REGULAR_FILE, 0u64, 102u64))
                    } else {
                        vfs.file(&rel)
                            .map(|b| (FILETYPE_REGULAR_FILE, b.len() as u64, 200u64))
                    }
                };
                let Some((ft, size, ino)) = info else {
                    return ENOENT;
                };
                write_filestat(&mut caller, &mem, buf_ptr, ino, ft, size)
            },
        )
        .map_err(|e| format!("link wasi path_filestat_get: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "path_open",
            |mut caller: Caller<'_, StoreState>,
             dir_fd: i32,
             _dirflags: i32,
             path_ptr: i32,
             path_len: i32,
             oflags: i32,
             fs_rights_base: i64,
             _fs_rights_inheriting: i64,
             _fdflags: i32,
             opened_fd_ptr: i32|
             -> i32 {
                if dir_fd != VFS_PREOPEN_FD || caller.data().wasi.vfs.is_none() {
                    return EBADF;
                }
                let Some(mem) = guest_memory(&mut caller) else {
                    return EFAULT;
                };
                let Some(rel) = read_vfs_path(&caller, &mem, path_ptr, path_len) else {
                    return EACCES;
                };
                let wants_write = ((fs_rights_base as u64) & RIGHT_FD_WRITE) != 0
                    || (oflags & (OFLAGS_CREAT | OFLAGS_TRUNC)) != 0;

                if rel == "next_request" {
                    if wants_write {
                        return EROFS;
                    }
                    let over_mem = {
                        let Some(vfs) = caller.data().wasi.vfs.as_ref() else {
                            return EBADF;
                        };
                        let Some(worker) = vfs.worker.as_ref() else {
                            return ENOENT;
                        };
                        mem.data_size(&caller) > worker.max_memory_bytes
                    };
                    let next_cmd = if over_mem {
                        WorkerCmd::Shutdown
                    } else {
                        // Block on the worker channel until the next dispatch or shutdown arrives.
                        let vfs = caller.data_mut().wasi.vfs.as_mut().unwrap();
                        let worker = vfs.worker.as_mut().unwrap();
                        worker.cmd_rx.recv().unwrap_or(WorkerCmd::Shutdown)
                    };
                    let data: Arc<[u8]> = match next_cmd {
                        WorkerCmd::Dispatch { req_bytes, fuel } => {
                            let state = caller.data_mut();
                            state.host_call_count = 0;
                            state.in_host_call = false;
                            state.wasi.reset_for_reuse();
                            let vfs = state.wasi.vfs.as_mut().unwrap();
                            vfs.response_buf.clear();
                            if let Some(worker) = vfs.worker.as_mut() {
                                worker.sent_response = false;
                            }
                            let arc: Arc<[u8]> = req_bytes.into();
                            vfs.request = Arc::clone(&arc);
                            let _ = caller.set_fuel(fuel);
                            arc
                        }
                        WorkerCmd::Shutdown => Arc::from([]),
                    };
                    let new_fd = {
                        let vfs = caller.data_mut().wasi.vfs.as_mut().unwrap();
                        if vfs.open_fds.len() >= MAX_OPEN_VFDS {
                            return EMFILE;
                        }
                        let fd = vfs.next_fd;
                        vfs.next_fd += 1;
                        vfs.open_fds
                            .insert(fd, OpenVfd::ReadOnly { data, cursor: 0 });
                        fd
                    };
                    if write_u32(&mut caller, &mem, opened_fd_ptr, new_fd as u32).is_err() {
                        return EFAULT;
                    }
                    return ESUCCESS;
                }

                let opened = {
                    let vfs = caller.data_mut().wasi.vfs.as_mut().unwrap();
                    if vfs.open_fds.len() >= MAX_OPEN_VFDS {
                        Err(EMFILE)
                    } else if rel == "response" {
                        if (oflags & OFLAGS_TRUNC) != 0 {
                            vfs.response_buf.clear();
                        }
                        let fd = vfs.next_fd;
                        vfs.next_fd += 1;
                        vfs.open_fds.insert(fd, OpenVfd::ResponseWriter);
                        Ok(fd)
                    } else if rel == "host_call" {
                        let fd = vfs.next_fd;
                        vfs.next_fd += 1;
                        vfs.open_fds.insert(
                            fd,
                            OpenVfd::HostCallRpc {
                                req_buf: Vec::new(),
                                resp_buf: None,
                                resp_cursor: 0,
                            },
                        );
                        Ok(fd)
                    } else if let Some(data) = vfs.file(&rel).cloned() {
                        if wants_write {
                            Err(EROFS)
                        } else {
                            let fd = vfs.next_fd;
                            vfs.next_fd += 1;
                            vfs.open_fds
                                .insert(fd, OpenVfd::ReadOnly { data, cursor: 0 });
                            Ok(fd)
                        }
                    } else if wants_write {
                        Err(EROFS)
                    } else {
                        Err(ENOENT)
                    }
                };

                let new_fd = match opened {
                    Ok(fd) => fd,
                    Err(errno) => return errno,
                };
                if write_u32(&mut caller, &mem, opened_fd_ptr, new_fd as u32).is_err() {
                    return EFAULT;
                }
                ESUCCESS
            },
        )
        .map_err(|e| format!("link wasi path_open: {e}"))?;

    // --- Scheduler, Polling & Process Lifecycle ---
    linker
        .func_wrap(
            WASI_MODULE,
            "sched_yield",
            |mut caller: Caller<'_, StoreState>| -> i32 {
                let _ = consume_fuel(&mut caller, WASI_CALL_FUEL_COST);
                ESUCCESS
            },
        )
        .map_err(|e| format!("link wasi sched_yield: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "poll_oneoff",
            |mut caller: Caller<'_, StoreState>,
             in_ptr: i32,
             out_ptr: i32,
             nsubscriptions: i32,
             nevents_ptr: i32|
             -> i32 {
                if !consume_fuel(&mut caller, WASI_CALL_FUEL_COST) {
                    return EINVAL;
                }
                let Ok(count) = usize::try_from(nsubscriptions) else {
                    return EINVAL;
                };
                if count == 0 || count > MAX_POLL_SUBSCRIPTIONS {
                    return EINVAL;
                }
                let Ok(in_start) = usize::try_from(in_ptr) else {
                    return EFAULT;
                };
                let Ok(out_start) = usize::try_from(out_ptr) else {
                    return EFAULT;
                };
                let Some(mem) = guest_memory(&mut caller) else {
                    return EFAULT;
                };

                let mut events = vec![0u8; count * 32];
                {
                    let data = mem.data(&caller);
                    for i in 0..count {
                        let Some(sub_off) = in_start.checked_add(i * 48) else {
                            return EFAULT;
                        };
                        let Some(sub) = data.get(sub_off..sub_off + 48) else {
                            return EFAULT;
                        };
                        let tag = sub[8];
                        let err: u16 = match tag {
                            EVENTTYPE_CLOCK => ESUCCESS as u16,
                            EVENTTYPE_FD_READ | EVENTTYPE_FD_WRITE => EBADF as u16,
                            _ => EINVAL as u16,
                        };
                        let ev = &mut events[i * 32..(i + 1) * 32];
                        ev[0..8].copy_from_slice(&sub[0..8]);
                        ev[8..10].copy_from_slice(&err.to_le_bytes());
                        ev[10] = tag;
                    }
                }

                if mem.write(&mut caller, out_start, &events).is_err() {
                    return EFAULT;
                }
                if write_u32(&mut caller, &mem, nevents_ptr, count as u32).is_err() {
                    return EFAULT;
                }
                ESUCCESS
            },
        )
        .map_err(|e| format!("link wasi poll_oneoff: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "proc_exit",
            |mut caller: Caller<'_, StoreState>, code: i32| -> Result<(), wasmtime::Error> {
                caller.data_mut().wasi.exit_code = Some(code);
                Err(wasmtime::Error::msg(format!(
                    "guest called wasi proc_exit({code})"
                )))
            },
        )
        .map_err(|e| format!("link wasi proc_exit: {e}"))?;

    linker
        .func_wrap(
            WASI_MODULE,
            "proc_raise",
            |_caller: Caller<'_, StoreState>, _sig: i32| -> i32 { ENOSYS },
        )
        .map_err(|e| format!("link wasi proc_raise: {e}"))?;

    // --- Hard-Denied Mutating Filesystem & Raw Socket Surface ---
    link_denied_fs_and_sock(linker)?;

    Ok(())
}

fn link_denied_fs_and_sock(linker: &mut Linker<StoreState>) -> Result<(), String> {
    linker
        .func_wrap(
            WASI_MODULE,
            "fd_advise",
            |_: Caller<'_, StoreState>, _fd: i32, _off: i64, _len: i64, _adv: i32| -> i32 { EBADF },
        )
        .map_err(|e| format!("link wasi fd_advise: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "fd_allocate",
            |_: Caller<'_, StoreState>, _fd: i32, _off: i64, _len: i64| -> i32 { EBADF },
        )
        .map_err(|e| format!("link wasi fd_allocate: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "fd_datasync",
            |caller: Caller<'_, StoreState>, fd: i32| -> i32 {
                if (0..=2).contains(&fd)
                    || caller
                        .data()
                        .wasi
                        .vfs
                        .as_ref()
                        .is_some_and(|v| v.open_fds.contains_key(&fd))
                {
                    ESUCCESS
                } else {
                    EBADF
                }
            },
        )
        .map_err(|e| format!("link wasi fd_datasync: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "fd_filestat_set_size",
            |_: Caller<'_, StoreState>, _fd: i32, _size: i64| -> i32 { EROFS },
        )
        .map_err(|e| format!("link wasi fd_filestat_set_size: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "fd_filestat_set_times",
            |_: Caller<'_, StoreState>, _fd: i32, _a: i64, _m: i64, _f: i32| -> i32 { EROFS },
        )
        .map_err(|e| format!("link wasi fd_filestat_set_times: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "fd_pread",
            |mut caller: Caller<'_, StoreState>,
             fd: i32,
             iovs_ptr: i32,
             iovs_len: i32,
             offset: i64,
             nread_ptr: i32|
             -> i32 {
                let Ok(off_usize) = usize::try_from(offset) else {
                    return EINVAL;
                };
                let Ok(count) = usize::try_from(iovs_len) else {
                    return EINVAL;
                };
                if count > MAX_IOVS {
                    return EINVAL;
                }
                let Ok(iovs_start) = usize::try_from(iovs_ptr) else {
                    return EFAULT;
                };
                let Some(mem) = guest_memory(&mut caller) else {
                    return EFAULT;
                };
                let mut iovs = Vec::with_capacity(count.min(16));
                {
                    let data = mem.data(&caller);
                    for i in 0..count {
                        let Some(entry_off) = iovs_start.checked_add(i * 8) else {
                            return EFAULT;
                        };
                        let Some(entry) = data.get(entry_off..entry_off + 8) else {
                            return EFAULT;
                        };
                        let ptr =
                            u32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]) as usize;
                        let len =
                            u32::from_le_bytes([entry[4], entry[5], entry[6], entry[7]]) as usize;
                        iovs.push((ptr, len));
                    }
                }
                let total_cap: usize = iovs.iter().map(|(_, l)| *l).sum();
                let bytes = match caller
                    .data()
                    .wasi
                    .vfs
                    .as_ref()
                    .and_then(|v| v.open_fds.get(&fd))
                {
                    Some(OpenVfd::ReadOnly { data, .. }) => {
                        if off_usize >= data.len() {
                            Vec::new()
                        } else {
                            let take = total_cap.min(data.len() - off_usize);
                            data[off_usize..off_usize + take].to_vec()
                        }
                    }
                    _ => return EBADF,
                };
                let mut off = 0usize;
                for (ptr, len) in iovs {
                    if off >= bytes.len() {
                        break;
                    }
                    let take = len.min(bytes.len() - off);
                    if take > 0
                        && mem
                            .write(&mut caller, ptr, &bytes[off..off + take])
                            .is_err()
                    {
                        return EFAULT;
                    }
                    off += take;
                }
                if write_u32(&mut caller, &mem, nread_ptr, off as u32).is_err() {
                    return EFAULT;
                }
                ESUCCESS
            },
        )
        .map_err(|e| format!("link wasi fd_pread: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "fd_pwrite",
            |_: Caller<'_, StoreState>,
             _fd: i32,
             _iovs: i32,
             _len: i32,
             _off: i64,
             _out: i32|
             -> i32 { EROFS },
        )
        .map_err(|e| format!("link wasi fd_pwrite: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "fd_readdir",
            |_: Caller<'_, StoreState>,
             _fd: i32,
             _buf: i32,
             _len: i32,
             _cookie: i64,
             _out: i32|
             -> i32 { EBADF },
        )
        .map_err(|e| format!("link wasi fd_readdir: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "fd_renumber",
            |_: Caller<'_, StoreState>, _fd: i32, _to: i32| -> i32 { EBADF },
        )
        .map_err(|e| format!("link wasi fd_renumber: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "fd_sync",
            |caller: Caller<'_, StoreState>, fd: i32| -> i32 {
                if (0..=2).contains(&fd)
                    || caller
                        .data()
                        .wasi
                        .vfs
                        .as_ref()
                        .is_some_and(|v| v.open_fds.contains_key(&fd))
                {
                    ESUCCESS
                } else {
                    EBADF
                }
            },
        )
        .map_err(|e| format!("link wasi fd_sync: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "path_create_directory",
            |_: Caller<'_, StoreState>, _fd: i32, _p: i32, _l: i32| -> i32 { EROFS },
        )
        .map_err(|e| format!("link wasi path_create_directory: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "path_filestat_set_times",
            |_: Caller<'_, StoreState>,
             _fd: i32,
             _fl: i32,
             _p: i32,
             _l: i32,
             _a: i64,
             _m: i64,
             _f: i32|
             -> i32 { EROFS },
        )
        .map_err(|e| format!("link wasi path_filestat_set_times: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "path_link",
            |_: Caller<'_, StoreState>,
             _ofd: i32,
             _ofl: i32,
             _op: i32,
             _ol: i32,
             _nfd: i32,
             _np: i32,
             _nl: i32|
             -> i32 { EROFS },
        )
        .map_err(|e| format!("link wasi path_link: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "path_readlink",
            |caller: Caller<'_, StoreState>,
             dir_fd: i32,
             _p: i32,
             _l: i32,
             _b: i32,
             _bl: i32,
             _out: i32|
             -> i32 {
                // Virtual FS never exposes symlinks; POSIX/WASI specifies EINVAL when
                // `readlink` is called on a non-symlink entry under a valid preopen.
                if dir_fd == VFS_PREOPEN_FD && caller.data().wasi.vfs.is_some() {
                    EINVAL
                } else {
                    EBADF
                }
            },
        )
        .map_err(|e| format!("link wasi path_readlink: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "path_remove_directory",
            |_: Caller<'_, StoreState>, _fd: i32, _p: i32, _l: i32| -> i32 { EROFS },
        )
        .map_err(|e| format!("link wasi path_remove_directory: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "path_rename",
            |_: Caller<'_, StoreState>,
             _fd: i32,
             _op: i32,
             _ol: i32,
             _nfd: i32,
             _np: i32,
             _nl: i32|
             -> i32 { EROFS },
        )
        .map_err(|e| format!("link wasi path_rename: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "path_symlink",
            |_: Caller<'_, StoreState>, _op: i32, _ol: i32, _fd: i32, _np: i32, _nl: i32| -> i32 {
                EROFS
            },
        )
        .map_err(|e| format!("link wasi path_symlink: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "path_unlink_file",
            |_: Caller<'_, StoreState>, _fd: i32, _p: i32, _l: i32| -> i32 { EROFS },
        )
        .map_err(|e| format!("link wasi path_unlink_file: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "sock_accept",
            |_: Caller<'_, StoreState>, _fd: i32, _fl: i32, _out: i32| -> i32 { ENOSYS },
        )
        .map_err(|e| format!("link wasi sock_accept: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "sock_recv",
            |_: Caller<'_, StoreState>,
             _fd: i32,
             _d: i32,
             _dl: i32,
             _fl: i32,
             _ol: i32,
             _of: i32|
             -> i32 { ENOSYS },
        )
        .map_err(|e| format!("link wasi sock_recv: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "sock_send",
            |_: Caller<'_, StoreState>, _fd: i32, _d: i32, _dl: i32, _fl: i32, _ol: i32| -> i32 {
                ENOSYS
            },
        )
        .map_err(|e| format!("link wasi sock_send: {e}"))?;
    linker
        .func_wrap(
            WASI_MODULE,
            "sock_shutdown",
            |_: Caller<'_, StoreState>, _fd: i32, _how: i32| -> i32 { ENOSYS },
        )
        .map_err(|e| format!("link wasi sock_shutdown: {e}"))?;
    Ok(())
}

fn read_vfs_path(
    caller: &Caller<'_, StoreState>,
    memory: &Memory,
    ptr: i32,
    len: i32,
) -> Option<String> {
    let start = usize::try_from(ptr).ok()?;
    let n = usize::try_from(len).ok()?;
    if n > 1024 {
        return None;
    }
    let slice = memory.data(caller).get(start..start.checked_add(n)?)?;
    let s = std::str::from_utf8(slice).ok()?;
    VirtualFs::normalize_rel_path(s)
}

fn write_string_table(
    caller: &mut Caller<'_, StoreState>,
    ptrs_ptr: i32,
    buf_ptr: i32,
    items: &[String],
) -> i32 {
    if items.is_empty() {
        return ESUCCESS;
    }
    let Some(mem) = guest_memory(caller) else {
        return EFAULT;
    };
    let Ok(mut p_off) = usize::try_from(ptrs_ptr) else {
        return EFAULT;
    };
    let Ok(mut b_off) = usize::try_from(buf_ptr) else {
        return EFAULT;
    };
    for item in items {
        if mem
            .write(&mut *caller, p_off, &(b_off as u32).to_le_bytes())
            .is_err()
        {
            return EFAULT;
        }
        if mem.write(&mut *caller, b_off, item.as_bytes()).is_err() {
            return EFAULT;
        }
        if mem.write(&mut *caller, b_off + item.len(), &[0u8]).is_err() {
            return EFAULT;
        }
        p_off += 4;
        b_off += item.len() + 1;
    }
    ESUCCESS
}

fn write_filestat(
    caller: &mut Caller<'_, StoreState>,
    memory: &Memory,
    stat_ptr: i32,
    ino: u64,
    filetype: u8,
    size: u64,
) -> i32 {
    let Ok(start) = usize::try_from(stat_ptr) else {
        return EFAULT;
    };
    let mut buf = [0u8; 64];
    buf[8..16].copy_from_slice(&ino.to_le_bytes());
    buf[16] = filetype;
    buf[24..32].copy_from_slice(&1u64.to_le_bytes());
    buf[32..40].copy_from_slice(&size.to_le_bytes());
    if memory.write(caller, start, &buf).is_err() {
        return EFAULT;
    }
    ESUCCESS
}

fn guest_memory(caller: &mut Caller<'_, StoreState>) -> Option<Memory> {
    match caller.get_export("memory") {
        Some(wasmtime::Extern::Memory(mem)) => Some(mem),
        _ => None,
    }
}

fn write_u32(
    caller: &mut Caller<'_, StoreState>,
    memory: &Memory,
    ptr: i32,
    val: u32,
) -> Result<(), ()> {
    let start = usize::try_from(ptr).map_err(|_| ())?;
    memory
        .write(caller, start, &val.to_le_bytes())
        .map_err(|_| ())
}

fn write_u64(
    caller: &mut Caller<'_, StoreState>,
    memory: &Memory,
    ptr: i32,
    val: u64,
) -> Result<(), ()> {
    let start = usize::try_from(ptr).map_err(|_| ())?;
    memory
        .write(caller, start, &val.to_le_bytes())
        .map_err(|_| ())
}
