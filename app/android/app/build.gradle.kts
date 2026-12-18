// LED control app for the Naver Pay Connect terminal. UI in Flutter (lib/), LED access and the Tasker, boot and
// webhook entry points in Kotlin (src/main/kotlin/), so those keep working without starting the Flutter engine.
// Root comes from the Magisk build (the installer pre-grants root to this package): no daemon, no socket, no module.
plugins {
    id("com.android.application")
    id("dev.flutter.flutter-gradle-plugin")
}

android {
    namespace = "com.lovebycoma.npcled"
    compileSdk = flutter.compileSdkVersion
    ndkVersion = flutter.ndkVersion

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    defaultConfig {
        // The installer pre-grants root to this package name (src/build/apps.rs LED_PACKAGE).
        applicationId = "com.lovebycoma.npcled"
        minSdk = 28
        targetSdk = flutter.targetSdkVersion
        versionCode = flutter.versionCode
        versionName = flutter.versionName
    }

    buildTypes {
        release {
            // Debug key on purpose: the installer checks the APK by SHA-256, not by signature, and there is no store
            // release. The release build is still not debuggable, which matters: with pre-granted root, `run-as` on a
            // debuggable build would hand out a root shell.
            signingConfig = signingConfigs.getByName("debug")
        }
    }
}

kotlin {
    compilerOptions {
        jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.17.0")
}

flutter {
    source = "../.."
}
