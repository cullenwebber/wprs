//! `WP_Filesystem_Direct` (pinned `wp-admin/includes/class-wp-filesystem-direct.php`) and the two
//! permission helpers of `WP_Filesystem_Base` it relies on (`gethchmod`, `getnumchmodfromh`).
//!
//! Owner and group names come from the platform's `stat` tool because the port has no `unsafe`
//! access to `getpwuid`; `chown`/`chgrp` call the platform tools for the same reason.

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use wprs_php::{Key, PhpArray, Value};

/// `FS_CHMOD_FILE` and `FS_CHMOD_DIR`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FsDirect {
    pub chmod_file: i64,
    pub chmod_dir: i64,
}

fn path_of(bytes: &[u8]) -> Option<&Path> {
    wprs_php::path_from_bytes(bytes)
}

fn b(v: &Value) -> Vec<u8> {
    v.to_string_bytes()
}

fn boolean(v: bool) -> Value {
    Value::Bool(v)
}

fn put(array: &mut PhpArray, key: &str, value: Value) {
    array.insert(Key::from_bytes(key.as_bytes().to_vec()), value);
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn tool(args: &[&str]) -> Option<String> {
    let out = Command::new(args[0]).args(&args[1..]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
}

/// `stat` format of the owner (`u`) or group (`g`) name; `None` when the id has no name.
#[cfg(unix)]
fn stat_name(path: &[u8], group: bool) -> Option<String> {
    let path = path_of(path)?;
    let path = path.to_string_lossy();
    let name = if cfg!(target_os = "macos") {
        tool(&["stat", "-f", if group { "%Sg" } else { "%Su" }, "--", &path])
    } else {
        tool(&["stat", "-c", if group { "%G" } else { "%U" }, "--", &path])
    }?;
    if name.is_empty() || name == "UNKNOWN" || name.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(name)
}

/// Seconds since the epoch of a system time.
fn secs(time: std::io::Result<SystemTime>) -> Option<i64> {
    let time = time.ok()?;
    Some(match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    })
}

/// `gmdate( 'M j', $t )` and `gmdate( 'h:i:s', $t )`.
fn gmdate_parts(t: i64) -> (String, String) {
    let days = t.div_euclid(86_400);
    let rem = t.rem_euclid(86_400);
    // Civil date from days since 1970-01-01.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let _ = (era, yoe);
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let hour = rem / 3600;
    let h12 = if hour % 12 == 0 { 12 } else { hour % 12 };
    (
        format!("{} {}", months[(month - 1) as usize], day),
        format!("{:02}:{:02}:{:02}", h12, (rem / 60) % 60, rem % 60),
    )
}

#[cfg(unix)]
fn access(path: &[u8], flag: &str) -> bool {
    let Some(path) = path_of(path) else {
        return false;
    };
    !path.as_os_str().is_empty()
        && Command::new("test")
            .arg(flag)
            .arg(path)
            .status()
            .is_ok_and(|s| s.success())
}

#[cfg(not(unix))]
fn is_readable_path(path: &[u8]) -> bool {
    let Some(path) = path_of(path) else {
        return false;
    };
    if path.as_os_str().is_empty() {
        return false;
    }
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if meta.is_dir() {
        fs::read_dir(path).is_ok()
    } else {
        fs::File::open(path).is_ok()
    }
}

#[cfg(not(unix))]
fn is_writable_path(path: &[u8]) -> bool {
    let Some(p) = path_of(path) else {
        return false;
    };
    if p.as_os_str().is_empty() || fs::metadata(p).is_err() {
        return false;
    }
    wprs_php::functions_php::win_is_writable(path)
}

fn basename(path: &[u8]) -> Vec<u8> {
    let trimmed = path.strip_suffix(b"/").unwrap_or(path);
    let trimmed = if trimmed.is_empty() && !path.is_empty() {
        b"/".as_slice()
    } else {
        trimmed
    };
    match trimmed.iter().rposition(|c| *c == b'/') {
        Some(at) if trimmed.len() > 1 => trimmed[at + 1..].to_vec(),
        _ => trimmed.to_vec(),
    }
}

fn dirname(path: &[u8]) -> Vec<u8> {
    let trimmed: &[u8] = {
        let mut end = path.len();
        while end > 1 && path[end - 1] == b'/' {
            end -= 1;
        }
        &path[..end]
    };
    match trimmed.iter().rposition(|c| *c == b'/') {
        Some(0) => b"/".to_vec(),
        Some(at) => {
            let mut end = at;
            while end > 1 && trimmed[end - 1] == b'/' {
                end -= 1;
            }
            trimmed[..end].to_vec()
        }
        None => b".".to_vec(),
    }
}

/// `WP_Filesystem_Base::gethchmod()` over an already read `getchmod()` octal string.
pub(crate) fn gethchmod_from(chmod_octal: &str) -> String {
    let perms = i64::from_str_radix(chmod_octal, 8).unwrap_or(0);
    let mut info = String::from(if perms & 0xC000 == 0xC000 {
        "s"
    } else if perms & 0xA000 == 0xA000 {
        "l"
    } else if perms & 0x8000 == 0x8000 {
        "-"
    } else if perms & 0x6000 == 0x6000 {
        "b"
    } else if perms & 0x4000 == 0x4000 {
        "d"
    } else if perms & 0x2000 == 0x2000 {
        "c"
    } else if perms & 0x1000 == 0x1000 {
        "p"
    } else {
        "u"
    });
    let bit = |mask: i64, yes: &'static str| if perms & mask != 0 { yes } else { "-" };
    let special = |exec: i64, set: i64, with: &str, without: &str, lone: &str| {
        if perms & exec != 0 {
            if perms & set != 0 { with } else { "x" }
        } else if perms & set != 0 {
            without
        } else {
            lone
        }
        .to_owned()
    };
    info.push_str(bit(0x0100, "r"));
    info.push_str(bit(0x0080, "w"));
    info.push_str(&special(0x0040, 0x0800, "s", "S", "-"));
    info.push_str(bit(0x0020, "r"));
    info.push_str(bit(0x0010, "w"));
    info.push_str(&special(0x0008, 0x0400, "s", "S", "-"));
    info.push_str(bit(0x0004, "r"));
    info.push_str(bit(0x0002, "w"));
    info.push_str(&special(0x0001, 0x0200, "t", "T", "-"));
    info
}

/// `WP_Filesystem_Base::getnumchmodfromh( $mode )`.
pub(crate) fn getnumchmodfromh(mode: &[u8]) -> String {
    let mut real: Vec<u8> = mode
        .iter()
        .copied()
        .filter(|c| matches!(c, b'w' | b'r' | b'x' | b'-'))
        .collect();
    while real.len() < 10 {
        real.insert(0, b'-');
    }
    let digit = |c: u8| match c {
        b'-' => 0u32,
        b'r' => 4,
        b'w' => 2,
        _ => 1,
    };
    let first = match real[0] {
        b'-' => '0',
        b'r' => '4',
        b'w' => '2',
        _ => '1',
    };
    let group = |from: usize| -> u32 { (from..from + 3).map(|i| digit(real[i])).sum() };
    format!("{first}{}{}{}", group(1), group(4), group(7))
}

impl FsDirect {
    pub(crate) fn get_contents(&self, file: &[u8]) -> Value {
        match path_of(file).and_then(|p| fs::read(p).ok()) {
            Some(bytes) => Value::String(bytes),
            None => Value::Bool(false),
        }
    }

    pub(crate) fn get_contents_array(&self, file: &[u8]) -> Value {
        let Some(bytes) = path_of(file).and_then(|p| fs::read(p).ok()) else {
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

    pub(crate) fn put_contents(&self, file: &[u8], contents: &[u8], mode: &Value) -> Value {
        let Some(path) = path_of(file) else {
            return Value::Bool(false);
        };
        if fs::write(path, contents).is_err() {
            return Value::Bool(false);
        }
        self.chmod(file, mode, false);
        Value::Bool(true)
    }

    pub(crate) fn cwd(&self) -> Value {
        match std::env::current_dir() {
            Ok(dir) => Value::String(wprs_php::os_str_to_bytes(dir.as_os_str())),
            Err(_) => Value::Bool(false),
        }
    }

    pub(crate) fn chdir(&self, dir: &[u8]) -> Value {
        boolean(path_of(dir).is_some_and(|p| std::env::set_current_dir(p).is_ok()))
    }

    pub(crate) fn chgrp(&self, file: &[u8], group: &[u8], recursive: bool) -> Value {
        self.own(file, group, recursive, true)
    }

    pub(crate) fn chown(&self, file: &[u8], owner: &[u8], recursive: bool) -> Value {
        self.own(file, owner, recursive, false)
    }

    fn own(&self, file: &[u8], who: &[u8], recursive: bool, group: bool) -> Value {
        if !self.exists(file) {
            return Value::Bool(false);
        }
        let run = |path: &[u8]| {
            let who = String::from_utf8_lossy(who).into_owned();
            if who.starts_with('-') || who.contains('\0') {
                return false;
            }
            let spec = if group { format!(":{who}") } else { who };
            let Some(path) = path_of(path) else {
                return false;
            };
            Command::new("chown")
                .arg("--")
                .arg(spec)
                .arg(path)
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if !recursive || !self.is_dir(file) {
            return boolean(run(file));
        }
        let Value::Array(list) = self.dirlist(file, true, false) else {
            return Value::Bool(false);
        };
        let mut base = if group {
            wprs_formatting::strings::trailingslashit(file)
        } else {
            file.to_vec()
        };
        if !group {
            base.push(b'/');
        }
        for (name, _) in list.iter() {
            let mut child = base.clone();
            child.extend_from_slice(&match name {
                Key::Int(i) => i.to_string().into_bytes(),
                Key::String(s) => s.clone(),
            });
            self.own(&child, who, recursive, group);
        }
        Value::Bool(true)
    }

    pub(crate) fn chmod(&self, file: &[u8], mode: &Value, recursive: bool) -> Value {
        let mut mode_value = mode.to_int();
        if !mode.to_bool() {
            if self.is_file(file) {
                mode_value = self.chmod_file;
            } else if self.is_dir(file) {
                mode_value = self.chmod_dir;
            } else {
                return Value::Bool(false);
            }
        }
        if !recursive || !self.is_dir(file) {
            let Some(path) = path_of(file) else {
                return Value::Bool(false);
            };
            let Ok(meta) = fs::metadata(path) else {
                return Value::Bool(false);
            };
            #[cfg(unix)]
            {
                if i64::from(meta.mode()) & 0o777 == mode_value {
                    return Value::Bool(true);
                }
                return boolean(
                    fs::set_permissions(path, fs::Permissions::from_mode(mode_value as u32))
                        .is_ok(),
                );
            }
            #[cfg(not(unix))]
            {
                let mut perms = meta.permissions();
                let readonly = (mode_value & 0o222) == 0;
                if perms.readonly() == readonly {
                    return Value::Bool(true);
                }
                perms.set_readonly(readonly);
                return boolean(fs::set_permissions(path, perms).is_ok());
            }
        }
        let base = wprs_formatting::strings::trailingslashit(file);
        if let Value::Array(list) = self.dirlist(&base, true, false) {
            for (name, _) in list.iter() {
                let mut child = base.clone();
                child.extend_from_slice(&match name {
                    Key::Int(i) => i.to_string().into_bytes(),
                    Key::String(s) => s.clone(),
                });
                self.chmod(&child, &Value::Int(mode_value), recursive);
            }
        }
        Value::Bool(true)
    }

    pub(crate) fn owner(&self, file: &[u8]) -> Value {
        #[cfg(unix)]
        {
            match path_of(file).and_then(|p| fs::metadata(p).ok()) {
                Some(meta) if meta.uid() != 0 => match stat_name(file, false) {
                    Some(name) => text(&name),
                    None => Value::Bool(false),
                },
                _ => Value::Bool(false),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = file;
            Value::Bool(false)
        }
    }

    pub(crate) fn group(&self, file: &[u8]) -> Value {
        #[cfg(unix)]
        {
            match path_of(file).and_then(|p| fs::metadata(p).ok()) {
                Some(meta) if meta.gid() != 0 => match stat_name(file, true) {
                    Some(name) => text(&name),
                    None => Value::Bool(false),
                },
                _ => Value::Bool(false),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = file;
            Value::Bool(false)
        }
    }

    pub(crate) fn getchmod(&self, file: &[u8]) -> String {
        match path_of(file).and_then(|p| fs::metadata(p).ok()) {
            Some(meta) => {
                #[cfg(unix)]
                {
                    let octal = format!("{:o}", meta.mode());
                    octal[octal.len().saturating_sub(3)..].to_owned()
                }
                #[cfg(not(unix))]
                {
                    let mode = if meta.is_dir() {
                        if meta.permissions().readonly() {
                            "555"
                        } else {
                            "777"
                        }
                    } else if meta.permissions().readonly() {
                        "444"
                    } else {
                        "666"
                    };
                    mode.to_owned()
                }
            }
            None => "0".to_owned(),
        }
    }

    pub(crate) fn copy(
        &self,
        source: &[u8],
        destination: &[u8],
        overwrite: bool,
        mode: &Value,
    ) -> Value {
        if !overwrite && self.exists(destination) {
            return Value::Bool(false);
        }
        let result = path_of(source)
            .zip(path_of(destination))
            .is_some_and(|(src, dst)| {
                fs::read(src)
                    .and_then(|bytes| fs::write(dst, bytes))
                    .is_ok()
            });
        if mode.to_bool() {
            self.chmod(destination, mode, false);
        }
        boolean(result)
    }

    pub(crate) fn move_path(&self, source: &[u8], destination: &[u8], overwrite: bool) -> Value {
        if !overwrite && self.exists(destination) {
            return Value::Bool(false);
        }
        if overwrite
            && self.exists(destination)
            && !self
                .delete(destination, true, &Value::Bool(false))
                .to_bool()
        {
            return Value::Bool(false);
        }
        if path_of(source)
            .zip(path_of(destination))
            .is_some_and(|(src, dst)| fs::rename(src, dst).is_ok())
        {
            return Value::Bool(true);
        }
        if self.is_file(source)
            && self
                .copy(source, destination, overwrite, &Value::Bool(false))
                .to_bool()
            && self.exists(destination)
        {
            self.delete(source, false, &Value::Bool(false));
            return Value::Bool(true);
        }
        Value::Bool(false)
    }

    pub(crate) fn delete(&self, file: &[u8], recursive: bool, kind: &Value) -> Value {
        if file.is_empty() || file == b"0" {
            return Value::Bool(false);
        }
        let file: Vec<u8> = file
            .iter()
            .map(|c| if *c == b'\\' { b'/' } else { *c })
            .collect();
        if kind == &text("f") || self.is_file(&file) {
            return boolean(path_of(&file).is_some_and(|p| fs::remove_file(p).is_ok()));
        }
        if !recursive && self.is_dir(&file) {
            return boolean(path_of(&file).is_some_and(|p| fs::remove_dir(p).is_ok()));
        }
        let base = wprs_formatting::strings::trailingslashit(&file);
        let mut ok = true;
        if let Value::Array(list) = self.dirlist(&base, true, false) {
            for (name, info) in list.iter() {
                let mut child = base.clone();
                child.extend_from_slice(&match name {
                    Key::Int(i) => i.to_string().into_bytes(),
                    Key::String(s) => s.clone(),
                });
                let kind = match info {
                    Value::Array(a) => a.get_bytes(b"type").cloned().unwrap_or(Value::Null),
                    _ => Value::Null,
                };
                if !self.delete(&child, recursive, &kind).to_bool() {
                    ok = false;
                }
            }
        }
        if let Some(base_path) = path_of(&base)
            && base_path.exists()
            && fs::remove_dir(base_path).is_err()
        {
            ok = false;
        }
        Value::Bool(ok)
    }

    pub(crate) fn exists(&self, path: &[u8]) -> bool {
        !path.is_empty() && path_of(path).is_some_and(Path::exists)
    }

    pub(crate) fn is_file(&self, file: &[u8]) -> bool {
        !file.is_empty() && path_of(file).is_some_and(Path::is_file)
    }

    pub(crate) fn is_dir(&self, path: &[u8]) -> bool {
        !path.is_empty() && path_of(path).is_some_and(Path::is_dir)
    }

    pub(crate) fn is_readable(&self, file: &[u8]) -> bool {
        #[cfg(unix)]
        {
            access(file, "-r")
        }
        #[cfg(not(unix))]
        {
            is_readable_path(file)
        }
    }

    pub(crate) fn is_writable(&self, path: &[u8]) -> bool {
        #[cfg(unix)]
        {
            access(path, "-w")
        }
        #[cfg(not(unix))]
        {
            is_writable_path(path)
        }
    }

    pub(crate) fn atime(&self, file: &[u8]) -> Value {
        match path_of(file)
            .and_then(|p| fs::metadata(p).ok())
            .and_then(|m| secs(m.accessed()))
        {
            Some(t) => Value::Int(t),
            None => Value::Bool(false),
        }
    }

    pub(crate) fn mtime(&self, file: &[u8]) -> Value {
        match path_of(file)
            .and_then(|p| fs::metadata(p).ok())
            .and_then(|m| secs(m.modified()))
        {
            Some(t) => Value::Int(t),
            None => Value::Bool(false),
        }
    }

    pub(crate) fn size(&self, file: &[u8]) -> Value {
        match path_of(file).and_then(|p| fs::metadata(p).ok()) {
            Some(meta) => Value::Int(meta.len() as i64),
            None => Value::Bool(false),
        }
    }

    pub(crate) fn touch(&self, file: &[u8], time: &Value, atime: &Value, now: i64) -> Value {
        let Some(path) = path_of(file) else {
            return Value::Bool(false);
        };
        let time = if time == &Value::Int(0) {
            now
        } else {
            time.to_int()
        };
        let atime = if atime == &Value::Int(0) {
            now
        } else {
            atime.to_int()
        };
        let at = |t: i64| UNIX_EPOCH + Duration::from_secs(t.max(0) as u64);
        let opened = if self.is_dir(file) {
            fs::File::open(path)
        } else {
            fs::OpenOptions::new().create(true).append(true).open(path)
        };
        let Ok(handle) = opened else {
            return Value::Bool(false);
        };
        let times = fs::FileTimes::new()
            .set_accessed(at(atime))
            .set_modified(at(time));
        boolean(handle.set_times(times).is_ok())
    }

    pub(crate) fn mkdir(&self, path: &[u8], chmod: &Value, chown: &Value, chgrp: &Value) -> Value {
        let path = wprs_formatting::strings::untrailingslashit(path);
        if path.is_empty() || path == b"0" {
            return Value::Bool(false);
        }
        let chmod = if chmod.to_bool() {
            chmod.clone()
        } else {
            Value::Int(self.chmod_dir)
        };
        if path_of(&path).is_none_or(|p| fs::create_dir(p).is_err()) {
            return Value::Bool(false);
        }
        self.chmod(&path, &chmod, false);
        if chown.to_bool() {
            self.chown(&path, &b(chown), false);
        }
        if chgrp.to_bool() {
            self.chgrp(&path, &b(chgrp), false);
        }
        Value::Bool(true)
    }

    pub(crate) fn rmdir(&self, path: &[u8], recursive: bool) -> Value {
        self.delete(path, recursive, &Value::Bool(false))
    }

    pub(crate) fn dirlist(&self, path: &[u8], include_hidden: bool, recursive: bool) -> Value {
        let (limit_file, path) = if self.is_file(path) {
            (Some(basename(path)), dirname(path))
        } else {
            (None, path.to_vec())
        };
        if !self.is_dir(&path) || !self.is_readable(&path) {
            return Value::Bool(false);
        }
        let Some(entries) = path_of(&path).and_then(|p| fs::read_dir(p).ok()) else {
            return Value::Bool(false);
        };
        let base = wprs_formatting::strings::trailingslashit(&path);
        let mut out = PhpArray::new();
        for entry in entries.flatten() {
            let name = wprs_php::os_str_to_bytes(&entry.file_name());
            if !include_hidden && name.first() == Some(&b'.') {
                continue;
            }
            if limit_file.as_ref().is_some_and(|l| *l != name) {
                continue;
            }
            let mut full = base.clone();
            full.extend_from_slice(&name);
            let perms = gethchmod_from(&self.getchmod(&full));
            let mut row = PhpArray::new();
            put(&mut row, "name", Value::String(name.clone()));
            put(
                &mut row,
                "permsn",
                text(&getnumchmodfromh(perms.as_bytes())),
            );
            put(&mut row, "perms", text(&perms));
            put(&mut row, "number", Value::Bool(false));
            put(&mut row, "owner", self.owner(&full));
            put(&mut row, "group", self.group(&full));
            put(&mut row, "size", self.size(&full));
            let mtime = self.mtime(&full);
            put(&mut row, "lastmodunix", mtime.clone());
            match mtime {
                Value::Int(t) => {
                    let (date, time) = gmdate_parts(t);
                    put(&mut row, "lastmod", text(&date));
                    put(&mut row, "time", text(&time));
                }
                _ => {
                    put(&mut row, "lastmod", Value::Bool(false));
                    put(&mut row, "time", Value::Bool(false));
                }
            }
            let is_dir = self.is_dir(&full);
            put(&mut row, "type", text(if is_dir { "d" } else { "f" }));
            if is_dir {
                put(
                    &mut row,
                    "files",
                    if recursive {
                        self.dirlist(&full, include_hidden, recursive)
                    } else {
                        Value::Array(PhpArray::new())
                    },
                );
            }
            // `perms` precedes `permsn` in the pinned structure.
            let ordered = reorder(row);
            out.insert(Key::from_bytes(name), Value::Array(ordered));
        }
        Value::Array(out)
    }
}

/// Puts the dirlist row keys in the order of the pinned source.
fn reorder(row: PhpArray) -> PhpArray {
    let mut out = PhpArray::new();
    for key in [
        "name",
        "perms",
        "permsn",
        "number",
        "owner",
        "group",
        "size",
        "lastmodunix",
        "lastmod",
        "time",
        "type",
        "files",
    ] {
        if let Some(v) = row.get_bytes(key.as_bytes()) {
            put(&mut out, key, v.clone());
        }
    }
    out
}

/// `WP_Filesystem_Base` as a transport with an arbitrary `$method` over the direct operations:
/// the folder search of `find_folder()` / `search_for_folder()` and the `wp_*_dir()` helpers. The
/// `FTP_*` constants are not defined, so the FTP branch of `find_folder()` falls through.
#[derive(Debug, Clone)]
pub(crate) struct FsBase {
    pub fs: FsDirect,
    pub method: String,
    pub abspath: Vec<u8>,
    pub content_dir: Vec<u8>,
    pub plugin_dir: Vec<u8>,
    pub lang_dir: Vec<u8>,
    cache: std::collections::HashMap<Vec<u8>, Vec<u8>>,
}

fn path_join(base: &[u8], path: &[u8]) -> Vec<u8> {
    if path.first() == Some(&b'/') || path.first() == Some(&b'\\') {
        return path.to_vec();
    }
    let mut out = base.to_vec();
    while out.last() == Some(&b'/') {
        out.pop();
    }
    out.push(b'/');
    let trimmed: &[u8] = {
        let at = path.iter().position(|c| *c != b'/').unwrap_or(path.len());
        &path[at..]
    };
    out.extend_from_slice(trimmed);
    out
}

impl FsBase {
    pub(crate) fn new(
        fs: FsDirect,
        method: &str,
        abspath: &[u8],
        content_dir: &[u8],
        plugin_dir: &[u8],
        lang_dir: &[u8],
    ) -> Self {
        Self {
            fs,
            method: method.to_owned(),
            abspath: abspath.to_vec(),
            content_dir: content_dir.to_vec(),
            plugin_dir: plugin_dir.to_vec(),
            lang_dir: lang_dir.to_vec(),
            cache: std::collections::HashMap::new(),
        }
    }

    pub(crate) fn abspath(&mut self) -> Value {
        let abspath = self.abspath.clone();
        let folder = self.find_folder(&abspath);
        if !folder.to_bool() && self.fs.is_dir(b"/wp-includes") {
            return text("/");
        }
        folder
    }

    pub(crate) fn wp_content_dir(&mut self) -> Value {
        let dir = self.content_dir.clone();
        self.find_folder(&dir)
    }

    pub(crate) fn wp_plugins_dir(&mut self) -> Value {
        let dir = self.plugin_dir.clone();
        self.find_folder(&dir)
    }

    pub(crate) fn wp_lang_dir(&mut self) -> Value {
        let dir = self.lang_dir.clone();
        self.find_folder(&dir)
    }

    pub(crate) fn wp_themes_dir(&mut self, theme_root: Option<&[u8]>) -> Value {
        let root = match theme_root {
            Some(r) if !r.is_empty() && r != b"/themes" && self.fs.is_dir(r) => r.to_vec(),
            Some(r) if !r.is_empty() => {
                let mut combined = self.content_dir.clone();
                if !r.starts_with(b"/") {
                    combined.push(b'/');
                }
                combined.extend_from_slice(r);
                combined
            }
            _ => {
                let mut combined = self.content_dir.clone();
                combined.extend_from_slice(b"/themes");
                combined
            }
        };
        self.find_folder(&root)
    }

    pub(crate) fn find_base_dir(&mut self, _base: &[u8], _verbose: bool) -> Value {
        self.abspath()
    }

    pub(crate) fn get_base_dir(&mut self, _base: &[u8], _verbose: bool) -> Value {
        self.abspath()
    }

    pub(crate) fn find_folder(&mut self, folder: &[u8]) -> Value {
        if let Some(hit) = self.cache.get(folder) {
            return Value::String(hit.clone());
        }
        let slashed = |bytes: &[u8]| -> Vec<u8> {
            bytes
                .iter()
                .map(|c| if *c == b'\\' { b'/' } else { *c })
                .collect()
        };
        if !self.method.to_ascii_lowercase().contains("ftp") && self.method == "direct" {
            return Value::String(wprs_formatting::strings::trailingslashit(&slashed(folder)));
        }
        // Strip a Windows drive letter, then sanitise backslashes.
        let mut folder = folder.to_vec();
        if folder.len() >= 2 && folder[0].is_ascii_alphabetic() && folder[1] == b':' {
            folder.drain(..2);
        }
        let folder = slashed(&folder);
        if let Some(hit) = self.cache.get(&folder) {
            return Value::String(hit.clone());
        }
        if self.fs.exists(&folder) {
            let folder = wprs_formatting::strings::trailingslashit(&folder);
            self.cache.insert(folder.clone(), folder.clone());
            return Value::String(folder);
        }
        let found = self.search_for_folder(&folder, b".", false);
        if let Value::String(path) = &found
            && !path.is_empty()
            && path != b"0"
        {
            self.cache.insert(folder, path.clone());
        }
        found
    }

    pub(crate) fn search_for_folder(&mut self, folder: &[u8], base: &[u8], looped: bool) -> Value {
        let base = if base.is_empty() || base == b"." {
            match self.fs.cwd() {
                Value::String(cwd) => wprs_formatting::strings::trailingslashit(&cwd),
                _ => b"/".to_vec(),
            }
        } else {
            base.to_vec()
        };
        let folder = wprs_formatting::strings::untrailingslashit(folder);
        let parts: Vec<&[u8]> = folder.split(|c| *c == b'/').collect();
        let last_index = parts.len() - 1;
        let last_path = parts[last_index];
        let files = self.fs.dirlist(&base, true, false);
        let has = |name: &[u8]| match &files {
            Value::Array(a) => a.get(&Key::from_bytes(name.to_vec())).is_some(),
            _ => false,
        };
        for (index, key) in parts.iter().enumerate() {
            if index == last_index {
                continue;
            }
            if has(key) {
                let newdir = wprs_formatting::strings::trailingslashit(&path_join(&base, key));
                let newfolder = parts[index + 1..].join(&b'/');
                let found = self.search_for_folder(&newfolder, &newdir, looped);
                if found.to_bool() {
                    return found;
                }
            }
        }
        if has(last_path) {
            let mut full = base.clone();
            full.extend_from_slice(last_path);
            return Value::String(wprs_formatting::strings::trailingslashit(&full));
        }
        if looped || base == b"/" {
            return Value::Bool(false);
        }
        self.search_for_folder(&folder, b"/", true)
    }
}

/// `WP_Filesystem_Base::is_binary( $text )`.
pub(crate) fn is_binary(text: &[u8]) -> bool {
    text.iter().any(|c| !(0x20..=0x7E).contains(c))
}

/// The abstract operations `WP_Filesystem_Base` defines (every one returns `false`, `getchmod()`
/// returns `'777'` and `connect()` returns `true`).
pub(crate) fn base_stub(method: &str) -> Value {
    match method {
        "connect" => Value::Bool(true),
        "getchmod" => text("777"),
        _ => Value::Bool(false),
    }
}

/// Runs a differential script on a fresh temporary directory: `<T>`, `<USER>` and `<GROUP>` in the
/// string arguments are substituted, every result has the directory path turned back into `<T>`, the
/// working directory is restored and the directory removed. `run( method, args )` executes a step.
pub(crate) fn run_script(
    steps: &Value,
    run: &mut dyn FnMut(&str, &[Value]) -> Value,
) -> std::io::Result<Value> {
    fn walk(v: &Value, f: &dyn Fn(&[u8]) -> Vec<u8>) -> Value {
        match v {
            Value::String(s) => Value::String(f(s)),
            Value::Array(a) => {
                let mut out = PhpArray::new();
                for (k, item) in a.iter() {
                    let key = match k {
                        Key::String(s) => Key::from_bytes(f(s)),
                        other => other.clone(),
                    };
                    out.insert(key, walk(item, f));
                }
                Value::Array(out)
            }
            Value::Object { class, properties } => {
                let mut out = PhpArray::new();
                for (k, item) in properties.iter() {
                    let key = match k {
                        Key::String(s) => Key::from_bytes(f(s)),
                        other => other.clone(),
                    };
                    out.insert(key, walk(item, f));
                }
                Value::Object {
                    class: class.clone(),
                    properties: out,
                }
            }
            other => other.clone(),
        }
    }
    let name = |flag: &str| tool(&["id", flag]).unwrap_or_default();
    let (user, group) = (name("-un"), name("-gn"));
    let tmp = std::env::temp_dir().join(format!("wprs-fsd-rs-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    let canonical = fs::canonicalize(&tmp).unwrap_or_else(|_| tmp.clone());
    let tmp_text = tmp.to_string_lossy().into_owned();
    let canonical_text = canonical.to_string_lossy().into_owned();
    let old_cwd = std::env::current_dir().ok();
    let mut results = PhpArray::new();
    if let Value::Array(list) = steps {
        for (i, (_, step)) in list.iter().enumerate() {
            let Value::Array(step) = step else { continue };
            let items: Vec<Value> = step
                .iter()
                .map(|(_, v)| {
                    walk(v, &|s: &[u8]| {
                        String::from_utf8_lossy(s)
                            .replace("<T>", &tmp_text)
                            .replace("<USER>", &user)
                            .replace("<GROUP>", &group)
                            .into_bytes()
                    })
                })
                .collect();
            let method = items
                .first()
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            let result = run(&method, items.get(1..).unwrap_or(&[]));
            let result = walk(&result, &|s: &[u8]| {
                String::from_utf8_lossy(s)
                    .replace(&canonical_text, "<T>")
                    .replace(&tmp_text, "<T>")
                    .into_bytes()
            });
            results.insert(Key::Int(i as i64), result);
        }
    }
    if let Some(dir) = old_cwd {
        let _ = std::env::set_current_dir(dir);
    }
    let _ = fs::remove_dir_all(&tmp);
    Ok(Value::Array(results))
}

/// Runs one `[ method, args... ]` step of a differential script; `now` is `time()`.
pub(crate) fn call(fs_direct: &FsDirect, method: &str, args: &[Value], now: i64) -> Value {
    let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Null);
    let bytes = |i: usize| b(&arg(i));
    let flag = |i: usize| arg(i).to_bool();
    let default = |i: usize, fallback: Value| args.get(i).cloned().unwrap_or(fallback);
    match method {
        "get_contents" => fs_direct.get_contents(&bytes(0)),
        "get_contents_array" => fs_direct.get_contents_array(&bytes(0)),
        "put_contents" => {
            fs_direct.put_contents(&bytes(0), &bytes(1), &default(2, Value::Bool(false)))
        }
        "cwd" => fs_direct.cwd(),
        "chdir" => fs_direct.chdir(&bytes(0)),
        "chgrp" => fs_direct.chgrp(&bytes(0), &bytes(1), flag(2)),
        "chown" => fs_direct.chown(&bytes(0), &bytes(1), flag(2)),
        "chmod" => fs_direct.chmod(&bytes(0), &default(1, Value::Bool(false)), flag(2)),
        "owner" => fs_direct.owner(&bytes(0)),
        "group" => fs_direct.group(&bytes(0)),
        "getchmod" => text(&fs_direct.getchmod(&bytes(0))),
        "gethchmod" => text(&gethchmod_from(&fs_direct.getchmod(&bytes(0)))),
        "getnumchmodfromh" => text(&getnumchmodfromh(&bytes(0))),
        "copy" => fs_direct.copy(
            &bytes(0),
            &bytes(1),
            flag(2),
            &default(3, Value::Bool(false)),
        ),
        "move" => fs_direct.move_path(&bytes(0), &bytes(1), flag(2)),
        "delete" => fs_direct.delete(&bytes(0), flag(1), &default(2, Value::Bool(false))),
        "exists" => boolean(fs_direct.exists(&bytes(0))),
        "is_file" => boolean(fs_direct.is_file(&bytes(0))),
        "is_dir" => boolean(fs_direct.is_dir(&bytes(0))),
        "is_readable" => boolean(fs_direct.is_readable(&bytes(0))),
        "is_writable" => boolean(fs_direct.is_writable(&bytes(0))),
        "atime" => fs_direct.atime(&bytes(0)),
        "mtime" => fs_direct.mtime(&bytes(0)),
        "size" => fs_direct.size(&bytes(0)),
        "touch" => fs_direct.touch(
            &bytes(0),
            &default(1, Value::Int(0)),
            &default(2, Value::Int(0)),
            now,
        ),
        "mkdir" => fs_direct.mkdir(
            &bytes(0),
            &default(1, Value::Bool(false)),
            &default(2, Value::Bool(false)),
            &default(3, Value::Bool(false)),
        ),
        "rmdir" => fs_direct.rmdir(&bytes(0), flag(1)),
        "dirlist" => fs_direct.dirlist(&bytes(0), default(1, Value::Bool(true)).to_bool(), flag(2)),
        _ => Value::String(format!("unknown method {method}").into_bytes()),
    }
}

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn wp_error(code: &str, message: &str, data: Option<Value>) -> Value {
    let mut errors = PhpArray::new();
    let mut msgs = PhpArray::new();
    msgs.insert(Key::Int(0), text(message));
    errors.insert(key(code), Value::Array(msgs));
    let mut error_data = PhpArray::new();
    if let Some(d) = data {
        error_data.insert(key(code), d);
    }
    let mut props = PhpArray::new();
    props.insert(key("errors"), Value::Array(errors));
    props.insert(key("error_data"), Value::Array(error_data));
    Value::Object {
        class: "WP_Error".into(),
        properties: props,
    }
}

/// `wp_opcache_invalidate( $filepath, $force = false )` (`wp-admin/includes/file.php`).
pub(crate) fn wp_opcache_invalidate<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    filepath: &[u8],
    _force: bool,
) -> bool {
    if filepath.len() < 4 || !filepath[filepath.len() - 4..].eq_ignore_ascii_case(b".php") {
        return false;
    }
    let _will = wprs_hooks::apply_filters(
        ctx,
        "wp_opcache_invalidate_file",
        Value::Bool(true),
        &[Value::String(filepath.to_vec())],
    )
    .to_bool();
    // PHP CLI has opcache.enable_cli=0, so opcache_invalidate() returns false.
    false
}

/// `wp_opcache_invalidate_directory( $dir )` (`wp-admin/includes/file.php`).
pub(crate) fn wp_opcache_invalidate_directory<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    fs: &FsDirect,
    dir: &[u8],
) {
    if String::from_utf8_lossy(dir).trim().is_empty() {
        return;
    }
    let dirlist = fs.dirlist(dir, false, true);
    let Value::Array(entries) = dirlist else {
        return;
    };
    if entries.is_empty() {
        return;
    }
    fn walk_invalidate<C: wprs_hooks::HookContext>(ctx: &mut C, entries: &PhpArray, path: &[u8]) {
        let base = wprs_formatting::strings::trailingslashit(path);
        for (name_key, details) in entries.iter() {
            let name = match name_key {
                Key::String(s) => s.clone(),
                Key::Int(n) => n.to_string().into_bytes(),
            };
            let Value::Array(info) = details else {
                continue;
            };
            let kind = info
                .get(&key("type"))
                .map(Value::to_string_bytes)
                .unwrap_or_default();
            let mut full = base.clone();
            full.extend_from_slice(&name);
            if kind == b"f" {
                wp_opcache_invalidate(ctx, &full, true);
            } else if let Some(Value::Array(sub)) = info.get(&key("files"))
                && !sub.is_empty()
            {
                walk_invalidate(ctx, sub, &full);
            }
        }
    }
    walk_invalidate(ctx, &entries, dir);
}

/// `copy_dir( $from, $to, $skip_list = array() )` (`wp-admin/includes/file.php`).
pub(crate) fn copy_dir<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    fs: &FsDirect,
    from: &[u8],
    to: &[u8],
    skip_list: &[Vec<u8>],
) -> Value {
    let dirlist = fs.dirlist(from, true, false);
    let Value::Array(entries) = dirlist else {
        return wp_error(
            "dirlist_failed_copy_dir",
            "Directory listing failed.",
            Some(Value::String(basename(from).to_vec())),
        );
    };
    let from_slash = wprs_formatting::strings::trailingslashit(from);
    let to_slash = wprs_formatting::strings::trailingslashit(to);
    if !fs.exists(&to_slash)
        && !fs
            .mkdir(
                &to_slash,
                &Value::Bool(false),
                &Value::Bool(false),
                &Value::Bool(false),
            )
            .to_bool()
    {
        return wp_error(
            "mkdir_destination_failed_copy_dir",
            "Could not create the destination directory.",
            Some(Value::String(basename(&to_slash).to_vec())),
        );
    }
    for (name_key, fileinfo) in entries.iter() {
        let filename = match name_key {
            Key::String(s) => s.clone(),
            Key::Int(n) => n.to_string().into_bytes(),
        };
        if skip_list.iter().any(|s| s == &filename) {
            continue;
        }
        let Value::Array(info) = fileinfo else {
            continue;
        };
        let kind = info
            .get(&key("type"))
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        let mut src = from_slash.clone();
        src.extend_from_slice(&filename);
        let mut dst = to_slash.clone();
        dst.extend_from_slice(&filename);
        if kind == b"f" {
            let mode = Value::Int(fs.chmod_file);
            if !fs.copy(&src, &dst, true, &mode).to_bool() {
                fs.chmod(&dst, &mode, false);
                if !fs.copy(&src, &dst, true, &mode).to_bool() {
                    return wp_error(
                        "copy_failed_copy_dir",
                        "Could not copy file.",
                        Some(Value::String(dst)),
                    );
                }
            }
            wp_opcache_invalidate(ctx, &dst, false);
        } else if kind == b"d" {
            let dir_mode = Value::Int(fs.chmod_dir);
            if !fs.is_dir(&dst)
                && !fs
                    .mkdir(&dst, &dir_mode, &Value::Bool(false), &Value::Bool(false))
                    .to_bool()
            {
                return wp_error(
                    "mkdir_failed_copy_dir",
                    "Could not create directory.",
                    Some(Value::String(dst)),
                );
            }
            let mut prefix = filename.clone();
            prefix.push(b'/');
            let mut sub_skip = Vec::new();
            for item in skip_list {
                if item.starts_with(&prefix) {
                    sub_skip.push(item[prefix.len()..].to_vec());
                }
            }
            let res = copy_dir(ctx, fs, &src, &dst, &sub_skip);
            if matches!(res, Value::Object { ref class, .. } if class == "WP_Error") {
                return res;
            }
        }
    }
    Value::Bool(true)
}

/// `move_dir( $from, $to, $overwrite = false )` (`wp-admin/includes/file.php`).
pub(crate) fn move_dir<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    fs: &FsDirect,
    from: &[u8],
    to: &[u8],
    overwrite: bool,
) -> Value {
    let from_low = wprs_formatting::strings::trailingslashit(&from.to_ascii_lowercase());
    let to_low = wprs_formatting::strings::trailingslashit(&to.to_ascii_lowercase());
    if from_low == to_low {
        return wp_error(
            "source_destination_same_move_dir",
            "The source and destination are the same.",
            None,
        );
    }
    if fs.exists(to) {
        if !overwrite {
            return wp_error(
                "destination_already_exists_move_dir",
                "The destination folder already exists.",
                Some(Value::String(to.to_vec())),
            );
        } else if !fs.delete(to, true, &Value::Bool(false)).to_bool() {
            return wp_error(
                "destination_not_deleted_move_dir",
                "The destination directory already exists and could not be removed.",
                None,
            );
        }
    }
    if fs.move_path(from, to, false).to_bool() {
        wp_opcache_invalidate_directory(ctx, fs, to);
        return Value::Bool(true);
    }
    let dir_mode = Value::Int(fs.chmod_dir);
    if !fs.is_dir(to)
        && !fs
            .mkdir(to, &dir_mode, &Value::Bool(false), &Value::Bool(false))
            .to_bool()
    {
        return wp_error(
            "mkdir_failed_move_dir",
            "Could not create directory.",
            Some(Value::String(to.to_vec())),
        );
    }
    let res = copy_dir(ctx, fs, from, to, &[basename(to).to_vec()]);
    if matches!(res, Value::Bool(true)) {
        fs.delete(from, true, &Value::Bool(false));
    }
    res
}

/// `get_filesystem_method( $args = array(), $context = '', $allow_relaxed = false )`
/// (`wp-admin/includes/file.php`).
pub(crate) fn get_filesystem_method<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    args: &Value,
    context: &[u8],
    allow_relaxed: bool,
    default_context: &[u8],
) -> Value {
    let ctx_dir = if context.is_empty() {
        default_context
    } else {
        context
    };
    let ctx_slash = wprs_formatting::strings::trailingslashit(ctx_dir);
    let mut method: Value = Value::Bool(false);
    // Test writability by creating a temp file in context.
    let probe_path = format!(
        "{}temp-write-test-wprs-{}",
        String::from_utf8_lossy(&ctx_slash),
        std::process::id()
    );
    if fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&probe_path)
        .is_ok()
    {
        let _ = fs::remove_file(&probe_path);
        method = text("direct");
    }
    if !method.to_bool() {
        method = text("ftpsockets");
    }
    wprs_hooks::apply_filters(
        ctx,
        "filesystem_method",
        method,
        &[
            args.clone(),
            Value::String(ctx_slash),
            Value::Bool(allow_relaxed),
        ],
    )
}

/// `WP_Filesystem( $args = false, $context = false, $allow_relaxed = false )`
/// (`wp-admin/includes/file.php`).
pub(crate) fn wp_filesystem<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    args: &Value,
    context: &[u8],
    allow_relaxed: bool,
    abspath: &[u8],
    default_context: &[u8],
) -> Value {
    let method = get_filesystem_method(ctx, args, context, allow_relaxed, default_context);
    if !method.to_bool() {
        return Value::Bool(false);
    }
    let method_bytes = method.to_string_bytes();
    let mut default_file = wprs_formatting::strings::trailingslashit(abspath);
    default_file.extend_from_slice(b"wp-admin/includes/class-wp-filesystem-");
    default_file.extend_from_slice(&method_bytes);
    default_file.extend_from_slice(b".php");
    let abstraction_file = wprs_hooks::apply_filters(
        ctx,
        "filesystem_method_file",
        Value::String(default_file),
        &[Value::String(method_bytes.clone())],
    );
    let file_path = String::from_utf8_lossy(&abstraction_file.to_string_bytes()).into_owned();
    if method_bytes != b"direct" && !std::path::Path::new(&file_path).exists() {
        return Value::Null;
    }
    if method_bytes == b"direct" {
        return Value::Bool(true);
    }
    Value::Bool(false)
}

