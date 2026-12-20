use super::{Result, Tool, command};
use std::{
    io::{self, Read, Write},
    process::{Child, Stdio},
    time::{Duration, Instant},
};

const LIMIT: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);

pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

fn drain(mut pipe: impl Read, mut mirror: Option<impl Write>) -> io::Result<Vec<u8>> {
    let mut saved = Vec::new();
    let mut buf = [0; 8192];
    loop {
        let n = pipe.read(&mut buf)?;
        if n == 0 {
            return Ok(saved);
        }
        if let Some(out) = &mut mirror {
            out.write_all(&buf[..n])?;
            out.flush()?;
        }
        let take = n.min(LIMIT + 1 - saved.len());
        saved.extend_from_slice(&buf[..take]);
    }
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

pub fn run(t: &Tool, args: &[String], live: bool) -> Result<Output> {
    let mut cmd = command(t)?;
    if !live {
        cmd.stdin(Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000);
    }
    let mut child = cmd
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let out = std::thread::spawn(move || drain(stdout, live.then(io::stdout)));
    let err = std::thread::spawn(move || drain(stderr, live.then(io::stderr)));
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
