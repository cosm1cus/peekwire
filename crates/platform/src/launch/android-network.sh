# Runs as root in Android. Sends the new connections of all apps to our relay,
# which hands them to PeekWire. Only the rules in memory change.
#   on <relay> <port of the relay> <address of PeekWire> <name of the device>
#   off
off() {
  for tables in iptables ip6tables; do
    while $tables -w 5 -D OUTPUT -j peekwire 2>/dev/null; do :; done
    $tables -w 5 -F peekwire 2>/dev/null
    $tables -w 5 -X peekwire 2>/dev/null
  done
  while iptables -w 5 -t nat -D OUTPUT -p tcp -j peekwire 2>/dev/null; do :; done
  iptables -w 5 -t nat -F peekwire 2>/dev/null
  iptables -w 5 -t nat -X peekwire 2>/dev/null
  pkill -f '^/data/local/tmp/peekwire-relay ' 2>/dev/null
}

off
[ "$1" = on ] || exit 0
relay=$2 port=$3 proxy=$4 name=$5
chmod 755 "$relay" || exit 1
setsid "$relay" "$port" "$proxy" "$name" </dev/null >/dev/null 2>&1 &
# Until it listens, connections would fail.
tries=0
until nc -z 127.0.0.1 "$port" 2>/dev/null; do
  tries=$((tries + 1))
  [ $tries -lt 50 ] || { echo "the relay did not start"; exit 1; }
  sleep 0.1
done

# System apps, too. Only root goes past, which the relay itself is.
set -e
iptables -w 5 -t nat -N peekwire
iptables -w 5 -t nat -A peekwire -o lo -j RETURN
iptables -w 5 -t nat -A peekwire -d 10.0.2.0/24 -j RETURN
iptables -w 5 -t nat -A peekwire -m owner --uid-owner 0 -j RETURN
iptables -w 5 -t nat -A peekwire -p tcp -j REDIRECT --to-ports "$port"
# Without HTTP/3 and IPv6, apps use what we understand.
iptables -w 5 -N peekwire
iptables -w 5 -A peekwire ! -o lo -p udp --dport 443 -j REJECT
ip6tables -w 5 -N peekwire
ip6tables -w 5 -A peekwire ! -o lo -p tcp -j REJECT --reject-with tcp-reset
ip6tables -w 5 -A peekwire ! -o lo -p udp --dport 443 -j REJECT
iptables -w 5 -I OUTPUT -j peekwire
ip6tables -w 5 -I OUTPUT -j peekwire
iptables -w 5 -t nat -I OUTPUT -p tcp -j peekwire
# Apps that are open would keep their connections past us.
ss -K -t state established '! dst 127.0.0.0/8 and ! dst 10.0.2.0/24' >/dev/null 2>&1 || true
echo connected
