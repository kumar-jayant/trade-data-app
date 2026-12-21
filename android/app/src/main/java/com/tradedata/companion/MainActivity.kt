package com.tradedata.companion

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.work.*
import kotlinx.coroutines.*
import org.json.JSONObject
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.format.DateTimeFormatter
import java.util.concurrent.TimeUnit

class MainActivity:ComponentActivity() {
    override fun onCreate(savedInstanceState:Bundle?) {
        super.onCreate(savedInstanceState)
        if(android.os.Build.VERSION.SDK_INT>=33) requestPermissions(arrayOf(android.Manifest.permission.POST_NOTIFICATIONS),8)
        WorkManager.getInstance(this).enqueueUniquePeriodicWork("refresh",ExistingPeriodicWorkPolicy.KEEP,
            PeriodicWorkRequestBuilder<Refresh>(15,TimeUnit.MINUTES).build())
        setContent {
            var dark by remember { mutableStateOf(false) }
            val scheme=if(dark) darkColorScheme(primary=Color(0xFF7CDCC9)) else lightColorScheme(primary=Color(0xFF006B60),background=Color(0xFFF5F8F7))
            MaterialTheme(colorScheme=scheme) { Surface(Modifier.fillMaxSize(),color=scheme.background) {
                Dashboard(dark) { dark=!dark }
            } }
        }
    }
}

