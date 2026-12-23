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
import org.json.JSONArray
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
            val prefs=remember { getSharedPreferences("appearance",MODE_PRIVATE) }
            var dark by remember { mutableStateOf(prefs.getBoolean("dark",false)) }
            val scheme=if(dark) darkColorScheme(primary=Color(0xFF7CDCC9)) else lightColorScheme(primary=Color(0xFF006B60),background=Color(0xFFF5F8F7))
            MaterialTheme(colorScheme=scheme) { Surface(Modifier.fillMaxSize(),color=scheme.background) {
                Dashboard(dark) { dark=!dark; prefs.edit().putBoolean("dark",dark).apply() }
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
    var section by remember { mutableStateOf("Home") }
    val dueOnly=section=="Follow-ups"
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

        }
        if(data.has("owner") && selected.isEmpty()) {
            ScrollableTabRow(selectedTabIndex=if(account) 3 else listOf("Home","Leads","Follow-ups").indexOf(section),edgePadding=0.dp) {
                for(tab in listOf("Home","Leads","Follow-ups","Settings")) {
                    Tab(selected=if(account) tab=="Settings" else section==tab,onClick={
                        account=tab=="Settings"
                        if(!account) section=tab
                        search=""
                    },text={Text(tab)})
                }
            }
        }
        if(busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        if(message.isNotEmpty()) {
            Text(message,color=MaterialTheme.colorScheme.error,maxLines=3)
            if(selected!="") TextButton(onClick={selected="";runJob {Store.load(ctx)}}) {Text("Reload saved version")}
        }
        if(!data.has("owner") || account) {
            var ref by remember { mutableStateOf(data.optString("project")) }
            var password by remember { mutableStateOf("") }
            Column(Modifier.verticalScroll(rememberScrollState()),verticalArrangement=Arrangement.spacedBy(10.dp)) {
                Text("Cloudflare CRM  •  3.1.0",style=MaterialTheme.typography.headlineMedium)
                Text("Enter the Worker URL and Android pairing key from Cloudflare setup. Saved edits sync when online.")
                Field("https://name.account.workers.dev",ref){ref=it}
                OutlinedTextField(password,{password=it},label={Text("Android pairing key")},visualTransformation=PasswordVisualTransformation(),singleLine=true)
                Button(enabled=!busy,onClick={
                    val credentials=listOf(ref.trim(),password.trim())
                    password=""
                    account=false
                    runJob { Store.login(ctx,credentials[0],credentials[1]);Store.sync(ctx) }
                }) { Text("Connect and sync") }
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
                Text(if(section=="Home") "Buyer desk" else section,style=MaterialTheme.typography.headlineMedium)
                if(section=="Home")
                Card(Modifier.fillMaxWidth(),colors=CardDefaults.cardColors(containerColor=MaterialTheme.colorScheme.primaryContainer)) {
                    Column(Modifier.padding(16.dp),verticalArrangement=Arrangement.spacedBy(6.dp)) {
                        Text("${rows.size} leads   •   ${dueToday(data)} due   •   ${rows.count {it.optBoolean("dirty")}} pending",style=MaterialTheme.typography.titleMedium)
                        val state=data.optJSONObject("status")
                        Text("Windows   "+(state?.optString("state") ?: "No update yet"))
                        state?.let { Text(it.optString("changed"),style=MaterialTheme.typography.bodySmall) }
                    }
                }
                Row {
                    TextButton(onClick={section=if(dueOnly) "Leads" else "Follow-ups"}) { Text(if(dueOnly) "All leads" else "Due & overdue") }
                    TextButton(enabled=!busy,onClick={runJob { Store.sync(ctx) }}) {Text("Sync now")}
                }
                Field("Search buyers, people or phone",search){search=it}
                val filtered=rows.filter { r ->
                    val b=r.body()
                    (b.getString("name")+" "+b.optJSONArray("general")+" "+b.getJSONArray("people")).contains(search,true) &&
                    (!dueOnly || b.getJSONArray("tasks").objects().any{!it.getBoolean("done") && it.getString("due")<=LocalDate.now().toString()})
                }.sortedBy { r -> if(dueOnly) r.body().getJSONArray("tasks").objects().filter{!it.getBoolean("done")}.minOfOrNull{it.getString("due")} ?: "" else r.body().getString("name") }
                if(filtered.isEmpty()) Text("No matching leads. Add buyers to CRM on Windows and sync.")
                LazyColumn(verticalArrangement=Arrangement.spacedBy(8.dp)) {
                    items(filtered,key={it.getString("key")}) { item ->
                        Card(Modifier.fillMaxWidth().clickable { selected=item.getString("key") }) {
                            Column(Modifier.padding(16.dp)) {
                                Text(item.body().getString("name"),style=MaterialTheme.typography.titleMedium)
                                if(dueOnly) for(t in item.body().getJSONArray("tasks").objects().filter{!it.getBoolean("done") && it.getString("due")<=LocalDate.now().toString()})
                                    Text(t.getString("due")+"   "+t.getString("note"))
                                else Text(item.body().optString("summary"),style=MaterialTheme.typography.bodySmall)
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
    var body by remember { mutableStateOf(row.body().contactSchema()) }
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
            Text("Company contacts",style=MaterialTheme.typography.titleLarge)
            ContactFields(body.getJSONArray("general"),true,{f->change { f(it.getJSONArray("general")) }},::open)
            Text("People",style=MaterialTheme.typography.titleLarge)
            Text("Enter a name and include the country code for calls.",style=MaterialTheme.typography.bodySmall)
            body.getJSONArray("people").objects().forEachIndexed { i,p ->
                Card {
                    Column(Modifier.padding(12.dp)) {
                        for(k in listOf("name","role")) {
                            Field(k.replaceFirstChar{it.uppercase()},p.optString(k)){v->change {it.getJSONArray("people").getJSONObject(i).put(k,v)}}
                        }
                        ContactFields(p.getJSONArray("values"),false,{f->change { f(it.getJSONArray("people").getJSONObject(i).getJSONArray("values")) }},::open)
                        TextButton(onClick={change { it.getJSONArray("people").remove(i) }}){Text("Remove person")}
                    }
                }
            }
            TextButton(onClick={change {it.getJSONArray("people").put(JSONObject().put("name","").put("role","").put("email","").put("phone","").put("values",JSONArray()))}}) {Text("+ Add contact")}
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
            if(!body.copyJson().prepareContacts()) Text("Complete or remove blank, invalid or duplicate contacts.",color=MaterialTheme.colorScheme.error)
            Button(modifier=Modifier.fillMaxWidth(),enabled=!busy && body.copyJson().prepareContacts() && body.getJSONArray("people").objects().all { it.optString("name").isNotBlank() },onClick={
                val updated=body.copyJson().apply { prepareContacts() }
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

@Composable private fun ContactFields(values:JSONArray,company:Boolean,edit:((JSONArray)->Unit)->Unit,open:(String,String)->Unit) {
    for((index,v) in values.objects().withIndex()){
        val kind=v.getString("kind")
        val text=v.getString("value")
        Field(kind.replaceFirstChar{it.uppercase()},text){ next -> edit{it.put(index,manualContact(kind,next))} }
        Text(listOf("source","date","confidence").map{v.optString(it)}.filter{it.isNotBlank()}.joinToString("  •  "),style=MaterialTheme.typography.bodySmall)
        Row(Modifier.horizontalScroll(rememberScrollState())) {
            if(text.isNotBlank() && kind=="phone"){
                val digits=text.filter{it in '0'..'9'}.removePrefix("00")
                TextButton(onClick={open("tel:"+Uri.encode(text),Intent.ACTION_DIAL)}){Text("Call")}
                TextButton(onClick={open("https://wa.me/"+digits,Intent.ACTION_VIEW)}){Text("WhatsApp")}
            }
            if(kind=="email" && text.isNotBlank()) TextButton(onClick={open("mailto:"+Uri.encode(text),Intent.ACTION_SENDTO)}){Text("Email")}
            if(v.optString("url").startsWith("https://")) TextButton(onClick={open(v.getString("url"),Intent.ACTION_VIEW)}){Text("Source")}
            TextButton(onClick={edit{it.remove(index)}}){Text("Remove")}
        }
    }
    Row(Modifier.horizontalScroll(rememberScrollState())) {
        for(k in if(company) listOf("email","phone","website","address") else listOf("email","phone")){
            val limit=if(k=="email") 4 else 3
            if(company || values.objects().count{it.getString("kind")==k}<limit)
                TextButton(onClick={edit{it.put(manualContact(k,""))}}){Text("+ "+k)}
        }
    }
}
