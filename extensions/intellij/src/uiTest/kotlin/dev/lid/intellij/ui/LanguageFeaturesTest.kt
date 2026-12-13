package dev.lid.intellij.ui

import dev.lid.intellij.ui.Ide.action
import dev.lid.intellij.ui.Ide.caret
import dev.lid.intellij.ui.Ide.highlights
import dev.lid.intellij.ui.Ide.js
import dev.lid.intellij.ui.Ide.open
import dev.lid.intellij.ui.Ide.run
import dev.lid.intellij.ui.Ide.waitFor
import dev.lid.intellij.ui.Ide.waitUntil
import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.BeforeAll
import org.junit.jupiter.api.Order
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestInstance
import org.junit.jupiter.params.ParameterizedTest
import org.junit.jupiter.params.provider.CsvSource

/**
 * docs/intellij.md § Language server features, exercised in a running IDE
 * against the shared fixture (extensions/test-fixtures/lid-project).
 */
@Order(1)
@TestInstance(TestInstance.Lifecycle.PER_CLASS)
class LanguageFeaturesTest {
    private val specs = "docs/intent/auth/auth-specs.md"

    @BeforeAll
    fun ready() = Ide.awaitProject()

    @AfterEach
    fun tidy() {
        Ide.escape()
        Ide.closeAllEditors()
    }

    private fun lidProblems(rel: String) =
        highlights(rel).filter { it.severity == "ERROR" || it.severity == "WARNING" || it.severity == "WEAK WARNING" }

    /** A status-drift warning (open spec cited from code) on [line] of the spec file. */
    private fun drift(line: Int) = lidProblems(specs).any { it.line == line && it.description.contains("is marked [ ] (open)") }

    // ── Status bar ────────────────────────────────────────────────────────

    /** The LID status bar widget's text, or `<none>` while it is not installed. */
    private fun statusText(): String = js(
        """
        var w = com.intellij.openapi.wm.WindowManager.getInstance().getStatusBar(project).getWidget('dev.lid.checkSummary');
        w == null ? '<none>' : String(w.getPresentation().getText());
        """.trimIndent(),
    )

    private fun waitStatus(text: String) {
        var now = ""
        try {
            waitUntil("status bar `$text`") { statusText().also { now = it } == text }
        } catch (e: AssertionError) {
            throw AssertionError("status bar is `$now`, wanted `$text`", e)
        }
    }

    // `lidc check` on the fixture: 2 errors (unknown citations in
    // src/Auth.java and src/auth.ts), 2 warnings (AUTH-004 coverage,
    // AUTH-002 status drift). The server starts with the project, so the
    // count shows before any file is opened.
    @Test
    @Order(0)
    fun statusBarShowsTheFindingsCount() {
        waitStatus("LID: 2 errors, 2 warnings")
    }

    @Test
    @Order(0)
    fun statusBarFollowsASave() {
        waitStatus("LID: 2 errors, 2 warnings")
        open("src/auth.ts")
        try {
            replaceInDocument("src/auth.ts", "@spec AUTH-999", "@spec AUTH-001")
            Ide.saveAll()
            waitStatus("LID: 1 error, 2 warnings")
        } finally {
            // Line 1 cites AUTH-001 too: anchor on the function that follows.
            if (!Ide.read("src/auth.ts").contains("@spec AUTH-999")) {
                replaceInDocument(
                    "src/auth.ts",
                    "@spec AUTH-001\nexport function unknownCitation",
                    "@spec AUTH-999\nexport function unknownCitation",
                )
            }
            Ide.saveAll()
        }
        waitStatus("LID: 2 errors, 2 warnings")
    }

    // ── Diagnostics ───────────────────────────────────────────────────────

    @ParameterizedTest(name = "unknown citation is an error in {0}")
    @CsvSource("src/Auth.java,AUTH-998,4", "src/auth.ts,AUTH-999,5")
    @Order(1)
    fun unknownCitationIsAnError(rel: String, id: String, line: Int) {
        open(rel)
        val h = waitFor("error on $id") {
            lidProblems(rel).firstOrNull { it.severity == "ERROR" && it.text.contains(id) }
        }
        assertEquals(line, h.line)
    }

