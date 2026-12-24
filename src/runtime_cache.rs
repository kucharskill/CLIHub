use crate::{
    Result, exe_name,
    metadata::{hash, lock},
    save_atomic,
};
use serde::{Deserialize, Serialize};
use std::{env, fs, path::PathBuf, process::Command};

#[derive(Serialize, Deserialize)]
struct Record {
    checked: i64,
    prefix: String,
    entry: PathBuf,
    version: Option<String>,
}

pub fn key(cmd: &Command, index: usize) -> Result<String> {
    // npm may select project-local dependencies. Never reuse them in another project.
    let key = hash(format!(
        "{:?}",
        (
            env::current_exe()?,
            env::current_dir()?,
            cmd.get_program(),
            cmd.get_args().take(index + 1).collect::<Vec<_>>(),
            cmd.get_envs().collect::<Vec<_>>(),
            env::var_os("npm_config_registry"),
            env::var_os("npm_config_cache"),
            env::var_os("npm_config_userconfig")
        )
    ));
    Ok(key)
}
fn location(key: &str) -> PathBuf {
    env::temp_dir()
        .join(exe_name())
        .join("runtime")
        .join(format!("{key}.json"))
}

pub fn last_check(cmd: &Command, index: usize) -> Option<i64> {
    let file = location(&key(cmd, index).ok()?);
    let record: Record = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
    record.entry.is_file().then_some(record.checked)
}

fn valid_prefix(prefix: &str) -> bool {
    !prefix.is_empty()
        && env::split_paths(prefix).all(|p| {
            p.is_absolute() && (p.ends_with("node_modules/.bin") || p.ends_with("node-gyp-bin"))
        })
}

fn due(modified: std::time::SystemTime) -> bool {
    !modified.elapsed().is_ok_and(|age| age.as_secs() < 600)
}

pub enum Mode<'a> {
    Run(&'a str),
    Update(&'a crate::metadata::Registry<'a>, &'a str, Option<&'a str>),
}

fn read(file: &std::path::Path) -> Option<Record> {
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}

fn schedule(path: &std::path::Path, key: &str, name: &str) -> Result<()> {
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

// Old records also carry the npm package path. Only remove launcher cache files.
fn invalidate(dir: &std::path::Path, package: &str, version: &Option<String>) -> Result<()> {
    for item in fs::read_dir(dir)? {
        let item = item?;
        let path = item.path();
        if path.extension().is_some_and(|ext| ext == "json")
            && path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            && let Some(r) = read(&path)
            && r.version != *version
            && env::split_paths(&r.prefix).any(|bin| {
                bin.ends_with("node_modules/.bin")
                    && r.entry.starts_with(bin.with_file_name(package))
            })
        {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

pub fn resolve(
    key: &str,
    package: &str,
    cmd: &Command,
    mode: Mode<'_>,
    prepare: impl FnOnce() -> Result<String>,
    lookup: impl Fn(&str) -> Result<(PathBuf, Option<String>)>,
) -> Result<(PathBuf, String)> {
    let file = location(key);
    let path = cmd
        .get_envs()
        .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
        .and_then(|(_, v)| v.map(|p| p.to_owned()))
        .or_else(|| env::var_os("PATH"));
    let base = path
        .as_ref()
        .and_then(|p| p.to_str())
        .filter(|p| !p.is_empty());
    let hit = || {
        let r = read(&file)?;
        if !valid_prefix(&r.prefix) {
            return None;
        }
        let (entry, version) = lookup(&r.prefix).ok()?;
        if entry != r.entry || version != r.version {
            return None;
        }
        let full = format!("{};{}", r.prefix, base?);
        Some((r, full))
    };
    // Share update frequency across working directories, but keep launch paths local.
    let lock_path = location(&hash(package)).with_extension("lock");
    if let Mode::Run(name) = mode
        && let Some((r, full)) = hit()
    {
        let _ = schedule(&lock_path, key, name);
        return Ok((r.entry, full));
    }
    fs::create_dir_all(file.parent().unwrap())?;
    let guard = lock(&lock_path)?;
    if let Mode::Update(_, _, Some(expected)) = mode {
        guard.try_lock()?;
        if expected != key || !due(guard.metadata()?.modified()?) || hit().is_none() {
            return Err("Runtime update superseded".into());
        }
    } else {
        guard.lock()?;
    }
    let old = hit();
    if let Mode::Run(_) = mode
        && let Some((r, full)) = old.as_ref()
    {
        return Ok((r.entry.clone(), full.clone()));
    }
    if matches!(mode, Mode::Update(..)) {
        guard.set_modified(std::time::SystemTime::now())?;
    }
    let result = (|| {
        let full = prepare()?;
        let (entry, version) = lookup(&full)?;
        if let Some(base) = base
            && let Some(prefix) = full.strip_suffix(base).and_then(|s| s.strip_suffix(';'))
            && valid_prefix(prefix)
            && lookup(prefix).is_ok_and(|(p, _)| p == entry)
        {
            if matches!(mode, Mode::Update(..)) {
                invalidate(file.parent().unwrap(), package, &version)?;
            }
            if !old.is_some_and(|(previous, _)| previous.version != version) {
                let record = Record {
                    checked: jiff::Timestamp::now().as_second(),
                    prefix: prefix.into(),
                    entry: entry.clone(),
                    version,
                };
                save_atomic(&file, &serde_json::to_string(&record)?)?;
            }
        } else if !matches!(mode, Mode::Run(_)) {
            return Err("Cannot verify prepared npm environment".into());
        }
        Ok((entry, full))
    })();
    if let Mode::Update(registry, name, _) = mode {
        registry.update_result(name, package, result.is_err())?;
    }
    result
}

#[test]
fn refresh_boundary() {
    let now = std::time::SystemTime::now();
    assert!(!due(now - std::time::Duration::from_secs(599)));
    assert!(due(now - std::time::Duration::from_secs(600)));
}
