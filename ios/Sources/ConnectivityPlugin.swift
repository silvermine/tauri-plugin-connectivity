import ConnectivityCore
import Foundation
import Network
import Tauri

private struct SupportedConnectionTypesPayload: Encodable {
   let value: [ConnectionType]
}

private struct ObserveConnectionStatusArgs: Decodable {
   let channel: Channel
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
   private var statusChannel: Channel?

   override init() {
      super.init()
      monitor.pathUpdateHandler = { [weak self] path in
         guard let self else { return }
         self.stateQueue.async {
            self.latestPath = path
            self.sendStatus(of: path)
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

      invoke.resolve(Self.connectionStatusPayload(path))
   }

   /// Returns the current network connection status, or nothing before the
   /// monitor reports its first path, then sends the status of every later
   /// path update through the given channel. The channel replaces the one of
   /// any earlier call.
   @objc public func observeConnectionStatus(_ invoke: Invoke) throws {
      let args = try invoke.parseArgs(ObserveConnectionStatusArgs.self)

      // Setting the channel and reading the path in one block sends every later
      // update through the channel, and no update older than this answer.
      let path = stateQueue.sync { () -> NWPath? in
         statusChannel = args.channel
         return latestPath
      }

      guard let path else {
         // Answers null. The first path update sends the first status.
         invoke.resolve()
         return
      }

      invoke.resolve(Self.connectionStatusPayload(path))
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
      let supportedTypes = IosConnectivityMapper.supportedConnectionTypes(
         isSatisfied: path.status == .satisfied,
         hasWifi: availableInterfaces.contains { $0.type == .wifi },
         hasEthernet: availableInterfaces.contains { $0.type == .wiredEthernet },
         hasCellular: availableInterfaces.contains { $0.type == .cellular }
      )

      invoke.resolve(SupportedConnectionTypesPayload(value: supportedTypes))
   }

   private func knownPath() -> NWPath? {
      stateQueue.sync { latestPath }
   }

   // Runs on stateQueue, which fixes the order of the messages.
   private func sendStatus(of path: NWPath) {
      guard let channel = statusChannel else { return }

      do {
         try channel.send(Self.connectionStatusPayload(path))
      } catch {
         Logger.error("Failed to send a connection status change: \(error)")
      }
   }

   // Adapter over `IosConnectivityMapper`
   // A satisfied path that uses only `.other` or
   // `.loopback` interfaces matches none of these and maps to `.unknown`.
   private static func connectionStatusPayload(_ path: NWPath) -> ConnectionStatus {
      IosConnectivityMapper.connectionStatus(
         isSatisfied: path.status == .satisfied,
         isExpensive: path.isExpensive,
         isConstrained: path.isConstrained,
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
