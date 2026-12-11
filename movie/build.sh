#!/usr/bin/env sh
# Rebuilds reticle.gfx from Main.hx (needs Haxe 4 + python3, and VIper's swf2gfx.py:
# VIPER=<path to a viper checkout> ./build.sh). Uncompressed AS3, 1920x1080.
set -eu
cd "$(dirname "$0")"
: "${VIPER:?set VIPER to a viper checkout (for crates/viper/menu/swf2gfx.py)}"
haxe -cp . -main Main -swf reticle.swf -swf-version 10 -D swf-header=1920:1080:30:000000 -D no-swf-compress \
  -D swf-script-timeout=5 --macro 'addGlobalMetadata("flash.Boot", "@:build(HudBuild.rootFields())", false)' "$@"
python3 -I "$VIPER/crates/viper/menu/swf2gfx.py" reticle.swf reticle.gfx
rm -f reticle.swf
printf 'reticle.gfx: %s bytes, header %s\n' "$(wc -c < reticle.gfx | tr -d ' ')" "$(head -c 3 reticle.gfx)"
