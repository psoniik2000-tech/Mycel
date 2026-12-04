package org.mycel.app

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat

/** Android drops incoming multicast without it: LAN peers over mDNS (DESIGN §6.2). Held for the process lifetime. */
object Multicast {
  private var lock: WifiManager.MulticastLock? = null

  @Synchronized fun hold(ctx: Context) {
    if (lock != null) return
    lock = runCatching {
      ctx.applicationContext.getSystemService(WifiManager::class.java)
        .createMulticastLock("mycel-mdns").apply { setReferenceCounted(false); acquire() }
    }.onFailure { Log.w("Mycel", "No multicast lock", it) }.getOrNull()
  }
}

/** Keeps the process (and the Rust node in it) alive while the app is in the background (DESIGN §7.5). */
class NodeService : Service() {
  companion object {
    /** The service channel is separate from incoming-message badges. */
    const val CHANNEL = "node-background"
  }

  override fun onCreate() {
    super.onCreate()
    Multicast.hold(this)
  }

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    if (runCatching { showForegroundNotification() }
        .onFailure { Log.w("Mycel", "Could not run the background service", it) }.isFailure) {
      stopSelf(startId)
      return START_NOT_STICKY
    }
    // Android restricts launching an Activity from the background. Recover mail without a window.
    if (intent == null) Push.enqueue(this, false)
    return START_STICKY
  }

  private fun showForegroundNotification() {
    if (Build.VERSION.SDK_INT >= 26) {
      getSystemService(NotificationManager::class.java).createNotificationChannel(
        NotificationChannel(CHANNEL, "Связь в фоне", NotificationManager.IMPORTANCE_MIN).apply {
          setShowBadge(false)
        })
    }
    val open = PendingIntent.getActivity(
      this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
    val n = NotificationCompat.Builder(this, CHANNEL)
      .setSmallIcon(R.mipmap.ic_launcher)
      .setContentTitle("Mycel на связи")
      .setContentText("Получает сообщения в фоне")
      .setOngoing(true)
      .setContentIntent(open)
      .build()
    val type = if (Build.VERSION.SDK_INT >= 34) ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING else 0
    ServiceCompat.startForeground(this, 1, n, type)
  }
}
