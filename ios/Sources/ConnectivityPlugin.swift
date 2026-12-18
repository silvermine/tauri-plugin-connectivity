import ConnectivityCore
import Foundation
import Network
import Tauri

private struct ConnectionStatusPayload: Encodable {
   let connected: Bool
   let metered: Bool
   let constrained: Bool
   let captivePortal: Bool?
   let connectionType: ConnectionType
}

private struct SupportedConnectionTypesPayload: Encodable {
   let value: [ConnectionType]
}

class ConnectivityPlugin: Plugin {
   // Keep equal to `NOT_YET_KNOWN_CODE` in `src/not_yet_known.rs`. A plugin test checks it.
   private static let notYetKnownCode = "NOT_YET_KNOWN"
   // Keep equal to the `Display` texts of `Error::NotYetKnown` and
   // `Error::SupportedConnectionTypesNotYetKnown` in the `connectivity` crate. A plugin test
   // checks them.
   private static let statusNotYetKnownMessage = "connection status is not known yet"
   private static let supportedTypesNotYetKnownMessage =
      "supported connection types are not known yet"

   private let monitor = NWPathMonitor()
   private let monitorQueue = DispatchQueue(label: "tauri.plugin.connectivity.path")
   private let stateQueue = DispatchQueue(label: "tauri.plugin.connectivity.state")
   // nil until the monitor reports its first path, shortly after it starts.
   // `monitor.currentPath` is no substitute: until then, it is an empty path
   // reported as unsatisfied.
   private var latestPath: NWPath?

   override init() {
      super.init()
      monitor.pathUpdateHandler = { [weak self] path in
         guard let self else { return }
         self.stateQueue.async {
            self.latestPath = path
         }
      }
      monitor.start(queue: monitorQueue)
   }

   deinit {
      monitor.cancel()
   }

   /// Returns the current network connection status. Before the monitor
   /// reports its first path, rejects with the code `notYetKnownCode`.
   @objc public func connectionStatus(_ invoke: Invoke) throws {
      guard let path = knownPath() else {
         invoke.reject(Self.statusNotYetKnownMessage, code: Self.notYetKnownCode)
         return
      }

      let connectionType = Self.resolveConnectionType(path)
      let connected = path.status == .satisfied

      // NWPath has no public captive portal signal, so only a disconnected path is known.
      invoke.resolve(ConnectionStatusPayload(
         connected: connected,
         metered: path.isExpensive,
         constrained: path.isConstrained,
         captivePortal: connected ? nil : false,
         connectionType: connectionType
      ))
   }

   /// Returns the transport classes available to the current network path.
   /// Before the monitor reports its first path, rejects with the code
   /// `notYetKnownCode`.
   @objc public func supportedConnectionTypes(_ invoke: Invoke) throws {
      guard let path = knownPath() else {
         invoke.reject(Self.supportedTypesNotYetKnownMessage, code: Self.notYetKnownCode)
         return
      }

      let availableInterfaces = path.availableInterfaces
      let supportedTypes = path.status == .satisfied
         ? IosConnectivityMapper.supportedConnectionTypes(
            hasWifi: availableInterfaces.contains { $0.type == .wifi },
            hasEthernet: availableInterfaces.contains { $0.type == .wiredEthernet },
            hasCellular: availableInterfaces.contains { $0.type == .cellular }
         )
         : []

      invoke.resolve(SupportedConnectionTypesPayload(value: supportedTypes))
   }

   private func knownPath() -> NWPath? {
      stateQueue.sync { latestPath }
   }

   // Adapter over `IosConnectivityMapper`
   // A satisfied path that uses only `.other` or
   // `.loopback` interfaces matches none of these and maps to `.unknown`.
   private static func resolveConnectionType(_ path: NWPath) -> ConnectionType {
      IosConnectivityMapper.connectionType(
         hasWifi: path.usesInterfaceType(.wifi),
         hasEthernet: path.usesInterfaceType(.wiredEthernet),
         hasCellular: path.usesInterfaceType(.cellular)
      )
   }
}

@_cdecl("init_plugin_connectivity")
public func initPlugin() -> Plugin {
   return ConnectivityPlugin()
}
