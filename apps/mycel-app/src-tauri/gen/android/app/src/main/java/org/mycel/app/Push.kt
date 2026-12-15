package org.mycel.app

import android.app.Application
import android.app.KeyguardManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.media.AudioAttributes
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.os.SystemClock
import android.provider.Settings
import android.service.notification.StatusBarNotification
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.RemoteInput
import androidx.work.Configuration
import androidx.work.Constraints
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.ForegroundInfo
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.OutOfQuotaPolicy
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.Worker
import androidx.work.WorkerParameters
import androidx.work.workDataOf
import com.google.android.gms.common.ConnectionResult
import com.google.android.gms.common.GoogleApiAvailabilityLight
import com.google.firebase.FirebaseApp
import com.google.firebase.FirebaseOptions
import com.google.firebase.messaging.FirebaseMessaging
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import java.io.File
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

/** Initializes Firebase in every process start (also when a push starts the app). */
class MycelApp : Application(), Configuration.Provider {
  override val workManagerConfiguration: Configuration
    get() = Configuration.Builder().build()

  override fun onCreate() {
    super.onCreate()
    // A visible FCM notification can be displayed without opening the UI or
    // reaching onMessageReceived. Register its stable channel first.
    runCatching { Push.prepareChannels(this) }
      .onFailure { Log.w("Mycel", "Could not register notification categories", it) }
    runCatching { Push.init(this) }
      .onFailure { Log.w("Mycel", "Firebase initialization failed", it) }
  }
}

/**
 * FCM wake-ups (DESIGN §7.5): the mailbox sends a content-free push when something new is posted;
 * a node alive in this process pulls at once and notifies with the text; otherwise a remembered space
 * is opened without UI for a few seconds to do the same; without one the phone shows "new message".
 * The token goes to a file the Rust side reads at unlock and registers with the mailbox.
 */
object Push {
  // Firebase project "mycel" (client config, not a secret); set here instead of the google-services plugin.
  fun init(c: Context) {
    if (FirebaseApp.getApps(c).isNotEmpty()) return
    if (!hasGooglePlayServices(c)) return
    FirebaseApp.initializeApp(c, FirebaseOptions.Builder()
      .setProjectId("mycel-30a91")
      .setApplicationId("1:483862917880:android:81cc347ef21fd3b7e6810d")
      .setApiKey("AIzaSyCR3DhlE8EINMQigek2COERljhqt_44dI4")
      .setGcmSenderId("483862917880")
      .build())
  }

  fun hasGooglePlayServices(c: Context): Boolean =
    GoogleApiAvailabilityLight.getInstance().isGooglePlayServicesAvailable(c) == ConnectionResult.SUCCESS

  // These shells drop silent pushes to a closed app; the mailbox sends them a visible one instead.
  val dropsSilentPush = setOf("xiaomi", "redmi", "poco", "huawei", "honor", "oppo", "realme",
    "oneplus", "vivo", "iqoo", "meizu", "zte", "nubia", "lenovo", "motorola", "tecno", "infinix", "itel")

  fun fetchToken(c: Context) {
    if (!hasGooglePlayServices(c)) return
    runCatching {
      val flag = File(c.dataDir, "push_notify")
      if (Build.MANUFACTURER.lowercase() in dropsSilentPush) flag.writeText("1") else flag.delete()
    }
    runCatching {
      init(c)
      FirebaseMessaging.getInstance().token.addOnSuccessListener { save(c, it) }
    }
  }

  fun needsBackgroundPull(c: Context): Boolean =
    !hasGooglePlayServices(c) || !File(c.dataDir, "push_token").exists()

  fun canPollInBackground(c: Context): Boolean =
    needsBackgroundPull(c) && c.getSystemService(NotificationManager::class.java).areNotificationsEnabled()

  fun configureBackgroundPull(c: Context) {
    runCatching {
      val work = WorkManager.getInstance(c)
      if (!canPollInBackground(c)) {
        work.cancelUniqueWork("mycel-background-pull")
        return
      }
      val request = PeriodicWorkRequestBuilder<PullWorker>(15, TimeUnit.MINUTES)
        .setInitialDelay(15, TimeUnit.MINUTES)
        .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
        .setInputData(workDataOf("periodic" to true))
        .build()
      work.enqueueUniquePeriodicWork("mycel-background-pull", ExistingPeriodicWorkPolicy.KEEP, request)
    }.onFailure { Log.w("Mycel", "Could not schedule background checks", it) }
  }

