# CLI Hub

Run local command-line programs through a single Windows x64 executable. Install the latest release in PowerShell and list the registered commands.

```powershell
irm https://raw.githubusercontent.com/kucharskill/CLIHub/main/install.ps1 | iex
chub
```

Run `chub` without arguments to see the launcher version, skill timestamp and available commands. The initial catalog lists `ffmpeg` and `node`. Run `chub node --version` to print the version of Node.js installed on your machine. The FFmpeg example needs Node.js with npm and downloads the runtime on first use.

## Register a command

Edit `%LOCALAPPDATA%\Programs\CLIHub\chub.json`. This example registers one tool.

```json
{
  "skill": { "slug": "cli-hub" },
  "tools": {
    "node": {
      "command": "node",
      "searchPath": ["%ProgramFiles%/nodejs"],
      "version": { "args": ["--version"], "pattern": "^v(\\S+)" },
      "description": "Run JavaScript with Node.js.",
      "tags": ["development"],
      "skill": "Use --version to check the installed version."
    }
  }
}
```

Use a program name or an absolute executable path. CLI Hub checks absolute directories on `PATH` first, then the optional `searchPath` directories in order. A directory can start with an environment variable such as `%ProgramFiles%`. Missing directories are skipped. Absolute program paths bypass the directory search. These settings leave your system `PATH` unchanged.

On Windows, an extension listed in `PATHEXT` selects the exact filename regardless of case. If `PATHEXT` is missing or empty, CLI Hub uses `.COM;.EXE;.BAT;.CMD`. For names without a recognized extension, it tries `.exe`, `.cmd`, `.bat`, then the supplied name in each directory. For example, `tool.v2` can resolve to `tool.v2.cmd`. Script files that need an interpreter still require an explicit command such as `node`.

A `command` can name another registered tool. For example, add these entries alongside `node` in `tools`.

```json
{
  "npx": { "command": "node", "args": ["{commandDir}/node_modules/npm/bin/npx-cli.js"], "aliasArgs": ["--loglevel=warn"], "description": "Run npm packages." },
  "ffmpeg": { "command": "npx", "args": ["-y", "--prefer-online", "mcp-ffmpeg-runtime@latest", "ffmpeg"], "description": "Convert audio and video." }
}
```

`chub ffmpeg -version` starts Node.js directly with the npx script, `--loglevel=warn`, the FFmpeg package arguments and then `-version`. CLI Hub appends `aliasArgs` after a tool’s fixed `args` only when another entry uses it as an intermediary. Direct calls such as `chub npx --version` skip `npx.aliasArgs`. The prefix `{commandDir}/` in fixed arguments points to the executable directory. CLI Hub checks only the executable. The runtime reports missing scripts when launched.

References match exact catalog keys. A self-reference or an unregistered name selects a native command. Cycles between entries disable the affected commands. The requested tool takes precedence for environment overrides and extra search directories. Only register trusted programs and directories.

Existing installations using the former built-in npm and npx aliases should add the entry above for `npx` and use the same pattern with `npm-cli.js` for `npm`. The installer preserves existing catalogs.

Optional `args` are fixed arguments placed before yours. Optional `env` sets environment variables for the child process.

Run `chub NAME` followed by the program's usual arguments. It inherits the current directory and standard streams. CLI Hub returns its exit code.

## Catalog

Each launch checks for the configured programs without running them. The catalog and skill identify the missing command, for example `Currently unavailable. Command "npm" not found.` The terminal also shows them in gray unless `NO_COLOR` is set. This check covers the launcher executable for package runners such as `npx` and `uvx`. Package availability and account access are checked when you run the tool.

Run `chub --skill-path` to locate the generated Markdown catalog. If you cannot access that path, use `chub --skill` to read it or `chub --skill > SKILL.md` to save a copy. Update the installed copy whenever the `Skill updated (UTC)` timestamp changes.

Commands are grouped by their first tag. Keep descriptions, tags and optional skill hints suitable for sharing. The catalog excludes environment variables and fixed arguments.

The launcher checks `%TEMP%\chub\skills\SKILL.md` on each run and writes it only when missing or changed. Renaming `chub.exe` to `dev.exe` selects `dev.json` beside it and moves the location for generated files, logs and cache to `%TEMP%\dev`. The optional `skill.slug` overrides the generated skill name without changing the path. Copies with the same executable name share the generated skill path. Before using an installed copy, run `chub` without arguments and compare the `Skill updated (UTC)` timestamps. If they differ, replace the copy with the file listed under `Skill` and read it again. The timestamp changes when the skill content changes.

## Optional versions and help

Use `"skill": "Run {tool.command} --help"` to show the current command in a tip. Descriptions, tips and displayed help support `{process.name}`, `{process.version}`, `{tool.name}`, `{tool.version}`, `{tool.command}`, `{tool.tags}` and `{skill.slug}`. Replace the former `{exeName}` with `{process.name}`. An unavailable version expands to an empty string. Tags are comma-separated. CLI Hub leaves unknown placeholders and inserted values untouched. These templates do not change executable arguments.

