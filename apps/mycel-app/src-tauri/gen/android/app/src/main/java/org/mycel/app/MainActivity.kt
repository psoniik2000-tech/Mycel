package org.mycel.app

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.util.Log
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {
  private var requestedNodeService: Boolean? = null
  private val notificationPermission = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
    Push.configureBackgroundPull(this)
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    Multicast.hold(this)
    // Edge-to-edge: keep the WebView clear of the bars, the notch and the keyboard (no adjustResize here).
    ViewCompat.setOnApplyWindowInsetsListener(findViewById<View>(android.R.id.content)) { v, insets ->
      ComposerIme.observe(this, insets)
      val i = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.ime())
      v.setPadding(i.left, i.top, i.right, i.bottom)
      WindowInsetsCompat.CONSUMED
    }
    Push.fetchToken(this)
  }

  override fun dispatchTouchEvent(event: MotionEvent): Boolean {
    if (event.actionMasked == MotionEvent.ACTION_DOWN) ComposerIme.onUserInput()
    return super.dispatchTouchEvent(event)
  }

  override fun dispatchKeyEvent(event: KeyEvent): Boolean {
    if (event.action == KeyEvent.ACTION_DOWN) ComposerIme.onUserInput()
    return super.dispatchKeyEvent(event)
  }

  override fun onResume() {
    super.onResume()
    ComposerIme.resume(this)
    Push.setActivityVisible(true)
    FloatingMessage.dismiss()
    runCatching { Push.clearFallback(this) }
      .onFailure { Log.w("Mycel", "Could not clear old notifications", it) }
    updateNodeService(continuousBackground())
    requestNotifications()
    Push.configureBackgroundPull(this)
  }

  fun continuousBackground(enabled: Boolean? = null): Boolean {
    val prefs = getPreferences(MODE_PRIVATE)
    if (enabled == null) return prefs.getBoolean("continuous_background", false)
    prefs.edit().putBoolean("continuous_background", enabled).apply()
    runOnUiThread {
      if (enabled) requestNotifications(interactive = true)
      updateNodeService(enabled)
    }
    return enabled
  }

  private fun updateNodeService(enabled: Boolean) {
    if (requestedNodeService == enabled) return
    val intent = Intent(this, NodeService::class.java)
    if (!enabled) {
      // A process started by a sticky service can outlive the Activity that requested it.
      stopService(intent)
      requestedNodeService = false
    } else {
      requestedNodeService = runCatching {
        ContextCompat.startForegroundService(this, intent)
      }.onFailure { Log.w("Mycel", "Could not start the background service", it) }.isSuccess
    }
  }

  fun requestNotifications(interactive: Boolean = false): Boolean {
    if (Build.VERSION.SDK_INT < 33 ||
      checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED) return false
    val prefs = getPreferences(MODE_PRIVATE)
    val asked = prefs.getBoolean("asked_notification_permission", false)
    if (asked && !(interactive && shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS))) return false
    prefs.edit().putBoolean("asked_notification_permission", true).apply()
    notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
    return true
  }

  override fun onPause() {
    ComposerIme.pause(this)
    Push.setActivityVisible(false)
    super.onPause()
  }
}
