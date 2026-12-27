#!/usr/bin/env bash
# Установка и обновление. Нужны podman >= 4.4 (Quadlet) и systemd, запуск от root.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"
DIR="$PWD"

[ "$(id -u)" -eq 0 ] || { echo "Запусти от root." >&2; exit 1; }
command -v podman >/dev/null || { echo "Поставь podman." >&2; exit 1; }

if [ ! -f config.toml ]; then
  cp config.example.toml config.toml
  chmod 600 config.toml
  echo "Создан $DIR/config.toml. Заполни его и запусти ./install.sh ещё раз."
  exit 0
fi

podman build -t localhost/shio-ai .

# старый сервис (без контейнера) перекрыл бы новый с тем же именем
if [ -f /etc/systemd/system/shio.service ]; then
  systemctl disable --now shio
  rm /etc/systemd/system/shio.service
fi

# перенос старой базы из корня репозитория, существующее не затирается
mkdir -p data
for f in *.db *.db-*; do
  if [ -f "$f" ] && [ ! -e "data/$f" ]; then cp "$f" data/; fi
done

mkdir -p /etc/containers/systemd
cat > /etc/containers/systemd/shio.container <<EOF
[Unit]
Description=ShioAI Telegram bot
Wants=network-online.target
After=network-online.target

[Container]
Image=localhost/shio-ai:latest
Volume=$DIR/config.toml:/etc/shio/config.toml:ro,Z
Volume=$DIR/data:/data:Z

[Service]
Restart=always
RestartSec=5

[Install]
WantedBy=multi-user.target
EOF

systemctl daemon-reload
systemctl restart shio
echo "Запущено. Логи: journalctl -u shio -f"
