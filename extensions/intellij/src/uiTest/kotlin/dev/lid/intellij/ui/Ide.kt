package dev.lid.intellij.ui

import com.intellij.remoterobot.RemoteRobot
import java.io.File
import java.time.Duration

/**
 * The IntelliJ started by `runIdeForUiTests`, reached through Remote Robot.
 *
 * Scripts run inside the IDE (Rhino JS with the IDE classpath), so every
 * check goes through the IDE's own state: open editors, daemon highlights,
 * lookups, usage views. Nothing here talks to lid-lsp directly.
 */
object Ide {
    val robot = RemoteRobot(System.getProperty("robot.url", "http://127.0.0.1:8082"))

    val projectDir: File = File(
        System.getProperty("lid.project").takeUnless { it.isNullOrBlank() }
            ?: error("run through e2e/run-ui-tests.sh (lid.project is not set)"),
    )

    val isMac = System.getProperty("os.name").lowercase().contains("mac")

    private val PRELUDE = """
        var project = com.intellij.openapi.project.ProjectManager.getInstance().getOpenProjects()[0];
        var FEM = com.intellij.openapi.fileEditor.FileEditorManager.getInstance(project);
        var FDM = com.intellij.openapi.fileEditor.FileDocumentManager.getInstance();
        function vf(rel) {
            return com.intellij.openapi.vfs.LocalFileSystem.getInstance()
                .refreshAndFindFileByPath(project.getBasePath() + '/' + rel);
        }
        function doc(rel) { return FDM.getDocument(vf(rel)); }
        function editor() { return FEM.getSelectedTextEditor(); }
        function rel(file) {
            var p = String(file.getPath()); var b = String(project.getBasePath()) + '/';
            return p.indexOf(b) === 0 ? p.substring(b.length) : p;
        }
    """.trimIndent()

    fun js(script: String, edt: Boolean = true): String =
        robot.callJs<String>("$PRELUDE\n$script", runInEdt = edt)

    fun run(script: String, edt: Boolean = true) {
        robot.runJs("$PRELUDE\n$script", runInEdt = edt)
    }

    fun <T : Any> waitFor(what: String, timeout: Duration = Duration.ofSeconds(30), probe: () -> T?): T {
        val deadline = System.nanoTime() + timeout.toNanos()
        var last: Throwable? = null
        while (System.nanoTime() < deadline) {
            try {
                probe()?.let { return it }
            } catch (e: Throwable) {
                last = e
            }
            Thread.sleep(250)
        }
        throw AssertionError("timed out waiting for $what" + (last?.let { ": ${it.message}" } ?: ""), last)
    }

    fun waitUntil(what: String, timeout: Duration = Duration.ofSeconds(30), probe: () -> Boolean) {
        waitFor(what, timeout) { if (probe()) true else null }
    }

    /** Wait for the project to be open and indexed, and check it is this run's copy of the fixture. */
    fun awaitProject() {
        waitUntil("project open and smart", Duration.ofMinutes(5)) {
            robot.callJs<Boolean>(
                """
                var ps = com.intellij.openapi.project.ProjectManager.getInstance().getOpenProjects();
                ps.length > 0 && ps[0].isInitialized() &&
                    !com.intellij.openapi.project.DumbService.isDumb(ps[0])
                """.trimIndent(),
            )
        }
        val open = File(js("String(project.getBasePath());")).canonicalFile
        check(open == projectDir.canonicalFile) {
            "the IDE on the robot port has $open open, not $projectDir: is another IDE running?"
        }
    }

    /** Open [rel] and put the caret on the [nth] occurrence of [needle] (+[shift] chars). */
    fun open(rel: String, needle: String? = null, nth: Int = 0, shift: Int = 1) {
        val n = needle?.let { "'" + it.replace("'", "\\'") + "'" } ?: "null"
        val r = js(
            """
            var f = vf('$rel');
            if (f == null) { 'missing'; } else {
                var text = String(FDM.getDocument(f).getText());
                var off = 0;
                var needle = $n;
                if (needle != null) {
                    off = -1;
                    for (var i = 0; i <= $nth; i++) { off = text.indexOf(needle, off + 1); }
                    off = off < 0 ? -1 : off + $shift;
                }
                if (off < 0) { 'no-needle'; } else {
                    FEM.openTextEditor(new com.intellij.openapi.fileEditor.OpenFileDescriptor(project, f, off), true);
                    'ok';
                }
            }
            """.trimIndent(),
        )
        check(r == "ok") { "open($rel, $needle): $r" }
    }

