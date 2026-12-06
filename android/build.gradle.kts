plugins { id("com.android.application") }

android {
    namespace = "fish.aveline.serafin"
    compileSdk = 37
    defaultConfig {
        applicationId = "fish.aveline.serafin"
        minSdk = 26
        targetSdk = 34
        versionCode = 1
        versionName = "0.0.0"
    }
    // Filled by android/build.sh (cargo ndk -o).
    sourceSets["main"].jniLibs.srcDir("src/main/jniLibs")
    sourceSets["main"].assets.srcDir("build/projectm/assets") // MilkDrop presets and textures, also from build.sh
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_21
        targetCompatibility = JavaVersion.VERSION_21
    }
    packaging {
        jniLibs.useLegacyPackaging = true // extracted to disk: libserafin_login.so is executed, not loaded
        resources.excludes += listOf("META-INF/CONTRIBUTORS.md", "META-INF/LICENSE*", "META-INF/NOTICE*", "META-INF/AL2.0", "META-INF/LGPL2.1", "META-INF/*.kotlin_module", "META-INF/INDEX.LIST", "META-INF/io.netty.versions.properties", "META-INF/DEPENDENCIES")
    }
}

evaluationDependsOn(":shims")

// The shims carry fake android.* classes for the desktop; on a phone the real ones must win, so drop them from the dex.
val shimsJar = project(":shims").tasks.named<Jar>("jar")
val shimsForAndroid = tasks.register<Jar>("shimsForAndroid") {
    archiveBaseName = "shims-android"
    from(shimsJar.flatMap { it.archiveFile }.map { zipTree(it) }) { exclude("android/**") }
}

configurations.configureEach { exclude(module = "shims") }

dependencies {
    implementation(project(":daemon"))
    implementation(files(shimsForAndroid))
    implementation("com.belerweb:pinyin4j:2.5.1")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.11.0")
    implementation("androidx.media3:media3-exoplayer:1.10.1") // MediaExtractorCompat: a progressive extractor, unlike the framework one
}
