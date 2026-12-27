#!/bin/bash
# Abre o aplicativo num emulador, liga a VPN e confere o adaptador. Usado no CI.
set -x
foto() { adb exec-out screencap -p > "tela-android-$1.png"; }
# Toca no primeiro elemento com este texto ou descrição.
toca() {
    adb shell uiautomator dump /sdcard/u.xml >/dev/null
    b=$(adb exec-out cat /sdcard/u.xml | tr '>' '\n' | grep -E "(text|content-desc)=\"$1\"" | head -1 |
        sed -E 's/.*bounds="\[([0-9]+),([0-9]+)\]\[([0-9]+),([0-9]+)\]".*/\1 \2 \3 \4/')
    [ -n "$b" ] || { echo "não achei: $1"; return 1; }
    set -- $b; adb shell input tap $((($1 + $3) / 2)) $((($2 + $4) / 2))
}
fim() { adb logcat -d | grep -iE "malha|AndroidRuntime|FATAL" | tail -60; exit "$1"; }

adb install -r dist/malha-android.apk || fim 1
adb shell pm grant com.malha.vpn android.permission.POST_NOTIFICATIONS
adb shell am start -W -n com.malha.vpn/.MainActivity; sleep 8
foto inicio
adb shell pidof com.malha.vpn || fim 1
toca "Ligar a VPN" || fim 1
sleep 3; foto pedido
toca "OK" || fim 1   # o pedido de permissão do próprio Android
ok=0
for i in $(seq 30); do adb shell ip -4 addr | grep -E 'tun[0-9]' && ok=1 && break; sleep 1; done
sleep 4; foto ligada
[ $ok = 1 ] || fim 1
adb shell ip route show table all | grep tun
adb shell ping -c1 -W5 1.1.1.1 || true   # o resto da internet não passa pela VPN
adb shell am start -a android.intent.action.VIEW -d malhavpn://join/teste com.malha.vpn; sleep 3
foto convite
adb shell am force-stop com.malha.vpn; adb shell am start -W -n com.malha.vpn/.MainActivity; sleep 8
foto reaberta
adb shell pidof com.malha.vpn || fim 1
echo "tudo certo"
