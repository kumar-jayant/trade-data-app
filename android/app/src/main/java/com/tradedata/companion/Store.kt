package com.tradedata.companion

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import org.json.JSONArray
import org.json.JSONObject
import java.net.URL
import javax.net.ssl.HttpsURLConnection
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.time.LocalDate
import com.google.firebase.messaging.FirebaseMessaging
import com.google.firebase.FirebaseApp

fun JSONArray.objects() = (0 until length()).map { getJSONObject(it) }
fun JSONObject.copyJson() = JSONObject(toString())
fun JSONObject.leads() = optJSONObject("leads") ?: JSONObject()
fun JSONObject.records() = keys().asSequence().map { getJSONObject(it) }.toList()
fun JSONObject.body() = getJSONObject("body")

// A single encrypted file per installation. All read-modify-write operations
// share the lock with WorkManager, including offline edits.
object Store {
    private val mutex = Mutex()
    private const val alias = "companion-cache-1"
    private fun key(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getKey(alias,null) as? SecretKey)?.let { return it }
        val builder = KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
        return KeyGenerator.getInstance("AES","AndroidKeyStore").run { init(builder.build()); generateKey() }
    }
    private fun read(ctx: Context): JSONObject {
        val encoded = ctx.getSharedPreferences(alias,0).getString("cache",null) ?: return JSONObject()
        val bytes = Base64.decode(encoded,Base64.NO_WRAP)
        val c = Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.DECRYPT_MODE,key(),GCMParameterSpec(128,bytes.copyOf(12)))
        return JSONObject(String(c.doFinal(bytes,12,bytes.size-12),Charsets.UTF_8))
    }
    private fun save(ctx:Context, value:JSONObject) {
        val c = Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.ENCRYPT_MODE,key())
        val enc=Base64.encodeToString(c.iv+c.doFinal(value.toString().toByteArray()),Base64.NO_WRAP)
        check(ctx.getSharedPreferences(alias,0).edit().putString("cache",enc).commit()) {"Unable to save local changes"}
    }
    suspend fun load(ctx:Context) = mutex.withLock { read(ctx) }
    suspend fun clear(ctx:Context) = mutex.withLock {
        check(read(ctx).leads().records().none { it.optBoolean("dirty") }) {"Sync pending changes first"}
        if (FirebaseApp.getApps(ctx).isNotEmpty()) FirebaseMessaging.getInstance().deleteToken()
        save(ctx,JSONObject())
    }
    suspend fun edit(ctx:Context, original:JSONObject, body:JSONObject, resolution:String="") = mutex.withLock {
        val data=read(ctx)
        val row=data.leads().getJSONObject(original.getString("key"))
        check(row.toString()==original.toString()) {"Lead changed. Reload before editing."}
        if (resolution.isNotEmpty()) {
            val remote=row.getJSONObject("conflict")
            row.put("rev",remote.getLong("rev")).remove("conflict")
            row.put("body",if(resolution=="cloud") remote.body() else body)
            row.put("dirty",resolution!="cloud")
        } else {
            row.put("body",body).put("dirty",true)
        }
        save(ctx,data)
        data
    }
    private fun request(d:JSONObject,path:String,post:JSONObject?=null):String {
        val ref=d.getString("project")
        require(ref.matches(Regex("https://[a-z0-9-]+[.][a-z0-9-]+[.]workers[.]dev"))) {"Enter your HTTPS workers.dev URL"}
        val conn=URL(ref+"/v1/"+path).openConnection() as HttpsURLConnection
        try {
            conn.setRequestProperty("X-Trade-Schema","2")
            conn.instanceFollowRedirects=false
            conn.connectTimeout=12000
            conn.readTimeout=15000
            conn.setRequestProperty("Authorization","Bearer "+d.getString("device_key"))
            if(d.has("owner")) conn.setRequestProperty("X-Workspace",d.getString("owner"))
            if (post!=null) {
                conn.requestMethod="POST"
                conn.setRequestProperty("Content-Type","application/json")
                conn.doOutput=true
                conn.outputStream.use { it.write(post.toString().toByteArray()) }
            }
            check(conn.responseCode in 200..299) {"Sync HTTP "+conn.responseCode+". Check account and project."}
            return conn.inputStream.bufferedReader().use { it.readText() }
        } finally { conn.disconnect() }
    }
    suspend fun login(ctx:Context,ref:String,key:String) = mutex.withLock {
        val d=read(ctx)
        require(key.matches(Regex("[a-f0-9]{64}"))) {"Use the Android pairing key"}
        val url=ref.trimEnd('/')
        val fresh=JSONObject().put("project",url).put("device_key",key)
        val remote=JSONObject(request(fresh,"session"))
        check(remote.optInt("contacts")==2) {"Update the Worker to 3.2 first"}
        require(remote.getString("role")=="android") {"Use the Android key, not the Windows key"}
        val owner=remote.getString("owner")
        require(!d.has("owner") || (owner==d.getString("owner") && url==d.getString("project"))) {
            "Different workspace. Sync pending edits before disconnecting."
        }
        fresh.put("owner",owner).put("leads",d.leads())
        save(ctx,fresh)
    }
    suspend fun sync(ctx:Context):JSONObject = mutex.withLock {
        val d=read(ctx)
        if (!d.has("owner")) return@withLock d
        check(d.has("device_key")) {"Legacy cache. Sync outstanding edits in the earlier app before migrating."}
        check(JSONObject(request(d,"session")).optInt("contacts")==2) {"Update the Worker to 3.2 first"}
        val rows=d.leads()
        for (row in rows.records().filter { it.optBoolean("dirty") && !it.has("conflict") }) {
            row.put("body",row.body().contactSchema())
            val post=JSONObject().put("k",row.getString("key")).put("base",row.getLong("rev")).put("payload",row.body())
            val rev=request(d,"leads",post).trim().toLong()
            if(rev>0) {
                row.put("rev",rev).put("dirty",false)
                save(ctx,d)
            }
        }
        var offset=0
        while (true) {
            val batch=JSONArray(request(d,"leads?offset="+offset))
            for (remote in batch.objects()) mergeRemote(rows,remote)
            offset+=batch.length()
            if(batch.length()<40) break
        }
        val status=JSONArray(request(d,"status"))
        if(status.length()>0) d.put("status",status.getJSONObject(0))
        if(FirebaseApp.getApps(ctx).isNotEmpty()) {
            runCatching {
                val token=com.google.android.gms.tasks.Tasks.await(FirebaseMessaging.getInstance().token,10,java.util.concurrent.TimeUnit.SECONDS)
                if(token!=d.optString("device")) {
                    request(d,"devices",JSONObject().put("token",token))
                    d.put("device",token)
                }
            }.onFailure { d.remove("device") }
        }
        d.put("synced",System.currentTimeMillis())
        save(ctx,d)
        d
    }
}

