// 界面自动化测试：只有一个测试包，从应用外面点（UiAutomator），和 Kuai 的安装包没有编译上的关系，调试版、发布版都能测。
// 怎么跑见 run.py。
plugins {
    alias(libs.plugins.android.library)
}

android {
    namespace = "io.github.finmoor.kuai.e2e"
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }
    defaultConfig {
        minSdk = 26
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    androidTestImplementation(libs.uiautomator)
    androidTestImplementation(libs.test.runner)
}
