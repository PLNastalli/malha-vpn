#!/bin/sh
# Compila o núcleo em Rust para o aplicativo. Precisa do NDK e do cargo-ndk.
# Uso: ./nucleo.sh [arm64-v8a armeabi-v7a x86_64]
set -e
cd "$(dirname "$0")/../.."
[ $# -gt 0 ] || set -- arm64-v8a armeabi-v7a x86_64
alvos=; for a in "$@"; do alvos="$alvos -t $a"; done
# Páginas de 16 KB: exigência dos aparelhos novos e da Play Store.
export RUSTFLAGS="$RUSTFLAGS -C link-arg=-Wl,-z,max-page-size=16384"
cargo ndk $alvos -p 26 -o mobile/android/app/src/main/jniLibs build --release --locked -p malha-mobile