    @Test
    @Order(2)
    fun specFileFlagsUncoveredAndStatusDrift() {
        open(specs)
        waitUntil("coverage finding on AUTH-004 and drift on AUTH-002") {
            val lines = lidProblems(specs).map { it.line }.toSet()
            8 in lines && 6 in lines
        }
        val lines = lidProblems(specs).map { it.line }.toSet()
        assertTrue(5 !in lines && 7 !in lines, "AUTH-001 and AUTH-003 are clean: $lines")
    }

    @Test
    @Order(3)
    fun editingACitationRefreshesDiagnostics() {
        val rel = "src/Auth.java"
        open(rel)
        waitUntil("initial error") { lidProblems(rel).any { it.text.contains("AUTH-998") } }
        replaceInDocument(rel, "AUTH-998", "AUTH-003")
        try {
            waitUntil("error cleared after edit") { lidProblems(rel).none { it.severity == "ERROR" } }
        } finally {
            replaceInDocument(rel, "AUTH-003\n    void unknown", "AUTH-998\n    void unknown")
        }
        waitUntil("error back after revert") { lidProblems(rel).any { it.text.contains("AUTH-998") } }
    }

    @Test
    @Order(4)
    fun statusQuickFixMarksASpecImplemented() {
        open(specs, "AUTH-002")
        waitUntil("drift on AUTH-002") { drift(6) }
        // LSP4IJ registers its code actions as quick fixes on the highlight;
        // they load lazily, so ask each for its text until ours shows up.
        // Loading blocks the calling thread until the server answers, so
        // probe from a background thread in a read action, never the EDT.
        val fixes = """
            function lspFixes() {
                var d = doc('$specs');
                var hs = com.intellij.codeInsight.daemon.impl.DaemonCodeAnalyzerImpl.getHighlights(d, null, project);
                var out = [];
                for (var i = 0; i < hs.size(); i++) {
                    var h = hs.get(i);
                    if (d.getLineNumber(h.getStartOffset()) != 6) { continue; }
                    h.findRegisteredQuickFix(new java.util.function.BiFunction({ apply: function (desc, range) {
                        out.push(desc.getAction()); return null;
                    }}));
                }
                return out;
            }
            // null (thrown as an error) until the action has loaded.
            function textOf(a) { try { return String(a.getText()); } catch (e) { return '<loading>'; } }
            var psi = com.intellij.psi.PsiDocumentManager.getInstance(project).getPsiFile(doc('$specs'));
            var ed = com.intellij.openapi.editor.EditorFactory.getInstance().getEditors(doc('$specs'), project)[0];
        """.trimIndent()
        val title = "Mark AUTH-002 implemented"
        var seen = ""
        // Each publish replaces the highlights and their not-yet-loaded
        // actions, so one can land between loading the fix and invoking it.
        // Load and invoke again until an invocation actually ran.
        try {
            waitUntil("quick fix '$title' invoked") {
                seen = js(
                    """
                    String(com.intellij.openapi.application.ApplicationManager.getApplication().runReadAction(
                        new com.intellij.openapi.util.Computable({ compute: function () {
                            $fixes
                            var acts = lspFixes(); var texts = [];
                            for (var i = 0; i < acts.length; i++) {
                                acts[i].isAvailable(project, ed, psi);
                                texts.push(textOf(acts[i]));
                            }
                            return texts.join('\n');
                        }})));
                    """.trimIndent(),
                    edt = false,
                )
                if (!seen.lines().contains(title)) return@waitUntil false
                Ide.writeSafe(
                    """
                    java.lang.System.clearProperty('lid.test.fixInvoked');
                    $fixes
                    var acts = lspFixes();
                    for (var i = 0; i < acts.length; i++) {
                        if (textOf(acts[i]) == ${q(title)}) {
                            com.intellij.codeInsight.intention.impl.ShowIntentionActionsHandler
                                .chooseActionAndInvoke(psi, ed, acts[i], ${q(title)});
                            java.lang.System.setProperty('lid.test.fixInvoked', 'yes');
                            break;
                        }
                    }
                    """.trimIndent(),
                )
                js("String(java.lang.System.getProperty('lid.test.fixInvoked'))") == "yes"
            }
        } catch (e: AssertionError) {
            throw AssertionError("quick fixes on AUTH-002: [$seen]", e)
        }
        try {
            waitUntil("AUTH-002 marked implemented") { Ide.read(specs).contains("- [x] **AUTH-002**") }
            // Implemented and cited from code only: drift gives way to a coverage
            // warning (no test cites it), as in `lidc check`.
            waitUntil("drift on AUTH-002 cleared") { !drift(6) }
        } finally {
            if (Ide.read(specs).contains("- [x] **AUTH-002**")) {
                replaceInDocument(specs, "- [x] **AUTH-002**", "- [ ] **AUTH-002**")
            }
            // Leave nothing unsaved: a later test rewrites this file on disk,
            // and an unsaved buffer turns that into a modal conflict dialog.
            Ide.saveAll()
        }
        waitUntil("drift on AUTH-002 back after revert") { drift(6) }
    }

