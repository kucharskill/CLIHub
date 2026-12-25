use jiff::Timestamp;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsStr,
    fs::{self, File},
    io::Write,
    process::{self, Command},
    sync::{Arc, Mutex},
    time::Instant,
};

const LIMIT: usize = 256 * 1024;
const MASK: &str = "[redacted]";

pub(super) fn sensitive(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "password",
        "x-api-key",
        "access-key",
        "ghp_",
        "github_pat_",
        "sk-proj-",
        "eyjh",
        "basic auth",
        "passwd",
        "token",
        "secret",
        "authorization",
        "api_key",
        "api-key",
        "apikey",
        "cookie",
        "credential",
        "private_key",
        "private key",
        "bearer ",
        "access_key",
        "client_secret",
        "--auth",
        "--key",
        "--pass",
        "--header",
        "--user",
        "--data",
        "--eval",
    ]
    .iter()
    .any(|key| lower.contains(key))
        || matches!(text, "-H" | "-u" | "-p" | "-e" | "-d")
        || (text.contains("://") && (text.contains('@') || text.contains('?')))
}

fn args(values: impl Iterator<Item = impl AsRef<OsStr>>) -> Vec<String> {
    let mut hide = false;
    values
        .map(|s| {
            let s = s.as_ref().to_string_lossy();
            let next = s.starts_with('-')
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                && sensitive(&s);
            let value = if hide || sensitive(&s) {
                MASK.to_owned()
            } else {
                s.into_owned()
            };
            hide = next;
            value
        })
        .collect()
}

// The shell may already have expanded variables or consumed redirections.
#[cfg(windows)]
fn command_line(secrets: &[String]) -> Option<String> {
    use windows_sys::Win32::System::Environment::GetCommandLineW;
    // Windows owns this null-terminated buffer for the lifetime of the process.
    let line = unsafe {
        let ptr = GetCommandLineW();
        if ptr.is_null() {
            return None;
        }
        let mut len = 0;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16(std::slice::from_raw_parts(ptr, len)).ok()?
    };
    // Parsed arguments have no reliable byte offsets in the original spelling.
    if sensitive(&line)
        || env::args_os().skip(1).any(|arg| {
            let arg = arg.to_string_lossy();
            sensitive(&arg) || secrets.iter().any(|s| arg.contains(s))
        })
        || secrets.iter().any(|s| line.contains(s))
    {
        return Some(MASK.into());
    }
    Some(line)
}

type Environment = BTreeMap<String, String>;

#[cfg(windows)]
fn baseline() -> Option<Environment> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Security::{TOKEN_DUPLICATE, TOKEN_QUERY};
    use windows_sys::Win32::System::{
        Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock},
        Threading::{GetCurrentProcess, OpenProcessToken},
    };
    let mut raw = std::ptr::null_mut();
    let mut block = std::ptr::null_mut();
    let mut vars = Environment::new();
    // SAFETY: Windows returns a double-NUL-terminated UTF-16 block. Copy
    // each string before releasing it. The token handle is owned exactly once.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE, &mut raw) == 0 {
            return None;
        }
        let token = OwnedHandle::from_raw_handle(raw);
        if CreateEnvironmentBlock(&mut block, token.as_raw_handle(), 0) == 0 {
            return None;
        }
        let mut ptr = block.cast::<u16>();
        while *ptr != 0 {
            let start = ptr;
            while *ptr != 0 {
                ptr = ptr.add(1);
            }
            let line = String::from_utf16_lossy(std::slice::from_raw_parts(
                start,
                ptr.offset_from(start) as usize,
            ));
            if let Some((key, value)) = line.split_once('=')
                && !key.is_empty()
            {
                vars.insert(key.to_uppercase(), value.to_owned());
            }
            ptr = ptr.add(1);
        }
        DestroyEnvironmentBlock(block);
    }
    Some(vars)
}

#[cfg(not(windows))]
fn baseline() -> Option<Environment> {
    None
}

fn environment(cmd: &Command) -> (Option<Environment>, Vec<String>) {
    let base = baseline();
    let mut delta = Environment::new();
    let mut secrets = Vec::new();
    let mut collect = |k: &OsStr, v: &OsStr, inherited: bool| {
        let key = k.to_string_lossy().to_uppercase();
        let value = v.to_string_lossy();
        let hidden =
            sensitive(&key) || sensitive(&value) || key.ends_with("_KEY") || key.ends_with("_AUTH");
        if hidden && value.len() >= 4 {
            secrets.push(value.to_string());
        }
        if inherited
            && let Some(base) = &base
            && base.get(&key).map(String::as_str) != Some(value.as_ref())
        {
            delta.insert(
                key,
                if hidden {
                    MASK.to_owned()
                } else {
                    value.into_owned()
                },
            );
        }
    };
    for (k, v) in env::vars_os() {
        collect(&k, &v, true)
    }
    // Configured values only contribute to redaction, never to the logged environment.
    for (k, v) in cmd.get_envs() {
        if let Some(v) = v {
            collect(k, v, false)
        }
    }
    (base.map(|_| delta), secrets)
}

#[cfg(windows)]
fn parent() -> Option<u32> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    // SAFETY: the snapshot is owned once and the buffer has the required size.
    unsafe {
        let h = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if h == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return None;
        }
        let _handle = OwnedHandle::from_raw_handle(h);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(h, &mut entry);
        while ok != 0 {
            if entry.th32ProcessID == process::id() {
                return Some(entry.th32ParentProcessID);
            }
            ok = Process32NextW(h, &mut entry);
        }
        None
    }
}
#[cfg(not(windows))]
fn parent() -> Option<u32> {
    None
}

