//! Private Windows runtimes. The executable mtime is the only update clock.
use crate::{
    Result,
    metadata::lock,
    save_atomic,
    update::{digest, fetch},
};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime},
};

const WEEK: Duration = Duration::from_secs(7 * 86400);
const INSTALL_ID_LEN: usize = 6;
const NODE: &str = "https://nodejs.org/dist";
const BUN_API: &str = "https://api.github.com/repos/oven-sh/bun/releases/latest";

fn root() -> PathBuf {
    env::temp_dir().join(crate::exe_name())
}

struct Release {
    version: String,
    url: String,
    sha: String,
    folder: String,
}

fn latest(name: &str, work: &Path) -> Result<Release> {
    let file = work.join("release.json");
    fetch(
        match name {
            "node" => "https://nodejs.org/dist/index.json",
            "uv" => "https://api.github.com/repos/astral-sh/uv/releases/latest",
            _ => BUN_API,
        },
        &file,
        "4194304",
    )?;
    let json: serde_json::Value = serde_json::from_slice(&fs::read(&file)?)?;
    let version = if name == "node" {
        json.as_array()
            .and_then(|a| a.iter().find(|r| r["lts"].is_string()))
            .and_then(|r| r["version"].as_str())
            .and_then(|s| s.strip_prefix('v'))
    } else if name == "uv" {
        json["tag_name"].as_str()
    } else {
        json["tag_name"]
            .as_str()
            .and_then(|s| s.strip_prefix("bun-v"))
    }
    .filter(|s| s.split('.').count() == 3 && s.split('.').all(|n| n.parse::<u32>().is_ok()))
    .ok_or("Invalid runtime release")?
    .to_owned();
    let (folder, url, sha) = if name == "node" {
        let folder = format!("node-v{version}-win-x64");
        let archive = format!("{folder}.zip");
        let url = format!("{NODE}/v{version}");
        fetch(&format!("{url}/SHASUMS256.txt"), &file, "1048576")?;
        let sums = fs::read_to_string(&file)?;
        let sum = sums
            .lines()
            .find_map(|line| {
                let mut fields = line.split_whitespace();
                let sha = fields.next()?;
                (fields.next()? == archive).then_some(sha)
            })
            .ok_or("Missing Node.js checksum")?;
        (folder, format!("{url}/{archive}"), format!("sha256:{sum}"))
    } else {
        let (repo, tag, folder, archive) = if name == "uv" {
            (
                "astral-sh/uv",
                version.clone(),
                "",
                "uv-x86_64-pc-windows-msvc.zip",
            )
        } else {
            (
                "oven-sh/bun",
                format!("bun-v{version}"),
                "bun-windows-x64",
                "bun-windows-x64.zip",
            )
        };
        let sha = json["assets"]
            .as_array()
            .and_then(|assets| assets.iter().find(|a| a["name"] == archive))
            .and_then(|a| a["digest"].as_str())
            .ok_or("Missing runtime checksum")?;
        (
            folder.to_owned(),
            format!("https://github.com/{repo}/releases/download/{tag}/{archive}"),
            sha.to_owned(),
        )
    };
    Ok(Release {
        version,
        url,
        sha,
        folder,
    })
}

fn complete(exe: &Path, name: &str) -> bool {
    exe.is_file()
        && (name != "uv" || exe.with_file_name("uvx.exe").is_file())
        && (name != "node"
            || ["npm-cli.js", "npx-cli.js"]
                .iter()
                .all(|s| exe.with_file_name("node_modules/npm/bin").join(s).is_file()))
}

fn active(dir: &Path, name: &str) -> Option<PathBuf> {
    let id = fs::read_to_string(dir.join("current")).ok()?;
    if !id.starts_with("v-") || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
        return None;
    }
    let exe = dir.join(id).join(format!("{name}.exe"));
    complete(&exe, name).then_some(exe)
}

fn due(exe: &Path) -> bool {
    !fs::metadata(exe)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|age| age < WEEK))
}

fn idle(exe: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    options.write(true).open(exe)
}

fn runtime_files(exe: &Path) -> impl Iterator<Item = PathBuf> {
    std::iter::once(exe.to_owned())
        .chain((exe.file_name() == Some("uv.exe".as_ref())).then(|| exe.with_file_name("uvx.exe")))
}

fn idle_runtime(exe: &Path) -> std::io::Result<Vec<fs::File>> {
    runtime_files(exe).map(|p| idle(&p)).collect()
}

fn matches_version(exe: &Path, version: &str, cwd: &Path) -> Result<bool> {
    for path in runtime_files(exe) {
        let out = Command::new(&path)
            .arg("--version")
            .current_dir(cwd)
            .env_remove("NODE_OPTIONS")
            .env_remove("BUN_OPTIONS")
            .output()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let matches = match path.file_stem().and_then(|s| s.to_str()) {
            Some(tool @ ("uv" | "uvx")) => text.split_whitespace().take(2).eq([tool, version]),
            _ => text.trim().trim_start_matches('v') == version,
        };
        if !out.status.success() || !matches {
            return Ok(false);
        }
    }
    Ok(true)
}

