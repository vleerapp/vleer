plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

val keystore: String? = System.getenv("ANDROID_KEYSTORE_PATH")
val workspaceVersion: String = rootProject.projectDir.parentFile.resolve("Cargo.toml").readLines()
    .firstNotNullOf { Regex("""^version = "(.*)"$""").find(it)?.groupValues?.get(1) }
val nightly = providers.gradleProperty("vleer.channel").orNull == "nightly"

android {
    namespace = "app.vleerapp.vleer"
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }

    defaultConfig {
        applicationId = "app.vleerapp.vleer"
        if (nightly) applicationIdSuffix = ".nightly"
        manifestPlaceholders["appName"] = if (nightly) "Vleer Nightly" else "Vleer"
        minSdk = 28
        targetSdk = 37
        versionCode = providers.gradleProperty("vleer.versionCode").orNull?.toInt() ?: 1
        versionName = providers.gradleProperty("vleer.versionName").orNull ?: workspaceVersion
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
    }

    signingConfigs {
        if (keystore != null) {
            create("release") {
                storeFile = file(keystore)
                storePassword = System.getenv("ANDROID_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("ANDROID_KEY_ALIAS")
                keyPassword = System.getenv("ANDROID_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName(if (keystore != null) "release" else "debug")
        }
    }

    sourceSets.getByName("main") {
        java.directories.add("src/generated/kotlin")
        kotlin.directories.add("src/generated/kotlin")
        res.directories.add("src/generated/res")
        jniLibs.directories.add("src/generated/jniLibs")
    }

    buildFeatures { compose = true }
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2026.12.00")
    implementation(composeBom)
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.13.0")
    implementation("androidx.navigation:navigation-compose:2.10.2")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.11.1")
    implementation("androidx.media3:media3-session:1.11.1")
    implementation("net.java.dev.jna:jna:5.19.1@aar")
}
