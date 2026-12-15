package org.mycel.app

import android.content.Context
import android.view.inputmethod.InputMethodManager
import android.webkit.WebView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import java.lang.ref.WeakReference

/** Keep the WebView focused while hiding the IME. Never force it over another app. */
object ComposerIme {
  @Volatile private var active = WeakReference<MainActivity>(null)
  @Volatile private var shown = false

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

  // The WebView establishes its input connection asynchronously after JS focus().
  // A queued request must not outlive the foreground activity or its focused editor.
  @JvmStatic fun request(show: Boolean): Boolean {
    val token = active
    val activity = token.get() ?: return false
    activity.runOnUiThread {
      if (active !== token) return@runOnUiThread
      val editor = activity.currentFocus as? WebView ?: return@runOnUiThread
      editor.post {
        if (active !== token || activity.isFinishing || activity.isDestroyed ||
          !activity.hasWindowFocus() || !editor.isAttachedToWindow || !editor.hasFocus()) return@post
        val imm = activity.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        if (show) imm.showSoftInput(editor, 0) else imm.hideSoftInputFromWindow(editor.windowToken, 0)
      }
    }
    return true // Request queued, not an assertion that the IME became visible.
  }
}
