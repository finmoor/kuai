import javax.inject.Inject

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

// Rust 核心编哪几种 ABI：真机 arm64-v8a，模拟器 x86_64。只装模拟器时加 -Pkuai.abis=x86_64，省一半编译
val rustAbis = providers.gradleProperty("kuai.abis").orElse("arm64-v8a,x86_64").get()
    .split(",").map { it.trim() }
val minSdkVersion = 26
// 版本号与电脑版一致：没传 -Pkuai.version 时取仓库根 Cargo.toml 的 [workspace.package] version
val cargoVersion = providers.fileContents(rootProject.layout.projectDirectory.file("../Cargo.toml")).asText.map { toml ->
    toml.lines().dropWhile { it.trim() != "[workspace.package]" }
        .firstOrNull { it.trim().startsWith("version") }?.substringAfter('"')?.substringBefore('"') ?: "0.1.0"
}

android {
    namespace = "io.github.finmoor.kuai"
    // AndroidX 新版要求用 37.2 编译；targetSdk 仍是 36
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }
    ndkVersion = "28.2.13676358"

    defaultConfig {
        applicationId = "io.github.finmoor.kuai"
        minSdk = minSdkVersion
        targetSdk = 36
        // 发版时 CI 也传 Cargo.toml 的版本号（见 .github/workflows/android.yml）
        versionName = providers.gradleProperty("kuai.version").orElse(cargoVersion).get()
        // 末两位给预览版：2.25.0-preview.3 是 2250003，2.25.0 是 2250099（2.24.0 及以前没有这两位，都比它们小）
        versionCode = versionName!!.split("-").let { parts ->
            val (a, b, c) = parts[0].split(".").map { it.toInt() }
            val preview = parts.getOrNull(1)?.substringAfterLast('.')?.toInt() ?: 99
            (a * 10000 + b * 100 + c) * 100 + preview
        }
        // JNA 的 aar 带四种 ABI，只留 Rust 核心编了的
        ndk { abiFilters += rustAbis }
    }

    // 发布版的签名：密钥库和密码从环境变量来（CI 里是仓库的 Secrets），没有就不签名
    val keystore = System.getenv("KUAI_KEYSTORE")
    if (keystore != null) {
        signingConfigs {
            create("release") {
                storeFile = file(keystore)
                storePassword = System.getenv("KUAI_STORE_PASSWORD")
                keyAlias = System.getenv("KUAI_KEY_ALIAS")
                keyPassword = System.getenv("KUAI_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            if (keystore != null) signingConfig = signingConfigs.getByName("release")
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
    }

    // 系统设置里可单独给本应用选语言（Android 13 起）
    androidResources {
        generateLocaleConfig = true
    }
}

dependencies {
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.material3)
    implementation(libs.compose.ui.tooling.preview)
    debugImplementation(libs.compose.ui.tooling)
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.kotlinx.coroutines.android)
    // 扫码：CameraX 取帧、ZXing 认二维码（不依赖 Google 服务）
    implementation(libs.camera.camera2)
    implementation(libs.camera.lifecycle)
    implementation(libs.camera.view)
    implementation(libs.zxing.core)
    // UniFFI 生成的绑定经 JNA 调 Rust 核心；aar 里带各 ABI 的 libjnidispatch.so
    implementation(variantOf(libs.jna) { artifactType("aar") })
}

/** 用 cargo-ndk 编 Rust 核心（crates/fr-mobile），输出 `<abi>/libfr_mobile.so`。 */
abstract class CargoNdk : DefaultTask() {
    @get:Input abstract val abis: ListProperty<String>
    @get:Input abstract val release: Property<Boolean>
    @get:Input abstract val platform: Property<Int>
    @get:Internal abstract val workspace: DirectoryProperty
    @get:Internal abstract val ndk: DirectoryProperty
    @get:OutputDirectory abstract val output: DirectoryProperty
    @get:Inject abstract val exec: ExecOperations

    init {
        // 要不要重编由 cargo 判断，没改时一两秒
        doNotTrackState("cargo 自己判断要不要重编")
    }

    @TaskAction
    fun build() {
        val out = output.get().asFile
        out.deleteRecursively()
        val args = mutableListOf("cargo", "ndk")
        abis.get().forEach { args += listOf("-t", it) }
        args += listOf("-P", platform.get().toString(), "-o", out.absolutePath, "build", "-p", "fr-mobile")
        if (release.get()) args += "--release"
        exec.exec {
            workingDir = workspace.get().asFile
            environment("ANDROID_NDK_HOME", ndk.get().asFile.absolutePath)
            commandLine(args)
        }
    }
}

/** 从编出来的 libfr_mobile.so 生成 Kotlin 绑定（UniFFI，包名见 crates/fr-mobile/uniffi.toml）。 */
abstract class UniffiBindgen : DefaultTask() {
    @get:InputFile @get:PathSensitive(PathSensitivity.NONE) abstract val library: RegularFileProperty
    @get:InputFile @get:PathSensitive(PathSensitivity.NONE) abstract val config: RegularFileProperty
    /** 混淆规则：生成的每个包都得在里面整包保留 */
    @get:InputFile @get:PathSensitive(PathSensitivity.NONE) abstract val rules: RegularFileProperty
    @get:Internal abstract val workspace: DirectoryProperty
    @get:OutputDirectory abstract val output: DirectoryProperty
    @get:Inject abstract val exec: ExecOperations

    @TaskAction
    fun generate() {
        val out = output.get().asFile
        out.deleteRecursively()
        exec.exec {
            workingDir = workspace.get().asFile
            commandLine(
                "cargo", "run", "-q", "-p", "fr-mobile-bindgen", "--features", "cli", "--",
                "generate", "--library", library.get().asFile.absolutePath,
                "--language", "kotlin", "--out-dir", out.absolutePath, "--no-format",
            )
        }
        // 发布版混淆后 JNA 按名字、注解找本地函数和结构体：没整包保留的包一启动就崩，调试版不混淆看不出来
        val kept = rules.get().asFile.readText()
        val missing = out.walkTopDown()
            .filter { it.isFile && it.extension == "kt" }
            .mapNotNull { file -> file.useLines { lines -> lines.firstOrNull { it.startsWith("package ") } } }
            .map { it.removePrefix("package ").trim() }
            .distinct()
            .filter { !kept.contains("-keep class $it.** { *; }") }
            .toList()
        if (missing.isNotEmpty()) {
            throw GradleException("proguard-rules.pro 缺少整包保留：${missing.joinToString { "-keep class $it.** { *; }" }}")
        }
    }
}

val workspaceDir: Directory = rootProject.layout.projectDirectory.dir("..")

androidComponents {
    onVariants { variant ->
        val suffix = variant.name.replaceFirstChar { it.uppercase() }
        val cargo = tasks.register<CargoNdk>("cargoNdk$suffix") {
            abis = rustAbis
            release = variant.buildType == "release"
            platform = minSdkVersion
            workspace = workspaceDir
            ndk = androidComponents.sdkComponents.ndkDirectory
        }
        variant.sources.jniLibs?.addGeneratedSourceDirectory(cargo, CargoNdk::output)
        val bindgen = tasks.register<UniffiBindgen>("uniffiBindgen$suffix") {
            library = cargo.flatMap { it.output.file("${rustAbis.first()}/libfr_mobile.so") }
            config = workspaceDir.file("crates/fr-mobile/uniffi.toml")
            rules = layout.projectDirectory.file("proguard-rules.pro")
            workspace = workspaceDir
        }
        variant.sources.kotlin?.addGeneratedSourceDirectory(bindgen, UniffiBindgen::output)
    }
}
