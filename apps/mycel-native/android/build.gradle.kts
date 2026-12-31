import java.util.Properties

plugins {
    id("com.android.application") version "9.3.1"
    id("org.jetbrains.kotlin.android") version "2.2.10"
}
val signingFile = file("keystore.properties")
android {
    namespace = "org.mycel.app"
    compileSdk = 37
    defaultConfig {
        applicationId = "org.mycel.app"
        minSdk = 26
        targetSdk = 37
        versionCode = 8001
        versionName = "0.8.1"
        ndk { abiFilters.add("arm64-v8a") }
    }
    signingConfigs {
        if (signingFile.exists()) create("release") {
            val p = Properties().apply { signingFile.inputStream().use { load(it) } }
            storeFile = file(p.getProperty("storeFile"))
            storePassword = p.getProperty("password")
            keyAlias = p.getProperty("keyAlias")
            keyPassword = storePassword
        }
    }
    buildTypes { getByName("release") { signingConfig = if (providers.gradleProperty("localSigning").orNull=="true") signingConfigs.getByName("debug") else signingConfigs.findByName("release") } }
    compileOptions { sourceCompatibility = JavaVersion.VERSION_17; targetCompatibility = JavaVersion.VERSION_17 }
    sourceSets["main"].java.srcDir("build/vault")
    sourceSets["main"].res.srcDir("build/icons")
}
val copyIcons = tasks.register<Copy>("copyIcons") {
    from("../../mycel-app/src-tauri/gen/android/app/src/main/res") { include("mipmap-*/ic_launcher.png") }
    into("build/icons")
}
val copyVault = tasks.register<Copy>("copyVault") {
    from("../../mycel-app/src-tauri/gen/android/app/src/main/java/org/mycel/app") {
        include("Vault.kt","NodeService.kt","Push.kt","FloatingMessage.kt","Video.kt")
        filteringCharset = "UTF-8"
        filter { line:String -> line.replace("MainActivity::class.java","NativeActivity::class.java")
            .replace("mycel_app_lib","mycel_native") }
    }
    into("build/vault")
}
tasks.named("preBuild") { dependsOn(copyVault,copyIcons) }
tasks.register("verifyNative") {
    doLast {
        require(file("src/main/jniLibs/arm64-v8a/libmycel_native.so").isFile) { "Missing ARM64 Rust library" }
        require(file("src/main/jniLibs/arm64-v8a/libc++_shared.so").isFile) { "Missing NDK runtime" }
    }
}
tasks.matching { it.name.startsWith("merge") && it.name.endsWith("JniLibFolders") }.configureEach { dependsOn("verifyNative") }
dependencies {
    implementation("androidx.media3:media3-transformer:1.5.1")
    implementation("androidx.media3:media3-effect:1.5.1")
    implementation("androidx.media3:media3-common:1.5.1")
    implementation("androidx.games:games-activity:4.4.0")
    implementation("androidx.work:work-runtime:2.10.1")
    implementation("com.google.firebase:firebase-messaging:24.1.2")
    implementation("androidx.appcompat:appcompat:1.7.1")
}