@Composable private fun Dashboard(dark:Boolean,toggle:()->Unit) {
    val ctx=LocalContext.current
    val scope=rememberCoroutineScope()
    var data by remember { mutableStateOf(JSONObject()) }
    var selected by remember { mutableStateOf("") }
    var search by remember { mutableStateOf("") }
    var message by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var account by remember { mutableStateOf(false) }
    var dueOnly by remember { mutableStateOf(false) }
    fun runJob(job:suspend ()->JSONObject) {
        if(busy) return
        busy=true
        scope.launch {
            try {
                data=withContext(Dispatchers.IO){ job() }
                message=""
            } catch(e:Exception) {
                message=e.message ?: "Offline. Showing saved leads."
                withContext(Dispatchers.IO){ runCatching { Store.load(ctx) }.getOrNull() }?.let { data=it }
            } finally { busy=false }
        }
    }
    LaunchedEffect(Unit) {
        runJob { Store.load(ctx) }
        delay(1200)
        while(true) {
            if(data.has("owner") && selected.isEmpty() && !account) runJob { Store.sync(ctx) }
            delay(30000)
        }
    }
    BackHandler(selected!="" || account) { selected="";account=false }
    Column(Modifier.safeDrawingPadding().imePadding().padding(horizontal=18.dp),verticalArrangement=Arrangement.spacedBy(8.dp)) {
        Row(Modifier.fillMaxWidth(),horizontalArrangement=Arrangement.SpaceBetween) {
            TextButton(onClick={selected="";account=false}) { Text(if(selected!="" || account) "‹  Buyers" else "TRADE   /   CRM") }
            TextButton(onClick=toggle) { Text(if(dark) "Light" else "Dark") }
            if(data.has("owner")) TextButton(onClick={ account=!account;selected="" }) { Text("Account") }
        }
        if(busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        if(message.isNotEmpty()) {
            Text(message,color=MaterialTheme.colorScheme.error,maxLines=3)
            if(selected!="") TextButton(onClick={selected="";runJob {Store.load(ctx)}}) {Text("Reload saved version")}
        }
        if(!data.has("owner") || account) {
            var ref by remember { mutableStateOf(data.optString("project")) }
            var api by remember { mutableStateOf(data.optString("api")) }
            var email by remember { mutableStateOf("") }
            var password by remember { mutableStateOf("") }
            Column(Modifier.verticalScroll(rememberScrollState()),verticalArrangement=Arrangement.spacedBy(10.dp)) {
                Text("Connect your CRM",style=MaterialTheme.typography.headlineMedium)
                Text("Use the same Supabase account as Windows. Changes sync automatically after sign-in.")
                Field("Project reference",ref){ref=it}
                Field("Publishable key",api){api=it}
                Field("Email",email){email=it}
                OutlinedTextField(password,{password=it},label={Text("Password")},visualTransformation=PasswordVisualTransformation(),singleLine=true)
                Button(enabled=!busy,onClick={
                    val credentials=listOf(ref.trim(),api.trim(),email.trim(),password)
                    password=""
                    account=false
                    runJob { Store.login(ctx,credentials[0],credentials[1],credentials[2],credentials[3]);Store.sync(ctx) }
                }) { Text("Sign in and sync") }
                if(data.has("owner")) OutlinedButton(enabled=!busy,onClick={
                    runJob {Store.clear(ctx);JSONObject()}
                }) {Text("Disconnect and clear synced cache")}
            }
        } else {
            val row=data.leads().optJSONObject(selected)
            if(row!=null) {
                key(selected,row.toString()) {
                    Detail(row,busy) { body,resolution ->
                        runJob { Store.edit(ctx,row,body,resolution); Store.sync(ctx) }
                    }
                }
            } else {
                val rows=data.leads().records()
                Text("Buyer desk",style=MaterialTheme.typography.headlineLarge)
                Card(Modifier.fillMaxWidth(),colors=CardDefaults.cardColors(containerColor=MaterialTheme.colorScheme.primaryContainer)) {
                    Column(Modifier.padding(16.dp),verticalArrangement=Arrangement.spacedBy(6.dp)) {
                        Text("${rows.size} leads   •   ${dueToday(data)} due   •   ${rows.count {it.optBoolean("dirty")}} pending",style=MaterialTheme.typography.titleMedium)
                        val state=data.optJSONObject("status")
                        Text("Windows   "+(state?.optString("state") ?: "No update yet"))
                        state?.let { Text(it.optString("changed"),style=MaterialTheme.typography.bodySmall) }
                    }
                }
                Row {
                    TextButton(onClick={dueOnly=!dueOnly}) { Text(if(dueOnly) "Show all" else "Due today & overdue") }
                    TextButton(enabled=!busy,onClick={runJob { Store.sync(ctx) }}) {Text("Sync now")}
                }
                Field("Search buyers, people or phone",search){search=it}
                val filtered=rows.filter { r ->
                    val b=r.body()
                    (b.getString("name")+" "+b.getJSONArray("people")).contains(search,true) &&
                    (!dueOnly || b.getJSONArray("tasks").objects().any{!it.getBoolean("done") && it.getString("due")<=LocalDate.now().toString()})
                }.sortedBy { it.body().getString("name") }
                if(filtered.isEmpty()) Text("No matching leads. Add buyers to CRM on Windows and sync.")
                LazyColumn(verticalArrangement=Arrangement.spacedBy(8.dp)) {
                    items(filtered,key={it.getString("key")}) { item ->
                        Card(Modifier.fillMaxWidth().clickable { selected=item.getString("key") }) {
                            Column(Modifier.padding(16.dp)) {
                                Text(item.body().getString("name"),style=MaterialTheme.typography.titleMedium)
                                Text(if(item.has("conflict")) "Resolve changes" else item.body().getString("status"),color=MaterialTheme.colorScheme.primary)
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable private fun Field(label:String,text:String,onChange:(String)->Unit) {
    OutlinedTextField(value=text,onValueChange=onChange,label={Text(label)},modifier=Modifier.fillMaxWidth())
}

@Composable private fun Detail(row:JSONObject,busy:Boolean,save:(JSONObject,String)->Unit) {
    val ctx=LocalContext.current
    var body by remember { mutableStateOf(row.body().copyJson()) }
    var menu by remember { mutableStateOf(false) }
    var date by remember { mutableStateOf(LocalDate.now().plusDays(1).toString()) }
    var note by remember { mutableStateOf("") }
    val stages=listOf("New prospect","Researching","Contact identified","Initial email sent","Follow-up pending","Replied","Discussion ongoing","Quotation sent","Negotiation","Customer acquired","Not interested","On hold")
    fun change(edit:(JSONObject)->Unit) { body=body.copyJson().also(edit) }
    fun open(uri:String,action:String=Intent.ACTION_VIEW) {
        runCatching { ctx.startActivity(Intent(action,Uri.parse(uri))) }.onFailure {
            android.widget.Toast.makeText(ctx,"No compatible app installed",android.widget.Toast.LENGTH_SHORT).show()
        }
    }
    Column(Modifier.verticalScroll(rememberScrollState()),verticalArrangement=Arrangement.spacedBy(10.dp)) {
        Text(body.getString("name"),style=MaterialTheme.typography.headlineSmall)
        if(row.has("conflict")) {
            Text("Both devices edited this buyer. Choose the version to keep.",color=MaterialTheme.colorScheme.error)
            for ((label,obj) in listOf("This phone" to body,"Cloud" to row.getJSONObject("conflict").body())) {
                Text(label,style=MaterialTheme.typography.titleMedium)
                Text(obj.toString(2))
            }
            Row {
                Button(enabled=!busy,onClick={save(body,"local")}) {Text("Keep phone")}
                TextButton(enabled=!busy,onClick={save(body,"cloud")}) {Text("Use cloud")}
            }
        } else {
            Text(body.optString("summary"))
            Box {
                OutlinedButton(onClick={menu=true}) { Text(body.getString("status")+"  ▾") }
                DropdownMenu(menu,{menu=false}) {
                    stages.forEach { status -> DropdownMenuItem(text={Text(status)},onClick={change{it.put("status",status)};menu=false}) }
                }
            }
            Field("Buyer notes",body.optString("notes")) { v->change{it.put("notes",v)} }
            Text("People",style=MaterialTheme.typography.titleLarge)
            Text("Enter a name and include the country code for calls.",style=MaterialTheme.typography.bodySmall)
            body.getJSONArray("people").objects().forEachIndexed { i,p ->
                Card {
                    Column(Modifier.padding(12.dp)) {
                        for(k in listOf("name","role","email","phone")) {
                            Field(k.replaceFirstChar{it.uppercase()},p.optString(k)){v->change {it.getJSONArray("people").getJSONObject(i).put(k,v)}}
                        }
                        val number=p.optString("phone").filter { it in '0'..'9' }
                        Row {
                            if(number.isNotBlank()) {
                                TextButton(onClick={open("tel:+"+number,Intent.ACTION_DIAL)}){Text("Call")}
                                TextButton(onClick={open("https://wa.me/"+number)}){Text("WhatsApp")}
                            }
                            if(p.optString("email").isNotBlank()) TextButton(onClick={open("mailto:"+Uri.encode(p.getString("email")),Intent.ACTION_SENDTO)}){Text("Email")}
                        }
                    }
                }
            }
            TextButton(onClick={change {it.getJSONArray("people").put(JSONObject().put("name","").put("role","").put("email","").put("phone",""))}}) {Text("+ Add contact")}
            Text("Follow-ups",style=MaterialTheme.typography.titleLarge)
            body.getJSONArray("tasks").objects().forEachIndexed { i,t ->
                Row {
                    Checkbox(t.getBoolean("done"),{v->change {it.getJSONArray("tasks").getJSONObject(i).put("done",v)}})
                    Text(t.optString("due")+"  "+t.optString("note"))
                }
            }
            Field("Due YYYY-MM-DD",date){date=it}
            Field("Follow-up note",note){note=it}
            OutlinedButton(enabled=runCatching{LocalDate.parse(date)}.isSuccess,onClick={
                change {it.getJSONArray("tasks").put(JSONObject().put("note",note).put("due",date).put("done",false))}
                note=""
            }){Text("Add follow-up")}
            Button(modifier=Modifier.fillMaxWidth(),enabled=!busy && body.getJSONArray("people").objects().all { it.optString("name").isNotBlank() },onClick={
                val updated=body.copyJson()
                updated.getJSONArray("activities").put(JSONObject().put("kind","Android edit").put("text",updated.getString("status"))
                    .put("at",LocalDateTime.now().format(DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm:ss"))))
                save(updated,"")
            }) {Text("Save changes and sync")}
            Text("History",style=MaterialTheme.typography.titleLarge)
            body.getJSONArray("activities").objects().takeLast(30).asReversed().forEach {
                Text(it.optString("at")+"   "+it.optString("kind")+"   "+it.optString("text"))
            }
            Spacer(Modifier.height(24.dp))
        }
    }
}
