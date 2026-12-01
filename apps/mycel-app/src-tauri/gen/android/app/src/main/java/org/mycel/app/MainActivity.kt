package org.mycel.app

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.util.Log
import android.view.View
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {
  private var requestedNodeService = false
  private val notificationPermission = registerForActivityResult(ActivityResultContracts.RequestPermission()) {}

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    // Edge-to-edge: keep the WebView clear of the bars, the notch and the keyboard (no adjustResize here).
    ViewCompat.setOnApplyWindowInsetsListener(findViewById<View>(android.R.id.content)) { v, insets ->
      val i = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.ime())
      v.setPadding(i.left, i.top, i.right, i.bottom)
      WindowInsetsCompat.CONSUMED
    }
    Push.fetchToken(this)
  }

  override fun onResume() {
    super.onResume()
    Push.visible = true
    FloatingMessage.dismiss()
    runCatching { Push.clearFallback(this) }
      .onFailure { Log.w("Mycel", "Could not clear old notifications", it) }
    if (!requestedNodeService) {
      requestedNodeService = runCatching {
        ContextCompat.startForegroundService(this, Intent(this, NodeService::class.java))
      }.onFailure { Log.w("Mycel", "Could not start the background service", it) }.isSuccess
    }
    if (Build.VERSION.SDK_INT >= 33 &&
      checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
      val prefs = getPreferences(MODE_PRIVATE)
      if (!prefs.getBoolean("asked_notification_permission", false)) {
        prefs.edit().putBoolean("asked_notification_permission", true).apply()
        notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
      }
    }
  }

  override fun onPause() {
    Push.visible = false
    super.onPause()
  }
}
