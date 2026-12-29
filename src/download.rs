use crate::{
    Result, Tool, engines, http,
    metadata::{Registry, hash, lock},
    runtime_cache, save_atomic,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::SystemTime,
};

pub enum Mode<'a> {
    Run,
    Force,
    Check(&'a str),
}

#[derive(Serialize, Deserialize)]
struct Record {
    folder: String,
    revision: String,
    #[serde(default)]
    sha256: String,
    prepared: jiff::Timestamp,
    checked: i64,
    pending: bool,
}

fn command(t: &Tool) -> String {
    t.engine
        .map_or_else(|| t.command.clone(), |name| format!("{name}.exe"))
}
fn directory(t: &Tool) -> Result<PathBuf> {
    let url = t.download.as_deref().ok_or("Missing download URL")?;
    let exe = command(t);
    let path = Path::new(&exe);
    if !url.starts_with("https://")
        || !exe.to_ascii_lowercase().ends_with(".exe")
        || t.command.contains(':')
        || !path.components().all(|c| matches!(c, Component::Normal(_)))
    {
        return Err("Expected an HTTPS download and a relative .exe path".into());
    }
    Ok(engines::root().join("cache/downloads").join(hash(url)))
}
fn current(dir: &Path) -> Option<Record> {
    let r: Record = serde_json::from_slice(&fs::read(dir.join("current.json")).ok()?).ok()?;
    (r.folder.starts_with("v-")
        && r.folder
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    .then_some(r)
}
fn active(dir: &Path, t: &Tool) -> Option<Record> {
    current(dir).filter(|r| {
        let path = dir.join(&r.folder).join(command(t));
        t.engine
            .map_or_else(|| path.is_file(), |name| engines::complete(&path, name))
    })
}
pub fn stamp(t: &Tool) -> Option<(jiff::Timestamp, i64)> {
    active(&directory(t).ok()?, t).map(|r| (r.prepared, r.checked))
}
pub fn executable(t: &Tool) -> Result<PathBuf> {
    let dir = directory(t)?;
    let r = active(&dir, t).ok_or("Download not prepared")?;
    Ok(crate::launcher::native_path(
        dir.join(r.folder).join(command(t)),
    ))
}
fn save(dir: &Path, r: &Record) -> Result<()> {
    save_atomic(&dir.join("current.json"), &serde_json::to_string(r)?)
}

// A GitHub latest link redirects first to a stable, versioned asset URL.
// Never persist the short-lived signed URL of the storage server.
fn revision(url: &str) -> Result<String> {
    if let Some((repo, file)) = url
        .strip_prefix("https://github.com/")
        .and_then(|u| u.split_once("/releases/latest/download/"))
    {
        let res = http::client(0).head(url).call()?;
        let location = res
            .headers()
            .get("location")
            .ok_or("Missing release redirect")?
            .to_str()?;
        if !location.starts_with(&format!("https://github.com/{repo}/releases/download/"))
            || !location.ends_with(&format!("/{file}"))
        {
            return Err("Unexpected release redirect".into());
        }
        return Ok(location.to_owned());
    }
    let res = match http::client(10).head(url).call() {
        Err(ureq::Error::StatusCode(405 | 501)) => return Ok(String::new()),
        other => other?,
    };
    let h = res.headers();
    Ok(h.get("etag")
        .or_else(|| h.get("last-modified"))
        .and_then(|v| v.to_str().ok())
        .map(hash)
        .unwrap_or_default())
}

fn verify_github(url: &str, file: &Path, digest: &str) -> Result<()> {
    let Some((repo, asset)) = url
        .strip_prefix("https://github.com/")
        .and_then(|s| s.split_once("/releases/download/"))
    else {
        return Ok(());
    };
    let (tag, _) = asset.rsplit_once('/').ok_or("Missing release tag")?;
    let meta = tempfile::NamedTempFile::new_in(file.parent().unwrap())?.into_temp_path();
    http::fetch(
        &format!("https://api.github.com/repos/{repo}/releases/tags/{tag}"),
        &meta,
        8 << 20,
    )?;
    let release: serde_json::Value = serde_json::from_slice(&fs::read(&meta)?)?;
    check_asset(&release, url, file, digest)
}
fn check_asset(release: &serde_json::Value, url: &str, file: &Path, digest: &str) -> Result<()> {
    let entry = release["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|e| e["browser_download_url"] == url))
        .ok_or("Release asset not found")?;
    if entry["size"] != file.metadata()?.len() || entry["digest"] != digest {
        return Err("GitHub release size or SHA-256 mismatch".into());
    }
    Ok(())
}

fn validate(stage: &Path, command: &str) -> Result<()> {
    let mut path = stage.to_owned();
    for c in Path::new(command).components() {
        path.push(c);
        if !engines::plain(&path.symlink_metadata()?) {
            return Err("Linked executable path".into());
        }
    }
    let mut f = fs::File::open(path)?;
    let mut header = [0; 64];
    f.read_exact(&mut header)?;
    let mut pe = [0; 4];
    f.seek(SeekFrom::Start(
        u32::from_le_bytes(header[60..].try_into()?) as u64,
    ))?;
    f.read_exact(&mut pe)?;
    if &header[..2] != b"MZ" || &pe != b"PE\0\0" {
        return Err("Invalid Windows executable".into());
    }
    Ok(())
}

struct Source<'a> {
    version: String,
    runtime: Option<engines::Release>,
    siblings: Vec<&'a str>,
}
#[cfg(test)]
impl From<&str> for Source<'_> {
    fn from(version: &str) -> Self {
        Self {
            version: version.into(),
            runtime: None,
            siblings: vec![],
        }
    }
}
impl Source<'_> {
    fn url<'a>(&'a self, t: &'a Tool) -> &'a str {
        if let Some(runtime) = &self.runtime {
            &runtime.url
        } else if self.version.starts_with("https://") {
            &self.version
        } else {
            t.download.as_deref().unwrap()
        }
    }
}
fn resolve<'a>(dir: &Path, t: &Tool, data: &'a crate::Catalog) -> Result<Source<'a>> {
    let siblings = data
        .tools
        .values()
        .filter(|s| s.download == t.download && s.engine.is_none() && s.command != t.command)
        .map(|s| directory(s).map(|_| s.command.as_str()))
        .collect::<Result<Vec<_>>>()?;
    if let Some(name) = t.engine {
        let scratch = tempfile::tempdir_in(dir)?;
        let runtime = engines::latest(name, scratch.path())?;
        return Ok(Source {
            version: runtime.sha.clone(),
            runtime: Some(runtime),
            siblings,
        });
    }
    Ok(Source {
        version: revision(t.download.as_deref().unwrap())?,
        runtime: None,
        siblings,
    })
}
fn install(
    dir: &Path,
    t: &Tool,
    source: Source<'_>,
    fetch: impl FnOnce(&Path) -> Result<()>,
) -> Result<Record> {
    let file = tempfile::NamedTempFile::new_in(dir)?.into_temp_path();
    fetch(&file)?;
    let sha256 = crate::update::digest(&file)?;
    if let Some(runtime) = &source.runtime {
        if runtime.sha != sha256 {
            return Err("Runtime archive checksum mismatch".into());
        }
    } else {
        verify_github(source.url(t), &file, &sha256)?;
    }
    let stage = tempfile::Builder::new().prefix("v-").tempdir_in(dir)?;
    let exe = command(t);
    let mut signature = [0; 4];
    fs::File::open(&file)?.read_exact(&mut signature)?;
    if signature == *b"PK\x03\x04" {
        let tar = PathBuf::from(std::env::var_os("SystemRoot").ok_or("Missing SystemRoot")?)
            .join("System32/tar.exe");
        let mut unpack = Command::new(tar);
        unpack.arg("-xf").arg(&file).arg("-C").arg(stage.path());
        if let Some(release) = &source.runtime {
            if t.engine == Some("curl") {
                unpack
                    .arg("--strip-components=2")
                    .arg(format!("{}/bin/curl.exe", release.folder))
                    .arg(format!("{}/bin/libcurl-x64.dll", release.folder));
            } else if !release.folder.is_empty() {
                unpack.arg("--strip-components=1").arg(&release.folder);
            }
        }
        let status = unpack
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        if !status.success() {
            return Err("Failed to unpack ZIP".into());
        }
    } else {
        let exe = stage.path().join(&exe);
        fs::create_dir_all(exe.parent().unwrap())?;
        fs::rename(&file, exe)?;
    }
    validate(stage.path(), &exe)?;
    for peer in source.siblings {
        validate(stage.path(), peer)?;
    }
    let _busy = if let Some(release) = source.runtime {
        let path = stage.path().join(&exe);
        if !engines::complete(&path, t.engine.unwrap())
            || !engines::matches_version(&path, &release.version, stage.path())?
        {
            return Err(format!("Incomplete or unexpected {exe} version").into());
        }
        active(dir, t)
            .map(|old| engines::idle_runtime(&dir.join(old.folder).join(&exe)))
            .transpose()?
    } else {
        None
    };
    let prepared = jiff::Timestamp::now();
    let r = Record {
        folder: stage
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        revision: source.version,
        sha256,
        prepared,
        checked: prepared.as_second(),
        pending: false,
    };
    save(dir, &r)?;
    let _ = stage.keep();
    Ok(r)
}

