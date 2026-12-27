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
    $state = [IO.Directory]::CreateDirectory("$env:TEMP/bare").FullName
    [IO.File]::WriteAllText("$state/update.lock",[DateTimeOffset]::UtcNow.ToUnixTimeSeconds())
    $inventory = & $portable
    $initial = Get-Content "$stage/bare.json" -Raw | ConvertFrom-Json -AsHashtable
    Assert-Check ($initial.tools.Count -eq 0 -and $initial.updatePath -eq 'https://api.github.com/repos/kucharskill/CLIHub/releases/latest') 'Portable defaults'
    Assert-Check (($inventory -match '^\[\d+\] bare ').Count -eq 8) 'Portable commands'
    $cfg = Get-Content $config -Raw | ConvertFrom-Json -AsHashtable
    Assert-Check ($cfg.tools.Count -eq 0 -and $cfg.updatePath -like 'https://*/CLIHub/releases/latest') 'Private catalog starts empty'
    $cfg.skill = @{}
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
    $path = & $exe --skill-path
    $t = (Get-Item $path).LastWriteTimeUtc
    $md = Get-Content $path -Raw
    Assert-Check ($list.Contains('Available commands via chub NAME [ARGS...] (e.g. chub node --version)') -and !$list.Contains('Prefix native commands')) 'Native command example'
    Assert-Check ($list.Contains('Keep your installed skill up to date') -and $list.Contains('%TEMP%\chub\skills\SKILL.md') -and $list.Contains('chub --skill')) 'Skill update guidance'
    Assert-Check ($list.Contains('CLI Hub skill (all commands)') -and $list.IndexOf('%TEMP%') -lt $list.IndexOf('Available commands') -and $list.Contains("chub --skill`n`nAvailable commands")) 'Global skill above the command list'
    & $exe --skill > "$stage/export.md"
    Assert-Check ($LASTEXITCODE -eq 0 -and (Get-Content "$stage/export.md" -Raw).TrimEnd() -ceq $md.TrimEnd()) 'Exported skill'
    $date = '[chub] Catalog updated: ' + (Get-Item $config).LastWriteTimeUtc.ToString('yyyy-MM-dd HH:mm:ss') + ' UTC'
    Assert-Check ($list.Contains($date) -and $md.Contains($date)) 'JSON timestamp'
    Assert-Check ($md.Contains("name: 'chub-prefered-local-cli-tools-for-ai-agents'")) 'Default skill name'
    foreach ($rule in 'only after the user explicitly asks you to read this skill','you have read it, and it is missing globally','Routine updates do not require a new installation prompt','update it during use with new findings from this project','On each use in this project','explicit approval for each scope','Only in a Git repository','git check-ignore','own absolute','48 hours','available prior chats','successes and failures','ask whether to remove') {
        Assert-Check ($md.Contains($rule) -and !$list.Contains($rule)) "Skill-only rule $rule"
    }
    $version = $lines[0]
    Assert-Check ($version -match '^chub \S+$' -and ($md -split "`n") -contains $version) 'Matching launcher version'
    if ($env:CHUB_VERSION) { Assert-Check ($version -eq "chub $env:CHUB_VERSION") 'Unexpected release version' }
    foreach ($flag in '--help','--version') {
        $errorText = & $exe $flag 2>&1
        Assert-Check ($LASTEXITCODE -eq 1 -and "$errorText".Contains("Unknown command $flag")) 'No built-in help/version flags'
    }
    $stamp = [regex]::Match($md, '(?m)^Skill updated \(UTC\): \d{4}-\d\d-\d\d \d\d:\d\d:\d\d$').Value
    Assert-Check ($stamp -and $list.Contains($stamp) -and $list.IndexOf('AI agents') -gt 0 -and $list.IndexOf('AI agents') -lt $list.IndexOf('Available commands')) 'Agent catalog heading'
    Assert-Check ($md.Contains('AI agents') -and $md.Contains('AGENTS.md') -and $md.Contains('without arguments') -and !$md.Contains('CLI-HUB maintainer')) 'Standard skill'
    Assert-Check ($md.Contains('## network') -and !$md.Contains('private-value')) 'Skill'
    Assert-Check ($list.Contains('[8] chub bunx ') -and $list.Contains('[7] chub curl ')) 'Bundled aliases'
    Assert-Check ((Test-Path "$env:TEMP/chub/update.lock") -and !(Test-Path "$stage/chub.lock")) 'Temporary lock'
    $env:CHUB_TEST_EXE = $exe
    node "$PSScriptRoot/engines.cjs"
    Assert-Check ($LASTEXITCODE -eq 0) 'Private runtime checks'
    & $exe node --version
    $t = (Get-Item $path).LastWriteTimeUtc
    & $exe node --version
    Assert-Check ($LASTEXITCODE -eq 0 -and (Get-Item $path).LastWriteTimeUtc -eq $t) 'Unchanged skill'
    $env:CHUB_TEST_EXE = $exe
    node -e 'const a=["a b","a&b","żółć","",String.fromCharCode(34)];const b=Buffer.from([0,13,10,255,1]);const r=require("child_process").spawnSync(process.env.CHUB_TEST_EXE,["probe",...a],{input:b});require("assert").deepStrictEqual([r.status,r.stdout,r.stderr.toString()],[17,b,JSON.stringify([a,"private-value"])])'
    Assert-Check ($LASTEXITCODE -eq 0) 'Binary streams or arguments'
    $cfg.skill.slug = 'another-hub'
    $cfg.tools.probe.description = 'Updated'
    $cfg | ConvertTo-Json -Depth 10 | Set-Content $config
    $new = & $exe --skill-path
    Assert-Check ($new -eq $path -and (Get-Content $new -Raw).Contains("name: 'another-hub'") -and (Get-Content $new -Raw).Contains('Updated')) 'Changed slug'
    $beforeLocal = Get-Content $new -Raw
    Copy-Item $bin $cfg.updatePath
    $localList = (& $exe) -join "`n"
    $local = Get-Content $new -Raw
    $localStamp = ($local -split "`n" | Where-Object { $_.StartsWith('Skill updated') })
    Assert-Check ($local.Contains('CLI-HUB maintainer') -and !$local.Contains($stage) -and $localList.Contains($localStamp) -and !$beforeLocal.Contains($localStamp)) 'Local maintainer and timestamp'
    Remove-Item -LiteralPath $cfg.updatePath
    $standard = (& $exe --skill) -join "`n"
    Assert-Check (!$standard.Contains('CLI-HUB maintainer') -and !$standard.Contains($localStamp)) 'Missing local build'
    $blocked = Split-Path $new
    Move-Item -LiteralPath $blocked -Destination "$blocked.saved"
    Set-Content $blocked 'not a directory'
    $cfg.skill.slug = 'blocked'
    $cfg | ConvertTo-Json -Depth 10 | Set-Content $config
    $shown = (& $exe --skill) -join "`n"
    Assert-Check ($LASTEXITCODE -eq 0 -and $shown.Contains("name: 'blocked'") -and $shown.Contains('chub --skill')) 'Skill without directory access'
    Remove-Item -LiteralPath $blocked
    $cfg.skill.slug = 'another-hub'
    $cfg.updatePath = $bin
    $cfg | ConvertTo-Json -Depth 10 | Set-Content $config
    $stream=[IO.File]::OpenWrite($exe)
    try { $stream.Seek(0,'End') | Out-Null; $stream.WriteByte(1) } finally { $stream.Dispose() }
    & $exe | Out-Null
    Assert-Check ((Get-FileHash $exe).Hash -eq (Get-FileHash $bin).Hash) 'Running executable update'
    & $exe | Out-Null
    Assert-Check ($LASTEXITCODE -eq 0) 'Updated executable'
    Assert-Check ($path -eq (Join-Path $env:TEMP 'chub/skills/SKILL.md') -and (Test-Path $path)) 'Recreated skill'
    $dev = Join-Path $stage dev.exe
    Copy-Item $bin $dev
    $cfg.Remove('skill')
    $cfg.logging = $true
    $cfg.tools.probe.description = 'Use {tool.command} ({tool.tags})'
    $cfg.tools.probe.help = @{text='For {skill.slug} {process.version} [{tool.version}] {unknown}'}
    $cfg.tools.probe.skill = 'Try {process.name} {tool.name}'
    $cfg | ConvertTo-Json -Depth 10 | Set-Content "$stage/dev.json"
    $stream=[IO.File]::OpenWrite($dev)
    try { $stream.Seek(0,'End') | Out-Null; $stream.WriteByte(1) } finally { $stream.Dispose() }
    $catalog = (& $dev) -join "`n"
    Assert-Check ($catalog.Contains('via dev NAME') -and $catalog.Contains('dev probe') -and !$catalog.Contains('chub')) 'Renamed catalog'
    Assert-Check ((Get-FileHash $dev).Hash -eq (Get-FileHash $bin).Hash) 'Renamed local update'
    $devPath = & $dev --skill-path
    $devMd = Get-Content $devPath -Raw
    Assert-Check ($devPath -eq (Join-Path $env:TEMP 'dev/skills/SKILL.md') -and $devMd.Contains("name: 'dev'") -and $devMd.Contains('Try dev probe') -and $devMd.Contains('Use dev probe (test)')) 'Renamed skill'
    $probeHelp = (& $dev probe --help) -join "`n"
    Assert-Check ($probeHelp.Contains("For dev $($version.Substring(5)) [] {unknown}") -and $catalog.Contains('Use dev probe (test)')) 'Template fields'
    Assert-Check (!$devMd.Contains('For dev ') -and $devMd.Contains('dev NAME --help')) 'Compact skill with on-demand help'
    Assert-Check ((Test-Path "$env:TEMP/dev/logs/_dev/*.jsonl") -and (Test-Path "$env:TEMP/dev/*/cache.json")) 'Renamed logs and cache'
    Assert-Check ((Get-Content $path -Raw).Contains("name: 'another-hub'")) 'Original skill intact'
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
