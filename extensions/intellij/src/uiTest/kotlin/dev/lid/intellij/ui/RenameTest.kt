package dev.lid.intellij.ui

import dev.lid.intellij.ui.Ide.action
import dev.lid.intellij.ui.Ide.highlights
import dev.lid.intellij.ui.Ide.js
import dev.lid.intellij.ui.Ide.open
import dev.lid.intellij.ui.Ide.waitFor
import dev.lid.intellij.ui.Ide.waitUntil
import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.BeforeAll
import org.junit.jupiter.api.Order
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestInstance
import java.io.File
import java.time.Duration

/**
 * docs/intellij.md § Language server features: Rename. Runs last because it
 * rewrites the fixture (each run starts from a fresh copy of it).
 */
@Order(4)
@TestInstance(TestInstance.Lifecycle.PER_CLASS)
class RenameTest {
    private val specs = "docs/intent/auth/auth-specs.md"

    // The rename dialog is modal. Its field and buttons are driven from the
    // robot's thread through invokeAndWait/invokeLater with the dialog's own
    // modality, which is what makes the document change behind setText
    // write-safe.
    private val dialog = """
        var app = com.intellij.openapi.application.ApplicationManager.getApplication();
        var MS = com.intellij.openapi.application.ModalityState;
        function renameDialog() {
            var ws = java.awt.Window.getWindows();
            for (var i = 0; i < ws.length; i++) {
                if (!ws[i].isShowing()) { continue; }
                var dw = com.intellij.openapi.ui.DialogWrapper.findInstance(ws[i]);
                if (dw != null && /LSPRenameRefactoringDialog$/.test(String(dw.getClass().getName()))) { return dw; }
            }
            return null;
        }
        function nameField(c) {
            if (c instanceof com.intellij.ui.EditorTextField) { return c; }
            if (c instanceof java.awt.Container) {
                var ch = c.getComponents();
                for (var i = 0; i < ch.length; i++) { var f = nameField(ch[i]); if (f != null) { return f; } }
            }
            return null;
        }
        function inDialog(dw, fn, wait) {
            var r = new java.lang.Runnable({ run: fn });
            var ms = MS.stateForComponent(dw.getContentPane());
            if (wait) { app.invokeAndWait(r, ms); } else { app.invokeLater(r, ms); }
        }
    """.trimIndent()

    @BeforeAll
    fun ready() {
        Ide.awaitProject()
        // NavigatorTest rewrote the spec file on disk; load that into the
        // IDE's documents before rename edits land on them.
        Ide.writeSafe("com.intellij.openapi.vfs.VirtualFileManager.getInstance().syncRefresh();")
        // SettingsAndActionsTest restarted the server: wait until it serves again.
        open("src/Auth.java")
        waitFor("error on AUTH-998 from the running server", Duration.ofSeconds(60)) {
            highlights("src/Auth.java").firstOrNull { it.severity == "ERROR" && it.text.contains("AUTH-998") }
        }
    }

    @AfterEach
    fun tidy() {
        // A failed test must not leave a modal dialog up for the next one.
        js(
            """
            $dialog
            var dw = renameDialog();
            if (dw != null) { inDialog(dw, function () { dw.doCancelAction(); }, true); }
            'ok';
            """.trimIndent(),
            edt = false,
        )
        Ide.escape()
        Ide.closeAllEditors()
    }

    /** Text of the rename dialog's name field, once the dialog is showing. */
    private fun dialogText(): String = waitFor("the rename dialog", Duration.ofSeconds(30)) {
        js(
            """
            $dialog
            var dw = renameDialog();
            var out = '<no dialog>';
            if (dw != null) {
                var f = nameField(dw.getContentPane());
                if (f != null) { out = String(f.getText()); }
            }
            out;
            """.trimIndent(),
            edt = false,
        ).takeUnless { it == "<no dialog>" }
    }

    /** The rename handlers the IDE offers at the caret, for failure messages. */
    private fun renameHandlers(): String = js(
        """
        var dc = com.intellij.ide.DataManager.getInstance().getDataContext(editor().getContentComponent());
        var hs = com.intellij.refactoring.rename.RenameHandlerRegistry.getInstance().getRenameHandlers(dc);
        var out = [];
        for (var i = 0; i < hs.size(); i++) { out.push(String(hs.get(i).getClass().getName())); }
        out.join(', ') || 'none';
        """.trimIndent(),
    )

    private fun dialogShowing(): Boolean =
        js("$dialog\nrenameDialog() != null ? 'yes' : 'no';", edt = false) == "yes"

