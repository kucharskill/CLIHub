//! Release metadata and environment for the built-in Windows tools.
use crate::{Result, http::fetch, metadata::lock};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};

pub const WEEK: Duration = Duration::from_secs(7 * 86400);
const CACHE_DAYS: u64 = 3;

const NODE: &str = "https://nodejs.org/dist";
const BUN_API: &str = "https://api.github.com/repos/oven-sh/bun/releases/latest";

pub(crate) fn root() -> PathBuf {
    let temp = crate::launcher::native_path(env::temp_dir());
    // A nested invocation inherits our child temp. Never infer ownership from
    // the directory name alone or follow a marker pointing elsewhere.
    if temp.ends_with(Path::new(crate::exe_name()).join("temp"))
        && env::var_os("CLI_HUB_TEMP").map(PathBuf::from).as_deref() == Some(temp.as_path())
    {
        return temp.parent().unwrap().to_owned();
    }
    temp.join(crate::exe_name())
}

pub const NAMES: [&str; 4] = ["node", "bun", "uv", "curl"];
pub fn source(name: &str) -> Option<&'static str> {
    match name {
        "node" => Some("https://nodejs.org/dist/index.json"),
        "bun" => {
            Some("https://github.com/oven-sh/bun/releases/latest/download/bun-windows-x64.zip")
        }
        "uv" => Some(
            "https://github.com/astral-sh/uv/releases/latest/download/uv-x86_64-pc-windows-msvc.zip",
        ),
        "curl" => Some("https://curl.se/windows/latest.cgi?p=win64-mingw.zip.txt"),
        _ => None,
    }
}
pub struct Release {
    pub version: String,
    pub url: String,
    pub sha: String,
    pub folder: String,
}

fn curl_release(line: &str) -> Result<Release> {
    let (build, sha) = line
        .trim()
        .strip_prefix("SHA256 (curl-")
        .and_then(|s| s.split_once("-win64-mingw.zip) = "))
        .ok_or("Invalid curl checksum")?;
    let (version, revision) = build.split_once('_').ok_or("Invalid curl build")?;
    if version.split('.').count() != 3
        || !version
            .split('.')
            .chain([revision])
            .all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
        || sha.len() != 64
        || !sha.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err("Invalid curl release".into());
    }
    let folder = format!("curl-{build}-win64-mingw");
    Ok(Release {
        version: version.into(),
        url: format!("https://curl.se/windows/dl-{build}/{folder}.zip"),
        sha: format!("sha256:{sha}"),
        folder,
    })
}

