#!/bin/sh
# Compila o núcleo em Rust para o iPhone e o simulador e gera o projeto do Xcode.
# Precisa de um Mac com Xcode e XcodeGen (`brew install xcodegen`).
set -e
cd "$(dirname "$0")/../.."
export IPHONEOS_DEPLOYMENT_TARGET=16.0
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
for t in aarch64-apple-ios aarch64-apple-ios-sim; do
    # Só a biblioteca estática: a dinâmica não serve para o iOS.
    cargo rustc --release --locked -p malha-mobile --lib --crate-type staticlib --target $t
done
d=${CARGO_TARGET_DIR:-target}
rm -rf mobile/ios/Nucleo.xcframework
xcodebuild -create-xcframework \
    -library "$d/aarch64-apple-ios/release/libmalha_mobile.a" \
    -library "$d/aarch64-apple-ios-sim/release/libmalha_mobile.a" \
    -output mobile/ios/Nucleo.xcframework
cd mobile/ios && xcodegen generate
