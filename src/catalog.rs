use crate::{
    INTRO, VERSION, exe_name,
    launcher::{chain_error, search},
    metadata, update,
};
use serde::Deserialize;
use std::{collections::BTreeMap, env, io::IsTerminal};
#[derive(Default, Deserialize)]
pub(crate) struct Tool {
    pub(crate) command: String,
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

#[derive(Default, Deserialize)]
pub(crate) struct Skill {
    pub(crate) slug: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Catalog {
    #[serde(default)]
    pub(crate) logging: bool,
    #[serde(default)]
    pub(crate) skill: Skill,
    #[serde(rename = "updatePath", default)]
    pub(crate) update_path: serde_json::Value,
    pub(crate) tools: BTreeMap<String, Tool>,
}

pub(crate) fn valid_slug(s: &str) -> bool {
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

pub(crate) struct ToolText<'a> {
    pub(crate) name: &'a str,
    pub(crate) slug: &'a str,
    pub(crate) version: Option<&'a str>,
    pub(crate) command: String,
    pub(crate) tags: String,
}

impl<'a> ToolText<'a> {
    pub(crate) fn new(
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
                ("skill.slug", self.slug),
            ],
        )
    }
}

impl Catalog {
    pub(crate) fn render(
        &self,
        slug: &str,
        date: &str,
        catalog_stamp: &str,
        cache: &metadata::Cache,
    ) -> (String, String) {
        let mut groups = BTreeMap::<&str, Vec<String>>::new();
        let launcher = exe_name();
        let mut list = format!(
            "Available commands via {launcher} NAME [ARGS...] (e.g. {launcher} node --version)\nRun {launcher} NAME --help for usage, agent tips and recent successful and failed calls when available.\nRun {launcher} --update NAME to check one tool for updates, or {launcher} --update for all tools.\n\n",
        );
        let failed = cache
            .update_errors
            .values()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>();
        if !failed.is_empty() {
            list.insert_str(
                0,
                &format!(
                    "WARNING: Updates failed for {}. Immediate attention required.\n\n",
                    failed.into_iter().collect::<Vec<_>>().join(", ")
                ),
            );
        }
        let mut available = BTreeMap::new();
        let color = std::io::stdout().is_terminal()
            && env::var_os("NO_COLOR").is_none()
            && env::var("TERM").as_deref() != Ok("dumb");
        for (i, (name, t)) in self.tools.iter().enumerate() {
            let reason = match self.chain(name) {
                Err(err) => Some(err),
                Ok(chain) if self.private_engine(chain.program, &chain.extra) => None,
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
            r#"---
name: '{slug}'
description: {INTRO} Use {launcher} to find and run a local utility before searching PATH or installing software.
---

# CLI Hub

{launcher} {VERSION}
{catalog_stamp}
Skill updated (UTC): {date}

{INTRO}

## Using and installing this skill

On each use of this skill, run `{launcher}` without arguments. Compare `Catalog updated` and `Skill updated (UTC)` with the timestamps in the installed global copy. If either differs, update that copy from the file at `{launcher} --skill-path` or the Markdown from `{launcher} --skill`, then read it again. Routine updates do not require a new installation prompt.

Use `{launcher} NAME [ARGS...]` with the tool's native arguments. Check the exit code and the expected result. Run `{launcher} --update NAME` to check one tool or `{launcher} --update` for all tools.

Ask about global installation only after the user explicitly asks you to read this skill, you have read it, and it is missing globally. Using the skill in a project alone never triggers that question. Ask separately before creating a project skill. Wait for explicit approval for each scope, including replacement of a differently named installation. Keep these questions in the conversation. Never copy installation prompts or reminders into `AGENTS.md` or other agent files.

## Project experience

- When using this skill in a named project, check for that project's CLI skill. If it exists, review it first as described below and update it during use with new findings from this project. If it is missing and a command proved useful, ask whether to create it locally. Explain its purpose and proposed path. If approved, use the project's skill location. Only in a Git repository, exclude just that skill's directory locally via `git rev-parse --git-path info/exclude` before writing. Verify the exclusion with `git check-ignore`. Never untrack existing files.
- Inside the project skill, record its own absolute `SKILL.md` path and the project name. Keep only useful successes and failures for that project. Include the relevant working directory, sanitized command, expected and actual results, cause if known, and verified fix. Update examples as you work. Omit secrets and raw logs.
- Include the following review procedure in the project skill. On each use in this project, check its own file modification time before any edits. If older than 48 hours, review the current `{launcher}` catalog and available prior chats for this project. Correct stale examples and retain useful failures. Report missing evidence and leave an incomplete review due. After a complete review, save the skill or touch it if unchanged. Use no separate timestamp, ledger or scheduled job.
- Apply this rule to both skills. If `{launcher}` is unavailable, check for a temporary environment issue. If it remains unavailable, ask whether to remove the affected skill. Never delete it without explicit approval.
"#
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
