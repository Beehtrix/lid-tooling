package dev.lid.intellij.ui

import com.google.gson.JsonObject
import com.google.gson.JsonParser
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * Chrome DevTools Protocol client for a JCEF page. The IDE runs with
 * -Dide.browser.jcef.debug.port=9222, so the Navigator's browser is a CDP
 * target; input events sent here reach the page as real mouse and keyboard
 * events.
 */
class Cdp private constructor(private val ws: WebSocket, private val pending: ConcurrentHashMap<Int, CompletableFuture<JsonObject>>) : AutoCloseable {
    private val ids = AtomicInteger()

    fun send(method: String, params: JsonObject = JsonObject()): JsonObject {
        val id = ids.incrementAndGet()
        val f = CompletableFuture<JsonObject>()
        pending[id] = f
        val msg = JsonObject().apply {
            addProperty("id", id)
            addProperty("method", method)
            add("params", params)
        }
        ws.send(msg.toString())
        val r = f.get(15, TimeUnit.SECONDS)
        r.getAsJsonObject("error")?.let { error("$method: $it") }
        return r.getAsJsonObject("result")
    }

    /** Evaluate [expr] in the page; the value comes back as a string. */
    fun eval(expr: String): String {
        val r = send(
            "Runtime.evaluate",
            JsonObject().apply {
                addProperty("expression", "(function(){ var v = ($expr); return v === undefined || v === null ? '' : String(v); })()")
                addProperty("returnByValue", true)
            },
        )
        r.getAsJsonObject("exceptionDetails")?.let { error("eval failed: $it") }
        return r.getAsJsonObject("result")?.get("value")?.asString ?: ""
    }

    fun mouse(type: String, x: Double, y: Double, button: String = "left", clicks: Int = 1) {
        send(
            "Input.dispatchMouseEvent",
            JsonObject().apply {
                addProperty("type", type)
                addProperty("x", x)
                addProperty("y", y)
                addProperty("button", button)
                addProperty("buttons", if (button == "right") 2 else 1)
                addProperty("clickCount", clicks)
            },
        )
    }

    fun click(x: Double, y: Double, button: String = "left", clicks: Int = 1) {
        mouse("mouseMoved", x, y, "none", 0)
        for (n in 1..clicks) {
            mouse("mousePressed", x, y, button, n)
            mouse("mouseReleased", x, y, button, n)
        }
    }

    fun type(text: String) {
        send("Input.insertText", JsonObject().apply { addProperty("text", text) })
    }

    override fun close() {
        ws.close(1000, null)
    }

    companion object {
        private val http = OkHttpClient.Builder().readTimeout(0, TimeUnit.MILLISECONDS).build()

        /**
         * Attach to the first page target for which [isTarget] evaluates truthy.
         * Returns null only when no target matches; throws the last failure when
         * no target matched and at least one target could not be reached or checked.
         */
        fun attach(port: Int, isTarget: String): Cdp? {
            val list = http.newCall(Request.Builder().url("http://127.0.0.1:$port/json").build()).execute().use {
                JsonParser.parseString(it.body!!.string()).asJsonArray
            }
            val urls = list.map { it.asJsonObject }
                .filter { it.get("type")?.asString == "page" }
                .mapNotNull { it.get("webSocketDebuggerUrl")?.asString }
            return firstAccepted(urls, ::connect) { it.eval(isTarget) == "true" }
        }

        /**
         * The first of [urls] that [connect] reaches and [accepts] takes. A
         * target that refuses or times out is skipped, so it cannot hide the
         * ones after it. When no target is taken and any failed, the last
         * failure is thrown with the earlier ones suppressed; null means every
         * target was reached and none matched.
         */
        internal fun <T : AutoCloseable> firstAccepted(urls: List<String>, connect: (String) -> T, accepts: (T) -> Boolean): T? {
            var failure: Exception? = null
            fun record(e: Exception) {
                failure?.let { e.addSuppressed(it) }
                failure = e
            }
            for (url in urls) {
                val target = try {
                    connect(url)
                } catch (e: Exception) {
                    record(e)
                    continue
                }
                val taken = try {
                    accepts(target)
                } catch (e: Exception) {
                    record(e)
                    false
                }
                if (taken) return target
                target.close()
            }
            failure?.let { throw it }
            return null
        }

        private fun connect(url: String): Cdp {
            val pending = ConcurrentHashMap<Int, CompletableFuture<JsonObject>>()
            val opened = CompletableFuture<Unit>()
            val ws = http.newWebSocket(
                Request.Builder().url(url).build(),
                object : WebSocketListener() {
                    override fun onOpen(webSocket: WebSocket, response: Response) {
                        opened.complete(Unit)
                    }

                    override fun onMessage(webSocket: WebSocket, text: String) {
                        val o = JsonParser.parseString(text).asJsonObject
                        val id = o.get("id")?.asInt ?: return
                        pending.remove(id)?.complete(o)
                    }

                    override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                        opened.completeExceptionally(t)
                        pending.values.forEach { it.completeExceptionally(t) }
                    }
                },
            )
            opened.get(10, TimeUnit.SECONDS)
            return Cdp(ws, pending)
        }
    }
}
