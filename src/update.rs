use super::Result;
use sha2::{Digest, Sha256};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

const API: &str = "https://api.github.com/repos/kucharskill/CLIHub/releases/latest";
const PREFIX: &str = "https://github.com/kucharskill/CLIHub/releases/download/";

pub(crate) fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(format!("sha256:{:x}", hash.finalize()))
}

fn install(exe: &Path, source: &Path, expected: &str) -> Result<()> {
    if digest(exe)? == expected {
        return Ok(());
    }
    let dir = exe.parent().unwrap();
    let tmp = tempfile::NamedTempFile::new_in(dir)?.into_temp_path();
    fs::copy(source, &tmp)?;
    if digest(&tmp)? != expected {
        return Err("Update digest mismatch".into());
    }
    let old = exe.with_extension(format!("exe.{}.old", std::process::id()));
    if old.exists() {
        return Err("Backup already exists".into());
    }
    fs::rename(exe, &old)?;
    if let Err(e) = fs::rename(&tmp, exe) {
        fs::rename(&old, exe)?;
        return Err(e.into());
    }
    let _ = fs::remove_file(old);
    Ok(())
}

fn lock(exe: &Path) -> Result<File> {
    let f = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .open(exe.with_extension("lock"))?;
    f.try_lock()?;
    Ok(f)
}

fn due(mut guard: &File) -> bool {
    let mut last = String::new();
    std::io::Read::read_to_string(&mut guard, &mut last).is_ok()
        && last
            .parse::<u64>()
            .ok()
            .is_none_or(|t| now().saturating_sub(t) >= 600)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn local_source(source: &serde_json::Value) -> Option<&Path> {
    let path = Path::new(source.as_str()?);
    (path.is_absolute() && path.is_file() && File::open(path).is_ok()).then_some(path)
}

pub fn start(exe: &Path, source: &serde_json::Value) {
    let Ok(_guard) = lock(exe) else { return };
    let dir = exe.parent().unwrap();
    if let Ok(files) = dir.read_dir() {
        let prefix = format!("{}.exe.", exe.file_stem().unwrap().to_string_lossy());
        for f in files.flatten() {
            let n = f.file_name();
            if n.to_string_lossy()
                .strip_prefix(&prefix)
                .and_then(|v| v.strip_suffix(".old"))
                .is_some_and(|id| id.parse::<u32>().is_ok())
            {
                let _ = fs::remove_file(f.path());
            }
        }
    }
    if !source.is_null() {
        if let Some(path) = local_source(source) {
            let _ = digest(path).and_then(|expected| install(exe, path, &expected));
        }
        return;
    }
    if due(&_guard) {
        drop(_guard);
        let mut worker = Command::new(exe);
        #[cfg(windows)]
        worker.creation_flags(0x08000000);
        let _ = worker
            .arg("--internal-update")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

pub(crate) fn fetch(url: &str, out: &Path, limit: &str) -> Result<()> {
    let curl =
        std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("Missing SystemRoot")?)
            .join("System32/curl.exe");
    let mut cmd = Command::new(curl);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let status = cmd
        .args([
            "-q",
            "-fsSL",
            "--proto",
            "=https",
            "--max-time",
            "30",
            "--max-filesize",
            limit,
            "-o",
        ])
        .arg(out)
        .arg(url)
        .stdin(Stdio::null())
        .status()?;
    if !status.success() {
        return Err("HTTPS download failed".into());
    }
    Ok(())
}

pub fn remote(exe: &Path) -> Result<()> {
    let mut guard = lock(exe)?;
    if !due(&guard) {
        return Ok(());
    }
    use std::io::Seek;
    guard.rewind()?;
    guard.set_len(0)?;
    write!(guard, "{}", now())?;
    let dir = exe.parent().unwrap();
    let data = tempfile::NamedTempFile::new_in(dir)?.into_temp_path();
    fetch(API, &data, "2097152")?;
    let release: serde_json::Value = serde_json::from_slice(&fs::read(&data)?)?;
    let asset = release["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|f| f["name"] == "chub.exe"))
        .ok_or("No release asset")?;
    let url = asset["browser_download_url"]
        .as_str()
        .filter(|v| v.starts_with(PREFIX) && v.ends_with("/chub.exe"))
        .ok_or("Invalid release URL")?;
    let sha = asset["digest"]
        .as_str()
        .filter(|s| s.starts_with("sha256:") && s.len() == 71)
        .ok_or("Missing SHA-256")?;
    if digest(exe)? != sha {
        fetch(url, &data, "33554432")?;
        install(exe, &data, sha)?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn single_writer_and_throttle() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let exe = dir.path().join("chub.exe");
        let mut guard = lock(&exe)?;
        assert!(lock(&exe).is_err());
        assert!(due(&guard));
        write!(guard, "{}", now())?;
        drop(guard);
        assert!(!due(&lock(&exe)?));
        fs::write(exe.with_extension("lock"), (now() - 601).to_string())?;
        assert!(due(&lock(&exe)?));
        Ok(())
    }
    #[test]
    fn bad_update_preserves_binary() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let exe = dir.path().join("chub.exe");
        let src = dir.path().join("next.exe");
        fs::write(&exe, b"old")?;
        fs::write(&src, b"new")?;
        assert!(install(&exe, &src, "wrong").is_err());
        assert_eq!(fs::read(&exe)?, b"old");
        Ok(())
    }
}
