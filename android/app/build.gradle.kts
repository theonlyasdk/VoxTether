plugins {
    id("com.android.application") version "9.4.1"
    id("org.jetbrains.kotlin.plugin.compose") version "2.3.20"
}
val sharedVersionFile = file("../../shared/version.txt")
val appVersion = if (sharedVersionFile.exists()) {
    sharedVersionFile.readText().trim().ifEmpty { "0.3.0" }
} else {
    "0.3.0"
}
val versionParts = appVersion.trimStart('v', 'V').substringBefore('-').split('.')
val computedVersionCode = (versionParts.getOrNull(0)?.toIntOrNull() ?: 0) * 10000 +
    (versionParts.getOrNull(1)?.toIntOrNull() ?: 0) * 100 +
    (versionParts.getOrNull(2)?.toIntOrNull() ?: 0)

android {
    namespace = "com.asdk.voxtether"
    compileSdk = 37
    defaultConfig {
        applicationId = "com.asdk.voxtether"
        minSdk = 29
        targetSdk = 37
        versionCode = maxOf(3, computedVersionCode)
        versionName = appVersion
    }
    buildFeatures { compose = true }
    sourceSets["main"].assets.srcDir("../../shared")
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}
dependencies {
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
    implementation(platform("androidx.compose:compose-bom:2026.03.01"))
    implementation("androidx.activity:activity-compose:1.12.4")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.10.0")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.10.0")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended:1.7.8")
}
