import { Miniflare } from "miniflare";
import { readFileSync, mkdirSync, mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { join } from "node:path";
import { tmpdir } from "node:os";
import assert from "node:assert/strict";
const windows="a".repeat(64),android="b".repeat(64),source="c".repeat(32);
const mf=new Miniflare({modules:true,scriptPath:"worker.mjs",modulesRules:[{type:"ESModule",include:["**/*.mjs"]}],
  compatibilityDate:"2025-06-01",d1Databases:["DB"],bindings:{WINDOWS_KEY:windows,ANDROID_KEY:android}});
try {
  const db=await mf.getD1Database("DB");
  const schema=readFileSync("schema.sql","utf8").replace(/^--.*$/gm,"").split(";").map(x=>x.trim()).filter(Boolean);
  await db.batch(schema.map(x=>db.prepare(x)));
  let workspace="";
  async function call(path,key=windows,body,expected=200,version="2") {
    const r=await mf.dispatchFetch("https://example.org/v1/"+path,{method:body===undefined?"GET":"POST",
      headers:{"X-Trade-Schema":version,Authorization:"Bearer "+key,"X-Workspace":workspace,"X-Source":source},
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
  const payload={schema:2,general:[],name:"Demo",status:"New prospect",notes:"",people:[],tasks:[],activities:[],summary:"1 shipment"};
  await call("leads",windows,{k,base:0,payload},426,"1");
  assert.equal(await call("leads",windows,{k,base:0,payload}),1);
  payload.people.push({name:"Demo",role:"",phone:"+12025550101",email:"",values:[{kind:"phone",value:"+12025550101",source:"manual",date:"2026-01-01",confidence:"",url:"",status:"approved"}]});
  assert.equal(await call("leads",android,{k,base:1,payload}),2);
  assert.equal(await call("leads",windows,{k,base:1,payload}),0);
  assert.equal((await call("leads?offset=0"))[0].body.people[0].phone,"+12025550101");
  const web={kind:"email",value:"info@buyer.example",source:"web",url:"https://buyer.example/contact",status:"approved",confidence:"High",date:"2026-01-01"};
  await call("leads",windows,{k,base:2,payload:{...payload,general:[{...web,status:"pending"}]}},400);
  await call("leads",android,{k,base:2,payload:{...payload,general:[web,web]}},400);
  await call("leads",windows,{k,base:2,payload:{...payload,general:[{...web,url:""}]}},400);
  assert.equal(await call("leads",windows,{k,base:2,payload:{...payload,general:[web]}}),3);
  assert.deepEqual((await call("leads?offset=0",android))[0].body.general,[web]);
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
  const tmp=mkdtempSync(join(tmpdir(),"recovery-"));
  const file=join(tmp,"sample.sqlite"), local=new DatabaseSync(file);
  local.exec("CREATE TABLE records(id INTEGER PRIMARY KEY, sample BLOB); INSERT INTO records(sample) VALUES(zeroblob(550000))");
  local.close();
  const bytes=readFileSync(file), gen="d".repeat(32);
  const endpoint=(path)=>"backup/"+path+"?generation="+gen;
  await call(endpoint("start"),windows,{});
  await call(endpoint("part")+"&part=0",windows,bytes.subarray(0,524288));
  assert.equal((await call("backup")).current,k);
  await call(endpoint("part")+"&part=1",windows,bytes.subarray(524288));
  await call(endpoint("shipments"),windows,[{id:1,importer:"Buyer"}]);
  await call(endpoint("finish"),windows,{parts:2,rows:1,bytes:bytes.length});
  const dbid="00000000-0000-0000-0000-000000000001";
  process.env.LOCALAPPDATA=tmp;
  const dir=join(tmp,"TradeData-Cloudflare",dbid);
  mkdirSync(dir,{recursive:true});
  writeFileSync(join(dir,"worker.json"),JSON.stringify({url:"https://worker.demo.workers.dev"}));
  writeFileSync(join(dir,"device-keys.json"),JSON.stringify({WINDOWS_KEY:windows}));
  process.argv[2]=dbid;
  const savedFetch=globalThis.fetch;
  globalThis.fetch=(url,opts)=>mf.dispatchFetch(url,opts);
  try {
    await import("./recover.mjs");
    assert.deepEqual(readFileSync(join(dir,"recovered-"+gen+".sqlite")),bytes);
  } finally { globalThis.fetch=savedFetch; rmSync(tmp,{recursive:true,force:true}); }
  console.log("D1 pairing, device permissions, mobile edits, stale writes, status and backup publication passed");
} finally { await mf.dispose(); }
