package dev.collie.prototype

import android.content.Context
import android.util.Base64
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import org.json.JSONObject
import java.security.SecureRandom
import java.util.UUID

private fun ByteArray.encode() = Base64.encodeToString(this, Base64.NO_WRAP)
private fun String.decode() = Base64.decode(this, Base64.NO_WRAP)

private fun Context.store() = getSharedPreferences("collie-push", Context.MODE_PRIVATE)
private fun Context.devices(): JSONObject {
    val encrypted = store().getString("devices", null) ?: return JSONObject()
    return JSONObject(String(CollieCredentialCrypto.crypt("push", false, encrypted.decode())))
}

internal class ColliePush(
    activity: CollieActivity,
    private val emit: (String) -> Unit,
    private val changed: (Boolean) -> Unit,
) {
    private val app = activity.applicationContext
    private var allEligible = false
    private var request = ""
    private var current = ""
    private var failure = ""
    private var statuses = JSONObject()
    private var home = false
    private var renewed = app.store().getLong("renewed", 0L)
    private var lastTry = 0L
    var ready = false
        private set

    private fun scope(feed: JSONObject) = feed.getString("scope")
    private fun deliveryMode(device: JSONObject) =
        if (device.optBoolean("relayed") || device.optString("homeScope").isNotEmpty()) "relay" else "direct"

    private fun health(feed: JSONObject) = app.store().getBoolean("health." + scope(feed), false)
    private fun choice(feed: JSONObject) = "relay." + scope(feed)
    private fun opted(feed: JSONObject) = app.store().getString(choice(feed), "").orEmpty()

    fun delivery(feeds: JSONObject): String {
        val rows = org.json.JSONArray()
        for (id in feeds.keys().asSequence().sorted()) {
            val feed = feeds.getJSONObject(id)
            val selected = opted(feed).isNotEmpty()
            val mode = when {
                !feed.optBoolean("hq") -> "Needs Collie Server"
                request.isNotEmpty() -> "Connecting…"
                statuses.optString(id) == "direct" -> "Direct push"
                statuses.optString(id) == "relay" -> "Personal relay"
                selected -> "Relay pending"
                else -> "In-app only"
            }
            rows.put(JSONObject().put("id", id).put("scope", scope(feed))
                .put("name", feed.optString("label").ifBlank { if (id.isEmpty()) "Home" else "Server" })
                .put("mode", mode).put("selected", selected)
                .put("health", health(feed)).put("pushActive", statuses.has(id))
                .put("choice", CollieAlertDeliveryState.offerRelay(id.isEmpty(), selected, home,
                    feed.optBoolean("hq"), request.isNotEmpty(), statuses.has(id))))
        }
        val note = when {
            app.store().getStringSet("revocations", emptySet()).orEmpty().isNotEmpty() -> "Removal pending. Reconnect Home to retry."
            request.isNotEmpty() -> ""
            else -> failure
        }
        return JSONObject().put("rows", rows).put("note", note).toString()
    }

    val canRetry: Boolean get() = request.isEmpty() && (!ready || pendingRemovals().isNotEmpty())

    fun retry() { if (canRetry) { current = ""; renewed = 0L } }

    fun close() { request = "" }

    fun resume() {
        val now = System.currentTimeMillis()
        if (now - lastTry > 60000 && (!ready || now - renewed > 86400000L || storeChanged() ||
                pendingRemovals().isNotEmpty())) current = ""
    }

    private fun storeChanged() = app.store().getBoolean("refresh", false)
    private fun pendingRemovals() = app.store().getStringSet("revocations", emptySet()).orEmpty().toMutableSet()

    fun toggle(feeds: JSONObject, command: JSONObject) {
        val id = command.getString("id")
        val feed = feeds.optJSONObject(id) ?: return
        if (scope(feed) != command.getString("scope")) return
        if (command.optString("op") == "healthChoice") {
            if (!statuses.has(id) && !health(feed)) return
            app.store().edit().putBoolean("health." + scope(feed), !health(feed))
                .putBoolean("refresh", true).apply()
            current = ""
            return
        }
        if (id.isEmpty()) return
        val edit = app.store().edit()
        if (opted(feed).isNotEmpty()) edit.remove(choice(feed))
        else {
            if (!CollieAlertDeliveryState.offerRelay(false, false, home, feed.optBoolean("hq"),
                    request.isNotEmpty(), statuses.has(id))) return
            edit.putString(choice(feed), scope(feeds.optJSONObject("") ?: return))
        }
        edit.apply()
        current = ""
    }

    private fun save(devices: JSONObject) {
        val encoded = CollieCredentialCrypto.crypt("push", true, devices.toString().toByteArray()).encode()
        check(app.store().edit().putString("devices", encoded).commit())
    }

    fun sync(feeds: JSONObject, enabled: Boolean) {
        val servers = feeds.keys().asSequence().sorted().toList()
        val key = if (enabled) servers.joinToString { id ->
            val feed = feeds.getJSONObject(id)
            "$id/${scope(feed)}/${feed.optBoolean("hq")}/${opted(feed)}/${feed.optString("label")}"
        } else "-"
        if (current == key) return
        close()
        current = key
        lastTry = System.currentTimeMillis()
        failure = ""
        ready = false
        home = false
        statuses = JSONObject()
        val stored = runCatching { app.devices() }.getOrElse {
            failure = "Unlock your phone and retry push."
            changed(false)
            return
        }
        val revoke = pendingRemovals()
        val removals = JSONObject()
        for (id in stored.keys().asSequence().toList()) {
            val device = stored.getJSONObject(id)
            val feed = feeds.optJSONObject(id)
            val same = feed != null && scope(feed) == scope(device)
            val registrar = device.optString("homeScope")
            if (enabled && feed != null && same && opted(feed) == registrar) {
                device.put("label", feed.optString("label"))
                continue
            }
            stored.remove(id)
            if (registrar.isNotEmpty()) revoke.add(registrar + ":" + device.getString("binding"))
            if (same) removals.put(id, JSONObject().put("scope", scope(device)).put("registration",
                JSONObject().put("binding", device.getString("binding")).put("remove", true)))
        }
        app.store().edit().putStringSet("revocations", revoke).apply()
        for (entry in revoke) {
            removals.put("remove:$entry", JSONObject().put("relay", true)
                .put("homeScope", entry.substringBefore(':')).put("registration", JSONObject()
                    .put("binding", entry.substringAfter(':')).put("remove", true)))
        }
        if (removals.length() > 0) emit(JSONObject().put("request", "remove").put("register", removals).toString())
        if (!enabled) {
            app.store().edit().remove("devices").remove("renewed").apply()
            changed(false)
            return
        }
        val eligible = servers.filter { feeds.getJSONObject(it).optBoolean("hq") }
        allEligible = eligible.size == servers.size
        for (id in eligible) {
            val feed = feeds.getJSONObject(id)
            if (!stored.has(id)) {
                stored.put(id, JSONObject().put("scope", scope(feed)).put("label", feed.optString("label"))
                    .put("binding", UUID.randomUUID().toString().replace("-", ""))
                    .put("homeScope", opted(feed))
                    .put("secret", ByteArray(32).also { SecureRandom().nextBytes(it) }.encode()))
            }
        }
        if (runCatching { save(stored) }.isFailure) {
            failure = "Could not save push settings."
            changed(false)
            return
        }
        if (eligible.isEmpty()) { changed(false); return }
        if (!storeChanged() && lastTry - renewed in 0L..86400000L &&
            eligible.all { id ->
                // Older installs inferred the transport from the server role.
                val device = stored.getJSONObject(id)
                device.optBoolean("active") && device.has("relayed")
            }) {
            for (id in eligible) statuses.put(id, deliveryMode(stored.getJSONObject(id)))
            home = stored.optJSONObject("")?.optBoolean("registrar") == true
            ready = eligible.size == servers.size
            changed(ready)
            return
        }
        val id = UUID.randomUUID().toString()
        request = id
        android.os.Handler(android.os.Looper.getMainLooper()).postDelayed({
            if (request == id) finish("Push registration timed out.")
        }, 30000L + 38000L * eligible.size)
        changed(false)
        runCatching {
            FirebaseMessaging.getInstance().token.addOnCompleteListener { task ->
                if (request != id) return@addOnCompleteListener
                val project = FirebaseApp.getInstance().options.projectId
                if (!task.isSuccessful || project.isNullOrBlank()) {
                    finish("Could not get a Firebase token.")
                    return@addOnCompleteListener
                }
                val registrations = JSONObject()
                for (server in eligible) {
                    val device = stored.getJSONObject(server)
                    val registrar = device.optString("homeScope")
                    val registration = JSONObject(pushRegistration(device::getString, task.result, project))
                        .put("health", health(device))
                    registrations.put(server, JSONObject().put("scope", scope(device))
                        .put("relay", registrar.isNotEmpty()).put("homeScope", registrar).put("registration", registration))
                }
                emit(JSONObject().put("request", id).put("register", registrations).toString())
            }
        }.onFailure { finish("Firebase is unavailable.") }
    }

    fun result(command: JSONObject) {
        val results = command.optJSONObject("results") ?: return
        if (command.optString("request") == "remove") {
            val pending = pendingRemovals()
            pending.removeAll { results.optJSONObject("remove:$it")?.optBoolean("ok") == true }
            app.store().edit().putStringSet("revocations", pending).apply()
            changed(ready)
            return
        }
        if (request.isEmpty() || command.optString("request") != request) return
        runCatching {
            val devices = app.devices()
            for (server in devices.keys()) {
                val device = devices.getJSONObject(server)
                val result = results.optJSONObject(server)
                val ok = result?.optBoolean("ok") == true
                device.put("active", ok).put("registrar", result?.optBoolean("registrar") == true)
                device.put("relayed", result?.optBoolean("relayed") == true)
                if (ok) statuses.put(server, deliveryMode(device))
            }
            save(devices)
            home = devices.optJSONObject("")?.optBoolean("registrar") == true
            ready = allEligible && statuses.length() == devices.length() && devices.length() > 0
            renewed = if (ready) System.currentTimeMillis() else 0L
            app.store().edit().putLong("renewed", renewed).remove("refresh").apply()
            finish("")
        }.onFailure { finish("Could not save push registration.") }
    }

    private fun finish(reason: String) {
        failure = reason
        close()
        changed(ready)
    }
}