  @Synchronized fun save(c: Context, token: String) {
    val file = File(c.dataDir, "push_token")
    if (runCatching { file.readText() }.getOrNull() == token) return
    val pending = File(c.dataDir, "push_token.tmp")
    pending.writeText(token)
    if (!pending.renameTo(file)) return
    runCatching { tokenChanged(token) }
    configureBackgroundPull(c)
  }

  /** The mailbox's visible "new message" push (FCM shows it as tag/0); the real one replaces it. */
  private const val VISIBLE_PUSH_TAG = "mycel-new"
  private const val NOTE_ID = 2
  private const val SUMMARY_ID = 3
  private const val MESSAGE_ID = 4
  private const val GROUP = "mycel-messages"
  private const val MESSAGE_TAG = "message/"
  private val syncLock = Any()

  @Volatile var visible = false
    private set

  fun setActivityVisible(on: Boolean) {
    visible = on
    runCatching { activityVisibilityChanged(on) }
      .onFailure { Log.w("Mycel", "Could not report activity visibility", it) }
  }

  @JvmStatic fun isForeground(c: Context): Boolean =
    visible && c.getSystemService(PowerManager::class.java).isInteractive &&
      !c.getSystemService(KeyguardManager::class.java).isKeyguardLocked

  @JvmStatic private external fun tokenChanged(token: String)
  @JvmStatic private external fun activityVisibilityChanged(visible: Boolean)

  /** An open space syncs now. 0 = no live node, 1 = success, 2 = timed out. */
  @JvmStatic private external fun wake(): Int
  @JvmStatic private external fun pull(c: Context, root: String, cache: String): Boolean
  @JvmStatic external fun act(root: String, cache: String, space: String, chat: String, message: String, text: String?): Boolean

  private var pendingWake = 0L

  @Synchronized fun receive(c: Context, expedited: Boolean) {
    val wake = SystemClock.elapsedRealtimeNanos()
    pendingWake = wake
    // FCM can lower the priority of future messages when a background wake stays invisible.
    runCatching { notifyNew(c) }
    enqueue(c, expedited, wake)
  }

  @Synchronized fun finishWake(c: Context, wake: Long, success: Boolean) {
    if (wake == 0L || wake != pendingWake) return
    pendingWake = 0L
    if (success) clearWake(c)
  }

  fun enqueue(c: Context, expedited: Boolean, wake: Long = 0) {
    runCatching {
      val request = OneTimeWorkRequestBuilder<PullWorker>()
        .setInputData(workDataOf("wake" to wake))
      if (expedited) request.setExpedited(OutOfQuotaPolicy.RUN_AS_NON_EXPEDITED_WORK_REQUEST)
      WorkManager.getInstance(c).enqueue(request.build())
    }.onFailure { error ->
      Log.w("Mycel", "Could not schedule a notification refresh", error)
    }
  }

  fun sync(c: Context): Boolean = synchronized(syncLock) {
    runCatching {
      System.loadLibrary("mycel_app_lib")
      when (wake()) {
        1 -> return true
        2 -> return false
      }
      pull(c, c.dataDir.path, c.cacheDir.path)
    }.onFailure { Log.w("Mycel", "Could not pull Android message notifications", it) }
      .getOrDefault(false)
  }

  @JvmStatic private fun reportPulled(c: Context, space: String, chat: String, message: String, title: String, text: String) {
    if (title.isEmpty() && text.isEmpty()) removeMessage(c, space, message)
    else show(c, space, chat, message, title, text)
  }

  private fun existing(nm: NotificationManager, id: String): MessageChannels.Existing? {
    if (Build.VERSION.SDK_INT < 26) return null
    return nm.getNotificationChannel(id)?.let {
      MessageChannels.Existing(
        it.id, it.importance, it.sound != null,
        Build.VERSION.SDK_INT >= 29 && it.hasUserSetImportance(),
        Build.VERSION.SDK_INT >= 30 && it.hasUserSetSound(),
      )
    }
  }

