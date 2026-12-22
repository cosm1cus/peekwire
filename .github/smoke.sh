#!/usr/bin/env bash
# Opens the app given as the first argument, sends requests through it, asks for
# them like an AI client and takes a picture of the screen. Changes no system
# settings, and leaves the usual port to whatever else may use it.
set -euo pipefail

mkdir -p smoke
export PEEKWIRE_DATA_DIR="$PWD/smoke/data"
mkdir -p "$PEEKWIRE_DATA_DIR"
echo '{"port":9190,"ai":{"enabled":true,"port":9191,"hosts":["example.com"]}}' > "$PEEKWIRE_DATA_DIR/settings.json"
"$1" &
app=$!
trap 'kill $app 2>/dev/null || true' EXIT

for _ in $(seq 60); do
  curl -s -o /dev/null http://127.0.0.1:9190/ && break
  sleep 0.5
done

options=(-sS --fail --retry 3 -o /dev/null -w '%{http_code} %{url}\n'
  -x http://127.0.0.1:9190 --cacert "$PEEKWIRE_DATA_DIR/ca.pem")
if [ "${RUNNER_OS:-}" = Windows ]; then
  options+=(--ssl-revoke-best-effort)
fi
curl "${options[@]}" https://example.com/
curl "${options[@]}" https://www.rust-lang.org/
curl "${options[@]}" http://example.com/

ask() {
  curl -sS --fail http://127.0.0.1:9191/mcp \
    -H "Authorization: Bearer $(cat "$PEEKWIRE_DATA_DIR/ai-token")" \
    -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' \
    -d "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"$1\",\"arguments\":$2}}"
}
found="$(ask find_requests '{}')"
echo "$found"
grep -q 'example.com' <<< "$found"
if grep -q 'rust-lang' <<< "$found"; then
  echo 'a host that is not allowed was shown' >&2
  exit 1
fi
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