/// `wp_zip_file_is_valid( $file )` (`wp-admin/includes/file.php`).
pub(crate) fn wp_zip_file_is_valid<C: wprs_hooks::HookContext>(ctx: &mut C, file: &[u8]) -> Value {
    let _use_ziparchive =
        wprs_hooks::apply_filters(ctx, "unzip_file_use_ziparchive", Value::Bool(true), &[])
            .to_bool();
    let path = String::from_utf8_lossy(file);
    let Ok(data) = fs::read(path.as_ref()) else {
        return Value::Bool(false);
    };
    Value::Bool(is_valid_zip_bytes(&data))
}

fn is_valid_zip_bytes(data: &[u8]) -> bool {
    // Minimum End of Central Directory (EOCD) record is 22 bytes.
    if data.len() < 22 {
        return false;
    }
    // Search backwards for EOCD signature PK\x05\x06 (within last 65557 bytes).
    let min_start = data.len().saturating_sub(22 + 65535);
    let mut eocd_pos = None;
    for i in (min_start..=data.len() - 22).rev() {
        if &data[i..i + 4] == b"PK\x05\x06" {
            let comment_len = u16::from_le_bytes([data[i + 20], data[i + 21]]) as usize;
            if i + 22 + comment_len == data.len() {
                eocd_pos = Some(i);
                break;
            }
        }
    }
    let Some(eocd) = eocd_pos else {
        return false;
    };
    let entries = u16::from_le_bytes([data[eocd + 10], data[eocd + 11]]) as usize;
    let cd_size = u32::from_le_bytes([
        data[eocd + 12],
        data[eocd + 13],
        data[eocd + 14],
        data[eocd + 15],
    ]) as usize;
    let cd_offset = u32::from_le_bytes([
        data[eocd + 16],
        data[eocd + 17],
        data[eocd + 18],
        data[eocd + 19],
    ]) as usize;
    if cd_offset.checked_add(cd_size).is_none_or(|end| end > eocd) {
        return false;
    }
    let mut pos = cd_offset;
    for _ in 0..entries {
        if pos + 46 > cd_offset + cd_size || &data[pos..pos + 4] != b"PK\x01\x02" {
            return false;
        }
        let name_len = u16::from_le_bytes([data[pos + 28], data[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([data[pos + 30], data[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([data[pos + 32], data[pos + 33]]) as usize;
        let local_off = u32::from_le_bytes([
            data[pos + 42],
            data[pos + 43],
            data[pos + 44],
            data[pos + 45],
        ]) as usize;
        if local_off + 30 > cd_offset || &data[local_off..local_off + 4] != b"PK\x03\x04" {
            return false;
        }
        pos += 46 + name_len + extra_len + comment_len;
    }
    pos == cd_offset + cd_size
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_text() {
        assert!(!is_binary(b"plain text"));
        assert!(is_binary(b"tab\there"));
        assert!(is_binary(&[0x80]));
    }

    #[test]
    fn permission_strings() {
        assert_eq!(gethchmod_from("644"), "urw-r--r--");
        assert_eq!(gethchmod_from("755"), "urwxr-xr-x");
        assert_eq!(getnumchmodfromh(b"urw-r--r--"), "0644");
        assert_eq!(getnumchmodfromh(b"drwxrwxrwx"), "0777");
        assert_eq!(getnumchmodfromh(b""), "0000");
    }

    #[test]
    fn dates() {
        assert_eq!(gmdate_parts(0), ("Jan 1".to_owned(), "12:00:00".to_owned()));
        assert_eq!(
            gmdate_parts(1_700_000_000),
            ("Nov 14".to_owned(), "10:13:20".to_owned())
        );
    }

    #[test]
    fn paths() {
        assert_eq!(basename(b"/a/b.txt"), b"b.txt");
        assert_eq!(dirname(b"/a/b.txt"), b"/a");
        assert_eq!(dirname(b"b.txt"), b".");
        assert_eq!(dirname(b"/b"), b"/");
    }
}
