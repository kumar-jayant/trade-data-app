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
// share the lock with WorkManager, including refresh-token rotation.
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
    private fun request(d:JSONObject,path:String,post:JSONObject?=null,auth:Boolean=true):String {
        val ref=d.getString("project")
        require(ref.matches(Regex("[a-z0-9]{20}"))) {"Enter the 20-character Supabase project reference"}
        val conn=URL("https://"+ref+".supabase.co/"+path).openConnection() as HttpsURLConnection
        try {
            conn.instanceFollowRedirects=false
            conn.connectTimeout=12000
            conn.readTimeout=15000
            conn.setRequestProperty("apikey",d.getString("api"))
            if (auth) conn.setRequestProperty("Authorization","Bearer "+d.getString("access_token"))
            if (post!=null) {
                conn.requestMethod="POST"
                conn.setRequestProperty("Content-Type","application/json")
                conn.setRequestProperty("Prefer","resolution=ignore-duplicates")
                conn.doOutput=true
                conn.outputStream.use { it.write(post.toString().toByteArray()) }
            }
            check(conn.responseCode in 200..299) {"Sync HTTP "+conn.responseCode+". Check account and project."}
            return conn.inputStream.bufferedReader().use { it.readText() }
        } finally { conn.disconnect() }
    }
    private fun session(ctx:Context,d:JSONObject,grant:String,body:JSONObject) {
        val response=JSONObject(request(d,"auth/v1/token?grant_type="+grant,body,false))
        val owner=response.getJSONObject("user").getString("id")
        check(!d.has("owner") || owner==d.getString("owner")) {"Sign in with the original account"}
        d.put("owner",owner).put("access_token",response.getString("access_token"))
            .put("refresh_token",response.getString("refresh_token"))
            .put("expires",System.currentTimeMillis()+response.getLong("expires_in")*1000)
        save(ctx,d)
    }
    suspend fun login(ctx:Context,ref:String,api:String,email:String,password:String) = mutex.withLock {
        val d=read(ctx)
        require(!d.has("project") || ref==d.getString("project")) {"Disconnect before changing project"}
        require(api.startsWith("sb_publishable_")) {"Use a Supabase publishable key"}
        d.put("project",ref).put("api",api).put("leads",d.leads())
        session(ctx,d,"password",JSONObject().put("email",email).put("password",password))
    }

    suspend fun sync(ctx:Context):JSONObject = mutex.withLock {
        val d=read(ctx)
        if (!d.has("owner")) return@withLock d
        if (d.getLong("expires") < System.currentTimeMillis()+120000) {
            session(ctx,d,"refresh_token",JSONObject().put("refresh_token",d.getString("refresh_token")))
        }
        val rows=d.leads()
        for (row in rows.records().filter { it.optBoolean("dirty") && !it.has("conflict") }) {
            val post=JSONObject().put("k",row.getString("key")).put("base",row.getLong("rev")).put("payload",row.body())
            val rev=request(d,"rest/v1/rpc/save_trade_lead",post).trim().toLong()
            if(rev>0) {
                row.put("rev",rev).put("dirty",false)
                save(ctx,d)
            }
        }
        var offset=0
        while (true) {
            val batch=JSONArray(request(d,"rest/v1/trade_leads?select=key,rev,body&order=key.asc&limit=200&offset="+offset))
            for (remote in batch.objects()) mergeRemote(rows,remote)
            offset+=batch.length()
            if(batch.length()<200) break
        }
        val status=JSONArray(request(d,"rest/v1/trade_status?select=state,changed"))
        if(status.length()>0) d.put("status",status.getJSONObject(0))
        if(FirebaseApp.getApps(ctx).isNotEmpty()) {
            runCatching {
                val token=com.google.android.gms.tasks.Tasks.await(FirebaseMessaging.getInstance().token,10,java.util.concurrent.TimeUnit.SECONDS)
                if(token!=d.optString("device")) {
                    request(d,"rest/v1/trade_devices",JSONObject().put("token",token))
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
