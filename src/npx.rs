use super::{Result, probe};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

// Match only a registered Node-based npx alias, before appending caller arguments.
pub fn matches(cmd: &Command, args: &[String]) -> bool {
    let [yes, online, spec, ..] = args else {
        return false;
    };
    if !cfg!(windows)
        || yes != "-y"
        || online != "--prefer-online"
        || !cmd
            .get_args()
            .next()
            .is_some_and(|s| Path::new(s).ends_with("npx-cli.js"))
    {
        return false;
    }
    let Some(name) = spec.strip_suffix("@latest") else {
        return false;
    };
    let valid = |s: &str| {
        !s.is_empty()
            && !s.starts_with(['.', '-'])
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    };
    match name.strip_prefix('@') {
        Some(scoped) => scoped
            .split_once('/')
            .is_some_and(|(scope, pkg)| valid(scope) && valid(pkg)),
        None => valid(name),
    }
}

fn entry(path: &str, name: &str) -> Result<(PathBuf, Option<String>)> {
    for bin in env::split_paths(path) {
        if !bin.is_absolute() || !bin.ends_with("node_modules/.bin") {
            continue;
        }
        let dir = bin.with_file_name(name);
        let raw = match fs::read(dir.join("package.json")) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        let pkg: serde_json::Value = serde_json::from_slice(&raw)?;
        if pkg["name"] != name {
            continue;
        }
        let key = name.rsplit('/').next().unwrap();
        let file = pkg["bin"]
            .as_str()
            .or_else(|| {
                let bins = pkg["bin"].as_object()?;
                if bins.len() == 1 {
                    bins.values().next()?.as_str()
                } else {
                    bins.get(key)?.as_str()
                }
            })
            .ok_or_else(|| format!("No unambiguous bin in {name}"))?;
        let root = dir.canonicalize()?;
        let program = root.join(file).canonicalize()?;
        if !program.starts_with(&root)
            || !program.is_file()
            || !matches!(
                program.extension().and_then(|s| s.to_str()),
                Some("js" | "cjs" | "mjs")
            )
        {
            return Err(format!("Invalid Node entry point for {name}").into());
        }
        return Ok((dir.join(file), pkg["version"].as_str().map(str::to_owned)));
    }
    Err(format!("npx did not expose {name} on PATH").into())
}

pub fn resolve(cmd: Command, package: Option<usize>, live: bool, force: bool) -> Result<Command> {
    let Some(index) = package else { return Ok(cmd) };
    let mut args = cmd.get_args();
    let spec = args
        .nth(index)
        .and_then(|v| v.to_str())
        .ok_or("Missing npx package")?;
    let name = spec.strip_suffix("@latest").ok_or("Invalid package")?;
    let mut node = Command::new(cmd.get_program());
    let mut npm = Command::new(cmd.get_program());
    npm.args(cmd.get_args().take(index));
    for (key, value) in cmd.get_envs() {
        if let Some(value) = value {
            node.env(key, value);
            npm.env(key, value);
        }
    }
    // Only this constant command crosses npm's Windows shell. Keep stdin for the tool.
    npm.args([
        &format!("--package={spec}"),
        "-c",
        r#""%npm_node_execpath%" -p process.env.PATH"#,
    ]);
    let (entry, path) = crate::runtime_cache::resolve(
        crate::runtime_cache::key(&cmd, index),
        npm,
        force,
        |cmd| prepare(cmd, live),
        |path| entry(path, name),
    )?;
    node.arg(entry).args(args).env("PATH", path);
    Ok(node)
}

fn prepare(mut npm: Command, live: bool) -> Result<String> {
    let bytes = if live {
        let out = npm.stdin(Stdio::null()).stderr(Stdio::inherit()).output()?;
        if !out.status.success() {
            return Err(format!("npx preparation failed: {}", out.status).into());
        }
        out.stdout
    } else {
        let out = probe::execute(npm, false, true, None)?;
        if out.code != 0 || out.stdout.len() > probe::LIMIT {
            return Err(format!(
                "npx preparation failed: {}",
                String::from_utf8_lossy(&out.stderr)
            )
            .into());
        }
        out.stdout
    };
    let path = std::str::from_utf8(&bytes)?.trim_end_matches(['\r', '\n']);
    if path.contains(['\r', '\n']) {
        return Err("Unexpected npx PATH output".into());
    }
    Ok(path.to_owned())
}
