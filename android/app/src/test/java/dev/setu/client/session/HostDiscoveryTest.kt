package dev.setu.client.session

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class HostDiscoveryTest {
    @Test
    fun parsesHostBeacon() {
        // Exactly what crates/bridge-cli/src/tether.rs sends.
        assertEquals(
            DiscoveredHost("192.0.2.10", 7878, "my-laptop"),
            HostDiscovery.parse("SETU1 7878 my-laptop", "192.0.2.10"),
        )
        assertEquals("computer", HostDiscovery.parse("SETU1 7878", "192.0.2.1")?.name)
    }

    @Test
    fun rejectsOtherTraffic() {
        assertNull(HostDiscovery.parse("HELLO 7878 x", "192.0.2.1"))
        assertNull(HostDiscovery.parse("SETU1 notaport x", "192.0.2.1"))
        assertNull(HostDiscovery.parse("SETU1 70000 x", "192.0.2.1"))
        assertNull(HostDiscovery.parse("", "192.0.2.1"))
    }
}
