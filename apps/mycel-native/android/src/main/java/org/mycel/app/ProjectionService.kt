package org.mycel.app

import android.app.*
import android.content.Intent
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.Handler
import android.os.Looper

class ProjectionService : Service() {
    private external fun ready(token: Long, projection: MediaProjection, width: Int, height: Int, dpi: Int): Boolean
    private external fun stopped()
    private var current: MediaProjection? = null
    override fun onBind(intent: Intent?) = null
    override fun onStartCommand(intent: Intent?, flags: Int, id: Int): Int {
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel("projection", "Демонстрация экрана", NotificationManager.IMPORTANCE_LOW))
        val stop = PendingIntent.getService(this, 1, Intent(this, ProjectionService::class.java).setAction("stop"), PendingIntent.FLAG_IMMUTABLE)
        startForeground(23, Notification.Builder(this,"projection").setSmallIcon(android.R.drawable.ic_menu_view)
            .setContentTitle("Mycel показывает экран").setOngoing(true).addAction(0,"Завершить",stop).build())
        val data = intent?.getParcelableExtra<Intent>("data")
        if (data == null) { stopSelf(); return START_NOT_STICKY }
        try {
            val p = requireNotNull(getSystemService(MediaProjectionManager::class.java).getMediaProjection(Activity.RESULT_OK,data))
            current = p
            p.registerCallback(object: MediaProjection.Callback() {
                override fun onStop() { stopSelf() }
            }, Handler(Looper.getMainLooper()))
            val d = resources.displayMetrics
            if (!ready(intent.getLongExtra("token",0L),p,d.widthPixels,d.heightPixels,d.densityDpi)) stopSelf()
        } catch (_: Exception) { stopSelf() }
        return START_NOT_STICKY
    }
    override fun onDestroy() {
        stopped()
        current?.stop()
        current = null
        super.onDestroy()
    }
}
