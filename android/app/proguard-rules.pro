# JNA 经反射找本地方法、结构体和回调
-dontwarn java.awt.**
-keep class com.sun.jna.** { *; }
-keepclassmembers class * extends com.sun.jna.** { public *; }
# UniFFI 生成的绑定（包名见各包的 uniffi.toml）：本地函数按名字注册，结构体按注解排字段。
# 每个包都要整包保留，漏了发布版一启动就崩；生成绑定时会核对（build.gradle.kts 的 UniffiBindgen）
-keep class io.github.finmoor.kuai.core.** { *; }
-keep class io.github.finmoor.kuai.front.** { *; }
