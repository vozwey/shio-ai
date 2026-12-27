#!/usr/bin/env bash
# Переезд ShioAI в изолированный контейнер (docker compose + Tor для веб-тулов).
# Компиляция на сервере не нужна: образ собирает GitHub Actions.
set -euo pipefail

DIR="${SHIO_DIR:-/opt/shio}"
OLD="$HOME/shio-ai"
RAW="https://raw.githubusercontent.com/vozwey/shio-ai/main"

if [ "$(id -u)" -ne 0 ]; then
  echo "Запусти скрипт от root." >&2
  exit 1
fi
if ! command -v docker >/dev/null 2>&1 || ! docker compose version >/dev/null 2>&1; then
  echo "Нужны docker и docker compose: curl -fsSL https://get.docker.com | sh" >&2
  exit 1
fi

mkdir -p "$DIR/data"
cd "$DIR"
curl -fsSL "$RAW/docker-compose.yml" -o docker-compose.yml

if [ ! -f .env ]; then
  if [ -f "$OLD/.env" ]; then
    cp "$OLD/.env" .env
  else
    curl -fsSL "$RAW/.env.example" -o .env
    echo "==> Впиши TELEGRAM_BOT_TOKEN и OPENAI_API_KEY в $DIR/.env и запусти скрипт снова"
  fi
fi
chmod 600 .env

if [ -f "$OLD/memory.db" ] && [ ! -f data/memory.db ]; then
  cp "$OLD/memory.db" data/memory.db
fi
chown -R 65532:65532 data

if systemctl list-unit-files shio.service 2>/dev/null | grep -q shio.service; then
  echo "==> Отключаю старый systemd-сервис shio"
  systemctl disable --now shio || true
fi

docker compose pull
docker compose up -d
echo "Готово. Логи: docker compose -f $DIR/docker-compose.yml logs -f shio"
echo "Обновление: cd $DIR && docker compose pull && docker compose up -d"
