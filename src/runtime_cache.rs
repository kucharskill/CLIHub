use crate::{
    Result,
    metadata::{hash, lock},
    save_atomic,
};
use serde::{Deserialize, Serialize};
use std::{env, fs, path::PathBuf, process::Command};

#[derive(Serialize, Deserialize)]
struct Record {
    checked: i64,
    prepared: Option<jiff::Timestamp>,
    #[serde(default)]
    bun: bool,
    bin: PathBuf,
    gyp: Option<PathBuf>,
    entry: PathBuf,
    version: String,
}

pub fn package(cmd: &Command, index: usize) -> Result<&str> {
    cmd.get_args()
        .nth(index)
        .and_then(|v| v.to_str())
        .and_then(|s| s.strip_suffix("@latest"))
        .ok_or_else(|| "Missing npx package".into())
}

pub fn key(cmd: &Command, index: usize) -> Result<String> {
    Ok(hash(package(cmd, index)?))
}
fn location(key: &str) -> PathBuf {
    crate::engines::root()
        .join("runtime")
        .join(format!("{key}.json"))
}

pub fn prepared(cmd: &Command, index: usize) -> Option<jiff::Timestamp> {
    let r = read(&location(&key(cmd, index).ok()?))?;
    Some(r.prepared.unwrap_or(jiff::Timestamp::UNIX_EPOCH))
}

pub fn last_check(cmd: &Command, index: usize) -> Option<i64> {
    let file = location(&key(cmd, index).ok()?);
    let record: Record = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
    record.entry.is_file().then_some(record.checked)
}

pub(crate) fn due(modified: std::time::SystemTime) -> bool {
    !modified.elapsed().is_ok_and(|age| age.as_secs() < 600)
}

fn read(file: &std::path::Path) -> Option<Record> {
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}

pub(crate) fn schedule(
    path: &std::path::Path,
    key: &str,
    name: &str,
    due: impl Fn(std::time::SystemTime) -> bool,
) -> Result<()> {
    if path
        .metadata()
        .and_then(|m| m.modified())
        .is_ok_and(|t| !due(t))
    {
        return Ok(());
    }
    let guard = lock(path)?;
    guard.try_lock()?;
    if !due(guard.metadata()?.modified()?) {
        return Ok(());
    }
    // The worker rechecks the timestamp under this same lock before contacting npm.
    drop(guard);
    let mut worker = Command::new(env::current_exe()?);
    worker.args(["--internal-runtime", name, key]);
    crate::background(worker)
}

pub fn check(
    registry: &crate::metadata::Registry<'_>,
    target: &str,
    package: &str,
    expected: Option<&str>,
    latest: impl FnOnce() -> Result<String>,
) -> Result<()> {
    let key = hash(package);
    let file = location(&key);
    fs::create_dir_all(file.parent().unwrap())?;
    let guard = lock(&file.with_extension("lock"))?;
    if let Some(expected) = expected {
        guard.try_lock()?;
        if expected != key || !due(guard.metadata()?.modified()?) || !file.is_file() {
            return Ok(());
        }
    } else {
        guard.lock()?;
    }
    guard.set_modified(std::time::SystemTime::now())?;
    let result = (|| {
        let version = latest()?;
        if let Some(mut record) = read(&file) {
            if version != record.version {
                fs::remove_file(&file)?;
            } else {
                record.checked = jiff::Timestamp::now().as_second();
                save_atomic(&file, &serde_json::to_string(&record)?)?;
            }
        }
        Ok(())
    })();
    registry.update_result(
        target,
        package,
        result.as_ref().err().map(ToString::to_string),
    )?;
    result
}

// Only the npm-managed bin directory can be shared. Project bins belong to the caller.
fn shared_bin(bin: &std::path::Path, package: &str, entry: &std::path::Path) -> bool {
    if !bin.is_absolute() || !bin.ends_with("node_modules/.bin") {
        return false;
    }
    let Some(root) = bin.ancestors().nth(2) else {
        return false;
    };
    root.parent().is_some_and(|p| p.ends_with("_npx"))
        && root
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit()))
        && entry.starts_with(bin.with_file_name(package))
        && entry
            .canonicalize()
            .is_ok_and(|p| root.canonicalize().is_ok_and(|dir| p.starts_with(dir)))
}

