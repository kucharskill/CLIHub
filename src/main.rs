mod history;
mod log;
mod metadata;
mod npx;
mod probe;
mod update;

use serde::Deserialize;
use std::{
    collections::BTreeMap,
    env, fs,
    io::{IsTerminal, Write},
    path::{Path, PathBuf},
    process::{self, Command},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn exe_name() -> &'static str {
    static NAME: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        env::current_exe()
            .ok()
            .and_then(|path| path.file_stem()?.to_str().map(str::to_owned))
            .unwrap_or_default()
    });
    &NAME
}

const INTRO: &str =
    "CLI Hub gives AI agents a curated, regularly updated selection of command-line tools.";
const VERSION: &str = match option_env!("CHUB_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

#[derive(Deserialize)]
struct Tool {
    command: String,
    #[serde(default, rename = "searchPath")]
    search_path: Vec<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default, rename = "aliasArgs")]
    alias_args: Vec<String>,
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

// Only scan the original text. Inserted values are always literal.
fn render_text(text: &str, variables: &[(&str, &str)]) -> String {
    let mut parts = text.split('{');
    let mut output = String::with_capacity(text.len());
    output.push_str(parts.next().unwrap_or_default());
    for part in parts {
        if let Some((key, tail)) = part.split_once('}')
            && let Some((_, value)) = variables.iter().find(|(name, _)| *name == key)
        {
            output.push_str(value);
            output.push_str(tail);
        } else {
            output.push('{');
            output.push_str(part);
        }
    }
    output
}

struct ToolText<'a> {
    name: &'a str,
    slug: &'a str,
    version: Option<&'a str>,
    command: String,
    tags: String,
}

impl<'a> ToolText<'a> {
    fn new(
        tool: &'a Tool,
        name: &'a str,
        slug: &'a str,
        entry: Option<&'a metadata::Entry>,
    ) -> Self {
        let version = match &tool.version {
            Some(metadata::Version::Fixed(v)) => Some(v.as_str()),
            Some(metadata::Version::Dynamic(_)) => entry.and_then(|e| e.version.as_deref()),
            None => None,
        };
        Self {
            name,
            slug,
            version,
            command: format!("{} {name}", exe_name()),
            tags: tool.tags.join(", "),
        }
    }

    fn render(&self, value: &str) -> String {
        render_text(
            value,
            &[
                ("process.name", exe_name()),
                ("process.version", VERSION),
                ("tool.name", self.name),
                ("tool.version", self.version.unwrap_or_default()),
                ("tool.command", &self.command),
                ("tool.tags", &self.tags),
                ("skill.slug", self.slug),
            ],
        )
    }
}

