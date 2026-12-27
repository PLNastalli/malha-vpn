plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// A chave de assinatura vem do ambiente; nunca fica no repositório.
val store: String? = System.getenv("MALHA_KEYSTORE")

android {
    namespace = "com.malha.vpn"
    compileSdk = 35
    defaultConfig {
        applicationId = "com.malha.vpn"
        minSdk = 26
        targetSdk = 35
        versionCode = 2
        versionName = "0.2.0"
    }
    signingConfigs {
        if (store != null) create("release") {
            storeFile = file(store)
            storePassword = System.getenv("MALHA_KEYSTORE_PASSWORD")
            keyAlias = System.getenv("MALHA_KEY_ALIAS")
            keyPassword = System.getenv("MALHA_KEY_PASSWORD")
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.findByName("release")
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    // Bibliotecas geradas por `mobile/android/nucleo.sh`.
    splits.abi { isEnable = false }
}