fn install(
    dir: &Path,
    name: &str,
    previous: Option<&Path>,
    release: Release,
    archive: &Path,
) -> Result<PathBuf> {
    if digest(archive)? != release.sha {
        return Err(format!("{name} archive checksum mismatch").into());
    }
    let stage = tempfile::Builder::new()
        .prefix("v-")
        .rand_bytes(INSTALL_ID_LEN)
        .tempdir_in(dir)?;
    let tar = PathBuf::from(env::var_os("SystemRoot").ok_or("Missing SystemRoot")?)
        .join("System32/tar.exe");
    let mut unpack = Command::new(tar);
    unpack.arg("-xf").arg(archive).arg("-C").arg(stage.path());
    if release.folder.is_empty() {
        unpack.args(["uv.exe", "uvx.exe"]);
    } else {
        unpack.arg("--strip-components=1").arg(&release.folder);
    }
    let status = unpack.stdin(Stdio::null()).stdout(Stdio::null()).status()?;
    let exe = stage.path().join(format!("{name}.exe"));
    if !status.success() || !complete(&exe, name) {
        return Err(format!("Incomplete {name} archive").into());
    }
    if !matches_version(&exe, &release.version, stage.path())? {
        return Err(format!("Unexpected {name} version").into());
    }
    idle(&exe)?.set_modified(SystemTime::now())?;
    // Check again after downloading. A busy installation stays selected.
    let _idle = previous.map(idle_runtime).transpose()?;
    save_atomic(
        &dir.join("current"),
        stage.path().file_name().unwrap().to_str().unwrap(),
    )?;
    let _ = stage.keep();
    Ok(exe)
}

// Called under install.lock, after the old executable handle has been released.
fn cleanup_versions(dir: &Path, name: &str, selected: &Path) {
    if active(dir, name).as_deref() != Some(selected) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let id = entry.file_name();
        let Some(id) = id.to_str() else { continue };
        let Some(suffix) = id
            .strip_prefix("v-")
            .or_else(|| id.strip_prefix("retired-"))
        else {
            continue;
        };
        if suffix.len() != INSTALL_ID_LEN
            || !suffix.bytes().all(|c| c.is_ascii_alphanumeric())
            || selected
                .parent()
                .is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
            || !entry.file_type().is_ok_and(|t| t.is_dir())
        {
            continue;
        }
        #[cfg(windows)]
        if !entry
            .metadata()
            .is_ok_and(|m| std::os::windows::fs::MetadataExt::file_attributes(&m) & 0x400 == 0)
        {
            continue;
        }
        // A partial deletion can leave files even after the executable is gone.
        let retired = dir.join(format!("retired-{suffix}"));
        if id.starts_with("v-") {
            let exe = path.join(format!("{name}.exe"));
            if idle_runtime(&exe).is_err() || fs::rename(&path, &retired).is_err() {
                continue;
            }
        }
        let _ = fs::remove_dir_all(retired);
    }
}

fn ensure_at(
    dir: &Path,
    name: &str,
    lookup: impl FnOnce(&str, &Path) -> Result<Release>,
) -> Result<PathBuf> {
    let current = active(dir, name);
    if let Some(exe) = &current
        && (!due(exe) || idle_runtime(exe).is_err())
    {
        return Ok(exe.clone());
    }
    fs::create_dir_all(dir)?;
    let guard = lock(&dir.join("install.lock"))?;
    if let Some(exe) = current {
        if guard.try_lock().is_err() {
            return Ok(exe);
        }
    } else {
        guard.lock()?
    }
    let current = active(dir, name);
    if let Some(exe) = &current
        && (!due(exe) || idle_runtime(exe).is_err())
    {
        return Ok(exe.clone());
    }
    let attempt = (|| -> Result<PathBuf> {
        let work = tempfile::tempdir_in(dir)?;
        let release = lookup(name, work.path())?;
        if let Some(exe) = &current
            && matches_version(exe, &release.version, work.path())?
        {
            idle(exe)?.set_modified(SystemTime::now())?;
            return Ok(exe.clone());
        }
        let archive = work.path().join("download.zip");
        fetch(&release.url, &archive, "268435456")?;
        install(dir, name, current.as_deref(), release, &archive)
    })();
    if let Ok(selected) = &attempt {
        cleanup_versions(dir, name, selected);
    }
    attempt.or_else(|e| current.ok_or(e))
}

pub fn ensure(name: &str) -> Result<PathBuf> {
    let engine = if name == "uvx" { "uv" } else { name };
    let exe = ensure_at(&root().join("runtimes").join(engine), engine, latest)?;
    Ok(exe.with_file_name(format!("{name}.exe")))
}

