package dev.lid.intellij.settings

import dev.lid.intellij.actions.InitProjectAction
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Assumptions.assumeFalse
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.io.File

class LidBinariesTest {
    @TempDir
    lateinit var dir: File

    private fun executable(name: String, body: String = "exit 0") = File(dir, name).apply {
        writeText("#!/bin/sh\n$body\n")
        setExecutable(true)
    }

    @Test
    fun `configured server path wins over the bundled binary`() {
        val bundled = executable("bundled-lsp")
        assertEquals("/opt/lid/lid-lsp", LidBinaries.resolveServer("/opt/lid/lid-lsp", bundled))
    }

    @Test
    fun `bundled binary is used when nothing is configured`() {
        val bundled = executable("bundled-lsp")
        assertEquals(bundled.absolutePath, LidBinaries.resolveServer("", bundled))
    }

    @Test
    fun `falls back to PATH`() {
        assertEquals("lid-lsp", LidBinaries.resolveServer("", File(dir, "missing")))
        assertEquals("lid-lsp", LidBinaries.resolveServer("", null))
    }

    @Test
    fun `bundled binary name matches the release target for each platform`() {
        assertEquals("lid-lsp-aarch64-apple-darwin", LidBinaries.platformBinaryName("Mac OS X", "aarch64"))
        assertEquals("lid-lsp-x86_64-apple-darwin", LidBinaries.platformBinaryName("Mac OS X", "x86_64"))
        assertEquals("lid-lsp-x86_64-unknown-linux-gnu", LidBinaries.platformBinaryName("Linux", "amd64"))
        assertEquals("lid-lsp-aarch64-unknown-linux-gnu", LidBinaries.platformBinaryName("Linux", "aarch64"))
        assertEquals("lid-lsp-x86_64-pc-windows-msvc.exe", LidBinaries.platformBinaryName("Windows 11", "amd64"))
    }

    @Test
    fun `lidc is taken from beside a configured server, else PATH`() {
        val server = executable("lid-lsp")
        assertEquals("lidc", LidBinaries.resolveLidc(server.path))
        val lidc = executable("lidc")
        assertEquals(lidc.path, LidBinaries.resolveLidc(server.path))
        assertEquals("lidc", LidBinaries.resolveLidc(""))
    }

    @Test
    fun `a bare server command name means lidc on PATH, not in the working directory`() {
        // A bare name has no directory: an executable lidc in the working directory is not its sibling.
        val inCwd = File("lidc").absoluteFile
        assumeFalse(inCwd.exists(), "$inCwd already exists")
        try {
            inCwd.writeText("#!/bin/sh\nexit 0\n")
            inCwd.setExecutable(true)
            assertEquals("lidc", LidBinaries.resolveLidc("lid-lsp"))
        } finally {
            inCwd.delete()
        }
    }

    @Test
    fun `init reports a failing lidc with its exit code and output`() {
        val lidc = executable("lidc", "echo 'docs/arrows/index.yaml already exists' ; exit 2")
        val r = InitProjectAction.runLidcInit(lidc.path, dir)
        assertEquals(InitProjectAction.InitResult.Failed(2, "docs/arrows/index.yaml already exists"), r)
    }

    @Test
    fun `init reports a missing lidc instead of throwing`() {
        val r = InitProjectAction.runLidcInit(File(dir, "no-such-lidc").path, dir)
        assertTrue(r is InitProjectAction.InitResult.NotFound, r.toString())
    }

    @Test
    fun `init output is escaped for the notification and keeps its line breaks`() {
        assertEquals("a &lt;b&gt; &amp; c<br>line2", InitProjectAction.html("a <b> & c\nline2"))
        assertEquals(
            "/work/R&amp;D &lt;tmp&gt; looks like an existing LID project",
            InitProjectAction.html("/work/R&D <tmp> looks like an existing LID project"),
        )
    }

    @Test
    fun `init passes on success output`() {
        val lidc = executable("lidc", "echo Initialized")
        assertEquals(InitProjectAction.InitResult.Ok("Initialized"), InitProjectAction.runLidcInit(lidc.path, dir))
    }
}
