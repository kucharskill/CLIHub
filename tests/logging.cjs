const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const { spawnSync, spawn } = require('node:child_process');
const { once } = require('node:events');

const exe = process.env.CHUB_TEST_EXE;
const cwd = path.dirname(exe);
const root = path.join(cwd, 'diagnostics');
fs.mkdirSync(root);
require('./runtime-fixture.cjs')(root);
const env = { ...process.env, TEMP:root, TMP:root, TMPDIR:root, CHUB_INHERITED:'inherited', CHUB_OVERRIDE:'old', CHUB_TEST_SECRET:'never-write-env' };
const options = {cwd, env, timeout:8000, maxBuffer:4*1024*1024};
const folder = name => path.join(root,'chub','logs',name);
const config = path.join(cwd,'chub.json');
const tool = {command:process.execPath, args:['fixture.cjs'], description:'test', env:{CHUB_OVERRIDE:'new',PASSWORD:'never-write-override'}};
const cfg = {updatePath:'missing.exe',tools:{echo:tool,info:{...tool,version:{args:['version']},help:['help']},bad:{command:'missing-chub-test-xyz.exe',description:'test'}}};
const save = () => fs.writeFileSync(config,JSON.stringify(cfg));
function logs(name) {
  return fs.readdirSync(folder(name)).map(file=>{
    assert.match(file,/^\d+_\d{14}(_\d+)?\.jsonl$/);
    const raw=fs.readFileSync(path.join(folder(name),file),'utf8');
    assert.doesNotMatch(raw,/never-write/);
    const rows=raw.trim().split('\n').map(line=>JSON.parse(line));
    assert.equal(rows[0].event,'start');
    assert.equal(rows.at(-1).event,'exit');
    return rows;
  });
}
fs.writeFileSync(path.join(cwd,'fixture.cjs'),String.raw`
const mode=process.argv[2];
if(mode==='echo'){
 process.stdin.pipe(process.stdout);
 process.stderr.write('diagnostic\n');
 process.exitCode=17;
}else if(mode==='pipe'||mode==='errpipe'){
 const out=mode==='pipe'?process.stdout:process.stderr;
 out.on('error',()=>process.exit(17));
 out.write('first\n');
 process.stdin.once('data',()=>out.write('second\n',()=>process.exit(17)));
}else if(mode==='version')console.log('1.0');
else if(mode==='help')console.log('usage');
else console.log('done');
`);
async function test(){
  save();
  assert.equal(spawnSync(exe,['echo','done'],options).status,0);
  assert(!fs.existsSync(folder('echo')));
  cfg.logging=true;save();
  if(process.platform==='win32'){
    const tail='echo   "done"  "" "two words" "żółć" a&b --versoin';
    const raw=spawnSync(exe,[tail],{...options,argv0:'chub',windowsVerbatimArguments:true});
    assert.equal(raw.status,0,String(raw.stderr));
    const start=logs('echo').find(x=>x[0].pid===raw.pid)[0];
    assert.equal(start.commandLine,'chub '+tail);
    assert.deepEqual(start.args,['fixture.cjs','done','','two words','żółć','a&b','--versoin']);
    for(const input of [['-p','never-write-value'],['never-write-env']]){
      const call=spawnSync(exe,['echo','done',...input],options);
      assert.equal(logs('echo').find(x=>x[0].pid===call.pid)[0].commandLine,'[redacted]');
    }
  }
  for(const input of [Buffer.from('hello 世界\n'),Buffer.alloc(1024*1024,65),Buffer.from([0,13,255,1]),Buffer.from('Authorization: Bearer never-write-output\n')]){
    const r=spawnSync(exe,['echo','echo','--token','never-write-arg','--password=never-write-pw'],{...options,input});
    assert.equal(r.status,17,String(r.error||r.stderr));
    assert.deepEqual(r.stdout,input);
    assert.equal(String(r.stderr),'diagnostic\n');
    const rows=logs('echo').find(x=>x[0].pid===r.pid);
    const exit=rows.at(-1);
    if(process.platform==='win32') assert.equal(rows[0].commandLine,'[redacted]');
    assert.equal(exit.code,17);
    assert.equal(rows[0].env.CHUB_TEST_SECRET,'[redacted]');
    assert.equal(rows[0].ppid,process.pid);
    assert.equal(rows[0].env.CHUB_INHERITED,'inherited');
    assert.equal(rows[0].env.CHUB_OVERRIDE,'old');
    assert(!('envOverrides' in rows[0]));
    assert(!('SYSTEMROOT' in rows[0].env));
    assert.equal(exit.streams.stderr.bytes,11);
    for(const key of ['stdin','stdout']){
      assert.equal(exit.streams[key].bytes,input.length);
      assert.equal(exit.streams[key].truncated,input.length>262144);
      assert.equal(exit.streams[key].binary,input[0]===0);
      const content=rows.filter(x=>x.event===key).map(x=>x.text).join('');
      assert.equal(content,input[0]===0?'':input[0]===65 && input.length<100?'[redacted]':input.subarray(0,262144).toString());
    }
  }
  cfg.tools.pipehelp={...tool,args:['fixture.cjs','pipe']};
  save();
  for(const [args,stream] of [
    [['echo','pipe'],'stdout'],
    [['echo','errpipe'],'stderr'],
    [['pipehelp','--help'],'stdout'],
  ]){
    const early=spawn(exe,args,options);
    const closed=once(early,'close');
    let other='';
    early[stream==='stdout'?'stderr':'stdout'].on('data',chunk=>{other+=chunk});
    const reader=early[stream];
    assert.equal(String((await once(reader,'data'))[0]),'first\n');
    reader.destroy();
    await once(reader,'close');
    early.stdin.end('continue');
    assert.equal((await closed)[0],17,other);
    assert.equal(other,'');
    const rows=logs(args[0]).find(x=>x[0].pid===early.pid);
    assert(rows.some(x=>x.event==='pipe_closed' && x.stream===stream));
    assert.equal(rows.at(-1).code,17);
  }
  assert.equal(spawnSync(exe,['--skill'],options).status,0);
  assert.equal(spawnSync(exe,['missing'],options).status,1);
  assert.deepEqual(logs('_chub').map(x=>x[0].kind).sort(),['catalog','unknown']);
  // The launcher must exit even when the caller leaves stdin open.
  const child=spawn(exe,['echo','done'],options);
  assert.equal((await once(child,'exit'))[0],0);
  assert.equal(spawnSync(exe,['bad'],options).status,1);
  assert(logs('bad')[0].at(-1).error);
  assert.equal(spawnSync(exe,['--refresh'],options).status,0);
  assert.equal(spawnSync(exe,['info','version'],options).status,0);
  assert.deepEqual(logs('info').map(x=>x[0].kind).sort(),['help_probe','version','version_probe']);
  fs.writeFileSync(folder('blocked'),'unavailable');
  cfg.tools.blocked=tool;save();
  assert.equal(spawnSync(exe,['blocked','done'],options).stdout.toString().trim(),'done');
  const help=(name)=>spawnSync(exe,[name,'--help'],options);
  const info=help('info');
  assert.equal(info.status,0);
  assert.match(String(info.stdout),/^usage[\s\S]*Usage: chub info/);
  assert.doesNotMatch(String(info.stdout),/Recent .* calls/);
  const sub=spawnSync(exe,['echo','done','--help'],options);
  assert.equal(String(sub.stdout),'done\n');
  if(process.platform==='win32'){
    const failed=spawnSync(exe,['echo','echo','--versoin'],options);
    assert.equal(failed.status,17);
    const output=String(help('echo').stdout);
    assert.match(output,/Recent failed calls[\s\S]*exit: 17[\s\S]*--versoin\n    diagnostic/);
    assert(output.includes('chub echo   "done"  "" "two words" "żółć" a&b --versoin'));
    assert(!output.includes('never-write') && !output.includes('[redacted]'));
    assert(!output.includes('fixture.cjs') && !output.includes('done --help'));
    const record=(n,cmd,code)=>{
      const start={event:'start',source:'chub',kind:'command',tool:'info',time:new Date(1900000000000+n*1000).toISOString(),commandLine:'chub info '+cmd};
      const events=[start,{event:'stderr',text:'line1\nline1\nline2\nline4\nerror: test\n'},{event:'exit',code}];
      fs.writeFileSync(path.join(folder('info'),n+'_20300317000000.jsonl'),events.map(e=>JSON.stringify(e)).join('\n'));
    };
    for(let i=0;i<24;i++) record(i,'case-'+i+'-end',i%2);
    record(25,'case-23-end',1);
    record(26,'--token=never-write',1);
    fs.writeFileSync(path.join(folder('info'),'27_20300317000000.jsonl'),'{"event":"start"}\n{');
    const history=String(help('info').stdout);
    assert.match(history,/historical examples for AI agents, UTC/);
    assert(history.includes('automatically lists calls that returned a nonzero exit code or failed to start.'));
    assert(history.includes('A command with valid syntax may fail in one project and work in another.'));
    assert(history.includes('Learn from these errors before retrying.'));
    assert(history.includes('Adapt these examples to the current task.'));
    assert.equal(history.match(/exit: 0/g).length,10);
    assert.equal(history.match(/exit: 1/g).length,10);
    assert.equal(history.match(/case-23-end/g).length,1);
    assert(history.indexOf('case-23-end')<history.indexOf('case-21-end'));
    assert.match(history,/error: test\n    line1\n    line2/);
    assert.doesNotMatch(history,/line4|case-3-end|never-write/);
    cfg.logging=false;save();
    assert.doesNotMatch(String(help('info').stdout),/Recent .* calls/);
  }
  console.log('Logging checks passed');
}
test().catch(error=>{console.error(error);process.exitCode=1;});
