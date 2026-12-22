// Download only. Never write directly into a live database.
import { readFileSync, openSync, closeSync, writeFileSync, renameSync, existsSync, unlinkSync } from "node:fs";
import { join } from "node:path";
import { homedir } from "node:os";
import { DatabaseSync } from "node:sqlite";
import assert from "node:assert/strict";
const id=process.argv[2];
assert(/^[a-f0-9-]{36}$/.test(id),"Use node recover.mjs DATABASE-ID on the setup PC");
const dir=join(process.env.LOCALAPPDATA || homedir(),"TradeData-Cloudflare",id);
const read=file=>JSON.parse(readFileSync(join(dir,file),"utf8"));
const {url}=read("worker.json");
assert(/^https:\/\/[a-z0-9-]+\.[a-z0-9-]+\.workers\.dev$/.test(url));
const headers={Authorization:"Bearer "+read("device-keys.json").WINDOWS_KEY};
async function api(path) {
  const r=await fetch(url+"/v1/"+path,{redirect:"error",headers});
  assert(r.ok,"Recovery failed: HTTP "+r.status);
  return r;
}
headers["X-Workspace"]=(await (await api("session")).json()).owner;
const {current,parts,saved_at}=await (await api("backup")).json();
assert(/^[a-f0-9]{32}$/.test(current) && Number.isSafeInteger(parts) && parts>0);
const target=join(dir,"recovered-"+current+".sqlite");
assert(!existsSync(target),"Snapshot already recovered at "+target);
const temp=target+".partial";
const fd=openSync(temp,"wx",0o600);
try {
  try {
    for(let i=0;i<parts;i++) {
      const r=await api("backup/part?generation="+current+"&part="+i);
      writeFileSync(fd,new Uint8Array(await r.arrayBuffer()));
    }
  } finally {closeSync(fd);}
  const db=new DatabaseSync(temp,{readOnly:true});
  try {
    assert.equal(db.prepare("PRAGMA integrity_check").get().integrity_check,"ok");
    console.log(saved_at,db.prepare("SELECT count(*) AS shipments FROM records").get());
  } finally {db.close();}
  renameSync(temp,target);
  console.log("Verified copy:",target);
} finally {if(existsSync(temp)) unlinkSync(temp);}
