package org.mycel.app

import android.app.KeyguardManager
import android.app.NotificationManager
import android.content.ActivityNotFoundException
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.hardware.display.DisplayManager
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.provider.Settings
import android.text.TextUtils
import android.util.Log
import android.view.Display
import android.view.Gravity
import android.view.MotionEvent
import android.view.ViewConfiguration
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowManager
import android.widget.LinearLayout
import android.widget.TextView
import kotlin.math.abs
import kotlin.math.roundToInt

/** Distances in physical pixels. Both directions count; a vertical scroll is not a dismissal. */
internal fun dismissSwipe(dx: Float, dy: Float, width: Int, density: Float): Boolean =
  width > 0 && abs(dx) > abs(dy) && abs(dx) >= minOf(width * .26f, 72f * density)

object FloatingMessage {
  private data class Preview(
    val title: String, val text: String, val target: Uri?,
    val until: Long = SystemClock.uptimeMillis() + 6_500,
  )
  private val handler = Handler(Looper.getMainLooper())
  private val timeout = Any()
  private var removeBanner: (() -> Unit)? = null
  private var previews = emptyList<Preview>()

  fun canShow(context: Context): Boolean {
    if (Push.visible || !Settings.canDrawOverlays(context)) return false
    val notifications = context.getSystemService(NotificationManager::class.java)
    return notifications.areNotificationsEnabled() &&
      notifications.currentInterruptionFilter == NotificationManager.INTERRUPTION_FILTER_ALL &&
      context.getSystemService(PowerManager::class.java).isInteractive &&
      !context.getSystemService(KeyguardManager::class.java).isKeyguardLocked
  }