    @Test
    @Order(5)
    fun aTypoInTheIndexIsAnError() {
        // Every `lidc check` finding is published, not just citations: a
        // segment the index does not define is a schema error.
        val index = "docs/arrows/index.yaml"
        open(index)
        replaceInDocument(index, "blocks: [billing]", "blocks: [bilming]")
        Ide.saveAll()
        try {
            waitUntil("schema error on $index") {
                lidProblems(index).any { it.severity == "ERROR" && it.description.contains("bilming") }
            }
        } finally {
            if (Ide.read(index).contains("bilming")) {
                replaceInDocument(index, "blocks: [bilming]", "blocks: [billing]")
            }
            // Leave nothing unsaved: an unsaved buffer turns a later
            // on-disk write into a modal conflict dialog.
            Ide.saveAll()
        }
        waitUntil("schema error cleared") { lidProblems(index).none { it.description.contains("bilming") } }
    }

    // ── Hover / definition / references / completion ─────────────────────

    @Test
    @Order(10)
    fun hoverShowsSpecTextAndStatus() {
        open("src/Auth.java", "AUTH-001")
        // Java has documentation of its own, so LSP4IJ waits only 500 ms for
        // the server's hover before showing Java's. Ask once the server serves
        // the reopened file (its @spec highlight is there), not while LSP4IJ
        // is still connecting it.
        waitUntil("server highlights in src/Auth.java") {
            highlights("src/Auth.java").any { it.key == "LID_SPEC_KEYWORD" }
        }
        action("QuickJavaDoc")
        waitUntil("hover text") { Ide.visibleText().contains("hash passwords") }
    }

    @Test
    @Order(11)
    fun goToDefinitionJumpsToTheSpecLine() {
        open("src/session.rs", "AUTH-002")
        action("GotoDeclaration")
        waitUntil("caret on the AUTH-002 spec line") { caret() == "$specs:6" }
    }

    @Test
    @Order(12)
    fun findReferencesListsEveryCitation() {
        val expected = listOf("src/auth.ts", "src/session.rs", "tests/auth.test.ts", "src/Auth.java", "src/Login.kt")
        open(specs, "AUTH-001", shift = 2)
        action("FindUsages")
        // Usages arrive in the view one by one: wait for all of them.
        var seen = emptySet<String>()
        try {
            waitUntil("usages of AUTH-001 in every citing file") {
                seen = js(
                    """
                    var uv = com.intellij.usages.UsageViewManager.getInstance(project).getSelectedUsageView();
                    var out = [];
                    if (uv != null) {
                        var it = uv.getUsages().iterator();
                        while (it.hasNext()) { var u = it.next(); if (u.getFile) { out.push(rel(u.getFile())); } }
                    }
                    out.sort().join('\n');
                    """.trimIndent(),
                ).lines().toSet()
                seen.containsAll(expected)
            }
        } catch (e: AssertionError) {
            throw AssertionError("usages missing ${expected - seen}; got $seen", e)
        }
    }

