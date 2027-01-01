package org.mycel.app

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.provider.OpenableColumns
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat.Type
import androidx.core.view.WindowCompat
import com.google.androidgamesdk.GameActivity
import java.io.File

class NativeActivity : GameActivity() {
    companion object { init { System.loadLibrary("mycel_native") } }
    fun installUpdate(path: String): Boolean = runCatching {
        val apk = File(path).canonicalFile
        require(apk.parentFile == File(cacheDir, "updates").canonicalFile && apk.extension == "apk")
        val info = packageManager.getPackageArchiveInfo(apk.path, 0)
        require(info?.packageName == packageName)
        if (!packageManager.canRequestPackageInstalls()) {
            startActivity(Intent(android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, android.net.Uri.parse("package:$packageName")))
            return false
        }
        val uri = androidx.core.content.FileProvider.getUriForFile(this, "$packageName.playback", apk)
        startActivity(Intent(Intent.ACTION_VIEW).setDataAndType(uri, "application/vnd.android.package-archive").addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION))
    }.isSuccess
    fun openVideo(path: String): Boolean = runCatching {
        val src = File(path)
        val cache = File(cacheDir, "playback").apply { mkdirs() }
        val now = System.currentTimeMillis()
        cache.listFiles()?.filter { now - it.lastModified() > 86400000 }?.forEach { it.delete() }
        val video = File(cache, src.name)
        if (!video.isFile || video.length() != src.length()) src.copyTo(video, true)
        val uri = androidx.core.content.FileProvider.getUriForFile(this, "$packageName.playback", video)
        startActivity(Intent(Intent.ACTION_VIEW).setDataAndType(uri, "video/*").addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION))
    }.isSuccess
    fun openBrowser(link: String): Boolean {
        val uri = android.net.Uri.parse(link)
        if (uri.scheme != "https" && uri.scheme != "http") return false
        return runCatching { startActivity(Intent(Intent.ACTION_VIEW, uri)) }.isSuccess
    }
    private external fun back()
    private external fun imeVisible(visible: Boolean)
    // Route hardware and three-button Back through the same callback as gestures
    // before GameActivity can forward the key to its native input queue.
    override fun dispatchKeyEvent(event: android.view.KeyEvent): Boolean {
        if (event.keyCode != android.view.KeyEvent.KEYCODE_BACK) return super.dispatchKeyEvent(event)
        if (event.action == android.view.KeyEvent.ACTION_UP && !event.isCanceled) {
            onBackPressedDispatcher.onBackPressed()
        }
        return true
    }
    fun backgroundWindow() = runOnUiThread { moveTaskToBack(true) }
    override fun onCreate(state: android.os.Bundle?) {
        super.onCreate(state)
        onBackPressedDispatcher.addCallback(this, object : androidx.activity.OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                val decor = window.decorView
                if (ViewCompat.getRootWindowInsets(decor)?.isVisible(Type.ime()) == true) {
                    WindowCompat.getInsetsController(window, decor).hide(Type.ime())
                } else {
                    back()
                }
            }
        })
        WindowCompat.setDecorFitsSystemWindows(window, false)
        val content = findViewById<android.view.View>(android.R.id.content)
        ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
            imeVisible(insets.isVisible(Type.ime()))
            val safe = insets.getInsets(Type.systemBars() or Type.displayCutout() or Type.ime())
            view.setPadding(safe.left, safe.top, safe.right, safe.bottom)
            insets
        }
        ViewCompat.requestApplyInsets(content)
        Multicast.hold(this)
        Push.fetchToken(this)
        consume(intent)
    }
    private external fun notification(space: String, chat: String)
    private external fun inviteLink(value: String)
    private fun consume(intent: Intent?) {
        val uri = intent?.data ?: return
        if (uri.scheme != "mycel") return
        if (uri.host == "notification") {
            val space = uri.getQueryParameter("space") ?: return
            val chat = uri.getQueryParameter("chat") ?: return
            notification(space, chat)
        } else if (uri.host in setOf("invite", "contact", "device", "join")) {
            inviteLink(uri.toString())
        }
        intent.data = null
    }
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        consume(intent)
    }
    private var running: Boolean? = null
    fun background(value: Int): Boolean {
        val prefs = getPreferences(MODE_PRIVATE)
        val enabled = if (value < 0) prefs.getBoolean("continuous_background", false) else value == 1
        if (value >= 0) {
            prefs.edit().putBoolean("continuous_background",enabled).apply()
            runOnUiThread { updateService(enabled) }
        }
        return enabled
    }
    private fun updateService(enabled: Boolean) {
        if (running == enabled) return
        val intent = Intent(this, NodeService::class.java)
        running = if (!enabled) { stopService(intent); false }
            else runCatching { startForegroundService(intent) }.isSuccess
    }
    fun notificationSettings() = runOnUiThread {
        startActivity(Intent(android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS)
            .putExtra(android.provider.Settings.EXTRA_APP_PACKAGE, packageName))
    }
    override fun onResume() {
        super.onResume()
        Push.setActivityVisible(true)
        FloatingMessage.dismiss()
        runCatching { Push.clearFallback(this) }
        updateService(background(-1))
        val prefs = getPreferences(MODE_PRIVATE)
        if (android.os.Build.VERSION.SDK_INT >= 33 && !prefs.getBoolean("notifications_asked",false) &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            prefs.edit().putBoolean("notifications_asked",true).apply()
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS),96)
        }
        Push.configureBackgroundPull(this)
    }
    override fun onPause() {
        Push.setActivityVisible(false)
        super.onPause()
    }
    private external fun document(token: Long, path: String, fd: Int)
    private external fun cameraReady(token: Long)
    private var calling = false
    fun callService(on: Boolean) = runOnUiThread {
        calling = on
        val intent = Intent(this, CallService::class.java)
        if (!calling) stopService(intent)
        else if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
            try { startForegroundService(intent) } catch (_: IllegalStateException) { }
        }
    }
    fun copy(value: String) = runOnUiThread {
        getSystemService(android.content.ClipboardManager::class.java).setPrimaryClip(android.content.ClipData.newPlainText("Mycel",value))
    }
    private var videoToken = 0L
    private var askingVideoWithMic = false
    private external fun cameraDenied(token: Long)
    fun clipPermissions(token: Long) = runOnUiThread {
        videoToken = token
        val missing = arrayOf(Manifest.permission.CAMERA, Manifest.permission.RECORD_AUDIO).filter {
            checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED
        }
        if (missing.isEmpty()) cameraReady(token) else requestPermissions(missing.toTypedArray(), 97)
    }
    fun video(screen: Boolean, token: Long) = runOnUiThread {
        videoToken = token
        if (screen) {
            val m = getSystemService(android.media.projection.MediaProjectionManager::class.java)
            startActivityForResult(m.createScreenCaptureIntent(), 94)
        } else if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            cameraReady(token)
        } else {
            // Android drops a second simultaneous permission dialog. A first video
            // call needs a single request, even if the microphone is still locked.
            val both = calling && !micGranted()
            askingVideoWithMic = both
            if (both) askingMic = true
            requestPermissions(if (both) arrayOf(Manifest.permission.CAMERA, Manifest.permission.RECORD_AUDIO)
                else arrayOf(Manifest.permission.CAMERA), 95)
        }
    }
    fun stopProjection() { stopService(Intent(this, ProjectionService::class.java)) }
    override fun onRequestPermissionsResult(code: Int, permissions: Array<out String>, results: IntArray) {
        super.onRequestPermissionsResult(code, permissions, results)
        if (code == 96) Push.configureBackgroundPull(this)
        if (code == 91 || code == 95 || code == 97) {
            askingMic = false
            askingVideoWithMic = false
            if (calling && micGranted()) callService(true)
        }
        if (code == 95 || code == 97) {
            if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED &&
                (code != 97 || micGranted())) cameraReady(videoToken)
            else cameraDenied(videoToken)
        }
    }
    private var pending = 0L
    @Volatile private var askingMic = false
    private fun micGranted() = checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
    fun micStatus(): Int = if (micGranted()) 1 else if (askingMic) 0 else -1
    fun microphone() {
        if (micGranted() || askingMic) return
        askingMic = true
        runOnUiThread {
            if (micGranted()) askingMic = false
            else if (!askingVideoWithMic) requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), 91)
        }
    }
    private var allowMultiple = false
    fun choose(save: Boolean, multiple: Boolean, token: Long, title: String) = runOnUiThread {
        pending = token
        allowMultiple = multiple
        val i = Intent(if (save) Intent.ACTION_CREATE_DOCUMENT else Intent.ACTION_OPEN_DOCUMENT)
        i.addCategory(Intent.CATEGORY_OPENABLE)
        i.type = "*/*"
        if (multiple) i.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        if (save) i.putExtra(Intent.EXTRA_TITLE, title)
        try { startActivityForResult(i, if (save) 93 else 92) }
        catch (_: Exception) { document(token, "", -1); pending = 0L }
    }
    override fun onActivityResult(code: Int, result: Int, data: Intent?) {
        super.onActivityResult(code, result, data)
        if (code == 94) {
            if (result == RESULT_OK && data != null) {
                try { startForegroundService(Intent(this, ProjectionService::class.java).putExtra("data", data).putExtra("token", videoToken)) }
                catch (_: Exception) { cameraDenied(videoToken) }
            } else cameraDenied(videoToken)
            return
        }
        if (code != 92 && code != 93) return
        val token = pending
        pending = 0L
        val multiple = allowMultiple
        val uris = if (multiple && data?.clipData != null) {
            val clip = requireNotNull(data.clipData)
            (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri }.distinct()
        } else listOfNotNull(data?.data)
        if (result != RESULT_OK || uris.isEmpty()) { document(token, "", -1); return }
        Thread {
            val copies = mutableListOf<File>()
            try {
                require(uris.size <= 50)
                if (code == 93) {
                    val fd = requireNotNull(contentResolver.openFileDescriptor(uris.first(), "w")).detachFd()
                    document(token, "", fd)
                } else {
                    for (uri in uris) {
                        val display = contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
                            if (it.moveToFirst()) it.getString(0) else null
                        } ?: "file"
                        val name = File(display).name.take(120).takeUnless { it.isBlank() || it == "." || it == ".." } ?: "file"
                        val dir = java.nio.file.Files.createTempDirectory(cacheDir.toPath(), "share").toFile()
                        val file = File(dir, name)
                        copies.add(file)
                        requireNotNull(contentResolver.openInputStream(uri)).use { input ->
                            file.outputStream().use { out -> input.copyTo(out) }
                        }
                    }
                    val result = if (multiple) org.json.JSONArray(copies.map { it.path }).toString() else copies.first().path
                    document(token, result, -1)
                }
            } catch (_: Exception) {
                copies.forEach { it.delete(); it.parentFile?.delete() }
                document(token, "", -1)
                runOnUiThread { android.widget.Toast.makeText(this, "Не удалось открыть файлы. Выберите до 50 файлов.", android.widget.Toast.LENGTH_LONG).show() }
            }
        }.start()
    }
}
