set(ANDROID_ABI arm64-v8a CACHE STRING "" FORCE)
set(ANDROID_PLATFORM android-26 CACHE STRING "" FORCE)
include("$ENV{NDK_HOME}/build/cmake/android.toolchain.cmake")
