use super::{Catalog, Result, Tool, log::Log};
use std::{
    io::{self, IsTerminal, Read, Write},
    process::{Child, Stdio},
    time::{Duration, Instant},
};

pub(super) const LIMIT: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);

pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

fn drain(
    mut pipe: impl Read,
    mut mirror: Option<impl Write>,
    log: Option<Log>,
    index: usize,
    save: bool,
) -> io::Result<Vec<u8>> {
    let mut saved = Vec::new();
    let mut buf = [0; 8192];
    loop {
        let n = pipe.read(&mut buf)?;
        if n == 0 {
            return Ok(saved);
        }
        if let Some(log) = &log {
            log.data(index, &buf[..n]);
        }
        if let Some(out) = &mut mirror
            && let Err(e) = out.write_all(&buf[..n]).and_then(|_| out.flush())
        {
            if e.kind() != io::ErrorKind::BrokenPipe
                && !(cfg!(windows) && matches!(e.raw_os_error(), Some(109 | 232)))
            {
                return Err(e);
            }
            if let Some(log) = &log {
                log.pipe_closed(index);
            }
            // Close the reader so unbounded producers can stop. Discard partial metadata.
            return Ok(Vec::new());
        }
        if !save {
            continue;
        }
        let take = n.min(LIMIT + 1 - saved.len());
        saved.extend_from_slice(&buf[..take]);
    }
}

#[test]
fn output_write_failure_is_not_a_closed_pipe() {
    let mut full = &mut [][..];
    let error = drain(&b"data"[..], Some(&mut full), None, 1, false).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WriteZero);
}

// Automatic probes can launch an entire npm tree. End it before joining pipe readers.
#[cfg(windows)]
fn job(child: &Child) -> io::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    // SAFETY: the unnamed job is owned exactly once. Both handles and the
    // correctly sized limits structure stay live throughout these calls.
    unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let handle = OwnedHandle::from_raw_handle(raw);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(raw, child.as_raw_handle()) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(handle)
    }
}

fn bounded_wait(child: &mut Child) -> io::Result<i32> {
    #[cfg(windows)]
    let _job = job(child)?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.code().unwrap_or(1));
        }
        if start.elapsed() >= TIMEOUT {
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

fn piped() -> bool {
    !io::stdin().is_terminal() && !io::stdout().is_terminal() && !io::stderr().is_terminal()
}

pub fn log_failure(
    data: &Catalog,
    name: &str,
    t: &Tool,
    args: &[std::ffi::OsString],
    error: String,
) {
    let mut cmd = std::process::Command::new(&t.command);
    cmd.args(&t.args).args(args);
    if let Some(log) = Log::start(data.logging, name, &cmd, "command", false) {
        log.finish(&Err(error.into()), false);
    }
}

pub fn invoke(
    data: &Catalog,
    name: &str,
    t: &Tool,
    args: &[std::ffi::OsString],
    prepared: Option<std::process::Command>,
) -> Result<i32> {
    let (mut cmd, package) = data.run(name, None).inspect_err(|err| {
        log_failure(data, name, t, args, err.to_string());
    })?;
    cmd.args(args);
    let capture = data.logging && piped();
    let log = Log::start(data.logging, name, &cmd, "command", capture);
    let resolved = match prepared {
        Some(mut node) => {
            node.args(args);
            Ok(node)
        }
        None => super::npx::resolve(cmd, package, true, name),
    };
    let result = resolved.and_then(|mut cmd| {
        if capture && log.is_some() {
            execute(cmd, true, false, log.clone()).map(|out| out.code)
        } else {
            cmd.status()
                .map(|status| status.code().unwrap_or(1))
                .map_err(Into::into)
        }
    });
    if let Some(log) = log {
        log.finish(&result, capture)
    }
    result
}

pub fn run(
    data: &Catalog,
    name: &str,
    diagnostic: Option<&str>,
    args: &[String],
    kind: &str,
) -> Result<Output> {
    let (mut cmd, package) = data.run(name, diagnostic)?;
    cmd.args(args);
    let live = matches!(kind, "help" | "version");
    let capture = !live || piped();
    let log = Log::start(data.logging, name, &cmd, kind, capture);
    let result = super::npx::resolve(cmd, package, live, name)
        .and_then(|cmd| execute(cmd, live, true, log.clone().filter(|_| capture)));
    if let Some(log) = log {
        log.finish(
            &result
                .as_ref()
                .map(|v| v.code)
                .map_err(|e| e.to_string().into()),
            capture,
        )
    }
    result
}

pub(super) fn execute(
    mut cmd: std::process::Command,
    live: bool,
    save: bool,
    log: Option<Log>,
) -> Result<Output> {
    if !live {
        cmd.stdin(Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000);
    }
    // A duplicated stdin lets the parent exit even if the caller keeps its pipe open.
    #[cfg(windows)]
    let input = if live && log.is_some() {
        use std::os::windows::io::AsHandle;
        io::stdin()
            .as_handle()
            .try_clone_to_owned()
            .ok()
            .map(std::fs::File::from)
    } else {
        None
    };
    #[cfg(not(windows))]
    let input = (live && log.is_some()).then(io::stdin);
    if input.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    if let Some(trace) = &log {
        trace.child(child.id())
    }
    if let (Some(mut input), Some(mut sink), Some(trace)) = (input, child.stdin.take(), log.clone())
    {
        std::thread::spawn(move || {
            let mut buf = [0; 16384];
            while let Ok(n) = input.read(&mut buf) {
                if n == 0 || sink.write_all(&buf[..n]).is_err() {
                    break;
                }
                trace.data(0, &buf[..n]);
            }
        });
    }
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let trace = log.clone();
    let out = std::thread::spawn(move || drain(stdout, live.then(io::stdout), trace, 1, save));
    let err = std::thread::spawn(move || drain(stderr, live.then(io::stderr), log, 2, save));
    let code = if live {
        child.wait()?.code().unwrap_or(1)
    } else {
        match bounded_wait(&mut child) {
            Ok(code) => code,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.into());
            }
        }
    };
    Ok(Output {
        code,
        stdout: out.join().unwrap()?,
        stderr: err.join().unwrap()?,
    })
}

impl Output {
    pub fn parse(&self, pattern: Option<&str>) -> std::result::Result<String, String> {
        if self.code != 0 {
            return Err(format!("exit {}", self.code));
        }
        let regex = pattern
            .map(|s| {
                regex_lite::RegexBuilder::new(s)
                    .multi_line(true)
                    .size_limit(256 * 1024)
                    .build()
            })
            .transpose()
            .map_err(|_| "invalid pattern")?;
        for bytes in [&self.stdout, &self.stderr] {
            if bytes.len() > LIMIT {
                return Err("output too large".into());
            }
            let text = String::from_utf8_lossy(bytes);
            let value = match &regex {
                Some(r) => r
                    .captures(&text)
                    .and_then(|c| c.get(1))
                    .map(|m| m.as_str().trim()),
                None => Some(text.trim()),
            };
            if let Some(v) = value
                && !v.is_empty()
                && (regex.is_none() || (v.len() <= 256 && !v.contains(char::is_control)))
            {
                return Ok(v.to_owned());
            }
        }
        Err("no match".into())
    }
}
