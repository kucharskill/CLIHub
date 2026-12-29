// Give each isolated test a complete offline toolchain without network access.
const fs=require('node:fs'), path=require('node:path');
module.exports=function(temp) {
  const root=path.join(temp,'chub','cache','downloads');
  for(const name of ['node','bun','uv','curl']){
    const dir=path.join(root,key(name),'v-test');
    fs.mkdirSync(dir,{recursive:true});
    const exe=path.join(dir,name+'.exe');
    fs.copyFileSync(process.execPath,exe);
    fs.utimesSync(exe,new Date(),new Date());
    record(dir);
    if(name==='uv') fs.copyFileSync(exe,path.join(dir,'uvx.exe'));
    if(name==='curl') fs.writeFileSync(path.join(dir,'libcurl-x64.dll'),'');
  }
  const bin=path.join(root,key('node'),'v-test','node_modules','npm','bin');
  fs.mkdirSync(bin,{recursive:true});
  for(const name of ['npm','npx']) fs.writeFileSync(path.join(bin,name+'-cli.js'),'console.log("1.0.0")');
  return path.join(root,key('node'),'v-test');
};

const urls={
  node:'https://nodejs.org/dist/index.json',
  uv:'https://github.com/astral-sh/uv/releases/latest/download/uv-x86_64-pc-windows-msvc.zip',
  bun:'https://github.com/oven-sh/bun/releases/latest/download/bun-windows-x64.zip',
  curl:'https://curl.se/windows/latest.cgi?p=win64-mingw.zip.txt'
};
function key(name){return require('node:crypto').createHash('sha256').update(urls[name]||name).digest('hex')}
function record(dir){
  const base=path.dirname(dir);
  fs.writeFileSync(path.join(base,'current.json'),JSON.stringify({
    folder:path.basename(dir),revision:'fixture',prepared:new Date().toISOString(),checked:Math.floor(Date.now()/1000),pending:false
  }));
  fs.writeFileSync(path.join(base,'update.lock'),'');
}
Object.assign(module.exports,{key,record});
