#!/usr/bin/env bash
# Установка ShioAI на сервер: клонирует репо в ~/shio-ai, скачивает готовый
# полностью статический бинарь (musl) из GitHub Releases и настраивает
# systemd-сервис `shio`. Компиляция и Rust на сервере не нужны.
set -euo pipefail

REPO_URL="https://github.com/vozwey/shio-ai.git"
INSTALL_DIR="$HOME/shio-ai"
SERVICE_NAME="shio"
SERVICE_FILE="/etc/systemd/system/${SERVICE_NAME}.service"

if [ "$(id -u)" -ne 0 ]; then
  echo "Запусти скрипт от root." >&2
  exit 1
fi

echo "==> Устанавливаю ShioAI в $INSTALL_DIR"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
if [ "$SCRIPT_DIR" != "$INSTALL_DIR" ] && [ ! -d "$INSTALL_DIR/.git" ]; then
  git clone "$REPO_URL" "$INSTALL_DIR"
fi
cd "$INSTALL_DIR"

echo "==> Скачиваю готовый статический бинарь из GitHub Releases"
./update.sh

if [ ! -f .env ]; then
  cp .env.example .env
  echo "==> Создал .env из шаблона"
fi

echo "==> Настраиваю systemd-сервис $SERVICE_NAME"
cat > "$SERVICE_FILE" <<EOF
[Unit]
Description=ShioAI Telegram bot
After=network-online.target
Wants=network-online.target

[Service]
WorkingDirectory=$INSTALL_DIR
ExecStart=$INSTALL_DIR/shio-ai
Restart=always
RestartSec=5

[Install]
WantedBy=multi-user.target
EOF

systemctl daemon-reload

if grep -q '^TELEGRAM_BOT_TOKEN=.\+' .env && grep -q '^OPENAI_API_KEY=.\+' .env; then
  systemctl enable --now "$SERVICE_NAME"
  echo
  echo "Готово! Бот запущен и поднимется сам после перезагрузки сервера."
else
  systemctl enable "$SERVICE_NAME"
  echo
  echo "Готово, но токены в $INSTALL_DIR/.env пока пустые."
  echo "Впиши TELEGRAM_BOT_TOKEN и OPENAI_API_KEY, затем запусти бота:"
  echo "    systemctl start $SERVICE_NAME"
fi

echo
echo "Логи:        journalctl -u $SERVICE_NAME -f"
echo "Обновление:  cd $INSTALL_DIR && ./update.sh && systemctl restart $SERVICE_NAME"
