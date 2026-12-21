package dev.collie.prototype

import org.json.JSONObject

/** Builds without Google Play services always use the existing live listener. */
@Suppress("UNUSED_PARAMETER")
internal class ColliePush(activity: CollieActivity, emit: (String) -> Unit, changed: (Boolean) -> Unit) {
    val ready = false
    fun delivery(feeds: JSONObject) = "Live listener · This build has no push support."
    val canRetry = false
    fun retry() {}
    fun resume() {}
    fun close() {}
    fun sync(feeds: JSONObject, enabled: Boolean) {}
    fun result(command: JSONObject) {}
}
