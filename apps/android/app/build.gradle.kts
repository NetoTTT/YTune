plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "io.github.netottt.ytune.together"
    compileSdk = 35
    defaultConfig {
        applicationId = "io.github.netottt.ytune.together"
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = "0.1.0"
    }
    // one fixed key (CI secrets), so every build installs over the last one; without it (a local
    // build) Gradle's own debug key
    val ks = System.getenv("YTUNE_KEYSTORE")?.let { file(it) }?.takeIf { it.exists() }
    if (ks != null) {
        signingConfigs.create("ytune") {
            storeFile = ks
            storePassword = System.getenv("YTUNE_KEYSTORE_PASSWORD")
            keyAlias = System.getenv("YTUNE_KEY_ALIAS")
            keyPassword = System.getenv("YTUNE_KEYSTORE_PASSWORD")
        }
    }
    buildTypes {
        getByName("debug") { if (ks != null) signingConfig = signingConfigs.getByName("ytune") }
        getByName("release") {
            isMinifyEnabled = false
            if (ks != null) signingConfig = signingConfigs.getByName("ytune")
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    buildFeatures { compose = true }
}

dependencies {
    // UniFFI's Kotlin bindings load the Rust library through JNA
    implementation("net.java.dev.jna:jna:5.15.0@aar")
    // the screen: Jetpack Compose (no Material look: the YTune Lite's own night / paper style)
    implementation(platform("androidx.compose:compose-bom:2024.12.01"))
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.9.3")
}