pub fn latest(name: &str, work: &Path) -> Result<Release> {
    let file = work.join("release.json");
    if name == "curl" {
        fetch(
            "https://curl.se/windows/latest.cgi?p=win64-mingw.zip.txt",
            &file,
            4096,
        )?;
        return curl_release(&fs::read_to_string(file)?);
    }
    fetch(
        match name {
            "node" => "https://nodejs.org/dist/index.json",
            "uv" => "https://api.github.com/repos/astral-sh/uv/releases/latest",
            _ => BUN_API,
        },
        &file,
        4194304,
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
        fetch(&format!("{url}/SHASUMS256.txt"), &file, 1048576)?;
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

pub fn complete(exe: &Path, name: &str) -> bool {
    exe.is_file()
        && (name != "curl" || exe.with_file_name("libcurl-x64.dll").is_file())
        && (name != "uv" || exe.with_file_name("uvx.exe").is_file())
        && (name != "node"
            || ["npm-cli.js", "npx-cli.js"]
                .iter()
                .all(|s| exe.with_file_name("node_modules/npm/bin").join(s).is_file()))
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

pub fn idle_runtime(exe: &Path) -> std::io::Result<Vec<fs::File>> {
    runtime_files(exe).map(|p| idle(&p)).collect()
}

pub fn matches_version(exe: &Path, version: &str, cwd: &Path) -> Result<bool> {
    for path in runtime_files(exe) {
        let out = Command::new(&path)
            .arg("--version")
            .current_dir(cwd)
            .env_remove("NODE_OPTIONS")
            .env_remove("BUN_OPTIONS")
            .output()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let matches = match path.file_stem().and_then(|s| s.to_str()) {
            Some(tool @ ("uv" | "uvx" | "curl")) => {
                text.split_whitespace().take(2).eq([tool, version])
            }
            _ => text.trim().trim_start_matches('v') == version,
        };
        if !out.status.success() || !matches {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn plain(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    if std::os::windows::fs::MetadataExt::file_attributes(meta) & 0x400 != 0 {
        return false;
    }
    meta.is_dir() || meta.is_file()
}

pub(crate) fn private_dir(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| plain(&m) && m.is_dir())
}

fn stale(meta: &fs::Metadata) -> bool {
    older_than(meta, CACHE_DAYS)
}

fn older_than(meta: &fs::Metadata, days: u64) -> bool {
    meta.modified().is_ok_and(|t| {
        t.elapsed()
            .is_ok_and(|age| age > Duration::from_secs(days * 86400))
    })
}

// Only delete individual files and empty folders. Never follow reparse points.
fn prune_files(dir: &Path, extension: Option<&str>, days: u64, recursive: bool) {
    let mut pending = vec![dir.to_owned()];
    let mut empty = Vec::new();
    while let Some(folder) = pending.pop() {
        if !private_dir(&folder) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            if !plain(&meta) {
                continue;
            }
            if meta.is_dir() {
                if recursive {
                    if older_than(&meta, days) {
                        empty.push(path.clone());
                    }
                    pending.push(path);
                }
                continue;
            }
            if extension.is_some_and(|ext| path.extension().is_none_or(|s| s != ext))
                || !older_than(&meta, days)
            {
                continue;
            }
            let Ok(file) = idle(&path) else { continue };
            if file
                .metadata()
                .is_ok_and(|m| plain(&m) && older_than(&m, days))
            {
                drop(file);
                let _ = fs::remove_file(path);
            }
        }
    }
    for path in empty.into_iter().rev() {
        if private_dir(&path) {
            let _ = fs::remove_dir(path);
        }
    }
}

fn prune_logs(root: &Path) {
    if !private_dir(root) {
        return;
    }
    let Ok(commands) = fs::read_dir(root) else {
        return;
    };
    for command in commands.flatten() {
        let dir = command.path();
        if private_dir(&dir) {
            prune_files(&dir, Some("jsonl"), CACHE_DAYS, false);
            let _ = fs::remove_dir(dir);
        }
    }
}

// npm removes the entire environment. Skip it on any uncertainty about a descendant.
pub(crate) fn stale_idle_tree(dir: &Path) -> std::io::Result<bool> {
    let mut pending = vec![dir.to_owned()];
    while let Some(path) = pending.pop() {
        let meta = path.symlink_metadata()?;
        if !plain(&meta) || !stale(&meta) {
            return Ok(false);
        }
        if meta.is_dir() {
            for entry in fs::read_dir(path)? {
                pending.push(entry?.path());
            }
        } else {
            let mut options = fs::File::options();
            #[cfg(windows)]
            std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
            options.read(true).open(path)?;
        }
    }
    Ok(true)
}
fn removable_npx(dir: &Path) -> std::io::Result<bool> {
    if !stale_idle_tree(dir)? || !dir.join("node_modules").is_dir() {
        return Ok(false);
    }
    let manifest: serde_json::Value = serde_json::from_slice(&fs::read(dir.join("package.json"))?)?;
    Ok(manifest["_npx"]["packages"]
        .as_array()
        .is_some_and(|p| !p.is_empty()))
}

fn prune_npx(cache: &Path, node: &Path) {
    let root = cache.join("npm").join("_npx");
    if !private_dir(&root) {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let key = entry.file_name();
        let Some(key) = key.to_str() else { continue };
        if key.len() != 16
            || !key.bytes().all(|b| b.is_ascii_hexdigit())
            || !private_dir(&entry.path())
            || !removable_npx(&entry.path()).unwrap_or(false)
        {
            continue;
        }
        // A running Node process can have closed the script it loaded.
        if idle(node).is_err() {
            break;
        }
        let mut cmd = Command::new(node);
        cmd.arg(node.with_file_name("node_modules/npm/bin/npm-cli.js"))
            .args([
                "cache",
                "npx",
                "rm",
                key,
                "--offline",
                "--no-update-notifier",
                "--cache",
            ]);
        run_cleanup(cmd, cache, "npm", "npx");
    }
}

fn cache_environment(cmd: &mut Command, cache: &Path) {
    cmd.env("UV_CACHE_DIR", cache.join("uv"))
        .env("NPM_CONFIG_CACHE", cache.join("npm"))
        .env("BUN_INSTALL_CACHE_DIR", cache.join("bun"))
        .env(
            "BUN_RUNTIME_TRANSPILER_CACHE_PATH",
            cache.join("transpiler"),
        );
}

fn cleanup_caches(cache: &Path, files: &[PathBuf]) {
    if !private_dir(cache) {
        return;
    }
    crate::download::cleanup(&cache.join("downloads"));
    for exe in files {
        let mut cmd = Command::new(exe);
        let name = match exe.file_stem().and_then(|s| s.to_str()) {
            Some("node") => {
                cmd.arg(exe.with_file_name("node_modules/npm/bin/npm-cli.js"))
                    .args([
                        "cache",
                        "verify",
                        "--offline",
                        "--no-update-notifier",
                        "--cache",
                    ]);
                "npm"
            }
            Some("bun") => {
                prune_files(&cache.join("transpiler"), Some("pile"), CACHE_DAYS, false);
                cmd.args(["pm", "cache", "prune", "--max-age"])
                    .arg(CACHE_DAYS.to_string())
                    .arg("--cache-dir");
                "bun"
            }
            Some("uv") => {
                cmd.args(["cache", "prune", "--no-config", "--cache-dir"]);
                "uv"
            }
            _ => continue,
        };
        let dir = cache.join(name);
        if !private_dir(&dir) {
            continue;
        }
        if name == "bun" {
            prune_files(&dir.join(".tmp"), None, CACHE_DAYS, false);
        }
        run_cleanup(cmd, cache, name, name);
        if name == "npm" {
            prune_npx(cache, exe);
        }
    }
}

fn run_cleanup(mut cmd: Command, cache: &Path, directory: &str, name: &str) {
    cache_environment(&mut cmd, cache);
    cmd.arg(cache.join(directory))
        .current_dir(cache)
        .env_remove("NODE_OPTIONS")
        .env_remove("BUN_OPTIONS");
    let _ = writeln!(
        std::io::stderr(),
        "[{}] Cleaning {name} cache...",
        crate::exe_name()
    );
    if !crate::probe::execute(cmd, false, false, None).is_ok_and(|out| out.code == 0) {
        let _ = writeln!(
            std::io::stderr(),
            "[{}] Could not finish {name} cache cleanup.",
            crate::exe_name()
        );
    }
}

fn maintain(dir: &Path, files: &[PathBuf]) -> Result<()> {
    let path = dir.join("maintenance.lock");
    let due = |m: fs::Metadata| {
        m.modified()
            .ok()
            .and_then(|v| v.elapsed().ok())
            .is_none_or(|age| age >= WEEK)
    };
    if path.metadata().is_ok_and(|m| !due(m)) {
        return Ok(());
    }
    let guard = lock(&path)?;
    guard.try_lock()?;
    if !due(guard.metadata()?) {
        return Ok(());
    }
    cleanup_caches(&dir.join("cache"), files);
    prune_logs(&dir.join("logs"));
    prune_files(&dir.join("temp"), None, 14, true);
    guard.set_modified(SystemTime::now())?;
    Ok(())
}

pub struct Engines(pub(crate) Vec<PathBuf>);
impl Engines {
    pub fn installed(data: &crate::Catalog) -> Self {
        let mut files = Vec::new();
        for name in NAMES {
            if let Some(t) = data.tools.get(name)
                && let Ok(path) = crate::download::executable(t)
            {
                files.push(path);
            }
        }
        let _ = maintain(&root(), &files);
        for t in data
            .tools
            .values()
            .filter(|t| t.engine.is_none() && t.download.is_some())
        {
            if let Ok(path) = crate::download::executable(t)
                && !files.iter().any(|p| p.parent() == path.parent())
            {
                files.push(path)
            }
        }
        Self(files)
    }
    pub fn environment(&self, cmd: &mut Command) -> Result<()> {
        let dir = root();
        let temp = dir.join("temp");
        fs::create_dir_all(&temp)?;
        if !private_dir(&dir) || !private_dir(&temp) {
            return Err("Invalid private temporary directory".into());
        }
        cmd.env("TEMP", &temp)
            .env("TMP", &temp)
            .env("CLI_HUB_TEMP", &temp)
            .env("UV_PYTHON_INSTALL_DIR", dir.join("runtimes").join("python"))
            .env("UV_PYTHON_PREFERENCE", "only-managed")
            .env("UV_PYTHON_INSTALL_BIN", "false")
            .env("UV_PYTHON_NO_REGISTRY", "true");
        let base = cmd
            .get_envs()
            .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
            .and_then(|(_, v)| v.map(|v| v.to_owned()))
            .or_else(|| env::var_os("PATH"))
            .unwrap_or_default();
        let mut paths = Vec::new();
        for file in &self.0 {
            let parent = file.parent().unwrap().to_owned();
            if !paths.contains(&parent) {
                paths.push(parent);
            }
        }
        let count = paths.len();
        for dir in env::split_paths(&base).map(crate::launcher::native_path) {
            if !paths[..count].contains(&dir) {
                paths.push(dir);
            }
        }
        cmd.env("PATH", env::join_paths(paths)?);
        cache_environment(cmd, &dir.join("cache"));
        Ok(())
    }
}

pub fn active_node() -> Result<PathBuf> {
    crate::download::executable(&crate::Tool {
        command: "node".into(),
        engine: Some("node"),
        download: source("node").map(String::from),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn curl_checks_build_and_digest() {
        let hash = "a".repeat(64);
        let line = format!("SHA256 (curl-8.1.0_2-win64-mingw.zip) = {hash}");
        let r = curl_release(&line).unwrap();
        assert_eq!(r.version, "8.1.0");
        assert_eq!(r.sha, format!("sha256:{hash}"));
        assert!(r.url.ends_with("/dl-8.1.0_2/curl-8.1.0_2-win64-mingw.zip"));
        assert!(curl_release(&line.replace("_2", "_../")).is_err());
        assert!(curl_release(&line[..line.len() - 1]).is_err());
    }
    #[test]
    fn prune_only_old_idle_cache_files() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        for (name, days) in [
            ("stale.pile", 4),
            ("fresh.pile", 2),
            ("keep.txt", 4),
            ("locked.pile", 4),
        ] {
            let file = dir.join(name);
            fs::write(&file, b"data")?;
            idle(&file)?.set_modified(SystemTime::now() - Duration::from_secs(days * 86400))?;
        }
        fs::create_dir(dir.join("folder.pile"))?;
        #[cfg(windows)]
        let _busy = fs::File::open(dir.join("locked.pile"))?;
        prune_files(dir, Some("pile"), CACHE_DAYS, false);
        assert!(!dir.join("stale.pile").exists());
        for name in ["fresh.pile", "keep.txt", "folder.pile"] {
            assert!(dir.join(name).exists());
        }
        #[cfg(windows)]
        assert!(dir.join("locked.pile").exists());
        Ok(())
    }
    #[test]
    fn log_cleanup_keeps_recent_busy_and_unrelated_files() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let logs = tmp.path().join("logs");
        fs::create_dir_all(logs.join("tool"))?;
        fs::create_dir_all(logs.join("_chub"))?;
        for (name, seconds) in [
            ("tool/recent.jsonl", 72 * 3600 - 60),
            ("tool/busy.jsonl", 72 * 3600 + 1),
            ("tool/old.txt", 72 * 3600 + 1),
            ("_chub/old.jsonl", 72 * 3600 + 1),
        ] {
            let path = logs.join(name);
            fs::write(&path, b"{}")?;
            idle(&path)?.set_modified(SystemTime::now() - Duration::from_secs(seconds))?;
        }
        #[cfg(windows)]
        let busy = fs::File::open(logs.join("tool/busy.jsonl"))?;
        prune_logs(&logs);
        assert!(!logs.join("_chub").exists());
        assert!(logs.join("tool/recent.jsonl").exists());
        assert!(logs.join("tool/old.txt").exists());
        #[cfg(windows)]
        {
            assert!(logs.join("tool/busy.jsonl").exists());
            drop(busy);
            prune_logs(&logs);
            assert!(!logs.join("tool/busy.jsonl").exists());
        }
        Ok(())
    }
    #[test]
    fn child_temp_retains_recent_and_busy_files() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("temp");
        let sub = root.join("tool/results");
        fs::create_dir_all(&sub)?;
        for (name, days) in [("old", 15), ("recent", 13), ("busy", 16)] {
            let file = sub.join(name);
            fs::write(&file, b"data")?;
            idle(&file)?.set_modified(SystemTime::now() - Duration::from_secs(days * 86400))?;
        }
        #[cfg(windows)]
        let _busy = fs::File::open(sub.join("busy"))?;
        prune_files(&root, None, 14, true);
        assert!(!sub.join("old").exists());
        assert!(sub.join("recent").exists());
        #[cfg(windows)]
        assert!(sub.join("busy").exists());
        Ok(())
    }
    #[test]
    fn uv_requires_both_files_and_defers_when_uvx_is_busy() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let dir = dir.path().join("uv");
        let base = dir.join("v-uv1234");
        fs::create_dir_all(&base)?;
        fs::write(dir.join("current"), "v-uv1234")?;
        let uv = base.join("uv.exe");
        fs::write(&uv, b"fixture")?;
        assert!(!complete(&uv, "uv"));
        fs::write(base.join("uvx.exe"), b"fixture")?;
        assert!(complete(&uv, "uv"));
        #[cfg(windows)]
        {
            let _busy = fs::File::open(base.join("uvx.exe"))?;
            assert!(idle_runtime(&uv).is_err());
        }
        Ok(())
    }
    #[test]
    fn npx_requires_an_old_idle_package_tree() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let modules = root.join("node_modules");
        let script = modules.join("cli.js");
        let manifest = root.join("package.json");
        fs::create_dir(&modules)?;
        fs::write(&manifest, br#"{"_npx":{"packages":["example"]}}"#)?;
        fs::write(&script, b"example")?;
        let old = SystemTime::now() - WEEK;
        for path in [root, &modules, &manifest] {
            let mut opts = fs::File::options();
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                opts.custom_flags(0x02000000).access_mode(0x100);
            }
            opts.read(true).open(path)?.set_modified(old)?;
        }
        assert!(!removable_npx(root)?);
        idle(&script)?.set_modified(old)?;
        assert!(removable_npx(root)?);
        #[cfg(windows)]
        {
            let _busy = fs::File::open(&script)?;
            assert!(!removable_npx(root).unwrap_or(false));
        }
        fs::write(&manifest, b"{}")?;
        idle(&manifest)?.set_modified(old)?;
        assert!(!removable_npx(root)?);
        Ok(())
    }
    #[test]
    fn maintenance_uses_one_weekly_clock_without_installing_engines() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        maintain(root, &[])?;
        let clock = root.join("maintenance.lock");
        let before = clock.metadata()?.modified()?;
        maintain(root, &[])?;
        assert_eq!(clock.metadata()?.modified()?, before);
        idle(&clock)?.set_modified(SystemTime::now() - WEEK)?;
        maintain(root, &[])?;
        assert!(clock.metadata()?.modified()?.elapsed()? < WEEK);
        assert!(!root.join("runtimes").exists());
        Ok(())
    }
}