  fun openSettings(context: Context) {
    val action = Settings.ACTION_MANAGE_OVERLAY_PERMISSION
    try {
      context.startActivity(Intent(action, Uri.fromParts("package", context.packageName, null))
        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    } catch (_: ActivityNotFoundException) {
      context.startActivity(Intent(action).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
  }

  fun show(context: Context, title: String, text: String, target: Uri?) {
    val c = context.applicationContext
    handler.post {
      update(c, listOf(Preview(title, text, target)) + previews.filterNot { it.target == target })
    }
  }

  fun dismiss() {
    handler.post { clear() }
  }

  fun remove(context: Context, space: String, message: String) =
    removeWhere(context) { it.getQueryParameter("space") == space && it.getQueryParameter("message") == message }

  fun clearChat(context: Context, space: String, chat: String) =
    removeWhere(context) { it.getQueryParameter("space") == space && it.getQueryParameter("chat") == chat }

  private fun removeWhere(context: Context, match: (Uri) -> Boolean) {
    val c = context.applicationContext
    handler.post {
      val remaining = previews.filterNot { it.target?.let(match) == true }
      if (remaining.size != previews.size) update(c, remaining)
    }
  }

  private fun update(c: Context, cards: List<Preview>) {
    val remaining = cards.filter { it.until > SystemClock.uptimeMillis() }.take(3)
    clear()
    if (remaining.isEmpty() || !canShow(c)) return
    runCatching { attach(c, remaining) }
      .onFailure { Log.w("Mycel", "Could not update floating messages", it) }
  }

  private fun dismissOne(c: Context, preview: Preview) {
    update(c, previews.filterNot { it === preview })
    val uri = preview.target ?: return
    val space = uri.getQueryParameter("space") ?: return
    val chat = uri.getQueryParameter("chat") ?: return
    val message = uri.getQueryParameter("message") ?: return
    // Dismissing does not send a Read receipt, but removes the same entry from the shade.
    runCatching { Push.remove(c, space, chat, message) }
      .onFailure { Log.w("Mycel", "Could not dismiss message notification", it) }
  }

  private fun clear() {
    handler.removeCallbacksAndMessages(timeout)
    removeBanner?.invoke()
    removeBanner = null
    previews = emptyList()
  }

  @Suppress("DEPRECATION")
  private fun attach(c: Context, messages: List<Preview>) {
    val type = if (Build.VERSION.SDK_INT >= 26) WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY
      else WindowManager.LayoutParams.TYPE_PHONE
    val context = if (Build.VERSION.SDK_INT >= 30) {
      val display = c.getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY)
        ?: return
      c.createDisplayContext(display).createWindowContext(type, null)
    } else c
    val manager = context.getSystemService(WindowManager::class.java)
    val metrics = context.resources.displayMetrics
    fun dp(value: Int) = (value * metrics.density).roundToInt()

    val banner = LinearLayout(context).apply {
      orientation = LinearLayout.VERTICAL
      clipChildren = false
      clipToPadding = false
    }
    fun line(label: String, size: Float, color: Int, limit: Int, bold: Boolean) =
      TextView(context).apply {
        text = label
        textSize = size
        setTextColor(color)
        maxLines = limit
        ellipsize = TextUtils.TruncateAt.END
        if (bold) setTypeface(typeface, Typeface.BOLD)
      }
    for (preview in messages) {
      val card = LinearLayout(context).apply {
        gravity = Gravity.CENTER_VERTICAL
        setPadding(dp(15), dp(10), dp(4), dp(10))
        background = GradientDrawable().apply {
          setColor(Color.rgb(27, 30, 36))
          setStroke(dp(1), Color.rgb(73, 66, 57))
          cornerRadius = dp(18).toFloat()
        }
        elevation = dp(6).toFloat()
        addView(LinearLayout(context).apply {
          orientation = LinearLayout.VERTICAL
          addView(line("Mycel", 12f, Color.rgb(245, 185, 91), 1, true))
          addView(line(preview.title, 16f, Color.WHITE, 1, true))
          addView(line(preview.text, 14f, Color.rgb(223, 225, 231), 2, false))
        }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        addView(TextView(context).apply {
          text = "×"
          textSize = 24f
          setTextColor(Color.WHITE)
          gravity = Gravity.CENTER
          contentDescription = "Закрыть уведомление: ${preview.title}"
          setOnClickListener { dismissOne(c, preview) }
        }, LinearLayout.LayoutParams(dp(48), dp(48)))
        setOnClickListener {
          if (canShow(c)) {
            val intent = Intent(c, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            if (preview.target != null) intent.setAction(Intent.ACTION_VIEW).setData(preview.target)
            runCatching { c.startActivity(intent) }
              .onFailure { Log.w("Mycel", "Could not open floating message", it) }
          }
          clear()
        }
      }
      val slop = ViewConfiguration.get(context).scaledTouchSlop
      var x = 0f
      var y = 0f
      var moved = false
      card.setOnTouchListener { view, event ->
        val dx = event.rawX - x
        val dy = event.rawY - y
        when (event.actionMasked) {
          MotionEvent.ACTION_DOWN -> {
            view.animate().cancel()
            x = event.rawX
            y = event.rawY
            moved = false
          }
          MotionEvent.ACTION_MOVE -> {
            moved = moved || abs(dx) > slop || abs(dy) > slop
            if (moved && abs(dx) > abs(dy)) {
              view.translationX = dx
              view.alpha = 1f - (abs(dx) / maxOf(1, view.width)).coerceAtMost(.65f)
            }
          }
          MotionEvent.ACTION_UP -> when {
            dismissSwipe(dx, dy, view.width, metrics.density) -> dismissOne(c, preview)
            !moved && abs(dx) <= slop && abs(dy) <= slop -> view.performClick()
            else -> view.animate().translationX(0f).alpha(1f).setDuration(135).start()
          }
          MotionEvent.ACTION_CANCEL -> view.animate().translationX(0f).alpha(1f).setDuration(135).start()
        }
        true
      }
      banner.addView(card, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, WRAP_CONTENT)
        .apply { bottomMargin = dp(8) })
    }

    val params = WindowManager.LayoutParams(
      minOf(dp(420), metrics.widthPixels - dp(24)), WRAP_CONTENT, type,
      WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL,
      PixelFormat.TRANSLUCENT,
    ).apply {
      gravity = Gravity.TOP or Gravity.CENTER_HORIZONTAL
      y = dp(8)
      setTitle("Mycel")
    }
    val screenOff = object : BroadcastReceiver() {
      override fun onReceive(context: Context, intent: Intent) = clear()
    }
    val off = IntentFilter(Intent.ACTION_SCREEN_OFF)
    if (Build.VERSION.SDK_INT >= 33) c.registerReceiver(screenOff, off, Context.RECEIVER_NOT_EXPORTED)
    else c.registerReceiver(screenOff, off)
    try {
      manager.addView(banner, params)
    } catch (e: Exception) {
      c.unregisterReceiver(screenOff)
      throw e
    }
    removeBanner = {
      c.unregisterReceiver(screenOff)
      runCatching { manager.removeViewImmediate(banner) }
    }
    previews = messages
    // A new message must not reset every previous card's lifetime.
    handler.postAtTime({ update(c, previews) }, timeout, messages.minOf { it.until })
  }
}
