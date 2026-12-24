package dev.collie.prototype

import org.json.JSONObject

/** Builds without Google Play services can opt in to the live listener. */
@Suppress("UNUSED_PARAMETER")
internal class ColliePush(activity: CollieActivity, emit: (String) -> Unit, changed: (Boolean) -> Unit) {
    val ready = false
    fun delivery(feeds: JSONObject) = JSONObject().put("note", "This build has no push support.").toString()
    fun toggle(feeds: JSONObject, command: JSONObject) {}
    val canRetry = false
    fun retry() {}
    fun resume() {}
    fun close() {}
    fun sync(feeds: JSONObject, enabled: Boolean) {}
    fun result(command: JSONObject) {}
}
