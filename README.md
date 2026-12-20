# CLI Hub

Run local command-line programs through a single Windows x64 executable. Install the latest release in PowerShell and list the registered commands.

```powershell
irm https://raw.githubusercontent.com/kucharskill/CLIHub/main/install.ps1 | iex
chub
```

The initial catalog lists `ffmpeg` and `node`. Run `chub node --version` to print the version of Node.js installed on your machine. The FFmpeg example needs Node.js with npm and downloads the runtime on first use.

## Register a command

Edit `%LOCALAPPDATA%\Programs\CLIHub\chub.json`. This example registers one tool.

```json
{
  "skill": { "slug": "cli-hub" },
  "tools": {
    "node": {
      "command": "node",
      "description": "Run JavaScript with Node.js.",
      "tags": ["development"],
      "skill": "Use --version to check the installed version."
    }
  }
}
```

Use a program name or an absolute executable path. Optional `args` are fixed arguments placed before yours. Optional `env` sets environment variables for the child process. For `npx`, CLI Hub runs Node.js with npm's npx-cli.js directly. Only register commands and packages you trust.

Run `chub NAME` followed by the program's usual arguments. It inherits the current directory and standard streams. CLI Hub returns its exit code.

## Catalog

Run `chub --skill-path` to locate the generated Markdown catalog or `chub --skill` to print it. Commands are grouped by their first tag. Keep descriptions, tags and optional skill hints suitable for sharing. The catalog excludes environment variables and fixed arguments.

The launcher refreshes the generated file beside the executable under `skills/<slug>/SKILL.md` when the catalog changes. Compare a copied catalog's timestamp with `chub --version` to check freshness.

## Updates

Run the installer again to reinstall or upgrade without replacing your registry. It adds the installation directory to your user PATH. Use a new terminal if an existing shell cannot find chub.

On launch, CLI Hub checks GitHub Releases in the background at most once every ten minutes using Windows curl. It verifies the asset's SHA-256 digest. The next launch uses the replacement.

For local builds, add a top-level entry such as `"updatePath": "C:/build/chub.exe"`. Each launch checks that trusted file instead of GitHub. Missing files leave the installed executable in place. Remove the entry to resume GitHub checks.
