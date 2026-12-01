package org.freevpn.vpn

import android.content.Context
import android.content.Intent
import android.net.VpnService
import android.os.Build
import android.util.Log

/**
 * Owns the Android VPN interface. Packets are not processed here: the detached file
 * descriptor is handed to Rust (freevpn-core + tun2proxy), which sends them through Tor.
 */
class FreeVpnService : VpnService() {

    companion object {
        private const val TAG = "FreeVpnService"
        private const val ACTION_START = "org.freevpn.vpn.START"
        private const val ACTION_STOP = "org.freevpn.vpn.STOP"

        // Addresses inside the TUN. DNS goes to an in-tunnel address and is answered by
        // tun2proxy's fake-IP resolver, so queries never reach the local network.
        private const val TUN_V4 = "10.111.222.1"
        private const val TUN_DNS = "10.111.222.2"
        private const val TUN_V6 = "fd66:f7ee:7c0::1"

        @Volatile private var pending: ((Int?, String?) -> Unit)? = null
        @Volatile var onRevoked: (() -> Unit)? = null

        fun start(context: Context, mtu: Int, session: String, bypass: ArrayList<String>, callback: (Int?, String?) -> Unit) {
            pending = callback
            val intent = Intent(context, FreeVpnService::class.java)
                .setAction(ACTION_START)
                .putExtra("mtu", mtu)
                .putExtra("session", session)
                .putStringArrayListExtra("bypass", bypass)
            context.startService(intent)
        }

        fun stop(context: Context) {
            context.startService(Intent(context, FreeVpnService::class.java).setAction(ACTION_STOP))
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_START -> establish(
                intent.getIntExtra("mtu", 1500),
                intent.getStringExtra("session") ?: "Ondu",
                intent.getStringArrayListExtra("bypass") ?: arrayListOf(),
            )
            ACTION_STOP -> stopSelf()
        }
        return START_NOT_STICKY
    }

    private fun establish(mtu: Int, session: String, bypass: List<String>) {
        val callback = pending
        pending = null
        try {
            val builder = Builder()
                .setSession(session)
                .setMtu(mtu)
                .addAddress(TUN_V4, 24)
                .addRoute("0.0.0.0", 0)
                .addAddress(TUN_V6, 64)
                .addRoute("::", 0) // capture IPv6 too, so nothing leaks around Tor
                .addDnsServer(TUN_DNS)
                // Tor's own connections to relays must bypass the tunnel.
                .addDisallowedApplication(packageName)
                .setBlocking(false)
            // Apps the user chose to keep off Tor (calls need UDP, which Tor can't carry).
            for (pkg in bypass) {
                if (pkg == packageName) continue
                try {
                    builder.addDisallowedApplication(pkg)
                } catch (e: android.content.pm.PackageManager.NameNotFoundException) {
                    Log.i(TAG, "skip-Tor app not installed: $pkg")
                }
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                builder.setMetered(false)
            }
            val pfd = builder.establish()
            if (pfd == null) {
                callback?.invoke(null, "VPN permission not granted")
                stopSelf()
                return
            }
            // Ownership of the fd moves to Rust, which closes it when the tunnel stops.
            callback?.invoke(pfd.detachFd(), null)
        } catch (e: Exception) {
            Log.e(TAG, "establish failed", e)
            callback?.invoke(null, e.message)
            stopSelf()
        }
    }

    override fun onRevoke() {
        onRevoked?.invoke()
        super.onRevoke()
    }
}
