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
const NODE: &str = "https://nodejs.org/dist";
const BUN: &str = "https://github.com/oven-sh/bun/releases/download";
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
        if name == "node" {
            "https://nodejs.org/dist/index.json"
        } else {
            BUN_API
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
        let folder = "bun-windows-x64";
        let sha = json["assets"]
            .as_array()
            .and_then(|assets| assets.iter().find(|a| a["name"] == "bun-windows-x64.zip"))
            .and_then(|a| a["digest"].as_str())
            .ok_or("Missing Bun checksum")?;
        (
            folder.to_owned(),
            format!("{BUN}/bun-v{version}/{folder}.zip"),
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
    let stage = tempfile::Builder::new().prefix("v-").tempdir_in(dir)?;
    let tar = PathBuf::from(env::var_os("SystemRoot").ok_or("Missing SystemRoot")?)
        .join("System32/tar.exe");
    let status = Command::new(tar)
        .args(["-xf"])
        .arg(archive)
        .arg("-C")
        .arg(stage.path())
        .arg("--strip-components=1")
        .arg(&release.folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()?;
    let exe = stage.path().join(format!("{name}.exe"));
    if !status.success() || !complete(&exe, name) {
        return Err(format!("Incomplete {name} archive").into());
    }
    let result = Command::new(&exe)
        .arg("--version")
        .current_dir(stage.path())
        .env_remove("NODE_OPTIONS")
        .env_remove("BUN_OPTIONS")
        .output()?;
    if !result.status.success()
        || String::from_utf8_lossy(&result.stdout)
            .trim()
            .trim_start_matches('v')
            != release.version
    {
        return Err(format!("Unexpected {name} version").into());
    }
    idle(&exe)?.set_modified(SystemTime::now())?;
    // Check again after downloading. A busy installation stays selected.
    let _idle = previous.map(idle).transpose()?;
    save_atomic(
        &dir.join("current"),
        stage.path().file_name().unwrap().to_str().unwrap(),
    )?;
    let _ = stage.keep();
    Ok(exe)
}

fn ensure_at(
    dir: &Path,
    name: &str,
    lookup: impl FnOnce(&str, &Path) -> Result<Release>,
) -> Result<PathBuf> {
    let current = active(dir, name);
    if let Some(exe) = &current
        && (!due(exe) || idle(exe).is_err())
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
        && (!due(exe) || idle(exe).is_err())
    {
        return Ok(exe.clone());
    }
    let attempt = (|| -> Result<PathBuf> {
        let work = tempfile::tempdir_in(dir)?;
        let release = lookup(name, work.path())?;
        if let Some(exe) = &current {
            let out = Command::new(exe)
                .arg("--version")
                .current_dir(work.path())
                .env_remove("NODE_OPTIONS")
                .env_remove("BUN_OPTIONS")
                .output()?;
            if out.status.success()
                && String::from_utf8_lossy(&out.stdout)
                    .trim()
                    .trim_start_matches('v')
                    == release.version
            {
                idle(exe)?.set_modified(SystemTime::now())?;
                return Ok(exe.clone());
            }
        }
        let archive = work.path().join("download.zip");
        fetch(&release.url, &archive, "268435456")?;
        install(dir, name, current.as_deref(), release, &archive)
    })();
    attempt.or_else(|e| current.ok_or(e))
}

pub fn ensure(name: &str) -> Result<PathBuf> {
    ensure_at(&root().join("runtimes").join(name), name, latest)
}

pub fn environment(cmd: &mut Command, node: &Path, bun: Option<&Path>) -> Result<()> {
    let dir = root();
    let base = cmd
        .get_envs()
        .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
        .and_then(|(_, v)| v.map(|v| v.to_owned()))
        .or_else(|| env::var_os("PATH"))
        .unwrap_or_default();
    let mut paths = vec![node.parent().unwrap().to_owned()];
    let existing = if bun.is_none() {
        active(&dir.join("runtimes").join("bun"), "bun")
    } else {
        None
    };
    if let Some(b) = bun.or(existing.as_deref()) {
        paths.push(b.parent().unwrap().to_owned())
    }
    paths.extend(env::split_paths(&base));
    cmd.env("PATH", env::join_paths(paths)?)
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
