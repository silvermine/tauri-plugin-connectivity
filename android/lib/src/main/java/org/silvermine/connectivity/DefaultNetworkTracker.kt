package org.silvermine.connectivity

/** What the default network callbacks received so far say about the connection. */
sealed class DefaultNetworkStatus<out C> {
   /** The default network was lost, or the app is blocked from using it. */
   object Disconnected : DefaultNetworkStatus<Nothing>()

   /**
    * No callback has arrived yet, or a new default network's capabilities or
    * blocked status have not arrived yet.
    */
   object Pending : DefaultNetworkStatus<Nothing>()

   /** The app can use the default network, which has these capabilities. */
   data class Available<out C>(val capabilities: C) : DefaultNetworkStatus<C>()
}

/**
 * Follows the callbacks of an Android default network callback, which name the
 * network they are about, and tells which capabilities the connection status
 * comes from.
 *
 * Android announces a new default network with `onAvailable` and then reports its
 * capabilities and, from API 29, whether the app is blocked from using it. The
 * status stays [DefaultNetworkStatus.Pending] until those arrive, so a new network
 * is never reported with partial information. Before the first callback, the
 * status is also pending, because nothing has said whether there is a default
 * network.
 *
 * @param reportsBlockedStatus whether `onBlockedStatusChanged` follows `onAvailable`.
 *    When it does not, the app is assumed not to be blocked.
 */
class DefaultNetworkTracker<N : Any, C : Any>(private val reportsBlockedStatus: Boolean) {
   private var network: N? = null
   private var capabilities: C? = null
   private var blocked: Boolean? = null
   private var isDefaultNetworkReported = false

   fun onAvailable(network: N) {
      this.network = network
      capabilities = null
      blocked = if (reportsBlockedStatus) null else false
      isDefaultNetworkReported = true
   }

   fun onCapabilitiesChanged(network: N, capabilities: C) {
      track(network)
      this.capabilities = capabilities
   }

   fun onBlockedStatusChanged(network: N, blocked: Boolean) {
      track(network)
      this.blocked = blocked
   }

   fun onLost(network: N) {
      // When the tracked network disconnects, the callback reports its loss
      // before the `onAvailable` of any network that takes over. A loss of any
      // other network is stale.
      if (network != this.network) {
         return
      }

      this.network = null
      capabilities = null
      blocked = null
   }

   fun status(): DefaultNetworkStatus<C> {
      val capabilities = this.capabilities
      val blocked = this.blocked

      if (!isDefaultNetworkReported) {
         return DefaultNetworkStatus.Pending
      }

      if (network == null || blocked == true) {
         return DefaultNetworkStatus.Disconnected
      }

      if (capabilities == null || blocked == null) {
         return DefaultNetworkStatus.Pending
      }

      return DefaultNetworkStatus.Available(capabilities)
   }

   // Callbacks always name the network they are about. One that names a network
   // other than the tracked one means that network became the default.
   private fun track(network: N) {
      if (network != this.network) {
         onAvailable(network)
      }
   }
}
