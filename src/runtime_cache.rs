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

fn fresh(checked: i64, now: i64) -> bool {
    (0..86400).contains(&now.saturating_sub(checked))
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

pub enum Mode<'a> {
    Run(&'a str),
    Automatic(&'a str),
    Manual,
}

fn read(file: &std::path::Path) -> Option<Record> {
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}

fn schedule(file: &std::path::Path, key: &str, name: &str) -> Result<()> {
    let guard = lock(&file.with_extension("lock"))?;
    guard.try_lock()?;
    let attempt = file.with_extension("attempt");
    let recent = |ts| fresh(ts, now());
    if read(file).is_none_or(|r| recent(r.checked))
        || fs::read_to_string(&attempt)
            .ok()
            .and_then(|s| s.parse().ok())
            .is_some_and(recent)
    {
        return Ok(());
    }
    let mut worker = Command::new(env::current_exe()?);
    worker.args(["--internal-runtime", name, key]);
    crate::background(worker)?;
    save_atomic(&attempt, &now().to_string())
}

pub fn resolve(
    key: &str,
    cmd: &Command,
    mode: Mode<'_>,
    prepare: impl FnOnce(Option<&str>) -> Result<String>,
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
    // Readers never wait for the updater while the previous package is usable.
    if let Mode::Run(name) = mode
        && let Some((r, full)) = hit()
    {
        if !fresh(r.checked, now()) {
            let _ = schedule(&file, key, name);
        }
        return Ok((r.entry, full));
    }
    fs::create_dir_all(file.parent().unwrap())?;
    let guard = lock(&file.with_extension("lock"))?;
    guard.lock()?;
    let old = hit();
    match mode {
        Mode::Run(_) if old.is_some() => {
            let (r, full) = old.unwrap();
            return Ok((r.entry, full));
        }
        Mode::Automatic(expected)
            if expected != key || old.as_ref().is_none_or(|(r, _)| fresh(r.checked, now())) =>
        {
            return Err("Runtime update superseded".into());
        }
        _ => {}
    }
    let pin = file.with_extension("pin");
    let pending = if matches!(mode, Mode::Run(_)) {
        fs::read_to_string(&pin).ok()
    } else {
        None
    };
    let full = prepare(pending.as_deref())?;
    let (entry, version) = lookup(&full)?;
    if let Some(base) = base
        && let Some(prefix) = full.strip_suffix(base).and_then(|s| s.strip_suffix(';'))
        && valid_prefix(prefix)
        && lookup(prefix).is_ok_and(|(p, _)| p == entry)
    {
        if let Some((previous, _)) = old
            && previous.version != version
        {
            // Keep the verified target for the next cold launch. Never remove npm's files.
            save_atomic(&pin, version.as_deref().ok_or("Missing package version")?)?;
            fs::remove_file(&file)?;
        } else {
            let record = Record {
                checked: now(),
                prefix: prefix.into(),
                entry: entry.clone(),
                version,
            };
            save_atomic(&file, &serde_json::to_string(&record)?)?;
            let _ = fs::remove_file(pin);
        }
    } else if !matches!(mode, Mode::Run(_)) {
        return Err("Cannot verify prepared npm environment".into());
    }
    Ok((entry, full))
}
#[test]
fn refresh_boundary() {
    assert!(fresh(10, 86409));
    assert!(!fresh(10, 86410));
    assert!(!fresh(10, 9));
}
