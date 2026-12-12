package dev.lid.intellij.navigator

import com.intellij.openapi.Disposable
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test

class LeaseSlotTest {
    /** A server and the leases taken on it that are not released yet. */
    private class Server {
        var open = 0
        var taken = 0
    }

    private fun slot() = LeaseSlot<Server>(
        acquire = { s ->
            s.open++
            s.taken++
            Disposable { s.open-- }
        },
        identity = { it },
    )

    @Test
    fun `holds one lease and keeps it while the same server is held`() {
        val a = Server()
        val slot = slot()
        slot.hold(a)
        slot.hold(a)
        assertEquals(1, a.open)
        assertEquals(1, a.taken)
    }

    @Test
    fun `moving to another server or to nothing releases the old lease`() {
        val a = Server()
        val b = Server()
        val slot = slot()
        slot.hold(a)
        slot.hold(b)
        assertEquals(0, a.open)
        assertEquals(1, b.open)
        slot.hold(null)
        assertEquals(0, b.open)
    }

    @Test
    fun `close releases the lease`() {
        val a = Server()
        val slot = slot()
        slot.hold(a)
        slot.close()
        assertEquals(0, a.open)
    }

    @Test
    fun `a hold that comes after close takes no lease`() {
        // A sync that passed its page-ready check before the panel was disposed.
        val a = Server()
        val slot = slot()
        slot.close()
        slot.hold(a)
        assertEquals(0, a.open)
        assertEquals(0, a.taken)
    }
}
