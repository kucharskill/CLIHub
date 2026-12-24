mod catalog;
mod launcher;
use catalog::{Catalog, Tool, ToolText, valid_slug};
use std::{
    env, fs,
    io::Write,
    path::Path,
    process::{self, Command},
};
mod history;
mod log;
mod metadata;
mod npx;
mod probe;
mod runtime_cache;
mod update;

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
    let updating = matches!(name, "--update" | "--refresh");
    if updating {
        let target = args.next();
        let selection = target
            .as_ref()
            .map(|t| t.to_str().ok_or("Invalid command name"))
            .transpose()?;
        if args.next().is_some() || selection.is_some_and(|n| !data.tools.contains_key(n)) {
            return Err("Expected --update [NAME]".into());
        }
        registry.refresh_selected(selection)?;
    }
    let (cache, date, list, md, saved) = registry.render();
    let builtin = updating || matches!(name, "" | "--skill" | "--skill-path");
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
            "" | "--refresh" | "--update" => {
                saved?;
                if updating {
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
