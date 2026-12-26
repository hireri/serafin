// InnerTubeX as a static library with one C function, for the iPhone app to link. Kotlin and Ktor match InnerTubeX's own.
plugins { kotlin("multiplatform") version "2.5.0" }

kotlin {
    listOf(iosArm64(), iosSimulatorArm64()).forEach { it.binaries.staticLib { baseName = "youtube" } }
    sourceSets {
        commonMain.dependencies {
            implementation("com.github.MetrolistGroup.innertubex:innertubex:v0.14.0")
            implementation("io.ktor:ktor-client-core:3.6.2")
            implementation("io.ktor:ktor-client-content-negotiation:3.6.2")
            implementation("io.ktor:ktor-client-encoding:3.6.2")
            implementation("io.ktor:ktor-serialization-kotlinx-json:3.6.2")
        }
        nativeMain.dependencies { implementation("io.ktor:ktor-client-darwin:3.6.2") }
    }
}
