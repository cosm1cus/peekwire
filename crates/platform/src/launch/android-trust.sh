# Runs inside Android as root. Lets apps accept the certificate as if it came
# with the system. The disk of the system stays as it is: a cold boot undoes it.
# $1: the certificate, $2: the file name it needs, $3: the hash of its key.
set -e
APEX=/apex/com.android.conscrypt/cacerts
OLD=/system/etc/security/cacerts

# Chrome wants public logs for certificates of the system. This one has none.
FLAGS="_ --ignore-certificate-errors-spki-list=$3"
if [ "$(cat /data/local/tmp/chrome-command-line 2>/dev/null)" != "$FLAGS" ]; then
  # It reads this only when it starts. It opens its pages again.
  am force-stop com.android.chrome </dev/null >/dev/null 2>&1 || true
fi
for name in chrome webview; do
  for dir in /data/local /data/local/tmp; do
    echo "$FLAGS" > $dir/$name-command-line
    chmod 644 $dir/$name-command-line
  done
done

NOW=$OLD
[ -d $APEX ] && NOW=$APEX
if cmp -s $1 $NOW/$2; then
  echo trusted
  exit
fi
if ! grep -q " $OLD tmpfs " /proc/mounts; then
  COPY=/data/local/tmp/peekwire-certificates
  rm -rf $COPY
  mkdir -m 700 $COPY
  cp $NOW/* $COPY/
  mount -t tmpfs tmpfs $OLD
  cp $COPY/* $OLD/
  rm -rf $COPY
fi
cp $1 $OLD/$2
chown root:root $OLD/*
chmod 644 $OLD/*
chmod 755 $OLD
chcon u:object_r:system_security_cacerts_file:s0 $OLD $OLD/*
# Since Android 14 they are part of a module, and each process has its own view
# of the files. Apps get theirs from the zygotes. Those that already run need
# it, too: restarting them all ends an emulator that draws with a graphics card.
if [ -d $APEX ]; then
  ZYGOTES=$(pidof zygote64 zygote || true)
  APPS=
  for zygote in $ZYGOTES; do
    APPS="$APPS $(pgrep -P $zygote || true)"
  done
  for process in 1 $ZYGOTES $APPS; do
    # One may have ended meanwhile.
    nsenter --mount=/proc/$process/ns/mnt -- mount --bind $OLD $APEX 2>/dev/null || true
  done
  cmp -s $1 $APEX/$2
fi
echo trusted