pub(super) fn directory(name: &str, create: bool) -> Option<std::path::PathBuf> {
    if name.is_empty()
        || name.len() > 100
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        || name.ends_with('.')
    {
        return None;
    }
    let mut dir = crate::engines::root();
    for part in [None, Some("logs"), Some(name)] {
        if let Some(part) = part {
            dir.push(part);
        }
        if create {
            fs::create_dir_all(&dir).ok()?;
        }
        let meta = dir.symlink_metadata().ok()?;
        if !meta.is_dir() {
            return None;
        }
        #[cfg(windows)]
        if std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 {
            return None;
        }
    }
    Some(dir)
}

fn create(name: &str) -> Option<File> {
    let dir = directory(name, true)?;
    let base = format!(
        "{}_{}",
        process::id(),
        Timestamp::now().strftime("%Y%m%d%H%M%S")
    );
    for i in 0..100 {
        let suffix = if i == 0 {
            String::new()
        } else {
            format!("_{i}")
        };
        let mut opts = File::options();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        match opts.open(dir.join(format!("{base}{suffix}.jsonl"))) {
            Ok(file) => return Some(file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            _ => return None,
        }
    }
    None
}

#[derive(Default)]
struct Stream {
    bytes: u64,
    binary: bool,
    pending: Vec<u8>,
}
struct State {
    file: Option<File>,
    start: Instant,
    streams: [Stream; 3],
    secrets: Vec<String>,
}
const NAMES: [&str; 3] = ["stdin", "stdout", "stderr"];
impl State {
    fn emit(&mut self, mut row: Value) {
        if let Some(f) = &mut self.file {
            row["time"] = json!(Timestamp::now());
            if f.write_all(format!("{row}\n").as_bytes()).is_err() {
                self.file = None
            }
        }
    }
    fn flush(&mut self, index: usize) {
        let stream = &mut self.streams[index];
        if stream.pending.is_empty() {
            return;
        }
        let text = match std::str::from_utf8(&stream.pending) {
            Ok(s) if !s.contains('\0') => {
                if sensitive(s) || self.secrets.iter().any(|v| s.contains(v)) {
                    MASK.to_string()
                } else {
                    s.to_string()
                }
            }
            _ => {
                stream.binary = true;
                stream.pending.clear();
                return;
            }
        };
        stream.pending.clear();
        self.emit(json!({"event":NAMES[index],"text":text}));
    }
}

#[derive(Clone)]
pub struct Log(Arc<Mutex<State>>);
impl Log {
    pub fn start(
        enabled: bool,
        name: &str,
        cmd: &Command,
        kind: &str,
        capture: bool,
    ) -> Option<Self> {
        if !enabled {
            return None;
        }
        let file = create(name)?;
        let (environment, secrets) = environment(cmd);
        let mut argv = args(cmd.get_args());
        for arg in &mut argv {
            if secrets.iter().any(|v| arg.contains(v)) {
                *arg = MASK.to_owned();
            }
        }
        #[cfg(windows)]
        let command_line = command_line(&secrets);
        #[cfg(not(windows))]
        let command_line: Option<String> = None;
        let mut state = State {
            secrets,
            file: Some(file),
            start: Instant::now(),
            streams: Default::default(),
        };
        state.emit(json!({
            "event": "start", "source": super::exe_name(), "version": super::VERSION,
            "pid": process::id(), "ppid": parent(), "tool": name,
            "kind": kind, "capture": capture,
            "cwd": env::current_dir().ok().map(|p| p.to_string_lossy().into_owned()),
            "program": cmd.get_program().to_string_lossy(),
            "commandLine": command_line, "args": argv, "env": environment
        }));
        Some(Self(Arc::new(Mutex::new(state))))
    }
    pub fn child(&self, pid: u32) {
        if let Ok(mut state) = self.0.lock() {
            state.emit(json!({"event":"spawn","pid":pid}));
        }
    }
    pub fn pipe_closed(&self, i: usize) {
        if let Ok(mut state) = self.0.lock() {
            state.emit(json!({"event":"pipe_closed","stream":NAMES[i]}));
        }
    }
    pub fn data(&self, i: usize, buf: &[u8]) {
        let Ok(mut state) = self.0.lock() else { return };
        if state.file.is_none() {
            return;
        }
        let s = &mut state.streams[i];
        let remaining = LIMIT.saturating_sub(s.bytes as usize);
        s.bytes += buf.len() as u64;
        if s.binary || remaining == 0 {
            return;
        }
        let take = &buf[..remaining.min(buf.len())];
        if take.iter().any(|b| matches!(b,0..=7|14..=26|28..=31)) {
            s.binary = true;
            s.pending.clear();
            return;
        }
        s.pending.extend_from_slice(take);
        if s.pending.ends_with(b"\n") || s.bytes >= LIMIT as u64 {
            state.flush(i)
        }
    }
    pub fn finish(&self, result: &super::Result<i32>, capture: bool) {
        let Ok(mut state) = self.0.lock() else { return };
        let mut streams = json!({});
        if capture {
            for (i, key) in NAMES.iter().enumerate() {
                state.flush(i);
                let s = &state.streams[i];
                streams[*key] =
                    json!({"bytes":s.bytes,"binary":s.binary,"truncated":s.bytes>LIMIT as u64});
            }
        }
        let elapsed = state.start.elapsed().as_millis();
        let err = result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .map(|e| if sensitive(&e) { MASK.into() } else { e });
        state.emit(json!({"event":"exit","code":result.as_ref().ok(),"error":err,"elapsedMs":elapsed,"streams":streams}));
        state.file = None;
    }
}
