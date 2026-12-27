// Kotlin, Ktor and kotlinx versions follow InnerTubeX's own (build/src/innertubex/gradle/libs.versions.toml).
plugins {
    kotlin("multiplatform") version "2.5.0"
    kotlin("plugin.serialization") version "2.5.0"
}

kotlin {
    listOf(linuxX64(), mingwX64()).forEach { it.binaries.executable { entryPoint = "main" } }
    compilerOptions.freeCompilerArgs.add("-Xexpect-actual-classes")
    sourceSets {
        all {
            languageSettings.optIn("kotlin.RequiresOptIn")
            languageSettings.optIn("kotlin.ExperimentalStdlibApi")
        }
        commonMain {
            kotlin.srcDir("build/src/innertubex/src/commonMain/kotlin")
            kotlin.srcDir("build/src/quackjs/src/commonMain/kotlin")
            dependencies {
                implementation("io.ktor:ktor-client-core:3.6.2")
                implementation("io.ktor:ktor-client-content-negotiation:3.6.2")
                implementation("io.ktor:ktor-client-encoding:3.6.2")
                implementation("io.ktor:ktor-serialization-kotlinx-json:3.6.2")
                implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.13.0")
                implementation("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.11.0")
            }
        }
        nativeMain.dependencies { implementation("io.ktor:ktor-client-curl:3.6.2") }
    }
}
