const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const {spawnSync} = require('node:child_process');

const exe = process.env.CHUB_TEST_EXE;
const cwd = path.dirname(exe);
const config = path.join(cwd, 'chub.json');
const tool = (command, args) => ({command, args, description: 'fixture'});
const npx = path.join(cwd, 'npx-cli.js');
const spec = '@fixture/cli@latest';
const input = Buffer.from([0, 10, 255, 13]);
const values = ['\necho 123;\n', 'x\r\ny', '', 'a "b" & | %TEMP% ż', 'end\\'];
const run = args => spawnSync(exe, args, {cwd, input, timeout:10000});
const bins = ['wrong', 'chosen', 'later'].map(id => {
  const modules = path.join(cwd, id, 'node_modules');
  const dir = path.join(modules, '@fixture', 'cli');
  fs.mkdirSync(dir, {recursive:true});
  fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({
    version: id === 'later' ? '2.0.0' : '1.0.0', name: id === 'wrong' ? 'different' : '@fixture/cli', bin:{other:'entry.cjs'}
  }));
  fs.writeFileSync(path.join(dir, 'entry.cjs'), id === 'chosen' ?
    'process.stdin.pipe(process.stdout);process.stderr.write(JSON.stringify(process.argv.slice(2)));process.exitCode=17' :
    'process.exit(99)');
  return path.join(modules, '.bin');
});
fs.writeFileSync(path.join(cwd,'npm-cli.js'), `
  require("node:fs").appendFileSync("views","x");
  console.log(JSON.stringify(process.env.TEST_NEW ? ['2.0.0'] : '1.0.0', null, 2));
`);
fs.writeFileSync(npx, [
  'const args = process.argv.slice(2);',
  'if (!args.includes("-c")) { process.stdout.write(JSON.stringify(args)); process.exit(0) }',
  'require("node:assert/strict").deepEqual(args.slice(0,-2), ["--loglevel=warn","-y","--prefer-offline",process.env.TEST_NEW ? "--package=@fixture/cli@2.0.0" : "--package=@fixture/cli@1.0.0"]);',
  'require("node:fs").appendFileSync("preparations","x");',
  'if(process.env.TEST_OFFLINE)process.exit(1);',
  'if(process.env.TEST_NEW)while(!require("node:fs").existsSync("release"))Atomics.wait(new Int32Array(new SharedArrayBuffer(4)),0,0,25);',
  'console.log((args.includes("--package=@fixture/cli@2.0.0") ? '+JSON.stringify(bins[2])+' : ' + JSON.stringify(bins.join(path.delimiter)) + ')' + '+ ";" + process.env.PATH);'
].join('\n'));
const flags = ['-y','--prefer-online',spec];
const tools = {
  npx: {...tool('node',[npx]), aliasArgs:['--loglevel=warn']},
  internal: {...tool('npx',[...flags,'fixed']),help:{text:'Sample help'},version:'1.2.3'},
  nested: tool('internal',['next'])
};
for (const logging of [false,true]) {
  fs.writeFileSync(config,JSON.stringify({updatePath:'',logging,tools}));
  const r = run(['nested', ...values]);
  assert.equal(r.status,17,String(r.stderr || r.error));
  assert.deepEqual(r.stdout,input);
  assert.deepEqual(JSON.parse(r.stderr),['fixed','next',...values]);
  assert.deepEqual(JSON.parse(run(['npx',...flags,...values]).stdout), [...flags,...values]);
}
const count = () => fs.readFileSync(path.join(cwd,'preparations'),'utf8').length;
assert.equal(count(),1);
assert.equal(run(['internal','other']).status,17);
assert.equal(count(),1);
const help = run(['internal','--help']).stdout.toString();
assert.match(help,/^Tool: internal\r?\nVersion: 1\.2\.3\r?\nLast update check: .* UTC \(.*\)\r?\nUpdate: chub --update internal/);
assert.equal(count(),1);
assert.equal(run(['--update','nested']).status,0);
assert.equal(count(),2);
assert.equal(run(['--refresh']).status,0);
assert.equal(count(),3);
const dir = path.join(process.env.TEMP,'chub','runtime');
const records = fs.readdirSync(dir).filter(n=>n.endsWith('.json'));
assert.equal(records.length,1);
const record = path.join(dir,records[0]);
const data = JSON.parse(fs.readFileSync(record));
assert(!data.prefix.includes(process.env.PATH));
const waitFor = fn => {
  const end = Date.now()+8000;
  while (!fn()) {
    assert(Date.now()<end,'Background update timed out');
    Atomics.wait(new Int32Array(new SharedArrayBuffer(4)),0,0,25);
  }
};
const attempt = record.replace(/\.json$/,'.attempt');
const expire = () => {
  fs.rmSync(attempt,{force:true});
  fs.writeFileSync(record,JSON.stringify({...data,checked:0}));
};
expire();
process.env.TEST_OFFLINE='1';
assert.equal(run(['internal']).status,17);
waitFor(()=>count()===4);
assert.equal(run(['internal']).status,17);
assert.equal(count(),4);
assert.notEqual(run(['--update','internal']).status,0);
assert.equal(count(),5);
assert.equal(JSON.parse(fs.readFileSync(record)).checked,0);
delete process.env.TEST_OFFLINE;
assert.equal(run(['internal']).status,17);
assert.equal(count(),5);
fs.writeFileSync(record,'{');
assert.equal(run(['internal']).status,17);
assert.equal(count(),6);
const chosen = path.join(bins[1],'..','@fixture','cli','entry.cjs');
fs.renameSync(chosen,chosen+'.old');
assert.notEqual(run(['internal']).status,17);
assert.equal(count(),7);
fs.renameSync(chosen+'.old',chosen);
tools.internal.env={CHANGED:'1'};
fs.writeFileSync(config,JSON.stringify({updatePath:'',tools}));
assert.equal(run(['internal']).status,17);
assert.equal(count(),8);
delete tools.internal.env;
fs.writeFileSync(config,JSON.stringify({updatePath:'',tools}));
expire();
process.env.TEST_NEW='1';
const release = path.join(cwd,'release');
// Wait for EOF on both pipes, not just process exit. The updater is held at a barrier.
const {execFile} = require('node:child_process');
const concurrent = () => new Promise((resolve,reject)=>{
  const child=execFile(exe,['nested'],{cwd},error=>{
    if(error?.code===17) resolve();
    else reject(error || new Error('Unexpected successful invocation'));
  });
  child.stdin.end();
});
const watchdog=setTimeout(()=>fs.writeFileSync(release,''),10000);
Promise.all(Array.from({length:5},concurrent)).then(()=>{
  clearTimeout(watchdog);
  assert(!fs.existsSync(release),'Reader waited for the background process');
  waitFor(()=>count()===9);
  // The updater holds the writer lock until released. All readers must still run.
  for(let i=0;i<5;i++) assert.equal(run(['internal']).status,17);
  assert.equal(count(),9);
  assert(fs.existsSync(record));
  fs.writeFileSync(release,'');
  waitFor(()=>!fs.existsSync(record));
  const pin = record.replace(/\.json$/,'.pin');
  assert(!fs.existsSync(pin));
  fs.writeFileSync(pin,'1.0.0'); // Ignore stale state left by an older launcher.
  const views = () => fs.readFileSync(path.join(cwd,'views'),'utf8').length;
  assert.equal(views(),9);
  assert.equal(run(['internal']).status,99);
  assert.equal(count(),10);
  assert.equal(JSON.parse(fs.readFileSync(record)).version,'2.0.0');
  assert.equal(run(['internal']).status,99);
  assert.equal(count(),10);
  assert.equal(views(),10);
  delete process.env.TEST_NEW;
  assert.equal(run(['--update','internal']).status,0);
  assert(!fs.existsSync(record));
  assert.equal(views(),11);
  assert.equal(run(['nested']).status,17);
  assert.equal(views(),12);
  assert.equal(count(),12);
  assert.notEqual(run(['--refresh','missing']).status,0);
  assert.equal(count(),12);
}).finally(()=>{clearTimeout(watchdog);if(!fs.existsSync(release))fs.writeFileSync(release,'')});
