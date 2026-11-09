#!/bin/sh
# Run manually: sudo sh scripts/05-new-laptop.sh [path/to/SF-Pro.dmg]
# Setting up a freshly installed laptop for the island:
#   1. Wi-Fi: the Debian installer leaves the wireless interface to ifupdown
#      (/etc/network/interfaces), so NetworkManager lists it "unmanaged" and
#      the island's Wi-Fi sheet finds no networks. The interface's stanza is
#      commented out (backup beside it) and its SSID / key move into a
#      NetworkManager profile.
#   2. Fonts: SF Pro Text (the island, hyprlock, sway titles) from Apple's
#      SF-Pro.dmg, unpacked with Debian's 7zip as the user, not as root; and
#      Segoe UI (GTK, dunst, fuzzel) copied from the Windows partition,
#      mounted read-only.
#   3. Packages the island relies on that a fresh Debian lacks: fprintd and
#      its PAM module (Touch ID: sudo, polkit, the lock screen), swaylock
#      (lock.sh's fallback while hyprlock is not built), evince (PDF opener),
#      wvkbd (the layout button's on-screen keyboard).
# Every step is skipped when already done, so the script can run again.
set -eu
if [ "$(id -u)" -ne 0 ]; then
    echo 'Run with sudo: sudo sh scripts/05-new-laptop.sh' >&2
    exit 1
fi
USER_NAME=${SUDO_USER:?run through sudo so the fonts go to your home}
USER_HOME=$(getent passwd "$USER_NAME" | cut -d: -f6)
FONTS="$USER_HOME/.local/share/fonts"
as_user() { runuser -u "$USER_NAME" -- "$@"; }

# --- 1. Wi-Fi to NetworkManager --------------------------------------------
IFACES=/etc/network/interfaces
for dev in $(ls /sys/class/net); do
    [ -d "/sys/class/net/$dev/wireless" ] || continue
    grep -Eq "^[[:space:]]*iface[[:space:]]+$dev([[:space:]]|$)" "$IFACES" || continue
    echo "Wi-Fi: $dev is configured by ifupdown, handing it to NetworkManager"
    ssid=$(awk -v d="$dev" '$1=="iface"{inside=($2==d)} inside && $1=="wpa-ssid"{sub(/^[ \t]*wpa-ssid[ \t]+/,""); print; exit}' "$IFACES")
    psk=$(awk -v d="$dev" '$1=="iface"{inside=($2==d)} inside && $1=="wpa-psk"{sub(/^[ \t]*wpa-psk[ \t]+/,""); print; exit}' "$IFACES")
    conf=$(awk -v d="$dev" '$1=="iface"{inside=($2==d)} inside && $1=="wpa-conf"{print $2; exit}' "$IFACES")
    if [ -z "$ssid" ] && [ -n "$conf" ] && [ -r "$conf" ]; then
        ssid=$(sed -n 's/^[[:space:]]*ssid="\(.*\)"[[:space:]]*$/\1/p' "$conf" | head -1)
        psk=$(sed -n 's/^[[:space:]]*psk="\{0,1\}\([^"]*\)"\{0,1\}[[:space:]]*$/\1/p' "$conf" | head -1)
    fi
    if ! ifdown "$dev" 2>/dev/null; then
        [ -f "/run/wpa_supplicant.$dev.pid" ] && kill "$(cat "/run/wpa_supplicant.$dev.pid")" || true
        ip addr flush dev "$dev"
    fi
    cp -a "$IFACES" "$IFACES.before-networkmanager"
    # Comment out the interface's own stanza and its auto / allow-hotplug line.
    awk -v d="$dev" '
        /^[ \t]*(iface|mapping|source|auto|allow-[a-z]+)[ \t]/ { inside = 0 }
        $1 == "iface" && $2 == d { inside = 1 }
        ($1 == "auto" || $1 ~ /^allow-/) {
            n = 0; out = $1
            for (i = 2; i <= NF; i++) if ($i == d) n++; else out = out " " $i
            if (n) { print "# " $0 " (island-shell: Wi-Fi moved to NetworkManager)"
                     if (out != $1) print out
                     next }
        }
        inside { print "# " $0; next }
        { print }
    ' "$IFACES.before-networkmanager" > "$IFACES"
    nmcli general reload conf 2>/dev/null || true
    systemctl restart NetworkManager
    sleep 3
    nmcli device set "$dev" managed yes
    if [ -n "$ssid" ] && ! nmcli -t -f 802-11-wireless.ssid connection show 2>/dev/null | grep -qxF "802-11-wireless.ssid:$ssid"; then
        if [ -n "$psk" ]; then
            nmcli connection add type wifi ifname "$dev" con-name "$ssid" ssid "$ssid" \
                wifi-sec.key-mgmt wpa-psk wifi-sec.psk "$psk"
        else
            nmcli connection add type wifi ifname "$dev" con-name "$ssid" ssid "$ssid"
        fi
    fi
    [ -n "$ssid" ] && { nmcli connection up "$ssid" ifname "$dev" || echo "  could not connect to $ssid yet; pick it in the island"; }
    echo "  backup: $IFACES.before-networkmanager"
