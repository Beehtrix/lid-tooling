package dev.lid.intellij.navigator

import com.intellij.notification.NotificationGroupManager
import com.intellij.notification.NotificationType
import com.intellij.openapi.Disposable
import com.intellij.openapi.application.ApplicationManager
import com.intellij.openapi.diagnostic.logger
import com.intellij.openapi.fileEditor.OpenFileDescriptor
import com.intellij.openapi.project.Project
import com.intellij.openapi.util.Disposer
import com.intellij.openapi.vfs.LocalFileSystem
import com.intellij.ui.jcef.JBCefApp
import com.intellij.ui.jcef.JBCefBrowser
import com.intellij.ui.jcef.JBCefBrowserBase
import com.intellij.ui.jcef.JBCefJSQuery
import com.redhat.devtools.lsp4ij.LanguageServerItem
import com.redhat.devtools.lsp4ij.LanguageServerManager
import com.redhat.devtools.lsp4ij.LanguageServersRegistry
import com.redhat.devtools.lsp4ij.ServerStatus
import com.redhat.devtools.lsp4ij.server.LanguageServerException
import dev.lid.intellij.LidLanguageServerFactory
import org.eclipse.lsp4j.jsonrpc.ResponseErrorException
import java.awt.BorderLayout
import java.nio.file.Path
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import javax.swing.JLabel
import javax.swing.JPanel
import javax.swing.SwingConstants

/**
 * The Intent Navigator tool window: a JCEF browser hosting the shared page
 * (extensions/navigator-ui, bundled as `navigator/navigator.js`).
 *
 * The panel only relays: the page asks `lid-lsp` for the graph (`lid/graph`)
 * and sends edits as `workspace/executeCommand`; the panel forwards both to
 * the LSP4IJ server and posts the answer back. The server's `lid/graphChanged`
 * notification, which [dev.lid.intellij.LidLanguageClient] publishes on
 * [LidNavigatorListener.TOPIC], tells the page to re-request the graph.
 *
 * Opening the page, and each request from it, starts an enabled server that is
 * down; a status change never does. A server the user stopped (or LSP4IJ
 * disabled after crashes, or the settings disable) is never started, and the
 * page says so. While the page shows a graph the panel holds a keep-alive
 * lease on the server, so LSP4IJ does not stop it for want of open documents:
 * live reload needs it running.
 */
class LidNavigatorPanel(private val project: Project) : JPanel(BorderLayout()), Disposable {

    private var browser: JBCefBrowser? = null

    /** Set once the page has said `ready`; nothing is posted before. */
    @Volatile
    private var pageReady = false

    /** Set while a server this panel started has not reached `started` (or failed) yet. */
    @Volatile
    private var startRequested = false

    /** Set once the page has been told it can fetch the graph, cleared when told it cannot. */
    @Volatile
    private var graphShown = false

    /** Page requests sent to the server and not answered yet, by page request id. */
    private val inFlight = ConcurrentHashMap<Long, CompletableFuture<*>>()

    /** Keeps the started server alive while the page is open; see the class comment. Closed on dispose. */
    private val lease = LeaseSlot<LanguageServerItem>(acquire = { it.keepAlive() }, identity = { it.server })

    init {
        if (!JBCefApp.isSupported()) {
            add(
                JLabel(
                    "<html><center>JCEF not supported.<br>Use a JetBrains Runtime (JBR) to enable the Intent Navigator.</center></html>",
                    SwingConstants.CENTER,
                ),
            )
        } else {
            val b = JBCefBrowser()
            browser = b
            Disposer.register(this, b)
            val query = JBCefJSQuery.create(b as JBCefBrowserBase)
            Disposer.register(b, query)
            query.addHandler { json ->
                onPageMessage(json)
                null
            }

            project.messageBus.connect(this).subscribe(
                LidNavigatorListener.TOPIC,
                object : LidNavigatorListener {
                    override fun graphChanged() {
                        if (pageReady) post(NavigatorBridge.graphChanged())
                    }

                    override fun serverStatusChanged(status: ServerStatus) {
                        // Not on `starting`, which a request's own start causes.
                        if (status == ServerStatus.stopping || status == ServerStatus.stopped) failInFlight()
                        if (status == ServerStatus.started || status == ServerStatus.stopped) startRequested = false
                        // LSP4IJ reports status changes holding the server wrapper's lock.
                        if (pageReady) pooled(::postNotRunning) { sync() }
                    }
                },
            )

            add(b.component, BorderLayout.CENTER)
            b.loadHTML(shell(query.inject("msgJson")))
        }
    }

