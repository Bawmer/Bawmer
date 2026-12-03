# JNI: native methods and the VpnService.protect callback are looked up by name.
-keep class com.secureshield.core.NativeCore { native <methods>; *; }
-keepclassmembers class * extends android.net.VpnService { public boolean protect(int); }