pub fn resolve(
    package: &str,
    target: &str,
    cmd: &Command,
    prepare: impl FnOnce() -> Result<String>,
    lookup: impl Fn(&str) -> Result<(PathBuf, Option<String>)>,
) -> Result<(PathBuf, String, Option<jiff::Timestamp>)> {
    let path = cmd
        .get_envs()
        .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
        .and_then(|(_, v)| v.map(|p| p.to_owned()))
        .or_else(|| env::var_os("PATH"));
    let base = path
        .as_ref()
        .and_then(|p| p.to_str())
        .filter(|p| !p.is_empty());
    let hit = |r: Record| {
        if r.bun {
            return None;
        }
        let bin = r.bin.to_str()?;
        if !shared_bin(&r.bin, package, &r.entry) {
            return None;
        }
        let (entry, version) = lookup(bin).ok()?;
        if entry != r.entry || version.as_deref() != Some(r.version.as_str()) {
            return None;
        }
        let cwd = env::current_dir().ok()?;
        let mut paths = vec![r.bin];
        paths.extend(cwd.ancestors().map(|p| p.join("node_modules").join(".bin")));
        if let Some(gyp) = r
            .gyp
            .filter(|p| p.is_absolute() && p.ends_with("node-gyp-bin"))
        {
            paths.push(gyp);
        }
        let prefix = env::join_paths(paths).ok()?.into_string().ok()?;
        Some((
            entry,
            format!("{prefix};{}", base?),
            Some(r.prepared.unwrap_or(jiff::Timestamp::UNIX_EPOCH)),
        ))
    };
    cached(package, target, hit, |file| {
        let full = prepare()?;
        let (entry, version) = lookup(&full)?;
        let mut prepared = None;
        if let Some(prefix) = base.and_then(|base| full.strip_suffix(base)?.strip_suffix(';'))
            && let Some(bin) = env::split_paths(prefix).find(|p| shared_bin(p, package, &entry))
            && let Some(version) = version
        {
            prepared = Some(jiff::Timestamp::now());
            let record = Record {
                bun: false,
                prepared,
                checked: jiff::Timestamp::now().as_second(),
                bin,
                gyp: env::split_paths(prefix)
                    .find(|p| p.is_absolute() && p.ends_with("node-gyp-bin")),
                entry: entry.clone(),
                version,
            };
            save_atomic(file, &serde_json::to_string(&record)?)?;
        }
        Ok((entry, full, prepared))
    })
}
fn cached<T>(
    package: &str,
    target: &str,
    hit: impl Fn(Record) -> Option<T>,
    prepare: impl FnOnce(&std::path::Path) -> Result<T>,
) -> Result<T> {
    let key = hash(package);
    let file = location(&key);
    let lock_path = file.with_extension("lock");
    if let Some(found) = read(&file).and_then(&hit) {
        let _ = schedule(&lock_path, &key, target, due);
        return Ok(found);
    }
    fs::create_dir_all(file.parent().unwrap())?;
    let guard = lock(&lock_path)?;
    guard.lock()?;
    if let Some(found) = read(&file).and_then(&hit) {
        return Ok(found);
    }
    guard.set_modified(std::time::SystemTime::now())?;
    prepare(&file)
}

// Bun owns the installation. Pin only the exact registry version for this cache generation.
pub fn bun(
    package: &str,
    target: &str,
    exe: &std::path::Path,
    latest: impl FnOnce() -> Result<String>,
) -> Result<(String, Option<jiff::Timestamp>)> {
    cached(
        package,
        target,
        |r| {
            (r.bun && r.entry == exe && crate::npx::valid_version(&r.version))
                .then_some((r.version, r.prepared))
        },
        |file| {
            let version = latest()?;
            let now = jiff::Timestamp::now();
            let prepared = Some(now);
            let record = Record {
                bun: true,
                bin: PathBuf::new(),
                gyp: None,
                entry: exe.to_owned(),
                version: version.clone(),
                checked: now.as_second(),
                prepared,
            };
            save_atomic(file, &serde_json::to_string(&record)?)?;
            Ok((version, prepared))
        },
    )
}

#[test]
fn refresh_boundary() {
    let now = std::time::SystemTime::now();
    assert!(!due(now - std::time::Duration::from_secs(599)));
    assert!(due(now - std::time::Duration::from_secs(600)));
}