  private fun messageChannel(nm: NotificationManager): String = MessageChannels.primary(
    Build.VERSION.SDK_INT,
    existing(nm, MessageChannels.LEGACY),
    existing(nm, MessageChannels.ALERT),
    existing(nm, MessageChannels.ALERT_V2),
  )

  private fun defaultAttributes() = AudioAttributes.Builder()
    .setUsage(AudioAttributes.USAGE_NOTIFICATION)
    .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
    .build()

  private fun channels(c: Context): NotificationManager {
    val nm = c.getSystemService(NotificationManager::class.java)
    if (Build.VERSION.SDK_INT >= 26) {
      val primary = messageChannel(nm)
      if (nm.getNotificationChannel(primary) == null) nm.createNotificationChannel(
        NotificationChannel(primary, "Сообщения", NotificationManager.IMPORTANCE_HIGH).apply {
          setSound(Settings.System.DEFAULT_NOTIFICATION_URI, defaultAttributes())
        }
      )
      if (nm.getNotificationChannel(MessageChannels.WAKE) == null) nm.createNotificationChannel(
        NotificationChannel(MessageChannels.WAKE, "Входящие события", NotificationManager.IMPORTANCE_HIGH).apply {
          setShowBadge(false)
          setSound(Settings.System.DEFAULT_NOTIFICATION_URI, defaultAttributes())
        }
      )
      if (nm.getNotificationChannel("msg-sync") == null) nm.createNotificationChannel(
        NotificationChannel("msg-sync", "Получение сообщений", NotificationManager.IMPORTANCE_MIN).apply {
          setShowBadge(false)
          setSound(null, null)
        }
      )
    }
    return nm
  }

  fun prepareChannels(c: Context) { channels(c) }

  fun messageAlertChannel(c: Context): String = messageChannel(channels(c))

  fun floatingChannel(c: Context, channel: String, create: Boolean = true): String? {
    if (!Settings.canDrawOverlays(c)) return null
    if (Build.VERSION.SDK_INT < 26) return channel
    val nm = c.getSystemService(NotificationManager::class.java)
    val native = nm.getNotificationChannel(channel) ?: return null
    val base = existing(nm, channel) ?: return null
    val choice = MessageChannels.floating(
      Build.VERSION.SDK_INT, base, existing(nm, MessageChannels.FLOATING),
      existing(nm, MessageChannels.FLOATING_V2),
    ) ?: return null
    // Reading diagnostics must not provision an overlay category.
    if (!create) return choice.takeIf { nm.getNotificationChannel(it) != null }
    // Android plays the selected channel and owns the shade entry. Mycel's
    // optional overlay is visual only, never a second ringtone.
    if (nm.getNotificationChannel(choice) == null) nm.createNotificationChannel(
      NotificationChannel(choice, "Сообщения с плашкой Mycel", NotificationManager.IMPORTANCE_DEFAULT)
        .apply { setSound(native.sound, native.audioAttributes ?: defaultAttributes()) }
    )
    return choice
  }

  private fun route(space: String, chat: String, message: String): Uri =
    Uri.Builder().scheme("mycel").authority("notification")
      .appendQueryParameter("space", space).appendQueryParameter("chat", chat)
      .appendQueryParameter("message", message).build()

  private fun open(c: Context, uri: Uri? = null): PendingIntent {
    val intent = Intent(c, MainActivity::class.java)
    if (uri != null) intent.setAction(Intent.ACTION_VIEW).setData(uri)
    return PendingIntent.getActivity(c, 0, intent, PendingIntent.FLAG_IMMUTABLE)
  }

  fun clearFallback(c: Context) {
    val nm = c.getSystemService(NotificationManager::class.java)
    nm.cancel(VISIBLE_PUSH_TAG, 0)
    nm.cancel(NOTE_ID)
    nm.cancel("call", NOTE_ID)
    // 0.2.13 used untagged chat notifications that cannot be matched to a read chat.
    nm.activeNotifications.filter { it.tag == null && it.id in 1000..0x100003E7 }
      .forEach { nm.cancel(it.id) }
  }

  fun foregroundInfo(c: Context): ForegroundInfo {
    channels(c)
    val notification = NotificationCompat.Builder(c, "msg-sync")
      .setSmallIcon(R.mipmap.ic_launcher)
      .setContentTitle("Получение сообщений")
      .setOngoing(true)
      .build()
    return ForegroundInfo(5, notification)
  }

