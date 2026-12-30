mod agents;
mod builtin;
mod catalog;
mod download;
mod engines;
mod http;
mod launcher;
use catalog::{Catalog, Tool, ToolText};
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

fn closed_pipe(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::BrokenPipe
        || (cfg!(windows) && matches!(error.raw_os_error(), Some(109 | 232)))
}

// Only for launcher-generated output. A closed reader must not replace a
// tool's exit status, even when the launcher appends guidance after the tool.
struct DisplayStream<W>(Option<W>);

impl<W: Write> Write for DisplayStream<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Some(out) = &mut self.0 {
            match out.write(buf) {
                Err(e) if closed_pipe(&e) => self.0 = None,
                result => return result,
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(out) = &mut self.0 {
            match out.flush() {
                Err(e) if closed_pipe(&e) => self.0 = None,
                result => return result,
            }
        }
        Ok(())
    }
}

fn output() -> impl Write {
    DisplayStream(Some(std::io::stdout().lock()))
}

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

fn background(mut child: Command) -> Result<()> {
    // Even with null stdio, Windows can inherit extra copies of the caller's
    // pipe handles. Readers then wait for the background process to exit.
    #[cfg(windows)]
    let inherited = {
        use std::{io, os::windows::io::AsRawHandle};
        use windows_sys::Win32::Foundation::{
            GetHandleInformation, HANDLE_FLAG_INHERIT, SetHandleInformation,
        };
        [
            io::stdin().as_raw_handle(),
            io::stdout().as_raw_handle(),
            io::stderr().as_raw_handle(),
        ]
        .into_iter()
        .filter(|&handle| unsafe {
            let mut flags = 0;
            GetHandleInformation(handle, &mut flags) != 0
                && flags & HANDLE_FLAG_INHERIT != 0
                && SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) != 0
        })
        .collect::<Vec<_>>()
    };

    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut child, 0x08000000);
    use std::process::Stdio;
    let spawned = child
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    #[cfg(windows)]
    for handle in inherited {
        use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
        unsafe {
            SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
        }
    }
    spawned.map(|_| ()).map_err(Into::into)
}

fn usage(launcher: &str) -> String {
    format!(
        "Usage: {launcher} NAME [ARGS...]\n\
         Example: {launcher} node --version\n\n\
         {launcher}                      List available commands\n\
         {launcher} --help               Show launcher help and configuration\n\
         {launcher} NAME --help          Show command-specific help\n\
         {launcher} --disable-dev NAME [ARGS...]  Skip devBuild for this run only\n\
         {launcher} --update [NAME]      Refresh one command or all commands\n\
         {launcher} --refresh [NAME]     Alias for --update\n\
         {launcher} --agent-install PATH Register an existing instructions file (e.g. AGENTS.md, CLAUDE.md, SKILL.md)"
    )
}

fn show_help(launcher: &str) -> Result<()> {
    writeln!(
        output(),
        r#"{INTRO}

{}

Configuration
Edit {launcher}.json next to {launcher}.exe. Add entries under "tools".
Keep your existing settings. Example:

{{
  "tools": {{
    "format": {{
      "command": "bunx",
      "args": ["prettier@latest"],
      "description": "Format source files.",
      "tags": ["development"]
    }}
  }}
}}

Run {launcher} format --check demo.js to check formatting without writing files.
"command" names an executable or a registered command. "args" supplies fixed
arguments. Your arguments follow them unchanged.

Local development
To test a local build, add this field inside the "format" entry:

"devBuild": {{ "command": "node", "args": ["C:/dev/prettier/bin/prettier.cjs"] }}

A nonempty devBuild.command switches direct runs to the local command and
its fixed args. The same user arguments follow, e.g. --check demo.js.
The catalog, help, version checks, updates and calls through other aliases
keep using the original definition. A failed local run does not fall back.
Use {launcher} --disable-dev format --check demo.js for one normal run.
Remove devBuild to resume normal runs permanently."#,
        usage(launcher)
    )?;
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
    let disable_dev = first == "--disable-dev";
    let first = if disable_dev {
        args.next()
            .filter(|s| !s.is_empty() && !s.to_string_lossy().starts_with(['-', '/']))
            .ok_or("Expected --disable-dev NAME [ARGS...]")?
    } else {
        first
    };
    let name = first.to_str().ok_or("Invalid command name")?;
    if name == "--help" && args.len() == 0 {
        show_help(launcher)?;
        return Ok(0);
    }
    let file = exe.with_extension("json");
    let input = builtin::open(&file)?;
    let date = jiff::Timestamp::try_from(input.metadata()?.modified()?)?;
    let mut data: Catalog = serde_json::from_reader(input)?;
    if name == "--internal-update" {
        if update::github(&data.update_path) {
            update::remote(&exe)?;
        }
        return Ok(0);
    }

    builtin::register(&mut data);
    let registry = metadata::Registry::new(&data, &exe, date);
    if name == "--agent-install" {
        let path = args.next().ok_or("Expected --agent-install PATH")?;
        if args.next().is_some() {
            return Err("Expected --agent-install PATH".into());
        }
        agents::install(&file, Path::new(&path), &data, &registry.cache())?;
        return Ok(0);
    }
    if name == "--internal-runtime" {
        let target = args.next().ok_or("Missing target")?;
        let target = target.to_str().ok_or("Invalid target")?;
        let expected = args.next().ok_or("Missing runtime key")?;
        if let Some(tool) = data.tools.get(target).filter(|t| t.download.is_some()) {
            download::prepare(
                &registry,
                target,
                tool,
                download::Mode::Check(expected.to_str().ok_or("Invalid key")?),
            )?;
            return Ok(0);
        }
        let (cmd, package) = data.run(target, None)?;
        if let Some(index) = package {
            npx::check(
                &registry,
                target,
                &cmd,
                index,
                Some(expected.to_str().ok_or("Invalid key")?),
            )?;
        }
        return Ok(0);
    }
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
    let builtin = updating || name.is_empty();
    let cache = registry.cache();
    agents::sync(&data, &cache);
    if !builtin && let Some(t) = data.tools.get(name) {
        return registry.invoke(cache, name, t, args.collect(), disable_dev);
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
    let result = (|| -> Result<i32> {
        match name {
            "" | "--refresh" | "--update" => {
                let list = data.render(&cache);
                if updating {
                    let _ = writeln!(std::io::stderr(), "Refresh complete.");
                }
                writeln!(
                    output(),
                    "{launcher} {VERSION}\n{}\n{INTRO}\n\n{}",
                    registry.catalog_stamp(),
                    list.trim_end_matches('\n')
                )?;
            }
            _ if name.starts_with(['-', '/']) => {
                return Err(format!("Unknown option: {name}\n\n{}", usage(launcher)).into());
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
            let _ = writeln!(std::io::stderr(), "{}: {e}", exe_name());
            process::exit(1)
        }
    }
}