pub fn prepare(
    registry: &Registry<'_>,
    name: &str,
    t: &Tool,
    mode: Mode<'_>,
) -> Result<jiff::Timestamp> {
    // A user entry can also refer to the URL of a reserved package.
    let t = registry
        .data
        .tools
        .values()
        .find(|peer| peer.engine.is_some() && peer.download == t.download)
        .unwrap_or(t);
    let dir = directory(t)?;
    let key = dir.file_name().unwrap().to_str().unwrap();
    let path = dir.join("update.lock");
    let due = |mtime: SystemTime| {
        if t.engine.is_some() {
            !mtime.elapsed().is_ok_and(|age| age < engines::WEEK)
        } else {
            runtime_cache::due(mtime)
        }
    };
    if matches!(mode, Mode::Run)
        && let Some(r) = active(&dir, t).filter(|r| !r.pending)
    {
        let _ = runtime_cache::schedule(&path, key, name, due);
        return Ok(r.prepared);
    }
    fs::create_dir_all(&dir)?;
    let guard = lock(&path)?;
    if let Mode::Check(expected) = mode {
        guard.try_lock()?;
        if key != expected || !due(guard.metadata()?.modified()?) {
            return Ok(jiff::Timestamp::UNIX_EPOCH);
        }
    } else {
        guard.lock()?;
    }
    let mut old = active(&dir, t);
    if matches!(mode, Mode::Run)
        && let Some(r) = old.as_ref().filter(|r| !r.pending)
    {
        return Ok(r.prepared);
    }
    guard.set_modified(SystemTime::now())?;
    let source = resolve(&dir, t, registry.data);
    let result = refresh(&dir, t, &mut old, &mode, source, |url, file| {
        http::fetch(url, file, 1024 << 20)
    });
    registry.update_result(
        name,
        &format!("download:{key}"),
        result.as_ref().err().map(|e| e.to_string()),
    )?;
    if result.is_err()
        && let Some(r) = old.as_mut()
    {
        if r.pending {
            r.pending = false;
            save(&dir, r)?;
        }
        if matches!(mode, Mode::Run) {
            return Ok(r.prepared);
        }
    }
    result
}

