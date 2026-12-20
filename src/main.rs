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
    #[serde(default, deserialize_with = "metadata::help_args")]
    help: Option<Vec<String>>,
}

#[derive(Default, Deserialize)]
struct Skill {
    slug: Option<String>,
}

#[derive(Deserialize)]
struct Catalog {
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
            let version = if t.version.is_some() {
                format!(
                    " (version: {})",
                    entry
                        .and_then(|e| e.version.as_deref())
                        .unwrap_or("unknown")
                )
            } else {
                String::new()
            };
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
            if let Some(help) = entry.and_then(|e| e.help.as_deref()) {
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
            "---\nname: '{slug}'\ndescription: Use CLI Hub to find and run registered local commands with chub when a task needs a command-line utility.\n---\n\n# CLI Hub\n\nCatalog updated: {date}\n\nOn first use compare the timestamp with `chub --version`. If it differs, read `chub --skill` and refresh your installed copy from `chub --skill-path`. Use `chub NAME --help` for unfamiliar options. Pass native arguments and check the exit code and expected output before reporting success.\n"
        );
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

fn command(t: &Tool) -> Result<Command> {
    let mut cmd =
        if cfg!(windows) && matches!(t.command.to_ascii_lowercase().as_str(), "npx" | "npx.cmd") {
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
            Command::new(&t.command)
        };
    cmd.args(&t.args).envs(&t.env);
    Ok(cmd)
}

fn run() -> Result<i32> {
    let exe = env::current_exe()?;
    let dir = exe.parent().unwrap();
    let mut args = env::args_os().skip(1);
    let first = args.next().unwrap_or_default();
    let name = first.to_str().ok_or("Invalid command name")?;
    let file = dir.join("chub.json");
    if name == "--help" {
        println!(
            "chub [NAME [ARGS...]] | --version | --skill | --skill-path | --refresh\nConfigure commands in {}",
            file.display()
        );
        return Ok(0);
    }
    if !file.exists() && name == "--version" {
        println!("chub {VERSION}");
        return Ok(0);
    }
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
        for target in data.tools.keys() {
            registry.refresh(target, true, false)?;
        }
    }
    let path = &registry.path;
    let (cache, date, list, md, saved) = registry.render();
    match name {
        "" | "--refresh" => {
            saved?;
            println!(
                "chub {VERSION}\nCatalog updated: {date}\n{list}Skill: {}",
                path.display()
            );
        }
        "--version" => println!("chub {VERSION}\nCatalog updated: {date}"),
        "--skill" => print!("{md}"),
        "--skill-path" => {
            saved?;
            println!("{}", path.display());
        }
        _ => {
            let t = data
                .tools
                .get(name)
                .ok_or_else(|| format!("Unknown command {name}. Run chub to list commands."))?;
            return registry.invoke(cache, name, t, args.collect());
        }
    }
    Ok(0)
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
