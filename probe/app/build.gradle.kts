plugins {
    id("com.android.application") version "9.3.1"
}

android {
    namespace = "alarmsync.probe"
    compileSdk = 37
    buildToolsVersion = "37.0.0"
    defaultConfig {
        applicationId = "alarmsync.probe"
        minSdk = 34
        targetSdk = 37
        versionCode = 1
        versionName = "0.1"
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}
