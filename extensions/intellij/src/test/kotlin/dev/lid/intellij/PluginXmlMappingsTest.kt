package dev.lid.intellij

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.w3c.dom.Element
import javax.xml.parsers.DocumentBuilderFactory

/**
 * The files plugin.xml hands to lid-lsp. Highlighting comes from the server's
 * semantic tokens, so a file type left out of these mappings loses its
 * `@spec` highlighting, diagnostics and navigation.
 */
class PluginXmlMappingsTest {
    private val mappings: List<Element> = run {
        val xml = javaClass.getResourceAsStream("/META-INF/plugin.xml") ?: error("META-INF/plugin.xml is not on the classpath")
        val doc = xml.use { DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(it) }
        val id = doc.getElementsByTagName("id").item(0)?.textContent
        check(id == "dev.lid") { "the first META-INF/plugin.xml on the classpath is $id's, not the LID plugin's" }
        listOf("languageMapping", "fileNamePatternMapping").flatMap { tag ->
            val nodes = doc.getElementsByTagName(tag)
            (0 until nodes.length).map { nodes.item(it) as Element }
        }
    }

    private val languages = mappings.filter { it.tagName == "languageMapping" }.map { it.getAttribute("language") }.toSet()

    private val patterns = mappings.filter { it.tagName == "fileNamePatternMapping" }
        .flatMap { it.getAttribute("patterns").split(';') }
        .map { it.trim() }
        .toSet()

    @Test
    fun `every mapping goes to lid-lsp through the LID project matcher`() {
        for (m in mappings) {
            val what = "${m.tagName} ${m.getAttribute("language")}${m.getAttribute("patterns")}"
            assertEquals(LidLanguageServerFactory.SERVER_ID, m.getAttribute("serverId"), what)
            assertEquals(LidDocumentMatcher::class.java.name, m.getAttribute("documentMatcher"), what)
        }
    }

    @Test
    fun `the IDE's own languages and plain-text files are mapped`() {
        // TextMate and TEXT cover files the IDE has no language plugin for.
        for (language in listOf("JAVA", "kotlin", "Groovy", "Markdown", "textmate", "TEXT")) {
            assertTrue(language in languages, "languageMapping for $language; mapped: $languages")
        }
    }

    @Test
    fun `source and YAML files are mapped by name whatever plugin claims them`() {
        val expected = listOf(
            // All YAML, so index.yaml and YAML eval cases under evals/ (which lidc counts as tests) are served.
            "*.yaml", "*.yml",
            "*-specs.md", "*-design.md",
            "*.sh", "*.bash", "*.zsh", "*.m", "*.mm",
            "*.rs", "*.py", "*.go", "*.ts", "*.tsx", "*.js", "*.jsx",
            "*.scala", "*.cs", "*.rb", "*.c", "*.h", "*.cpp", "*.hpp",
        )
        for (pattern in expected) {
            assertTrue(pattern in patterns, "fileNamePatternMapping for $pattern; mapped: $patterns")
        }
    }
}
