#!/usr/bin/env bash
cd "$(dirname "$0")"
git pull
./build-static.sh
