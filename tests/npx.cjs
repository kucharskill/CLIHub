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
    name: id === 'wrong' ? 'different' : '@fixture/cli', bin:{other:'entry.cjs'}
  }));
  fs.writeFileSync(path.join(dir, 'entry.cjs'), id === 'chosen' ?
    'process.stdin.pipe(process.stdout);process.stderr.write(JSON.stringify(process.argv.slice(2)));process.exitCode=17' :
    'process.exit(99)');
  return path.join(modules, '.bin');
});
fs.writeFileSync(npx, [
  'const args = process.argv.slice(2);',
  'if (!args.includes("-c")) { process.stdout.write(JSON.stringify(args)); process.exit(0) }',
  'require("node:assert/strict").deepEqual(args.slice(0,-2), ["--loglevel=warn","-y","--prefer-online","--package=@fixture/cli@latest"]);',
  'console.log(' + JSON.stringify(bins.join(path.delimiter)) + ');'
].join('\n'));
const flags = ['-y','--prefer-online',spec];
const tools = {
  npx: {...tool('node',[npx]), aliasArgs:['--loglevel=warn']},
  internal: tool('npx',[...flags,'fixed']),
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
