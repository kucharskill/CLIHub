# CLI Hub

**One command. Your tools. Automatically maintained.**

CLI Hub gives developers and AI agents one command on Windows x64 to run their preferred tools. Put `chub.exe` on your `PATH` and choose what goes in `chub.json`. CLI Hub manages private runtimes, checks for updates and periodically removes old files.

## Get started

Install the latest release in PowerShell, list the catalog and run Node.js.

```powershell
irm https://raw.githubusercontent.com/kucharskill/CLIHub/main/install.ps1 | iex
chub
chub node --version
```

Run `chub` without arguments to see the launcher version, skill timestamp and available commands. The eight built-in commands are `node`, `npm`, `npx`, `bun`, `bunx`, `uv`, `uvx` and `curl`. The first tool call needs internet access. You can also put the release executable in a writable directory and run it directly. It creates a matching JSON file with the GitHub update URL and an empty `tools` object if the file is missing.

The last command prints the Node.js version, for example `v26.15.1`. Here is what CLI Hub manages for you.

| Feature | How it works |
|---|---|
| Portable setup | Keep the executable and its JSON catalog together. CLI Hub can recreate the managed runtimes in your temporary directory. |
| Fast repeat calls | Registered package commands reuse a resolved version and cached files. Your arguments follow the tool name as usual. |
| Automatic updates | CLI Hub checks for launcher releases, runtime updates and changes to supported `@latest` entries on separate schedules. |
| Automatic cleanup | After a successful weekly runtime check, CLI Hub runs cache maintenance and removes eligible old temporary files and logs. |
| Agent support | Run `chub --skill` for a generated Markdown catalog. Run `chub NAME --help` for usage, tips and recent examples when logging is enabled. |

## Example integrations

Two built-in commands let you try tools immediately. From a Python project, run `chub uvx ruff check .` to list lint findings. Run `chub bunx prettier --check demo.js` to check formatting without rewriting the file.

For frequently used tools, give each command a short name. The following examples use independent, optional packages. Choose the ones you trust and merge their entries into the `tools` object beside your existing commands. Each package has its own requirements, licenses and download behavior.

| Task | Command | Expected result |
|---|---|---|
| Convert a video | `chub ffmpeg -i input.mp4 output.webm` | Creates a WebM video. |
| Convert Markdown to Word | `chub pandoc input.md -o output.docx` | Creates a Word document. |
| Select a PHP release | `chub php 8.5 -v` | Prints the selected PHP 8.5 version. |
| Compile C++ for x64 | `chub msvc v143x64 cl main.cpp` | Builds `main.exe`. Requires applicable Microsoft licenses. |
| Compare object files | `chub objdiff diff -1 target.o -2 base.o -o -` | Writes the comparison as JSON to stdout. |
| Export a local Codex conversation | `chub codex-history <thread-id>` | Returns the path to a Markdown export. Replace the placeholder with a real thread ID. |

<details>
<summary>Show the six optional entries in a minimal chub.json</summary>

```json
{
  "tools": {
    "ffmpeg": {
      "command": "bunx",
      "args": ["--bun", "mcp-ffmpeg-runtime@latest", "ffmpeg"],
      "description": "Convert audio and video."
    },
    "pandoc": {
      "command": "bunx",
      "args": ["--bun", "mcp-pandoc-runtime@latest", "pandoc"],
      "description": "Convert documents."
    },
    "php": {
      "command": "bunx",
      "args": ["--bun", "php-cli-runtime@latest"],
      "description": "Run PHP scripts."
    },
    "msvc": {
      "command": "bunx",
      "args": ["--bun", "msvc-runtime@latest"],
      "description": "Build C and C++ programs."
    },
    "objdiff": {
      "command": "bunx",
      "args": ["--bun", "objdiff-runtime@latest"],
      "description": "Compare object files."
    },
    "codex-history": {
      "command": "bunx",
      "args": ["--bun", "codex-history-export@latest"],
      "description": "Export a local Codex conversation to Markdown."
    }
  }
}
```

</details>

Save the file and run `chub` again. For example, `chub ffmpeg -i input.mp4 output.webm` now supplies the package and the `ffmpeg` subcommand for you. The first call may download both a package and the program it launches.

### First and repeated calls

These elapsed times come from one Windows x64 machine with the private runtimes already installed and an empty CLI Hub package version cache. Each row measures a version query from PowerShell through process exit. The second column includes the initial lookup. The third is the median of the next five calls.

| Command | First call | Repeat call |
|---|---:|---:|
| `chub codex-history --version` | 6,894 ms | 64 ms |
| `chub msvc --versions` | 392 ms | 38 ms |

