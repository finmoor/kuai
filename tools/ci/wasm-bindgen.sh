#!/usr/bin/env bash
# 装 wasm-bindgen：版本同 crates/fr-web/Cargo.toml。下官方编好的（自己编要三分钟），核对不上就自己编。
set -euo pipefail
version=$(sed -n 's/^wasm-bindgen = "=\(.*\)"$/\1/p' crates/fr-web/Cargo.toml)
[ "$(wasm-bindgen --version 2>/dev/null || true)" = "wasm-bindgen $version" ] && exit 0
case "$(uname -s)" in
  Linux) target=x86_64-unknown-linux-musl ;;
  *) target=x86_64-pc-windows-msvc ;;
esac
name="wasm-bindgen-$version-$target"
base="https://github.com/wasm-bindgen/wasm-bindgen/releases/download/$version/$name.tar.gz"
tmp=$(mktemp -d)
if curl -sSfL --retry 3 -o "$tmp/$name.tar.gz" "$base" && curl -sSfL --retry 3 -o "$tmp/sum" "$base.sha256sum" &&
  [ "$(sha256sum < "$tmp/$name.tar.gz" | cut -d' ' -f1)" = "$(cut -d' ' -f1 < "$tmp/sum")" ]; then
  tar xzf "$tmp/$name.tar.gz" -C "$tmp"
  cp "$tmp/$name"/wasm-bindgen* ~/.cargo/bin/
else
  cargo install wasm-bindgen-cli --version "$version" --locked
fi
wasm-bindgen --version
