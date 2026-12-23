package org.silvermine.plugin.connectivity

import android.annotation.TargetApi
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import app.tauri.Logger
import app.tauri.plugin.Channel
import app.tauri.plugin.JSObject
import org.silvermine.connectivity.DefaultNetworkStatus
import org.silvermine.connectivity.DefaultNetworkTracker

// How long the status after the loss of the default network waits for the
// network that replaces it, which Android reports after the loss.
private const val LOSS_SETTLE_DELAY_MS = 500L

// When API 23 queries the status again after a loss.
private const val LOSS_REQUERY_DELAY_MS = 1000L

/**
 * Sends the connection status through the channel of the latest [observe] call each
 * time the platform reports that it may have changed, so a status can repeat the
 * previous one.
 *
 * The observer is process-wide, so a recreated plugin instance reuses its platform
 * registrations, which last for the rest of the process. It handles every
 * notification in order on its own thread rather than on the main thread, where
 * plugin commands run, so a receiver can run a command while handling a message.
 */
internal object ConnectionStatusObserver {
   @Volatile
   private var channel: Channel? = null
   private var thread: HandlerThread? = null

   /**
    * Makes [channel] receive every status reported from now on, in place of the
    * channel of any earlier call. The first call registers the platform callbacks.
    */
   @Synchronized
   fun observe(context: Context, channel: Channel) {
      this.channel = channel

      if (thread == null) {
         thread = start(context.applicationContext)
      }
   }

   fun send(status: JSObject) {
      channel?.send(status)
   }

   private fun start(context: Context): HandlerThread {
      val manager = requireNotNull(
         context.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
      ) {
         "ConnectivityManager is unavailable"
      }
      val connectivity = Connectivity(context)
      val thread = HandlerThread("tauri-plugin-connectivity")

      thread.start()

      val handler = Handler(thread.looper)

      try {
         if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            registerDefaultNetworkCallback(context, manager, handler, connectivity)
         } else {
            registerInternetNetworkCallback(manager, handler, connectivity)
         }
      } catch (error: RuntimeException) {
         thread.quitSafely()
         throw error
      }

      return thread
   }

   @TargetApi(Build.VERSION_CODES.N)
   private fun registerDefaultNetworkCallback(
      context: Context,
      manager: ConnectivityManager,
      handler: Handler,
      connectivity: Connectivity
   ) {
      val callback = DefaultNetworkCallback(handler, manager, connectivity)
      // Data Saver changes `constrained` on metered networks without a network
      // callback, so its broadcast sends the status again.
      val receiver = object : BroadcastReceiver() {
         override fun onReceive(context: Context, intent: Intent) {
            callback.resendStatus()
         }
      }
      val filter = IntentFilter(ConnectivityManager.ACTION_RESTRICT_BACKGROUND_CHANGED)

      manager.registerDefaultNetworkCallback(callback)

      try {
         if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            context.registerReceiver(receiver, filter, null, handler, Context.RECEIVER_NOT_EXPORTED)
         } else {
            context.registerReceiver(receiver, filter, null, handler)
         }
      } catch (error: RuntimeException) {
         Logger.error(Logger.tags("Connectivity"), "Failed to observe Data Saver changes", error)
      }
   }

   // API 23 has no default network callback. Any change to a network with internet
   // access, VPNs included, triggers a query of the active network instead. Android
   // reports a loss before it picks the next default network, and sends no callback
   // when a network it already reported becomes the default, so a second query
   // follows each loss.
   private fun registerInternetNetworkCallback(
      manager: ConnectivityManager,
      handler: Handler,
      connectivity: Connectivity
   ) {
      val request = NetworkRequest.Builder()
         .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
         .removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
         .build()

      manager.registerNetworkCallback(request, InternetNetworkCallback(handler, connectivity))
   }
}

/**
 * Derives the status from the arguments of the default network callbacks, rather
 * than from ConnectivityManager queries, which Android warns can return outdated
 * state inside them.
 */
private class DefaultNetworkCallback(
   private val handler: Handler,
   private val manager: ConnectivityManager,
   private val connectivity: Connectivity
) : ConnectivityManager.NetworkCallback() {
   // Used only on the observer thread. Callbacks report the blocked status from
   // API 29.
   private val tracker = DefaultNetworkTracker<Network, NetworkCapabilities>(
      reportsBlockedStatus = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
   )

   // The send delayed after a loss. Each loss posts it again, so it runs once,
   // LOSS_SETTLE_DELAY_MS after the latest loss. Used only on the observer thread.
   private var lossSendPending = false
   private val lossSend = Runnable {
      lossSendPending = false
      sendStatus()
   }

   override fun onAvailable(network: Network) {
      handler.post {
         tracker.onAvailable(network)

         // From API 26 the capabilities follow in their own callback. Before
         // that, this query is the only way to learn them.
         if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            manager.getNetworkCapabilities(network)?.let { capabilities ->
               tracker.onCapabilitiesChanged(network, capabilities)
            }
         }
         sendStatus()
      }
   }

   override fun onCapabilitiesChanged(network: Network, networkCapabilities: NetworkCapabilities) {
      handler.post {
         tracker.onCapabilitiesChanged(network, networkCapabilities)
         sendStatus()
      }
   }

   override fun onBlockedStatusChanged(network: Network, blocked: Boolean) {
      handler.post {
         tracker.onBlockedStatusChanged(network, blocked)
         sendStatus()
      }
   }

   override fun onLost(network: Network) {
      handler.post {
         tracker.onLost(network)
         handler.removeCallbacks(lossSend)
         handler.postDelayed(lossSend, LOSS_SETTLE_DELAY_MS)
         lossSendPending = true
      }
   }

   /**
    * Sends the status again for a change that no callback reports. Runs on the
    * observer thread. While a send delayed after a loss is pending, that send
    * reports the change instead.
    */
   fun resendStatus() {
      if (!lossSendPending) {
         sendStatus()
      }
   }

   /** Sends the status the callbacks describe so far. Runs on the observer thread. */
   private fun sendStatus() {
      val status = when (val current = tracker.status()) {
         is DefaultNetworkStatus.Pending -> return
         is DefaultNetworkStatus.Disconnected -> NativeConnectionStatus.disconnected()
         is DefaultNetworkStatus.Available -> connectivity.connectionStatusFor(current.capabilities)
      }

      ConnectionStatusObserver.send(status.toJSObject())
   }
}

private class InternetNetworkCallback(
   private val handler: Handler,
   private val connectivity: Connectivity
) : ConnectivityManager.NetworkCallback() {
   override fun onAvailable(network: Network) {
      sendQueriedStatus()
   }

   override fun onCapabilitiesChanged(network: Network, networkCapabilities: NetworkCapabilities) {
      sendQueriedStatus()
   }

   override fun onLost(network: Network) {
      sendQueriedStatus()
      sendQueriedStatus(LOSS_REQUERY_DELAY_MS)
   }

   private fun sendQueriedStatus(delayMillis: Long = 0) {
      handler.postDelayed({
         ConnectionStatusObserver.send(connectivity.connectionStatus())
      }, delayMillis)
   }
}
