-keepattributes *Annotation*, Signature, InnerClasses, EnclosingMethod, RuntimeVisibleAnnotations, RuntimeVisibleParameterAnnotations

# Luthesca DTOs, JNI bridge, and Retrofit interfaces
-keep class dev.luthesca.mobile.core.network.dto.** { *; }
-keep class dev.luthesca.mobile.core.rust.** { *; }
-keep interface dev.luthesca.mobile.core.network.LuthescaApi { *; }
-keepclasseswithmembernames class * {
    native <methods>;
}

# Kotlinx Serialization
-keepattributes *Annotation*, InnerClasses
-dontnote kotlinx.serialization.AnnotationsKt
-keepclassmembers class kotlinx.serialization.json.** {
    *** Companion;
}
-keepclasseswithmembers class kotlinx.serialization.json.** {
    kotlinx.serialization.KSerializer serializer(...);
}
-keep,includedescriptorclasses class dev.luthesca.mobile.**$$serializer { *; }
-keepclassmembers class dev.luthesca.mobile.** {
    *** Companion;
}
-keepclasseswithmembers class dev.luthesca.mobile.** {
    kotlinx.serialization.KSerializer serializer(...);
}

# Mihon reader views & image decoder
-keep class com.davemorrissey.labs.subscaleview.** { *; }
-keep class tachiyomi.decoder.** { *; }
-keep class com.github.chrisbanes.photoview.** { *; }

# Suppress benign third-party warnings under R8 full mode
-dontwarn okhttp3.**
-dontwarn okio.**
-dontwarn ca.mpreg.**
-dontwarn org.jsoup.**
-dontwarn retrofit2.**
-dontwarn javax.annotation.**
-dontwarn org.codehaus.mojo.animal_sniffer.**
