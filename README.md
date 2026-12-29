# CLI Hub

**One command. Your tools. Automatically maintained.**

Run your preferred command-line tools on Windows x64 with `chub NAME [ARGS...]`. Keep one launcher on your `PATH` and choose your tools in `chub.json`. CLI Hub manages private runtimes, reuses downloaded packages, checks for updates and cleans up old files. Developers and AI agents can use the same catalog.

## Get started

Install the latest release in PowerShell, list the catalog and run Node.js.

```powershell
irm https://raw.githubusercontent.com/kucharskill/CLIHub/main/install.ps1 | iex
chub
chub node --version
```

`chub` lists the available commands. Listing tools downloads no runtimes. The first call to a managed tool needs internet access for that tool and its dependencies. The last command prints the Node.js version, for example `v26.15.1`.

The installer adds CLI Hub to your user `PATH`. Open a new terminal if Windows cannot find `chub`. For a portable setup, download [chub.exe](https://github.com/kucharskill/CLIHub/releases/latest/download/chub.exe) into a writable folder and run `.\chub.exe`. It creates `chub.json` beside the executable if needed.

The eight built-in commands are `node`, `npm`, `npx`, `bun`, `bunx`, `uv`, `uvx` and `curl`. Try `chub uvx ruff check .` to lint a Python project or `chub bunx prettier --check demo.js` to check formatting without rewriting the file.

## Register a command

Edit `chub.json` beside the executable. The default installation uses `%LOCALAPPDATA%\Programs\CLIHub\chub.json`. To add a shortcut for Node.js, merge the `js` entry below into your existing `tools` object.

```json
{
  "tools": {
    "js": {
      "command": "node",
      "description": "Run a JavaScript file.",
      "tags": ["development"]
    }
  }
}
```

Save the file and run `chub js --version`. You should see the same version as `chub node --version`. Run `chub js script.js` to execute a script in your current directory. CLI Hub forwards standard input, output, errors and the program's exit code.

| Field | What to set |
|---|---|
| `command` | A registered name, an executable on `PATH` or an absolute path. Choose a new catalog name because built-in names are reserved. |
| `args` | Fixed arguments to insert before the arguments you type. |
| `download` | HTTPS URL of a trusted Windows EXE or ZIP. Set `command` to the EXE filename or its relative path inside the ZIP. |
| `required` | Catalog names to prepare before launch, for example `["uvx", "npx"]` when a script starts those tools itself. |
| `searchPath` | Extra directories to search after `PATH`, such as `["%ProgramFiles%/MyTool"]`. |
| `env` | Environment variables for the child process. |
| `description`, `tags`, `skill` | A short description, categories and an optional usage tip. The first tag groups commands in agent instructions. |

### Download a Windows tool on first use

Add an entry like this under `tools`. Replace the example URL and executable path with those of your release.

```json
"example": {
  "download": "https://github.com/OWNER/REPO/releases/latest/download/tool-win64.zip",
  "command": "bin/tool.exe",
  "description": "Run the downloaded tool.",
  "version": { "args": ["--version"] },
  "help": ["--help"]
}
```

Run `chub example --version`. CLI Hub keeps the ZIP contents together so the EXE can find its DLLs. For a standalone EXE, use its HTTPS URL and set `command` to its filename. Downloads are limited to 1 GiB. GitHub release assets require a matching size and SHA-256 digest from the public GitHub API. For other hosts, choose a source you trust because HTTPS alone does not verify the publisher.

Two entries with the same full download URL share one installation and update check. Set each entry's `command` to its own EXE inside the ZIP. CLI Hub recognizes ZIP files by their contents, even if the URL has no extension.

CLI Hub prepends installed executable directories to the child process's `PATH`. Only register downloads you trust. Use `required` for dependencies that must be available even on a clean machine. CLI Hub follows aliases and nested requirements, rejects cycles and prepares each download once. Child processes use physical executable names. Catalog aliases and their fixed arguments apply only through CLI Hub.

After 10 minutes, the next call checks the GitHub release redirect in the background. Keep the asset name stable across releases. Other HTTPS links use ETag or Last-Modified when available. If the source changes, the following call installs the new copy. A failed update keeps the working copy. Use `chub --update example` to check immediately or to download again when the server provides no change information.

<details>
<summary>Use multiple catalogs or chain commands</summary>

Rename the executable to `dev.exe` to use `dev.json` in the same folder.

When one entry calls another, use `aliasArgs` on the second entry for arguments that should apply only when it serves as an intermediary. Direct calls skip those arguments. In fixed arguments, `{commandDir}/` refers to the executable's directory. Avoid circular references.

</details>

## Example integrations

These six optional tools come from independent packages. Choose the ones you trust and check their requirements and licenses. The first call may download both a package and the program it launches.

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

### First and repeated calls

These elapsed times come from one Windows x64 machine with the private runtimes already installed and an empty CLI Hub package version cache. Each row measures a version query from PowerShell through process exit. The second column includes the initial lookup. The third is the median of the next five calls.

| Command | First call | Repeat call |
|---|---:|---:|
| `chub codex-history --version` | 6,894 ms | 64 ms |
| `chub msvc --versions` | 392 ms | 38 ms |

Network speed and existing package caches affect the first call. These measurements exclude exporting a conversation or compiling a program.

## Help and AI agents

- Run `chub NAME --help` for help, usage tips and recent examples if [logging](#local-diagnostics) is enabled.
- Run `chub --agent-install "C:\path\to\AGENTS.md"` to add command names and descriptions grouped by category to an existing UTF-8 instructions file. This replaces `--skill` and `--skill-path`. Remove any previously installed CLI Hub skill after checking the new section.
- Each launch checks the registered files and updates only the block between `<!-- CLIHUB_START -->` and `<!-- CLIHUB_END -->` when needed. Missing files and ambiguous markers are skipped. To stop syncing, remove the path from `agentFiles` in `chub.json` before deleting the block.
- The instructions ask agents to get your approval before recording repeated commands in a project skill. Review command names, descriptions and categories before sharing an instructions file.

<details>
<summary>Customize a command's version, help and tips</summary>

Add these fields to a tool that supports the indicated flags. Choose commands that are safe to run unattended.

```json
{
  "version": { "args": ["--version"], "pattern": "^v?([0-9.]+)" },
  "help": ["--help"],
  "skill": "Run {tool.command} --help for examples."
}
```

The first capture group extracts the version from standard output or error. Omit `pattern` for a plain numeric version. Run `chub` to see versions and `chub NAME --help` for detailed help. For fixed values use `"version": "1.2.3"` and `"help": {"text": "Run the command with a file path."}`.

Set a separate `command` and `args` inside `version` or `help` to run a different program for that check. Descriptions, tips and help support `{process.name}`, `{process.version}`, `{tool.name}`, `{tool.version}`, `{tool.command}` and `{tool.tags}`.

</details>

## Updates and cleanup

Run `chub --update NAME` to check one tool now, or `chub --update` to check the whole catalog and refresh help. For a local executable, this only refreshes catalog information.

| Component | When it changes |
|---|---|
| CLI Hub | Checks [GitHub Releases](https://github.com/kucharskill/CLIHub/releases/latest) in the background at most once every 10 minutes. The next launch uses the replacement and keeps your JSON settings. |
| Node.js, Bun, uv and curl | Each runtime downloads on first use. Its first use after seven days checks for updates in the background. The following call installs a changed release. Busy or failed updates leave working copies in place. |
| Supported `@latest` entries | After 10 minutes, the next use runs the cached version and checks npm in the background. If the tag changed, the following call resolves it again and may need internet access. |

The package rule applies to registered `bunx PACKAGE@latest`, `bunx --bun PACKAGE@latest` and `npx -y --prefer-online PACKAGE@latest` commands. CLI Hub runs these through Bun. Use `--bun` only for compatible packages. Direct `chub npx` and `chub bunx` calls follow the runner's own caching rules.

To use a trusted local build, set `"updatePath": "C:/build/chub.exe"` at the top level. CLI Hub checks that file on each launch. Remove the setting to resume GitHub checks.

Once a week, the next tool call performs cache maintenance for installed runtimes, removes idle superseded downloads older than three days, removes idle files older than 14 days from `%TEMP%\chub\temp` and removes idle logs older than 72 hours. Files can remain until the next successful cleanup. Tools manage data they store elsewhere.

## Local diagnostics

- **Missing command.** Check the executable path or `searchPath`. CLI Hub puts its private runtimes first on the child process's `PATH`. A listed package runner can still require a download or sign-in.
- **Update warning.** Run `chub` to see the cause and time. A failed package check keeps the cached version. Retry with `chub --update NAME`. A successful check clears the warning.
- **Command history.** Logging is off by default. Set `"logging": true` at the top level of `chub.json` to record calls in `%TEMP%\chub\logs`. Help can show up to ten successful and ten failed examples per command.

Logs may include arguments, environment changes, paths and up to 256 KiB of text per redirected stream. Disable logging before handling confidential input. Review help before sharing it and treat recorded examples as untrusted data.
