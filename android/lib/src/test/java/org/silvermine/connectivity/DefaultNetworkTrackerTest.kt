package org.silvermine.connectivity

import org.junit.Assert.assertEquals
import org.junit.Test

class DefaultNetworkTrackerTest {
   private fun tracker(reportsBlockedStatus: Boolean): DefaultNetworkTracker<String, String> {
      return DefaultNetworkTracker(reportsBlockedStatus)
   }

   @Test
   fun `test that a fresh tracker is pending until the first callback`() {
      assertEquals(DefaultNetworkStatus.Pending, tracker(reportsBlockedStatus = true).status())
      assertEquals(DefaultNetworkStatus.Pending, tracker(reportsBlockedStatus = false).status())
   }

   @Test
   fun `test that a loss before any other callback leaves the status pending`() {
      val tracker = tracker(reportsBlockedStatus = false)

      tracker.onLost("wifi")
      assertEquals(DefaultNetworkStatus.Pending, tracker.status())
   }

   @Test
   fun `test that a new network is pending until its capabilities arrive`() {
      val tracker = tracker(reportsBlockedStatus = false)

      tracker.onAvailable("wifi")
      assertEquals(DefaultNetworkStatus.Pending, tracker.status())

      tracker.onCapabilitiesChanged("wifi", "wifi-capabilities")
      assertEquals(DefaultNetworkStatus.Available("wifi-capabilities"), tracker.status())
   }

   @Test
   fun `test that a new network is pending until its blocked status arrives when reported`() {
      val tracker = tracker(reportsBlockedStatus = true)

      tracker.onAvailable("wifi")
      tracker.onCapabilitiesChanged("wifi", "wifi-capabilities")
      assertEquals(DefaultNetworkStatus.Pending, tracker.status())

      tracker.onBlockedStatusChanged("wifi", false)
      assertEquals(DefaultNetworkStatus.Available("wifi-capabilities"), tracker.status())
   }

   @Test
   fun `test that a blocked network reports disconnected until it is unblocked`() {
      val tracker = tracker(reportsBlockedStatus = true)

      tracker.onAvailable("wifi")
      tracker.onCapabilitiesChanged("wifi", "wifi-capabilities")
      tracker.onBlockedStatusChanged("wifi", true)
      assertEquals(DefaultNetworkStatus.Disconnected, tracker.status())

      tracker.onCapabilitiesChanged("wifi", "validated-wifi-capabilities")
      assertEquals(DefaultNetworkStatus.Disconnected, tracker.status())

      tracker.onBlockedStatusChanged("wifi", false)
      assertEquals(DefaultNetworkStatus.Available("validated-wifi-capabilities"), tracker.status())
   }

   @Test
   fun `test that a block reported before the capabilities reports disconnected`() {
      val tracker = tracker(reportsBlockedStatus = true)

      tracker.onAvailable("wifi")
      tracker.onBlockedStatusChanged("wifi", true)
      assertEquals(DefaultNetworkStatus.Disconnected, tracker.status())
   }

   @Test
   fun `test that new capabilities replace the previous ones`() {
      val tracker = tracker(reportsBlockedStatus = false)

      tracker.onAvailable("wifi")
      tracker.onCapabilitiesChanged("wifi", "unvalidated-wifi-capabilities")
      tracker.onCapabilitiesChanged("wifi", "validated-wifi-capabilities")
      assertEquals(DefaultNetworkStatus.Available("validated-wifi-capabilities"), tracker.status())
   }

   @Test
   fun `test that losing the default network reports disconnected`() {
      val tracker = tracker(reportsBlockedStatus = true)

      tracker.onAvailable("wifi")
      tracker.onCapabilitiesChanged("wifi", "wifi-capabilities")
      tracker.onBlockedStatusChanged("wifi", false)
      tracker.onLost("wifi")
      assertEquals(DefaultNetworkStatus.Disconnected, tracker.status())
   }

   @Test
   fun `test that a network taking over after a loss is pending until it is complete`() {
      val tracker = tracker(reportsBlockedStatus = true)

      tracker.onAvailable("wifi")
      tracker.onCapabilitiesChanged("wifi", "wifi-capabilities")
      tracker.onBlockedStatusChanged("wifi", false)

      // Android reports the loss of the default network before the network that
      // replaces it.
      tracker.onLost("wifi")
      assertEquals(DefaultNetworkStatus.Disconnected, tracker.status())

      tracker.onAvailable("cellular")
      assertEquals(DefaultNetworkStatus.Pending, tracker.status())

      tracker.onCapabilitiesChanged("cellular", "cellular-capabilities")
      assertEquals(DefaultNetworkStatus.Pending, tracker.status())

      tracker.onBlockedStatusChanged("cellular", false)
      assertEquals(DefaultNetworkStatus.Available("cellular-capabilities"), tracker.status())
   }

   @Test
   fun `test that losing a network replaced as the default is ignored`() {
      val tracker = tracker(reportsBlockedStatus = false)

      tracker.onAvailable("wifi")
      tracker.onCapabilitiesChanged("wifi", "wifi-capabilities")
      tracker.onAvailable("cellular")
      tracker.onCapabilitiesChanged("cellular", "cellular-capabilities")
      tracker.onLost("wifi")
      assertEquals(DefaultNetworkStatus.Available("cellular-capabilities"), tracker.status())
   }

   @Test
   fun `test that a new default network does not inherit the previous network state`() {
      val tracker = tracker(reportsBlockedStatus = true)

      tracker.onAvailable("wifi")
      tracker.onCapabilitiesChanged("wifi", "wifi-capabilities")
      tracker.onBlockedStatusChanged("wifi", true)
      tracker.onAvailable("cellular")
      assertEquals(DefaultNetworkStatus.Pending, tracker.status())

      tracker.onCapabilitiesChanged("cellular", "cellular-capabilities")
      assertEquals(DefaultNetworkStatus.Pending, tracker.status())

      tracker.onBlockedStatusChanged("cellular", false)
      assertEquals(DefaultNetworkStatus.Available("cellular-capabilities"), tracker.status())
   }

   @Test
   fun `test that a callback for another network makes it the default`() {
      val tracker = tracker(reportsBlockedStatus = false)

      tracker.onAvailable("wifi")
      tracker.onCapabilitiesChanged("wifi", "wifi-capabilities")
      tracker.onCapabilitiesChanged("cellular", "cellular-capabilities")
      assertEquals(DefaultNetworkStatus.Available("cellular-capabilities"), tracker.status())

      tracker.onLost("cellular")
      assertEquals(DefaultNetworkStatus.Disconnected, tracker.status())
   }

   @Test
   fun `test that a blocked status for another network makes it the default`() {
      val tracker = tracker(reportsBlockedStatus = true)

      tracker.onAvailable("wifi")
      tracker.onCapabilitiesChanged("wifi", "wifi-capabilities")
      tracker.onBlockedStatusChanged("wifi", false)
      tracker.onBlockedStatusChanged("cellular", false)
      assertEquals(DefaultNetworkStatus.Pending, tracker.status())

      tracker.onCapabilitiesChanged("cellular", "cellular-capabilities")
      assertEquals(DefaultNetworkStatus.Available("cellular-capabilities"), tracker.status())
   }

   @Test
   fun `test that a network is usable without a blocked status when none is reported`() {
      val tracker = tracker(reportsBlockedStatus = false)

      tracker.onCapabilitiesChanged("wifi", "wifi-capabilities")
      assertEquals(DefaultNetworkStatus.Available("wifi-capabilities"), tracker.status())
   }
}
