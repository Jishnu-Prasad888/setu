package dev.setu.client.session

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TetherListenerTest {
    private fun ip(s: String) = s.split('.').map { it.toInt().toByte() }.toByteArray()

    @Test
    fun matchesTetheringSubnetOnly() {
        // Tablet's tethering address vs. the computer's beacon source.
        assertTrue(TetherListener.sameSubnet(ip("192.0.2.20"), ip("192.0.2.1"), 24))
        // The tablet's Wi-Fi address must never be chosen for that host.
        assertFalse(TetherListener.sameSubnet(ip("198.51.100.20"), ip("192.0.2.1"), 24))
        assertFalse(TetherListener.sameSubnet(ip("192.0.3.2"), ip("192.0.2.1"), 24))
        assertTrue(TetherListener.sameSubnet(ip("192.0.3.2"), ip("192.0.2.1"), 16))
        assertFalse(TetherListener.sameSubnet(ip("203.0.113.1"), ip("203.0.113.2"), 0))
    }
}