  private fun clearWake(c: Context) {
    c.getSystemService(NotificationManager::class.java).cancel(NOTE_ID)
  }

  private fun notifyNew(c: Context) {
    if (isForeground(c)) return
    channels(c).notify(NOTE_ID, NotificationCompat.Builder(c, MessageChannels.WAKE)
      .setSmallIcon(R.mipmap.ic_launcher)
      .setContentTitle("Mycel")
      .setContentText("Новое сообщение")
      .setCategory(NotificationCompat.CATEGORY_MESSAGE)
      .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
      .setDefaults(NotificationCompat.DEFAULT_ALL)
      .setPriority(NotificationCompat.PRIORITY_HIGH)
      .setAutoCancel(true)
      .setOnlyAlertOnce(true)
      // The content-free wake cannot tell whether this chat is muted.
      .setSilent(true)
      .setContentIntent(open(c))
      .build())
  }

  private data class Preview(val title: CharSequence, val text: CharSequence, val target: PendingIntent?)

  private fun summary(c: Context, nm: NotificationManager, previews: List<Preview>) {
    if (previews.isEmpty()) {
      nm.cancel(SUMMARY_ID)
      return
    }
    val latest = previews.last()
    val style = NotificationCompat.InboxStyle().setSummaryText("Новые сообщения: ${previews.size}")
    previews.takeLast(3).asReversed().forEach { style.addLine("${it.title}: ${it.text}") }
    nm.notify(SUMMARY_ID, NotificationCompat.Builder(c, messageChannel(nm))
      .setSmallIcon(R.mipmap.ic_launcher)
      .setContentTitle(latest.title)
      .setContentText(latest.text)
      .setStyle(style)
      .setGroup(GROUP)
      .setGroupSummary(true)
      .setGroupAlertBehavior(NotificationCompat.GROUP_ALERT_CHILDREN)
      .setCategory(NotificationCompat.CATEGORY_MESSAGE)
      .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
      .setOnlyAlertOnce(true)
      .setContentIntent(latest.target ?: open(c))
      .build())
  }

  // Count only children present in the shade, never the foreground-service notice or a wake hint.
  private fun children(nm: NotificationManager): List<StatusBarNotification> = runCatching {
    nm.activeNotifications
      .filter { it.id == MESSAGE_ID && it.tag?.startsWith(MESSAGE_TAG) == true }
      .sortedBy { it.postTime }
  }.onFailure { Log.w("Mycel", "Could not read active message notifications", it) }
    .getOrDefault(emptyList())

  private fun previews(notes: List<StatusBarNotification>): List<Preview> = notes.mapNotNull {
    if (it.notification.group != GROUP) return@mapNotNull null
    val extras = it.notification.extras
    val title = extras.getCharSequence(Notification.EXTRA_TITLE) ?: return@mapNotNull null
    Preview(title, extras.getCharSequence(Notification.EXTRA_TEXT) ?: "", it.notification.contentIntent)
  }

  private fun tag(space: String, chat: String, message: String) = "$MESSAGE_TAG$space/$chat/$message"

  @JvmStatic @Synchronized fun clearChat(c: Context, space: String, chat: String) {
    FloatingMessage.clearChat(c, space, chat)
    val nm = c.getSystemService(NotificationManager::class.java)
    val prefix = tag(space, chat, "")
    val children = children(nm)
    children.filter { it.tag.startsWith(prefix) }
      .forEach { nm.cancel(it.tag, MESSAGE_ID) }
    summary(c, nm, previews(children.filterNot { it.tag.startsWith(prefix) }))
  }

  @Synchronized fun remove(c: Context, space: String, chat: String, message: String) {
    FloatingMessage.remove(c, space, message)
    val nm = c.getSystemService(NotificationManager::class.java)
    val key = tag(space, chat, message)
    nm.cancel(key, MESSAGE_ID)
    summary(c, nm, previews(children(nm).filterNot { it.tag == key }))
  }

