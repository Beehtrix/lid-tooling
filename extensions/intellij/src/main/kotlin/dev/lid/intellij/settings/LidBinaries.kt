package dev.lid.intellij.settings

import dev.lid.intellij.LidLanguageServerFactory
import java.io.File

/**
 * Where to find lid-lsp and lidc.
 *
 * lid-lsp: the `lid.serverPath` setting, else the binary bundled in the
 * plugin's `server/` folder, else `lid-lsp` on PATH. lidc is not bundled:
 * it is taken from beside a configured lid-lsp path, else from PATH.
 */
object LidBinaries {
    fun lidLsp(): String = resolveServer(LidSettings.getInstance().serverPath, bundledServer())

    fun lidc(): String = resolveLidc(LidSettings.getInstance().serverPath)

    internal fun resolveServer(configured: String, bundled: File?): String = when {
        configured.isNotBlank() -> configured
        bundled != null && bundled.canExecute() -> bundled.absolutePath
        else -> "lid-lsp"
    }

    internal fun resolveLidc(configuredServer: String): String {
        // A bare command name (`lid-lsp`) is looked up on PATH, so lidc is too:
        // its "directory" would be the IDE's working directory.
        val dir = configuredServer.takeIf { it.isNotBlank() }
            ?.let(::File)
            ?.takeIf { it.parentFile != null }
            ?.absoluteFile?.parentFile
        if (dir != null) {
            val name = if (isWindows()) "lidc.exe" else "lidc"
            val sibling = dir.resolve(name)
            if (sibling.canExecute()) return sibling.path
        }
        return "lidc"
    }

    /** Installed layout: `<plugin-root>/lib/<name>.jar` and `<plugin-root>/server/<binary>`. */
    private fun bundledServer(): File? = runCatching {
        val jar = LidLanguageServerFactory::class.java.protectionDomain?.codeSource?.location?.toURI()?.let(::File)
        jar?.takeIf { it.isFile }?.parentFile?.parentFile
            ?.resolve("server/${platformBinaryName(System.getProperty("os.name"), System.getProperty("os.arch"))}")
    }.getOrNull()

    private fun isWindows() = System.getProperty("os.name").lowercase().contains("win")

    /** The release's name for this platform's lid-lsp: `lid-lsp-<target triple>`. */
    internal fun platformBinaryName(osName: String, osArch: String): String {
        val os = osName.lowercase()
        val arm = osArch.lowercase() in listOf("aarch64", "arm64")
        return when {
            os.contains("win") -> "lid-lsp-x86_64-pc-windows-msvc.exe"
            os.contains("mac") && arm -> "lid-lsp-aarch64-apple-darwin"
            os.contains("mac") -> "lid-lsp-x86_64-apple-darwin"
            arm -> "lid-lsp-aarch64-unknown-linux-gnu"
            else -> "lid-lsp-x86_64-unknown-linux-gnu"
        }
    }
}
