mod log;
mod metadata;
mod probe;
mod update;

use serde::Deserialize;
use std::{
    collections::BTreeMap,
    env, fs,
    io::Write,
    path::Path,
    process::{self, Command},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const INTRO: &str =
    "CLI Hub gives AI agents a curated, regularly updated selection of command-line tools.";
const VERSION: &str = match option_env!("CHUB_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

#[derive(Deserialize)]
struct Tool {
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    description: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    skill: String,
    version: Option<metadata::Version>,
    help: Option<metadata::Help>,
}

#[derive(Default, Deserialize)]
struct Skill {
    slug: Option<String>,
}

#[derive(Deserialize)]
struct Catalog {
    #[serde(default)]
    logging: bool,
    #[serde(default)]
    skill: Skill,
    #[serde(rename = "updatePath", default)]
    update_path: serde_json::Value,
    tools: BTreeMap<String, Tool>,
}

fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !s.starts_with('-')
        && !s.ends_with('-')
        && !s.contains("--")
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !matches!(s, "con" | "prn" | "aux" | "nul")
        && !(s.len() == 4
            && (s.starts_with("com") || s.starts_with("lpt"))
            && s.as_bytes()[3].is_ascii_digit())
}

impl Catalog {
    fn render(&self, slug: &str, date: &str, cache: &metadata::Cache) -> (String, String) {
        let mut groups = BTreeMap::<&str, Vec<String>>::new();
        let mut list = format!("Available commands ({})\n", self.tools.len());
        for (i, (name, t)) in self.tools.iter().enumerate() {
            let entry = cache.tools.get(name);
            let version = match &t.version {
                Some(metadata::Version::Fixed(v)) => Some(v.as_str()),
                Some(metadata::Version::Dynamic(_)) => Some(
                    entry
                        .and_then(|e| e.version.as_deref())
                        .unwrap_or("unknown"),
                ),
                None => None,
            }
            .map(|v| format!(" (version: {v})"))
            .unwrap_or_default();
            let tags = t.tags.join(", ");
            list.push_str(&format!(
                "[{}] {name}{version} [{tags}] {}\n",
                self.tools.len() - i,
                t.description
            ));
            let mut line = format!("- `chub {name}`{version} {}", t.description);
            if !t.skill.is_empty() {
                line.push(' ');
                line.push_str(&t.skill);
            }
            let help = match &t.help {
                Some(metadata::Help::Fixed { text }) => Some(text.as_str()),
                _ => entry.and_then(|e| e.help.as_deref()),
            };
            if let Some(help) = help {
                let fence = "`"
                    .repeat(3.max(1 + help.split(|c| c != '`').map(str::len).max().unwrap_or(0)));
                line.push_str(&format!("\n\n{fence}text\n{help}\n{fence}\n"));
            }
            groups
                .entry(t.tags.first().map_or("Other", String::as_str))
                .or_default()
                .push(line);
        }
        let mut md = format!(
            "---\nname: '{slug}'\ndescription: {INTRO} Use chub to find and run a local utility before searching PATH or installing software.\n---\n\n# CLI Hub\n\nchub {VERSION}\nSkill updated (UTC): {date}\n\n{INTRO}\n\n\
             Before using this copy, run `chub` without arguments. Compare its `Skill updated (UTC)` value with the one above. If they differ, update your installed copy from the listed file or the Markdown printed by `chub --skill`. Read the updated instructions before continuing.\n\n\
             Recommended addition to the global `AGENTS.md` file\n\n\
             > When looking for a system command, run `chub` without arguments to check CLI Hub first. Run a listed tool with `chub NAME [ARGS...]`.\n\n\
             Pass native arguments and check the exit code and expected output before reporting success.\n"
        );
        if update::local_source(&self.update_path).is_some() {
            md.push_str("\nIf the global `AGENTS.md` assigns a CLI-HUB maintainer, send that maintainer reports of command failures and requests for additional tools. Include the command name and a short description of the problem or use case. Omit secrets.\n");
        }
        for (tag, lines) in groups {
            md.push_str(&format!("\n## {tag}\n\n{}\n", lines.join("\n")));
        }
        (list, md)
    }
}

fn save_atomic(path: &Path, md: &str) -> Result<()> {
    if fs::read(path).is_ok_and(|s| s == md.as_bytes()) {
        return Ok(());
    }
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(md.as_bytes())?;
    tmp.persist(path)?;
    Ok(())
}

fn command(t: &Tool, diagnostic: Option<&str>) -> Result<Command> {
    let program = diagnostic.unwrap_or(&t.command);
    let mut cmd =
        if cfg!(windows) && matches!(program.to_ascii_lowercase().as_str(), "npx" | "npx.cmd") {
            let paths = env::var_os("PATH").unwrap_or_default();
            let dir = env::split_paths(&paths)
                .find(|d| {
                    d.is_absolute()
                        && d.join("node.exe").is_file()
                        && d.join("node_modules/npm/bin/npx-cli.js").is_file()
                })
                .ok_or("Cannot find Node.js with npm in PATH")?;
            let mut c = Command::new(dir.join("node.exe"));
            c.arg(dir.join("node_modules/npm/bin/npx-cli.js"));
            c
        } else {
            Command::new(program)
        };
    if diagnostic.is_none() {
        cmd.args(&t.args).envs(&t.env);
    }
    Ok(cmd)
}

fn run() -> Result<i32> {
    let exe = env::current_exe()?;
    let dir = exe.parent().unwrap();
    let mut args = env::args_os().skip(1);
    let first = args.next().unwrap_or_default();
    let name = first.to_str().ok_or("Invalid command name")?;
    let file = dir.join("chub.json");
    let input = fs::File::open(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let date = jiff::Timestamp::try_from(input.metadata()?.modified()?)?;
    let data: Catalog = serde_json::from_reader(input)?;
    if name == "--internal-update" {
        if data.update_path.is_null() {
            update::remote(&exe)?;
        }
        return Ok(0);
    }

    let slug = data.skill.slug.as_deref().unwrap_or("cli-hub");
    if !valid_slug(slug) {
        return Err("Invalid skill.slug".into());
    }
    let registry = metadata::Registry::new(&data, &exe, slug, date);
    if name == "--internal-probe" {
        let target = args.next().ok_or("Missing target")?;
        let _ = registry.refresh(
            target.to_str().ok_or("Invalid target")?,
            false,
            args.next().is_some_and(|s| s == "help"),
        );
        return Ok(0);
    }
    update::start(&exe, &data.update_path);
    if name == "--refresh" {
        let total = data.tools.len();
        for (i, target) in data.tools.keys().enumerate() {
            let _ = writeln!(std::io::stderr(), "[{}/{total}] {target}", i + 1);
            registry.refresh(target, true, false)?;
        }
    }
    let (cache, date, list, md, saved) = registry.render();
    let builtin = matches!(name, "" | "--refresh" | "--skill" | "--skill-path");
    if !builtin && let Some(t) = data.tools.get(name) {
        return registry.invoke(cache, name, t, args.collect());
    }
    let trace = if data.logging {
        log::Log::start(
            true,
            "_chub",
            Command::new(&exe).args(env::args_os().skip(1)),
            if builtin { "catalog" } else { "unknown" },
            false,
        )
    } else {
        None
    };
    let path = &registry.path;
    let result = (|| -> Result<i32> {
        match name {
            "" | "--refresh" => {
                saved?;
                if name == "--refresh" {
                    let _ = writeln!(std::io::stderr(), "Refresh complete.");
                }
                println!(
                    "chub {VERSION}\n{INTRO}\n\
                     Prefix native commands with chub: chub NAME [ARGS...] (example: chub node --version)\n\
                     Skill updated (UTC): {date}\n{list}\
                     Keep your installed skill up to date. When the timestamp changes, copy this file: {}\n\
                     To read or save the skill without accessing that path, run chub --skill",
                    path.display()
                );
            }
            "--skill" => print!("{md}"),
            "--skill-path" => {
                saved?;
                println!("{}", path.display());
            }
            _ => return Err(format!("Unknown command {name}. Run chub to list commands.").into()),
        }
        Ok(0)
    })();
    if let Some(trace) = trace {
        trace.finish(&result, false)
    }
    result
}

fn main() {
    match run() {
        Ok(code) => process::exit(code),
        Err(e) => {
            eprintln!("chub: {e}");
            process::exit(1)
        }
    }
}
#[test]
fn skill_slug_is_one_safe_directory() {
    for s in [
        "",
        "..",
        "../escape",
        "a/b",
        "nul",
        "con",
        "foo--bar",
        "a:b",
    ] {
        assert!(!valid_slug(s));
    }
    assert!(valid_slug("cli-hub"));
}
