package org.mycel.app

import android.content.Context
import android.view.inputmethod.InputMethodManager
import android.webkit.WebView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import java.lang.ref.WeakReference

/** Keep the WebView focused while hiding the IME. Never force it over another app. */
object ComposerIme {
  @Volatile private var active = WeakReference<MainActivity>(null)
  @Volatile private var shown = false
  @Volatile private var interaction = 0L

  // Called on the main thread. A later tap or key owns keyboard visibility.
  fun onUserInput() { interaction++ }

  fun resume(activity: MainActivity) {
    active = WeakReference(activity)
    val root = activity.window.decorView
    ViewCompat.getRootWindowInsets(root)?.let { observe(activity, it) }
    ViewCompat.requestApplyInsets(root)
  }

  fun pause(activity: MainActivity) {
    if (active.get() !== activity) return
    active = WeakReference(null)
    update(false)
  }

  fun observe(activity: MainActivity, insets: WindowInsetsCompat) {
    if (active.get() === activity) update(insets.isVisible(WindowInsetsCompat.Type.ime()))
  }

  private fun update(value: Boolean) {
    if (value == shown) return
    shown = value
    visibilityChanged(value)
  }

  @JvmStatic private external fun visibilityChanged(visible: Boolean)
  @JvmStatic fun visible(): Boolean = shown

  // Chromium may queue a show while it completes a tap on the WebView.
  // Dispatch after that frame, not synchronously in the input callback.
  @JvmStatic fun request(show: Boolean): Boolean {
    val token = active
    val activity = token.get() ?: return false
    val epoch = interaction
    activity.runOnUiThread {
      if (active !== token || interaction != epoch) return@runOnUiThread
      val editor = activity.currentFocus as? WebView ?: return@runOnUiThread
      val request = ++interaction
      fun current(): Boolean =
        active === token && interaction == request && !activity.isFinishing &&
          !activity.isDestroyed && activity.hasWindowFocus() && editor.isAttachedToWindow &&
          editor.hasFocus() && editor.windowToken != null

      editor.postOnAnimation {
        if (!current()) return@postOnAnimation
        val imm = activity.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        val ime = WindowInsetsCompat.Type.ime()
        if (show) {
          // No forced flags, no delayed re-open: Android may prefer a hardware keyboard.
          imm.showSoftInput(editor, 0)
        } else {
          WindowCompat.getInsetsController(activity.window, editor).hide(ime)
          // A pending Chromium show can win the transition. Reconcile it once,
          // but never cross a fresh user action, backgrounding or loss of focus.
          editor.postDelayed({
            if (current() && ViewCompat.getRootWindowInsets(editor)?.isVisible(ime) == true) {
              imm.hideSoftInputFromWindow(editor.windowToken, 0)
            }
          }, 240L)
        }
      }
    }
    return true // Request queued, not an assertion that the IME became visible.
  }
}
