# Opt-in R8 / ProGuard keep rules for standalone headset builds (-Popenxr=true).
# Excluded from normal Android builds so default APKs stay byte-identical.

# JNI entry points called by libnightjar_openxr.so (Java_com_limelight_xr_OpenXrScreenBridge_*).
-keep class com.limelight.xr.OpenXrScreenBridge {
    native <methods>;
    public static <methods>;
    public <methods>;
}

# Manifest-registered headset VR activities and their session/bar/VirtualDisplay collaborators.
-keep class com.limelight.xr.OpenXrProbeActivity { *; }
-keep class com.limelight.xr.OpenXrBigScreenActivity { *; }
-keep class com.limelight.xr.OpenXrScreenHost { *; }
-keep class com.limelight.xr.OpenXrScreenHost$LifecycleListener { *; }
-keep class com.limelight.xr.OpenXrScreenHost$InputCallbacks { *; }
-keep class com.limelight.xr.OpenXrVirtualDisplayHost { *; }
-keep class com.limelight.xr.OpenXrBarRenderer { *; }
-keep class com.limelight.xr.GlSurfaceTextureFallback { *; }

# Khronos OpenXR Android loader classes loaded via JNI / manifest.
-keep class org.khronos.openxr.** { *; }
