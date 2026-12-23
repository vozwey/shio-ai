#!/usr/bin/env bash
# Сборка полностью статичного бинаря (musl + crt-static, см. .cargo/config.toml)
# и проверка, что динамического линкера у него нет.
set -euo pipefail
cd "$(dirname "$0")"

if ! command -v cargo >/dev/null 2>&1; then
  echo "Не найден cargo. Поставь Rust: https://rustup.rs" >&2
  exit 1
fi

# таргет подтянется из rust-toolchain.toml при первом запуске
rustup target add x86_64-unknown-linux-musl >/dev/null 2>&1 || true

if [ -f Cargo.lock ]; then
  cargo build --release --target x86_64-unknown-linux-musl --locked
else
  cargo build --release --target x86_64-unknown-linux-musl
fi

BIN="target/x86_64-unknown-linux-musl/release/shio-ai"
cp "$BIN" ./shio-ai
chmod +x ./shio-ai

echo "==> Проверка статики:"
file ./shio-ai || true
if ldd ./shio-ai 2>&1 | grep -Eq 'not a dynamic executable|statically linked'; then
  echo "OK: бинарь полностью статичный (libc и линкер зашиты в musl)"
else
  echo "ВНИМАНИЕ: ldd не подтвердил статику:" >&2
  ldd ./shio-ai || true
fi
echo "==> Готово: ./shio-ai"
