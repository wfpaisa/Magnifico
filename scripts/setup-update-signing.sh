#!/usr/bin/env bash
# Inicializa una sola vez la identidad del editor fuera del árbol de trabajo.
set -euo pipefail
cd "$(dirname "$0")/.."
umask 077
key="$HOME/.config/magnifico-release/ed25519.pem"
[[ ! -s data/update-public.pem && ! -e "$key" ]] || { echo "Ya existe una clave. No se reemplazará." >&2; exit 1; }
mkdir -p "$(dirname "$key")"
[[ $(realpath -m "$key") != "$PWD/"* ]] || exit 1
openssl genpkey -algorithm ED25519 -aes-256-cbc -out "$key"
openssl pkey -in "$key" -pubout -out data/update-public.pem
echo "Guarda una copia de seguridad de $key y su contraseña. Incluye sólo data/update-public.pem en Git."
