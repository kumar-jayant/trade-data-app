package com.tradedata.companion

import android.app.*
import android.content.*
import android.content.pm.PackageManager
import androidx.work.*
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import kotlinx.coroutines.*

private fun notifyUser(ctx:Context,id:Int,message:String) {
    if(android.os.Build.VERSION.SDK_INT>=33 && ctx.checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS)!=PackageManager.PERMISSION_GRANTED) return
    val mgr=ctx.getSystemService(NotificationManager::class.java)
    mgr.createNotificationChannel(NotificationChannel("trade","Collection and follow-ups",NotificationManager.IMPORTANCE_HIGH))
    val open=PendingIntent.getActivity(ctx,0,Intent(ctx,MainActivity::class.java),PendingIntent.FLAG_IMMUTABLE)
    mgr.notify(id, Notification.Builder(ctx,"trade").setSmallIcon(android.R.drawable.ic_dialog_info)
        .setContentTitle("Trade Companion").setContentText(message).setAutoCancel(true).setContentIntent(open).build())
}

class Alerts: FirebaseMessagingService() {
    override fun onMessageReceived(msg:RemoteMessage) {
        val owner=runBlocking { Store.load(this@Alerts).optString("owner") }
        if(owner.isNotEmpty() && owner==msg.data["owner"]) notifyUser(this,1,"Collection needs attention • "+msg.data["state"])
    }
}

class Refresh(ctx:Context,params:WorkerParameters):CoroutineWorker(ctx,params) {
    override suspend fun doWork():Result = withContext(Dispatchers.IO) {
        val ctx=applicationContext
        val remote=runCatching { Store.sync(ctx) }
        val data=remote.getOrElse { Store.load(ctx) }
        val count=dueToday(data)
        val prefs=ctx.getSharedPreferences("notifications",0)
        val today=java.time.LocalDate.now().toString()
        if(count>0 && prefs.getString("reminded","")!=today) {
            notifyUser(ctx,2,"$count follow-ups due")
            prefs.edit().putString("reminded",today).apply()
        }
        val status=data.optJSONObject("status")
        if(status!=null && status.optString("state") in listOf("Paused","Error","CAPTCHA") &&
            status.optString("changed")!=prefs.getString("alert","")) {
            notifyUser(ctx,1,"Last collection update • "+status.optString("state"))
            prefs.edit().putString("alert",status.optString("changed")).apply()
        }
        if(remote.isFailure) Result.retry() else Result.success()
    }
}
