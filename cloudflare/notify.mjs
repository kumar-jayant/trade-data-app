// Optional FCM delivery for privately configured Android builds.
const bytes=s=>new TextEncoder().encode(s);
const base=b=>btoa(String.fromCharCode(...new Uint8Array(b))).replaceAll("+","-").replaceAll("/","_").replace(/=+$/,"");
const encode=value=>base(bytes(JSON.stringify(value)));
export async function notify(env,owner,state) {
  const sa=JSON.parse(env.FCM_SERVICE_ACCOUNT);
  const now=Math.floor(Date.now()/1000);
  const endpoint="https://oauth2.googleapis.com/token";
  const body=encode({alg:"RS256",typ:"JWT"})+"."+encode({
    iss:sa.client_email,scope:"https://www.googleapis.com/auth/firebase.messaging",
    aud:endpoint,iat:now,exp:now+900
  });
  const pem=sa.private_key.replace(/-----[^-]+-----|\s/g,"");
  const key=await crypto.subtle.importKey("pkcs8",Uint8Array.from(atob(pem),x=>x.charCodeAt(0)),
    {name:"RSASSA-PKCS1-v1_5",hash:"SHA-256"},false,["sign"]);
  const signature=await crypto.subtle.sign("RSASSA-PKCS1-v1_5",key,bytes(body));
  const auth=await fetch(endpoint,{method:"POST",body:new URLSearchParams({
    grant_type:"urn:ietf:params:oauth:grant-type:jwt-bearer",assertion:body+"."+base(signature)
  })});
  if(!auth.ok) return;
  const {access_token}=await auth.json();
  const {results}=await env.DB.prepare("SELECT token FROM td_devices ORDER BY registered DESC LIMIT 10").all();
  for (const {token} of results) {
    const r=await fetch("https://fcm.googleapis.com/v1/projects/"+encodeURIComponent(sa.project_id)+"/messages:send",{
      method:"POST",headers:{Authorization:"Bearer "+access_token,"Content-Type":"application/json"},
      body:JSON.stringify({message:{token,data:{owner,state},android:{priority:"high"}}})
    });
    if(r.status===404) await env.DB.prepare("DELETE FROM td_devices WHERE token=?").bind(token).run();
    else await r.body?.cancel();
  }
}
