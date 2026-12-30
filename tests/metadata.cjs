const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const {spawnSync, spawn} = require('node:child_process');
const {once} = require('node:events');
const {setTimeout: delay} = require('node:timers/promises');

const exe = process.env.CHUB_TEST_EXE;
const cwd = path.dirname(exe);
const config = path.join(cwd, 'chub.json');
const env = {...process.env, TEMP: cwd, TMP: cwd};
require('./runtime-fixture.cjs')(cwd);
const log = path.join(cwd, 'calls');
function run(args, status=0) {
  const r = spawnSync(exe, args, {cwd, env, encoding:'utf8', timeout:25000});
  assert.equal(r.status, status, r.stderr || String(r.error));
  return r;
}
async function waitFor(test) {
  for (let i=0; i<100; i++) {
    if (test()) return;
    await delay(50);
  }
  assert.fail('Timed out waiting for background refresh');
}

async function test() {
  fs.writeFileSync(path.join(cwd,'tool.cjs'),String.raw`
const fs=require('node:fs');
const arg=process.argv.slice(2).join(' ');
fs.appendFileSync('calls',arg+'\n');
if (arg==='--version') {
  const v=fs.readFileSync('version','utf8');
  process.stdout.write('notice\n');
  process.stderr.write('release '+v+'\n');
  if (v==='fail') process.exitCode=19;
  setTimeout(()=>{},150);
} else if(arg==='--help') console.log('short help');
else if(arg==='hang') setInterval(()=>{},1000);
else console.log('run');
`);
  const tool={command:'node', args:['tool.cjs'],description:'fixture',
    version:{args:['--version'],pattern:'^release ([0-9.]+)$'},help:['--help']};
  const cfg={updatePath:'missing',tools:{a:{...tool},b:{...tool,help:undefined}}};
  const save=()=>fs.writeFileSync(config,JSON.stringify(cfg));
  save();
  fs.writeFileSync('version','1.2');
  const agent=path.join(cwd,'AGENTS.md');
  fs.writeFileSync(agent,'');
  cfg.agentFiles=[agent];
  save();
  assert.match(run([]).stdout,/\] chub a \[\] fixture/);
  assert.match(fs.readFileSync(agent,'utf8'),/### Other\r?\n- `a` - fixture\r?\n- `b` - fixture/);
  assert(!fs.existsSync(log));
  const jobs=Array.from({length:5},()=>once(spawn(exe,['a','work'],{cwd,env}),'close'));
  for(const [code] of await Promise.all(jobs)) assert.equal(code,0);
  const md=()=>fs.readFileSync(agent,'utf8');
  const root=path.join(cwd,'chub');
  const file=path.join(root,fs.readdirSync(root).find(n=>/^[a-f0-9]{64}$/.test(n)),'cache.json');
  const read=()=>JSON.parse(fs.readFileSync(file));
  await waitFor(()=>fs.existsSync(file) && read().tools.a?.help==='short help');
  assert.match(run([]).stdout,/chub a \(1\.2\)/);
  assert.doesNotMatch(md(),/short help|\(1\.2\)/);
  const calls=()=>fs.readFileSync(log,'utf8').trim().split('\n').filter(a=>a!=='work');
  assert.deepEqual(calls(),['--version','--help']);
  const old=read();
  assert.deepEqual(Object.keys(old.tools),['a']);
  old.tools.a.checked-=86401;
  fs.writeFileSync(file,JSON.stringify(old));
  assert.equal(run(['a','work']).stdout,'run\n');
  await waitFor(()=>read().tools.a.checked>old.tools.a.checked);
  assert.deepEqual(calls(),['--version','--help','--version']);
  fs.writeFileSync('version','2.3');
  run(['a','--version','extra']);
  assert.equal(read().tools.a.version,'1.2');
  const r=run(['a','--version']);
  assert.equal(r.stdout,'notice\n');
  assert.equal(r.stderr,'release 2.3\n');
  await waitFor(()=>read().tools.a.help==='short help' && read().tools.a.version==='2.3' && calls().length>=6);
  assert.deepEqual(calls().slice(3),['--version extra','--version','--help']);
  const checked=read().tools.a.checked;
  assert.match(run(['a','--help']).stdout,/^short help[\s\S]*Usage: chub a/);
  assert.equal(read().tools.a.checked,checked);
  fs.writeFileSync('version','fail');
  run(['b','--version'],19);
  assert.equal(read().tools.b.error,'exit 19');
  fs.writeFileSync('version','invalid');
  run(['b','--version']);
  assert.equal(read().tools.b.error,'no match');
  assert.equal(read().tools.b.version,null);
  run(['b','work']);
  assert.equal(calls().length,9);
  fs.writeFileSync('version','3.0');
  cfg.tools.a.version={args:['hang']};
  save();
  const result=run(['--refresh']);
  assert.match(result.stdout,/\] chub a \[\] fixture/);
  assert.match(md(),/### Other\r?\n- `a` - fixture\r?\n- `b` - fixture/);
  assert.deepEqual(result.stderr.trimEnd().split(/\r?\n/).slice(0,6),[
    '[1/10] a','  Checking version...','  Version check failed','  Reading help...',
    '[2/10] b','  Checking version...'
  ]);
  assert.equal(result.stdout,run([]).stdout);
  assert(read().tools.a.error);
  assert.equal(read().tools.b.version,'3.0');
  // Independent probes must not inherit the tool's fixed args or private env.
  fs.writeFileSync('diagnostic.cjs',`
    if (process.env.CHUB_TOOL_ONLY) process.exit(2);
    require('node:fs').appendFileSync('probes',process.argv[2]+'\\n');
    console.log(process.argv[2]==='help'?'independent help':'release 4.5');
  `);
  const diagnostic=mode=>({command:process.execPath,args:['diagnostic.cjs',mode]});
  cfg.tools={c:{...tool,env:{CHUB_TOOL_ONLY:'yes'},
    version:{...diagnostic('version'),pattern:'^release ([0-9.]+)$'},help:diagnostic('help')}};
  save();
  assert.equal(run(['c','work']).stdout,'run\n');
  await waitFor(()=>read().tools.c?.help==='independent help');
  assert(!md().includes('independent help'));
  assert.equal(read().tools.c.version,'4.5');
  for(const mode of ['version','help']){
    assert.equal(run(['c',...diagnostic(mode).args]).stdout,'run\n');
  }
  assert.equal(read().tools.c.version,'4.5');
  assert.equal(read().tools.c.help,'independent help');
  assert.deepEqual(fs.readFileSync('probes','utf8').trim().split('\n'),['version','help']);
  assert.equal(run(['c','--version']).stdout,'release 4.5\n');
  assert.equal(run(['c','subcommand','--version']).stdout,'run\n');
  assert.equal(run(['c','--version','extra']).stdout,'run\n');
  assert.deepEqual(fs.readFileSync('probes','utf8').trim().split('\n'),['version','help','version']);
  cfg.tools.c.help={args:['--help']};
  save();
  run(['--refresh']);
  assert.equal(read().tools.c.help,'short help');
  assert.equal(read().tools.c.version,'4.5');
  cfg.tools.c.version.command='chub-missing-probe.exe';
  save();
  run(['--refresh']);
  assert(read().tools.c.error);
  assert.equal(read().tools.c.version,null);
  assert.equal(run(['c','work']).stdout,'run\n');
  const fixed = { ...tool, skill:'Detected {tool.version}', version:'19.44.35230', help:{text:'first line\nsecond line'} };
  cfg.tools={fixed};
  save();
  const before = calls();
  assert.match(run([]).stdout,/chub fixed \(19\.44\.35230\)/);
  assert.equal(run(['fixed','--version']).stdout.trim(),fixed.version);
  assert(!md().includes(fixed.help.text));
  assert.match(run(['--refresh']).stderr,/Skipped \(no probes configured\)/);
  assert.deepEqual(calls(),before);
  assert.match(run(['fixed','--help']).stdout,/^first line\nsecond line[\s\S]*Detected 19\.44\.35230/);
  assert(!md().includes(fixed.help.text));
  cfg.tools={fixed:{...fixed,help:tool.help}};
  save();
  run(['--refresh']);
  assert(!md().includes('short help') && !md().includes(fixed.version));
  assert.match(run(['fixed','--help']).stdout,/^short help/);
  fs.writeFileSync('version','5.6');
  cfg.tools={fixed:{...fixed,version:tool.version}};
  save();
  run(['--refresh']);
  assert(!md().includes(fixed.help.text) && run(['fixed','--help']).stdout.includes('Detected 5.6'));
  assert(!md().includes('short help'));
  const dir=path.join(cwd,'fallback tools');
  fs.mkdirSync(dir);
  env.CHUB_FALLBACK=dir;
  env.PATHEXT='.COM;.EXE;.BAT;.CMD;.JS';
  const local={command:'fixture.v2',description:'Lookup',searchPath:[path.join(dir,'absent'),'%CHUB_FALLBACK%']};
  cfg.tools={local,exact:{...local,command:'fixture.abc'},absolute:{...local,command:path.join(dir,'fixture.v2')}};
  save();
  const missing='Currently unavailable.';
  const initial=run([]).stdout;
  assert(!initial.includes('\x1b') && !md().includes(missing));
  assert.equal(initial.split(missing).length-1,3);
  assert.match(initial,/Command "fixture.v2" not found/);
  assert.match(run(['local','--help'],1).stderr,/Command "fixture.v2" not found/);
  const batch=path.join(dir,'fixture.v2.bat');
  fs.writeFileSync(batch,'@echo off\r\necho "%~1"\r\nexit /b 17\r\n');
  fs.copyFileSync(batch,path.join(dir,'fixture.abc.cmd'));
  assert.equal(run(['exact','suffix'],17).stdout.trim(),'"suffix"');
  assert(!run([]).stdout.includes(missing));
  env.PATHEXT+=';.aBc';
  assert.equal(run(['local','two words'],17).stdout.trim(),'"two words"');
  assert.equal(run(['absolute','a&b'],17).stdout.trim(),'"a&b"');
  assert.equal(run([]).stdout.split(missing).length-1,1);
  assert(!md().includes(missing));
  assert.match(run(['exact'],1).stderr,/unavailable/);
  fs.copyFileSync(batch,path.join(dir,'fixture.js.bat'));
  cfg.tools.script={...local,command:'fixture.js'};
  save();
  assert.match(run(['script'],1).stderr,/unavailable/);
  delete env.PATHEXT;
  assert.equal(run(['script','fallback'],17).stdout.trim(),'"fallback"');
  cfg.tools.script.command='fixture.cmd';
  fs.copyFileSync(batch,path.join(dir,'fixture.cmd.bat'));
  save();
  assert.match(run(['script'],1).stderr,/unavailable/);
  fs.renameSync(batch,path.join(dir,'fixture.v2.cmd'));
  assert.equal(run(['local','cmd'],17).stdout.trim(),'"cmd"');
  fs.renameSync(path.join(dir,'fixture.v2.cmd'),path.join(dir,'fixture.abc'));
  assert.match(run([]).stdout,/local .*Currently unavailable/);
  assert.match(md(),/local/);
  const first=path.join(cwd,'first');
  fs.mkdirSync(first);
  const isolated=args=>spawnSync(exe,args,{cwd,env:{...env,PATH:first},encoding:'utf8',timeout:5000});
  cfg.tools={pick:{...local,command:'pick'},npm:{...local,command:'npx'}};
  save();
  fs.writeFileSync(path.join(first,'pick.cmd'),'@echo first\r\n');
  fs.writeFileSync(path.join(dir,'pick.cmd'),'@echo fallback\r\n');
  assert.equal(isolated(['pick']).stdout.trim(),'first');
  fs.unlinkSync(path.join(first,'pick.cmd'));
  assert.equal(isolated(['pick']).stdout.trim(),'fallback');
  const script=path.join(dir,'sample.js');
  cfg.tools={
    testnode:{...local,command:'testnode'},
    runner:{command:'testnode',args:['{commandDir}/sample.js','base'],description:'Runner',env:{TEST_FLAG:'base'}},
    item:{command:'runner',args:['fixed'],description:'Item',env:{TEST_FLAG:'item'}},
    a:{command:'b',description:'Cycle A'},b:{command:'a',description:'Cycle B'}
  };
  save();
  assert.match(isolated([]).stdout,/Command "runner" not found/);
  assert.match(isolated(['item']).stderr,/Command "runner" not found/);
  assert.match(isolated([]).stdout,/Command "runner" not found/);
  assert.match(isolated(['a']).stderr,/Circular command reference/);
  assert.match(isolated([]).stdout,/b .*Currently unavailable. Circular command reference/);
  fs.copyFileSync(process.execPath,path.join(dir,'testnode.exe'));
  assert.doesNotMatch(isolated([]).stdout,/item .*Currently unavailable/);
  assert.match(isolated(['item']).stderr,/MODULE_NOT_FOUND/);
  fs.writeFileSync(script,'console.log(JSON.stringify([process.env.TEST_FLAG,...process.argv.slice(2)]));process.exitCode=17');
  const res=isolated(['item','two words','a&b','--help','{commandDir}/input']);
  assert.equal(res.status,17,res.stderr);
  assert.deepEqual(JSON.parse(res.stdout),['item','base','fixed','two words','a&b','--help','{commandDir}/input']);
  assert.deepEqual(JSON.parse(isolated(['runner']).stdout),['base','base']);
  cfg.tools.runner.aliasArgs=['--quiet','two words'];
  cfg.tools.item.aliasArgs=['--inner'];
  cfg.tools.outer={command:'item',args:['outer'],description:'Outer'};
  save();
  assert.deepEqual(JSON.parse(isolated(['runner','user']).stdout),['base','base','user']);
  assert.deepEqual(JSON.parse(isolated(['item','user']).stdout),['item','base','--quiet','two words','fixed','user']);
  assert.deepEqual(JSON.parse(isolated(['outer','user']).stdout),['item','base','--quiet','two words','fixed','--inner','outer','user']);
  cfg.tools.item.version={args:['--version']};
  fs.writeFileSync(script,'console.log("1.2.3")');
  save();
  assert.equal(isolated(['item','--version']).status,0);
  assert.match(isolated([]).stdout,/chub item \(1\.2\.3\)/);
  cfg.tools.item.aliasArgs.push('unused');
  save();
  assert.match(isolated([]).stdout,/chub item \(1\.2\.3\)/);
  cfg.tools.runner.aliasArgs.push('changed');
  save();
  assert.match(isolated([]).stdout,/\] chub item \[\] Item/);
  assert.equal(isolated(['item','--version']).status,0);
  cfg.tools.runner.args.push('changed');
  save();
  assert.match(isolated([]).stdout,/\] chub item \[\] Item/);
  fs.writeFileSync('dev.cjs', 'console.log(JSON.stringify(process.argv.slice(2)));process.exitCode=17');
  fs.writeFileSync('version','1.2');
  cfg.tools={
    localnode:{command:'node',args:['dev.cjs'],description:'Local runner'},
    app:{...tool,devBuild:{command:'localnode',args:['fixed']}},
    indirect:{command:'app',description:'Alias'}
  };
  save();
  const direct=run(['app','two words','--help','a&b'],17);
  assert.equal(direct.stderr,'');
  assert.equal(run(['--disable-dev','app','work']).stdout.trim(),'run');
  assert.deepEqual(JSON.parse(run(['app','--disable-dev'],17).stdout),['fixed','--disable-dev']);
  assert.match(run(['--disable-dev'],1).stderr,/Expected --disable-dev NAME/);
  assert.deepEqual(JSON.parse(direct.stdout),['fixed','two words','--help','a&b']);
  assert.equal(run(['indirect','work']).stdout.trim(),'run');
  assert.match(run(['app','--version']).stderr,/release 1\.2/);
  assert.match(run(['app','--help']).stdout,/short help/);
  assert.match(run(['--refresh','app']).stdout,/chub app \(1\.2\)/);
  cfg.tools.app.devBuild={command:'node',args:['absent-dev-file.cjs']};
  save();
  const missingScript=run(['app'],1);
  assert.match(missingScript.stderr,/Cannot find module[\s\S]*chub --disable-dev app \[ARGS\.\.\.\]/);
  assert.equal(missingScript.stdout,'');
  assert.equal(run(['--disable-dev','app','work']).stdout.trim(),'run');
  fs.writeFileSync('dev.cjs',`process.stdout.write('result');process.stderr.write(process.argv[2]);process.exitCode=Number(process.argv[3])`);
  cfg.tools.app.devBuild={command:'node',args:['dev.cjs']};
  save();
  for(const message of ['error: Module not found "test.js"', 'Failed to spawn: x\nprogram not found', "can't open file 'x': [Errno 2]"]){
    const failed=run(['app',message+'\n','9'],9);
    assert.equal(failed.stdout,'result');
    assert.ok(failed.stderr.startsWith(message+'\n[chub]'));
    assert.equal(run(['app',message,'0']).stderr,message);
  }
  for(const message of ['delivery failed', 'Cannot find module x\nRequire stack:\n- app.js']){
    assert.equal(run(['app',message,'9'],9).stderr,message);
  }
  fs.writeFileSync('dev.cjs', 'console.log(JSON.stringify(process.argv.slice(2)));process.exitCode=17');
  cfg.tools.app.devBuild={command:'missing-dev-fixture.exe'};
  save();
  assert.match(run(['app','work'],1).stderr,/missing-dev-fixture/);
  assert.match(run([]).stdout,/chub app \(1\.2\)/);
  cfg.tools.app.devBuild={};
  save();
  assert.equal(run(['app','work']).stdout.trim(),'run');
  cfg.tools.app={command:'missing-production-fixture.exe',description:'No production binary',devBuild:{command:'node',args:['dev.cjs']}};
  save();
  assert.deepEqual(JSON.parse(run(['app'],17).stdout),[]);
  console.log('Metadata checks passed');
}
process.chdir(cwd);
test().catch(e=>{console.error(e);process.exitCode=1;});
