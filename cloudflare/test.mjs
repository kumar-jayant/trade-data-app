import { Miniflare } from "miniflare";
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
const windows="a".repeat(64),android="b".repeat(64),source="c".repeat(32);
const mf=new Miniflare({modules:true,scriptPath:"worker.mjs",modulesRules:[{type:"ESModule",include:["**/*.mjs"]}],
  compatibilityDate:"2025-06-01",d1Databases:["DB"],bindings:{WINDOWS_KEY:windows,ANDROID_KEY:android}});
try {
  const db=await mf.getD1Database("DB");
  const schema=readFileSync("schema.sql","utf8").replace(/^--.*$/gm,"").split(";").map(x=>x.trim()).filter(Boolean);
  await db.batch(schema.map(x=>db.prepare(x)));
  let workspace="";
  async function call(path,key=windows,body,expected=200) {
    const r=await mf.dispatchFetch("https://example.org/v1/"+path,{method:body===undefined?"GET":"POST",
      headers:{Authorization:"Bearer "+key,"X-Workspace":workspace,"X-Source":source},
      body:body instanceof Uint8Array?body:JSON.stringify(body)});
    assert.equal(r.status,expected,path);
    if(path.startsWith("backup/part") && !body && expected===200) return new Uint8Array(await r.arrayBuffer());
    return r.json();
  }
  await call("session","bad",undefined,401);
  workspace=(await call("session")).owner;
  assert.equal((await call("session",android)).owner,workspace);
  await call("bind",windows,{source});
  await call("bind",windows,{source:"1".repeat(32)},409);
  await call("status",windows,{state:"CAPTCHA"});
  assert.equal((await call("status",android))[0].state,"CAPTCHA");
  const k="a".repeat(32);
  const payload={name:"Demo",status:"New prospect",notes:"",people:[],tasks:[],activities:[],summary:"1 shipment"};
  assert.equal(await call("leads",windows,{k,base:0,payload}),1);
  payload.people.push({name:"Demo",role:"",phone:"123",email:""});
  assert.equal(await call("leads",android,{k,base:1,payload}),2);
  assert.equal(await call("leads",windows,{k,base:1,payload}),0);
  assert.equal((await call("leads?offset=0"))[0].body.people[0].phone,"123");
  await call("backup",android,undefined,403);
  const backup=(op,data,code=200)=>call("backup/"+op+"?generation="+k+"&part=0",windows,data,code);
  await backup("start",{});
  await backup("part",new Uint8Array([2,9]));
  await backup("finish",{rows:1,parts:1,bytes:2},409);
  await call("backup",windows,undefined,404);
  await backup("shipments",[{id:1,importer:"Buyer"}]);
  await backup("finish",{rows:1,parts:1,bytes:2});
  assert.deepEqual(await backup("part"),new Uint8Array([2,9]));
  assert.equal((await db.prepare("SELECT importer FROM trade_records").first()).importer,"Buyer");
  console.log("D1 pairing, device permissions, mobile edits, stale writes, status and backup publication passed");
} finally { await mf.dispose(); }