    private fun shell(postMessage: String): String {
        val bundle = javaClass.getResource("/navigator/navigator.js")?.readText()
            ?: error("navigator/navigator.js is missing from the plugin")
        val root = project.basePath?.let { Path.of(it).toUri().toString() } ?: ""
        return NavigatorBridge.shellHtml(root, postMessage, bundle)
    }

    // ── Page messages ────────────────────────────────────────────────────────

    private fun onPageMessage(json: String) {
        when (val msg = NavigatorBridge.parse(json)) {
            null -> LOG.warn("LID Navigator: ignoring malformed page message")
            PageMessage.Ready -> {
                pageReady = true
                // Starting takes the server wrapper's lock: keep it off the JCEF thread.
                pooled(::postNotRunning) { startAndSync() }
            }
            is PageMessage.OpenFile -> openFile(msg.path, msg.line)
            is PageMessage.Lsp -> forward(msg)
        }
    }

    /** The page has just opened: start the server if it is enabled and down, then sync. */
    private fun startAndSync() {
        val manager = LanguageServerManager.getInstance(project)
        if (serverEnabled() && manager.getServerStatus(SERVER_ID) in DOWN) {
            try {
                manager.start(SERVER_ID, LanguageServerManager.StartOptions().setForceStart(true))
                startRequested = true
            } catch (e: LanguageServerException) {
                LOG.warn("LID Navigator: could not start the language server", e)
                postNotRunning()
                return
            }
        }
        sync()
        if (startRequested) {
            // Wait for the server this panel started; its `started` status syncs too.
            manager.getLanguageServer(SERVER_ID).whenComplete { _, error ->
                if (error != null) LOG.warn("LID Navigator: the language server did not start", error)
                startRequested = false
                pooled(::postNotRunning) { sync() }
            }
        }
    }

    /** Tell the page what it can do with the server as it is now. Never starts it. */
    private fun sync() {
        if (!pageReady) return
        val status = LanguageServerManager.getInstance(project).getServerStatus(SERVER_ID)
        val started = if (status == ServerStatus.started) startedServer() else null
        // A started server not listed yet keeps whatever lease there is.
        if (status != ServerStatus.started) holdLease(null) else if (started != null) holdLease(started)
        val message = NavigatorBridge.availability(status, serverEnabled(), startRequested, started?.serverCapabilities, graphShown)
            ?: return
        graphShown = message == NavigatorBridge.graphChanged()
        post(message)
    }

    /** Hold one keep-alive lease, on [item] (the started server) or on nothing. */
    private fun holdLease(item: LanguageServerItem?) {
        lease.hold(item?.takeUnless { project.isDisposed })
    }

    private fun forward(msg: PageMessage.Lsp) {
        val send: (LidLanguageServerApi) -> CompletableFuture<*> =
            when (val call = NavigatorBridge.lspCall(msg.method, msg.params)) {
                is LspCall.Rejected -> {
                    post(NavigatorBridge.lspError(msg.id, call.message))
                    return
                }
                is LspCall.Graph -> { api -> api.graph(call.params) }
                is LspCall.ExecuteCommand -> { api -> api.workspaceService.executeCommand(call.params) }
            }
        val route = NavigatorBridge.requestRoute(serverEnabled())
        if (route is RequestRoute.Refuse) {
            post(NavigatorBridge.lspError(msg.id, route.message))
            return
        }
        // Set once the request is with the server; from then on failInFlight may answer it first.
        val sent = AtomicBoolean(false)
        // Finding (and maybe starting) the server takes LSP4IJ locks: not on the JCEF thread.
        pooled({ post(NavigatorBridge.lspError(msg.id, NavigatorBridge.SERVER_NOT_RUNNING)) }) {
            LanguageServerManager.getInstance(project).getLanguageServer(SERVER_ID)
                .thenCompose { item ->
                    item?.initializedServer?.thenApply<LanguageServerItem?> { item }
                        ?: CompletableFuture.completedFuture(null)
                }
                .thenCompose { item ->
                    val api = item?.server as? LidLanguageServerApi
                        ?: throw IllegalStateException(NavigatorBridge.SERVER_NOT_RUNNING)
                    val future = send(api)
                    inFlight[msg.id] = future
                    sent.set(true)
                    future
                }
                .whenComplete { result, error ->
                    // A sent request the server's stop already answered.
                    if (sent.get() && inFlight.remove(msg.id) == null) return@whenComplete
                    // Outside pooled()'s catch: answer the page even if building the answer throws.
                    val answer = try {
                        if (error == null) NavigatorBridge.lspResult(msg.id, result)
                        else NavigatorBridge.lspError(msg.id, errorMessage(error))
                    } catch (e: RuntimeException) {
                        LOG.warn("LID Navigator: could not answer ${msg.method}", e)
                        NavigatorBridge.lspError(msg.id, errorMessage(e))
                    }
                    post(answer)
                }
        }
    }

