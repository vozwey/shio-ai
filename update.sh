#!/usr/bin/env bash
cd "$(dirname "$0")"
git pull
.venv/bin/pip install -r requirements.txt
