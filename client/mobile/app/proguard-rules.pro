-keepattributes *Annotation*, Signature, InnerClasses, EnclosingMethod
-keep class dev.luthesca.mobile.core.network.dto.** { *; }
-keep class dev.luthesca.mobile.core.rust.** { *; }
-keepclasseswithmembernames class * {
    native <methods>;
}
-dontwarn okhttp3.**
-dontwarn okio.**
-dontwarn ca.mpreg.**
