#!/usr/bin/env bash
# Gera dist/lmon.exe (Windows x64) a partir do WSL/Linux usando cross (Docker).
# Requisitos: Docker rodando, `cargo install cross` e `rustup target add x86_64-pc-windows-gnu`.
set -euo pipefail

TARGET=x86_64-pc-windows-gnu
cd "$(dirname "$0")/.."

command -v cross >/dev/null || { echo "cross não encontrado: cargo install cross" >&2; exit 1; }
docker info >/dev/null 2>&1 || { echo "Docker não está acessível" >&2; exit 1; }

cross build --release --target "$TARGET"
mkdir -p dist
cp "target/$TARGET/release/lmon.exe" dist/lmon.exe
echo "OK: dist/lmon.exe ($(du -h dist/lmon.exe | cut -f1))"