Network speed and existing package caches affect the first call. These measurements exclude exporting a conversation or compiling a program.

## Private runtimes

Before launching any catalog command, CLI Hub prepares its private runtimes. Listing the catalog alone skips this step. If a runtime is missing, the command waits for installation and requires a successful download. CLI Hub gets Windows x64 archives from [Node.js LTS](https://nodejs.org/dist/), [Bun releases](https://github.com/oven-sh/bun/releases/latest), [Astral uv releases](https://github.com/astral-sh/uv/releases/latest) and [curl for Windows](https://curl.se/windows/). `uv` and `uvx` share one installation and update together. CLI Hub downloads over HTTPS and unpacks with Windows tar, checks each archive against the published SHA-256 digest and verifies the executable version before switching. Managed runtimes live under `%TEMP%\chub\runtimes`. Deleting that folder triggers a fresh download on the next use.

Each tool launch checks for `node.exe`, `npm-cli.js`, `npx-cli.js`, `bun.exe`, `uv.exe`, `uvx.exe`, `curl.exe` and `libcurl-x64.dll`. The modification time of `node.exe` sets one seven-day schedule for the entire set. When the check is due, CLI Hub checks all runtimes and resets the clock only after all checks succeed. A busy runtime or failed update keeps its working copy and leaves the check due. CLI Hub removes obsolete installations after a successful switch.

Every launched command inherits the private runtime directories at the front of its `PATH` in Node.js, Bun, uv, curl order, followed by its configured or inherited entries. These changes and the npm, Bun and uv cache settings apply only to child processes. Package caches live under `%TEMP%\chub\cache`. On Windows Bun also uses `%LOCALAPPDATA%\bun-temp` for executable packages.

### Weekly cleanup

After a successful weekly check, CLI Hub runs npm cache verification and Bun and uv cache pruning. It also checks for idle npm execution environments and Bun temporary and transpiler files older than three days. It removes idle files older than 14 days from `%TEMP%\chub\temp` and applies a separate [log retention policy](#local-diagnostics). Tools that keep data elsewhere manage their own cleanup.

## Register a command

Edit `%LOCALAPPDATA%\Programs\CLIHub\chub.json`. This example registers one tool.

```json
{
  "skill": { "slug": "cli-hub" },
  "tools": {
    "js": {
      "command": "node",
      "description": "Run a JavaScript file.",
      "tags": ["development"]
    }
  }
}
```

The eight built-in names are reserved. CLI Hub ignores definitions with those names. Rename any custom overrides before upgrading. Use a distinct name and an absolute executable path for another installation. CLI Hub checks absolute directories on `PATH` first, then the optional `searchPath` directories in order. A directory can start with an environment variable such as `%ProgramFiles%`. Missing directories are skipped. Absolute program paths bypass the directory search. These settings leave your system `PATH` unchanged.

On Windows, an extension listed in `PATHEXT` selects the exact filename regardless of case. If `PATHEXT` is missing or empty, CLI Hub uses `.COM;.EXE;.BAT;.CMD`. For names without a recognized extension, it tries `.exe`, `.cmd`, `.bat`, then the supplied name in each directory. For example, `tool.v2` can resolve to `tool.v2.cmd`. Script files that need an interpreter still require an explicit command such as `node`.

A `command` can name another registered tool. For example, add this entry alongside `js` in `tools`.

```json
{
  "ffmpeg": { "command": "npx", "args": ["-y", "--prefer-online", "mcp-ffmpeg-runtime@latest", "ffmpeg"], "description": "Convert audio and video." }
}
```

Direct calls to `chub npm`, `chub npx` and `chub bunx` use Node.js or Bun directly. For the example above, `chub ffmpeg -version` uses `bun x` internally. Bun chooses the interpreter, including Node.js when required by the package. CLI Hub appends `aliasArgs` after a tool’s fixed `args` only when another entry uses it as an intermediary. Direct calls such as `chub npx --version` skip `npx.aliasArgs`. The prefix `{commandDir}/` in fixed arguments points to the executable directory. CLI Hub checks only the executable. The runtime reports missing scripts when launched.

References match exact catalog keys. A self-reference or an unregistered name selects a native command. Cycles between entries disable the affected commands. The requested tool takes precedence for environment overrides and extra search directories. Only register trusted programs and directories.

Optional `args` are fixed arguments placed before yours. Optional `env` sets environment variables for the child process.

Run `chub NAME` followed by the program's usual arguments. It inherits the current directory and standard streams. CLI Hub returns its exit code.

## Catalog

Each launch checks for the configured programs without running them. The catalog and skill identify the missing command, for example `Currently unavailable. Command "npm" not found.` The terminal also shows them in gray unless `NO_COLOR` is set. This check covers the launcher executable for package runners such as `npx` and `uvx`. Package availability and account access are checked when you run the tool.

Run `chub --skill-path` to locate the generated Markdown catalog. If you cannot access that path, use `chub --skill` to read it or `chub --skill > SKILL.md` to save a copy. Update the installed copy whenever the `Skill updated (UTC)` timestamp changes.

Commands are grouped by their first tag. Keep descriptions, tags and optional skill hints suitable for sharing. The catalog excludes environment variables and fixed arguments.

The launcher checks `%TEMP%\chub\skills\SKILL.md` on each run and writes it only when missing or changed. Renaming `chub.exe` to `dev.exe` selects `dev.json` beside it and moves the location for generated files, logs and cache to `%TEMP%\dev`. The optional `skill.slug` overrides the generated skill name without changing the path. Copies with the same executable name share the generated skill path. Before using an installed copy, run `chub` without arguments and compare the `Skill updated (UTC)` timestamps. If they differ, replace the copy with the file listed under `Skill` and read it again. The skill timestamp tracks content changes. The separate `Catalog updated` timestamp shows the JSON modification time in UTC. It appears in the list, expanded help and refresh output. Update the installed skill when either timestamp changes.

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

Registered entries using `npx -y --prefer-online PACKAGE@latest`, `bunx PACKAGE@latest` or `bunx --bun PACKAGE@latest` share a cached version for each package. CLI Hub queries npm for the exact version and passes it to `bun x` in your working directory. Commands and their configured version and help checks use the same routing. Choose `--bun` only for packages you have tested with Bun. Direct calls to `chub npx` and `chub bunx` use the package runner's own caching rules.

After 10 minutes, the next use runs the cached version immediately and checks the npm `latest` tag in the background. If the tag changes, even to an earlier version, CLI Hub discards the cached version. The next use resolves the package again and may need network access. A failed check preserves the cached version. Run `chub` to see which checks failed. The warning clears after a successful check.

Run `chub --update NAME` to check one tool immediately and wait for the result or `chub --update` to check all tools and refresh their help. The previous `--refresh` spelling still works. For tools configured to fetch the latest release, help shows the update command, the known version and the last recorded check when available. For local executables, the command only refreshes catalog information. Each automatic probe has 15 seconds and a capture limit of 64 KiB per stream. The catalog and skill omit the version until a check succeeds. Check the per-installation cache under `%TEMP%\chub\<hash>\cache.json` for the last attempt and error.

## Local diagnostics

Set `"logging": true` at the top level of `chub.json` to record calls. Logging is off by default. On Windows, look in `%TEMP%\chub\logs\<command>\<PID>_<YYYYMMDDHHMMSS>.jsonl` (UTC). A suffix distinguishes calls made by the same process in the same second. Catalog requests and unknown commands use `_chub`.

The start event records process IDs, working directory, executable, arguments and incoming environment differences. Only variables added or changed relative to the Windows user environment without inheritance are included. The comparison precedes registry overrides. If Windows cannot provide a baseline, `env` is null. The exit event includes the exit code or error and elapsed milliseconds. An interrupted launcher may leave a log without an exit event. Automatic version and help checks use `version_probe` and `help_probe`.

For redirected commands, the launcher forwards the streams and records up to 256 KiB of text per stream. It stops recording content when it detects binary data and continues counting bytes. Interactive calls and catalog requests record metadata only. If the log cannot be created, the command still runs.

Logs stay local and can contain sensitive information. The launcher masks common credential fields and patterns, but cannot recognize every secret. Use a private temporary directory and disable logging before handling confidential input.

Weekly cleanup removes idle `.jsonl` files last modified more than 72 hours ago and empty command folders. Older logs can remain until the next successful weekly check. Once a log is removed, its examples disappear from command help.

## Updates

Run the installer again to reinstall or upgrade without replacing your registry. It adds the installation directory to your user PATH. Use a new terminal if an existing shell cannot find chub.

On launch, CLI Hub checks GitHub Releases in the background at most once every ten minutes using its own HTTPS client. The updater coordinates checks through `%TEMP%\chub\update.lock`. Only the executable is updated. It verifies the asset's SHA-256 digest. The next launch uses the replacement.

For local builds, add a top-level entry such as `"updatePath": "C:/build/chub.exe"`. Each launch checks that trusted file instead of GitHub. While the file is readable, the generated skill directs agents to the CLI-HUB maintainer defined in their global `AGENTS.md`, if assigned. Missing files leave the installed executable in place. Remove the entry to resume GitHub checks.