    /** Run an IDE action against the selected editor, as its shortcut would. */
    fun action(id: String) {
        run(
            """
            var am = com.intellij.openapi.actionSystem.ActionManager.getInstance();
            var a = am.getAction('$id');
            if (a == null) { throw 'no action $id'; }
            am.tryToExecute(a, null, editor().getContentComponent(), 'EditorPopup', true);
            """.trimIndent(),
        )
    }

    /** Selected editor as "relative/path:line" (0-based line). */
    fun caret(): String = js(
        """
        var e = editor();
        e == null ? '' : rel(FDM.getFile(e.getDocument())) + ':' + e.getCaretModel().getLogicalPosition().line;
        """.trimIndent(),
    )

    data class Highlight(val line: Int, val severity: String, val key: String, val text: String, val description: String)

    /** Daemon highlights currently on [rel], which must be open in an editor. */
    fun highlights(rel: String): List<Highlight> = js(
        """
        var d = doc('$rel');
        var hs = com.intellij.codeInsight.daemon.impl.DaemonCodeAnalyzerImpl.getHighlights(d, null, project);
        var out = [];
        for (var i = 0; i < hs.size(); i++) {
            var h = hs.get(i);
            var k = h.forcedTextAttributesKey;
            out.push([
                d.getLineNumber(h.getStartOffset()),
                h.getSeverity().getName(),
                k ? k.getExternalName() : '',
                // A whole-line range ends after the newline: keep records on one line.
                String(d.getText(new com.intellij.openapi.util.TextRange(h.getStartOffset(), h.getEndOffset()))).replace(/[\t\n]/g, ' '),
                String(h.getDescription() || '').replace(/[\t\n]/g, ' '),
            ].join('\t'));
        }
        out.join('\n');
        """.trimIndent(),
    ).lines().filter { it.isNotBlank() }.map {
        val p = it.split('\t')
        Highlight(p[0].toInt(), p[1], p[2], p[3], p.getOrElse(4) { "" })
    }

    /** Every piece of text shown in a popup or tool window (not editors). */
    fun visibleText(): String = js(
        """
        var out = [];
        function walk(c) {
            if (!c.isShowing()) { return; }
            var cls = String(c.getClass().getName());
            if (c instanceof javax.swing.text.JTextComponent && cls.indexOf('EditorComponentImpl') < 0) {
                out.push(String(c.getText()));
            } else if (c instanceof javax.swing.JLabel) {
                out.push(String(c.getText()));
            }
            if (c instanceof java.awt.Container) {
                var ch = c.getComponents();
                for (var i = 0; i < ch.length; i++) { walk(ch[i]); }
            }
        }
        var ws = java.awt.Window.getWindows();
        for (var i = 0; i < ws.length; i++) { walk(ws[i]); }
        out.join('\n');
        """.trimIndent(),
    )

    /** [s] as a JavaScript string literal. */
    fun jsString(s: String): String = buildString {
        append('"')
        for (c in s) {
            when (c) {
                '\\' -> append("\\\\")
                '"' -> append("\\\"")
                '\n' -> append("\\n")
                '\r' -> append("\\r")
                '\t' -> append("\\t")
                else -> append(c)
            }
        }
        append('"')
    }

    /**
     * Run [script] on the EDT at the non-modal modality state. Document
     * edits, saves and VFS refreshes change the model, and TransactionGuard
     * rejects that from the robot's own EDT call ("Write-unsafe context").
     */
    fun writeSafe(script: String) = run(
        """
        com.intellij.openapi.application.ApplicationManager.getApplication().invokeAndWait(
            new java.lang.Runnable({ run: function () { $script } }),
            com.intellij.openapi.application.ModalityState.nonModal());
        """.trimIndent(),
        edt = false,
    )

    fun read(rel: String): String = js("String(doc('$rel').getText());")

    fun saveAll() = writeSafe("FDM.saveAllDocuments();")

    fun closeAllEditors() = run("var fs = FEM.getOpenFiles(); for (var i = 0; i < fs.length; i++) { FEM.closeFile(fs[i]); }")

    /**
     * Dismiss lookups, hints and popups through the IDE's API. Never send an
     * OS-level Escape: java.awt.Robot keys go to whichever window has focus,
     * which may not be the IDE.
     */
    fun escape() = run(
        """
        com.intellij.codeInsight.lookup.LookupManager.getInstance(project).hideActiveLookup();
        com.intellij.codeInsight.hint.HintManager.getInstance().hideAllHints();
        com.intellij.ide.IdeEventQueue.getInstance().getPopupManager().closeAllPopups();
        """.trimIndent(),
    )
}