impl Catalog {
    fn render(&self, slug: &str, date: &str, cache: &metadata::Cache) -> (String, String) {
        let mut groups = BTreeMap::<&str, Vec<String>>::new();
        let launcher = exe_name();
        let mut list = format!(
            "Available commands via {launcher} NAME [ARGS...] (e.g. {launcher} node --version)\nRun {launcher} NAME --help for usage, agent tips and recent successful and failed calls when available.\n\n",
        );
        let mut available = BTreeMap::new();
        let color = std::io::stdout().is_terminal()
            && env::var_os("NO_COLOR").is_none()
            && env::var("TERM").as_deref() != Ok("dumb");
        for (i, (name, t)) in self.tools.iter().enumerate() {
            let reason = match self.chain(name) {
                Err(err) => Some(err),
                Ok(chain) => available
                    .entry((chain.program, chain.extra))
                    .or_insert_with_key(|(program, extra)| search(program, extra).err())
                    .as_ref()
                    .map(|err| chain_error(name, &chain.steps, err)),
            };
            let (gray, reset) = if color && reason.is_some() {
                ("\x1b[90m", "\x1b[0m")
            } else {
                ("", "")
            };
            let entry = cache.tools.get(name);
            let text = ToolText::new(t, name, slug, entry);
            let command = &text.command;
            let tags = &text.tags;
            let version = text.version;
            let description = text.render(&t.description);
            let description = match reason {
                Some(reason) => format!("Currently unavailable. {reason} {description}"),
                None => description,
            };
            let version = version.map(|v| format!(" ({v})")).unwrap_or_default();
            list.push_str(&format!(
                "{gray}[{}] {command}{version} [{tags}] {description}{reset}\n",
                self.tools.len() - i
            ));
            let mut line = format!("- `{command}`{version} {description}");
            if !t.skill.is_empty() {
                line.push(' ');
                line.push_str(&text.render(&t.skill));
            }
            let help = match &t.help {
                Some(metadata::Help::Fixed { text }) => Some(text.as_str()),
                _ => entry.and_then(|e| e.help.as_deref()),
            };
            if let Some(help) = help {
                let help = text.render(help);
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
            "---\nname: '{slug}'\ndescription: {INTRO} Use {launcher} to find and run a local utility before searching PATH or installing software.\n---\n\n# CLI Hub\n\n{launcher} {VERSION}\nSkill updated (UTC): {date}\n\n{INTRO}\n\n\
             Before using this copy, run `{launcher}` without arguments. Compare its `Skill updated (UTC)` value with the one above. If they differ, update your installed copy from the listed file or the Markdown printed by `{launcher} --skill`. Read the updated instructions before continuing.\n\n\
             Recommended addition to the global `AGENTS.md` file\n\n\
             > When looking for a system command, run `{launcher}` without arguments to check CLI Hub first. Run a listed tool with `{launcher} NAME [ARGS...]`.\n\n\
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

fn extra_dir(value: &str) -> Option<PathBuf> {
    if let Some((key, rest)) = value.strip_prefix('%').and_then(|v| v.split_once('%')) {
        let mut path = env::var_os(key)?;
        path.push(rest);
        Some(path.into())
    } else {
        Some(value.into())
    }
}

struct Chain<'a> {
    program: &'a str,
    steps: Vec<&'a Tool>,
    extra: Vec<String>,
}

impl Catalog {
    fn chain<'a>(&'a self, mut name: &'a str) -> std::result::Result<Chain<'a>, String> {
        let mut steps = Vec::new();
        let mut extra = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        while let Some(t) = self.tools.get(name) {
            if !seen.insert(name) {
                return Err(format!("Circular command reference at {name:?}."));
            }
            steps.push(t);
            extra.extend_from_slice(&t.search_path);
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

    fn run(&self, name: &str, diagnostic: Option<&str>) -> Result<(Command, Option<usize>)> {
        let mut chain = self.chain(diagnostic.unwrap_or(name))?;
        if diagnostic.is_some() {
            chain.extra.extend_from_slice(&self.tools[name].search_path);
        }
        let file = search(chain.program, &chain.extra).map_err(|reason| {
            format!(
                "Currently unavailable. {} Check PATH and searchPath.",
                chain_error(diagnostic.unwrap_or(name), &chain.steps, &reason)
            )
        })?;
        let mut cmd = Command::new(&file);
        let mut package = None;
        for (i, step) in chain.steps.iter().enumerate().rev() {
            cmd.envs(&step.env);
            let extra = if i == 0 {
                &[][..]
            } else {
                step.alias_args.as_slice()
            };
            if step.command == "npx" && npx::matches(&cmd, &step.args) {
                package = Some(cmd.get_args().len() + 2);
            }
            for arg in step.args.iter().chain(extra) {
                if let Some(rel) = arg.strip_prefix("{commandDir}/") {
                    cmd.arg(file.with_file_name(rel));
                } else {
                    cmd.arg(arg);
                }
            }
        }
        Ok((cmd, package))
    }
}

fn chain_error(name: &str, steps: &[&Tool], reason: &str) -> String {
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

fn search(program: &str, extra: &[String]) -> std::result::Result<PathBuf, String> {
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

fn launch() -> Result<i32> {
    let exe = env::current_exe()?;
    let launcher = exe_name();
    if launcher.trim_end_matches([' ', '.']).is_empty() {
        return Err("Invalid executable name".into());
    }
    let mut args = env::args_os().skip(1);
    let first = args.next().unwrap_or_default();
    let name = first.to_str().ok_or("Invalid command name")?;
    let file = exe.with_extension("json");
    let input = fs::File::open(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let date = jiff::Timestamp::try_from(input.metadata()?.modified()?)?;
    let data: Catalog = serde_json::from_reader(input)?;
    if name == "--internal-update" {
        if data.update_path.is_null() {
            update::remote(&exe)?;
        }
        return Ok(0);
    }

    let default_slug = launcher
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug = data.skill.slug.as_deref().unwrap_or(&default_slug);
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
            &format!("_{launcher}"),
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
                    "{launcher} {VERSION}\n{INTRO}\n\
                     \nCLI Hub skill (all commands)\n\
                     Skill updated (UTC): {date}\n\
                     Keep your installed skill up to date. When the timestamp changes, copy this file: %TEMP%\\{launcher}\\skills\\SKILL.md\n\
                     To read or save the skill without accessing that path, run {launcher} --skill\n\n{}",
                    list.trim_end_matches('\n')
                );
            }
            "--skill" => print!("{md}"),
            "--skill-path" => {
                saved?;
                println!("{}", path.display());
            }
            _ => {
                return Err(
                    format!("Unknown command {name}. Run {launcher} to list commands.").into(),
                );
            }
        }
        Ok(0)
    })();
    if let Some(trace) = trace {
        trace.finish(&result, false)
    }
    result
}

fn main() {
    match launch() {
        Ok(code) => process::exit(code),
        Err(e) => {
            eprintln!("{}: {e}", exe_name());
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

#[test]
fn template_values_are_literal() {
    let vars = [("tool.name", "{process.name}"), ("process.name", "dev")];
    assert_eq!(
        render_text(
            r#"{"x":"{tool.name}{process.name}"} {env.PATH} {unclosed"#,
            &vars
        ),
        r#"{"x":"{process.name}dev"} {env.PATH} {unclosed"#
    );
}
