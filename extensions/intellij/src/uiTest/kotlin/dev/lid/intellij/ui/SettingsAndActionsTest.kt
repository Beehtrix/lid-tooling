package dev.lid.intellij.ui

import dev.lid.intellij.ui.Ide.js
import dev.lid.intellij.ui.Ide.waitFor
import dev.lid.intellij.ui.Ide.waitUntil
import org.junit.jupiter.api.AfterAll
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.BeforeAll
import org.junit.jupiter.api.Order
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestInstance
import java.io.File
import java.nio.file.Files
import java.time.Duration

/** docs/intellij.md § Settings and § Actions. */
@Order(3)
@TestInstance(TestInstance.Lifecycle.PER_CLASS)
class SettingsAndActionsTest {
    // Plugin classes live in the plugin's class loader, not the robot's.
    private val plugin = """
        var pluginLoader = com.intellij.ide.plugins.PluginManagerCore
            .getPlugin(com.intellij.openapi.extensions.PluginId.getId('dev.lid')).getPluginClassLoader();
        function pluginClass(name) { return java.lang.Class.forName(name, true, pluginLoader); }
        var settings = com.intellij.openapi.application.ApplicationManager.getApplication()
            .getService(pluginClass('dev.lid.intellij.settings.LidSettings'));
    """.trimIndent()

    @BeforeAll
    fun ready() = Ide.awaitProject()

    @AfterAll
    fun resetSetting() = applyServerPath("")

    private fun applyServerPath(path: String) = Ide.run(
        """
        $plugin
        var c = pluginClass('dev.lid.intellij.settings.LidConfigurable').getDeclaredConstructor().newInstance();
        c.createComponent();
        // Load the new value into the page's field, as typing it would, then apply.
        settings.setServerPath(${Ide.jsString(path)});
        c.reset();
        c.apply();
        c.disposeUIResources();
        """.trimIndent(),
    )

    @Test
    @Order(1)
    fun settingsPageIsUnderTools() {
        val found = js(
            """
            var eps = com.intellij.openapi.options.Configurable.APPLICATION_CONFIGURABLE.getExtensionList();
            var out = 'none';
            for (var i = 0; i < eps.size(); i++) {
                var ep = eps.get(i);
                if (String(ep.id) === 'dev.lid.settings') { out = String(ep.parentId) + '/' + String(ep.displayName); }
            }
            out;
            """.trimIndent(),
        )
        assertTrue(found == "tools/LID", "LID settings page under Tools: $found")
    }

    @Test
    @Order(2)
    fun serverPathSettingChoosesTheServerBinary() {
        val real = File(System.getenv("LID_BIN_DIR") ?: File("../../target/debug").canonicalPath, "lid-lsp")
        assertTrue(real.canExecute(), "lid-lsp under test not found at $real")
        val dir = Files.createTempDirectory("lid-srv").toFile()
        val marker = File(dir, "started")
        val wrapper = File(dir, "lid-lsp-wrapper").apply {
            writeText("#!/bin/sh\necho started >> '${marker.path}'\nexec '${real.path}' \"$@\"\n")
            setExecutable(true)
        }

        // With no file open, LSP4IJ would start a server only for the first mapped file:
        // applying the setting must start the new one itself.
        Ide.closeAllEditors()
        applyServerPath(wrapper.path)
        waitUntil("the configured lid-lsp to be started with no file open", Duration.ofSeconds(60)) { marker.exists() }
        Ide.open("src/Auth.java")
        // And it is a working server: diagnostics still arrive.
        waitFor("error from the restarted server", Duration.ofSeconds(60)) {
            Ide.highlights("src/Auth.java").firstOrNull { it.severity == "ERROR" && it.text.contains("AUTH-998") }
        }
    }

