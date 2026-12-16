package dev.lid.intellij.ui

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Order
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.assertThrows
import java.io.IOException

/** Choosing the Navigator's DevTools target; needs no IDE. */
@Order(0)
class CdpTargetsTest {
    private class Target(val url: String, val closed: MutableList<String>) : AutoCloseable {
        override fun close() {
            closed += url
        }
    }

    @Test
    fun aTargetThatRefusesTheConnectionIsSkipped() {
        val closed = mutableListOf<String>()
        val found = Cdp.firstAccepted(
            listOf("ws://refused", "ws://other", "ws://navigator"),
            connect = { url -> if (url == "ws://refused") throw IOException("refused") else Target(url, closed) },
            accepts = { it.url == "ws://navigator" },
        )
        assertEquals("ws://navigator", found?.url)
        assertEquals(listOf("ws://other"), closed)
    }

    @Test
    fun aTargetWhoseCheckFailsIsClosedAndSkipped() {
        val closed = mutableListOf<String>()
        val found = Cdp.firstAccepted(
            listOf("ws://broken", "ws://navigator"),
            connect = { url -> Target(url, closed) },
            accepts = { if (it.url == "ws://broken") error("eval failed") else true },
        )
        assertEquals("ws://navigator", found?.url)
        assertEquals(listOf("ws://broken"), closed)
    }

    @Test
    fun allTargetsUnreachableThrowsTheCause() {
        val failure = assertThrows<IOException> {
            Cdp.firstAccepted(
                listOf("ws://a", "ws://b"),
                connect = { url -> throw IOException("refused $url") },
                accepts = { _: AutoCloseable -> true },
            )
        }
        assertEquals("refused ws://b", failure.message)
        assertEquals(listOf("refused ws://a"), failure.suppressed.map { it.message })
    }

    @Test
    fun aTargetCheckThatThrowsIsReportedWhenNoneIsTaken() {
        val closed = mutableListOf<String>()
        val failure = assertThrows<IllegalStateException> {
            Cdp.firstAccepted(
                listOf("ws://broken"),
                connect = { url -> Target(url, closed) },
                accepts = { error("eval failed") },
            )
        }
        assertEquals("eval failed", failure.message)
        assertEquals(listOf("ws://broken"), closed)
    }

    @Test
    fun reachableTargetsThatDoNotMatchAreNull() {
        val closed = mutableListOf<String>()
        val found = Cdp.firstAccepted(
            listOf("ws://first", "ws://second"),
            connect = { url -> Target(url, closed) },
            accepts = { false },
        )
        assertNull(found)
        assertEquals(listOf("ws://first", "ws://second"), closed)
    }
}
