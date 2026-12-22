#!/usr/bin/env bash
# Opens the real app, sends requests through it and takes a picture of the
# screen. Changes no system settings.
set -euo pipefail

mkdir -p smoke
export PEEKWIRE_DATA_DIR="$PWD/smoke/data"
./target/debug/peekwire &
app=$!
trap 'kill $app 2>/dev/null || true' EXIT

for _ in $(seq 60); do
  curl -s -o /dev/null http://127.0.0.1:9090/ && break
  sleep 0.5
done

options=(-sS --fail --retry 3 -o /dev/null -w '%{http_code} %{url}\n'
  -x http://127.0.0.1:9090 --cacert "$PEEKWIRE_DATA_DIR/ca.pem")
if [ "${RUNNER_OS:-}" = Windows ]; then
  options+=(--ssl-revoke-best-effort)
fi
curl "${options[@]}" https://example.com/
curl "${options[@]}" https://www.rust-lang.org/
curl "${options[@]}" http://example.com/
sleep 5

case "${RUNNER_OS:-}" in
  Windows)
    powershell -NoProfile -Command '
      Add-Type -AssemblyName System.Windows.Forms, System.Drawing
      $area = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
      $image = New-Object System.Drawing.Bitmap $area.Width, $area.Height
      [System.Drawing.Graphics]::FromImage($image).CopyFromScreen(0, 0, 0, 0, $area.Size)
      $image.Save("smoke/window.png")'
    ;;
  macOS) screencapture -x smoke/window.png ;;
  Linux) import -window root smoke/window.png ;;
esac

kill -0 $app # still running
