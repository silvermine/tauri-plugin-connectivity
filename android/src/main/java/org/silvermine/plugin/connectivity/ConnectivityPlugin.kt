package org.silvermine.plugin.connectivity

import android.app.Activity
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Channel
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin

@InvokeArg
class ObserveConnectionStatusArgs {
   lateinit var channel: Channel
}

// Android side of the Rust `register_android_plugin(..., "ConnectivityPlugin")`
// bridge.
@TauriPlugin
class ConnectivityPlugin(activity: Activity) : Plugin(activity) {
   private val applicationContext = activity.applicationContext
   private val connectivity = Connectivity(applicationContext)

   @Command
   fun connectionStatus(invoke: Invoke) {
      invoke.resolve(connectivity.connectionStatus())
   }

   @Command
   fun supportedConnectionTypes(invoke: Invoke) {
      invoke.resolve(connectivity.supportedConnectionTypes())
   }

   /**
    * Resolves with the current status. Afterwards, every status the network
    * callbacks report goes through the channel of the latest call.
    */
   @Command
   fun observeConnectionStatus(invoke: Invoke) {
      val args = invoke.parseArgs(ObserveConnectionStatusArgs::class.java)

      ConnectionStatusObserver.observe(applicationContext, args.channel)
      invoke.resolve(connectivity.connectionStatus())
   }
}
