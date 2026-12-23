# Runs as root in Android, after an app was installed. On a computer with an
# Intel or AMD processor, some apps made only for ARM do not find their
# libraries inside the .apk. Those that come without unpacked ones get them.
[ "$(getprop ro.product.cpu.abi)" = x86_64 ] || exit 0
for libs in /data/app/*/*/lib/arm64; do
  [ -d "$libs" ] && [ -z "$(ls "$libs")" ] || continue
  for apk in "${libs%/lib/arm64}"/*.apk; do
    # Most parts of an app have no libraries.
    unzip -o -q -j "$apk" 'lib/arm64-v8a/*.so' -d "$libs" >/dev/null 2>&1
  done
  [ -n "$(ls "$libs")" ] || continue
  chown -R system:system "$libs" && chmod 755 "$libs"/* || exit 1
  restorecon -R "$libs" >/dev/null 2>&1
done
exit 0
