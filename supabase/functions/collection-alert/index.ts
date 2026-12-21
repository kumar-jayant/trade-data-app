// Configure an INSERT/UPDATE webhook on trade_status. Never include CRM data.
import { JWT } from "npm:google-auth-library@9.15.1";
import { createClient } from "npm:@supabase/supabase-js@2.49.1";
Deno.serve(async (req) => {
  const secret = Deno.env.get("ALERT_WEBHOOK_SECRET");
  if (!secret || req.headers.get("x-alert-secret") !== secret) return new Response(null,{status:403});
  const {record, old_record} = await req.json();
  if (!["Paused","CAPTCHA","Error"].includes(record.state) || record.state===old_record?.state)
    return new Response("No alert");
  const admin = createClient(Deno.env.get("SUPABASE_URL")!,Deno.env.get("SUPABASE_SERVICE_ROLE_KEY")!);
  const {data,error} = await admin.from("trade_devices").select("token").eq("owner_id",record.owner_id);
  if (error) return new Response("Device lookup failed",{status:500});
  const sa = JSON.parse(Deno.env.get("FCM_SERVICE_ACCOUNT")!);
  const client = new JWT({email:sa.client_email,key:sa.private_key,scopes:["https://www.googleapis.com/auth/firebase.messaging"]});
  const access = await client.getAccessToken();
  for (const {token} of data) {
    const result = await fetch("https://fcm.googleapis.com/v1/projects/"+sa.project_id+"/messages:send",{
      method:"POST",headers:{Authorization:"Bearer "+access.token,"Content-Type":"application/json"},
      body:JSON.stringify({message:{token,data:{state:record.state,owner:record.owner_id},android:{priority:"high"}}})
    });
    if (result.status===404) await admin.from("trade_devices").delete().eq("owner_id",record.owner_id).eq("token",token);
    else if (!result.ok) return new Response("Delivery failed",{status:502});
  }
  return new Response("OK");
});
