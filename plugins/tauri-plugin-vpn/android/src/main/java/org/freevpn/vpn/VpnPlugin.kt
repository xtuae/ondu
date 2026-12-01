package org.freevpn.vpn

import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.VpnService
import androidx.activity.result.ActivityResult
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

@InvokeArg
class StartArgs {
    var mtu: Int = 1500
    var sessionName: String = "Ondu"
    /** Package names that skip the tunnel (e.g. call apps that need UDP). */
    var bypassApps: List<String> = listOf()
}

@InvokeArg
class InstalledArgs {
    var packages: List<String> = listOf()
}

@TauriPlugin
class VpnPlugin(private val activity: Activity) : Plugin(activity) {

    init {
        FreeVpnService.onRevoked = {
            // The user switched the VPN off from system settings, or another VPN took over.
            trigger("revoked", JSObject())
        }
    }

    @Command
    fun prepare(invoke: Invoke) {
        val intent: Intent? = VpnService.prepare(activity)
        if (intent == null) {
            invoke.resolve(JSObject().put("granted", true))
        } else {
            startActivityForResult(invoke, intent, "onPrepareResult")
        }
    }

    @ActivityCallback
    fun onPrepareResult(invoke: Invoke, result: ActivityResult) {
        invoke.resolve(JSObject().put("granted", result.resultCode == Activity.RESULT_OK))
    }

    @Command
    fun start(invoke: Invoke) {
        val args = invoke.parseArgs(StartArgs::class.java)
        FreeVpnService.start(activity, args.mtu, args.sessionName, ArrayList(args.bypassApps)) { fd, error ->
            if (fd != null) {
                invoke.resolve(JSObject().put("fd", fd))
            } else {
                invoke.reject(error ?: "failed to establish VPN interface")
            }
        }
    }

    /** Which of the given packages are installed (only packages listed under <queries> are visible). */
    @Command
    fun installed(invoke: Invoke) {
        val args = invoke.parseArgs(InstalledArgs::class.java)
        val pm = activity.packageManager
        val found = JSArray()
        for (pkg in args.packages) {
            try {
                pm.getPackageInfo(pkg, 0)
                found.put(pkg)
            } catch (_: PackageManager.NameNotFoundException) {
            }
        }
        invoke.resolve(JSObject().put("installed", found))
    }

    @Command
    fun stop(invoke: Invoke) {
        FreeVpnService.stop(activity)
        invoke.resolve()
    }
}
