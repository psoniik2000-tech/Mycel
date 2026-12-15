package org.mycel.app

import android.app.NotificationManager
import android.content.ActivityNotFoundException
import android.content.ComponentName
import android.content.Context
import android.os.PowerManager
import android.content.Intent
import android.media.AudioAttributes
import android.media.AudioManager
import android.media.Ringtone
import android.media.RingtoneManager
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

  private var tone: Ringtone? = null

  /** Foreground messages use the in-app stack, not a second system notification.
   * Follow the same channel, sound, permission, volume and Do Not Disturb settings. */
  @JvmStatic fun foregroundMessage(context: Context): Boolean {
    val c = context.applicationContext
    val nm = c.getSystemService(NotificationManager::class.java)
    if (!Push.isForeground(c) || !nm.areNotificationsEnabled() ||
      nm.currentInterruptionFilter != NotificationManager.INTERRUPTION_FILTER_ALL) return false
    val uri = if (Build.VERSION.SDK_INT >= 26) {
      val channel = nm.getNotificationChannel(Push.messageAlertChannel(c)) ?: return false
      if (channel.importance == NotificationManager.IMPORTANCE_NONE) return false
      if (channel.importance < NotificationManager.IMPORTANCE_DEFAULT) return true
      channel.sound ?: return true
    } else Settings.System.DEFAULT_NOTIFICATION_URI
    val audio = c.getSystemService(AudioManager::class.java)
    if (audio.ringerMode != AudioManager.RINGER_MODE_NORMAL || audio.getStreamVolume(AudioManager.STREAM_NOTIFICATION) == 0) return true
    handler.post {
      if (!Push.isForeground(c) || nm.currentInterruptionFilter != NotificationManager.INTERRUPTION_FILTER_ALL) return@post
      runCatching {
        tone?.stop()
        val next = RingtoneManager.getRingtone(c, uri) ?: return@runCatching
        next.audioAttributes = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_NOTIFICATION).build()
        tone = next
        next.play()
        handler.postDelayed({
          if (tone === next) {
            runCatching { next.stop() }
            tone = null
          }
        }, 2_500)
      }.onFailure { Log.w("Mycel", "Could not play incoming message sound", it) }
    }
    return true
  }

  @JvmStatic fun openFloating(context: Context) = FloatingMessage.openSettings(context)

  private fun vendorShell() = Build.MANUFACTURER.lowercase() in Push.dropsSilentPush

  /** Xiaomi, Huawei, Oppo, Vivo…: a closed app without «Autostart» gets no push at all. */
  @JvmStatic fun vendorStatus(context: Context): String =
    if (!vendorShell()) ""
    else "На этом телефоне (${Build.MANUFACTURER}) система не будит закрытый Mycel, пока ему не разрешён «Автозапуск». " +
      "Включите его и выберите для батареи «Без ограничений» — иначе уведомления придут только при открытом приложении."

  // Each shell hides the switch in its own screen; the first that opens wins.
  private val autostartScreens = listOf(
    "com.miui.securitycenter" to "com.miui.permcenter.autostart.AutoStartManagementActivity",
    "com.huawei.systemmanager" to "com.huawei.systemmanager.startupmgr.ui.StartupNormalAppListActivity",
    "com.huawei.systemmanager" to "com.huawei.systemmanager.optimize.process.ProtectActivity",
    "com.hihonor.systemmanager" to "com.hihonor.systemmanager.startupmgr.ui.StartupNormalAppListActivity",
    "com.coloros.safecenter" to "com.coloros.safecenter.permission.startup.StartupAppListActivity",
    "com.coloros.safecenter" to "com.coloros.safecenter.startupapp.StartupAppListActivity",
    "com.oppo.safe" to "com.oppo.safe.permission.startup.StartupAppListActivity",
    "com.vivo.permissionmanager" to "com.vivo.permissionmanager.activity.BgStartUpManagerActivity",
    "com.iqoo.secure" to "com.iqoo.secure.ui.phoneoptimize.BgStartUpManager",
    "com.meizu.safe" to "com.meizu.safe.permission.SmartBGActivity",
  )

  @JvmStatic fun autostart(context: Context): String {
    handler.post {
      val opened = autostartScreens.any { (pkg, cls) -> start(context, Intent().setComponent(ComponentName(pkg, cls))) }
      if (!opened) start(context, Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)))
    }
    return "Найдите Mycel и включите «Автозапуск». Если экран не открылся — О приложении → Автозапуск."
  }

  @JvmStatic fun battery(context: Context): String {
    handler.post {
      val pm = context.getSystemService(PowerManager::class.java)
      val asked = !pm.isIgnoringBatteryOptimizations(context.packageName) &&
        start(context, Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.fromParts("package", context.packageName, null)))
      // Xiaomi keeps its own «Контроль активности» in the app details as well.
      if (!asked || vendorShell()) start(context, Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)))
    }
    return "Разрешите работу в фоне. На Xiaomi: О приложении → Контроль активности (Батарея) → Нет ограничений."
  }

  /** «notif,battery,vendor» as 0/1 flags for the setup wizard. */
  @JvmStatic fun status(context: Context): String {
    val notif = context.getSystemService(NotificationManager::class.java).areNotificationsEnabled()
    val battery = context.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(context.packageName)
    return "${if (notif) 1 else 0},${if (battery) 1 else 0},${if (vendorShell()) 1 else 0}"
  }

  @JvmStatic fun backgroundStatus(context: Context): String =
    if (!Push.needsBackgroundPull(context)) ""
    else "Пока push через Google Play недоступен, Android проверяет сообщения в фоне примерно каждые 15 минут или реже. Если Mycel выгружен, проверке нужен пароль, запомненный на устройстве."

  @JvmStatic fun backgroundMode(context: Context, state: Int): Boolean =
    (context as? MainActivity)?.continuousBackground(if (state < 0) null else state == 1) ?: false

  @JvmStatic fun open(context: Context) {
    handler.post {
      if ((context as? MainActivity)?.requestNotifications(interactive = true) != true) {
        val quiet = runCatching { quietRoute(context) }.getOrNull()
        // Closed-app pushes have their own settings button; keep the main
        // button useful if only that separate category is muted.
        openSystem(context, quiet?.takeUnless { it == MessageChannels.WAKE })
      }
    }
  }

  @JvmStatic fun openWake(context: Context) {
    handler.post { Push.prepareChannels(context); openSystem(context, MessageChannels.WAKE) }
  }

  // A default URI can still mean "None". Inaccessible is not proof of mute.
  internal fun defaultSoundDisabled(context: Context): Boolean = runCatching {
    RingtoneManager.getActualDefaultRingtoneUri(context, RingtoneManager.TYPE_NOTIFICATION) == null
  }.getOrDefault(false)

  private fun quietRoute(context: Context): String? {
    if (Build.VERSION.SDK_INT < 26) return null
    val nm = context.getSystemService(NotificationManager::class.java)
    if (!nm.areNotificationsEnabled()) return null
    val primary = Push.messageAlertChannel(context)
    val overlay = Push.floatingChannel(context, primary, create = false)
    val defaultSilent by lazy { defaultSoundDisabled(context) }
    fun state(id: String): MessageChannels.Existing? {
      val c = nm.getNotificationChannel(id) ?: return null
      val sound = c.sound != null && (c.sound != Settings.System.DEFAULT_NOTIFICATION_URI || !defaultSilent)
      return MessageChannels.Existing(id, c.importance, sound, false, false)
    }
    return MessageChannels.quietRoute(
      state(primary) ?: return primary, overlay?.let(::state), state(MessageChannels.WAKE),
    )
  }

  @JvmStatic fun soundStatus(context: Context): String {
    val nm = context.getSystemService(NotificationManager::class.java)
    if (!nm.areNotificationsEnabled()) return "Уведомления Mycel отключены в Android."
    if (nm.currentInterruptionFilter != NotificationManager.INTERRUPTION_FILTER_ALL) {
      return "Режим «Не беспокоить» может заглушать уведомления Mycel."
    }
    when (quietRoute(context)) {
      MessageChannels.FLOATING, MessageChannels.FLOATING_V2 ->
        return "Плашки Mycel без звука. Нажмите «Звук и баннеры» и проверьте категорию «Сообщения с плашкой Mycel»."
      MessageChannels.WAKE ->
        return "Закрытый Mycel получает события без звука. Проверьте «Звук уведомлений закрытого Mycel»."
      null -> Unit
      else -> return "Категория «Сообщения» отключена или настроена без звука в Android."
    }
    val am = context.getSystemService(AudioManager::class.java)
    if (am.ringerMode != AudioManager.RINGER_MODE_NORMAL || am.getStreamVolume(AudioManager.STREAM_NOTIFICATION) == 0) {
      return "Системный режим или громкость уведомлений сейчас отключает звук."
    }
    return ""
  }

  private fun openSystem(context: Context, only: String? = null) {
    val details = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null))
    if (Build.VERSION.SDK_INT >= 26) {
      val app = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
        .putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
      val channel = only ?: Push.messageAlertChannel(context)
      val nm = context.getSystemService(NotificationManager::class.java)
      // Xiaomi's Floating notifications switch applies to the whole app.
      if ((only != null || !Build.MANUFACTURER.equals("Xiaomi", ignoreCase = true)) && nm.areNotificationsEnabled() &&
        start(context, Intent(Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS)
          .putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
          .putExtra(Settings.EXTRA_CHANNEL_ID, channel))) return
      if (start(context, app)) return
    }
    if (!start(context, details)) start(context, Intent(Settings.ACTION_SETTINGS))
  }

  private fun start(context: Context, intent: Intent): Boolean =
    try {
      context.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
      true
    } catch (_: ActivityNotFoundException) {
      false
    } catch (_: SecurityException) {
      false
    }

  @JvmStatic fun test(context: Context): String {
    val c = context.applicationContext
    val nm = c.getSystemService(NotificationManager::class.java)
    if (!nm.areNotificationsEnabled()) {
      open(context)
      return "Разрешите уведомления Mycel и запустите проверку снова."
    }
    val channel = Push.messageAlertChannel(c)
    if (Build.VERSION.SDK_INT >= 26 &&
      nm.getNotificationChannel(channel)?.importance == NotificationManager.IMPORTANCE_NONE) {
      return "Включите категорию «Сообщения» в настройках уведомлений Android."
    }
    handler.removeCallbacksAndMessages(testToken)
    handler.postAtTime({
      runCatching {
        val delivery = if (FloatingMessage.canShow(c)) Push.floatingChannel(c, channel) ?: channel else channel
        val notice = NotificationCompat.Builder(c, delivery)
          .setSmallIcon(R.mipmap.ic_launcher)
          .setContentTitle("Mycel")
          .setContentText("Проверка системного уведомления")
          .setCategory(NotificationCompat.CATEGORY_MESSAGE)
          .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
          .setDefaults(NotificationCompat.DEFAULT_SOUND)
          .setPriority(NotificationCompat.PRIORITY_HIGH)
          .setTimeoutAfter(30_000)
        if (Build.VERSION.SDK_INT >= 26 && delivery != channel &&
          nm.getNotificationChannel(channel)?.sound == null) notice.setSilent(true)
        nm.notify("test-alert", 1, notice.build())
      }
        .onFailure { Log.w("Mycel", "Could not show a test notification", it) }
    }, testToken, SystemClock.uptimeMillis() + 5_000)
    return "Откройте другое приложение или домашний экран. Уведомление придёт через 5 секунд."
  }
}