class CollieMessaging : FirebaseMessagingService() {
    override fun onNewToken(token: String) {
        store().edit().putBoolean("refresh", true).apply()
    }

    override fun onMessageReceived(message: RemoteMessage) {
        // Never use an incoming server ID or a cleartext title to construct an intent.
        runCatching {
            val binding = message.data.getValue("binding")
            val devices = devices()
            val server = devices.keys().asSequence().single {
                devices.getJSONObject(it).getString("binding") == binding
            }
            val device = devices.getJSONObject(server)
            val sealed = message.data.getValue("sealed").decode()
            val payload = JSONObject(decryptPush(binding, device.getString("secret").decode(), sealed))
            require(System.currentTimeMillis() / 1000 - payload.getLong("at") in -60L..600L)
            val local = payload.getString("id")
            if (local.startsWith("health-") &&
                !store().getBoolean("health." + device.getString("scope"), false)) return
            val id = if (server.isEmpty()) local else "~rx.$server~$local"
            require('~' !in local && CollieNotificationDelivery.idPattern.matches(id))
            val active = devices().optJSONObject(server) ?: return
            if (active.optString("binding") == binding) {
                // FCM may retry a previously accepted encrypted event.
                val fingerprint = java.security.MessageDigest.getInstance("SHA-256")
                    .digest("$binding/$local/${payload.getLong("at")}".toByteArray()).encode()
                val recent = store().getString("recent", "").orEmpty().split(',').filter { it.isNotEmpty() }
                if (fingerprint in recent) return
                store().edit().putString("recent", (recent.takeLast(63) + fingerprint).joinToString(",")).apply()
                CollieNotificationDelivery.show(this, id, active.getString("scope"),
                    payload.getString("title"), active.optString("label"), payload)
            }
        }
    }
}
