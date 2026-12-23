// Run from a trusted local directory. No account ID, API token or user data is bundled.
import { spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdirSync, existsSync, readFileSync, writeFileSync, copyFileSync, mkdtempSync, rmSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { createInterface } from "node:readline/promises";
import assert from "node:assert/strict";

const home=join(process.env.LOCALAPPDATA || homedir(),"TradeData-Cloudflare");
const src=fileURLToPath(new URL(".",import.meta.url));
const folder=mkdtempSync(join(tmpdir(),"trade-setup-"));
const ui=createInterface({input:process.stdin,output:process.stdout});
const ask=async prompt=>(await ui.question(prompt)).trim();
const wrangler=(args,quiet=false)=>{
  const result=spawnSync("npx",["--yes","wrangler@4",...args.split(" ")],{
    cwd:folder,encoding:"utf8",shell:process.platform==="win32",
    stdio:["inherit",quiet?"pipe":"inherit","inherit"]
  });
  if(result.status!==0) throw Error("Wrangler failed. Check Cloudflare permissions, Node.js and your network.");
  return result.stdout?.trim();
};
const save=(file,data)=>writeFileSync(file,JSON.stringify(data,null,2),{mode:0o600});
try {
  assert(Number(process.versions.node.split(".")[0])>=22,"Install Node.js 24 LTS first.");
  const account=(await ask("Cloudflare Account ID (32 hex characters): ")).toLowerCase();
  assert(/^[0-9a-f]{32}$/.test(account),"Invalid account ID");
  process.env.CLOUDFLARE_ACCOUNT_ID=account;
  wrangler("login");
  const list=JSON.parse(wrangler("d1 list --json",true));
  const db=list.find(d=>d.name==="trade-data-db");
  assert(db && /^[0-9a-f-]{36}$/.test(db.uuid),"Existing D1 database trade-data-db not found in this account.");
  const name="trade-data-"+db.uuid.slice(0,8);
  console.log("D1 database:",db.name,db.uuid,"• Worker:",name);
  assert((await ask("Verify the database ID. Type DEPLOY to apply the schema and publish this Worker: "))==="DEPLOY","Setup cancelled");
  const dir=join(home,db.uuid);
  mkdirSync(dir,{recursive:true,mode:0o700});
  const secretFile=join(dir,"device-keys.json");
  const key=()=>randomBytes(32).toString("hex");
  if(!existsSync(secretFile)) save(secretFile,{WINDOWS_KEY:key(),ANDROID_KEY:key()});
  const secrets=JSON.parse(readFileSync(secretFile,"utf8"));
  assert(/^[0-9a-f]{64}$/.test(secrets.WINDOWS_KEY) && /^[0-9a-f]{64}$/.test(secrets.ANDROID_KEY) && secrets.WINDOWS_KEY!==secrets.ANDROID_KEY);
  for(const file of ["schema.sql","worker.mjs","notify.mjs"]) copyFileSync(join(src,file),join(folder,file));
  save(join(folder,"wrangler.json"),{name,main:"worker.mjs",compatibility_date:"2025-06-01",workers_dev:true,
    account_id:account,d1_databases:[{binding:"DB",database_name:db.name,database_id:db.uuid}]});
  save(join(folder,"keys.json"),secrets);
  wrangler("d1 execute trade-data-db --remote --file schema.sql --yes");
  wrangler("deploy --secrets-file keys.json --keep-vars");
  const url=(await ask("Paste the deployed https://...workers.dev URL printed above: ")).replace(/\/+$/,"");
  assert(url.startsWith("https://"+name+".") && /^https:\/\/[a-z0-9-]+\.[a-z0-9-]+\.workers\.dev$/.test(url),"Use the exact Worker URL");
  for(const [role,token] of [["windows",secrets.WINDOWS_KEY],["android",secrets.ANDROID_KEY]]) {
    const response=await fetch(url+"/v1/session",{redirect:"error",headers:{Authorization:"Bearer "+token}});
    const session=await response.json();
    assert(response.ok && session.contacts===2 && session.role===role,"Deployment check failed. Retry after DNS is ready.");
  }
  save(join(dir,"worker.json"),{url});
  console.log("Ready. Open this private file locally to pair both apps:",secretFile);
  console.log("Keep a private copy of this directory. Never share the keys or commit them to Git.");
} finally {
  ui.close();
  rmSync(folder,{recursive:true,force:true});
}
