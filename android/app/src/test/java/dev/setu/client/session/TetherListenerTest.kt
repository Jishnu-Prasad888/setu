package dev.setu.client.session

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TetherListenerTest {
    private fun ip(s: String) = s.split('.').map { it.toInt().toByte() }.toByteArray()

    @Test
    fun matchesTetheringSubnetOnly() {
        // Tablet's tethering address vs. the computer's beacon source.
        assertTrue(TetherListener.sameSubnet(ip("10.71.55.72"), ip("10.71.55.31"), 24))
        // The tablet's Wi-Fi address must never be chosen for that host.
        assertFalse(TetherListener.sameSubnet(ip("192.168.1.33"), ip("10.71.55.31"), 24))
        assertFalse(TetherListener.sameSubnet(ip("10.71.56.2"), ip("10.71.55.31"), 24))
        assertTrue(TetherListener.sameSubnet(ip("10.71.56.2"), ip("10.71.55.31"), 16))
        assertFalse(TetherListener.sameSubnet(ip("10.0.0.1"), ip("10.0.0.2"), 0))
    }
}