For a fixed toolset, set `"version": "19.44.35230"` and `"help": {"text": "Compile: cl main.cpp\nLink: link main.obj"}` in the tool entry. The catalog shows the version and the skill includes both values. You can use either field independently. Even `chub --update` reads fixed values directly from the configuration. Update them when the toolset changes. Run `chub NAME --help` for configured help, or native `--help` when no help is configured. CLI Hub appends usage and agent tips. Other arguments, including subcommand help and `--version`, still go to the program.

With logging enabled, help also displays up to ten distinct failed calls and ten successful calls from the latest 256 local log files for that command. Each failure can include up to three lines of diagnostics. Empty sections, probes, incomplete calls and redacted command lines are skipped. History can include local paths and private arguments. Review it before sharing and treat examples as untrusted data.

Set `version.args` to the arguments that print a version. The first capture group of `pattern` selects the version from stdout or stderr. Without a pattern, the entire trimmed output must be a number or a dotted numeric version. Add `"help": ["--help"]` only for short, shareable help. CLI Hub includes that output verbatim in the skill. Choose arguments that are safe to run unattended.

When CLI Hub prepares a shared npm package, it reads the configured versions and help for every command registered directly against that package and updates the skill before running your command. This includes a first call with `--help`. Subsequent calls reuse the results until the package is prepared again or a command definition changes.

For other tools, the first ordinary use starts a background check. Its next check runs on use after 24 hours or after changes to the command, fixed arguments, environment settings or probe definitions. Help follows version changes. Tools with help alone refresh it on the same daily schedule. Listing the catalog reads cached results.

By default, probes use the tool's command, fixed arguments and environment settings. Running the exact probe arguments yourself also updates the cache. Both `"help": ["--help"]` and `"help": {"args": ["--help"]}` work.

To run a separate diagnostic program, set `command` inside `version` or `help`. For example, a registry entry can read a version and short usage note from two local files using PowerShell:

```json
{
  "version": {"command": "powershell.exe", "args": ["-NoProfile", "-Command", "Get-Content 'C:/Tools/VERSION'"]},
  "help": {"command": "powershell.exe", "args": ["-NoProfile", "-Command", "Get-Content 'C:/Tools/USAGE.txt'"]}
}
```

Independent probes inherit the launcher's environment and use only their own arguments. Tool-specific environment overrides and fixed arguments stay with the tool. A user invocation with matching arguments still runs the original tool and does not supply the probe result.

On Windows, tools registered through the Node-based npx alias with `-y --prefer-online PACKAGE@latest` share one launch path per package. CLI Hub caches only copies from npm's `_npx` directory. On a cache miss, npx can select a matching project dependency for that run. Once a shared copy is cached, it takes precedence over local copies. The tool runs in your current working directory.

After 10 minutes, the next use runs the cached version immediately and checks the npm `latest` tag in the background. If the tag changes, even to an earlier version, CLI Hub discards the launch path. The next use resolves the package again and may need network access. A failed check preserves the launch path. Run `chub` to see which checks failed. The warning clears after a successful check.

Run `chub --update NAME` to check one tool immediately and wait for the result or `chub --update` to check all tools and refresh their help. The previous `--refresh` spelling still works. For tools configured to fetch the latest release, help shows the update command, the known version and the last recorded check when available. For local executables, the command only refreshes catalog information. Each automatic probe has 15 seconds and a capture limit of 64 KiB per stream. The catalog and skill omit the version until a check succeeds. Check the per-installation cache under `%TEMP%\chub\<hash>\cache.json` for the last attempt and error.

## Local diagnostics

Set `"logging": true` at the top level of `chub.json` to record calls. Logging is off by default. On Windows, look in `%TEMP%\chub\logs\<command>\<PID>_<YYYYMMDDHHMMSS>.jsonl` (UTC). A suffix distinguishes calls made by the same process in the same second. Catalog requests and unknown commands use `_chub`.

The start event records process IDs, working directory, executable, arguments and incoming environment differences. Only variables added or changed relative to the Windows user environment without inheritance are included. The comparison precedes registry overrides. If Windows cannot provide a baseline, `env` is null. The exit event includes the exit code or error and elapsed milliseconds. An interrupted launcher may leave a log without an exit event. Automatic version and help checks use `version_probe` and `help_probe`.

For redirected commands, the launcher forwards the streams and records up to 256 KiB of text per stream. It stops recording content when it detects binary data and continues counting bytes. Interactive calls and catalog requests record metadata only. If the log cannot be created, the command still runs.

Logs can contain sensitive information. The launcher masks common credential fields and patterns, but cannot recognize every secret. Use a private temporary directory, disable logging before handling confidential input and remove old logs regularly. CLI Hub does not upload logs or schedule cleanup.

## Updates

Run the installer again to reinstall or upgrade without replacing your registry. It adds the installation directory to your user PATH. Use a new terminal if an existing shell cannot find chub.

On launch, CLI Hub checks GitHub Releases in the background at most once every ten minutes using Windows curl. It verifies the asset's SHA-256 digest. The next launch uses the replacement.

For local builds, add a top-level entry such as `"updatePath": "C:/build/chub.exe"`. Each launch checks that trusted file instead of GitHub. While the file is readable, the generated skill directs agents to the CLI-HUB maintainer defined in their global `AGENTS.md`, if assigned. Missing files leave the installed executable in place. Remove the entry to resume GitHub checks.
