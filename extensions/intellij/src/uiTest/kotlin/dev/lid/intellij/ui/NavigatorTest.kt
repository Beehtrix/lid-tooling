package dev.lid.intellij.ui

import dev.lid.intellij.ui.Ide.waitFor
import dev.lid.intellij.ui.Ide.waitUntil
import org.junit.jupiter.api.AfterAll
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.BeforeAll
import org.junit.jupiter.api.Order
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestInstance
import java.io.File
import java.time.Duration

/**
 * docs/intellij.md § Intent Navigator: the LID Navigator tool window, driven
 * with real mouse and keyboard events over Chrome DevTools, with every
 * mutation checked on disk.
 */
@Order(2)
@TestInstance(TestInstance.Lifecycle.PER_CLASS)
class NavigatorTest {
    private lateinit var page: Cdp

    private fun file(rel: String) = File(Ide.projectDir, rel)
    private fun read(rel: String) = file(rel).readText()

    @BeforeAll
    fun open() {
        Ide.awaitProject()
        val available = Ide.js(
            """
            var tw = com.intellij.openapi.wm.ToolWindowManager.getInstance(project).getToolWindow('LID Navigator');
            if (tw != null) { tw.show(); }
            String(tw != null && tw.isAvailable());
            """.trimIndent(),
        )
        assertEquals("true", available, "LID Navigator tool window is registered and available")
        page = waitFor("navigator page over CDP", Duration.ofSeconds(60)) {
            Cdp.attach(9222, "typeof cy !== 'undefined' && !!cy && cy.nodes().length > 0")
        }
    }

    @AfterAll
    fun close() {
        if (::page.isInitialized) page.close()
    }

    private fun nodeIds() = page.eval("cy.nodes().map(function(n){return n.id();}).sort().join(',')").split(',').filter { it.isNotEmpty() }

    private fun nodePoint(id: String): Pair<Double, Double> {
        val xy = page.eval(
            """(function(){ var n = cy.getElementById('$id'); if (!n.length) return '';
                var p = n.renderedPosition(); var r = cy.container().getBoundingClientRect();
                return (r.left + p.x) + ',' + (r.top + p.y); })()""",
        )
        check(xy.isNotEmpty()) { "node $id is not in the graph" }
        val (x, y) = xy.split(',').map { it.toDouble() }
        return x to y
    }

    private fun onScreen(id: String): Boolean {
        val (x, y) = nodePoint(id)
        return page.eval(
            """(function(){ var r = cy.container().getBoundingClientRect();
                return $x > r.left + 10 && $x < r.right - 10 && $y > r.top + 10 && $y < r.bottom - 10
                    && document.elementFromPoint($x, $y) !== null
                    && cy.container().contains(document.elementFromPoint($x, $y)); })()""",
        ) == "true"
    }

    private fun clickNode(id: String, clicks: Int = 1, button: String = "left") {
        // Spaced out so taps on different nodes never pair into a double-tap.
        Thread.sleep(600)
        if (!onScreen(id)) {
            // Opening the detail panel narrows the canvas; a user would press Fit.
            clickCss("#btn-fit")
            waitUntil("$id back in view") { onScreen(id) }
        }
        val (x, y) = nodePoint(id)
        page.click(x, y, button, clicks)
    }

    private fun clickCss(css: String) {
        // Click only once the element is really what sits under the pointer,
        // as a user would wait for an overlay (e.g. the result banner) to go.
        var covered = ""
        val xy = try {
            waitFor("$css to be clickable", Duration.ofSeconds(6)) {
                val r = page.eval(
                    """(function(){ var e = document.querySelector('$css'); if (!e) return 'missing';
                        e.scrollIntoView({block:'center'}); var r = e.getBoundingClientRect();
                        var x = r.left + r.width / 2, y = r.top + r.height / 2;
                        var top = document.elementFromPoint(x, y);
                        if (top !== e && !e.contains(top)) return 'covered:' + (top ? (top.id || top.className || top.tagName) : 'nothing');
                        return x + ',' + y; })()""",
                )
                if (r.startsWith("covered:")) covered = r
                r.takeIf { it != "missing" && !it.startsWith("covered:") }
            }
        } catch (e: AssertionError) {
            throw AssertionError("$css not clickable${if (covered.isNotEmpty()) " ($covered)" else ""}", e)
        }
        val (x, y) = xy.split(',').map { it.toDouble() }
        page.click(x, y)
    }

    private fun typeInto(css: String, text: String) {
        clickCss(css)
        page.type(text)
    }

    private fun text(css: String) = page.eval("(document.querySelector('$css') || {}).innerText")

    @Test
    @Order(1)
    fun rendersOneNodePerSegment() {
        assertEquals(listOf("auth", "billing"), nodeIds())
    }

