#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SDK="${ANDROID_HOME:-$HOME/Android/Sdk}"
NDK="${ANDROID_NDK_HOME:-$HOME/Android/android-ndk-r27c}"
BUILD_TOOLS="$SDK/build-tools/35.0.0"
ANDROID_JAR="$SDK/platforms/android-35/android.jar"
SIGNER="$HOME/Android/tools/uber-apk-signer.jar"
OUT_DIR="$ROOT/target/android-local"

export ANDROID_NDK_HOME="$NDK"
export PATH="$HOME/.cargo/bin:$PATH"

cd "$ROOT"

echo "[1/5] Building native Rust library (arm64-v8a)..."
mkdir -p android/app/src/main/jniLibs/arm64-v8a
cargo ndk -t arm64-v8a --platform 26 -o android/app/src/main/jniLibs build --release --lib

LIBCXX=$(find "$NDK" -path "*/aarch64-linux-android/libc++_shared.so" | head -n1)
cp "$LIBCXX" android/app/src/main/jniLibs/arm64-v8a/

echo "[2/5] Compiling resources & AndroidManifest.xml with aapt2..."
rm -rf "$OUT_DIR" && mkdir -p "$OUT_DIR/res_compiled" "$OUT_DIR/classes" "$OUT_DIR/dex"
sed 's/<manifest /<manifest package="dev.whisperingabysss.dystopia" /' \
  android/app/src/main/AndroidManifest.xml > "$OUT_DIR/AndroidManifest.xml"
"$BUILD_TOOLS/aapt2" compile --dir android/app/src/main/res -o "$OUT_DIR/res.zip"
"$BUILD_TOOLS/aapt2" link \
  -I "$ANDROID_JAR" \
  --manifest "$OUT_DIR/AndroidManifest.xml" \
  --min-sdk-version 26 \
  --target-sdk-version 35 \
  --version-code 4 \
  --version-name 0.2.2-local \
  -o "$OUT_DIR/base.apk" \
  "$OUT_DIR/res.zip"

echo "[3/5] Compiling MainActivity.java & converting to classes.dex..."
if command -v javac >/dev/null 2>&1; then
  javac --release 17 -cp "$ANDROID_JAR" -d "$OUT_DIR/classes" \
    android/app/src/main/java/dev/whisperingabysss/dystopia/MainActivity.java
else
  java -jar "$HOME/Android/tools/ecj.jar" -8 -bootclasspath "$ANDROID_JAR" -d "$OUT_DIR/classes" \
    android/app/src/main/java/dev/whisperingabysss/dystopia/MainActivity.java
fi
"$BUILD_TOOLS/d8" --min-api 26 --lib "$ANDROID_JAR" --output "$OUT_DIR/dex" \
  "$OUT_DIR/classes/dev/whisperingabysss/dystopia/MainActivity.class"

echo "[4/5] Packaging APK (uncompressed .so for 4KB page alignment)..."
python3 - "$OUT_DIR/base.apk" "$OUT_DIR/dex/classes.dex" \
  "$ROOT/android/app/src/main/jniLibs/arm64-v8a/libdystopia.so" \
  "$ROOT/android/app/src/main/jniLibs/arm64-v8a/libc++_shared.so" \
  "$OUT_DIR/unsigned.apk" <<'PY'
import sys, zipfile

base_apk, dex_path, so_path, cxx_path, out_apk = sys.argv[1:6]
with zipfile.ZipFile(base_apk, "r") as zin, zipfile.ZipFile(out_apk, "w") as zout:
    for item in zin.infolist():
        data = zin.read(item.filename)
        zi = zipfile.ZipInfo(item.filename)
        zi.compress_type = item.compress_type
        zout.writestr(zi, data)

    with open(dex_path, "rb") as f:
        zi = zipfile.ZipInfo("classes.dex")
        zi.compress_type = zipfile.ZIP_DEFLATED
        zout.writestr(zi, f.read())

    for arcname, src in [
        ("lib/arm64-v8a/libdystopia.so", so_path),
        ("lib/arm64-v8a/libc++_shared.so", cxx_path),
    ]:
        with open(src, "rb") as f:
            zi = zipfile.ZipInfo(arcname)
            zi.compress_type = zipfile.ZIP_STORED
            zout.writestr(zi, f.read())
PY

echo "[5/5] Aligning & signing APK..."
java -jar "$SIGNER" --apks "$OUT_DIR/unsigned.apk" --out "$OUT_DIR"
SIGNED=$(ls "$OUT_DIR"/*debugSigned.apk | head -n1)
cp "$SIGNED" "$OUT_DIR/Dystopia-local.apk"
ls -lh "$OUT_DIR/Dystopia-local.apk"
