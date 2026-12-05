plugins {
    id("com.android.application")
}

android {
    namespace = "com.quaddesk.quest"
    compileSdk = 34

    defaultConfig {
        applicationId = "com.quaddesk.quest"
        // Meta Quest 3 / Horizon OS baseline (Android 10+ / API 29+, 64-bit arm64-v8a only)
        minSdk = 29
        targetSdk = 32
        versionCode = 1
        versionName = "0.1.0"

        ndk {
            abiFilters += listOf("arm64-v8a")
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            // Sign with debug key locally for rapid Quest 3 ADB sideloading;
            // replace with a release keystore for Horizon Store distribution.
            signingConfig = signingConfigs.getByName("debug")
        }
        debug {
            isDebuggable = true
        }
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
        }
    }

    packaging {
        jniLibs {
            // Ensures NativeActivity loads libquad_desk_client_quest.so and libopenxr_loader.so reliably.
            useLegacyPackaging = true
        }
    }
}

// Optional Gradle task to compile the Rust Quest 3 cdylib directly via cargo-ndk.
// Pass -PopenxrStatic=true to link OpenXR statically instead of bundling libopenxr_loader.so.
val buildRustQuestNative by tasks.registering(Exec::class) {
    group = "build"
    description = "Builds quad-desk-client-quest for arm64-v8a using cargo-ndk"
    workingDir = file("../..")

    val useStaticLoader = (project.findProperty("openxrStatic")?.toString()?.toBoolean()) == true
    val args = mutableListOf(
        "cargo", "ndk",
        "-t", "arm64-v8a",
        "-o", "android/app/src/main/jniLibs",
        "build", "--release",
        "-p", "quad-desk-client-quest",
    )
    if (useStaticLoader) {
        args += listOf("--no-default-features", "--features", "openxr-static")
    }
    commandLine(args)
}
