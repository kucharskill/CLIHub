use crate::{
    VERSION, exe_name,
    launcher::{chain_error, search},
    metadata,
};
use serde::Deserialize;
use std::{collections::BTreeMap, env, io::IsTerminal};
#[derive(Deserialize)]
pub(crate) struct DevBuild {
    #[serde(default)]
    pub(crate) command: String,
    #[serde(default)]
    pub(crate) args: Vec<String>,
}

#[derive(Default, Deserialize)]
pub(crate) struct Tool {
    #[serde(rename = "devBuild")]
    pub(crate) dev_build: Option<DevBuild>,
    pub(crate) command: String,
    pub(crate) download: Option<String>,
    #[serde(default)]
    pub(crate) required: Vec<String>,
    #[serde(skip)]
    pub(crate) engine: Option<&'static str>,
    #[serde(default, rename = "searchPath")]
    pub(crate) search_path: Vec<String>,
    #[serde(default)]
    pub(crate) args: Vec<String>,
    #[serde(default, rename = "aliasArgs")]
    pub(crate) alias_args: Vec<String>,
    #[serde(default)]
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) description: String,
    #[serde(default)]
    pub(crate) tags: Vec<String>,
    #[serde(default)]
    pub(crate) skill: String,
    pub(crate) version: Option<metadata::Version>,
    pub(crate) help: Option<metadata::Help>,
}

#[derive(Deserialize)]
pub(crate) struct Catalog {
    #[serde(default)]
    pub(crate) logging: bool,
    #[serde(default, rename = "agentFiles")]
    pub(crate) agent_files: Vec<std::path::PathBuf>,
    #[serde(rename = "updatePath", default)]
    pub(crate) update_path: serde_json::Value,
    pub(crate) tools: BTreeMap<String, Tool>,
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

pub(crate) struct ToolText<'a> {
    pub(crate) name: &'a str,
    pub(crate) version: Option<&'a str>,
    pub(crate) command: String,
    pub(crate) tags: String,
}

impl<'a> ToolText<'a> {
    pub(crate) fn new(tool: &'a Tool, name: &'a str, entry: Option<&'a metadata::Entry>) -> Self {
        let version = match &tool.version {
            Some(metadata::Version::Fixed(v)) => Some(v.as_str()),
            Some(metadata::Version::Dynamic(_)) => entry.and_then(|e| e.version.as_deref()),
            None => None,
        };
        Self {
            name,
            version,
            command: format!("{} {name}", exe_name()),
            tags: tool.tags.join(", "),
        }
    }

    pub(crate) fn render(&self, value: &str) -> String {
        render_text(
            value,
            &[
                ("process.name", exe_name()),
                ("process.version", VERSION),
                ("tool.name", self.name),
                ("tool.version", self.version.unwrap_or_default()),
                ("tool.command", &self.command),
                ("tool.tags", &self.tags),
            ],
        )
    }
}

impl Catalog {
    pub(crate) fn render(&self, cache: &metadata::Cache) -> String {
        let launcher = exe_name();
        let mut list = format!(
            "Available commands via {launcher} NAME [ARGS...] (e.g. {launcher} node --version)\nRun {launcher} NAME --help for usage, agent tips and recent successful and failed calls when available.\nRun {launcher} --update NAME to check one tool for updates, or {launcher} --update for all tools.\n\n",
        );
        if !cache.update_errors.is_empty() {
            let mut warnings = String::new();
            for error in cache.update_errors.values() {
                warnings.push_str(&error.warning());
            }
            warnings.push('\n');
            list.insert_str(0, &warnings);
        }
        let mut available = BTreeMap::new();
        let color = std::io::stdout().is_terminal()
            && env::var_os("NO_COLOR").is_none()
            && env::var("TERM").as_deref() != Ok("dumb");
        for (i, (name, t)) in self.tools.iter().enumerate() {
            let reason = match self.chain(name) {
                Err(err) => Some(err),
                Ok(chain) if chain.download().is_some() => None,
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
            let text = ToolText::new(t, name, entry);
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
        }
        list
    }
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