    private fun initialize() = Ide.run(
        """
        var am = com.intellij.openapi.actionSystem.ActionManager.getInstance();
        var frame = com.intellij.openapi.wm.WindowManager.getInstance().getFrame(project);
        am.tryToExecute(am.getAction('lid.initProject'), null, frame.getRootPane(), 'MainMenu', true);
        """.trimIndent(),
    )

    @Test
    @Order(3)
    fun initializeReportsLidcFailure() {
        // The fixture already has docs/arrows/index.yaml, so lidc init refuses.
        initialize()
        val message = waitFor("an error notification from Initialize LID Project", Duration.ofSeconds(30)) {
            js(
                """
                var ns = com.intellij.notification.NotificationsManager.getNotificationsManager()
                    .getNotificationsOfType(com.intellij.notification.Notification, project);
                var out = '';
                for (var i = 0; i < ns.length; i++) {
                    if (String(ns[i].getGroupId()) === 'LID' && ns[i].getType() == com.intellij.notification.NotificationType.ERROR) {
                        out = String(ns[i].getContent());
                    }
                }
                out;
                """.trimIndent(),
            ).takeIf { it.isNotBlank() }
        }
        assertTrue(message.contains("already exists"), "lidc's own message is shown: $message")
    }

    // LSP4IJ's manager, from the plugin's class loader.
    private val lsp4ij = """
        $plugin
        var LSM = pluginClass('com.redhat.devtools.lsp4ij.LanguageServerManager')
            .getMethod('getInstance', [com.intellij.openapi.project.Project]).invoke(null, [project]);
    """.trimIndent()

    private fun serverStatus() = js("$lsp4ij\nString(LSM.getServerStatus('dev.lid.lsp'));", edt = false)

    private fun statusWidgetShown() = js(
        "var w = com.intellij.openapi.wm.WindowManager.getInstance().getStatusBar(project).getWidget('dev.lid.checkSummary'); String(w != null);",
    ) == "true"

    /** Files under docs/, and AGENTS.md and CLAUDE.md, which lidc init writes. */
    private fun scaffoldable(): Set<File> =
        File(Ide.projectDir, "docs").walk().toSet() +
            listOf("AGENTS.md", "CLAUDE.md").map { File(Ide.projectDir, it) }.filter { it.exists() }

    @Test
    @Order(4)
    fun initializeStartsTheServerAndShowsTheStatusBar() {
        val index = File(Ide.projectDir, "docs/arrows/index.yaml")
        val saved = File(Ide.projectDir, "docs/arrows/index.yaml.saved")
        Ide.closeAllEditors()
        check(index.renameTo(saved)) { "could not move $index aside" }
        val before = scaffoldable()
        try {
            // The project is not a LID project now: no server, no widget.
            Ide.run(
                """
                $lsp4ij
                var stop = pluginClass('com.redhat.devtools.lsp4ij.LanguageServerManager${'$'}StopOptions')
                    .getDeclaredConstructor().newInstance();
                stop.setWillDisable(false);
                LSM.stop('dev.lid.lsp', stop);
                project.getService(com.intellij.openapi.wm.impl.status.widget.StatusBarWidgetsManager)
                    .updateWidget(pluginClass('dev.lid.intellij.status.LidStatusWidgetFactory'));
                """.trimIndent(),
            )
            waitUntil("no server and no status bar widget") { serverStatus() == "stopped" && !statusWidgetShown() }

            initialize()
            waitUntil("lidc init to write index.yaml") { index.exists() }
            // No file is open, so only the action can have started it.
            waitUntil("the server started", Duration.ofSeconds(60)) { serverStatus() == "started" }
            waitUntil("the status bar widget shown") { statusWidgetShown() }
        } finally {
            // Put the fixture back for the suites after this one.
            (scaffoldable() - before).sortedByDescending { it.path.length }.forEach { it.delete() }
            index.delete()
            saved.renameTo(index)
            Ide.writeSafe("com.intellij.openapi.vfs.VirtualFileManager.getInstance().syncRefresh();")
        }
    }
}
