use super::{Result, probe};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

// Only configured arguments can identify a package. Never interpret caller arguments here.
pub fn spec_index(cmd: &Command, command: &str, args: &[String]) -> Option<usize> {
    if !cfg!(windows) {
        return None;
    }
    let index = match (command, args) {
        ("npx", [yes, online, _, ..])
            if yes == "-y"
                && online == "--prefer-online"
                && (is_bun(cmd)
                    || cmd
                        .get_args()
                        .next()
                        .is_some_and(|s| Path::new(s).ends_with("npx-cli.js"))) =>
        {
            2
        }
        ("bunx", [flag, ..]) if flag == "--bun" && is_bun(cmd) => 1,
        ("bunx", _) if is_bun(cmd) => 0,
        _ => return None,
    };
    let name = args.get(index)?.strip_suffix("@latest")?;
    let valid = |s: &str| {
        !s.is_empty()
            && !s.starts_with(['.', '-'])
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    };
    let valid_name = match name.strip_prefix('@') {
        Some(scoped) => scoped
            .split_once('/')
            .is_some_and(|(scope, pkg)| valid(scope) && valid(pkg)),
        None => valid(name),
    };
    valid_name.then_some(index)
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

fn is_bun(cmd: &Command) -> bool {
    Path::new(cmd.get_program()).ends_with("bun.exe")
        && cmd.get_args().next().is_some_and(|s| s == "x")
}
fn command(cmd: &Command) -> Command {
    child(cmd, Path::new(cmd.get_program()))
}
fn child(cmd: &Command, exe: &Path) -> Command {
    let mut child = Command::new(exe);
    for (key, value) in cmd.get_envs() {
        if let Some(value) = value {
            child.env(key, value);
        }
    }
    child
}

fn latest(cmd: &Command, name: &str, live: bool) -> Result<String> {
    let spec = &format!("{name}@latest");
    let (mut view, script) = if is_bun(cmd) {
        let node = crate::engines::active_node()?;
        (
            child(cmd, &node),
            node.with_file_name("node_modules/npm/bin/npm-cli.js"),
        )
    } else {
        (
            command(cmd),
            Path::new(cmd.get_args().next().unwrap()).with_file_name("npm-cli.js"),
        )
    };
    view.env("NPM_CONFIG_UPDATE_NOTIFIER", "false")
        .arg(script)
        .args([
            "view",
            spec,
            "version",
            "--json",
            "--prefer-online",
            "--loglevel=warn",
            "--workspaces=false",
        ]);
    let result: serde_json::Value = serde_json::from_str(&output(view, live, true)?)?;
    let version = match result.as_array().map(Vec::as_slice) {
        Some([v]) => v.as_str(),
        None => result.as_str(),
        _ => None,
    }
    .ok_or("Expected one npm version")?
    .to_owned();
    // A moving tag can replace files still needed by an earlier invocation.
    if !valid_version(&version) {
        return Err("Invalid npm version".into());
    }
    Ok(version)
}

pub fn valid_version(version: &str) -> bool {
    static VERSION: std::sync::LazyLock<regex_lite::Regex> = std::sync::LazyLock::new(|| {
        regex_lite::Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+(?:-[a-zA-Z0-9.-]+)?(?:\+[a-zA-Z0-9.-]+)?$")
            .unwrap()
    });
    VERSION.is_match(version)
}

pub fn check(
    registry: &crate::metadata::Registry<'_>,
    target: &str,
    cmd: &Command,
    index: usize,
    expected: Option<&str>,
) -> Result<()> {
    let name = crate::runtime_cache::package(cmd, index)?;
    crate::runtime_cache::check(registry, target, name, expected, || {
        latest(cmd, name, false)
    })
}

pub fn prepare(
    cmd: &Command,
    index: usize,
    live: bool,
    target: &str,
) -> Result<(Command, Option<jiff::Timestamp>)> {
    let name = crate::runtime_cache::package(cmd, index)?;
    if is_bun(cmd) {
        let (version, stamp) =
            crate::runtime_cache::bun(name, target, Path::new(cmd.get_program()), || {
                latest(cmd, name, live)
            })?;
        let mut x = command(cmd);
        x.args(cmd.get_args().take(index))
            .arg(format!("{name}@{version}"))
            .args(cmd.get_args().skip(index + 1));
        return Ok((x, stamp));
    }
    let (entry, path, prepared) = crate::runtime_cache::resolve(
        name,
        target,
        cmd,
        || {
            let version = latest(cmd, name, live)?;
            let mut npm = command(cmd);
            npm.args(cmd.get_args().take(index - 1)).args([
                "--prefer-offline",
                &format!("--package={name}@{version}"),
                "-c",
                r#""%npm_node_execpath%" -p process.env.PATH"#,
            ]);
            let full = output(npm, live, false)?;
            if full.contains(['\r', '\n']) {
                return Err("Unexpected npx PATH output".into());
            }
            if entry(&full, name)?.1.as_deref() != Some(version.as_str()) {
                return Err(format!("Unexpected version of {name}").into());
            }
            Ok(full)
        },
        |path| entry(path, name),
    )?;
    let mut node = command(cmd);
    node.arg(entry)
        .args(cmd.get_args().skip(index + 1))
        .env("PATH", crate::launcher::search_path(path.as_ref())?);
    Ok((node, prepared))
}
// Never publish raw registry diagnostics (URLs, local paths or credentials).
fn npm_failure(out: &probe::Output) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr);
    for line in stderr.lines() {
        let Some(code) = line
            .strip_prefix("npm error code ")
            .or_else(|| line.strip_prefix("npm ERR! code "))
        else {
            continue;
        };
        if code.starts_with('E')
            && code.len() <= 48
            && code
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        {
            return format!("npm {code}, exit {}", out.code);
        }
    }
    format!("npm view exit {}", out.code)
}

fn output(mut npm: Command, live: bool, view: bool) -> Result<String> {
    let bytes = if live {
        let out = npm.stdin(Stdio::null()).stderr(Stdio::inherit()).output()?;
        if !out.status.success() {
            return Err(format!("npx preparation failed: {}", out.status).into());
        }
        out.stdout
    } else {
        let out = match probe::execute(npm, false, true, None) {
            Err(e)
                if view
                    && e.downcast_ref::<std::io::Error>()
                        .is_some_and(|io| io.kind() == std::io::ErrorKind::TimedOut) =>
            {
                return Err(format!("npm timeout after {}s", probe::TIMEOUT.as_secs()).into());
            }
            other => other?,
        };
        if view && out.code != 0 {
            return Err(npm_failure(&out).into());
        }
        if view && out.stdout.len() > probe::LIMIT {
            return Err("npm view output exceeded size limit".into());
        }
        if out.code != 0 || out.stdout.len() > probe::LIMIT {
            return Err(format!(
                "npx preparation failed: {}",
                String::from_utf8_lossy(&out.stderr)
            )
            .into());
        }
        out.stdout
    };
    Ok(std::str::from_utf8(&bytes)?
        .trim_end_matches(['\r', '\n'])
        .to_owned())
}
