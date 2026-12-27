#!/bin/sh
# Instala a Malha VPN em /usr/local. Uso: sudo ./instalar.sh
set -e
cd "$(dirname "$0")"
install -Dm755 malha /usr/local/bin/malha
install -Dm644 malha.desktop /usr/local/share/applications/malha.desktop
install -Dm644 malha.svg /usr/local/share/icons/hicolor/scalable/apps/malha.svg
command -v update-desktop-database >/dev/null && update-desktop-database /usr/local/share/applications || true
command -v pkexec >/dev/null || echo "Aviso: instale o polkit (pkexec); sem ele a VPN não liga."
echo "Pronto. Abra 'Malha VPN' no menu ou execute: malha"
