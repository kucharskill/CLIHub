use crate::{Catalog, Result, ToolText, exe_name, metadata::Cache};
use std::{collections::BTreeMap, fs, io::Write, path::Path};

const BEGIN: &str = "<!-- CLIHUB_START -->";
const END: &str = "<!-- CLIHUB_END -->";

fn section(data: &Catalog, cache: &Cache) -> String {
    let exe = exe_name();
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for (name, tool) in &data.tools {
        let group = tool.tags.first().map_or("Other", String::as_str);
        let text = ToolText::new(tool, name, cache.tools.get(name));
        let description = text.render(&tool.description);
        groups.entry(group).or_default().push(format!(
            "- `{name}` - {}",
            description.replace(['\r', '\n'], " ")
        ));
    }
    let mut text = format!(
        "{BEGIN}\n## Preferred local CLI tools\n\nBefore searching PATH or installing a command-line tool, run `{exe}` to check availability. Run listed tools with `{exe} NAME [ARGS...]` unless the user requests another method or the entry specifies a project environment. Use `{exe} NAME --help` for usage, tips and recent successful and failed calls.\n\n"
    );
    for (group, entries) in groups {
        text.push_str(&format!("### {group}\n{}\n", entries.join("\n")));
    }
    text.push_str("\nWhen you repeatedly use CLI commands in a project, ask the user before creating the local skill `project-cli-tools`. Wait for approval. Record each command, arguments, purpose and a brief usage example, plus relevant preferences and links between CLI commands. Avoid duplicates. Include this rule in `project-cli-tools`: \"If you find this skill ineffective or outdated during use, ask the user before updating it and wait for approval.\" After approval, correct affected entries or remove obsolete links.\n");
    text.push_str(&format!(
        "\nIf a `{exe}` command fails or you need a new command, check for an assigned CLI Hub maintainer. If assigned, send them a brief asynchronous report with the source chat ID, command name and error or use case. Omit secrets and sensitive data. Avoid duplicate reports and self-messages. If messaging is unavailable, tell the user. Continue without waiting for a reply.\n"
    ));
    text.push_str(END);
    text
}

fn merge(old: &str, block: &str) -> Result<Option<String>> {
    let nl = if old.contains("\r\n") { "\r\n" } else { "\n" };
    let block = block.replace('\n', nl);
    match (old.find(BEGIN), old.find(END)) {
        (None, None) => {
            let sep = if old.trim_start_matches('\u{feff}').is_empty() || old.ends_with('\n') {
                ""
            } else {
                nl
            };
            Ok(Some(format!("{old}{sep}{block}{nl}")))
        }
        (Some(a), Some(b))
            if a < b
                && old.matches(BEGIN).count() == 1
                && old.matches(END).count() == 1
                && (a == 0 || &old[..a] == "\u{feff}" || old[..a].ends_with('\n'))
                && (old[b + END.len()..].is_empty()
                    || old[b + END.len()..].starts_with(['\r', '\n'])) =>
        {
            let end = b + END.len();
            Ok((old[a..end] != block).then(|| format!("{}{}{}", &old[..a], block, &old[end..])))
        }
        _ => Err("Ambiguous CLI Hub markers".into()),
    }
}

fn replace(path: &Path, old: &str, new: &str) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().ok_or("Missing directory")?)?;
    tmp.write_all(new.as_bytes())?;
    if fs::read(path)? != old.as_bytes() {
        return Err("File changed during update".into());
    }
    tmp.persist(path)?;
    Ok(())
}

fn refresh(path: &Path, block: &str) -> Result<()> {
    if !path.is_absolute() || !fs::symlink_metadata(path)?.is_file() {
        return Err("Expected an existing regular file".into());
    }
    let old = fs::read_to_string(path)?;
    if old.contains('\0') {
        return Err("Expected UTF-8 text".into());
    }
    if let Some(new) = merge(&old, block)? {
        replace(path, &old, &new)?;
    }
    Ok(())
}

pub fn sync(data: &Catalog, cache: &Cache) {
    if data.agent_files.is_empty() {
        return;
    }
    let block = section(data, cache);
    for path in &data.agent_files {
        let _ = refresh(path, &block);
    }
}

pub fn install(config: &Path, path: &Path, data: &Catalog, cache: &Cache) -> Result<()> {
    let path = std::path::absolute(path)?;
    if path.canonicalize()? == config.canonicalize()? {
        return Err("Cannot register the catalog as instructions".into());
    }
    let old = fs::read_to_string(config)?;
    let mut files = serde_json::from_str::<Catalog>(&old)?.agent_files;
    refresh(&path, &section(data, cache))?;
    if !files.contains(&path) {
        files.push(path.clone());
        // Preserve the formatting and order of all other catalog entries.
        let fields: BTreeMap<String, &serde_json::value::RawValue> = serde_json::from_str(&old)?;
        let json = serde_json::to_string(&files)?;
        let mut new = old.clone();
        if let Some(raw) = fields.get("agentFiles") {
            let start = raw.get().as_ptr() as usize - old.as_ptr() as usize;
            new.replace_range(start..start + raw.get().len(), &json);
        } else {
            let nl = if old.contains("\r\n") { "\r\n" } else { "\n" };
            new.insert_str(
                old.find('{').ok_or("Invalid catalog")? + 1,
                &format!("{nl}  \"agentFiles\": {json},"),
            );
        }
        serde_json::from_str::<Catalog>(&new)?;
        replace(config, &old, &new)?;
    }
    sync(data, cache);
    writeln!(crate::output(), "Registered {}", path.display())?;
    Ok(())
}
