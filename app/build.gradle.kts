buildscript {
    repositories { mavenCentral() }
    // AGP 9.5.3 brings Kotlin 2.2.10; the Compose libraries below want a newer compiler.
    dependencies { classpath("org.jetbrains.kotlin:kotlin-gradle-plugin:2.5.0") }
}

plugins {
    id("com.android.application") version "9.5.3"
    id("org.jetbrains.kotlin.plugin.compose") version "2.5.0"
}

android {
    namespace = "alarmsync.app"
    // Compose 1.13 needs Android 37.1 or later to compile against.
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }
    buildToolsVersion = "37.0.0"
    // The build image's NDK, which strips the core's library as it goes into the APK.
    ndkVersion = "30.0.16248370"
    defaultConfig {
        applicationId = "alarmsync.app"
        // Android 17: both devices run it, and Clock's timers are read in its MetricStyle.
        minSdk = 37
        targetSdk = 37
        // build.sh names each build by the minutes since 1970 when it was made, so a later build
        // is always newer: what the devices compare to update from each other.
        versionCode = (findProperty("versionCode") as String?)?.toInt() ?: error("build with app/build.sh")
        versionName = findProperty("versionName") as String
        // Both devices are arm64; the core is built for that alone (build.sh).
        ndk { abiFilters += "arm64-v8a" }
    }
    buildTypes {
        release {
            // Shrunk and optimised: the debug build's 35 MB was nearly all unused library code,
            // and Android runs a debug build with fewer optimisations (LESSONS.md, 2026-12-28).
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            // The key every build so far was signed with, Gradle's debug key, kept outside the
            // build (build.sh mounts ~/.local/share/alarm-sync-signing): Android installs an
            // update only if it is signed with the same key as the app it replaces.
            signingConfig = signingConfigs.getByName("debug")
        }
    }
    buildFeatures { compose = true }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2026.12.00"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.13.1")
    // The core's bindings call it through JNA (UniFFI).
    implementation("net.java.dev.jna:jna:5.19.1@aar")
    // The unit tests of how Clock's words are read (`build.sh testDebugUnitTest`).
    testImplementation("junit:junit:4.13.2")
}