    @Test
    @Order(2)
    fun singleClickOpensTheDetailPanel() {
        clickNode("auth")
        waitUntil("auth panel") { text("#panel-title") == "auth" }
        val body = text("#panel-body")
        assertTrue(body.contains("MAPPED"), body)
        assertTrue(body.contains("4 items"), body)
        assertEquals("0", page.eval("document.querySelectorAll('#edit-status').length"))
    }

    @Test
    @Order(3)
    fun detailPanelShowsTheTrueStatus() {
        clickNode("billing")
        waitUntil("billing panel") { text("#panel-title") == "billing" }
        assertTrue(text("#panel-body").contains("PARTIAL"), text("#panel-body"))
    }

    @Test
    @Order(4)
    fun doubleClickOpensEditModeWithTheCurrentStatus() {
        clickNode("billing", clicks = 2)
        waitUntil("edit mode") { page.eval("document.querySelectorAll('#edit-status').length") == "1" }
        assertEquals("PARTIAL", page.eval("document.querySelector('#edit-status').value"))
    }

    @Test
    @Order(5)
    fun changingStatusWritesIndexYaml() {
        clickNode("auth", clicks = 2)
        waitUntil("auth edit mode") { text("#panel-title") == "auth" && page.eval("!!document.querySelector('#edit-status')") == "true" }
        // A native <select> popup cannot be driven over CDP; pick the option
        // the way the browser does after a choice.
        page.eval("(function(){ var s = document.querySelector('#edit-status'); s.value = 'AUDITED'; s.dispatchEvent(new Event('change', {bubbles: true})); })()")
        waitUntil("index.yaml updated") { Regex("""auth:\n\s+status: AUDITED""").containsMatchIn(read("docs/arrows/index.yaml")) }
    }

    @Test
    @Order(6)
    fun cyclingASpecMarkerRewritesTheSpecLine() {
        clickCss(".spec-toggle")
        clickCss(".si-toggle[data-id=\"AUTH-002\"]")
        waitUntil("AUTH-002 marker changed") { !read("docs/intent/auth/auth-specs.md").contains("- [ ] **AUTH-002**") }
    }

    @Test
    @Order(7)
    fun addSpecAppendsASpecLine() {
        clickCss("#btn-add-spec")
        typeInto("#new-spec-id", "AUTH-005")
        typeInto("#new-spec-text", "The system shall log logins.")
        clickCss("#btn-submit-spec")
        waitUntil("AUTH-005 written") {
            read("docs/intent/auth/auth-specs.md").contains("**AUTH-005**: The system shall log logins.")
        }
    }

    @Test
    @Order(8)
    fun editingNextAndDriftSavesThem() {
        clickNode("auth", clicks = 2)
        waitUntil("next/drift editors") { page.eval("document.querySelectorAll('#edit-next').length") == "1" }
        typeInto("#edit-next", "Add MFA")
        typeInto("#edit-drift", "Lockout not enforced")
        val before = page.eval("JSON.stringify({next: (document.querySelector('#edit-next')||{}).value, drift: (document.querySelector('#edit-drift')||{}).value, save: !!document.querySelector('#btn-save-meta')})")
        clickCss("#btn-save-meta")
        Thread.sleep(500)
        val after = page.eval("JSON.stringify({banner: (document.querySelector('#mut-banner')||{}).innerText, edit: !!document.querySelector('#edit-next')})")
        waitUntil("next/drift saved (before save: $before, after: $after)") {
            val y = read("docs/arrows/index.yaml")
            y.contains("Add MFA") && y.contains("Lockout not enforced")
        }
    }

    @Test
    @Order(9)
    fun addSegmentScaffoldsItsFilesWithTheInferredPrefix() {
        clickCss("#btn-add-seg")
        typeInto("#seg-id-input", "payments")
        val prefix = page.eval("document.querySelector('#seg-prefix-input').value")
        assertTrue(prefix.isNotEmpty(), "spec prefix is pre-filled as the segment ID is typed")
        clickCss("#btn-seg-submit")
        waitUntil("payments in index.yaml") { Regex("""\n {2}payments:\n""").containsMatchIn(read("docs/arrows/index.yaml")) }
        waitUntil("payments intent files") {
            file("docs/intent/payments/payments-specs.md").exists() && file("docs/intent/payments/payments-design.md").exists()
        }
        assertTrue(read("docs/intent/payments/payments-specs.md").contains("prefix: $prefix"))
        waitUntil("payments node rendered") { "payments" in nodeIds() }
    }

