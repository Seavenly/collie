package dev.collie.prototype

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Handler

/** Main-thread callbacks. The Activity owns metering even if a service also listens. */
internal class CollieNetworkMonitor(
    private val context: Context,
    private val available: () -> Unit,
    private val metered: ((Boolean, Boolean, Int) -> Unit)? = null,
) {
    private var callback: ConnectivityManager.NetworkCallback? = null

    fun start() {
        if (callback != null) return
        val manager = context.getSystemService(ConnectivityManager::class.java) ?: return
        try {
            val observer = object : ConnectivityManager.NetworkCallback() {
                // Startup already wakes offline workers. Ignore the initial
                // report of that network, but accept a return after loss.
                private var current = manager.activeNetwork
                private var radios: Pair<Boolean, Boolean>? = null

                override fun onAvailable(network: Network) {
                    if (callback !== this || current == network) return
                    current = network
                    radios = null
                    metered?.invoke(true, false, 0)
                    available()
                }

                override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
                    if (callback !== this || current != network) return
                    // A VPN may retain its Network across a radio handoff.
                    // Probe existing SSH sessions only when a path appears
                    // or changes, never just for a billing or signal update.
                    val wifi = capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
                    val cellular = capabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)
                    val radio = (if (wifi) 1 else 0) + (if (cellular) 2 else 0)
                    metered?.invoke(!capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED), true, radio)
                    val previous = radios
                    radios = wifi to cellular
                    if (previous != null && previous != radios && (wifi || cellular)) available()
                }

                override fun onLost(network: Network) {
                    if (callback !== this || current != network) return
                    current = null
                    radios = null
                    metered?.invoke(true, false, 0)
                }
            }
            manager.registerDefaultNetworkCallback(observer, Handler(context.mainLooper))
            callback = observer
        } catch (_: RuntimeException) {
            // Android can deny registration. Timed retries still run.
        }
    }

    fun stop() {
        val observer = callback ?: return
        callback = null
        runCatching { context.getSystemService(ConnectivityManager::class.java)?.unregisterNetworkCallback(observer) }
    }
}
