# Package code loads against these by name from its own class loader.
-keep class app.gecko.sdk.** { *; }

# UniFFI bindings call libgecko_bridge.so through JNA, which uses reflection.
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keep class app.gecko.core.** { *; }
-dontwarn java.awt.**
