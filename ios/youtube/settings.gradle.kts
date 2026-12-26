rootProject.name = "youtube"

pluginManagement { repositories { gradlePluginPortal(); mavenCentral() } }

dependencyResolutionManagement {
    repositories {
        mavenCentral()
        maven("https://jitpack.io") { content { includeGroupByRegex("com\\.github\\.MetrolistGroup.*") } }
    }
}
