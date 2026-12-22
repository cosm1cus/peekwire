#!/usr/bin/env bash
# Opens what scripts/installers.mjs built, and sends requests through it.
# Installs nothing on a Mac: the app is used from a temporary copy.
set -euo pipefail

case "$(uname)" in
  Darwin)
    folder="$(mktemp -d)"
    trap 'hdiutil detach -quiet "$folder/image" || true; rm -rf "$folder"' EXIT
    hdiutil attach -quiet -nobrowse -mountpoint "$folder/image" target/installers/*.dmg
    cp -R "$folder/image/PeekWire.app" "$folder/"
    codesign --verify --strict "$folder/PeekWire.app"
    lipo -archs "$folder/PeekWire.app/Contents/MacOS/peekwire"
    bash .github/smoke.sh "$folder/PeekWire.app/Contents/MacOS/peekwire"
    ;;
  Linux)
    # In the container of installers.Dockerfile, as root.
    apt-get update -q
    apt-get install -qy ./target/installers/*.deb
    chmod +x target/installers/*.AppImage
    for app in "$(command -v peekwire)" "$PWD"/target/installers/*.AppImage; do
      rm -rf smoke
      xvfb-run -a -s '-screen 0 1400x900x24' bash .github/smoke.sh "$app"
    done
    ;;
esac
