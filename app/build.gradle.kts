// LED control app for the Naver Pay Connect terminal.
// Root comes from the Magisk build (the installer pre-grants root to this package), so there is no daemon,
// no socket and no extra Magisk module to keep alive.
plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "kr.npcfw.led"
    compileSdk = 36

    defaultConfig {
        applicationId = "kr.npcfw.led"
        minSdk = 28
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
        resourceConfigurations += listOf("ko")
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            // Debug signing on purpose: the installer verifies the APK by SHA-256, not by signature,
            // and there is no store distribution. Replace with a real key if that ever changes.
            signingConfig = signingConfigs.getByName("debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.15.0")
}