  @JvmStatic @Synchronized fun removeMessage(c: Context, space: String, message: String) {
    FloatingMessage.remove(c, space, message)
    val nm = c.getSystemService(NotificationManager::class.java)
    val (removed, remaining) = children(nm).partition {
      it.tag.startsWith("$MESSAGE_TAG$space/") && it.tag.endsWith("/$message")
    }
    if (removed.isEmpty()) return
    removed.forEach { nm.cancel(it.tag, MESSAGE_ID) }
    summary(c, nm, previews(remaining))
  }

  private var lastVisiblePush: Long? = null

  // Called under the show() lock. A visible FCM alert may have already
  // sounded on msg-wake before the decrypted message became available.
  // Never count the untagged, deliberately silent data-only wake as one.
  private fun consumeVisiblePush(c: Context, nm: NotificationManager): Boolean {
    val replace = runCatching {
      if (Build.VERSION.SDK_INT < 26) return@runCatching false
      val hint = nm.activeNotifications.firstOrNull { it.tag == VISIBLE_PUSH_TAG && it.id == 0 }
        ?: return@runCatching false
      val note = hint.notification
      if (note.channelId != MessageChannels.WAKE ||
        note.groupAlertBehavior == Notification.GROUP_ALERT_SUMMARY ||
        nm.currentInterruptionFilter != NotificationManager.INTERRUPTION_FILTER_ALL) return@runCatching false
      val wake = nm.getNotificationChannel(MessageChannels.WAKE) ?: return@runCatching false
      if (wake.sound == Settings.System.DEFAULT_NOTIFICATION_URI &&
        NotificationSettings.defaultSoundDisabled(c)) return@runCatching false
      MessageChannels.replacesVisibleAlert(
        System.currentTimeMillis() - hint.postTime,
        hint.postTime == lastVisiblePush,
        MessageChannels.Existing(wake.id, wake.importance, wake.sound != null, false, false),
      ).also { if (it) lastVisiblePush = hint.postTime }
    }.getOrDefault(false)
    nm.cancel(VISIBLE_PUSH_TAG, 0)
    return replace
  }

  /** One native child per message lets Android expose a separate direct reply for each. */
  @JvmStatic @Synchronized fun show(c: Context, space: String, chat: String, message: String, title: String, text: String) {
    if (isForeground(c)) return
    val nm = channels(c)
    val replacingAlert = message.isNotEmpty() && consumeVisiblePush(c, nm)
    val uri = route(space, chat, message)
    val target = open(c, uri)
    val channel = if (message.isEmpty()) MessageChannels.WAKE else messageChannel(nm)
    val floating = if (message.isEmpty()) null else runCatching {
      if (FloatingMessage.canShow(c)) floatingChannel(c, channel) else null
    }.onFailure { Log.w("Mycel", "Could not prepare floating message channel", it) }.getOrNull()
    val delivery = floating ?: channel
    val audibleOverlay = floating != null && (Build.VERSION.SDK_INT < 26 ||
      (nm.getNotificationChannel(delivery)?.importance ?: NotificationManager.IMPORTANCE_NONE) >= NotificationManager.IMPORTANCE_DEFAULT)
    // Opting out of a selected channel does not re-route a message through a
    // louder one, and never causes Mycel to paint its content over the OS.
    if (Build.VERSION.SDK_INT >= 26 &&
      nm.getNotificationChannel(delivery)?.importance == NotificationManager.IMPORTANCE_NONE) return
    val b = NotificationCompat.Builder(c, delivery)
      .setSmallIcon(R.mipmap.ic_launcher)
      .setContentTitle(title)
      .setContentText(text)
      .setStyle(NotificationCompat.BigTextStyle().bigText(text))
      .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
      .setAutoCancel(true)
      .setDefaults(NotificationCompat.DEFAULT_ALL)
      .setPriority(if (floating == null) NotificationCompat.PRIORITY_HIGH else NotificationCompat.PRIORITY_DEFAULT)
      .setContentIntent(target)
    if (replacingAlert || (Build.VERSION.SDK_INT >= 26 && floating != null &&
        nm.getNotificationChannel(channel)?.sound == null)) {
      b.setSilent(true)
    }
    if (message.isEmpty()) {
      nm.notify("call", NOTE_ID, b.setCategory(NotificationCompat.CATEGORY_CALL).build())
      clearWake(c)
      return
    }

    val key = tag(space, chat, message)
    fun action(action: String, flag: Int) = PendingIntent.getBroadcast(c, 0,
      Intent(c, ActionReceiver::class.java).setData(uri).setAction(action)
        .putExtra("space", space).putExtra("chat", chat).putExtra("message", message),
      PendingIntent.FLAG_UPDATE_CURRENT or flag)
    val reply = NotificationCompat.Action.Builder(0, "Ответить", action("reply", PendingIntent.FLAG_MUTABLE))
      .addRemoteInput(RemoteInput.Builder("text").setLabel("Ответ на сообщение").build())
      .setSemanticAction(NotificationCompat.Action.SEMANTIC_ACTION_REPLY)
      .setShowsUserInterface(false)
      .build()
    val read = NotificationCompat.Action.Builder(0, "Прочитать чат", action("read", PendingIntent.FLAG_IMMUTABLE))
      .setSemanticAction(NotificationCompat.Action.SEMANTIC_ACTION_MARK_AS_READ)
      .setShowsUserInterface(false)
      .build()
    val children = children(nm)
    val fresh = children.none { it.tag == key }
    nm.notify(key, MESSAGE_ID, b.setGroup(GROUP)
      .setGroupAlertBehavior(NotificationCompat.GROUP_ALERT_CHILDREN)
      .setCategory(NotificationCompat.CATEGORY_MESSAGE)
      .setOnlyAlertOnce(true)
      .setDeleteIntent(action("dismiss", PendingIntent.FLAG_IMMUTABLE))
      .addAction(reply).addAction(read)
      .build())
    if (fresh && audibleOverlay) runCatching {
      FloatingMessage.show(c, title, text, uri)
    }.onFailure { Log.w("Mycel", "Could not request a floating message", it) }
    clearWake(c)
    runCatching {
      summary(c, nm, previews(children.filterNot { it.tag == key }) + Preview(title, text, target))
    }.onFailure { Log.w("Mycel", "Could not update the message notification group", it) }
  }
}

