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
import android.provider.Settings
import android.text.TextUtils
import android.util.Log
import android.view.Display
import android.view.Gravity
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowManager
import android.widget.LinearLayout
import android.widget.TextView
import kotlin.math.roundToInt

object FloatingMessage {
  private data class Preview(val title: String, val text: String, val target: Uri?)
  private val handler = Handler(Looper.getMainLooper())
  private val timeout = Runnable { clear() }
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
      if (!canShow(c)) return@post
      val next = listOf(Preview(title, text, target)) + previews.filterNot { it.target == target }.take(2)
      clear()
      runCatching { attach(c, next) }
        .onFailure { Log.w("Mycel", "Could not show floating message", it) }
    }
  }

  fun dismiss() {
    handler.post { clear() }
  }

  fun remove(context: Context, space: String, message: String) {
    val c = context.applicationContext
    handler.post {
      val remaining = previews.filterNot {
        val target = it.target ?: return@filterNot false
        target.getQueryParameter("space") == space && target.getQueryParameter("message") == message
      }
      if (remaining.size == previews.size) return@post
      clear()
      if (remaining.isNotEmpty() && canShow(c)) runCatching { attach(c, remaining) }
        .onFailure { Log.w("Mycel", "Could not update floating messages", it) }
    }
  }

  private fun clear() {
    handler.removeCallbacks(timeout)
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
      gravity = Gravity.TOP
      setPadding(dp(14), dp(10), dp(6), dp(10))
      background = GradientDrawable().apply {
        setColor(Color.rgb(27, 30, 36))
        setStroke(dp(1), Color.rgb(73, 66, 57))
        cornerRadius = dp(14).toFloat()
      }
      elevation = dp(8).toFloat()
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
    val details = LinearLayout(context).apply {
      orientation = LinearLayout.VERTICAL
      setPadding(0, 0, dp(8), 0)
      addView(line("Mycel", 12f, Color.rgb(232, 163, 61), 1, true))
      for (preview in messages) {
        addView(LinearLayout(context).apply {
          orientation = LinearLayout.VERTICAL
          setPadding(0, dp(4), 0, dp(4))
          addView(line(preview.title, 16f, Color.WHITE, 1, true))
          addView(line(preview.text, 14f, Color.rgb(223, 225, 231), 2, false))
          setOnClickListener {
            if (canShow(c)) {
              val intent = Intent(c, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
              if (preview.target != null) intent.setAction(Intent.ACTION_VIEW).setData(preview.target)
              runCatching { c.startActivity(intent) }
                .onFailure { Log.w("Mycel", "Could not open floating message", it) }
            }
            clear()
          }
        })
      }
    }
    banner.addView(details, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
    banner.addView(TextView(context).apply {
      this.text = "×"
      textSize = 24f
      setTextColor(Color.WHITE)
      gravity = Gravity.CENTER
      contentDescription = "Закрыть уведомление"
      setOnClickListener { clear() }
    }, LinearLayout.LayoutParams(dp(48), dp(48)))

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
    handler.postDelayed(timeout, 6_000)
  }
}