    @Test
    @Order(14)
    fun specLinesShowCitationCounts() {
        open(specs)
        // LSP4IJ renders code lenses as Code Vision entries in block inlays;
        // read their text, do not click them.
        val lenses = waitFor("citation-count lens on AUTH-001", java.time.Duration.ofSeconds(30)) {
            js(
                """
                var e = editor();
                var d = e.getDocument();
                var key = com.intellij.codeInsight.codeVision.ui.model.CodeVisionListData.KEY;
                var out = [];
                var inlays = e.getInlayModel().getBlockElementsInRange(0, d.getTextLength());
                for (var i = 0; i < inlays.size(); i++) {
                    var inlay = inlays.get(i);
                    var data = inlay.getUserData(key);
                    if (data == null) { continue; }
                    var lens = data.getVisibleLens();
                    for (var j = 0; j < lens.size(); j++) {
                        out.push(d.getLineNumber(inlay.getOffset()) + '\t' + String(lens.get(j).getLongPresentation()));
                    }
                }
                out.join('\n');
                """.trimIndent(),
            ).takeIf { it.contains("citation") }
        }
        assertTrue(lenses.lines().contains("5\t5 citations · 1 test"), "lenses: $lenses")
    }

    @Test
    @Order(13)
    fun completionOffersEveryKnownSpecId() {
        val rel = "src/Auth.java"
        val before = Ide.read(rel)
        open(rel, "{", shift = 1)
        insertAtCaret("\n    // @spec ")
        try {
            action("CodeCompletion")
            val items = waitFor("completion lookup") {
                js(
                    """
                    var l = com.intellij.codeInsight.lookup.LookupManager.getActiveLookup(editor());
                    var out = [];
                    if (l != null) { var it = l.getItems().iterator(); while (it.hasNext()) { out.push(it.next().getLookupString()); } }
                    out.join('\n');
                    """.trimIndent(),
                ).takeIf { it.isNotBlank() }
            }.lines()
            for (id in listOf("AUTH-001", "AUTH-002", "AUTH-003", "AUTH-004", "BILLING-001")) {
                assertTrue(id in items, "$id missing from completion: $items")
            }
        } finally {
            Ide.escape()
            setDocument(rel, before)
        }
    }

    // ── index.yaml and arrow docs ────────────────────────────────────────

    @Test
    @Order(15)
    fun detailPathInTheIndexOpensTheArrowDoc() {
        // lsp4ij routes document links through Go to Declaration. Links
        // arrive with the first annotation pass, so retry until one lands.
        waitUntil("Go to Declaration on detail: auth.md opens the arrow doc") {
            open("docs/arrows/index.yaml", "auth.md", shift = 2)
            action("GotoDeclaration")
            Thread.sleep(500)
            caret().startsWith("docs/arrows/auth.md:")
        }
    }

    @Test
    @Order(16)
    fun specFileStructureViewListsItsSpecs() {
        open(specs)
        // The lsp4ij view loads symbols by blocking until the server
        // answers: build it off the EDT, in a read action.
        var seen = ""
        try {
            waitUntil("structure view of $specs lists its specs") {
                seen = js(
                    """
                    String(com.intellij.openapi.application.ApplicationManager.getApplication().runReadAction(
                        new com.intellij.openapi.util.Computable({ compute: function () {
                            var psi = com.intellij.psi.PsiDocumentManager.getInstance(project).getPsiFile(doc('$specs'));
                            var ed = com.intellij.openapi.editor.EditorFactory.getInstance().getEditors(doc('$specs'), project)[0];
                            var b = com.intellij.lang.LanguageStructureViewBuilder.getInstance().getStructureViewBuilder(psi);
                            if (b == null) { return '<no builder>'; }
                            var m = b.createStructureViewModel(ed);
                            try {
                                var kids = m.getRoot().getChildren();
                                var out = [];
                                for (var i = 0; i < kids.length; i++) { out.push(String(kids[i].getPresentation().getPresentableText())); }
                                return out.join('\n');
                            } finally { m.dispose(); }
                        }})));
                    """.trimIndent(),
                    edt = false,
                )
                seen.lines() == listOf("AUTH-001", "AUTH-002", "AUTH-003", "AUTH-004")
            }
        } catch (e: AssertionError) {
            throw AssertionError("structure view of $specs: [$seen]", e)
        }
    }