    @Test
    @Order(10)
    fun liveReloadsWhenIndexYamlChangesOnDisk() {
        val y = read("docs/arrows/index.yaml")
        file("docs/arrows/index.yaml").writeText("${y.trimEnd()}\n  reports:\n    status: UNMAPPED\n    detail: reports.md\n")
        // The plugin listens to VFS events; an external write reaches the VFS
        // on refresh, as it would when the IDE regains focus.
        Ide.run("com.intellij.openapi.vfs.VirtualFileManager.getInstance().asyncRefresh(null);")
        waitUntil("reports node rendered", Duration.ofSeconds(15)) { "reports" in nodeIds() }
    }

    @Test
    @Order(11)
    fun openSpecFileOpensAnEditor() {
        clickNode("auth")
        waitUntil("auth panel") { text("#panel-title") == "auth" }
        clickCss(".btn-open[data-action=\"open-spec\"]")
        waitUntil("auth-specs.md open") {
            Ide.js("var e = editor(); e == null ? '' : String(FDM.getFile(e.getDocument()).getName());") == "auth-specs.md"
        }
    }

    @Test
    @Order(12)
    fun rightClickOffersTheContextMenu() {
        clickNode("auth", button = "right")
        waitUntil("context menu visible") {
            page.eval("getComputedStyle(document.querySelector('#ctxmenu')).display") != "none"
        }
    }

    // ── Server lifecycle ─────────────────────────────────────────────────────

    /** LSP4IJ's manager and the LID server's definition, from the plugin's class loader. */
    private val lsp4ij = """
        var pluginLoader = com.intellij.ide.plugins.PluginManagerCore
            .getPlugin(com.intellij.openapi.extensions.PluginId.getId('dev.lid')).getPluginClassLoader();
        function pluginClass(name) { return java.lang.Class.forName(name, true, pluginLoader); }
        var LSM = pluginClass('com.redhat.devtools.lsp4ij.LanguageServerManager')
            .getMethod('getInstance', [com.intellij.openapi.project.Project]).invoke(null, [project]);
        var definition = pluginClass('com.redhat.devtools.lsp4ij.LanguageServersRegistry')
            .getMethod('getInstance', []).invoke(null, []).getServerDefinition('$SERVER_ID');
    """.trimIndent()

    private fun serverStatus() = Ide.js("$lsp4ij\nString(LSM.getServerStatus('$SERVER_ID'));", edt = false)

    /** The page's notice in place of the graph, or "" when it shows none. */
    private fun notice() = page.eval(
        "(function(){ var e = document.getElementById('empty'); return e && e.style.display !== 'none' ? e.textContent : ''; })()",
    )

    @Test
    @Order(13)
    fun theOpenPageKeepsTheServerRunningWithNoEditorOpen() {
        Ide.closeAllEditors()
        val timeout = Ide.js("$lsp4ij\nString(definition.getLastDocumentDisconnectedTimeout());", edt = false).toLong()
        // LSP4IJ stops a server this long after its last document closes, unless something holds a lease.
        Thread.sleep((timeout + 5) * 1000)
        assertEquals("started", serverStatus())
        assertTrue(nodeIds().isNotEmpty(), "the graph is still shown")
    }

    @Test
    @Order(14)
    fun aServerTheUserStoppedIsNotStartedAgain() {
        // Stopping it from the Language Servers view disables it for the project.
        Ide.run(
            """
            $lsp4ij
            var options = pluginClass('com.redhat.devtools.lsp4ij.LanguageServerManager${'$'}StopOptions')
                .getDeclaredConstructor().newInstance();
            options.setWillDisable(true);
            LSM.stop('$SERVER_ID', options);
            """.trimIndent(),
            edt = false,
        )
        waitUntil("the page says the server is disabled") { notice() == SERVER_DISABLED }
        // Neither the page nor the panel's status sync starts it again.
        Thread.sleep(3000)
        assertEquals("stopped", serverStatus())
        assertEquals(SERVER_DISABLED, notice())
    }

    @Test
    @Order(15)
    fun aRequestFromThePageStartsAnEnabledServerThatIsDown() {
        // Enable it again without starting it: the server is down, and nothing else wants it.
        Ide.run("$lsp4ij\ndefinition.setEnabled(true, project);", edt = false)
        assertEquals("stopped", serverStatus())
        // A request from the page (adding a segment) starts it, runs, and the graph comes back.
        clickCss("#btn-add-seg")
        typeInto("#seg-id-input", "ledger")
        clickCss("#btn-seg-submit")
        waitUntil("ledger in index.yaml", Duration.ofSeconds(60)) {
            Regex("""\n {2}ledger:\n""").containsMatchIn(read("docs/arrows/index.yaml"))
        }
        assertEquals("started", serverStatus())
        waitUntil("graph shown again with ledger") { "ledger" in nodeIds() && notice() == "" }
    }

    private companion object {
        const val SERVER_ID = "dev.lid.lsp"
        const val SERVER_DISABLED =
            "The LID language server is disabled. Enable it in the Language Servers tool window, or in Settings → Languages & Frameworks → Language Servers."
    }
}
