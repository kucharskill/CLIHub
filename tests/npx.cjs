const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const {spawnSync} = require('node:child_process');

const exe = process.env.CHUB_TEST_EXE;
const cwd = path.dirname(exe);
const config = path.join(cwd, 'chub.json');
const tool = (command, args) => ({command, args, description: 'fixture'});
const runtime=require('./runtime-fixture.cjs')(process.env.TEMP);
const scripts=path.join(runtime,'node_modules','npm','bin');
const npx=path.join(scripts,'npx-cli.js');
process.env.PATH=runtime+path.delimiter+process.env.PATH;
process.env.FIXTURE_ROOT=cwd;
const spec = '@fixture/cli@latest';
const input = Buffer.from([0, 10, 255, 13]);
const values = ['\necho 123;\n', 'x\r\ny', '', 'a "b" & | %TEMP% ż', 'end\\'];
const run = args => spawnSync(exe, args, {cwd, input, timeout:10000});
const bins = ['wrong', 'chosen', 'later', 'local'].map((id,i) => {
  const modules = id==='local' ? path.join(cwd,'node_modules') :
    path.join(cwd, '_npx', String(i).repeat(16), 'node_modules');
  const dir = path.join(modules, '@fixture', 'cli');
  fs.mkdirSync(dir, {recursive:true});
  fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({
    version: id === 'later' ? '2.0.0' : '1.0.0', name: id === 'wrong' ? 'different' : '@fixture/cli', bin:{other:'entry.cjs'}
  }));
  fs.writeFileSync(path.join(dir, 'entry.cjs'), id === 'chosen' ?
    'process.stdin.pipe(process.stdout);process.stderr.write(JSON.stringify(process.argv.slice(2)));process.exitCode=17' :
    id==='local' ? 'process.exit(45)' : 'process.exit(99)');
  return path.join(modules, '.bin');
});
fs.writeFileSync(path.join(scripts,'npm-cli.js'), `
  if(process.argv[2]==="--version"){console.log("1.0.0");process.exit(0)}
  require("node:fs").appendFileSync(require("node:path").join(process.env.FIXTURE_ROOT,"views"),"x");
  if(process.env.TEST_OFFLINE){console.error("npm error code EAI_AGAIN\\nprivate-registry-detail");process.exit(1)}
  if(process.env.TEST_NEW)while(!require("node:fs").existsSync(require("node:path").join(process.env.FIXTURE_ROOT,"release")))Atomics.wait(new Int32Array(new SharedArrayBuffer(4)),0,0,25);
  console.log(JSON.stringify(process.env.TEST_NEW ? ['2.0.0'] : '1.0.0', null, 2));
`);
fs.writeFileSync(npx, [
  'const args = process.argv.slice(2);',
  'if (!args.includes("-c")) { process.stdout.write(JSON.stringify(args)); process.exit(0) }',
  'require("node:assert/strict").deepEqual(args.slice(0,-2), ["--loglevel=warn","-y","--prefer-offline",process.env.TEST_NEW ? "--package=@fixture/cli@2.0.0" : "--package=@fixture/cli@1.0.0"]);',
  'require("node:fs").appendFileSync(require("node:path").join(process.env.FIXTURE_ROOT,"preparations"),"x");',
  'console.log((process.env.TEST_LOCAL ? '+JSON.stringify(bins[3])+' : args.includes("--package=@fixture/cli@2.0.0") ? '+JSON.stringify(bins[2])+' : ' + JSON.stringify(bins.join(path.delimiter)) + ')' + '+ ";" + process.env.PATH);'
].join('\n'));
const flags = ['-y','--prefer-online',spec];
const tools = {
  // Exercise the non-managed npx fallback with an explicit search path.
  internal: {...tool('npx',[...flags,'fixed']),searchPath:[runtime],help:{text:'Sample help'},version:'1.2.3'},
  nested: tool('internal',['next'])
};
const dir = path.join(process.env.TEMP,'chub','runtime');
fs.writeFileSync(config,JSON.stringify({updatePath:'',logging:false,tools}));
process.env.TEST_LOCAL='1';
assert.equal(run(['internal']).status,45);
assert(!fs.readdirSync(dir).some(f=>f.endsWith('.json')));
delete process.env.TEST_LOCAL;
fs.unlinkSync(path.join(cwd,'preparations'));
fs.unlinkSync(path.join(cwd,'views'));
for (const logging of [false,true]) {
  fs.writeFileSync(config,JSON.stringify({updatePath:'',logging,tools}));
  const r = run(['nested', ...values]);
  assert.equal(r.status,17,String(r.stderr || r.error));
  assert.deepEqual(r.stdout,input);
  assert.deepEqual(JSON.parse(r.stderr),['fixed','next',...values]);
  assert.deepEqual(JSON.parse(run(['npx',...flags,...values]).stdout), [...flags,...values]);
}
const views = () => fs.readFileSync(path.join(cwd,'views'),'utf8').length;
const count = () => fs.readFileSync(path.join(cwd,'preparations'),'utf8').length;
assert.equal(count(),1);
assert.equal(run(['internal','other']).status,17);
assert.equal(count(),1);
const help = run(['internal','--help']).stdout.toString();
assert.match(help,/^Tool: internal\r?\nVersion: 1\.2\.3\r?\nLast update check: .* UTC \(.*\)\r?\nUpdate: chub --update internal/);
assert.equal(count(),1);
assert.equal(run(['--update','nested']).status,0);
assert.equal(views(),2);
assert.equal(run(['--refresh']).status,0);
assert.equal(views(),3);
assert.equal(count(),1);
const records = fs.readdirSync(dir).filter(n=>n.endsWith('.json'));
assert.equal(records.length,1);
const record = path.join(dir,records[0]);
const data = JSON.parse(fs.readFileSync(record));
assert.equal(data.bin,bins[1]);
assert(!JSON.stringify(data).includes(JSON.stringify(bins[3]).slice(1,-1)));
const waitFor = fn => {
  const end = Date.now()+8000;
  while (!fn()) {
    assert(Date.now()<end,'Background update timed out');
    Atomics.wait(new Int32Array(new SharedArrayBuffer(4)),0,0,25);
  }
};
const attempt = record.replace(/\.json$/,'.attempt');
const locks = fs.readdirSync(dir).filter(n=>n.endsWith('.lock'));
assert.equal(locks.length,1);
const lock = path.join(dir,locks[0]);
const expire = () => fs.utimesSync(lock,1,1);
const root = path.dirname(dir);
const meta = path.join(root,fs.readdirSync(root).find(n=>/^[a-f0-9]{64}$/.test(n)),'cache.json');
const read = () => JSON.parse(fs.readFileSync(meta));
const key = '@fixture/cli';
const warning = 'WARNING: internal update check failed';
const list = () => run([]).stdout.toString();
assert(!list().includes(warning));
expire();
process.env.TEST_OFFLINE='1';
assert.equal(run(['internal']).status,17);
waitFor(()=>read().updateError?.[key]?.name==='internal');
const failure = read().updateError[key];
assert.equal(failure.reason,'npm EAI_AGAIN, exit 1');
assert(Number.isFinite(Date.parse(failure.at)));
assert(!JSON.stringify(failure).includes('private-registry-detail'));
assert(!fs.existsSync(attempt));
assert(list().split('Available commands')[0].includes(warning+' (npm EAI_AGAIN, exit 1) at '+failure.at.slice(0,19).replace('T',' ')+' UTC'));
const legacy = read();
legacy.updateError[key]='internal';
fs.writeFileSync(meta,JSON.stringify(legacy));
assert(list().includes(warning));
assert.equal(run(['internal']).status,17);
assert.equal(views(),4);
assert.notEqual(run(['--update','internal']).status,0);
assert.equal(views(),5);
assert.deepEqual(JSON.parse(fs.readFileSync(record)),data);
delete process.env.TEST_OFFLINE;
assert.equal(run(['internal']).status,17);
assert.equal(views(),5);
// Only the shared lock controls retry timing. The warning is informational.
expire();
assert.equal(run(['nested']).status,17);
waitFor(()=>!read().updateError);
assert(!list().includes(warning));
assert.equal(views(),6);
fs.writeFileSync(record,'{');
assert.equal(run(['internal']).status,17);
assert.equal(count(),2);
const chosen = path.join(bins[1],'..','@fixture','cli','entry.cjs');
fs.renameSync(chosen,chosen+'.old');
assert.notEqual(run(['internal']).status,17);
assert.equal(count(),3);
fs.renameSync(chosen+'.old',chosen);
const other = path.join(cwd,'project-B');
fs.mkdirSync(other);
const runOther = () => spawnSync(exe,['internal'],{cwd:other,input,timeout:10000});
assert.equal(runOther().status,17);
assert.deepEqual(fs.readdirSync(dir).filter(n=>n.endsWith('.json')),records);
process.env.TEST_LOCAL='1';
assert.equal(run(['internal']).status,17);
delete process.env.TEST_LOCAL;
const unrelated=path.join(dir,'a'.repeat(64)+'.json');
fs.writeFileSync(unrelated,JSON.stringify({...data,entry:path.join(cwd,'chosen','node_modules','@fixture','cli-other','entry.cjs')}));
assert.equal(fs.readdirSync(dir).filter(n=>n.endsWith('.lock')).length,1);
tools.internal.env={CHANGED:'1'};
fs.writeFileSync(config,JSON.stringify({updatePath:'',tools}));
assert.equal(run(['internal']).status,17);
assert.equal(count(),3);
delete tools.internal.env;
fs.writeFileSync(config,JSON.stringify({updatePath:'',tools}));
expire();
process.env.TEST_NEW='1';
const release = path.join(cwd,'release');
// Wait for EOF on both pipes, not just process exit. The updater is held at a barrier.
const {execFile} = require('node:child_process');
const concurrent = (_,i) => new Promise((resolve,reject)=>{
  const child=execFile(exe,['nested'],{cwd:i%2 ? other : cwd},error=>{
    if(error?.code===17) resolve();
    else reject(error || new Error('Unexpected successful invocation'));
  });
  child.stdin.end();
});
const watchdog=setTimeout(()=>fs.writeFileSync(release,''),10000);
Promise.all(Array.from({length:5},concurrent)).then(()=>{
  clearTimeout(watchdog);
  assert(!fs.existsSync(release),'Reader waited for the background process');
  waitFor(()=>views()===9);
  // The updater holds the writer lock until released. All readers must still run.
  for(let i=0;i<5;i++) assert.equal(run(['internal']).status,17);
  assert.equal(count(),3);
  assert(fs.existsSync(record));
  assert.equal(runOther().status,17);
  fs.writeFileSync(release,'');
  waitFor(()=>!fs.existsSync(record));
  assert(fs.existsSync(unrelated));
  assert(fs.existsSync(lock));
  const pin = record.replace(/\.json$/,'.pin');
  assert(!fs.existsSync(pin));
  fs.writeFileSync(pin,'1.0.0'); // Ignore stale state left by an older launcher.
  assert.equal(views(),9);
  assert.equal(count(),3);
  assert.equal(run(['internal']).status,99);
  assert.equal(count(),4);
  assert.equal(JSON.parse(fs.readFileSync(record)).version,'2.0.0');
  assert.equal(run(['internal']).status,99);
  assert.equal(count(),4);
  assert.equal(views(),10);
  delete process.env.TEST_NEW;
  assert.equal(run(['--update','internal']).status,0);
  assert(!fs.existsSync(record));
  assert.equal(views(),11);
  assert.equal(count(),4);
  assert.equal(run(['nested']).status,17);
  assert.equal(views(),12);
  assert.equal(count(),5);
  assert.notEqual(run(['--refresh','missing']).status,0);
  assert.equal(count(),5);
  // One cold help request must populate both tools before returning.
  const calls = path.join(cwd,'npx-probes.txt');
  const script = `
    const [tool,arg] = process.argv.slice(2);
    if (arg === '-v' || arg === '-h') {
      require('node:fs').appendFileSync(${JSON.stringify(calls)},tool+arg+' ');
      console.log(arg === '-v' ? require('./package.json').version : tool+' usage');
    } else process.exit(23);
  `;
  for (const bin of [bins[1],bins[2]])
    fs.writeFileSync(path.join(bin,'..','@fixture','cli','entry.cjs'),script);
  for (const id of ['one','two'])
    tools[id]={...tool('npx',[...flags,id]),searchPath:[runtime],version:{args:['-v']},help:['-h']};
  fs.writeFileSync(config,JSON.stringify({updatePath:'',logging:false,tools}));
  fs.unlinkSync(record);
  const diagnostics=()=>fs.readFileSync(calls,'utf8');
  const pass='one-v one-h two-v two-h ';
  const first=run(['one','--help']);
  assert.equal(first.status,0,String(first.stderr));
  assert.match(String(first.stdout),/Version: 1\.0\.0/);
  assert.match(String(first.stdout),/one usage/);
  assert.equal(diagnostics(),pass);
  assert.equal(count(),6);
  assert.doesNotMatch(fs.readFileSync(path.join(root,'skills','SKILL.md'),'utf8'),/(one|two) usage/);
  assert.match(String(run(['two','--help']).stdout),/two usage/);
  const catalog=read();
  catalog.tools.two.checked=1;
  fs.writeFileSync(meta,JSON.stringify(catalog));
  assert.equal(run(['two']).status,23);
  assert.equal(run(['one','--help']).status,0);
  assert.equal(diagnostics(),pass);
  assert.equal(read().tools.two.checked,1);
  delete catalog.tools.two;
  fs.writeFileSync(meta,JSON.stringify(catalog));
  assert.equal(run(['one']).status,23);
  assert.equal(diagnostics(),pass+'two-v two-h ');
  assert.equal(count(),6);
  process.env.TEST_NEW='1';
  expire();
  assert.equal(run(['two']).status,23);
  waitFor(()=>!fs.existsSync(record));
  assert.equal(count(),6);
  assert.equal(diagnostics(),pass+'two-v two-h ');
  assert.equal(run(['one']).status,23);
  assert.equal(read().tools.two.version,'2.0.0');
  assert.equal(diagnostics(),pass+'two-v two-h '+pass);
  assert.equal(count(),7);
}).finally(()=>{clearTimeout(watchdog);if(!fs.existsSync(release))fs.writeFileSync(release,'')});
