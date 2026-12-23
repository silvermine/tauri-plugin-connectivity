package org.silvermine.plugin.connectivity

import android.content.Context
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.Build
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import org.silvermine.connectivity.AndroidConnectivityMapper
import org.silvermine.connectivity.ConnectionType

class Connectivity(context: Context) {
   private val connectivityManager =
      context.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
   private val packageManager = context.packageManager

   fun connectionStatus(): JSObject {
      val manager = connectivityManager ?: return NativeConnectionStatus.disconnected().toJSObject()
      val activeNetwork = manager.activeNetwork ?: return NativeConnectionStatus.disconnected().toJSObject()
      val capabilities = manager.getNetworkCapabilities(activeNetwork)
         ?: return NativeConnectionStatus.disconnected().toJSObject()

      return connectionStatusFor(capabilities).toJSObject()
   }

   /**
    * Maps the capabilities of the app's default network to its connection status,
    * for a network the app is not blocked from using.
    */
   fun connectionStatusFor(capabilities: NetworkCapabilities): NativeConnectionStatus {
      val hasInternet = capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)

      if (!AndroidConnectivityMapper.isConnected(hasInternet)) {
         return NativeConnectionStatus.disconnected()
      }

      // `TEMPORARILY_NOT_METERED` means the active network should be treated as
      // effectively unmetered while Android exposes that capability.
      val hasTemporarilyNotMetered = hasTemporarilyNotMetered(capabilities)
      val metered = AndroidConnectivityMapper.isMetered(
         capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED),
         hasTemporarilyNotMetered
      )
      val captivePortal = capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_CAPTIVE_PORTAL)
      val status = NativeConnectionStatus(
         connected = true,
         metered = metered,
         constrained = AndroidConnectivityMapper.isConstrained(
            isBackgroundRestricted(),
            metered
         ),
         captivePortal = captivePortal,
         connectionType = AndroidConnectivityMapper.connectionType(
            capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI),
            capabilities.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET),
            capabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)
         )
      )

      return status
   }

   fun supportedConnectionTypes(): JSObject {
      val manager = requireNotNull(connectivityManager) {
         "ConnectivityManager is unavailable"
      }

      // Android does not expose a complete public inventory of inactive
      // removable network hardware. Combine PackageManager's declared system
      // features with currently tracked ConnectivityManager networks:
      // https://developer.android.com/reference/android/content/pm/PackageManager
      // https://developer.android.com/reference/android/net/ConnectivityManager#getAllNetworks()
      val activeTransportTypes = manager.allNetworks
         .mapNotNull { network -> manager.getNetworkCapabilities(network) }
         .map { capabilities ->
            AndroidConnectivityMapper.connectionType(
               capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI),
               capabilities.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET),
               capabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)
            )
         }
      val connectionTypes = AndroidConnectivityMapper.supportedConnectionTypes(
         hasWifi = packageManager.hasSystemFeature(PackageManager.FEATURE_WIFI),
         hasEthernet = packageManager.hasSystemFeature(PackageManager.FEATURE_ETHERNET),
         hasCellular = packageManager.hasSystemFeature(PackageManager.FEATURE_TELEPHONY),
         activeTransportTypes = activeTransportTypes
      )
      val result = JSObject()
      val serializedTypes = JSArray()

      connectionTypes.forEach { connectionType ->
         serializedTypes.put(connectionType.serializedName)
      }
      result.put("value", serializedTypes)

      return result
   }

   private fun isBackgroundRestricted(): Boolean {
      val manager = connectivityManager ?: return false

      // API 24 added this status. It is `ENABLED` for Data Saver and when the user
      // turns off background data for this app.
      if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N) {
         return false
      }

      return manager.restrictBackgroundStatus == ConnectivityManager.RESTRICT_BACKGROUND_STATUS_ENABLED
   }

   private fun hasTemporarilyNotMetered(capabilities: NetworkCapabilities): Boolean {
      // Guard the API 30 capability so the plugin still supports API 23+.
      if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
         return false
      }

      return capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_TEMPORARILY_NOT_METERED)
   }
}

data class NativeConnectionStatus(
   val connected: Boolean,
   val metered: Boolean,
   val constrained: Boolean,
   val captivePortal: Boolean,
   val connectionType: ConnectionType
) {
   fun toJSObject(): JSObject {
      val status = JSObject()

      status.put("connected", connected)
      status.put("metered", metered)
      status.put("constrained", constrained)
      status.put("captivePortal", captivePortal)
      status.put("connectionType", connectionType.serializedName)

      return status
   }

   companion object {
      fun disconnected(): NativeConnectionStatus {
         return NativeConnectionStatus(
            connected = false,
            metered = false,
            constrained = false,
            captivePortal = false,
            connectionType = ConnectionType.UNKNOWN
         )
      }
   }
}
