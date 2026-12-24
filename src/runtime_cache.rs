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

pub fn resolve(
    key: Result<String>,
    cmd: Command,
    force: bool,
    prepare: impl FnOnce(Command) -> Result<String>,
    lookup: impl Fn(&str) -> Result<(PathBuf, Option<String>)>,
) -> Result<(PathBuf, String)> {
    let path = cmd
        .get_envs()
        .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
        .and_then(|(_, v)| v.map(|p| p.to_owned()))
        .or_else(|| env::var_os("PATH"));
    let cache = key
        .map(|k| location(&k))
        .and_then(|file| {
            fs::create_dir_all(file.parent().unwrap())?;
            let guard = lock(&file.with_extension("lock"))?;
            guard.lock()?;
            Ok((file, guard))
        })
        .ok();
    let base = path
        .as_ref()
        .and_then(|p| p.to_str())
        .filter(|p| !p.is_empty());
    let saved = cache
        .as_ref()
        .and_then(|(file, _)| serde_json::from_slice::<Record>(&fs::read(file).ok()?).ok());
    let cached = saved.as_ref().zip(base).and_then(|(r, base)| {
        if !valid_prefix(&r.prefix) {
            return None;
        }
        let (entry, version) = lookup(&r.prefix).ok()?;
        if entry != r.entry || version != r.version {
            return None;
        }
        Some((entry, format!("{};{base}", r.prefix)))
    });
    let now = || jiff::Timestamp::now().as_second();
    if !force
        && saved.as_ref().is_some_and(|r| fresh(r.checked, now()))
        && let Some(hit) = cached
    {
        return Ok(hit);
    }
    let full = match prepare(cmd) {
        Ok(full) => full,
        Err(e) => {
            // Only package preparation may fall back. Never repeat a tool call.
            if !force
                && let Some(hit) = cached
                && let Ok((entry, version)) = lookup(&hit.1)
                && entry == hit.0
                && saved.as_ref().is_some_and(|r| r.version == version)
            {
                eprintln!(
                    "{}: npm refresh failed, using the previously verified package.",
                    exe_name()
                );
                return Ok(hit);
            }
            return Err(e);
        }
    };
    let (entry, version) = lookup(&full)?;
    if let Some((file, _guard)) = cache
        && let Some(base) = base
        && let Some(prefix) = full.strip_suffix(base).and_then(|s| s.strip_suffix(';'))
        && valid_prefix(prefix)
        && lookup(prefix).is_ok_and(|(p, _)| p == entry)
    {
        let record = Record {
            checked: now(),
            prefix: prefix.into(),
            entry: entry.clone(),
            version,
        };
        if let Ok(json) = serde_json::to_string(&record) {
            let _ = save_atomic(&file, &json);
        }
    }
    Ok((entry, full))
}

#[test]
fn refresh_boundary() {
    assert!(fresh(10, 86409));
    assert!(!fresh(10, 86410));
    assert!(!fresh(10, 9));
}