fn refresh(
    dir: &Path,
    t: &Tool,
    old: &mut Option<Record>,
    mode: &Mode<'_>,
    version: Result<Source<'_>>,
    fetch: impl FnOnce(&str, &Path) -> Result<()>,
) -> Result<jiff::Timestamp> {
    let release = version?;
    let version = &release.version;
    if let Some(r) = old.as_mut() {
        let changed = version != &r.revision || version.is_empty() && matches!(mode, Mode::Force);
        if !changed || matches!(mode, Mode::Check(_)) {
            r.pending = changed;
            r.checked = jiff::Timestamp::now().as_second();
            save(dir, r)?;
            return Ok(r.prepared);
        }
    } else if matches!(mode, Mode::Check(_)) {
        return Ok(jiff::Timestamp::UNIX_EPOCH);
    }
    let url = release.url(t).to_owned();
    Ok(install(dir, t, release, |file| fetch(&url, file))?.prepared)
}
pub fn cleanup(root: &Path) {
    if !engines::private_dir(root) {
        return;
    }
    let Ok(items) = fs::read_dir(root) else {
        return;
    };
    for item in items.flatten() {
        let dir = item.path();
        if !engines::private_dir(&dir) || item.file_name().len() != 64 {
            continue;
        }
        let Ok(guard) = lock(&dir.join("update.lock")) else {
            continue;
        };
        if guard.try_lock().is_err() {
            continue;
        }
        let Some(record) = current(&dir) else {
            continue;
        };
        let Ok(files) = fs::read_dir(&dir) else {
            continue;
        };
        for f in files.flatten() {
            if f.file_name()
                .to_str()
                .is_some_and(|s| s.starts_with("v-") && s != record.folder)
                && engines::stale_idle_tree(&f.path()).unwrap_or(false)
            {
                let _ = fs::remove_dir_all(f.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tool() -> Tool {
        Tool {
            command: "bin/tool.exe".into(),
            download: Some("https://example.org/tool.exe".into()),
            ..Default::default()
        }
    }
    fn fixture(_: &str, file: &Path) -> Result<()> {
        let mut bytes = [0u8; 128];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60] = 64;
        bytes[64..68].copy_from_slice(b"PE\0\0");
        fs::write(file, bytes)?;
        Ok(())
    }
    #[test]
    fn one_url_owns_one_directory_including_query_parameters() -> Result<()> {
        let mut a = tool();
        a.download = Some("https://example.org/123?file=456".into());
        let b = Tool {
            download: a.download.clone(),
            command: "helper.exe".into(),
            ..Default::default()
        };
        assert_eq!(directory(&a)?, directory(&b)?);
        a.download = Some("https://example.org/123?file=457".into());
        assert_ne!(directory(&a)?, directory(&b)?);
        Ok(())
    }

    #[test]
    fn cleanup_preserves_active_and_busy_versions() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let dir = root.join(hash("test"));
        fs::create_dir(&dir)?;
        let t = tool();
        let old = install(&dir, &t, "one".into(), |f| fixture("", f))?;
        let selected = install(&dir, &t, "two".into(), |f| fixture("", f))?;
        assert_eq!(old.sha256, selected.sha256);
        for r in [&old, &selected] {
            let path = dir.join(&r.folder);
            for p in [path.join(&t.command), path.join("bin"), path] {
                let mut options = fs::File::options();
                #[cfg(windows)]
                std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x02000000);
                options
                    .read(true)
                    .write(true)
                    .open(p)?
                    .set_modified(SystemTime::now() - engines::WEEK)?;
            }
        }
        #[cfg(windows)]
        {
            let _guard = fs::File::open(dir.join(&old.folder).join(&t.command))?;
            cleanup(root);
            assert!(dir.join(&old.folder).exists());
        }
        cleanup(root);
        assert!(!dir.join(old.folder).exists());
        assert_eq!(active(&dir, &t).unwrap().folder, selected.folder);
        Ok(())
    }
    #[test]
    fn requires_https_and_a_relative_executable() {
        let mut t = tool();
        assert!(directory(&t).is_ok());
        t.download = Some("http://example.org/test.zip".into());
        assert!(directory(&t).is_err());
        for command in ["../bad.exe", "/bad.exe", "C:/bad.exe", "script.cmd"] {
            let t = Tool {
                command: command.into(),
                ..tool()
            };
            assert!(directory(&t).is_err());
        }
    }

    #[test]
    fn update_defers_transfer_and_preserves_active_files_on_failure() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let t = tool();
        let first = refresh(dir, &t, &mut None, &Mode::Run, Ok("one".into()), fixture)?;
        let mut old = active(dir, &t);
        let one = old.as_ref().unwrap().folder.clone();
        let check = Mode::Check("key");
        for version in ["one", "two"] {
            assert_eq!(
                refresh(
                    dir,
                    &t,
                    &mut old,
                    &check,
                    Ok(version.into()),
                    |_, _| panic!("Background transfer")
                )?,
                first
            );
            assert_eq!(current(dir).unwrap().pending, version == "two");
        }
        assert!(
            refresh(dir, &t, &mut old, &Mode::Run, Ok("two".into()), |_, f| {
                fs::write(f, "truncated")?;
                Ok(())
            })
            .is_err()
        );
        assert!(
            refresh(dir, &t, &mut old, &Mode::Run, Ok("two".into()), |_, _| Err(
                "interrupted".into()
            ))
            .is_err()
        );
        assert_eq!(active(dir, &t).unwrap().folder, one);
        assert_eq!(fs::read_dir(dir)?.count(), 2);
        refresh(dir, &t, &mut old, &Mode::Run, Ok("two".into()), fixture)?;
        let next = active(dir, &t).unwrap();
        assert!(!next.pending);
        assert_ne!(next.folder, one);
        assert!(dir.join(one).join(&t.command).exists());
        Ok(())
    }

    #[test]
    fn reject_missing_or_wrong_release_checksum() -> Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        let mut release = serde_json::json!({"assets":[{"browser_download_url":"test","size":0}]});
        assert!(
            check_asset(
                &release,
                "test",
                file.path(),
                &crate::update::digest(file.path())?
            )
            .is_err()
        );
        release["assets"][0]["digest"] = crate::update::digest(file.path())?.into();
        check_asset(
            &release,
            "test",
            file.path(),
            &crate::update::digest(file.path())?,
        )?;
        release["assets"][0]["digest"] = "sha256:wrong".into();
        assert!(
            check_asset(
                &release,
                "test",
                file.path(),
                &crate::update::digest(file.path())?
            )
            .is_err()
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn zip_retains_siblings_and_requires_the_requested_exe() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let t = Tool {
            download: Some("https://example.org/123?file=456".into()),
            ..tool()
        };
        fs::create_dir(dir.join("bin"))?;
        fixture("", &dir.join(&t.command))?;
        fs::write(dir.join("bin/helper.dll"), "test")?;
        let archive = |file: &Path| -> Result<()> {
            assert!(
                Command::new("tar.exe")
                    .args(["--format=zip", "-cf"])
                    .arg(file)
                    .arg("-C")
                    .arg(dir)
                    .arg("bin")
                    .status()?
                    .success()
            );
            Ok(())
        };
        let peer = Tool {
            download: t.download.clone(),
            command: "bin/second.exe".into(),
            ..Default::default()
        };
        assert_eq!(directory(&t)?, directory(&peer)?);
        let source = || Source {
            siblings: vec![peer.command.as_str()],
            .."one".into()
        };
        fixture("", &dir.join(&peer.command))?;
        let r = install(dir, &t, source(), archive)?;
        assert_eq!(active(dir, &peer).unwrap().folder, r.folder);
        fs::remove_file(dir.join(&peer.command))?;
        assert!(install(dir, &t, source(), archive).is_err());
        assert_eq!(active(dir, &peer).unwrap().folder, r.folder);
        assert!(dir.join(&r.folder).join("bin/helper.dll").is_file());
        fs::remove_file(dir.join(&t.command))?;
        assert!(install(dir, &t, "two".into(), archive).is_err());
        assert_eq!(current(dir).unwrap().folder, r.folder);
        Ok(())
    }
}