    // ── Highlighting ─────────────────────────────────────────────────────

    @ParameterizedTest(name = "@spec is highlighted in {0}")
    @CsvSource(
        "src/Auth.java",
        "src/Login.kt",
        "src/session.rs",
        "src/auth.ts",
        "src/billing.py",
        "src/billing.go",
        "src/langs/Billing.scala",
        "src/langs/Billing.cs",
        "src/langs/billing.rb",
        "src/langs/billing.c",
        "src/langs/billing.cpp",
        "src/langs/billing.js",
        "src/langs/billing.sh",
    )
    @Order(20)
    fun citationIsHighlighted(rel: String) {
        open(rel)
        val type = js(
            "String(vf('$rel').getFileType().getName()) + ', language ' + " +
                "String(com.intellij.psi.PsiManager.getInstance(project).findFile(vf('$rel')).getLanguage().getID());",
        )
        waitUntil("@spec keyword highlighted in $rel (file type: $type)", java.time.Duration.ofSeconds(15)) {
            highlights(rel).any { it.key == "LID_SPEC_KEYWORD" && it.text == "@spec" }
        }
        assertTrue(highlights(rel).any { it.key == "LID_SPEC_ID" }, "no LID_SPEC_ID in $rel")
    }

    @Test
    @Order(21)
    fun everyIdInACommaListIsHighlighted() {
        val rel = "src/Login.kt"
        open(rel)
        waitUntil("both IDs of `@spec AUTH-001, AUTH-002` highlighted", java.time.Duration.ofSeconds(15)) {
            val ids = highlights(rel).filter { it.key == "LID_SPEC_ID" }.map { it.text }
            "AUTH-001" in ids && "AUTH-002" in ids
        }
    }

    @Test
    @Order(22)
    fun specFileMarkersAndIdsAreHighlighted() {
        open(specs)
        waitUntil("status markers and IDs highlighted", java.time.Duration.ofSeconds(15)) {
            val hs = highlights(specs)
            hs.count { it.key == "LID_SPEC_STATUS" } >= 4 && hs.count { it.key == "LID_SPEC_ID" } >= 4
        }
    }

    // ── helpers ──────────────────────────────────────────────────────────

    private fun write(body: String) = Ide.writeSafe(
        """
        com.intellij.openapi.command.WriteCommandAction.runWriteCommandAction(project, new java.lang.Runnable({ run: function() {
            $body
        }}));
        """.trimIndent(),
    )

    private fun q(s: String): String = Ide.jsString(s)

    private fun replaceInDocument(rel: String, from: String, to: String) = write(
        """
        var d = doc('$rel'); var t = String(d.getText()); var i = t.indexOf(${q(from)});
        if (i < 0) { throw 'not found'; }
        d.replaceString(i, i + ${q(from)}.length, ${q(to)});
        """.trimIndent(),
    )

    private fun insertAtCaret(text: String) = write(
        """
        var e = editor(); var o = e.getCaretModel().getOffset();
        e.getDocument().insertString(o, ${q(text)});
        e.getCaretModel().moveToOffset(o + ${text.length});
        """.trimIndent(),
    )

    private fun setDocument(rel: String, text: String) = write(
        "doc('$rel').setText(${q(text)});",
    )
}