fun dueToday(data:JSONObject):Int {
    val date=LocalDate.now().toString()
    return data.leads().records().sumOf { row ->
        row.body().getJSONArray("tasks").objects().count { !it.getBoolean("done") && it.getString("due")<=date }
    }
}

fun mergeRemote(rows:JSONObject,remote:JSONObject) {
    val id=remote.getString("key")
    val local=rows.optJSONObject(id)
    if(local==null || !local.optBoolean("dirty")) rows.put(id,remote)
    else if(local.getLong("rev")!=remote.getLong("rev")) local.put("conflict",remote)
}

fun manualContact(kind:String,value:String)=JSONObject().put("kind",kind).put("value",value)
    .put("date",java.time.LocalDate.now().toString()).put("status","approved").put("url","")
    .put("source","manual").put("confidence","")

fun JSONObject.contactSchema():JSONObject {
    val b=copyJson()
    if(b.optInt("schema")==2) return b
    check(b.optInt("schema")==0) {"Please update the Android app"}
    b.put("schema",2).put("general",JSONArray())
    for(p in b.getJSONArray("people").objects()){
        val values=JSONArray()
        for(k in listOf("email","phone")) if(p.optString(k).isNotBlank()) values.put(manualContact(k,p.getString(k)))
        p.put("values",values)
    }
    return b
}

fun JSONObject.prepareContacts():Boolean {
    val lists=mutableListOf(getJSONArray("general"))
    for(p in getJSONArray("people").objects()) {
        val entries=p.getJSONArray("values")
        if(entries.objects().count{it.getString("kind")=="email"}>4 || entries.objects().count{it.getString("kind")=="phone"}>3) return false
        lists.add(entries)
    }
    for(list in lists){
        val seen=mutableSetOf<String>()
        for(v in list.objects()){
            val kind=v.getString("kind")
            val value=v.getString("value").trim()
            val digits=value.filter { it in '0'..'9' }
            if(value.isEmpty() || value.length>1024 || value.any { it.code<32 }) return false
            if(kind=="email" && (!Regex("""(?i)^[a-z0-9_+.%'-]+@[a-z0-9-]+(?:\.[a-z0-9-]+)*\.[a-z]{2,63}$""").matches(value) || value.contains("..") || value.startsWith(".") || value.contains(".@"))) return false
            if(kind=="phone" && (digits.length !in 7..15 || digits.all{it=='0'} || !value.matches(Regex("[+]?[-0-9 ().]+")))) return false
            if(kind=="website" && !Regex("""(?i)^(https?://)?[a-z0-9-]+(\.[a-z0-9-]+)*\.[a-z]{2,63}(/[^ ]*)?$""").matches(value)) return false
            if(!seen.add(kind+" "+if(kind=="phone") digits.removePrefix("00") else value.lowercase())) return false
            v.put("value",value)
        }
        val ordered=list.objects().sortedBy { it.optString("source")!="manual" }
        ordered.forEachIndexed { i,v -> list.put(i,v) }
    }
    for(p in getJSONArray("people").objects()) for(k in listOf("email","phone")) {
        p.put(k,p.getJSONArray("values").objects().firstOrNull{it.getString("kind")==k}?.getString("value") ?: "")
    }
    return true
}
