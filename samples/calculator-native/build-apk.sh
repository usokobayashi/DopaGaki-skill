#!/bin/sh
# Dopagaki Calc (Rust native) - manual debug APK build, no Gradle.
# Same toolchain as the WebView build (~/workspace/android-build):
# Temurin 17 + SDK 34 build-tools, NDK r27c for the Rust cross-build.
set -e
cd "$(dirname "$0")"
ROOT="$HOME/workspace/android-build"
export PATH="$HOME/.cargo/bin:$ROOT/jdk/bin:$PATH"
BT="$ROOT/sdk/build-tools/34.0.0"
AJAR="$ROOT/sdk/platforms/android-34/android.jar"
NDKBIN="$ROOT/ndk/android-ndk-r27c/toolchains/llvm/prebuilt/linux-x86_64/bin"
KS="$ROOT/app/build/debug.keystore"

# 1) Rust cdylib for aarch64, stripped.
cargo build -p dopagaki-android --target aarch64-linux-android --release
SO=target/aarch64-linux-android/release/libdopagaki_android.so
"$NDKBIN/llvm-strip" -o build-apk/libdopagaki_android.so "$SO"

# 2) Resources + manifest link (no dex: NativeActivity is a system class).
mkdir -p build-apk/stage/lib/arm64-v8a dist
"$BT/aapt2" compile --dir android/res -o build-apk/res.zip
"$BT/aapt2" link -o build-apk/app-unsigned.apk -I "$AJAR" \
  --manifest android/AndroidManifest.xml build-apk/res.zip \
  --min-sdk-version 26 --target-sdk-version 34 --version-code 3 --version-name 0.3

# 3) Add the native library (stored; extractNativeLibs=true).
cp build-apk/libdopagaki_android.so build-apk/stage/lib/arm64-v8a/
(cd build-apk/stage && zip -q ../app-unsigned.apk lib/arm64-v8a/libdopagaki_android.so)

# 4) Align + sign with the shared debug keystore.
"$BT/zipalign" -f 4 build-apk/app-unsigned.apk build-apk/app-aligned.apk
"$BT/apksigner" sign --ks "$KS" --ks-pass pass:android \
  --key-pass pass:android --out dist/dopagaki-calc-native-debug.apk build-apk/app-aligned.apk
"$BT/apksigner" verify dist/dopagaki-calc-native-debug.apk
echo "OK: dist/dopagaki-calc-native-debug.apk"
"$BT/aapt2" dump badging dist/dopagaki-calc-native-debug.apk | head -8
