#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
cat > "$stage/AlertDeliveryTest.kt" <<'KOTLIN'
package dev.collie.prototype

fun main() {
    for (alerts in listOf(false, true)) for (covered in listOf(false, true)) {
        check(!CollieAlertDeliveryState.needsListener(alerts, covered, false))
        check(CollieAlertDeliveryState.needsListener(alerts, covered, true) == (alerts && !covered))
    }
    with(CollieAlertDeliveryState) {
        check(offerRelay(false, false, true, true, false, false))
        check(!offerRelay(true, false, true, true, false, false))
        check(!offerRelay(false, false, false, true, false, false))
        check(!offerRelay(false, false, true, false, false, false))
        check(!offerRelay(false, false, true, true, true, false))
        check(!offerRelay(false, false, true, true, false, true))
        // Removal stays available when Home is offline.
        check(offerRelay(false, true, false, false, false, false))
    }
    // Blocked channels are independent of app-wide notification permission.
    fun blocked(vararg muted: String) = CollieAlertDeliveryState.blockedChannel { it in muted }
    check(blocked() == null)
    check(blocked("collie-completions") == "collie-completions")
    check(blocked("collie-attention") == "collie-attention")
    check(blocked("collie-attention", "collie-completions") == "collie-completions")
    check(blocked("unrelated") == null)
    val state = CollieAlertDeliveryState()
    // Firebase uses the same display policy on a worker thread, including
    // cold delivery before the first Activity or live SSH registration.
    fun pushBanner(): Boolean {
        val decision = java.util.concurrent.FutureTask { state.allowsBanner() }
        Thread(decision).start()
        return decision.get()
    }
    check(pushBanner())
    fun home(generation: Long, scope: String) = mapOf("" to CollieAlertDeliveryState.Feed(generation, scope))
    val activity = Any()
    state.attach(activity)
    state.resume(activity)
    check(!pushBanner()) // Completions and requests share the same gate.
    check(state.configure(1, home(1, "first"), true) == true)
    check(!state.canPost(serviceRunning = true))

    var posts = 0
    var removals = 0
    val queued = {
        if (state.isCurrent(1, "attention") && state.canPost(serviceRunning = true)) posts++
    }
    queued()
    check(posts == 0)
    state.pause(activity)
    check(pushBanner() && state.canPost(serviceRunning = false))
    state.detach(activity)
    queued()
    check(posts == 1)
    if (state.isCurrent(1, "attention")) removals++
    check(removals == 1)
    check(state.canPost(serviceRunning = true))
    check(!state.canPost(serviceRunning = false))

    val replacement = Any()
    state.attach(replacement)
    check(!state.isOwner(activity) && state.isOwner(replacement))
    check(state.serviceDemand(activity, true, true, false) == null) // stale denial
    check(state.serviceDemand(activity, true, true, true) == null) // stale grant
    check(state.serviceDemand(replacement, null, false, true) == null) // awaiting reset
    check(state.serviceDemand(replacement, null, true, false) == false)
    check(state.serviceDemand(replacement, false, true, true) == false)
    check(state.serviceDemand(replacement, true, true, true) == true)
    check(state.serviceDemand(replacement, true, false, true) == false)
    state.resume(replacement)
    state.detach(activity)
    check(!pushBanner())
    check(!state.canPost(serviceRunning = true))
    check(state.configure(2, home(2, "first"), true) == true) // Recreation keeps delivered alerts.
    val firstTurn = "done-first-1"
    val secondTurn = "rex-done-second"
    check(CollieAlertDeliveryState.notificationTag(firstTurn) == CollieAlertDeliveryState.notificationTag(secondTurn))
    check(CollieAlertDeliveryState.notificationTag("attention") == "attention")
    state.posted(firstTurn)
    state.posted(secondTurn)
    check(state.removeTag(firstTurn) == null)
    check(state.removeTag(secondTurn) == CollieAlertDeliveryState.LATEST_COMPLETION)
    state.pause(replacement)
    check(pushBanner())
    check(state.configure(3, home(3, "second"), true) == true) // A new endpoint clears old alerts.
    check(state.configure(2, home(2, "first"), true) == false)
    queued()
    check(posts == 1) // Reject the delayed first endpoint callback.
    check(state.isCurrent(3, "attention") && state.canPost(serviceRunning = true))
    val remote = "~rx.work-1~done-" + "a".repeat(32) + "-2"
    check(CollieAlertDeliveryState.idPattern.matches(remote))
    val health = "~rx.work-1~health-disk-1790000000"
    check(CollieAlertDeliveryState.idPattern.matches(health))
    check(!CollieAlertDeliveryState.idPattern.matches("health-anything-12"))
    check(!CollieAlertDeliveryState.isCompletion(health))
    check(CollieAlertDeliveryState.notificationTag(health) == health)
    check(!CollieAlertDeliveryState.idPattern.matches("~rx.~" + remote))
    check(!CollieAlertDeliveryState.idPattern.matches("~rx.bad/server~" + "a".repeat(32)))
    val both = home(3, "second") + ("work-1" to CollieAlertDeliveryState.Feed(4, "remote", "Office"))
    check(state.configure(5, both, true))
    check(state.isCurrent(4, remote) && !state.isCurrent(3, remote))
    check(state.scope(remote) == "remote")
    check(state.label(remote) == "Office" && state.label(firstTurn).isEmpty())
    val slot = CollieAlertDeliveryState.notificationTag(remote)
    val viewed = setOf(remote)
    check(!state.canClearViewed(remote, slot, "remote", viewed))
    state.resume(replacement)
    check(state.canClearViewed(remote, slot, "remote", viewed)) // Firebase, no posted() in this process.
    check(!state.canClearViewed(remote, slot, "old", viewed))
    check(!state.canClearViewed(remote, "latest-completion", "remote", viewed))
    check(!state.canClearViewed(remote + "3", slot, "remote", viewed))
    val request = "b".repeat(32)
    check(state.canClearViewed(request, request, "second", setOf(request)))
    state.pause(replacement)
    state.posted(remote)
    state.posted(firstTurn)
    check(state.removeTag(remote) == "~rx.work-1~latest-completion")
    check(state.removeTag(firstTurn) == CollieAlertDeliveryState.LATEST_COMPLETION)
    state.posted(remote)
    val renamed = both + ("work-1" to CollieAlertDeliveryState.Feed(4, "remote", "Lab"))
    check(state.configure(5, renamed, true))
    check(state.label(remote) == "Lab" && state.isCurrent(4, remote))
    check(state.configure(6, home(3, "second"), true))
    check(state.label(remote).isEmpty())
    check(state.scope(remote) == null && !state.isCurrent(4, remote))
    check(state.removeTag(remote) == null)
    check(state.isCurrent(3, firstTurn))
    check(!state.configure(5, both, true))
    check(state.setEnabled(false))
    state.detach(replacement)
    check(!state.canPost(serviceRunning = true))
    println("PASS queued Android alerts, latest completion replacement, and stale removal handling")
}
KOTLIN
kotlinc android/CollieAlertDeliveryState.kt "$stage/AlertDeliveryTest.kt" -include-runtime -d "$stage/test.jar"
java -jar "$stage/test.jar"
