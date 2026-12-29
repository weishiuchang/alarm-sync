# The core's Kotlin bindings (UniFFI) call it through JNA, which finds classes, fields and
# methods by name at run time: keep JNA and the bindings whole.
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keep class alarmsync.core.** { *; }
-dontwarn java.awt.**
