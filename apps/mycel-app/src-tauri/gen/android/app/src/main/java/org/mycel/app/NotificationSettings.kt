package org.mycel.app

import android.app.NotificationManager
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import androidx.core.app.NotificationCompat

object NotificationSettings {
  private val handler = Handler(Looper.getMainLooper())
  private val testToken = Any()

  @JvmStatic fun openFloating(context: Context) = FloatingMessage.openSettings(context)

  @JvmStatic fun open(context: Context) {
    val packageName = context.packageName
    val intent = if (Build.VERSION.SDK_INT >= 26) {
      Intent(Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS)
        .putExtra(Settings.EXTRA_APP_PACKAGE, packageName)
        .putExtra(Settings.EXTRA_CHANNEL_ID, Push.messageAlertChannel(context))
    } else {
      Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null))
    }
    try {
      context.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    } catch (_: ActivityNotFoundException) {
      val appSettings = if (Build.VERSION.SDK_INT >= 26) {
        Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, packageName)
      } else {
        Intent(Settings.ACTION_SETTINGS)
      }
      context.startActivity(appSettings.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
  }

  @JvmStatic fun test(context: Context): String {
    val c = context.applicationContext
    val nm = c.getSystemService(NotificationManager::class.java)
    if (!nm.areNotificationsEnabled()) return "Android отключил уведомления Mycel."
    val channel = Push.messageAlertChannel(c)
    if (Build.VERSION.SDK_INT >= 26) {
      val importance = nm.getNotificationChannel(channel)?.importance
      if (importance != null && importance < NotificationManager.IMPORTANCE_HIGH &&
        !Push.floatingEnabled(c, channel)) {
        return "Включите всплывающие уведомления в настройках Android или разрешите показ плашек поверх приложений."
      }
    }
    val notice = NotificationCompat.Builder(c, channel)
      .setSmallIcon(R.mipmap.ic_launcher)
      .setContentTitle("Mycel")
      .setContentText("Проверка всплывающего уведомления")
      .setCategory(NotificationCompat.CATEGORY_MESSAGE)
      .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
      .setDefaults(NotificationCompat.DEFAULT_SOUND)
      .setPriority(NotificationCompat.PRIORITY_HIGH)
      .setTimeoutAfter(30_000)
      .build()
    handler.removeCallbacksAndMessages(testToken)
    handler.postAtTime({
      runCatching {
        nm.notify("test-alert", 1, notice)
        if (Push.floatingEnabled(c, channel)) {
          FloatingMessage.show(c, "Mycel", "Проверка всплывающего уведомления", null)
        }
      }
        .onFailure { Log.w("Mycel", "Could not show a test notification", it) }
    }, testToken, SystemClock.uptimeMillis() + 5_000)
    return "Откройте другое приложение или домашний экран. Уведомление придёт через 5 секунд."
  }
}
