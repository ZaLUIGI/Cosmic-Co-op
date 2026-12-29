import java.util.Properties
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    alias(libs.plugins.android.application)
}

/**
 * Local release signing from the git-ignored android/keystore.properties (see
 * keystore.properties.example). Without it, release builds are debug-signed.
 */
val keystoreProps = Properties().apply {
    rootProject.file("keystore.properties").takeIf { it.exists() }?.inputStream()?.use(::load)
}

// -Pfaceship.shared=true marks a build that leaves this machine, which must hold nothing from the
// game: it leaves out the game's icon, refuses the game library and never has the development extras.
val shared = providers.gradleProperty("faceship.shared").orNull.toBoolean()

// -Pfaceship.dev=true: the home screen passes adb's extras (args, driver, autostart) on to the game.
// Any app on the device can start the home screen, and with them could have the game load a library
// of its own, so they are only in a build asked for by name.
val dev = providers.gradleProperty("faceship.dev").orNull.toBoolean() && !shared

// One version for every system, the workspace's. Android goes by a whole number that has to grow:
// 0.9.8 is 20908. (The 20000 keeps it above the 10104 of the app's first builds.)
val (major, minor, patch) = Regex("""(?m)^version = "(\d+)\.(\d+)\.(\d+)"""")
    .find(providers.fileContents(rootProject.layout.projectDirectory.file("../Cargo.toml")).asText.get())!!
    .destructured.toList().map(String::toInt)

android {
    // The code's own name, Brian Jr's, who began the port. The app's ID is another: it is Cosmic Co-op's,
    // and never to change, since Android takes an app with another ID for another app.
    namespace = "jr.brian.faceship"
    compileSdk = 36

    defaultConfig {
        applicationId = "io.github.zaluigi.cosmiccoopr"
        minSdk = 33
        targetSdk = 36
        versionCode = 20000 + major * 10000 + minor * 100 + patch
        versionName = "$major.$minor.$patch"
        ndk { abiFilters += "arm64-v8a" }
        buildConfigField("boolean", "DEV_EXTRAS", dev.toString())
    }

    val gameLibrary = file("src/main/jniLibs/arm64-v8a/libmain.so")
    if (shared && gameLibrary.exists()) {
        throw GradleException(
            "faceship.shared: $gameLibrary is built from your disc (game/code) and can't leave this machine",
        )
    }

    // The ship icon from the player's game files (make-icon.sh) in local builds; else FaceShip's own
    // star, the setup program's.
    val gameIcon = file("icon-from-game")
    val useGameIcon = !shared && gameIcon.isDirectory
    if (useGameIcon) {
        sourceSets.getByName("main").res.directories.add(gameIcon.path)
    }
    defaultConfig.manifestPlaceholders["appIcon"] =
        if (useGameIcon) "@mipmap/ic_launcher" else "@mipmap/ic_faceship"

    signingConfigs {
        keystoreProps.getProperty("storeFile")?.let { store ->
            create("release") {
                storeFile = file(store)
                storePassword = keystoreProps.getProperty("storePassword")
                    ?: keystoreProps.getProperty("storePasswordFile")?.let { file(it).readText().trim() }
                keyAlias = keystoreProps.getProperty("keyAlias")
                keyPassword = keystoreProps.getProperty("keyPassword") ?: storePassword
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            // Debug-signed without a keystore, for local builds.
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        buildConfig = true
    }

    packaging {
        // libadrenotools installs its hooks from the app's library folder, so the libraries
        // must be unpacked there.
        jniLibs { useLegacyPackaging = true }
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(JvmTarget.JVM_17)
    }
}

dependencies {
    // FileProvider, for what the player shares.
    implementation(libs.androidx.core.ktx)
    implementation(libs.kotlinx.coroutines.android)

    testImplementation(libs.junit)
    testImplementation(libs.kotlinx.coroutines.test)
    // The real org.json for unit tests: android.jar's is stubs that throw.
    testImplementation(libs.org.json)

    // SDL's Java side (SDLActivity), fetched by fetch-sdl.sh.
    implementation(files("libs/sdl3.jar"))
}
