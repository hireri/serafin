plugins {
    id("org.jetbrains.kotlin.jvm")
    id("org.jetbrains.kotlin.plugin.serialization")
    application
}

application {
    mainClass.set("dev.metrolist.desktop.MainKt")
    // For the start script; the bundled release passes the same list from client/egui-app/src/backend.rs (JVM_ARGS).
    applicationDefaultJvmArgs = listOf("-XX:+UseSerialGC", "-Xms16m", "-Xmx384m", "-XX:MinHeapFreeRatio=10", "-XX:MaxHeapFreeRatio=20", "-XX:+IgnoreUnrecognizedVMOptions", "-XX:+UseCompactObjectHeaders", "-XX:-UsePerfData", "-Xss512k", "-XX:ReservedCodeCacheSize=48m", "-XX:CICompilerCount=2", "-Xlog:disable", "-Xlog:all=warning:stderr")
}

// Only loaded for Kotlin reflection nothing here uses; on the classpath it costs ~15-20 MB of metaspace and heap at startup.
listOf("runtimeClasspath", "compileClasspath").forEach { configurations.named(it) { exclude(group = "org.jetbrains.kotlin", module = "kotlin-reflect") } }

val ktor = "3.6.3" // 3.6.0 spins a core when a socket is full (KTOR-9959)

dependencies {
    implementation(project(":upstream"))
    implementation("io.ktor:ktor-server-core:$ktor")
    implementation("io.ktor:ktor-server-cio:$ktor")
    implementation("io.ktor:ktor-server-content-negotiation:$ktor")
    implementation("io.ktor:ktor-server-status-pages:$ktor")
    testImplementation(kotlin("test"))
}
