//! Reserved commands participate in the normal catalog and alias resolution.
use crate::{
    Catalog, Result, Tool,
    metadata::{Probe, Version, VersionProbe},
    update,
};
use std::{
    fs::File,
    io::{ErrorKind, Write},
    path::Path,
};

pub fn open(path: &Path) -> Result<File> {
    match File::open(path) {
        Ok(f) => return Ok(f),
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    writeln!(
        tmp,
        r#"{{
  "updatePath": "{}",
  "tools": {{}}
}}"#,
        update::API
    )?;
    if let Err(e) = tmp.persist_noclobber(path)
        && e.error.kind() != ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    Ok(File::open(path)?)
}

pub fn register(data: &mut Catalog) {
    for (name, description) in [
        (
            "node",
            "Run JavaScript with Node.js. Use {process.name} only if the project has no Node.js environment of its own.",
        ),
        (
            "npm",
            "Manage packages and run scripts. Use {process.name} only if the project has no Node.js environment of its own.",
        ),
        ("npx", "Run commands from npm packages."),
        ("bun", "Run JavaScript and TypeScript with Bun."),
        ("bunx", "Run npm package executables with Bun x."),
        (
            "uv",
            "Manage Python projects, environments and dependencies.",
        ),
        (
            "uvx",
            "Run Python command-line tools in isolated environments.",
        ),
        ("curl", "Transfer data using URLs."),
    ] {
        let mut command = name;
        let mut args = vec![];
        let mut alias_args = vec![];
        let mut version_command = None;
        let pattern = match name {
            "npm" | "npx" => {
                command = "node";
                args.push(format!("{{commandDir}}/node_modules/npm/bin/{name}-cli.js"));
                alias_args.push("--loglevel=warn".into());
                Some(r"^(\d+\.\d+\.\d+\S*)")
            }
            "node" => Some(r"^v(\S+)"),
            "uv" | "uvx" => {
                command = "uv";
                if name == "uvx" {
                    args = vec!["tool".into(), "run".into()];
                    version_command = Some("uv".into());
                } else {
                    alias_args.push("--quiet".into())
                }
                Some(r"^uv (\S+)")
            }
            "bunx" => {
                command = "bun";
                args.push("x".into());
                None
            }
            "curl" => Some(r"^curl (\S+)"),
            _ => None,
        };
        data.tools.insert(
            name.into(),
            Tool {
                command: command.into(),
                engine: crate::engines::source(name).map(|_| name),
                download: crate::engines::source(name).map(String::from),
                args,
                alias_args,
                description: description.into(),
                tags: vec![
                    if name == "curl" {
                        "network"
                    } else {
                        "development"
                    }
                    .into(),
                ],
                version: Some(Version::Dynamic(VersionProbe {
                    probe: Probe {
                        command: version_command,
                        args: vec!["--version".into()],
                    },
                    pattern: pattern.map(str::to_owned),
                })),
                ..Tool::default()
            },
        );
    }
}
