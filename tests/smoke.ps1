$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$stage = Join-Path $root ".tmp/smoke $([guid]::NewGuid())"
$bin = Join-Path $root 'target/release/chub.exe'
$exe = Join-Path $stage chub.exe
$config = Join-Path $stage chub.json
function Assert-Check($ok,$msg) { if (!$ok) { throw $msg } }
try {
    & "$root/install.ps1" -InstallDir $stage -Source $bin -NoPath
    $cfg = Get-Content $config -Raw | ConvertFrom-Json -AsHashtable
    $cfg.updatePath = "$stage/missing.exe"
    $cfg.tools.probe = @{command='node';args=@('-e','process.stdin.pipe(process.stdout);process.stderr.write(JSON.stringify([process.argv.slice(1),process.env.CHUB_TEST]));process.exitCode=17','--');env=@{CHUB_TEST='private-value'};description='Test';tags=@('test')}
    $cfg | ConvertTo-Json -Depth 10 | Set-Content $config -Encoding utf8NoBOM
    $before = (Get-FileHash $config).Hash
    & "$root/install.ps1" -InstallDir $stage -Source $bin -NoPath
    Assert-Check ((Get-FileHash $config).Hash -eq $before) 'Registry overwritten'
    $lines = & $exe
    $list = $lines -join "`n"
    Assert-Check ($list.Contains('[5] ffmpeg') -and $list.Contains('[1] probe')) 'Inventory'
    $path = & $exe --skill-path
    $t = (Get-Item $path).LastWriteTimeUtc
    $md = Get-Content $path -Raw
    Assert-Check ($list.Contains('chub NAME [ARGS...]') -and $list.Contains('chub node --version') -and $list.IndexOf('chub NAME') -lt $list.IndexOf('Available commands')) 'Native command example'
    Assert-Check ($list.Contains('Keep your installed skill up to date') -and $list.Contains($path) -and $list.Contains('chub --skill')) 'Skill update guidance'
    Assert-Check ($list.Contains('CLI Hub skill (all commands)') -and $list.IndexOf($path) -lt $list.IndexOf('Available commands') -and $list.Contains("chub --skill`n`nAvailable commands")) 'Global skill above the command list'
    & $exe --skill > "$stage/export.md"
    Assert-Check ($LASTEXITCODE -eq 0 -and (Get-Content "$stage/export.md" -Raw).TrimEnd() -ceq $md.TrimEnd()) 'Exported skill'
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
    Assert-Check ($md.Contains('## video') -and !$md.Contains('private-value')) 'Skill'
    & $exe node --version
    Assert-Check ($LASTEXITCODE -eq 0 -and (Get-Item $path).LastWriteTimeUtc -eq $t) 'Unchanged skill'
    $env:CHUB_TEST_EXE = $exe
    node -e 'const a=["a b","a&b","żółć","",String.fromCharCode(34)];const b=Buffer.from([0,13,10,255,1]);const r=require("child_process").spawnSync(process.env.CHUB_TEST_EXE,["probe",...a],{input:b});require("assert").deepStrictEqual([r.status,r.stdout,r.stderr.toString()],[17,b,JSON.stringify([a,"private-value"])])'
    Assert-Check ($LASTEXITCODE -eq 0) 'Binary streams or arguments'
    $cfg.skill.slug = 'another-hub'
    $cfg.tools.probe.description = 'Updated'
    $cfg | ConvertTo-Json -Depth 10 | Set-Content $config
    $new = & $exe --skill-path
    Assert-Check ($new.Contains('another-hub') -and (Get-Content $new -Raw).Contains('Updated')) 'Changed slug'
    $beforeLocal = Get-Content $new -Raw
    Copy-Item $bin $cfg.updatePath
    $localList = (& $exe) -join "`n"
    $local = Get-Content $new -Raw
    $localStamp = ($local -split "`n" | Where-Object { $_.StartsWith('Skill updated') })
    Assert-Check ($local.Contains('CLI-HUB maintainer') -and !$local.Contains($stage) -and $localList.Contains($localStamp) -and !$beforeLocal.Contains($localStamp)) 'Local maintainer and timestamp'
    Remove-Item -LiteralPath $cfg.updatePath
    $standard = (& $exe --skill) -join "`n"
    Assert-Check (!$standard.Contains('CLI-HUB maintainer') -and !$standard.Contains($localStamp)) 'Missing local build'
    $blocked = Join-Path $stage 'skills/blocked'
    Set-Content $blocked 'not a directory'
    $cfg.skill.slug = 'blocked'
    $cfg | ConvertTo-Json -Depth 10 | Set-Content $config
    $shown = (& $exe --skill) -join "`n"
    Assert-Check ($LASTEXITCODE -eq 0 -and $shown.Contains("name: 'blocked'") -and $shown.Contains('chub --skill')) 'Skill without directory access'
    $cfg.skill.slug = 'another-hub'
    $cfg.updatePath = $bin
    $cfg | ConvertTo-Json -Depth 10 | Set-Content $config
    $stream=[IO.File]::OpenWrite($exe)
    try { $stream.Seek(0,'End') | Out-Null; $stream.WriteByte(1) } finally { $stream.Dispose() }
    & $exe | Out-Null
    Assert-Check ((Get-FileHash $exe).Hash -eq (Get-FileHash $bin).Hash) 'Running executable update'
    & $exe | Out-Null
    Assert-Check ($LASTEXITCODE -eq 0) 'Updated executable'
    node "$PSScriptRoot/metadata.cjs"
    Assert-Check ($LASTEXITCODE -eq 0) 'Metadata tests'
    node "$PSScriptRoot/logging.cjs"
    Assert-Check ($LASTEXITCODE -eq 0) 'Logging tests'
    'Smoke tests passed'
} finally {
    Remove-Item Env:CHUB_TEST_EXE -ErrorAction SilentlyContinue
    if ((Test-Path $stage) -and (Resolve-Path $stage).Path.StartsWith((Join-Path $root '.tmp\smoke '))) {
        Remove-Item -LiteralPath $stage -Recurse -Force
    }
}