class PullWorker(c: Context, p: WorkerParameters) : Worker(c, p) {
  override fun getForegroundInfo(): ForegroundInfo = Push.foregroundInfo(applicationContext)

  override fun doWork(): Result {
    if (inputData.getBoolean("periodic", false)) {
      if (!Push.isForeground(applicationContext) && Push.canPollInBackground(applicationContext)) Push.sync(applicationContext)
      return Result.success()
    }
    val success = Push.sync(applicationContext)
    if (!success && runAttemptCount == 0) return Result.retry()
    Push.finishWake(applicationContext, inputData.getLong("wake", 0), success)
    return Result.success()
  }
}

/** Reply / Read on a message notification: done without opening the app. */
class ActionReceiver : BroadcastReceiver() {
  override fun onReceive(c: Context, i: Intent) {
    val space = i.getStringExtra("space") ?: return
    val chat = i.getStringExtra("chat") ?: return
    val message = i.getStringExtra("message") ?: return
    if (i.action == "dismiss") {
      Push.remove(c, space, chat, message)
      return
    }
    val text = when (i.action) {
      "reply" -> RemoteInput.getResultsFromIntent(i)?.getCharSequence("text")?.toString()
        ?.trim()?.takeIf { it.isNotEmpty() } ?: return
      "read" -> null
      else -> return
    }
    val done = goAsync()
    thread {
      try {
        val ok = runCatching {
          System.loadLibrary("mycel_app_lib")
          Push.act(c.dataDir.path, c.cacheDir.path, space, chat, message, text)
        }.getOrDefault(false)
        if (ok && text == null) Push.clearChat(c, space, chat)
        if (ok && text != null) Push.remove(c, space, chat, message)
        if (!ok && text != null) Push.show(c, space, chat, message, "Mycel", "Не удалось отправить ответ")
      } finally {
        done.finish()
      }
    }
  }
}

class PushService : FirebaseMessagingService() {
  override fun onNewToken(token: String) = Push.save(this, token)

  override fun onMessageReceived(m: RemoteMessage) {
    val expedited = m.priority == RemoteMessage.PRIORITY_HIGH
    if (!expedited && m.originalPriority == RemoteMessage.PRIORITY_HIGH) {
      Log.w("Mycel", "Firebase lowered the priority of a message wake")
    }
    Push.receive(this, expedited)
  }

  override fun onDeletedMessages() = Push.enqueue(this, false)
}
