// Exercise routing offline. A renamed Node executable interprets the "x" fixture.
const fs=require('node:fs');
const path=require('node:path');
const assert=require('node:assert/strict');
const {spawnSync}=require('node:child_process');
const exe=process.env.CHUB_TEST_EXE, cwd=path.dirname(exe);
const config=path.join(cwd,'chub.json');
const original=fs.readFileSync(config);
const cfg=JSON.parse(original);
const root=path.join(process.env.TEMP,'chub');
const {key,record}=require('./runtime-fixture.cjs');
const file=(name,...parts)=>path.join(root,'cache','downloads',key(name),...parts);
const env={...process.env,PATH:path.join(process.env.SystemRoot,'System32')};
const call=(...args)=>{
  const r=spawnSync(exe,args,{cwd,env,encoding:'utf8',timeout:10000});
  assert.equal(r.status,0,r.stderr || String(r.error));
  return r.stdout.trim();
};
const runtime=name=>{
  const dir=file(name,'v-test');
  fs.mkdirSync(dir,{recursive:true});
  fs.copyFileSync(process.execPath,path.join(dir,name+'.exe'));
  fs.utimesSync(path.join(dir,name+'.exe'),new Date(),new Date());
  record(dir);
  return dir;
};
// Listing and unrelated native commands must work with no installed runtimes.
cfg.tools.local={command:process.execPath,description:'native tool'};
cfg.tools.invalid={...cfg.tools.local,required:['uvx','absent']};
cfg.tools.loop={...cfg.tools.local,required:['loop-alias']};
cfg.tools['loop-alias']={command:'loop',description:'recursive alias'};
fs.writeFileSync(config,JSON.stringify(cfg));
call();
assert.equal(call('local','-p','123'),'123');
for(const [id,reason] of [['invalid',/Unknown required command/],['loop',/Circular dependency/]]){
  const failed=spawnSync(exe,[id,'-p','123'],{cwd,env,encoding:'utf8',timeout:3000});
  assert.equal(failed.status,1);
  assert.match(failed.stderr,reason);
  assert.equal(failed.stdout,'');
}
assert.ok(!fs.existsSync(path.join(root,'cache','downloads')));
delete cfg.tools.invalid;
delete cfg.tools.loop;
delete cfg.tools['loop-alias'];
const node=runtime('node'), bun=runtime('bun');
const scripts=path.join(node,'node_modules/npm/bin');
fs.mkdirSync(scripts,{recursive:true});
fs.writeFileSync(path.join(scripts,'npm-cli.js'),
  'if(process.argv[2]==="view"){require("fs").appendFileSync("view-count","1");console.log(JSON.stringify("1.2.3"))}else console.log("npm");');
