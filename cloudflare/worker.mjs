import { notify } from "./notify.mjs";

const json = (value, status = 200) => Response.json(value, {status, headers:{"Cache-Control":"no-store"}});
const id = v => typeof v === "string" && /^[a-f0-9]{32}$/.test(v);
const check = ok => { if (!ok) throw new TypeError("invalid request"); };
const positive = n => Number.isSafeInteger(n) && n >= 0;
const encode = s => new TextEncoder().encode(s);
function matches(header, secret) {
  if (!secret || !/^[a-f0-9]{64}$/.test(secret)) return false;
  const a = encode(header), b = encode("Bearer " + secret);
  return a.length === b.length && crypto.subtle.timingSafeEqual(a,b);
}
function values(list,person=false){
  check(Array.isArray(list));
  const seen=new Set();
  for(const v of list) {
    check(v && [v.kind,v.value,v.source,v.date,v.confidence,v.url].every(x=>typeof x==="string"));
    check(v.status==="approved" && ["manual","trade","web"].includes(v.source) && /^\d{4}-\d{2}-\d{2}$/.test(v.date));
    check(v.value.trim() && v.value.length<=1024 && !/[\x00-\x1F]/.test(v.value));
    check(["email","phone"].includes(v.kind) || (!person && ["website","address","other","person"].includes(v.kind)));
    if(v.source==="web") check(/^https?:\/\/[^/]+\./i.test(v.url) && ["High","Medium","Low"].includes(v.confidence));
    if(v.kind==="email") check(/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(v.value));
    if(v.kind==="phone") check(/^\+?[\d .()-]+$/.test(v.value) && /^\d{7,15}$/.test(v.value.replace(/\D/g,"")));
    const key=v.kind+" "+(v.kind==="phone"?v.value.replace(/\D/g,"").replace(/^00/,""):v.value.trim().toLowerCase());
    check(!seen.has(key)); seen.add(key);
  }
  if(person) check(list.filter(v=>v.kind==="email").length<=4 && list.filter(v=>v.kind==="phone").length<=3);
}
function validateLead(b) {
  const text = x => typeof x === "string";
  check(b && [b.name,b.status,b.notes,b.summary].every(text) && b.name.trim() && b.status.trim());
  check(Array.isArray(b.people) && b.people.every(p=>[p.name,p.phone,p.role,p.email].every(text)));
  check(b.schema===2);
  values(b.general);
  for(const p of b.people){
    values(p.values,true);
    check(p.name.trim());
    for(const key of ["phone","email"]) check(p[key]===(p.values.find(v=>v.kind===key)?.value??""));
  }
  check(Array.isArray(b.activities) && b.activities.every(a=>[a.kind,a.at,a.text].every(text)));
  check(Array.isArray(b.tasks) && b.tasks.every(t=>text(t.note) && /^\d{4}-\d{2}-\d{2}$/.test(t.due) && typeof t.done==="boolean"));
}
export async function route(req, env, ctx, desktop) {
  const url = new URL(req.url), path = url.pathname, get = req.method==="GET";
  const db=env.DB, q=(sql,...args)=>args.length?db.prepare(sql).bind(...args):db.prepare(sql);
  if (!get && req.method!=="POST") return json(null,405);
  const m=await q("SELECT * FROM td_meta WHERE id=1").first();
  if(path==="/v1/session" && get) return json({owner:m.workspace,role:desktop?"windows":"android",version:1,contacts:2});
  if(req.headers.get("X-Workspace")!==m.workspace) return json(null,403);
  if (path==="/v1/status" && get) return json(m.state?[{state:m.state,changed:m.changed}]:[]);
  if ((path==="/v1/leads" || path.startsWith("/v1/backup/") && !get) && req.headers.get("X-Trade-Schema")!=="2") return json(null,426);
  if (path==="/v1/leads" && get) {
    const offset=Number(url.searchParams.get("offset")||0);
    check(positive(offset));
    const {results}=await q("SELECT key,rev,body FROM td_leads ORDER BY key LIMIT 40 OFFSET ?",offset).all();
    return json(results.map(row=>({...row,body:JSON.parse(row.body)})));
  }
  if (path==="/v1/leads" && !get) {
    const {k,base,payload}=await req.json();
    check(id(k) && positive(base) && (desktop || base>0));
    validateLead(payload);
    const body=JSON.stringify(payload);
    check(encode(body).length<750000);
    const result=base===0
      ? await q("INSERT INTO td_leads(key,rev,body) VALUES(?,1,?) ON CONFLICT(key) DO NOTHING RETURNING rev",k,body).first()
      : await q("UPDATE td_leads SET body=?,rev=rev+1 WHERE key=? AND rev=? RETURNING rev",body,k,base).first();
    return json(result?.rev??0);
  }
  if (path==="/v1/devices" && !get && !desktop) {
    const {token}=await req.json();
    check(typeof token==="string" && token.length>20 && token.length<4096);
    await q("INSERT OR REPLACE INTO td_devices VALUES(?,unixepoch())",token).run();
    return json(true);
  }
  if(!desktop) return json(null,403);
  if(path==="/v1/bind" && !get) {
    const {source}=await req.json();
    check(id(source));
    if (!m.source) await q("UPDATE td_meta SET source=? WHERE id=1 AND source IS NULL",source).run();
    const bound=await q("SELECT source,saved_at FROM td_meta WHERE id=1").first();
    return bound.source===source?json({saved_at:bound.saved_at}):json(null,409);
  }
  if(!get && (!m.source || req.headers.get("X-Source")!==m.source)) return json(null,409);
  if(path==="/v1/status" && !get) {
    const {state}=await req.json();
    check(typeof state==="string" && state.length<=80);
    if(m.state!==state) {
      await q("UPDATE td_meta SET state=?,changed=? WHERE id=1",state,new Date().toISOString()).run();
      if (env.FCM_SERVICE_ACCOUNT && ["CAPTCHA","Paused","Error"].includes(state))
        ctx.waitUntil(notify(env,m.workspace,state));
    }
    return json(true);
  }
  if(path==="/v1/backup" && get) {
    const current=m.current_backup;
    if(!current) return json(null,404);
    const {parts}=await q("SELECT count(*) AS parts FROM td_backup WHERE generation=?",current).first();
    return json({current,parts,saved_at:m.saved_at});
  }
  const generation=url.searchParams.get("generation");
  check(id(generation));
  const part=Number(url.searchParams.get("part"));
  if(path==="/v1/backup/part" && get) {
    check(generation===m.current_backup && positive(part));
    const row=await q("SELECT bytes FROM td_backup WHERE generation=? AND part=?",generation,part).first();
    return row?new Response(new Uint8Array(row.bytes),{headers:{"Cache-Control":"no-store"}}):json(null,404);
  }
  check(!get && generation!==m.current_backup && generation!==m.previous_backup);
  if(path==="/v1/backup/start") {
    // Only the paired desktop writes. Keep the previous usable snapshot until commit.
    await db.batch(["td_backup","td_shipments"].map(table=>q(
      "DELETE FROM "+table+" WHERE generation<>coalesce((SELECT current_backup FROM td_meta WHERE id=1),'')")));
    return json(true);
  }
  if(path==="/v1/backup/part") {
    const bytes=await req.arrayBuffer();
    check(positive(part) && bytes.byteLength>0 && bytes.byteLength<=524288);
    await q("INSERT INTO td_backup VALUES(?,?,?)",generation,part,bytes).run();
    return json(true);
  }
  if(path==="/v1/backup/shipments") {
    const data=await req.text();
    check(encode(data).length<=1600000);
    await q("INSERT INTO td_shipments SELECT ?,json_extract(value,'$.id'),value FROM json_each(?)",generation,data).run();
    return json(true);
  }
  if(path==="/v1/backup/finish") {
    const {parts,bytes,rows}=await req.json();
    check(positive(parts) && parts>0 && positive(bytes) && positive(rows));
    const done=await q(`UPDATE td_meta SET previous_backup=current_backup,current_backup=?1,saved_at=?2
      WHERE id=1 AND (SELECT count(*) FROM td_shipments WHERE generation=?1)=?3
      AND (SELECT count(*)=?4 AND min(part)=0 AND max(part)=?4-1 AND sum(length(bytes))=?5
      FROM td_backup WHERE generation=?1) RETURNING saved_at`,generation,new Date().toISOString(),rows,parts,bytes).first();
    return done?json(done):json(null,409);
  }
  return json(null,404);
}

export default {
  async fetch(req, env, ctx) {
    const auth=req.headers.get("Authorization")||"";
    const desktop=matches(auth,env.WINDOWS_KEY);
    if(!desktop && !matches(auth,env.ANDROID_KEY)) return json(null,401);
    try { return await route(req,env,ctx,desktop); }
    catch(e) {return json({error:"Request failed"},e instanceof TypeError || e instanceof SyntaxError ? 400:500);}
  }
};