    /**
     * Rename the ID under the caret at [needle] (+[shift]) in [rel] to
     * [newName] through the Rename action and its dialog, then save. Returns
     * the name the dialog was seeded with.
     */
    private fun rename(rel: String, needle: String, shift: Int, newName: String): String {
        open(rel, needle, shift = shift)
        // LSP4IJ offers rename only once the opened file is connected to the
        // server; before that the action is disabled and does nothing.
        waitUntil("LSP rename available in $rel") { renameHandlers().contains("LSPRenameHandler") }
        action("RenameElement")
        val placeholder = try {
            dialogText()
        } catch (e: AssertionError) {
            throw AssertionError("no LSP rename dialog; rename handlers: ${renameHandlers()}; on screen:\n${Ide.visibleText()}", e)
        }
        js(
            """
            $dialog
            var dw = renameDialog();
            inDialog(dw, function () { nameField(dw.getContentPane()).setText(${Ide.jsString(newName)}); }, true);
            inDialog(dw, function () { dw.clickDefaultButton(); }, false);
            'ok';
            """.trimIndent(),
            edt = false,
        )
        try {
            waitUntil("the rename dialog to close") { !dialogShowing() }
        } catch (e: AssertionError) {
            throw AssertionError("rename dialog still open with name '${dialogText()}'", e)
        }
        // The edits are applied after the dialog closes; save until every
        // file on disk has them.
        waitUntil("the rename edits saved") {
            Ide.saveAll()
            disk(specs).contains("**$newName**") && filesContaining(placeholder).isEmpty()
        }
        return placeholder
    }

    private fun disk(rel: String) = File(Ide.projectDir, rel).readText()

    private fun filesContaining(id: String): List<String> =
        listOf("docs", "src", "tests")
            .flatMap { File(Ide.projectDir, it).walk().filter(File::isFile).toList() }
            .filter { it.readText().contains(id) }
            .map { it.relativeTo(Ide.projectDir).path }

    private fun errors(rel: String, id: String) =
        highlights(rel).filter { it.severity == "ERROR" && (it.text.contains(id) || it.description.contains(id)) }

    /**
     * Wait for src/Auth.java's diagnostics: its unknown-citation error on
     * AUTH-998 and, if it cites [newId], none on that. That shows the server
     * reloaded only when src/Auth.java cites [newId]. After a definition
     * rename it does not, and only the holds below guard against a stale
     * index.
     */
    private fun awaitNoStaleErrors(newId: String, alsoClean: List<String>) {
        // Without the rename there is nothing stale to clear, so this would pass vacuously.
        assertTrue(filesContaining(newId).isNotEmpty(), "the rename to $newId did not happen")
        val authCitesNewId = disk("src/Auth.java").contains(newId)
        open("src/Auth.java")
        waitUntil("AUTH-998 error and no error on $newId in src/Auth.java") {
            highlights("src/Auth.java").any { it.severity == "ERROR" && it.text.contains("AUTH-998") } &&
                errors("src/Auth.java", newId).isEmpty()
        }
        // The editor may still show the highlights from before it was closed,
        // so the first clean sample can come before any new publish: hold it,
        // so a stale publish that follows is seen.
        if (authCitesNewId) holds("no error on $newId in src/Auth.java") { errors("src/Auth.java", newId).isEmpty() }
        // Nothing above proves a reload for a definition rename, so hold each
        // file's condition for a few seconds: a stale publish inside that
        // window is seen.
        for (rel in alsoClean) {
            open(rel)
            holds("no LID error in $rel") { errors(rel, "AUTH-").isEmpty() }
        }
        open(specs)
        holds("no error on $newId in the spec file") { errors(specs, newId).isEmpty() }
    }

    private fun holds(what: String, probe: () -> Boolean) {
        val until = System.nanoTime() + Duration.ofSeconds(3).toNanos()
        while (System.nanoTime() < until) {
            assertTrue(probe(), what)
            Thread.sleep(250)
        }
    }

    @Test
    @Order(1)
    fun renameFromACitationRewritesEveryFile() {
        assertEquals("AUTH-001", rename("src/Auth.java", "AUTH-001", shift = 2, newName = "AUTH-101"))

        assertTrue(
            Regex("""\*\*AUTH-101\*\*: The system shall hash""").containsMatchIn(disk(specs)),
            "spec line renamed:\n${disk(specs)}",
        )
        for (rel in listOf("src/Auth.java", "src/auth.ts", "tests/auth.test.ts")) {
            assertTrue(disk(rel).contains("// @spec AUTH-101"), "$rel:\n${disk(rel)}")
        }
        for (rel in listOf("src/session.rs", "src/Login.kt")) {
            assertTrue(disk(rel).contains("// @spec AUTH-101, AUTH-002"), "$rel:\n${disk(rel)}")
        }
        assertEquals(emptyList<String>(), filesContaining("AUTH-001"))
    }

    @Test
    @Order(2)
    fun noStaleErrorsAfterRenameFromCitation() = awaitNoStaleErrors("AUTH-101", listOf("src/session.rs"))

    @Test
    @Order(3)
    fun renameFromTheDefinitionRewritesEveryFile() {
        assertEquals("AUTH-002", rename(specs, "**AUTH-002**", shift = 3, newName = "AUTH-102"))

        assertTrue(disk(specs).contains("**AUTH-102**"), "spec line renamed:\n${disk(specs)}")
        for (rel in listOf("src/session.rs", "src/Login.kt")) {
            assertTrue(disk(rel).contains("// @spec AUTH-101, AUTH-102"), "$rel:\n${disk(rel)}")
        }
        assertEquals(emptyList<String>(), filesContaining("AUTH-002"))
    }

    @Test
    @Order(4)
    fun noStaleErrorsAfterRenameFromDefinition() =
        awaitNoStaleErrors("AUTH-102", listOf("src/session.rs", "src/Login.kt"))
}
