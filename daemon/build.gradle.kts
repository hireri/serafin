plugins {
    id("org.jetbrains.kotlin.jvm")
    id("org.jetbrains.kotlin.plugin.serialization")
    application
}

application {
    mainClass.set("dev.metrolist.desktop.MainKt")
    // For the start script; the bundled release passes the same list from client/egui-app/src/backend.rs (JVM_ARGS).
    applicationDefaultJvmArgs = listOf("-XX:+UseSerialGC", "-Xms16m", "-Xmx384m", "-XX:MinHeapFreeRatio=10", "-XX:MaxHeapFreeRatio=20", "-Xlog:disable", "-Xlog:all=warning:stderr")
}

val ktor = libs.versions.ktor.get()

dependencies {
    implementation(project(":upstream"))
    implementation(project(":bitchord"))
    implementation("io.ktor:ktor-server-core:$ktor")
    implementation("io.ktor:ktor-server-cio:$ktor")
    implementation("io.ktor:ktor-server-content-negotiation:$ktor")
    implementation("io.ktor:ktor-server-status-pages:$ktor")
    testImplementation(kotlin("test"))
}
