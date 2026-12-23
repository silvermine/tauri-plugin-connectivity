public enum ConnectionType: String, Encodable {
   case wifi
   case ethernet
   case cellular
   case unknown
}

/// The connection status the plugin reports. Its keys match the guest's
/// `ConnectionStatus`.
public struct ConnectionStatus: Encodable, Equatable {
   public let connected: Bool
   public let metered: Bool
   public let constrained: Bool
   /// `nil` when not known. The encoded status then has no `captivePortal` key.
   public let captivePortal: Bool?
   public let connectionType: ConnectionType

   public static var disconnected: ConnectionStatus {
      ConnectionStatus(
         connected: false,
         metered: false,
         constrained: false,
         captivePortal: false,
         connectionType: .unknown
      )
   }
}

/// Priority logic:
/// (wifi → ethernet → cellular → unknown)
public enum IosConnectivityMapper {
   /// The status of a path. A path that is not satisfied is `disconnected`
   /// whatever its flags, so a flag that changes while the path stays
   /// unusable does not change the status.
   public static func connectionStatus(
      isSatisfied: Bool,
      isExpensive: Bool,
      isConstrained: Bool,
      hasWifi: Bool,
      hasEthernet: Bool,
      hasCellular: Bool
   ) -> ConnectionStatus {
      guard isSatisfied else {
         return .disconnected
      }

      // NWPath has no public captive portal signal, so only a disconnected path is known.
      return ConnectionStatus(
         connected: true,
         metered: isExpensive,
         constrained: isConstrained,
         captivePortal: nil,
         connectionType: connectionType(
            hasWifi: hasWifi,
            hasEthernet: hasEthernet,
            hasCellular: hasCellular
         )
      )
   }

   public static func connectionType(
      hasWifi: Bool,
      hasEthernet: Bool,
      hasCellular: Bool
   ) -> ConnectionType {
      supportedConnectionTypes(
         isSatisfied: true,
         hasWifi: hasWifi,
         hasEthernet: hasEthernet,
         hasCellular: hasCellular
      ).first ?? .unknown
   }

   /// The supported transports of the current path, deduplicated in stable API
   /// order. A path that is not satisfied yields an empty list whatever its
   /// interfaces, as does a satisfied path that exposes none of these (for
   /// example one using only `.other` or `.loopback`).
   public static func supportedConnectionTypes(
      isSatisfied: Bool,
      hasWifi: Bool,
      hasEthernet: Bool,
      hasCellular: Bool
   ) -> [ConnectionType] {
      guard isSatisfied else {
         return []
      }

      var connectionTypes: [ConnectionType] = []

      if hasWifi {
         connectionTypes.append(.wifi)
      }

      if hasEthernet {
         connectionTypes.append(.ethernet)
      }

      if hasCellular {
         connectionTypes.append(.cellular)
      }

      return connectionTypes
   }
}
