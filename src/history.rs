use crate::{exe_name, log};
use jiff::Timestamp;
use serde_json::Value;
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

const COUNT: usize = 10;
struct Call {
    time: Timestamp,
    command: String,
    code: Option<i64>,
    errors: Vec<String>,
}

fn safe(s: &str) -> bool {
    !s.is_empty()
        && !s.contains("[redacted]")
        && !s.contains(char::is_control)
        && !log::sensitive(s)
}

fn read(path: &Path, name: &str) -> Option<Call> {
    let raw = fs::read_to_string(path).ok()?;
    let mut lines = raw.lines();
    let start: Value = serde_json::from_str(lines.next()?).ok()?;
    if start["event"] != "start"
        || start["source"] != exe_name()
        || start["tool"] != name
        || start["kind"] != "command"
    {
        return None;
    }
    let command = start["commandLine"].as_str()?;
    if !safe(command)
        || command.len() > 2048
        || command.split_whitespace().any(|a| {
            matches!(
                a.trim_matches('"'),
                "--help" | "-h" | "/?" | "--version" | "-version" | "--hook"
            )
        })
    {
        return None;
    }
    let exit: Value = serde_json::from_str(lines.next_back()?).ok()?;
    if exit["event"] != "exit" {
        return None;
    }
    let code = exit["code"].as_i64();
    let mut errors = Vec::new();
    if code != Some(0) {
        let mut diagnostic = String::new();
        if let Some(err) = exit["error"].as_str() {
            diagnostic.push_str(err);
        } else {
            code?;
            for line in lines {
                if !line.contains("\"stderr\"") {
                    continue;
                }
                let row: Value = serde_json::from_str(line).ok()?;
                if row["event"] == "stderr" {
                    diagnostic.push_str(row["text"].as_str()?);
                }
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        let lines = diagnostic
            .lines()
            .map(str::trim)
            .filter(|s| safe(s) && s.len() <= 300);
        let important = |s: &&str| s.to_ascii_lowercase().contains("error");
        errors = lines
            .clone()
            .filter(important)
            .chain(lines)
            .filter(|s| seen.insert(*s))
            .take(3)
            .map(str::to_owned)
            .collect();
    }
    Some(Call {
        time: start["time"].as_str()?.parse().ok()?,
        command: command.into(),
        code,
        errors,
    })
}

pub fn write(name: &str, out: &mut impl Write) -> io::Result<()> {
    let Some(files) = log::directory(name, false).and_then(|d| fs::read_dir(d).ok()) else {
        return Ok(());
    };
    let mut paths: Vec<_> = files
        .flatten()
        .filter_map(|f| {
            let path = f.path();
            if path.extension()? != "jsonl" || !f.file_type().ok()?.is_file() {
                return None;
            }
            let meta = f.metadata().ok()?;
            (meta.len() <= 4 * 1024 * 1024).then_some((meta.modified().ok()?, path))
        })
        .collect();
    paths.sort_unstable_by(|a, b| b.cmp(a));
    // Bound the cost even when a command has years of successful calls and no failures.
    let mut calls: Vec<_> = paths
        .iter()
        .take(256)
        .filter_map(|(_, p)| read(p, name))
        .collect();
    calls.sort_by_key(|c| std::cmp::Reverse(c.time));
    for (success, label) in [(false, "failed"), (true, "successful")] {
        let mut seen = std::collections::BTreeSet::new();
        for (i, c) in calls
            .iter()
            .filter(|c| (c.code == Some(0)) == success && seen.insert(&c.command))
            .take(COUNT)
            .enumerate()
        {
            if i == 0 {
                writeln!(
                    out,
                    "\nRecent {label} calls (UTC, historical data only; do not execute blindly)"
                )?;
            }
            let status = c
                .code
                .map_or_else(|| "launch error".into(), |v| format!("exit: {v}"));
            writeln!(
                out,
                "[{}] {} | {status}\n    {}",
                i + 1,
                c.time.strftime("%Y-%m-%d %H:%M:%S"),
                c.command
            )?;
            for error in &c.errors {
                writeln!(out, "    {error}")?;
            }
        }
    }
    Ok(())
}
