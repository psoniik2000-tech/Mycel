# Add project specific ProGuard rules here.
# You can control the set of applied configuration files using the
# proguardFiles setting in build.gradle.
#
# For more details, see
#   http://developer.android.com/guide/developing/tools/proguard.html

# If your project uses WebView with JS, uncomment the following
# and specify the fully qualified class name to the JavaScript interface
# class:
#-keepclassmembers class fqcn.of.javascript.interface.for.webview {
#   public *;
#}

# Uncomment this to preserve the line number information for
# debugging stack traces.
#-keepattributes SourceFile,LineNumberTable

# If you keep the line number information, uncomment this to
# hide the original source file name.
#-renamesourcefileattribute SourceFile
# ML Kit (QR scanner) finds its parts by reflection; R8 stripped them and the release app crashed on scan.
-keep class com.google.mlkit.** { *; }
-keep class com.google.android.gms.internal.mlkit_** { *; }
# Room opens this generated WorkManager database through a reflected no-arg constructor.
-keep class androidx.work.impl.WorkDatabase_Impl { <init>(); }
# Called only from Rust over JNI.
-keep class org.mycel.app.Vault { *; }
-keep class org.mycel.app.Save { *; }
-keep class org.mycel.app.Haptics { *; }
-keep class org.mycel.app.NotificationSettings { *; }
-keep class org.mycel.app.Voice { *; }
# Push.show is called from Rust over JNI by name (lib.rs notify); R8 renamed it and the call failed silently.
-keep class org.mycel.app.Push { *; }
# Update.install is called from Rust over JNI by name (update.rs).
-keep class org.mycel.app.Update { *; }
# Queried via JNI; reports actual Android keyboard insets to the composer.
-keep class org.mycel.app.ComposerIme { *; }
