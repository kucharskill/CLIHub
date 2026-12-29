$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$stage = Join-Path $root ".tmp/smoke $([guid]::NewGuid())"
$bin = Join-Path $root 'target/release/chub.exe'
$exe = Join-Path $stage chub.exe
$config = Join-Path $stage chub.json
function Assert-Check($ok,$msg) { if (!$ok) { throw $msg } }
$oldTemp, $oldTmp = $env:TEMP, $env:TMP
try {
    $env:TEMP = $env:TMP = (New-Item -ItemType Directory -Path "$stage/temp").FullName
    & "$root/install.ps1" -InstallDir $stage -Source $bin -NoPath
    $portable = Join-Path $stage bare.exe
    Copy-Item $exe $portable
    $launcherHelp = (& $portable --help) -join "`n"
    Assert-Check ($LASTEXITCODE -eq 0 -and $launcherHelp.Contains('bare node --version') -and $launcherHelp.Contains('bare.json') -and $launcherHelp.Contains('bare.exe')) 'Portable launcher help'
    Assert-Check (!(Test-Path "$stage/bare.json")) 'Reading help needs no catalog'
    $example = [regex]::Match($launcherHelp,'(?ms)^\{.*?^\}').Value | ConvertFrom-Json
    Assert-Check ($example.tools.format.command -eq 'bunx' -and $launcherHelp.Contains('devBuild.command')) 'Configuration example and local override'
    $state = [IO.Directory]::CreateDirectory("$env:TEMP/bare").FullName
    [IO.File]::WriteAllText("$state/update.lock",[DateTimeOffset]::UtcNow.ToUnixTimeSeconds())
    $inventory = & $portable
    $initial = Get-Content "$stage/bare.json" -Raw | ConvertFrom-Json -AsHashtable
    Assert-Check ($initial.tools.Count -eq 0 -and $initial.updatePath -eq 'https://api.github.com/repos/kucharskill/CLIHub/releases/latest') 'Portable defaults'
    Assert-Check (($inventory -match '^\[\d+\] bare ').Count -eq 8) 'Portable commands'
    $cfg = Get-Content $config -Raw | ConvertFrom-Json -AsHashtable
    Assert-Check ($cfg.tools.Count -eq 0 -and $cfg.updatePath -like 'https://*/CLIHub/releases/latest') 'Private catalog starts empty'
    $cfg.updatePath = "$stage/missing.exe"
    $cfg.tools.probe = @{command='node';args=@('-e','process.stdin.pipe(process.stdout);process.stderr.write(JSON.stringify([process.argv.slice(1),process.env.CHUB_TEST]));process.exitCode=17','--');env=@{CHUB_TEST='private-value'};description='Test';tags=@('test')}
    $cfg | ConvertTo-Json -Depth 10 | Set-Content $config -Encoding utf8NoBOM
    $before = (Get-FileHash $config).Hash
    & "$root/install.ps1" -InstallDir $stage -Source $bin -NoPath
    Assert-Check ((Get-FileHash $config).Hash -eq $before) 'Registry overwritten'
    $lines = & $exe
    $list = $lines -join "`n"
    Assert-Check ($list.Contains('[9] chub bun ') -and $list.Contains('[1] chub uvx')) 'Inventory'
    Assert-Check ($list.Contains('chub NAME --help') -and $list.Contains('successful and failed calls')) 'Command help guidance'
    $path = Join-Path $stage 'agent ż.md'
    $prefix = "User content`r`n"
    [IO.File]::WriteAllText($path,$prefix,[Text.UTF8Encoding]::new($true))
    & $exe --agent-install $path
    Assert-Check ($LASTEXITCODE -eq 0) 'Register agent'
    $md = Get-Content $path -Raw
    Assert-Check ($md.StartsWith($prefix) -and $md.Contains('### test') -and $md.Contains('- `probe` - Test') -and $md.Contains('MUST ask to add it') -and $md.Contains('Use chub only if the project has no Node.js environment of its own.') -and !$md.Contains('private-value')) 'Agent catalog'
    Assert-Check ([IO.File]::ReadAllBytes($path)[0] -eq 239 -and $md -notmatch '(?<!\r)\n') 'Keep BOM and CRLF'
    $configHash = (Get-FileHash $config).Hash
    & $exe --agent-install $path
    Assert-Check ((Get-FileHash $config).Hash -eq $configHash) 'Idempotent registration'
    $second = Join-Path $stage 'other.md'
    [IO.File]::WriteAllText($second,"other`n")
    & $exe --agent-install $second
    $cfg = Get-Content $config -Raw | ConvertFrom-Json -AsHashtable
    Assert-Check ($cfg.agentFiles.Count -eq 2) 'Register multiple agents'
    Assert-Check ($md.Contains('After successful, useful CLI command use, MUST ask to add it to `project-cli-tools` if missing. Use concise bullets: command, arguments, scope and a real example or usage conditions. Include in the skill: "Propose updating or removing unavailable, unused, outdated or conflicting entries." Always await approval before changes.') -and !$md.Contains('When you repeatedly use CLI commands')) 'Project CLI skill guidance'
    Assert-Check ($md.Contains('If a `chub` command fails') -and $md.Contains('CLI Hub maintainer') -and $md.Contains('Avoid duplicate reports and self-messages')) 'Command reporting guidance'
    $date = '[chub] Catalog updated: ' + (Get-Item $config).LastWriteTimeUtc.ToString('yyyy-MM-dd HH:mm:ss') + ' UTC'
    Assert-Check ((& $exe) -contains $date) 'JSON timestamp'
    $version = $lines[0]
    Assert-Check ($version -match '^chub \S+$') 'Launcher version'
    if ($env:CHUB_VERSION) { Assert-Check ($version -eq "chub $env:CHUB_VERSION") 'Unexpected release version' }
    foreach ($flag in '--version','--skill','--skill-path','-h','/?','--reload') {
        $errorText = & $exe $flag 2>&1
        Assert-Check ($LASTEXITCODE -eq 1 -and "$errorText".Contains("Unknown option: $flag")) "Unknown option $flag"
        Assert-Check ("$errorText".Contains('AGENTS.md, CLAUDE.md, SKILL.md')) 'Agent instructions file examples'
        foreach ($usage in 'NAME [ARGS...]','node --version','NAME --help','--update [NAME]','--refresh [NAME]','--agent-install PATH') {
            Assert-Check ("$errorText".Contains("chub $usage")) "Missing usage for $usage"
        }
    }
    Assert-Check (!$list.Contains('--skill') -and $list.Contains('AI agents')) 'Agent catalog heading'
    Assert-Check ($list.Contains('[8] chub bunx ') -and $list.Contains('[7] chub curl ')) 'Bundled aliases'
    Assert-Check ((Test-Path "$env:TEMP/chub/update.lock") -and !(Test-Path "$stage/chub.lock")) 'Temporary lock'
    $env:CHUB_TEST_EXE = $exe
    node "$PSScriptRoot/engines.cjs"
    Assert-Check ($LASTEXITCODE -eq 0) 'Private runtime checks'
    & $exe node --version
    $t = (Get-Item $path).LastWriteTimeUtc
    & $exe node --version
    Assert-Check ($LASTEXITCODE -eq 0 -and (Get-Item $path).LastWriteTimeUtc -eq $t) 'Unchanged instructions'
    $env:CHUB_TEST_EXE = $exe
    node -e 'const a=["a b","a&b","żółć","",String.fromCharCode(34)];const b=Buffer.from([0,13,10,255,1]);const r=require("child_process").spawnSync(process.env.CHUB_TEST_EXE,["probe",...a],{input:b});require("assert").deepStrictEqual([r.status,r.stdout,r.stderr.toString()],[17,b,JSON.stringify([a,"private-value"])])'
    Assert-Check ($LASTEXITCODE -eq 0) 'Binary streams or arguments'
    $suffix = "Other instructions`r`n"
    [IO.File]::WriteAllText($path, $md.Replace('### test','stale') + $suffix)
    [IO.File]::WriteAllText($second,"other`n")
    & $exe node --version
    Assert-Check ((Get-Content $path -Raw) -ceq ($md+$suffix) -and (Get-Content $second -Raw).Contains('### test')) 'Repair on tool invocation'
    $cfg.tools.probe.tags = @('changed')
    $cfg | ConvertTo-Json -Depth 10 | Set-Content $config
    & $exe | Out-Null
    Assert-Check ((Get-Content $path -Raw) -ceq ($prefix + ((Get-Content $second -Raw).Substring(6).Replace("`n","`r`n")) + $suffix) -and (Get-Content $second -Raw).Contains('### changed')) 'Preserve surrounding instructions'
    Set-Content $second '<!-- CLIHUB_START -->'
    $broken = (Get-FileHash $second).Hash
    Remove-Item -LiteralPath $path
    & $exe node --version
    Assert-Check ($LASTEXITCODE -eq 0 -and !(Test-Path $path) -and (Get-FileHash $second).Hash -eq $broken) 'Missing file and malformed markers'
    $cfg.updatePath = $bin
    $cfg | ConvertTo-Json -Depth 10 | Set-Content $config
    $stream=[IO.File]::OpenWrite($exe)
    try { $stream.Seek(0,'End') | Out-Null; $stream.WriteByte(1) } finally { $stream.Dispose() }
    & $exe | Out-Null
    Assert-Check ((Get-FileHash $exe).Hash -eq (Get-FileHash $bin).Hash) 'Running executable update'
    & $exe | Out-Null
    Assert-Check ($LASTEXITCODE -eq 0) 'Updated executable'
    Assert-Check (!(Test-Path "$env:TEMP/chub/skills/SKILL.md")) 'No generated skill'
    $dev = Join-Path $stage dev.exe
    Copy-Item $bin $dev
    $cfg.Remove('agentFiles')
    $cfg.logging = $true
    $cfg.tools.probe.description = 'Use {tool.command} ({tool.tags})'
    $cfg.tools.probe.help = @{text='For {process.name} {process.version} [{tool.version}] {unknown}'}
    $cfg.tools.probe.skill = 'Try {process.name} {tool.name}'
    $cfg | ConvertTo-Json -Depth 10 | Set-Content "$stage/dev.json"
    $stream=[IO.File]::OpenWrite($dev)
    try { $stream.Seek(0,'End') | Out-Null; $stream.WriteByte(1) } finally { $stream.Dispose() }
    $catalog = (& $dev) -join "`n"
    Assert-Check ($catalog.Contains('via dev NAME') -and $catalog.Contains('dev probe') -and !$catalog.Contains('chub')) 'Renamed catalog'
    Assert-Check ((Get-FileHash $dev).Hash -eq (Get-FileHash $bin).Hash) 'Renamed local update'
    $probeHelp = (& $dev probe --help) -join "`n"
    Assert-Check ($probeHelp.Contains("For dev $($version.Substring(5)) [] {unknown}") -and $catalog.Contains('Use dev probe (changed)')) 'Template fields'
    Assert-Check ($probeHelp.Contains('Try dev probe')) 'Per-command tip'
    Assert-Check ((Test-Path "$env:TEMP/dev/logs/_dev/*.jsonl")) 'Renamed logs'
    node "$PSScriptRoot/metadata.cjs"
    Assert-Check ($LASTEXITCODE -eq 0) 'Metadata tests'
    node "$PSScriptRoot/logging.cjs"
    Assert-Check ($LASTEXITCODE -eq 0) 'Logging tests'
    $env:TEMP = $env:TMP = (New-Item -ItemType Directory -Path "$stage/npm-fixture").FullName
    node "$PSScriptRoot/npx.cjs"
    Assert-Check ($LASTEXITCODE -eq 0) 'Internal npx argument tests'
    'Smoke tests passed'
} finally {
    $env:TEMP, $env:TMP = $oldTemp, $oldTmp
    Remove-Item Env:CHUB_TEST_EXE -ErrorAction SilentlyContinue
    if ((Test-Path $stage) -and (Resolve-Path $stage).Path.StartsWith((Join-Path $root '.tmp\smoke '))) {
        Remove-Item -LiteralPath $stage -Recurse -Force
    }
}
