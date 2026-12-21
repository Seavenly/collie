#!/usr/bin/env bash
set -euo pipefail
# Exercise the actual JNI host against distinct JVM objects without an Android device.
cd "$(dirname "$0")/.."
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/src"
cat > "$stage/Cargo.toml" <<'CARGO'
[package]
name = "collie-lifecycle"
version = "0.0.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[lints.rust]
unexpected_cfgs = { level = "warn", check-cfg = ['cfg(collie_webview)'] }

[dependencies]
jni = "0.21"
tokio = { version = "1", features = ["sync"] }
serde_json = "1"
CARGO
ln -s "$PWD/src/polling.rs" "$stage/src/polling.rs"
ln -s "$PWD/src/android_host.rs" "$stage/src/android_host.rs"
cat > "$stage/src/lib.rs" <<'RUST'
#![allow(dead_code)]
mod android_host;
mod polling;
mod worker {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static WAKES: AtomicUsize = AtomicUsize::new(0);
    pub fn resume_connections() { WAKES.fetch_add(1, Ordering::Relaxed); }
    pub fn wakes() -> usize { WAKES.load(Ordering::Relaxed) }
}
mod ssh {
    pub mod handoff {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static EVENTS: AtomicUsize = AtomicUsize::new(0);
        pub fn radio(_: i32) {}
        pub fn network_changed() { EVENTS.fetch_add(1, Ordering::Relaxed); }
        pub fn count() -> usize { EVENTS.load(Ordering::Relaxed) }
    }
}
mod system_back { pub fn dispatching(_: bool) {} }
use jni::{JNIEnv, objects::JObject, sys::jboolean};

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_meterKnown(
    _: JNIEnv<'_>, _: JObject<'_>,
) -> jboolean {
    android_host::network_metering().is_some().into()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_metered(
    _: JNIEnv<'_>, _: JObject<'_>,
) -> jboolean {
    android_host::metered().into()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_meterChanged(
    _: JNIEnv<'_>, _: JObject<'_>,
) -> jboolean {
    android_host::take_meter_change().into()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_takeRefresh(
    _: JNIEnv<'_>, _: JObject<'_>,
) -> jboolean {
    android_host::take_resume().into()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_handoffs(
    _: JNIEnv<'_>, _: JObject<'_>,
) -> jni::sys::jint {
    ssh::handoff::count() as i32
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_wakes(
    _: JNIEnv<'_>, _: JObject<'_>,
) -> jni::sys::jint {
    worker::wakes() as i32
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_install(
    mut env: JNIEnv<'_>, activity: JObject<'_>,
) -> jboolean {
    android_host::install(&mut env, &activity).is_ok().into()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_visible(
    _: JNIEnv<'_>, _: JObject<'_>,
) -> jboolean {
    let subscription = android_host::catalog_interest();
    let demand = *subscription.borrow();
    (demand.visible && android_host::interest().visible).into()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_reduced(
    _: JNIEnv<'_>, _: JObject<'_>,
) -> jboolean {
    android_host::reduced_motion().into()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_networkSample(
    _: JNIEnv<'_>, _: JObject<'_>, expected: jni::sys::jlong,
) -> jni::sys::jlong {
    android_host::network_sample().map_or(-1, |(bytes, seconds)| {
        if seconds as i64 == expected { bytes as i64 } else { -2 }
    })
}
RUST
# Drive the production callback with controlled network identity changes.
cp android/CollieNetworkMonitor.kt "$stage/"
cat > "$stage/Handler.kt" <<'KOTLIN'
package android.os
class Handler(val looper: Any)
KOTLIN
cat > "$stage/Context.kt" <<'KOTLIN'
package android.content
class Context(val manager: android.net.ConnectivityManager) {
    val mainLooper = Any()
    fun <T> getSystemService(type: Class<T>): T? = type.cast(manager)
}
KOTLIN
cat > "$stage/Network.kt" <<'KOTLIN'
package android.net
class Network
class NetworkCapabilities(val unmetered: Boolean, vararg val transports: Int) {
    companion object {
        const val NET_CAPABILITY_NOT_METERED = 11
        const val TRANSPORT_WIFI = 1
        const val TRANSPORT_CELLULAR = 0
        const val TRANSPORT_VPN = 4
    }
    fun hasTransport(type: Int) = type in transports
    fun hasCapability(capability: Int) = unmetered && capability == NET_CAPABILITY_NOT_METERED
}
class ConnectivityManager(var activeNetwork: Network?) {
    val listeners = mutableListOf<NetworkCallback>()
    var denied = false
    open class NetworkCallback {
        open fun onAvailable(network: Network) {}
        open fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {}
        open fun onLost(network: Network) {}
    }
    fun registerDefaultNetworkCallback(listener: NetworkCallback, handler: android.os.Handler) {
        if (denied) throw SecurityException()
        listeners.add(listener)
    }
    fun unregisterNetworkCallback(listener: NetworkCallback) { check(listeners.remove(listener)) }
}
KOTLIN
cat > "$stage/Test.kt" <<'KOTLIN'
package dev.collie.prototype
import android.net.*

fun handoff() {
    val wifi = Network()
    val cellular = Network()
    val manager = ConnectivityManager(wifi)
    val context = android.content.Context(manager)
    val samples = mutableListOf<Pair<Boolean, Boolean>>()
    val radios = mutableListOf<Int>()
    var foreground = 0
    var background = 0
    val activity = CollieNetworkMonitor(context, { foreground++ }) { value, known, radio ->
        radios.add(radio)
        samples.add(value to known)
    }
    val service = CollieNetworkMonitor(context, { background++ })
    manager.denied = true
    service.start()
    check(manager.listeners.isEmpty())
    manager.denied = false
    activity.start()
    service.start()
    service.start()
    check(manager.listeners.size == 2)
    val (window, listener) = manager.listeners
    window.onAvailable(wifi)
    listener.onAvailable(wifi)
    check(foreground == 0 && background == 0)
    window.onCapabilitiesChanged(wifi, NetworkCapabilities(true))
    activity.stop()
    window.onAvailable(cellular)
    listener.onAvailable(cellular)
    listener.onLost(wifi)
    listener.onAvailable(cellular)
    check(foreground == 0 && background == 1)
    check(samples == listOf(false to true))
    listener.onLost(cellular)
    listener.onAvailable(cellular)
    check(background == 2)
    service.stop()
    manager.activeNetwork = null
    service.start()
    listener.onAvailable(wifi)
    check(background == 2)
    manager.listeners.single().onAvailable(wifi)
    check(background == 3)
    service.stop()
    check(manager.listeners.isEmpty())
    println("PASS background handoff, return after loss, stale callbacks and denied registration")

    // A VPN can stay the default Network while the radio underneath it changes.
    val vpn = Network()
    manager.activeNetwork = vpn
    activity.start()
    service.start()
    val (screen, alerts) = manager.listeners
    val tunnel = NetworkCapabilities.TRANSPORT_VPN
    val wlan = NetworkCapabilities.TRANSPORT_WIFI
    val mobile = NetworkCapabilities.TRANSPORT_CELLULAR
    for (monitor in listOf(screen, alerts)) {
        monitor.onAvailable(vpn)
        monitor.onCapabilitiesChanged(vpn, NetworkCapabilities(true, tunnel, wlan))
        monitor.onCapabilitiesChanged(vpn, NetworkCapabilities(false, tunnel, wlan))
        monitor.onCapabilitiesChanged(wifi, NetworkCapabilities(false, mobile))
    }
    check(foreground == 0 && background == 3)
    for (monitor in listOf(screen, alerts)) {
        monitor.onCapabilitiesChanged(vpn, NetworkCapabilities(false, tunnel, mobile))
        monitor.onCapabilitiesChanged(vpn, NetworkCapabilities(false, tunnel, mobile))
    }
    check(foreground == 1 && background == 4) { "VPN handoff did not wake SSH once" }
    screen.onCapabilitiesChanged(vpn, NetworkCapabilities(true, tunnel, wlan))
    check(radios.takeLast(5) == listOf(1,1,2,2,1))
    check(foreground == 2 && samples.last() == (false to true))
    activity.stop()
    service.stop()
    println("PASS Wi-Fi and cellular changes under the same VPN wake both monitors")
}

class CollieActivity {
    var bytes = -1L
    var samples = 0
    var elapsed = 0L
    fun collieElapsedSeconds() = elapsed
    fun collieNetworkBytes(): Long {
        samples += 1
        return bytes
    }
    external fun setMetered(value: Boolean, known: Boolean, radio: Int = 0)
    external fun meterKnown(): Boolean
    external fun metered(): Boolean
    external fun meterChanged(): Boolean
    external fun handoffs(): Int
    external fun wakes(): Int
    external fun networkAvailable()
    external fun takeRefresh(): Boolean
    external fun networkSample(expected: Long): Long
    external fun install(): Boolean
    external fun setActivityVisible(visible: Boolean)
    external fun setReducedMotion(reduced: Boolean)
    external fun detachCollieHost()
    external fun visible(): Boolean
    external fun reduced(): Boolean
}

fun main(argv: Array<String>) {
    handoff()
    System.load(argv.single())
    val old = CollieActivity()
    check(old.install())
    old.setActivityVisible(true)
    check(old.visible() && old.wakes() == 1)
    old.setActivityVisible(true)
    check(old.wakes() == 1)
    check(old.samples == 0)
    check(old.networkSample(old.elapsed) == -1L)
    old.bytes = 5_000_000_000L
    old.elapsed = 38L
    check(old.networkSample(old.elapsed) == old.bytes)
    val fresh = CollieActivity()
    check(fresh.install())
    check(!fresh.visible()) { "A new Activity must start in the background" }
    fresh.setActivityVisible(true)
    check(fresh.metered() && !fresh.meterKnown() && !fresh.meterChanged())
    fresh.setMetered(true, true)
    check(fresh.metered() && fresh.meterKnown() && !fresh.meterChanged())
    fresh.setMetered(true, false)
    check(fresh.metered() && !fresh.meterKnown() && !fresh.meterChanged())
    fresh.setMetered(false, true)
    check(fresh.meterChanged() && !fresh.meterChanged())
    fresh.setMetered(false, true)
    old.setMetered(true, true)
    check(!fresh.metered() && !fresh.meterChanged())
    fresh.takeRefresh() // clear the refresh due to replacing the activity
    old.networkAvailable()
    check(fresh.handoffs() == 0 && fresh.wakes() == 2 && !fresh.takeRefresh())
    fresh.networkAvailable()
    check(fresh.handoffs() == 1 && fresh.wakes() == 3 && fresh.takeRefresh() && !fresh.takeRefresh())
    fresh.setReducedMotion(true)
    old.setActivityVisible(false)
    old.setReducedMotion(false)
    old.detachCollieHost()
    check(fresh.visible()) { "A stale onStop hid the current activity" }
    check(fresh.reduced()) { "A stale onResume overrode reduced motion" }
    fresh.bytes = 6_000_000_000L
    check(fresh.samples == 0)
    fresh.elapsed = 103L
    check(fresh.networkSample(fresh.elapsed) == fresh.bytes)
    check(old.samples == 2 && fresh.samples == 1)
    fresh.setActivityVisible(false)
    fresh.setMetered(false, true)
    check(!fresh.visible() && fresh.metered() && !fresh.meterKnown() && fresh.meterChanged())
    println("PASS only visible current Activity may report unmetered access")
    fresh.networkAvailable()
    check(fresh.wakes() == 3)
    fresh.setActivityVisible(true)
    fresh.detachCollieHost()
    fresh.networkAvailable()
    check(fresh.wakes() == 4 && fresh.handoffs() == 1)
    println("PASS network recovery wakes only the current visible host")
    check(!fresh.visible()) { "Detaching must clear visibility" }
    old.setActivityVisible(true)
    check(!old.visible()) { "Delayed onStart must not revive a detached activity" }
    check(fresh.networkSample(fresh.elapsed) == -1L && fresh.samples == 1)
    println("PASS on-demand 64-bit traffic samples, elapsed time, unsupported counters and detachment")
    println("PASS replacement activity visibility, reduced motion, late callbacks and teardown")
}
KOTLIN
# Use the same offline dependency versions as Collie (including transitive pins).
cp Cargo.lock "$stage/Cargo.lock"
export CARGO_TARGET_DIR="$stage/target"
cd "$stage"
cargo build --offline --quiet
kotlinc ./*.kt -include-runtime -d test.jar
case "$(uname)" in
    Darwin) suffix=dylib ;;
    *) suffix=so ;;
esac
java -jar test.jar "$stage/target/debug/libcollie_lifecycle.$suffix"
