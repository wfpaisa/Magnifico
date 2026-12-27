#!/usr/bin/env bash
# Se ejecuta sin privilegios en un directorio privado. Sólo se elevan los instaladores.
set -euo pipefail
export PATH=/usr/bin:/bin
phase=$1 version=$2 exe=$3
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ && $(uname -m) == x86_64 ]]
base="https://github.com/wfpaisa/Magnifico/releases/download/v$version"
name="magnifico-$version-linux-x86_64"
case "$exe" in
    /usr/bin/magnifico)
        if dpkg-query -S "$exe" 2>/dev/null | grep -q '^magnifico: '; then
            file="magnifico_${version}-1_amd64.deb"
            manager=apt-get
        elif [[ $(rpm -qf --qf '%{NAME}' "$exe" 2>/dev/null) == magnifico ]]; then
            file="magnifico-$version-1.x86_64.rpm"
            manager=dnf
            if ! command -v dnf >/dev/null; then manager=zypper; fi
        else exit 10; fi ;;
    /usr/local/bin/magnifico|"$HOME/.local/bin/magnifico") file="$name.tar.gz" ;;
    *.AppImage) file="magnifico-$version-x86_64.AppImage" ;;
    *) exit 10 ;;
esac
fetch() {
    curl -q -fsSL --proto '=https' --connect-timeout 10 --max-time 300 --max-filesize "$2" -o "$1" "$base/$1"
}
if [[ $phase == download ]]; then
    fetch SHA256SUMS 65536
    fetch SHA256SUMS.sig 1024
fi
openssl pkeyutl -verify -pubin -inkey key.pem -rawin -in SHA256SUMS -sigfile SHA256SUMS.sig || exit 11
hash=$(awk -v f="$file" '$2==f {print $1}' SHA256SUMS)
[[ $hash =~ ^[a-f0-9]{64}$ ]] || exit 11
if [[ $phase == download ]]; then fetch "$file" 536870912; fi
printf '%s  %s\n' "$hash" "$file" | sha256sum -c - || exit 11
[[ $phase == install ]] || exit 0
case "$file" in
    *.deb|*.rpm)
        case "$manager" in
            apt-get) pkexec /usr/bin/apt-get -y --no-remove install "$PWD/$file" ;;
            dnf) pkexec /usr/bin/dnf -y install "$PWD/$file" ;;
            zypper) pkexec /usr/bin/zypper --non-interactive install "$PWD/$file" ;;
        esac
        exit 0 ;;
    *.tar.gz)
        tar -xzf "$file" "$name/magnifico"
        file="$name/magnifico"
        if [[ $exe == /usr/local/bin/magnifico ]]; then
            pkexec /usr/bin/install -m755 "$PWD/$file" "$exe"
            exit 0
        fi ;;
esac
# Conserva una copia y sustituye el ejecutable en el mismo sistema de archivos.
[[ -f $exe && ! -L $exe && -O $exe ]]
stage=$(mktemp -d -- "$(dirname "$exe")/.magnifico.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
install -m755 "$file" "$stage/new"
ln -- "$exe" "$stage/previous"
mv -fT -- "$stage/previous" "$exe.previous"
mv -fT -- "$stage/new" "$exe"
