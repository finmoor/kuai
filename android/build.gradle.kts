plugins {
    alias(libs.plugins.android.application) apply false
    alias(libs.plugins.android.library) apply false
    // 不直接用，只为把 AGP 自带的 Kotlin（2.2.10）升到和 Compose 编译器插件一致的版本
    alias(libs.plugins.kotlin.android) apply false
    alias(libs.plugins.kotlin.compose) apply false
}
