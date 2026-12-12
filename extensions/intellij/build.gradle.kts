plugins {
    id("java")
    id("org.jetbrains.kotlin.jvm") version "2.1.0"
    id("org.jetbrains.intellij.platform") version "2.3.0"
}

group = "dev.lid"
version = "0.5.0"

repositories {
    mavenCentral()
    intellijPlatform { defaultRepositories() }
}

dependencies {
    intellijPlatform {
        intellijIdeaCommunity("2024.3")
        plugin("com.redhat.devtools.lsp4ij:0.30.3")
        instrumentationTools()
    }
    testImplementation("org.junit.jupiter:junit-jupiter:5.10.0")
    testRuntimeOnly("org.junit.platform:junit-platform-launcher")
}

tasks.test {
    useJUnitPlatform()
}

intellijPlatform {
    pluginConfiguration {
        name = "LID - Linked-Intent Development"
        version = project.version.toString()
        ideaVersion { sinceBuild = "243" }
    }
    publishing {
        token = providers.environmentVariable("JETBRAINS_MARKETPLACE_TOKEN")
    }
    signing {
        certificateChain = providers.environmentVariable("CERTIFICATE_CHAIN")
        privateKey        = providers.environmentVariable("PRIVATE_KEY")
        password          = providers.environmentVariable("PRIVATE_KEY_PASSWORD")
    }
    pluginVerification {
        ides { recommended() }
    }
}

kotlin {
    jvmToolchain(21)
}

// The Intent Navigator page is extensions/navigator-ui, shared with the VS Code
// extension: build it with npm (Node is a build requirement) and ship
// dist/navigator.js as the resource navigator/navigator.js.
val navigatorUi: Directory = layout.projectDirectory.dir("../navigator-ui")
val npm = if (System.getProperty("os.name").lowercase().contains("windows")) "npm.cmd" else "npm"

val installNavigatorUi by tasks.registering(Exec::class) {
    description = "Installs extensions/navigator-ui's locked dependencies."
    workingDir = navigatorUi.asFile
    commandLine(npm, "ci")
    inputs.files(navigatorUi.file("package.json"), navigatorUi.file("package-lock.json"))
    // npm writes this file on every install; it stands in for node_modules.
    outputs.file(navigatorUi.file("node_modules/.package-lock.json"))
}

val buildNavigatorUi by tasks.registering(Exec::class) {
    description = "Builds the shared Intent Navigator page (extensions/navigator-ui)."
    group = "build"
    dependsOn(installNavigatorUi)
    workingDir = navigatorUi.asFile
    commandLine(npm, "run", "build")
    inputs.dir(navigatorUi.dir("src"))
    inputs.files(
        navigatorUi.file("package.json"),
        navigatorUi.file("package-lock.json"),
        navigatorUi.file("tsconfig.json"),
        navigatorUi.file("build.mjs"),
    )
    // e2e/run-ui-tests.sh sets it to build the page with the UI-test hook.
    inputs.property("testHooks", providers.environmentVariable("LID_NAVIGATOR_TEST_HOOKS").orElse(""))
    outputs.file(navigatorUi.file("dist/navigator.js"))
}

tasks.processResources {
    from(buildNavigatorUi) {
        into("navigator")
    }
}

// NavigatorBridgeTest checks the built bundle can be inlined in the panel's shell.
tasks.test {
    dependsOn(buildNavigatorUi)
    val bundle = navigatorUi.file("dist/navigator.js").asFile
    inputs.file(bundle)
    systemProperty("lid.navigatorBundle", bundle.path)
}

// Bundle the lid-lsp binary (populated by CI) into the plugin zip
// so end-users need no separate install.  The server/ dir is .gitignored
// locally; the release pipeline copies the platform binary before buildPlugin.
tasks.prepareSandbox {
    val serverDir = layout.projectDirectory.dir("server")
    if (serverDir.asFile.exists()) {
        from(serverDir) {
            into("${intellijPlatform.projectName.get()}/server")
        }
    }
}

// ── Real-IDE UI tests ─────────────────────────────────────────────────────────
// `runIdeForUiTests` starts a real IntelliJ with the plugin and the Remote
// Robot server, opened on -PlidProject; `uiTest` drives it over HTTP. The
// Navigator's JCEF browser exposes Chrome DevTools on port 9222 so the tests
// can click graph nodes. e2e/run-ui-tests.sh wires the two together.
val uiTest: SourceSet by sourceSets.creating {
    compileClasspath += sourceSets.main.get().output
    runtimeClasspath += sourceSets.main.get().output
}

val uiTestImplementation: Configuration by configurations.getting
val uiTestRuntimeOnly: Configuration by configurations.getting

repositories {
    maven("https://packages.jetbrains.team/maven/p/ij/intellij-dependencies")
}

dependencies {
    uiTestImplementation("com.intellij.remoterobot:remote-robot:0.11.23")
    uiTestImplementation("com.intellij.remoterobot:remote-fixtures:0.11.23")
    uiTestImplementation("com.squareup.okhttp3:okhttp:4.12.0")
    uiTestImplementation("com.google.code.gson:gson:2.10.1")
    uiTestImplementation("org.junit.jupiter:junit-jupiter:5.10.0")
    uiTestRuntimeOnly("org.junit.platform:junit-platform-launcher")
}

val repoRoot: File = layout.projectDirectory.asFile.resolve("../..").canonicalFile
val lidBin: String = providers.environmentVariable("LID_BIN_DIR")
    .getOrElse(repoRoot.resolve("target/debug").path)

intellijPlatformTesting {
    runIde {
        register("runIdeForUiTests") {
            task {
                jvmArgumentProviders += CommandLineArgumentProvider {
                    listOf(
                        "-Drobot-server.port=8082",
                        "-Dide.browser.jcef.debug.port=9222",
                        "-Dide.mac.message.dialogs.as.sheets=false",
                        "-Djb.privacy.policy.text=<!--999.999-->",
                        "-Djb.consents.confirmation.enabled=false",
                        "-Didea.trust.all.projects=true",
                        "-Dide.show.tips.on.startup.default.value=false",
                        "-Didea.is.internal=false",
                    )
                }
                // The plugin finds lid-lsp and lidc on PATH when no bundled
                // binary is present: put the binaries under test first.
                environment("PATH", "$lidBin${File.pathSeparator}${System.getenv("PATH")}")
                providers.gradleProperty("lidProject").orNull?.let { args(listOf(it)) }
            }
            plugins { robotServerPlugin() }
        }
    }
}

tasks.register<Test>("uiTest") {
    description = "Drives a running runIdeForUiTests IDE (see e2e/run-ui-tests.sh)."
    group = "verification"
    testClassesDirs = uiTest.output.classesDirs
    classpath = uiTest.runtimeClasspath
    useJUnitPlatform()
    // Remote Robot decodes Throwables reflectively.
    jvmArgs("--add-opens=java.base/java.lang=ALL-UNNAMED")
    systemProperty("lid.project", providers.gradleProperty("lidProject").getOrElse(""))
    testLogging { events("passed", "skipped", "failed"); exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL }
    outputs.upToDateWhen { false }
}
