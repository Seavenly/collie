package dev.collie.prototype

import android.animation.ValueAnimator
import android.content.Intent
import android.graphics.Rect
import android.net.Uri
import android.os.BadParcelableException
import android.os.Build
import android.os.Bundle
import android.os.Parcelable
import android.view.KeyEvent
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import dev.rune.RuneActivity
import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.roundToInt

class CollieActivity : RuneActivity() {
    private var web: CollieWebView? = null
    private val reading by lazy { ReadingCache(java.io.File(collieDirectory(this), "reading-v1")) }
    private var activityStarted = false
    private lateinit var alerts: CollieAlerts
    private val updates by lazy { CollieUpdates(this) }
    private val scrollGesture = CollieScrollGesture(::onCollieScrollRelease, ::onCollieScrollSample)
    private var systemBackCallback: Any? = null

    override fun nativeLibraryName(): String = "collie"

    override fun onCreate(savedInstanceState: Bundle?) {
        System.loadLibrary(nativeLibraryName())
        alerts = CollieAlerts(this, ::onCollieAlertEvent)
        setPrivateDirectory(collieDirectory(this).absolutePath)
        setReducedMotion(!ValueAnimator.areAnimatorsEnabled())
        super.onCreate(savedInstanceState)
        runeView.setOnTouchListener { _, event ->
            scrollGesture.observe(event)
            false
        }
        if (Build.VERSION.SDK_INT >= 33) {
            // Register after Rune's default callback so Back reaches its synchronous
            // dispatch with Collie’s navigation context set.
            val callback = OnBackInvokedCallback { dispatchSystemBack() }
            systemBackCallback = callback
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback,
            )
        }
        alerts.activate(intent)
    }

    fun dispatchCollieAlerts(raw: String) {
        if (CollieNotificationDelivery.enqueue(applicationContext, raw)) return
        runOnUiThread { if (!isDestroyed) alerts.dispatch(raw) }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        alerts.activate(intent)
    }

    override fun dispatchViewIntent(intent: Intent?): Boolean {
        if (intent == null || intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) {
            return super.dispatchViewIntent(intent)
        }
        val uri = when (intent.action) {
            Intent.ACTION_VIEW -> {
                val data = intent.data
                if (data?.scheme != "content" || !isHtmlView(intent)) {
                    return super.dispatchViewIntent(intent)
                }
                data
            }
            Intent.ACTION_SEND -> {
                val document = if (intent.type == "text/html") sharedDocument(intent) else null
                if (document == null) return receiveShare(intent)
                document
            }
            Intent.ACTION_SEND_MULTIPLE -> return receiveShare(intent)
            else -> return super.dispatchViewIntent(intent)
        }
        return openHtmlDocument(uri)
    }

    private external fun onCollieShare(text: String, names: String, files: Array<ByteArray>): Boolean

    @Suppress("DEPRECATION")
    private fun receiveShare(intent: Intent): Boolean {
        val context = applicationContext
        val resolver = context.contentResolver
        fun error() = runOnUiThread {
            android.widget.Toast.makeText(context, "Can’t share this item. Choose up to 8 readable files totaling 16 MiB.", android.widget.Toast.LENGTH_LONG).show()
        }
        // Resolve transient content grants off the UI thread. Never interpret
        // an external path or read an ungranted URI with Collie's own access.
        Thread({
            try {
                val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString().orEmpty()
                require(text.length <= 65536 && !text.contains('\u0000'))
                val streams = if (intent.action == Intent.ACTION_SEND_MULTIPLE) {
                    requireNotNull(intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM))
                } else {
                    listOfNotNull(sharedDocument(intent))
                }
                val uris = streams.ifEmpty {
                    val clip = intent.clipData
                    (0 until (clip?.itemCount ?: 0)).mapNotNull { clip?.getItemAt(it)?.uri }
                }
                require(uris.size <= 8 && (uris.isNotEmpty() || text.isNotBlank()))
                val names = JSONArray()
                var remaining = 16 * 1024 * 1024
                val files = uris.mapIndexed { index, uri ->
                    require(uri.scheme == "content")
                    require(context.checkUriPermission(uri, android.os.Process.myPid(), android.os.Process.myUid(),
                        Intent.FLAG_GRANT_READ_URI_PERMISSION) == android.content.pm.PackageManager.PERMISSION_GRANTED)
                    val column = android.provider.OpenableColumns.DISPLAY_NAME
                    val name = runCatching {
                        resolver.query(uri, arrayOf(column), null, null, null)?.use {
                            if (it.moveToFirst()) it.getString(0) else null
                        }
                    }.getOrNull().orEmpty().substringAfterLast('/').filterNot { it.isISOControl() }.take(160)
                    names.put(name.ifBlank { "Attachment ${index+1}" })
                    requireNotNull(resolver.openInputStream(uri)).use { input ->
                        val output = java.io.ByteArrayOutputStream()
                        val buffer = ByteArray(32768)
                        while (true) {
                            val n = input.read(buffer)
                            if (n < 0) break
                            require(n > 0 && n <= remaining)
                            remaining -= n
                            output.write(buffer, 0, n)
                        }
                        require(output.size() > 0)
                        output.toByteArray()
                    }
                }
                if (!onCollieShare(text, names.toString(), files.toTypedArray())) error()
            } catch (_: Exception) {
                error()
            }
        }, "collie-receive-share").start()
        return true
    }

    private fun isHtmlView(intent: Intent): Boolean = try {
        intent.resolveType(contentResolver) == "text/html"
    } catch (_: SecurityException) {
        false
    }

    @Suppress("DEPRECATION")
    private fun sharedDocument(intent: Intent): Uri? = try {
        if (Build.VERSION.SDK_INT >= 33) {
            intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
        } else {
            intent.getParcelableExtra<Parcelable>(Intent.EXTRA_STREAM) as? Uri
        }
    } catch (_: BadParcelableException) {
        null
    }

    private fun openHtmlDocument(uri: Uri?): Boolean {
        if (uri?.scheme != "content") return false
        onCollieWebEvent(JSONObject().put("event", "picked").put("data", uri.toString()).toString())
        return true
    }

    private external fun networkAvailable()
    private external fun setMetered(metered: Boolean, known: Boolean, radio: Int)
    private val network = CollieNetworkMonitor(this, ::networkAvailable, ::setMetered)

    override fun onStart() {
        super.onStart()
        activityStarted = true
        setActivityVisible(true)
        network.start()
        web?.setActivityStarted(true)
    }

    override fun onResume() {
        setReducedMotion(!ValueAnimator.areAnimatorsEnabled())
        super.onResume()
        alerts.resume()
    }

    override fun onPause() {
        scrollGesture.reset()
        alerts.pause()
        super.onPause()
    }

    private external fun onCollieScrollRelease(startX: Float, startY: Float,
        endX: Float, endY: Float, velocityY: Float)
    private external fun onCollieScrollSample(phase: Int, elapsedMs: Long, travelY: Float)

    fun setCollieScrollTracing(value: String) {
        scrollGesture.trace(value == "start")
    }

    // Sample on demand when Settings opens or the user taps Start or Refresh.
    fun collieElapsedSeconds(): Long = android.os.SystemClock.elapsedRealtime() / 1000L

    fun collieNetworkBytes(): Long {
        val uid = android.os.Process.myUid()
        val received = android.net.TrafficStats.getUidRxBytes(uid)
        val sent = android.net.TrafficStats.getUidTxBytes(uid)
        return if (received < 0 || sent < 0) -1L else received + sent
    }

    fun checkCollieUpdates(origin: String) {
        runOnUiThread { if (!isDestroyed && !isFinishing) updates.check(origin) }
    }

    override fun onStop() {
        activityStarted = false
        network.stop()
        setActivityVisible(false)
        web?.setActivityStarted(false)
        super.onStop()
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == CollieAlerts.PERMISSION_REQUEST) alerts.status()
    }

    private fun savedReading() {
        kotlin.concurrent.thread(isDaemon = true, name = "collie-reading-list") {
            val all = reading.library()
            val pages = all.filter { it.file.parentFile?.name == "files" ||
                (it.mime == "text/html" && !it.path.substringBefore('?').endsWith(".interactive.html")) }
            val formatter = java.text.DateFormat.getDateTimeInstance(java.text.DateFormat.SHORT, java.text.DateFormat.SHORT)
            val rows = pages.map {
                val file = it.file.parentFile?.name == "files"
                val name = if (file) it.path.substringAfterLast('/') else Uri.decode(it.path.substringAfterLast('/'))
                val title = if (!file && name == "index.html") it.title else "$name · ${it.title}"
                "$title\n${formatter.format(java.util.Date(it.date))}"
            }.toTypedArray()
            val used = android.text.format.Formatter.formatFileSize(this, all.sumOf { it.file.length() })
            val savings = android.text.format.Formatter.formatFileSize(this, reading.savedBytes())
            runOnUiThread {
                if (isFinishing || isDestroyed) return@runOnUiThread
                val builder = android.app.AlertDialog.Builder(this)
                    .setTitle("Offline reading\n$used stored · $savings saved")
                    .setNegativeButton("Close", null)
                if (rows.isEmpty()) {
                    builder.setMessage("Open a report or preview a file to keep a copy here.")
                } else {
                    builder.setItems(rows) { _, index ->
                        onCollieWebEvent(JSONObject().put("event", "picked")
                            .put("data", "saved:" + pages[index].file.name).toString())
                    }
                }
                if (all.isNotEmpty()) builder.setNeutralButton("Clear copies") { _, _ ->
                    android.app.AlertDialog.Builder(this)
                        .setMessage("Remove offline copies and reset savings on this device? Server files will stay intact.")
                        .setNegativeButton("Cancel", null)
                        .setPositiveButton("Clear") { _, _ ->
                            kotlin.concurrent.thread(name = "collie-clear-reading") { reading.clear() }
                        }.show()
                }
                builder.show()
            }
        }
    }

    fun dispatchCollieWebCommand(raw: String) {
        runOnUiThread {
            if (isDestroyed) return@runOnUiThread
            val operation = JSONObject(raw).optString("op")
            if (operation == "savedReading") {
                savedReading()
            } else if (operation == "chooseFile") {
                startActivityForResult(Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                    type = "text/html"
                    addCategory(Intent.CATEGORY_OPENABLE)
                }, HTML_FILE)
            } else {
                val surface = web ?: CollieWebView(
                    this, ::onCollieWebEvent, ::onCollieWebCover, { runeView.requestFocus() },
                    activityStarted, androidWebViewStartup(this), reading,
                )
                    .also { web = it }
                surface.dispatch(raw)
            }
        }
    }

    @Deprecated("Uses the activity's existing document result dispatch")
    @Suppress("DEPRECATION")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == CollieUpdates.SAVE_APK) {
            updates.saveResult(if (resultCode == RESULT_OK) data?.data else null)
        } else if (requestCode == HTML_FILE && resultCode == RESULT_OK) {
            openHtmlDocument(data?.data)
        }
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        return web?.key(event) == true || super.dispatchKeyEvent(event)
    }

    @Deprecated("Used by Android releases before predictive Back")
    override fun onBackPressed() = dispatchSystemBack()

    private fun dispatchSystemBack() {
        setSystemBackDispatching(true)
        val handled = try {
            runeView.handleBack()
        } finally {
            setSystemBackDispatching(false)
        }
        if (!handled) onUnhandledBack()
    }

    override fun onDestroy() {
        if (Build.VERSION.SDK_INT >= 33) {
            (systemBackCallback as? OnBackInvokedCallback)?.let {
                onBackInvokedDispatcher.unregisterOnBackInvokedCallback(it)
            }
        }
        systemBackCallback = null
        alerts.close()
        network.stop()
        updates.destroy()
        detachCollieHost()
        web?.clear()
        web = null
        super.onDestroy()
    }

    fun dispatchDrawerGestureRegion(raw: String) = runOnUiThread {
        if (isDestroyed || Build.VERSION.SDK_INT < 29) return@runOnUiThread
        if (raw == "null") {
            runeView.systemGestureExclusionRects = emptyList()
            return@runOnUiThread
        }
        val bounds = JSONArray(raw)
        val density = resources.displayMetrics.density
        fun dim(index: Int) = bounds.getDouble(index).toFloat()
        fun px(dp: Float) = (dp * density).roundToInt()
        val left = px(dim(0)).coerceIn(0, runeView.width)
        val right = px(dim(0) + dim(2)).coerceIn(left, runeView.width)
        val top = px(dim(1)).coerceIn(0, runeView.height)
        val bottom = px(dim(1) + dim(3).coerceAtMost(160f)).coerceIn(top, runeView.height)
        val edge = px(dim(4)).coerceIn(0, (right - left) / 2)
        runeView.systemGestureExclusionRects = if (edge > 0 && bottom > top) {
            listOf(Rect(left, top, left + edge, bottom), Rect(right - edge, top, right, bottom))
        } else {
            emptyList()
        }
    }

    fun cryptCollieCredential(name: String, encrypt: Boolean, bytes: ByteArray): ByteArray =
        CollieCredentialCrypto.crypt(name, encrypt, bytes)

    private external fun setActivityVisible(visible: Boolean)
    private external fun setReducedMotion(reduced: Boolean)
    private external fun setSystemBackDispatching(active: Boolean)
    private external fun setPrivateDirectory(path: String)
    private external fun detachCollieHost()
    private external fun onCollieWebEvent(event: String)
    private external fun onCollieWebCover(width: Int, height: Int, rgba: ByteArray)
    private external fun onCollieAlertEvent(event: String)
    external fun prepareCollieAlertService(): Boolean
    external fun cancelCollieAlertServiceStart()

    companion object {
        private const val HTML_FILE = 34197
    }
}
