use super::{Catalog, Result, Tool, probe, save_atomic};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

fn nonempty<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<String>, D::Error> {
    let args = Vec::<String>::deserialize(d)?;
    if args.is_empty() {
        return Err(serde::de::Error::custom("Expected at least one argument"));
    }
    Ok(args)
}

const DAY: i64 = 86400;

fn dev_start_error(stderr: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stderr);
    (text.contains("Cannot find module") && text.contains("requireStack: []"))
        || text.contains("error: Module not found \"")
        || (text.contains("Failed to spawn:") && text.contains("program not found"))
        || (text.contains("can't open file") && text.contains("[Errno 2]"))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Probe {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) command: Option<String>,
    #[serde(deserialize_with = "nonempty")]
    pub(crate) args: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub enum Version {
    Fixed(String),
    Dynamic(VersionProbe),
}

#[derive(Serialize, Deserialize)]
pub struct VersionProbe {
    #[serde(flatten)]
    pub(crate) probe: Probe,
    pub(crate) pattern: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Help {
    Fixed { text: String },
    Args(#[serde(deserialize_with = "nonempty")] Vec<String>),
    Detailed(Probe),
}

fn uvx_latest(args: &[String]) -> bool {
    let mut args = args
        .iter()
        .map(String::as_str)
        .skip_while(|a| matches!(*a, "--quiet" | "-q"));
    match args.next() {
        Some("--from") => args.next().is_some_and(|s| s.ends_with("@latest")),
        Some(s) => s.ends_with("@latest") && (!s.starts_with('-') || s.starts_with("--from=")),
        _ => false,
    }
}

impl Tool {
    fn version_probe(&self) -> Option<&VersionProbe> {
        match self.version.as_ref()? {
            Version::Dynamic(p) => Some(p),
            Version::Fixed(_) => None,
        }
    }

    fn help_probe(&self) -> Option<(Option<&str>, &[String])> {
        match self.help.as_ref()? {
            Help::Args(args) => Some((None, args)),
            Help::Detailed(p) => Some((p.command.as_deref(), &p.args)),
            Help::Fixed { .. } => None,
        }
    }
}

#[derive(Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Entry {
    signature: String,
    prepared: Option<jiff::Timestamp>,
    checked: Option<i64>,
    pub version: Option<String>,
    error: Option<String>,
    pub help: Option<String>,
    help_error: Option<String>,
    help_checked: Option<i64>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub enum UpdateError {
    Legacy(String),
    Failure {
        name: String,
        at: jiff::Timestamp,
        reason: String,
    },
}

impl UpdateError {
    fn name(&self) -> &str {
        match self {
            Self::Legacy(name) | Self::Failure { name, .. } => name,
        }
    }

    pub fn warning(&self) -> String {
        let mut line = format!("WARNING: {} update check failed", self.name());
        if let Self::Failure { at, reason, .. } = self {
            line.push_str(&format!(
                " ({reason}) at {} UTC",
                at.strftime("%Y-%m-%d %H:%M:%S")
            ));
        }
        line.push_str(". Immediate attention required.\n");
        line
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct Cache {
    #[serde(
        default,
        rename = "updateError",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub update_errors: BTreeMap<String, UpdateError>,
    pub tools: BTreeMap<String, Entry>,
}

pub(crate) fn hash(data: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn signature(data: &Catalog, name: &str, t: &Tool) -> String {
    let mut bytes =
        serde_json::to_vec(&(&t.command, &t.args, &t.env, &t.version, &t.help)).unwrap();
    if !t.required.is_empty() {
        bytes.extend(serde_json::to_vec(&t.required).unwrap());
    }
    if let Some(url) = &t.download {
        bytes.extend(url.as_bytes());
    }
    if !t.search_path.is_empty() {
        bytes.extend(serde_json::to_vec(&t.search_path).unwrap());
    }
    for (program, skip) in [
        (Some(name), 1),
        (
            t.version_probe().and_then(|v| v.probe.command.as_deref()),
            0,
        ),
        (t.help_probe().and_then(|(cmd, _)| cmd), 0),
    ] {
        if let Some(program) = program {
            match data.chain(program) {
                Ok(chain) => {
                    for (i, step) in chain.steps.iter().enumerate().skip(skip) {
                        bytes.extend(
                            serde_json::to_vec(&(
                                &step.command,
                                &step.args,
                                &step.env,
                                &step.search_path,
                            ))
                            .unwrap(),
                        );
                        if let Some(url) = &step.download {
                            bytes.extend(url.as_bytes());
                        }
                        if i > 0 && !step.alias_args.is_empty() {
                            bytes.extend(serde_json::to_vec(&step.alias_args).unwrap());
                        }
                    }
                }
                Err(err) => bytes.extend(err.as_bytes()),
            }
        }
    }
    hash(bytes)
}

pub(crate) fn lock(path: &Path) -> Result<File> {
    Ok(File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?)
}

impl Entry {
    fn help_due(&self) -> bool {
        self.help.is_none()
            && self.help_checked.is_none_or(|s| {
                let now = jiff::Timestamp::now().as_second();
                s > now || now.saturating_sub(s) >= DAY
            })
    }

    fn due(&self, t: &Tool) -> bool {
        let now = jiff::Timestamp::now().as_second();
        self.checked
            .is_none_or(|s| s > now || now.saturating_sub(s) >= DAY)
            || (t.help_probe().is_some() && self.help_due())
    }

    fn record(&mut self, t: &Tool, version: bool, result: &Result<probe::Output>) {
        let pattern = version.then(|| {
            t.version_probe()
                .unwrap()
                .pattern
                .as_deref()
                .unwrap_or(r"\A\s*([0-9]+(?:\.[0-9]+)*)\s*\z")
        });
        let value = result
            .as_ref()
            .map_err(|e| e.to_string())
            .and_then(|o| o.parse(pattern));
        let (value, error) = match value {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e)),
        };
        if version {
            if self.version != value {
                self.help = None;
                self.help_error = None;
                self.help_checked = None;
            }
            self.version = value;
            self.error = error;
        } else {
            self.help = value;
            self.help_error = error;
            self.help_checked = Some(jiff::Timestamp::now().as_second());
        }
        if version || t.version_probe().is_none() {
            self.checked = Some(jiff::Timestamp::now().as_second());
        }
    }
}

pub struct Registry<'a> {
    pub data: &'a Catalog,
    pub date: jiff::Timestamp,
    pub exe: &'a Path,
    root: PathBuf,
}

impl<'a> Registry<'a> {
    pub fn new(data: &'a Catalog, exe: &'a Path, date: jiff::Timestamp) -> Self {
        let dir = crate::engines::root();
        let root = dir.join(hash(
            exe.with_extension("json").as_os_str().as_encoded_bytes(),
        ));
        Self {
            data,
            date,
            exe,
            root,
        }
    }

    // Only the read/merge/write step is shared. Never hold this lock while running a CLI.
    fn snapshot(&self) -> Result<(Cache, File)> {
        fs::create_dir_all(&self.root)?;
        let guard = lock(&self.root.join("cache.lock"))?;
        guard.lock()?;
        let path = self.root.join("cache.json");
        let mut cache: Cache = fs::read(&path)
            .ok()
            .and_then(|s| serde_json::from_slice(&s).ok())
            .unwrap_or_default();
        cache
            .update_errors
            .retain(|_, error| self.data.tools.contains_key(error.name()));
        cache.tools.retain(|n, e| {
            self.data
                .tools
                .get(n)
                .is_some_and(|t| signature(self.data, n, t) == e.signature)
        });
        Ok((cache, guard))
    }

    pub fn update_result(&self, name: &str, key: &str, failure: Option<String>) -> Result<()> {
        let (mut cache, _guard) = self.snapshot()?;
        if let Some(reason) = failure {
            cache.update_errors.insert(
                key.to_owned(),
                UpdateError::Failure {
                    name: name.to_owned(),
                    at: jiff::Timestamp::now(),
                    reason,
                },
            );
        } else if cache.update_errors.remove(key).is_none() {
            return Ok(());
        }
        save_atomic(
            &self.root.join("cache.json"),
            &serde_json::to_string(&cache)?,
        )
    }

    pub fn catalog_stamp(&self) -> String {
        format!(
            "[{}] Catalog updated: {} UTC",
            crate::exe_name(),
            self.date.strftime("%Y-%m-%d %H:%M:%S")
        )
    }

    pub fn cache(&self) -> Cache {
        self.snapshot().map(|(cache, _)| cache).unwrap_or_default()
    }

    fn store(&self, name: &str, update: impl FnOnce(&mut Entry)) -> Result<bool> {
        let (mut cache, _guard) = self.snapshot()?;
        let modified = fs::metadata(self.exe.with_extension("json"))?.modified()?;
        if self.date != jiff::Timestamp::try_from(modified)? {
            return Err("Registry changed".into());
        }
        let t = &self.data.tools[name];
        let entry = cache.tools.entry(name.to_owned()).or_default();
        update(entry);
        entry.signature = signature(self.data, name, t);
        let pending = t.help_probe().is_some() && entry.help_due();
        save_atomic(
            &self.root.join("cache.json"),
            &serde_json::to_string(&cache)?,
        )?;
        Ok(pending)
    }
    fn start(&self, name: &str, help_only: bool) {
        let mut cmd = Command::new(self.exe);
        cmd.arg("--internal-probe")
            .arg(name)
            .arg(if help_only { "help" } else { "due" });
        let _ = crate::background(cmd);
    }
    pub fn refresh_selected(&self, selection: Option<&str>) -> Result<()> {
        let mut refreshed = std::collections::HashSet::new();
        let tools = &self.data.tools;
        let total = if selection.is_some() { 1 } else { tools.len() };
        for (i, target) in tools
            .keys()
            .filter(|n| selection.is_none_or(|s| s == *n))
            .enumerate()
        {
            let _ = writeln!(std::io::stderr(), "[{}/{total}] {target}", i + 1);
            if let Some(tool) = tools.get(target)
                && let Some(url) = &tool.download
                && (tool.engine.is_none() || selection.is_some())
                && refreshed.insert(hash(url))
            {
                let _ = writeln!(std::io::stderr(), "  Checking download...");
                if let Err(e) =
                    crate::download::prepare(self, target, tool, crate::download::Mode::Force)
                {
                    if selection.is_some() {
                        return Err(e);
                    }
                    let _ = writeln!(std::io::stderr(), "  Download failed: {e}");
                    continue;
                }
            }
            let plan = self.data.run(target, None);
            if selection.is_some()
                && let Err(e) = plan
            {
                return Err(e);
            }
            if let Ok((cmd, Some(index))) = plan {
                let key = crate::runtime_cache::key(&cmd, index)?;
                if refreshed.insert(key) {
                    let _ = writeln!(std::io::stderr(), "  Checking npm version...");
                    if let Err(e) = crate::npx::check(self, target, &cmd, index, None) {
                        if selection.is_some() {
                            return Err(e);
                        }
                        let _ = writeln!(std::io::stderr(), "  Package refresh failed: {e}");
                        continue;
                    }
                }
            }
            self.refresh(target, true, false)?;
        }
        Ok(())
    }
    pub fn refresh(&self, name: &str, force: bool, help_only: bool) -> Result<()> {
        self.refresh_entry(name, force, help_only, None)
    }

    fn refresh_entry(
        &self,
        name: &str,
        force: bool,
        help_only: bool,
        prepared: Option<jiff::Timestamp>,
    ) -> Result<()> {
        let progress = |message: &str| {
            if force {
                let _ = writeln!(std::io::stderr(), "  {message}");
            }
        };
        let t = self.data.tools.get(name).ok_or("Unknown command")?;
        if t.version_probe().is_none() && t.help_probe().is_none() {
            progress("Skipped (no probes configured)");
            return Ok(());
        }
        fs::create_dir_all(&self.root)?;
        let guard = lock(&self.root.join(format!("{}.lock", hash(name))))?;
        if prepared.is_some() {
            guard.lock()?;
        } else if force {
            if guard.try_lock().is_err() {
                progress("Waiting for another refresh...");
                guard.lock()?;
            }
        } else {
            guard.try_lock()?;
        }
        let mut entry = self.snapshot()?.0.tools.remove(name).unwrap_or_default();
        if let Some(stamp) = prepared {
            if entry.prepared == Some(stamp) {
                return Ok(());
            }
        } else if !force && !entry.due(t) {
            return Ok(());
        }
        let original = entry.clone();
        if !help_only && let Some(v) = t.version_probe() {
            progress("Checking version...");
            entry.record(
                t,
                true,
                &probe::run(
                    self.data,
                    name,
                    v.probe.command.as_deref(),
                    &v.probe.args,
                    "version_probe",
                ),
            );
            if entry.error.is_some() {
                progress("Version check failed");
            }
        }
        if let Some((command, args)) = t.help_probe()
            && (prepared.is_some() || force || t.version_probe().is_none() || entry.help_due())
        {
            progress("Reading help...");
            entry.record(
                t,
                false,
                &probe::run(self.data, name, command, args, "help_probe"),
            );
            if entry.help_error.is_some() {
                progress("Help check failed");
            }
        }
        if prepared.is_some() {
            entry.prepared = prepared;
        } else if force
            && let Some(tool) = self
                .data
                .chain(name)?
                .download()
                .filter(|t| t.engine.is_none() || name == t.command)
        {
            entry.prepared = crate::download::stamp(tool).map(|p| p.0);
        } else if force
            && matches!(t.command.as_str(), "npx" | "bunx")
            && let Ok((cmd, Some(i))) = self.data.run(name, None)
        {
            entry.prepared = crate::runtime_cache::prepared(&cmd, i);
        }
        // A live invocation that finished during a probe takes precedence.
        self.store(name, |current| {
            if *current == original {
                *current = entry;
            }
        })?;
        Ok(())
    }

    fn update_header(
        &self,
        name: &str,
        t: &Tool,
        entry: &Entry,
        version: Option<&str>,
    ) -> Result<()> {
        let checked = match t.command.as_str() {
            _ if t.download.is_some() => crate::download::stamp(t).map(|p| p.1),
            "npx" | "bunx" => {
                let Ok((cmd, Some(index))) = self.data.run(name, None) else {
                    return Ok(());
                };
                crate::runtime_cache::last_check(&cmd, index)
            }
            "uvx" if uvx_latest(&t.args) => {
                // The runtime cache tracks uv itself, not the Python tool.
                entry.checked.filter(|_| {
                    entry.version.is_some()
                        && t.version_probe().is_some_and(|v| v.probe.command.is_none())
                })
            }
            _ => return Ok(()),
        };
        let mut out = crate::output();
        writeln!(out, "Tool: {name}")?;
        if let Some(v) = version {
            writeln!(out, "Version: {v}")?;
        }
        let now = jiff::Timestamp::now().as_second();
        if let Some(ts) = checked
            .filter(|ts| *ts <= now)
            .and_then(|ts| jiff::Timestamp::from_second(ts).ok())
        {
            let age = now - ts.as_second();
            let relative = match age {
                0..60 => "just now".to_owned(),
                60..3600 => format!("{}m ago", age / 60),
                3600..86400 => format!("{}h ago", age / 3600),
                _ => format!("{}d ago", age / DAY),
            };
            writeln!(
                out,
                "Last update check: {} UTC ({relative})",
                ts.strftime("%Y-%m-%d %H:%M:%S")
            )?;
        }
        writeln!(out, "Update: {} --update {name}\n", crate::exe_name())?;
        out.flush()?;
        Ok(())
    }
    fn show_help(&self, name: &str, t: &Tool, entry: &Entry, plan: probe::Plan) -> Result<i32> {
        let text = super::ToolText::new(t, name, Some(entry));
        self.update_header(name, t, entry, text.version)?;
        let result = match &t.help {
            Some(Help::Fixed { text: help }) => {
                writeln!(crate::output(), "{}", text.render(help))?;
                Ok(0)
            }
            Some(_) if entry.prepared.is_some() && entry.help.is_some() => {
                writeln!(
                    crate::output(),
                    "{}",
                    text.render(entry.help.as_deref().unwrap())
                )?;
                Ok(0)
            }
            Some(_) => {
                let (cmd, args) = t.help_probe().unwrap();
                let output = probe::run(self.data, name, cmd, args, "help_probe");
                let _ = self.store(name, |e| e.record(t, false, &output));
                output.and_then(|out| {
                    if out.stdout.len() > probe::LIMIT || out.stderr.len() > probe::LIMIT {
                        return Err("Configured help exceeded 64 KiB per stream".into());
                    }
                    let mut stdout = crate::output();
                    writeln!(
                        stdout,
                        "{}",
                        text.render(&String::from_utf8_lossy(&out.stdout))
                    )?;
                    crate::DisplayStream(Some(std::io::stderr())).write_all(&out.stderr)?;
                    Ok(out.code)
                })
            }
            None => plan
                .run(self.data, name, &["--help"], "help")
                .map(|out| out.code),
        };
        let mut out = crate::output();
        writeln!(
            out,
            "\nAgent guidance (examples only, not exhaustive)\nUsage: {} [ARGS...]\n{}\n{}",
            text.command,
            text.render(&t.description),
            self.catalog_stamp()
        )?;
        if !t.skill.is_empty() {
            writeln!(out, "{}", text.render(&t.skill))?;
        }
        if self.data.logging {
            super::history::write(name, &mut out)?;
        }
        result
    }

    fn finish_probe(
        &self,
        name: &str,
        t: &Tool,
        version: bool,
        output: Result<probe::Output>,
    ) -> Result<i32> {
        let pending = self.store(name, |e| e.record(t, version, &output));
        if version && matches!(pending, Ok(true)) {
            self.start(name, true);
        }
        Ok(output?.code)
    }

    pub fn invoke(
        &self,
        mut cache: Cache,
        name: &str,
        t: &Tool,
        args: Vec<OsString>,
        disable_dev: bool,
    ) -> Result<i32> {
        let version_request = args.len() == 1 && args[0] == "--version";
        if version_request {
            match &t.version {
                Some(Version::Fixed(value)) => {
                    writeln!(crate::output(), "{value}")?;
                    return Ok(0);
                }
                Some(Version::Dynamic(v)) if v.probe.command.is_some() => {
                    let output = probe::run(
                        self.data,
                        name,
                        v.probe.command.as_deref(),
                        &v.probe.args,
                        "version",
                    );
                    return self.finish_probe(name, t, true, output);
                }
                _ => {}
            }
        }
        // Only same-program probes also match their native spelling.
        let matches = |a: &&[String]| args.iter().eq(a.iter().map(std::ffi::OsStr::new));
        let v = t
            .version_probe()
            .filter(|v| v.probe.command.is_none())
            .map(|v| v.probe.args.as_slice())
            .filter(|a| version_request || matches(a));
        let help = t
            .help_probe()
            .and_then(|(cmd, a)| cmd.is_none().then_some(a));
        let exact = v.or_else(|| help.filter(matches));
        let help_request = args.len() == 1 && args[0] == "--help";
        let direct = !version_request && !help_request && exact.is_none();
        let alternate = t
            .dev_build
            .as_ref()
            .filter(|dev| !disable_dev && direct && !dev.command.trim().is_empty())
            .map(|dev| (dev.command.as_str(), dev.args.as_slice()));
        let plan = probe::Plan::new(self.data, name, alternate, true).inspect_err(|err| {
            probe::log_failure(
                self.data,
                name,
                alternate.unwrap_or((&t.command, &t.args)),
                &args,
                err.to_string(),
            );
        })?;
        if alternate.is_some() {
            let output = plan.run(self.data, name, &args, "devBuild")?;
            if output.code != 0 && dev_start_error(&output.stderr) {
                let launcher = crate::exe_name();
                let newline = if output.stderr.ends_with(b"\n") {
                    ""
                } else {
                    "\n"
                };
                let _ = writeln!(
                    std::io::stderr(),
                    "{newline}[{launcher}] This command used a local development build (devBuild).\n\
                     Check your local configuration or retry with:\n\
                     {launcher} --disable-dev {name} [ARGS...]"
                );
            }
            return Ok(output.code);
        }
        if let Some(tool) = self
            .data
            .chain(name)?
            .download()
            .filter(|t| t.engine.is_none() || name == t.command)
            && let Some((stamp, _)) = crate::download::stamp(tool)
            && (t.version_probe().is_some() || t.help_probe().is_some())
            && cache.tools.get(name).and_then(|e| e.prepared) != Some(stamp)
        {
            self.refresh_entry(name, false, false, Some(stamp))?;
            cache = self.snapshot()?.0;
        }
        if let (Some((cmd, index)), Some(stamp)) = (&plan.original, plan.stamp) {
            let spec = cmd.get_args().nth(*index).unwrap();
            let mut changed = false;
            for (other, tool) in &self.data.tools {
                if crate::npx::spec_index(cmd, &tool.command, &tool.args)
                    .and_then(|i| tool.args.get(i))
                    .is_some_and(|s| std::ffi::OsStr::new(s) == spec)
                    && (tool.version_probe().is_some() || tool.help_probe().is_some())
                    && cache.tools.get(other).and_then(|e| e.prepared) != Some(stamp)
                {
                    self.refresh_entry(other, false, false, Some(stamp))?;
                    changed = true;
                }
            }
            if changed {
                cache = self.snapshot()?.0;
            }
        }
        let entry = cache.tools.remove(name).unwrap_or_default();
        if help_request {
            return self.show_help(name, t, &entry, plan);
        }
        if let Some(exact) = exact {
            let output = plan.run(
                self.data,
                name,
                exact,
                if v.is_some() { "version" } else { "help" },
            );
            return self.finish_probe(name, t, v.is_some(), output);
        }
        if !(plan.original.is_some() && matches!(t.command.as_str(), "npx" | "bunx"))
            && (t.version_probe().is_some() || t.help_probe().is_some())
            && entry.due(t)
        {
            self.start(name, false);
        }
        plan.run(self.data, name, &args, "command").map(|o| o.code)
    }
}

#[test]
fn numeric_versions_and_invalid_patterns() {
    let output = Ok(probe::Output {
        code: 0,
        stdout: b"1.2.3\n".to_vec(),
        stderr: vec![],
    });
    let mut t: Tool = serde_json::from_str(
        r#"{"command":"test","description":"Example","version":{"args":["-v"]}}"#,
    )
    .unwrap();
    let mut e = Entry::default();
    e.record(&t, true, &output);
    assert_eq!(e.version.as_deref(), Some("1.2.3"));
    let Some(Version::Dynamic(v)) = &mut t.version else {
        unreachable!()
    };
    v.pattern = Some("(".into());
    e.record(&t, true, &output);
    assert_eq!(e.version, None);
    assert_eq!(e.error.as_deref(), Some("invalid pattern"));
    assert!(!e.due(&t));
}

#[test]
fn failed_help_can_recover_after_a_day() {
    let mut e = Entry {
        help_checked: Some(jiff::Timestamp::now().as_second()),
        help_error: Some("timeout".into()),
        ..Default::default()
    };
    assert!(!e.help_due());
    *e.help_checked.as_mut().unwrap() -= DAY;
    assert!(e.help_due());
}

#[test]
fn explicit_uvx_latest_only() {
    let check = |s: &str| uvx_latest(&s.split_whitespace().map(str::to_owned).collect::<Vec<_>>());
    assert!(check("--from example@latest some-tool"));
    assert!(check("--quiet example@latest"));
    assert!(check("--from=example@latest some-tool"));
    assert!(!check("example"));
    assert!(!check("example parameter@latest"));
    assert!(!check("--from example@1.2.3 some-tool"));
}