    /** The server stopped: answer every request it will not, so the page never waits forever. */
    private fun failInFlight() {
        for (id in inFlight.keys.toList()) {
            if (inFlight.remove(id) != null) post(NavigatorBridge.lspError(id, NavigatorBridge.SERVER_NOT_RUNNING))
        }
    }

    /** The started server, if any; looking does not start one. */
    private fun startedServer(): LanguageServerItem? =
        LanguageServerManager.getInstance(project).getStartedLanguageServers(SERVER_ID).firstOrNull()

    /** False when the user stopped the server, LSP4IJ disabled it after crashes, or it is disabled in settings. */
    private fun serverEnabled(): Boolean =
        LanguageServersRegistry.getInstance().getServerDefinition(SERVER_ID)?.isEnabled(project) == true

    private fun openFile(path: String, line: Int?) {
        // The refresh touches the disk: find the file off the EDT, open it on it.
        pooled {
            val vf = LocalFileSystem.getInstance().refreshAndFindFileByPath(path)
            ApplicationManager.getApplication().invokeLater {
                if (project.isDisposed) return@invokeLater
                if (vf == null) {
                    NotificationGroupManager.getInstance()
                        .getNotificationGroup("LID")
                        .createNotification("LID Navigator: could not open $path", NotificationType.ERROR)
                        .notify(project)
                    return@invokeLater
                }
                val desc = if (line != null && line > 0) OpenFileDescriptor(project, vf, line - 1, 0)
                else OpenFileDescriptor(project, vf)
                desc.navigate(true)
            }
        }
    }

    /** Run [task] on a pooled thread; if it throws, log it and run [onFailure]. */
    private fun pooled(onFailure: () -> Unit = {}, task: () -> Unit) {
        ApplicationManager.getApplication().executeOnPooledThread {
            if (project.isDisposed) return@executeOnPooledThread
            try {
                task()
            } catch (e: RuntimeException) {
                LOG.warn("LID Navigator", e)
                onFailure()
            }
        }
    }

    private fun postNotRunning() {
        graphShown = false
        post(NavigatorBridge.serverUnavailable(NavigatorBridge.SERVER_NOT_RUNNING))
    }

    private fun post(messageJson: String) {
        val b = browser ?: return
        if (b.isDisposed) return
        b.cefBrowser.executeJavaScript(NavigatorBridge.dispatchScript(messageJson), b.cefBrowser.url ?: "about:blank", 0)
    }

    override fun dispose() {
        pageReady = false
        inFlight.clear()
        lease.close()
        browser = null
    }

    private companion object {
        val LOG = logger<LidNavigatorPanel>()
        const val SERVER_ID = LidLanguageServerFactory.SERVER_ID

        /** Statuses in which opening the page starts the server. */
        val DOWN = setOf(ServerStatus.none, ServerStatus.stopped)

        /** A JSON-RPC error's own message (the page shows it), else the failure's. */
        fun errorMessage(error: Throwable): String {
            val chain = generateSequence(error) { it.cause }
            chain.filterIsInstance<ResponseErrorException>().firstOrNull()?.let { return it.responseError.message }
            val root = chain.last()
            return root.message ?: root.toString()
        }
    }
}
