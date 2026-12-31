package org.mycel.app

import android.app.*
import android.content.Intent

class CallService : Service() {
    private external fun hang()
    override fun onBind(intent: Intent?) = null
    override fun onStartCommand(intent: Intent?, flags: Int, id: Int): Int {
        if (intent?.action == "hang") { hang(); stopSelf(); return START_NOT_STICKY }
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel("call", "Текущий звонок", NotificationManager.IMPORTANCE_LOW))
        val stop = PendingIntent.getService(this, 2, Intent(this, CallService::class.java).setAction("hang"), PendingIntent.FLAG_IMMUTABLE)
        val show = PendingIntent.getActivity(this, 3, Intent(this, NativeActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        startForeground(24, Notification.Builder(this,"call").setSmallIcon(android.R.drawable.sym_call_outgoing)
            .setContentTitle("Mycel · Звонок").setContentIntent(show).setOngoing(true)
            .addAction(0,"Покинуть звонок",stop).build())
        return START_NOT_STICKY
    }
}
