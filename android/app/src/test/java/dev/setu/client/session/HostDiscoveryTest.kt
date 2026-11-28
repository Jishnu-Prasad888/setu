package dev.setu.client.session

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class HostDiscoveryTest {
    @Test
    fun parsesHostBeacon() {
        // Exactly what crates/bridge-cli/src/tether.rs sends.
        assertEquals(
            DiscoveredHost("10.71.55.219", 7878, "pop-os"),
            HostDiscovery.parse("SETU1 7878 pop-os", "10.71.55.219"),
        )
        assertEquals("computer", HostDiscovery.parse("SETU1 7878", "1.2.3.4")?.name)
    }

    @Test
    fun rejectsOtherTraffic() {
        assertNull(HostDiscovery.parse("HELLO 7878 x", "1.2.3.4"))
        assertNull(HostDiscovery.parse("SETU1 notaport x", "1.2.3.4"))
        assertNull(HostDiscovery.parse("SETU1 70000 x", "1.2.3.4"))
        assertNull(HostDiscovery.parse("", "1.2.3.4"))
    }
}
