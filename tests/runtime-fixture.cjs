// Give each isolated test a complete offline toolchain without network access.
const fs=require('node:fs'), path=require('node:path');
module.exports=function(temp) {
  const root=path.join(temp,'chub','runtimes');
  for(const name of ['node','bun','uv','curl']){
    const dir=path.join(root,name,'v-test');
    fs.mkdirSync(dir,{recursive:true});
    const exe=path.join(dir,name+'.exe');
    fs.copyFileSync(process.execPath,exe);
    fs.utimesSync(exe,new Date(),new Date());
    fs.writeFileSync(path.join(root,name,'current'),'v-test');
    if(name==='uv') fs.copyFileSync(exe,path.join(dir,'uvx.exe'));
    if(name==='curl') fs.writeFileSync(path.join(dir,'libcurl-x64.dll'),'');
  }
  const bin=path.join(root,'node','v-test','node_modules','npm','bin');
  fs.mkdirSync(bin,{recursive:true});
  for(const name of ['npm','npx']) fs.writeFileSync(path.join(bin,name+'-cli.js'),'console.log("1.0.0")');
  return path.join(root,'node','v-test');
};
