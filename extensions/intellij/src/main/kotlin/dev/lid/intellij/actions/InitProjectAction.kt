package dev.lid.intellij.actions

import com.intellij.notification.NotificationGroupManager
import com.intellij.notification.NotificationType
import com.intellij.openapi.actionSystem.AnAction
import com.intellij.openapi.actionSystem.AnActionEvent
import com.intellij.openapi.application.ApplicationManager
import com.intellij.openapi.components.service
import com.intellij.openapi.progress.ProgressIndicator
import com.intellij.openapi.progress.ProgressManager
import com.intellij.openapi.progress.Task
import com.intellij.openapi.project.Project
import com.intellij.openapi.util.text.StringUtil
import com.intellij.openapi.vfs.LocalFileSystem
import com.intellij.openapi.vfs.VfsUtil
import com.intellij.openapi.wm.impl.status.widget.StatusBarWidgetsManager
import dev.lid.intellij.settings.LidBinaries
import dev.lid.intellij.status.LidStatusWidgetFactory
import dev.lid.intellij.status.startLidServer
import java.io.File
import java.io.IOException

class InitProjectAction : AnAction() {

    override fun actionPerformed(e: AnActionEvent) {
        val project = e.project ?: return
        val root    = project.basePath ?: return

        ProgressManager.getInstance().run(object : Task.Backgroundable(project, "Initializing LID project", false) {
            override fun run(indicator: ProgressIndicator) {
                val lidc = LidBinaries.lidc()
                val result = runLidcInit(lidc, File(root))
                when (result) {
                    is InitResult.Ok -> notify(
                        project,
                        NotificationType.INFORMATION,
                        html(result.output.ifBlank { "LID project initialized." }),
                    )
                    is InitResult.Failed -> notify(
                        project,
                        NotificationType.ERROR,
                        html("lidc init failed (exit ${result.exitCode}):\n${result.output}"),
                    )
                    is InitResult.NotFound -> notify(
                        project,
                        NotificationType.ERROR,
                        "Could not run <code>${html(lidc)}</code>: ${html(result.reason)}. Install lidc on PATH, " +
                            "or set the language server path in Settings → Tools → LID with lidc beside it.",
                    )
                }
                val vfsRoot = LocalFileSystem.getInstance().refreshAndFindFileByPath(root)
                if (vfsRoot != null) VfsUtil.markDirtyAndRefresh(true, true, true, vfsRoot)
                if (result is InitResult.Ok) {
                    // The project is a LID project now: start its server and show the status
                    // bar widget, which project open would otherwise be the first to do.
                    startLidServer(project)
                    ApplicationManager.getApplication().invokeLater({
                        project.service<StatusBarWidgetsManager>().updateWidget(LidStatusWidgetFactory::class.java)
                    }, project.disposed)
                }
            }
        })
    }

    override fun update(e: AnActionEvent) {
        e.presentation.isEnabledAndVisible = e.project != null
    }

    private fun notify(project: Project, type: NotificationType, message: String) {
        NotificationGroupManager.getInstance()
            .getNotificationGroup("LID")
            .createNotification("Initialize LID Project", message, type)
            .notify(project)
    }

    sealed interface InitResult {
        data class Ok(val output: String) : InitResult
        data class Failed(val exitCode: Int, val output: String) : InitResult
        data class NotFound(val reason: String) : InitResult
    }

    companion object {
        /**
         * [text] as notification content, which IntelliJ renders as HTML: markup characters
         * (a project path like `/work/R&D <tmp>`) are escaped and line breaks kept.
         */
        fun html(text: String): String = StringUtil.escapeXmlEntities(text).replace("\n", "<br>")

        /** Run `lidc init` in [dir], keeping its output and exit status. */
        fun runLidcInit(lidc: String, dir: File): InitResult = try {
            val process = ProcessBuilder(lidc, "init")
                .directory(dir)
                .redirectErrorStream(true)
                .start()
            val output = process.inputStream.bufferedReader().readText().trim()
            val code = process.waitFor()
            if (code == 0) InitResult.Ok(output) else InitResult.Failed(code, output)
        } catch (e: IOException) {
            InitResult.NotFound(e.message ?: e.javaClass.simpleName)
        }
    }
}
