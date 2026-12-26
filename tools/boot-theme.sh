#!/bin/sh
# Make the pictures and fonts of the live image's boot menu (GRUB) in a copy of its theme:
#
#   tools/boot-theme.sh THEME-DIR ICON.svg
#
# Run by tools/live.sh in the build container. Needs rsvg-convert, grub-mkfont and the
# Noto Sans font.
set -eu
dir=$1 icon=$2
font=$(fc-match -f '%{file}' 'Noto Sans:style=Regular')
for size in 16 22; do grub-mkfont -n "Noto Sans" -s "$size" -o "$dir/noto-$size.pf2" "$font"; done

# The drop, then the name beside it, in one picture (librsvg reads files next to the SVG).
cp "$icon" "$dir/drop.svg"
sed -i 's|^\(<svg [^>]*>\)$|\1<image x="0" y="8" width="96" height="96" href="drop.svg"/>|' "$dir/logo.svg"
rsvg-convert "$dir/logo.svg" -o "$dir/logo.png"
rm "$dir/drop.svg" "$dir/logo.svg"

# The entries' boxes, as the nine pieces that GRUB stretches: corners of 8. The chosen one is
# rounded and coloured, the others are empty but take the same room.
piece() { # NAME X Y
    svg() { # OPACITY
        printf '<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8" viewBox="%s %s 8 8"><rect width="48" height="48" rx="8" fill="#c0622f" fill-opacity="%s"/></svg>' "$2" "$3" "$1"
    }
    svg 0.85 "$2" "$3" | rsvg-convert -o "$dir/select_$1.png"
    svg 0 "$2" "$3" | rsvg-convert -o "$dir/item_$1.png"
}
piece nw 0 0; piece n 8 0; piece ne 40 0
piece w 0 8; piece c 8 8; piece e 40 8
piece sw 0 40; piece s 8 40; piece se 40 40
