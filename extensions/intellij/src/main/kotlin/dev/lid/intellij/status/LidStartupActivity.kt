package dev.lid.intellij.status

import com.intellij.openapi.diagnostic.logger
import com.intellij.openapi.project.Project
import com.intellij.openapi.startup.ProjectActivity
import com.redhat.devtools.lsp4ij.LanguageServerManager
import com.redhat.devtools.lsp4ij.server.LanguageServerException
import dev.lid.intellij.LidLanguageServerFactory
import dev.lid.intellij.isLidProject

/**
 * Start the server when a LID project opens, so the status bar shows its
 * check before any mapped file is opened. LSP4IJ otherwise starts it on the
 * first one, and so does `start` without `forceStart`.
 */
class LidStartupActivity : ProjectActivity {
    override suspend fun execute(project: Project) {
        startLidServer(project)
    }
}

/**
 * Start lid-lsp in [project] now, if it is a LID project, rather than when the
 * first mapped file opens. With [restart], a running server is restarted, so a
 * new binary takes effect. A server the user stopped (disabled) is left alone.
 */
fun startLidServer(project: Project, restart: Boolean = false) {
    if (!isLidProject(project)) return
    try {
        LanguageServerManager.getInstance(project).start(
            LidLanguageServerFactory.SERVER_ID,
            // forceRestart restarts the running server in place, so there is
            // no separate stop for this start to race.
            LanguageServerManager.StartOptions().setForceStart(true).setForceRestart(restart),
        )
    } catch (e: LanguageServerException) {
        logger<LidStartupActivity>().info("LID: not starting the language server: ${e.message}")
    }
}
