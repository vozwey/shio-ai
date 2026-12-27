#!/usr/bin/env bash
# Обновление ShioAI: скачивает готовый статический бинарь из GitHub Releases
# и проверяет контрольную сумму SHA-256. Компиляция на сервере не требуется.
set -euo pipefail

cd "$(dirname "$0")"
RELEASE_URL="https://github.com/vozwey/shio-ai/releases/latest/download"

echo "==> Скачиваю последний статический бинарь shio-ai"
curl -fsSL "$RELEASE_URL/shio-ai" -o shio-ai.new
curl -fsSL "$RELEASE_URL/shio-ai.sha256" -o shio-ai.sha256

echo "==> Проверяю SHA-256"
EXPECTED_SHA="$(awk '{print $1}' shio-ai.sha256)"
ACTUAL_SHA="$(sha256sum shio-ai.new | awk '{print $1}')"
if [ "$EXPECTED_SHA" != "$ACTUAL_SHA" ]; then
  echo "ОШИБКА: контрольная сумма не совпала!" >&2
  rm -f shio-ai.new
  exit 1
fi

chmod +x shio-ai.new
mv -f shio-ai.new shio-ai
echo "==> Готово: shio-ai обновлён (sha256: $ACTUAL_SHA)"