fs.writeFileSync(path.join(scripts,'npx-cli.js'),'console.log(JSON.stringify(process.argv.slice(2)))');
fs.writeFileSync(path.join(cwd,'x'),String.raw`
const args=process.argv.slice(2);
if(args[0]==='--silent' && args[1]==='test-package@1.2.3'){
  if(args[2]==='-v'){console.log('1.2.3');process.exit(0)}
  if(args[2]==='-h'){console.log('usage from bun');process.exit(0)}
}
console.log(JSON.stringify([process.execPath,...args]));
`);
try{
  const args=['-y','--prefer-online','test-package@latest'];
  const user=['--','a\nb','', 'a "b"', 'x&y'];
  const uv=runtime('uv'),curl=runtime('curl');
  fs.writeFileSync(path.join(curl,'libcurl-x64.dll'),'');
  cfg.tools.node={command:'missing.exe',description:'override'};
  fs.writeFileSync(config,JSON.stringify(cfg));
  assert.doesNotMatch(call(),/override/);
  fs.copyFileSync(process.execPath,path.join(uv,'uvx.exe'));
  const bunExe=path.join(bun,'bun.exe');
  assert.equal(call('npm','--version'),'npm');
  assert.deepEqual(JSON.parse(call('npx',...args,...user)),[...args,...user]);
  assert.deepEqual(JSON.parse(call('bunx',...user)),[bunExe,...user]);
  const vars=JSON.parse(call('node','-p','JSON.stringify([process.execPath,process.env.PATH,process.env.NPM_CONFIG_CACHE,process.env.BUN_INSTALL_CACHE_DIR])'));
  assert.equal(vars[0],path.join(node,'node.exe'));
  assert.deepEqual(vars[1].split(';').slice(0,2),[node,bun]);
  assert.deepEqual(vars.slice(2),['npm','bun'].map(n=>path.join(root,'cache',n)));
  for(const name of ['uv']){
    const actual=JSON.parse(call(name,'-p','JSON.stringify([process.execPath,process.env.PATH,process.env.UV_CACHE_DIR])'));
    assert.equal(actual[0],path.join(uv,name+'.exe'));
    assert.deepEqual(actual[1].split(';').slice(0,3),[node,bun,uv]);
    assert.equal(actual[2],path.join(root,'cache','uv'));
  }
  fs.writeFileSync(config,JSON.stringify(cfg));
  fs.writeFileSync(path.join(cwd,'tool'),'console.log(JSON.stringify([process.execPath,...process.argv.slice(2)]))');
  assert.deepEqual(JSON.parse(call('uvx','example','--version')),[path.join(uv,'uv.exe'),'run','example','--version']);
  assert.equal(call('uvx','--version'),call('uv','--version'));
  assert.equal(call('node','-p',"process.env.PATH.split(';')[2]"),uv);
  // An unrelated executable and its child must see the same private tools.
  cfg.tools.external={command:process.execPath,description:'native fixture',env:{Path:cwd.replaceAll('\\','/')+';'+env.PATH,URL_TEST:'https://example.org/a/b'}};
  fs.writeFileSync(config,JSON.stringify(cfg));
  const inherited=JSON.parse(call('external','-p','JSON.stringify(process.env.PATH.split(";"))'));
  assert.deepEqual(inherited,[node,bun,uv,curl,cwd,env.PATH]);
  assert.equal(call('external','-p','process.env.URL_TEST'),'https://example.org/a/b');
  const pythonEnv="JSON.stringify(['INSTALL_DIR','PREFERENCE','INSTALL_BIN','NO_REGISTRY'].map(k=>process.env['UV_PYTHON_'+k]))";
  const expectedPython=[path.join(root,'runtimes','python'),'only-managed','false','true'];
  for(const name of ['uv','external']){
    assert.deepEqual(JSON.parse(call(name,'-p',pythonEnv)),expectedPython);
  }
  const inheritedPython=call('node','-p',`require('node:child_process').execFileSync('uvx.exe',['-p',${JSON.stringify(pythonEnv)}],{encoding:'utf8'})`);
  assert.deepEqual(JSON.parse(inheritedPython),expectedPython);
  const temp=path.join(root,'temp');
  const checkTemp="JSON.stringify([process.env.TEMP,process.env.TMP,require('node:os').tmpdir()])";
  assert.deepEqual(JSON.parse(call('external','-p',checkTemp)),[temp,temp,temp]);
  assert.ok(fs.statSync(temp).isDirectory());
  const nested=call('node','-p',`require('node:child_process').execFileSync(process.env.CHUB_TEST_EXE,['node','-p',${JSON.stringify(checkTemp)}],{encoding:'utf8'}).trim()`);
  assert.deepEqual(JSON.parse(nested),[temp,temp,temp]);
  assert.ok(!fs.existsSync(path.join(temp,'chub')));
  const mixed={...env,TEMP:process.env.TEMP.replaceAll('\\','/'),TMP:process.env.TEMP.replaceAll('\\','/')};
  const paths=spawnSync(exe,['external','-p','JSON.stringify([process.env.PATH,process.env.UV_CACHE_DIR,process.env.NPM_CONFIG_CACHE,process.env.BUN_INSTALL_CACHE_DIR,process.env.BUN_RUNTIME_TRANSPILER_CACHE_PATH])'],{cwd,env:mixed,encoding:'utf8'});
  assert.equal(paths.status,0,paths.stderr);
  assert.ok(JSON.parse(paths.stdout).every(p=>!p.includes('/')));
  const grandchild=call('external','-p',`require('node:child_process').execFileSync('uvx.exe',['-p','process.execPath'],{encoding:'utf8'}).trim()`);
  assert.equal(grandchild,path.join(uv,'uvx.exe'));
  cfg.tools.example={command:'npx',args,description:'fixture',version:{args:['-v']},help:{command:'npx',args:[...args,'-h']}};
  cfg.tools.alternate={command:'bunx',args:['test-package@latest'],description:'fixture',version:{args:['-v']}};
  cfg.tools.forced={command:'bunx',args:['--bun','test-package@latest','sub'],description:'fixture'};
  fs.writeFileSync(config,JSON.stringify(cfg));
  assert.match(call('example','--help'),/\[chub\] Catalog updated: .* UTC/);
  assert.match(call('example','--help'),/Version: 1\.2\.3[\s\S]+usage from bun/);
  assert.equal(call('example','--version'),'1.2.3');
  assert.deepEqual(JSON.parse(call('example',...user)),[bunExe,'--silent','test-package@1.2.3',...user]);
  assert.deepEqual(JSON.parse(call('alternate',...user)),[bunExe,'test-package@1.2.3',...user]);
  assert.deepEqual(JSON.parse(call('forced',...user)),[bunExe,'--bun','test-package@1.2.3','sub',...user]);
  assert.deepEqual(JSON.parse(call('bunx','--bun','test-package@latest')),[bunExe,'--bun','test-package@latest']);
  assert.equal(fs.readFileSync(path.join(cwd,'view-count'),'utf8'),'1');
  const download='https://example.invalid/123?file=456';
  const shared=file(download,'v-test');
  fs.mkdirSync(shared,{recursive:true});
  for(const name of ['left','right']){
    fs.copyFileSync(process.execPath,path.join(shared,name+'.exe'));
    cfg.tools[name]={command:name+'.exe',description:name,download};
  }
  record(shared);
  cfg.tools.helper={command:'left',required:['uvx','npx'],description:'Dependency alias'};
  cfg.tools.consumer={...cfg.tools.local,required:['helper','right','uv','uvx']};
  fs.writeFileSync(config,JSON.stringify(cfg));
  for(const name of ['left','right']){
    assert.equal(call(name,'-p','process.execPath'),path.join(shared,name+'.exe'));
  }
  const consumer=JSON.parse(call('consumer','-p','JSON.stringify(process.env.PATH.split(";"))'));
  assert.deepEqual(consumer,[node,bun,uv,curl,shared,env.PATH]);
  assert.equal(call('consumer','-p',"require('child_process').execFileSync('right.exe',['-p','process.execPath'],{encoding:'utf8'}).trim()"),path.join(shared,'right.exe'));
  console.log('Private runtime checks passed');
}finally{
  fs.writeFileSync(config,original);
  call();
}