done
nmcli -t -f DEVICE,TYPE,STATE device | grep ':wifi:' || true

# --- 2a. SF Pro Text -------------------------------------------------------
if fc-list ':family=SF Pro Text' | grep -q .; then
    echo 'SF Pro Text: already installed'
else
    command -v 7z >/dev/null || command -v 7zz >/dev/null || { apt-get update; apt-get install -y 7zip; }
    Z=$(command -v 7z || command -v 7zz)
    work=$(as_user mktemp -d)
    dmg=${1:-}
    if [ -z "$dmg" ]; then
        dmg="$work/SF-Pro.dmg"
        as_user curl -fL -o "$dmg" https://devimages-cdn.apple.com/design/resources/download/SF-Pro.dmg
    fi
    # dmg -> pkg -> Payload (gzip) -> cpio -> Library/Fonts/*.otf; 7z opens
    # each layer, so unpack whatever archive appears until the fonts show.
    as_user sh -eu -c '
        cd "$1"; "$3" x -y -o"l0" "$2" >/dev/null
        for round in 1 2 3 4 5 6; do
            find . -name "SF-Pro-Text-*.otf" | grep -q . && break
            next=$(find . \( -name "*.pkg" -type f -o -name "Payload*" -type f \) ! -name "*.done" | head -1)
            [ -n "$next" ] || break
            "$3" x -y -o"l$round" "$next" >/dev/null; mv "$next" "$next.done"
        done' sh "$work" "$dmg" "$Z"
    as_user mkdir -p "$FONTS/SF-Pro"
    find "$work" \( -name 'SF-Pro-Text-*.otf' -o -name 'SF-Pro-Display-*.otf' \) \
        -exec install -o "$USER_NAME" -m 0644 {} "$FONTS/SF-Pro/" \;
    rm -rf "$work"
    echo "SF Pro: $(ls "$FONTS/SF-Pro" | wc -l) files in $FONTS/SF-Pro"
fi

# --- 2b. Segoe UI from Windows ---------------------------------------------
if fc-list ':family=Segoe UI' | grep -q .; then
    echo 'Segoe UI: already installed'
else
    found=
    for part in $(lsblk -nrpo NAME,FSTYPE | awk '$2=="ntfs"{print $1}'); do
        mnt=$(mktemp -d)
        if mount -o ro "$part" "$mnt" 2>/dev/null; then
            if [ -d "$mnt/Windows/Fonts" ]; then
                as_user mkdir -p "$FONTS/SegoeUI"
                find "$mnt/Windows/Fonts" -maxdepth 1 -iname 'segoeui*.ttf' \
                    -exec install -o "$USER_NAME" -m 0644 {} "$FONTS/SegoeUI/" \;
                found=$part
            fi
            umount "$mnt"
        fi
        rmdir "$mnt"
        [ -n "$found" ] && break
    done
    if [ -n "$found" ]; then
        echo "Segoe UI: $(ls "$FONTS/SegoeUI" | wc -l) files from $found"
    else
        echo 'Segoe UI: no Windows partition with Windows/Fonts found (hibernated Windows will not mount: shut it down fully)'
    fi
fi

# --- 3. Packages -------------------------------------------------------------
missing=
for pkg in fprintd libpam-fprintd swaylock evince wvkbd; do
    dpkg-query -W -f='${Status}' "$pkg" 2>/dev/null | grep -q 'ok installed' || missing="$missing $pkg"
done
if [ -n "$missing" ]; then
    apt-get update
    # shellcheck disable=SC2086
    apt-get install -y $missing
fi
pam-auth-update --enable fprintd
# Does libfprint drive this laptop's reader? (Its hwdb also lists known
# unsupported readers, so ask fprintd itself.)
if fprintd-list "$USER_NAME" 2>&1 | grep -q 'No devices available'; then
    echo 'Fingerprint: this reader is not supported by Debian'"'"'s libfprint; Touch ID stays idle'
else
    fprintd-list "$USER_NAME" || true
    echo 'Fingerprint: enroll a finger as yourself with: fprintd-enroll'
fi

as_user fc-cache -f "$FONTS"
echo
echo 'Done. Restart the island so it picks up the fonts:'
echo '  systemctl --user restart island-shell'
