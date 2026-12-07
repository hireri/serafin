// Desktop backend build: `./gradlew <task>`.
rootProject.name = "metrolist-desktop"

pluginManagement {
    repositories {
        mavenLocal()
        gradlePluginPortal()
        mavenCentral()
        google()
    }
}

dependencyResolutionManagement {
    repositories {
        exclusiveContent {
            forRepository { maven("https://jitpack.io") }
            filter { includeGroup("com.github.MetrolistGroup.innertubex") }
        }
        // google() first: AndroidX (media3, compose) is only published there, so Central's 404 (or 429, which CI runners get) per artifact is wasted work.
        google()
        mavenCentral()
        maven("https://jitpack.io")
    }
    // gradle/libs.versions.toml is picked up as `libs` automatically. Copied from Metrolist v13.7.0; versions are ours to bump now.
}

include(":shims", ":innertube", ":upstream", ":daemon")
// The Android host is opt-in (android/build.sh sets this): CI runners have ANDROID_HOME and must not pick it up.
if (System.getenv("SERAFIN_ANDROID") != null || file("local.properties").exists()) include(":android")
