//! Private Windows runtimes. The executable mtime is the only update clock.
use crate::{Result, http::fetch, metadata::lock, save_atomic, update::digest};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime},
};

const WEEK: Duration = Duration::from_secs(7 * 86400);
const CACHE_DAYS: u64 = 3;
const INSTALL_ID_LEN: usize = 6;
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

struct Release {
    version: String,
    url: String,
    sha: String,
    folder: String,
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

fn latest(name: &str, work: &Path) -> Result<Release> {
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

fn complete(exe: &Path, name: &str) -> bool {
    exe.is_file()
        && (name != "curl" || exe.with_file_name("libcurl-x64.dll").is_file())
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

fn install(
    dir: &Path,
    name: &str,
    previous: Option<&Path>,
    release: Release,
    archive: &Path,
    clock: bool,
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
    if name == "curl" {
        unpack
            .arg("--strip-components=2")
            .arg(format!("{}/bin/curl.exe", release.folder))
            .arg(format!("{}/bin/libcurl-x64.dll", release.folder));
    } else if release.folder.is_empty() {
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
    if name == "curl" {
        fs::write(stage.path().join("archive.sha256"), &release.sha)?;
    }
    // Newly switched files must not advance the clock before the set is ready.
    if clock {
        idle(&exe)?.set_modified(SystemTime::now() - WEEK)?;
    }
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
                .and_then(Path::file_name)
                .is_some_and(|folder| folder.eq_ignore_ascii_case(id))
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
            // A repaired installation may be missing one of its executables.
            let mut recognized =
                name == "node" && path.join("node_modules/npm/bin/npm-cli.js").is_file();
            let busy = runtime_files(&exe).any(|p| match idle(&p) {
                Ok(_) => {
                    recognized = true;
                    false
                }
                Err(e) => e.kind() != std::io::ErrorKind::NotFound,
            });
            if busy || !recognized || fs::rename(&path, &retired).is_err() {
                continue;
            }
        }
        let _ = fs::remove_dir_all(retired);
    }
}

fn refresh(dir: &Path, name: &str, current: Option<&Path>, clock: bool) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let work = tempfile::tempdir_in(dir)?;
    let release = latest(name, work.path())?;
    if let Some(exe) = current
        && (name != "curl"
            || fs::read_to_string(exe.with_file_name("archive.sha256"))
                .is_ok_and(|s| s == release.sha))
        && matches_version(exe, &release.version, work.path())?
    {
        return Ok(exe.to_owned());
    }
    let archive = work.path().join("download.zip");
    fetch(&release.url, &archive, 268435456)?;
    install(dir, name, current, release, &archive, clock)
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

fn cleanup_caches(cache: &Path, files: &[Option<PathBuf>]) {
    if !private_dir(cache) {
        return;
    }
    crate::download::cleanup(&cache.join("downloads"));
    for exe in files.iter().flatten() {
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

fn prepare_at(
    root: &Path,
    names: &[&str],
    mut update: impl FnMut(&Path, &str, Option<&Path>, bool) -> Result<PathBuf>,
) -> Result<Vec<PathBuf>> {
    let Some(clock) = names.first() else {
        return Ok(Vec::new());
    };
    let read = || {
        names
            .iter()
            .map(|name| active(&root.join(name), name))
            .collect::<Vec<_>>()
    };
    let mut files = read();
    let complete = files.iter().all(Option::is_some);
    if complete && !due(files[0].as_ref().unwrap()) {
        return Ok(files.into_iter().flatten().collect());
    }
    // Serialize the entire set using the clock runtime's existing lock.
    let dir = root.join(clock);
    fs::create_dir_all(&dir)?;
    let guard = lock(&dir.join("install.lock"))?;
    if complete && guard.try_lock().is_err() {
        // A concurrent weekly maintenance pass can replace the selected files
        // and prune their caches. Join readers only after the writer finishes.
        guard.lock_shared()?;
        return Ok(read().into_iter().flatten().collect());
    } else if !complete {
        guard.lock()?;
    }
    files = read();
    let weekly = files[0].as_deref().is_none_or(due);
    // Avoid rechecking the other runtimes on every launch while one is busy.
    if weekly
        && files.iter().all(Option::is_some)
        && files.iter().flatten().any(|exe| idle_runtime(exe).is_err())
    {
        return Ok(files.into_iter().flatten().collect());
    }
    let mut success = true;
    // Switch the clock executable last. A failed or deferred check stays due.
    for (name, file) in names.iter().zip(&mut files).rev() {
        if let Some(exe) = file {
            if !weekly {
                continue;
            }
            if idle_runtime(exe).is_err() {
                success = false;
                continue;
            }
        }
        let dir = root.join(name);
        match update(&dir, name, file.as_deref(), name == clock) {
            Ok(selected) => {
                cleanup_versions(&dir, name, &selected);
                *file = Some(selected);
            }
            Err(_) if file.is_some() => success = false,
            Err(e) => return Err(e),
        }
    }
    if weekly && success {
        if let Some(parent) = root
            .parent()
            .filter(|parent| root.ends_with("runtimes") && private_dir(parent))
        {
            cleanup_caches(&parent.join("cache"), &files);
            prune_logs(&parent.join("logs"));
            prune_files(&parent.join("temp"), None, 14, true);
        }
        if let Ok(handle) = idle(files[0].as_ref().unwrap()) {
            let _ = handle.set_modified(SystemTime::now());
        }
    }
    Ok(files.into_iter().flatten().collect())
}

pub struct Engines(Vec<PathBuf>);

impl Engines {
    pub fn prepare() -> Result<Self> {
        Ok(Self(prepare_at(
            &root().join("runtimes"),
            &["node", "bun", "uv", "curl"],
            refresh,
        )?))
    }

    pub fn file(&self, name: &str) -> Result<PathBuf> {
        let engine = if name == "uvx" { "uv" } else { name };
        self.0
            .iter()
            .find(|p| p.file_stem() == Some(engine.as_ref()))
            .map(|p| p.with_file_name(format!("{name}.exe")))
            .ok_or_else(|| format!("Missing private runtime {name}").into())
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
        if self.0.is_empty() {
            return Ok(());
        }

        let base = cmd
            .get_envs()
            .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
            .and_then(|(_, v)| v.map(|v| v.to_owned()))
            .or_else(|| env::var_os("PATH"))
            .unwrap_or_default();
        let mut paths = self
            .0
            .iter()
            .map(|p| p.parent().unwrap().to_owned())
            .collect::<Vec<_>>();
        paths.extend(env::split_paths(&base).map(crate::launcher::native_path));
        cmd.env("PATH", env::join_paths(paths)?);
        cache_environment(cmd, &dir.join("cache"));
        Ok(())
    }
}

pub fn active_node() -> Result<PathBuf> {
    active(&root().join("runtimes/node"), "node")
        .ok_or_else(|| "Missing prepared Node.js runtime".into())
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
    fn one_clock_controls_all_runtimes_and_only_advances_on_success() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = &tmp.path().join("runtimes");
        let cache = tmp.path().join("cache/transpiler");
        fs::create_dir_all(&cache)?;
        let stale = cache.join("old.pile");
        fs::write(&stale, b"old")?;
        idle(&stale)?.set_modified(SystemTime::now() - WEEK)?;
        let names = ["node", "bun", "uv"];
        let old = SystemTime::now() - WEEK - Duration::from_secs(10);
        for name in names {
            let dir = root.join(name);
            let folder = dir.join("v-abc123");
            fs::create_dir_all(&folder)?;
            fs::write(dir.join("current"), "v-abc123")?;
            let exe = folder.join(format!("{name}.exe"));
            fs::write(&exe, b"test")?;
            if name != "node" {
                idle(&exe)?.set_modified(old)?;
            }
        }
        let npm = root.join("node/v-abc123/node_modules/npm/bin");
        fs::create_dir_all(&npm)?;
        for bin in ["npm-cli.js", "npx-cli.js"] {
            fs::write(npm.join(bin), b"test")?;
        }
        let uvx = root.join("uv/v-abc123/uvx.exe");
        let node = root.join("node/v-abc123/node.exe");
        let start = fs::metadata(&node)?.modified()?;
        let broken = root.join("uv/v-old123");
        fs::create_dir(&broken)?;
        fs::write(broken.join("uv.exe"), b"old")?;
        let mut calls = Vec::new();
        prepare_at(root, &names, |_, name, current, clock| {
            calls.push(name.to_owned());
            assert!(current.is_none() && !clock);
            fs::write(&uvx, b"test")?;
            Ok(uvx.with_file_name("uv.exe"))
        })?;
        assert_eq!(calls, ["uv"]);
        assert!(stale.exists());
        assert!(!broken.exists());
        assert_eq!(fs::metadata(&node)?.modified()?, start);
        prepare_at(root, &names, |_, _, _, _| {
            panic!("secondary mtime triggered update")
        })?;
        idle(&node)?.set_modified(old)?;
        let before = fs::metadata(&node)?.modified()?;
        #[cfg(windows)]
        {
            let _busy = fs::File::open(&uvx)?;
            prepare_at(root, &names, |_, _, _, _| panic!("busy group"))?;
            assert_eq!(fs::metadata(&node)?.modified()?, before);
        }
        for offline in [true, false] {
            calls.clear();
            prepare_at(root, &names, |_, name, current, clock| {
                calls.push(name.to_owned());
                assert_eq!(clock, name == "node");
                if offline && name == "bun" {
                    return Err("offline".into());
                }
                Ok(current.unwrap().to_owned())
            })?;
            calls.sort();
            assert_eq!(calls, ["bun", "node", "uv"]);
            assert_eq!(due(&node), offline);
            assert_eq!(stale.exists(), offline);
            if offline {
                assert_eq!(fs::metadata(&node)?.modified()?, before);
            }
        }
        fs::write(&stale, b"old")?;
        idle(&stale)?.set_modified(old)?;
        prepare_at(root, &names, |_, _, _, _| panic!("repeat update"))?;
        assert!(stale.exists());
        Ok(())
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
        assert!(active(&dir, "uv").is_none());
        fs::write(base.join("uvx.exe"), b"fixture")?;
        assert_eq!(active(&dir, "uv").as_ref(), Some(&uv));
        idle(&uv)?.set_modified(SystemTime::now() - WEEK)?;
        #[cfg(windows)]
        {
            let _busy = fs::File::open(base.join("uvx.exe"))?;
            assert_eq!(
                prepare_at(dir.parent().unwrap(), &["uv"], |_, _, _, _| panic!(
                    "busy pair"
                ))?,
                std::slice::from_ref(&uv)
            );
        }
        assert_eq!(
            prepare_at(dir.parent().unwrap(), &["uv"], |_, _, _, _| Err(
                "offline".into()
            ))?,
            [uv]
        );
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
        let root = &dir.path().join("bun");
        let file = root.join("v-original/bun.exe");
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(&file, b"original")?;
        fs::write(root.join("current"), "v-original")?;
        assert_eq!(
            prepare_at(dir.path(), &["bun"], |_, _, _, _| panic!(
                "premature update"
            ))?,
            std::slice::from_ref(&file)
        );
        let last = SystemTime::now() - WEEK - Duration::from_secs(2);
        idle(&file)?.set_modified(last)?;
        #[cfg(windows)]
        {
            let _busy = fs::File::open(&file)?;
            assert_eq!(
                prepare_at(dir.path(), &["bun"], |_, _, _, _| panic!("busy update"))?,
                std::slice::from_ref(&file)
            );
        }
        let mut attempted = false;
        assert_eq!(
            prepare_at(dir.path(), &["bun"], |_, _, _, _| {
                attempted = true;
                Err("offline".into())
            })?,
            std::slice::from_ref(&file)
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
        assert!(install(root, "bun", Some(&file), release, &broken, false).is_err());
        assert_eq!(active(root, "bun").unwrap(), file);
        assert_eq!(fs::read(file)?, b"original");
        Ok(())
    }
}
