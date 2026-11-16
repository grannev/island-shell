#!/bin/sh
# island-screenshot-region.sh — a screenshot of a rectangle: the screen dims
# (slurp, in the island's colours), the dragged rectangle is saved to
# ~/Pictures/Screenshots through island-screenshot (the thumbnail flies into
# the island) and copied to the clipboard. Escape or a bare click cancels.
geometry=$(slurp -b 00000066 -c 66D9FFFF -s 66D9FF1A -w 2 2>/dev/null) || exit 0
size=${geometry#* }
width=${size%x*}
height=${size#*x}
# a click without a drag is not a rectangle
[ "${width:-0}" -ge 8 ] 2>/dev/null && [ "${height:-0}" -ge 8 ] 2>/dev/null || exit 0
dir=${XDG_PICTURES_DIR:-"$HOME/Pictures"}/Screenshots
mkdir -p "$dir"
file="$dir/$(date +%Y-%m-%d_%H-%M-%S).png"
shot=${ISLAND_SCREENSHOT:-"$HOME/.local/bin/island-screenshot"}
"$shot" "$file" -g "$geometry" >/dev/null || exit 1
wl-copy -t image/png < "$file"
paplay /usr/share/sounds/freedesktop/stereo/screen-capture.oga >/dev/null 2>&1 || true
printf '%s\n' "$file"
