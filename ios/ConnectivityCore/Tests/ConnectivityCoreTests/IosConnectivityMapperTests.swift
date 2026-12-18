import Foundation
import XCTest
@testable import ConnectivityCore

final class IosConnectivityMapperTests: XCTestCase {
   func testSatisfiedPathReportsItsFlagsAndType() {
      for flags in 0..<32 {
         let isExpensive = (flags & 1) != 0
         let isConstrained = (flags & 2) != 0
         let hasWifi = (flags & 4) != 0
         let hasEthernet = (flags & 8) != 0
         let hasCellular = (flags & 16) != 0

         let status = IosConnectivityMapper.connectionStatus(
            isSatisfied: true,
            isExpensive: isExpensive,
            isConstrained: isConstrained,
            hasWifi: hasWifi,
            hasEthernet: hasEthernet,
            hasCellular: hasCellular
         )

         XCTAssertEqual(
            status,
            ConnectionStatus(
               connected: true,
               metered: isExpensive,
               constrained: isConstrained,
               captivePortal: nil,
               connectionType: IosConnectivityMapper.connectionType(
                  hasWifi: hasWifi,
                  hasEthernet: hasEthernet,
                  hasCellular: hasCellular
               )
            ),
            "flags \(flags)"
         )
      }
   }

   func testSatisfiedPathWithoutKnownInterfaceIsConnectedWithUnknownType() {
      XCTAssertEqual(
         IosConnectivityMapper.connectionStatus(
            isSatisfied: true,
            isExpensive: false,
            isConstrained: false,
            hasWifi: false,
            hasEthernet: false,
            hasCellular: false
         ),
         ConnectionStatus(
            connected: true,
            metered: false,
            constrained: false,
            captivePortal: nil,
            connectionType: .unknown
         )
      )
   }

   func testUnsatisfiedPathIsDisconnectedWhateverItsFlags() {
      for flags in 0..<32 {
         let status = IosConnectivityMapper.connectionStatus(
            isSatisfied: false,
            isExpensive: (flags & 1) != 0,
            isConstrained: (flags & 2) != 0,
            hasWifi: (flags & 4) != 0,
            hasEthernet: (flags & 8) != 0,
            hasCellular: (flags & 16) != 0
         )

         XCTAssertEqual(status, .disconnected, "flags \(flags)")
      }
   }

   func testDisconnectedHasTheDefaultFlagsAndUnknownType() {
      XCTAssertEqual(
         ConnectionStatus.disconnected,
         ConnectionStatus(
            connected: false,
            metered: false,
            constrained: false,
            captivePortal: false,
            connectionType: .unknown
         )
      )
   }

   func testConnectionStatusEncodesTheGuestKeys() throws {
      let encoder = JSONEncoder()
      encoder.outputFormatting = .sortedKeys

      let json = try encoder.encode(
         ConnectionStatus(
            connected: true,
            metered: true,
            constrained: false,
            captivePortal: nil,
            connectionType: .wifi
         )
      )

      XCTAssertEqual(
         String(decoding: json, as: UTF8.self),
         #"{"connected":true,"connectionType":"wifi","constrained":false,"metered":true}"#
      )
   }

   func testDisconnectedEncodesAKnownCaptivePortal() throws {
      let encoder = JSONEncoder()
      encoder.outputFormatting = .sortedKeys

      let json = try encoder.encode(ConnectionStatus.disconnected)

      XCTAssertEqual(
         String(decoding: json, as: UTF8.self),
         #"{"captivePortal":false,"connected":false,"connectionType":"unknown","constrained":false,"metered":false}"#
      )
   }

   func testWifiTakesPriorityOverEverything() {
      XCTAssertEqual(
         IosConnectivityMapper.connectionType(
            hasWifi: true,
            hasEthernet: true,
            hasCellular: true
         ),
         .wifi
      )
   }

   func testEthernetWhenNoWifi() {
      XCTAssertEqual(
         IosConnectivityMapper.connectionType(
            hasWifi: false,
            hasEthernet: true,
            hasCellular: true
         ),
         .ethernet
      )
   }

   func testCellularWhenNoWifiOrEthernet() {
      XCTAssertEqual(
         IosConnectivityMapper.connectionType(
            hasWifi: false,
            hasEthernet: false,
            hasCellular: true
         ),
         .cellular
      )
   }

   func testUnknownWhenNoKnownInterfaceIsPresent() {
      XCTAssertEqual(
         IosConnectivityMapper.connectionType(
            hasWifi: false,
            hasEthernet: false,
            hasCellular: false
         ),
         .unknown
      )
   }

   func testSerializedRawValuesMatchGuestContract() {
      XCTAssertEqual(ConnectionType.wifi.rawValue, "wifi")
      XCTAssertEqual(ConnectionType.ethernet.rawValue, "ethernet")
      XCTAssertEqual(ConnectionType.cellular.rawValue, "cellular")
      XCTAssertEqual(ConnectionType.unknown.rawValue, "unknown")
   }

   func testSupportedConnectionTypesListsAllTransportsInStableOrder() {
      XCTAssertEqual(
         IosConnectivityMapper.supportedConnectionTypes(
            isSatisfied: true,
            hasWifi: true,
            hasEthernet: true,
            hasCellular: true
         ),
         [.wifi, .ethernet, .cellular]
      )
   }

   func testSupportedConnectionTypesOmitsAbsentTransports() {
      XCTAssertEqual(
         IosConnectivityMapper.supportedConnectionTypes(
            isSatisfied: true,
            hasWifi: true,
            hasEthernet: false,
            hasCellular: true
         ),
         [.wifi, .cellular]
      )
   }

   func testSupportedConnectionTypesListsOnlyEthernet() {
      XCTAssertEqual(
         IosConnectivityMapper.supportedConnectionTypes(
            isSatisfied: true,
            hasWifi: false,
            hasEthernet: true,
            hasCellular: false
         ),
         [.ethernet]
      )
   }

   func testSupportedConnectionTypesListsOnlyCellular() {
      XCTAssertEqual(
         IosConnectivityMapper.supportedConnectionTypes(
            isSatisfied: true,
            hasWifi: false,
            hasEthernet: false,
            hasCellular: true
         ),
         [.cellular]
      )
   }

   func testSupportedConnectionTypesIsEmptyWhenNoKnownInterfaceIsPresent() {
      XCTAssertEqual(
         IosConnectivityMapper.supportedConnectionTypes(
            isSatisfied: true,
            hasWifi: false,
            hasEthernet: false,
            hasCellular: false
         ),
         []
      )
   }

   func testSupportedConnectionTypesIsEmptyWhenPathIsUnsatisfied() {
      XCTAssertEqual(
         IosConnectivityMapper.supportedConnectionTypes(
            isSatisfied: false,
            hasWifi: true,
            hasEthernet: true,
            hasCellular: true
         ),
         []
      )
   }
}