pub fn environment(
    cmd: &mut Command,
    catalog: &crate::Catalog,
    primary: &Path,
    companion: Option<&Path>,
) -> Result<()> {
    let dir = root();
    let base = cmd
        .get_envs()
        .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
        .and_then(|(_, v)| v.map(|v| v.to_owned()))
        .or_else(|| env::var_os("PATH"))
        .unwrap_or_default();
    let mut paths = Vec::new();
    for name in ["node", "bun", "uv"] {
        let base = dir.join("runtimes").join(name);
        let known = std::iter::once(primary)
            .chain(companion)
            .find(|p| p.starts_with(&base));
        let registered = |key: &str| {
            catalog
                .tools
                .get(key)
                .is_some_and(|t| catalog.private_engine(key, &t.search_path))
        };
        if let Some(exe) = known {
            paths.push(exe.parent().unwrap().to_owned());
        } else if registered(name) || (name == "uv" && registered("uvx")) {
            paths.push(ensure(name)?.parent().unwrap().to_owned());
        }
    }
    if paths.is_empty() {
        return Ok(());
    }
    paths.extend(env::split_paths(&base));
    cmd.env("PATH", env::join_paths(paths)?)
        .env("UV_CACHE_DIR", dir.join("cache").join("uv"))
        .env("NPM_CONFIG_CACHE", dir.join("cache").join("npm"))
        .env("BUN_INSTALL_CACHE_DIR", dir.join("cache").join("bun"))
        .env(
            "BUN_RUNTIME_TRANSPILER_CACHE_PATH",
            dir.join("cache").join("transpiler"),
        );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uv_requires_both_files_and_defers_when_uvx_is_busy() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let base = dir.path().join("v-uv1234");
        fs::create_dir(&base)?;
        fs::write(dir.path().join("current"), "v-uv1234")?;
        let uv = base.join("uv.exe");
        fs::write(&uv, b"fixture")?;
        assert!(active(dir.path(), "uv").is_none());
        fs::write(base.join("uvx.exe"), b"fixture")?;
        assert_eq!(active(dir.path(), "uv").as_ref(), Some(&uv));
        idle(&uv)?.set_modified(SystemTime::now() - WEEK)?;
        #[cfg(windows)]
        {
            let _busy = fs::File::open(base.join("uvx.exe"))?;
            assert_eq!(ensure_at(dir.path(), "uv", |_, _| panic!("busy pair"))?, uv);
        }
        assert_eq!(
            ensure_at(dir.path(), "uv", |_, _| Err("offline".into()))?,
            uv
        );
        Ok(())
    }
    #[test]
    fn cleanup_preserves_selected_busy_and_unrelated_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        for id in [
            "v-abc123",
            "v-def456",
            "v-other",
            "v-xyz789",
            "retired-old123",
        ] {
            fs::create_dir(root.join(id))?;
            fs::write(root.join(id).join("data"), b"keep")?;
        }
        let selected = root.join("v-abc123/bun.exe");
        let old = root.join("v-def456/bun.exe");
        fs::write(&selected, b"new")?;
        fs::write(&old, b"old")?;
        fs::write(root.join("current"), "v-def456")?;
        cleanup_versions(root, "bun", &selected);
        assert!(old.exists());
        fs::write(root.join("current"), "v-abc123")?;
        #[cfg(windows)]
        {
            let _busy = fs::File::open(&old)?;
            cleanup_versions(root, "bun", &selected);
            assert!(old.exists());
        }
        cleanup_versions(root, "bun", &selected);
        assert!(selected.exists());
        assert!(!root.join("v-def456").exists());
        assert!(!root.join("retired-def456").exists());
        assert!(!root.join("retired-old123").exists());
        assert!(root.join("v-other/data").exists());
        assert!(root.join("v-xyz789/data").exists());
        Ok(())
    }
    #[test]
    fn only_due_idle_engines_check_and_failures_preserve_current() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let file = root.join("v-original/bun.exe");
        fs::create_dir(file.parent().unwrap())?;
        fs::write(&file, b"original")?;
        fs::write(root.join("current"), "v-original")?;
        assert_eq!(
            ensure_at(root, "bun", |_, _| panic!("premature update"))?,
            file
        );
        let last = SystemTime::now() - WEEK - Duration::from_secs(2);
        idle(&file)?.set_modified(last)?;
        #[cfg(windows)]
        {
            let _busy = fs::File::open(&file)?;
            assert_eq!(ensure_at(root, "bun", |_, _| panic!("busy update"))?, file);
        }
        let mut attempted = false;
        assert_eq!(
            ensure_at(root, "bun", |_, _| {
                attempted = true;
                Err("offline".into())
            })?,
            file
        );
        assert!(attempted && due(&file));
        let broken = root.join("incomplete.zip");
        fs::write(&broken, b"truncated")?;
        let release = Release {
            version: "1.0.0".into(),
            url: String::new(),
            sha: "sha256:incorrect".into(),
            folder: "bun-windows-x64".into(),
        };
        assert!(install(root, "bun", Some(&file), release, &broken).is_err());
        assert_eq!(active(root, "bun").unwrap(), file);
        assert_eq!(fs::read(file)?, b"original");
        Ok(())
    }
}
