[CmdletBinding()]
param(
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs\CLIHub'),
    [string]$Source,
    [switch]$NoPath
)
$ErrorActionPreference = 'Stop'
$InstallDir = [IO.Directory]::CreateDirectory($InstallDir).FullName
$exe = Join-Path $InstallDir 'chub.exe'
$config = Join-Path $InstallDir 'chub.json'
$temp = Join-Path $InstallDir ([IO.Path]::GetRandomFileName())
$old = "$exe.$PID.old"
$lock = [IO.File]::Open((Join-Path $InstallDir 'chub.lock'),'OpenOrCreate','ReadWrite','None')
try {
    if ($Source) {
        $expected = (Get-FileHash -LiteralPath $Source -Algorithm SHA256).Hash
        Copy-Item -LiteralPath $Source -Destination $temp
    } else {
        $release = Invoke-RestMethod 'https://api.github.com/repos/kucharskill/CLIHub/releases/latest'
        $asset = $release.assets | Where-Object name -eq 'chub.exe'
        if ($asset.digest -notmatch '^sha256:[0-9a-f]{64}$' -or
            $asset.browser_download_url -notlike 'https://github.com/kucharskill/CLIHub/releases/download/*/chub.exe') {
            throw 'Missing release executable or SHA-256 digest.'
        }
        $expected = $asset.digest.Substring(7)
        Invoke-WebRequest -UseBasicParsing -Uri $asset.browser_download_url -OutFile $temp
    }
    if ((Get-FileHash -LiteralPath $temp -Algorithm SHA256).Hash -ne $expected) {
        throw 'Download checksum mismatch.'
    }
    if (!(Test-Path -LiteralPath $config)) {
        $initial = @'
{
  "skill": { "slug": "cli-hub" },
  "tools": {
    "bun": { "command": "bun", "description": "Run JavaScript and TypeScript with Bun.", "tags": ["development"], "version": { "args": ["--version"] } },
    "bunx": { "command": "bun", "args": ["x"], "description": "Run npm package executables with Bun x.", "tags": ["development"], "version": { "args": ["--version"] } },
    "uv": { "command": "uv", "aliasArgs": ["--quiet"], "description": "Manage Python projects, environments and dependencies.", "tags": ["development"], "version": { "args": ["--version"], "pattern": "^uv (\\S+)" } },
    "uvx": { "command": "uv", "args": ["tool", "run"], "description": "Run Python command-line tools in isolated environments.", "tags": ["development"], "version": { "command": "uv", "args": ["--version"], "pattern": "^uv (\\S+)" } },
    "node": { "command": "node", "description": "Run JavaScript with Node.js.", "tags": ["development"] },
    "npm": { "command": "node", "args": ["{commandDir}/node_modules/npm/bin/npm-cli.js"], "aliasArgs": ["--loglevel=warn"], "description": "Manage Node.js packages and run project scripts.", "tags": ["development"] },
    "npx": { "command": "node", "args": ["{commandDir}/node_modules/npm/bin/npx-cli.js"], "aliasArgs": ["--loglevel=warn"], "description": "Run commands from npm packages.", "tags": ["development"] },
    "ffmpeg": {
      "command": "npx",
      "args": ["-y", "--prefer-online", "mcp-ffmpeg-runtime@latest", "ffmpeg"],
      "description": "Convert audio and video.",
      "tags": ["video", "audio"],
      "skill": "Check the output format and destination before converting."
    }
  }
}
'@
        [IO.File]::WriteAllText($config,$initial)
    }
    $replace = Test-Path -LiteralPath $exe
    if ($replace) { [IO.File]::Move($exe,$old) }
    try { [IO.File]::Move($temp,$exe) }
    catch {
        if ($replace) { [IO.File]::Move($old,$exe) }
        throw
    }
    if ($replace) { Remove-Item -LiteralPath $old -ErrorAction SilentlyContinue }
} finally {
    $lock.Dispose()
    Remove-Item -LiteralPath $temp -ErrorAction SilentlyContinue
}
if (!$NoPath) {
    $userPath = [Environment]::GetEnvironmentVariable('Path','User')
    if ($InstallDir -notin ($userPath -split ';')) {
        $newPath = (@($userPath,$InstallDir) | Where-Object { $_ }) -join ';'
        [Environment]::SetEnvironmentVariable('Path',$newPath,'User')
    }
    if ($InstallDir -notin ($env:Path -split ';')) { $env:Path += ";$InstallDir" }
}
Write-Output "Installed $exe"
