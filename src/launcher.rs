use crate::{Catalog, Result, Tool, npx};
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};
pub(crate) fn native_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    if let Some(value) = path.to_str()
        && value.contains('/')
        && !value.contains("://")
    {
        return PathBuf::from(value.replace('/', "\\"));
    }
    path
}

pub(crate) fn search_path(value: &std::ffi::OsStr) -> Result<std::ffi::OsString> {
    Ok(env::join_paths(env::split_paths(value).map(native_path))?)
}

fn extra_dir(value: &str) -> Option<PathBuf> {
    if let Some((key, rest)) = value.strip_prefix('%').and_then(|v| v.split_once('%')) {
        let mut path = env::var_os(key)?;
        path.push(rest);
        Some(path.into())
    } else {
        Some(value.into())
    }
}

pub(crate) struct Chain<'a> {
    pub(crate) program: &'a str,
    pub(crate) steps: Vec<&'a Tool>,
    pub(crate) extra: Vec<String>,
}

impl<'a> Chain<'a> {
    pub fn download(&self) -> Option<&'a Tool> {
        self.steps.last().copied().filter(|t| t.download.is_some())
    }
}
impl Catalog {
    pub fn private_engine(&self, program: &str, extra: &[String]) -> bool {
        cfg!(windows)
            && matches!(program, "node" | "bun" | "uv" | "curl")
            && extra.is_empty()
            && self
                .tools
                .get(program)
                .is_some_and(|t| t.command == program && t.args.is_empty())
    }

    pub(crate) fn chain<'a>(&'a self, mut name: &'a str) -> std::result::Result<Chain<'a>, String> {
        let mut steps = Vec::new();
        let mut extra = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        while let Some(t) = self.tools.get(name) {
            if !seen.insert(name) {
                return Err(format!("Circular command reference at {name:?}."));
            }
            steps.push(t);
            extra.extend_from_slice(&t.search_path);
            if t.download.is_some() {
                name = &t.command;
                break;
            }
            if name == t.command {
                break;
            }
            name = &t.command;
        }
        Ok(Chain {
            program: name,
            steps,
            extra,
        })
    }

    pub(crate) fn run(
        &self,
        name: &str,
        diagnostic: Option<(&str, &[String])>,
    ) -> Result<(Command, Option<usize>)> {
        let target = diagnostic.map_or(name, |(cmd, _)| cmd);
        let mut chain = self.chain(target)?;
        if diagnostic.is_some() {
            chain.extra.extend_from_slice(&self.tools[name].search_path);
        }
        let managed = self.private_engine(chain.program, &chain.extra);
        let needs_bun = managed
            && chain.program == "node"
            && (diagnostic.is_some() || chain.steps.iter().any(|t| t.command == "npx"));
        let engines = crate::engines::Engines::prepare()?;
        let file = if let Some(tool) = chain.download() {
            crate::download::executable(tool)?
        } else if managed {
            engines.file(chain.program)?
        } else {
            search(chain.program, &chain.extra).map_err(|reason| {
                format!(
                    "Currently unavailable. {} Check PATH and searchPath.",
                    chain_error(target, &chain.steps, &reason)
                )
            })?
        };
        let mut cmd = Command::new(&file);
        let mut package = None;
        for (i, step) in chain.steps.iter().enumerate().rev() {
            for (key, value) in &step.env {
                if key.eq_ignore_ascii_case("PATH") {
                    cmd.env(key, search_path(value.as_ref())?);
                } else {
                    cmd.env(key, value);
                }
            }
            // A direct uvx call is a native spelling of uv tool run.
            let extra = if i == 0 || target == "uvx" {
                &[][..]
            } else {
                step.alias_args.as_slice()
            };
            if let Some(index) = npx::spec_index(&cmd, &step.command, &step.args) {
                package = Some(cmd.get_args().len() + index);
            }
            for arg in step.args.iter().chain(extra) {
                if let Some(rel) = arg.strip_prefix("{commandDir}/") {
                    cmd.arg(file.with_file_name(rel));
                } else {
                    cmd.arg(arg);
                }
            }
        }
        if let Some((program, args)) = diagnostic {
            if let Some(index) = npx::spec_index(&cmd, program, args) {
                package = Some(cmd.get_args().len() + index);
            }
            cmd.args(args);
        }
        engines.environment(&mut cmd)?;
        if needs_bun
            && cmd.get_args().next().is_some_and(|a| {
                Path::new(a) == file.with_file_name("node_modules/npm/bin/npx-cli.js")
            })
        {
            let mut x = Command::new(engines.file("bun")?);
            for (k, v) in cmd.get_envs() {
                if let Some(v) = v {
                    x.env(k, v);
                }
            }
            x.args(["x", "--silent"]);
            let skip = cmd
                .get_args()
                .skip(1)
                .take_while(|a| {
                    matches!(
                        a.to_str(),
                        Some("-y" | "--yes" | "--prefer-online" | "--loglevel=warn")
                    )
                })
                .count()
                + 1;
            x.args(cmd.get_args().skip(skip));
            package = package.map(|i| i - skip + 2);
            cmd = x;
        }
        Ok((cmd, package))
    }
}

pub(crate) fn chain_error(name: &str, steps: &[&Tool], reason: &str) -> String {
    if steps.len() < 2 {
        return reason.to_owned();
    }
    let alias = if steps.len() == 2 {
        name
    } else {
        &steps[0].command
    };
    format!("Command {alias:?} not found. {reason}")
}

fn candidates(program: &str) -> Vec<String> {
    let path = Path::new(program);
    let exact = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            let extensions = env::var("PATHEXT").unwrap_or_default();
            let extensions = if extensions.trim().is_empty() {
                ".COM;.EXE;.BAT;.CMD"
            } else {
                &extensions
            };
            extensions.split(';').any(|item| {
                item.trim()
                    .strip_prefix('.')
                    .is_some_and(|e| e.eq_ignore_ascii_case(ext))
            })
        });
    if cfg!(windows) && !exact {
        vec![
            format!("{program}.exe"),
            format!("{program}.cmd"),
            format!("{program}.bat"),
            program.to_owned(),
        ]
    } else {
        vec![program.to_owned()]
    }
}

pub(crate) fn search(program: &str, extra: &[String]) -> std::result::Result<PathBuf, String> {
    let path = Path::new(program);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or(program);
    let reason = format!("Command {name:?} not found.");
    if !path.is_absolute() && path.as_os_str() != name {
        return Err(reason);
    }
    let names = candidates(name);
    let find = |dir: &Path| names.iter().map(|n| dir.join(n)).find(|p| p.is_file());
    if path.is_absolute() {
        return find(path.parent().ok_or("Missing program name")?).ok_or(reason);
    }
    let paths = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&paths)
        .chain(extra.iter().filter_map(|s| extra_dir(s)))
        .filter(|dir| dir.is_absolute())
        .find_map(|dir| find(&dir))
        .ok_or(reason)
}
