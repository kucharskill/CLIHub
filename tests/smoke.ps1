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
    $list = (& $exe) -join "\n"
    Assert-Check ($list.Contains('[3] ffmpeg') -and $list.Contains('[1] probe')) 'Inventory'
    $path = & $exe --skill-path
    $t = (Get-Item $path).LastWriteTimeUtc
    $md = Get-Content $path -Raw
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
    $cfg.updatePath = $bin
    $cfg | ConvertTo-Json -Depth 10 | Set-Content $config
    $stream=[IO.File]::OpenWrite($exe)
    try { $stream.Seek(0,'End') | Out-Null; $stream.WriteByte(1) } finally { $stream.Dispose() }
    & $exe --version
    Assert-Check ((Get-FileHash $exe).Hash -eq (Get-FileHash $bin).Hash) 'Running executable update'
    & $exe --version
    Assert-Check ($LASTEXITCODE -eq 0) 'Updated executable'
    node "$PSScriptRoot/metadata.cjs"
    Assert-Check ($LASTEXITCODE -eq 0) 'Metadata tests'
    'Smoke tests passed'
} finally {
    Remove-Item Env:CHUB_TEST_EXE -ErrorAction SilentlyContinue
    if ((Test-Path $stage) -and (Resolve-Path $stage).Path.StartsWith((Join-Path $root '.tmp\smoke '))) {
        Remove-Item -LiteralPath $stage -Recurse -Force
    }
}
