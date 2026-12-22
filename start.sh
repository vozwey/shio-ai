#!/usr/bin/env bash
cd "$(dirname "$0")"
if [ ! -x ./shio-ai ]; then
  echo "Статического бинаря нет. Собери его: ./build-static.sh" >&2
  exit 1
fi
exec ./shio-ai "$@"
