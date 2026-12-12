#!/bin/sh
# Dusk hotspot helper, v2. Runs as root through sudo (see /etc/sudoers.d/dusk-hotspot).
#
#   hotspot start CARD CHANNEL MAC LIMIT USED   (stdin: SSID as hex, then the WPA2 passphrase)
#   hotspot stop
#   hotspot pause MAC | resume MAC   no internet for one device; it stays connected
#   hotspot lock | unlock            only the devices connected now can be on it
#   hotspot limit BYTES              for all devices together, up and down; 0: no limit
#   hotspot status                   "used BYTES" and "over PACKETS" (refused by the limit)
#
# Runs the access point with hostapd on a virtual interface beside CARD, so the laptop stays
# on its Wi-Fi network: dnsmasq hands out addresses, nftables NATs the clients to the uplink.
# NetworkManager is told to leave the interface alone (wpa_supplicant would switch it to
# station mode, which a card allowing one station interface refuses to bring up).
#
# Everything given to it is checked: a user allowed to run this as root must not be able to
# do more with it than run the hotspot.

set -u
PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
export PATH
umask 022

IF=dusk-ap
RUN=/run/dusk-hotspot
NET=192.168.73
NMCONF=/etc/NetworkManager/conf.d/dusk-hotspot.conf

die() {
    echo "$*" >&2
    exit 1
}

# (grep looks at each line on its own, so anything with a line break has to go first)
is_mac() {
    case "$1" in *[!0-9a-f:]*) return 1 ;; esac
    echo "$1" | grep -Eqx '([0-9a-f]{2}:){5}[0-9a-f]{2}'
}

is_bytes() { # a plain number, at most 15 digits
    case "$1" in *[!0-9]*) return 1 ;; esac
    echo "$1" | grep -Eqx '0|[1-9][0-9]{0,14}'
}

running() {
    { alive $RUN/hostapd.pid hostapd && [ -S $RUN/ctrl/$IF ]; } || die "The hotspot isn't on"
}

# ask hostapd for something; it answers OK or FAIL
ap() {
    [ "$(hostapd_cli -p $RUN/ctrl -i $IF "$@" 2>/dev/null | tail -n 1)" = OK ]
}

used() {
    nft list counter ip dusk_hotspot used 2>/dev/null | sed -n 's/.*bytes \([0-9]*\).*/\1/p'
}

# packets the limit refused
over() {
    nft list chain ip dusk_hotspot total 2>/dev/null | sed -n 's/.*counter packets \([0-9]*\).*/\1/p'
}

# the nft lines for a limit of $1 bytes with $2 already used (a new limit starts un-hit)
limit_rules() {
    echo "flush chain ip dusk_hotspot total"
    [ "$1" = 0 ] || echo "add rule ip dusk_hotspot total quota over $1 bytes used $2 bytes counter drop"
}

limit() {
    is_bytes "$1" || die "Bad limit"
    running
    used=$(used)
    limit_rules "$1" "${used:-0}" | nft -f - >/dev/null || die "Couldn't set the limit"
}

# put the devices in $RUN/paused in the firewall: by address for what they send, and by the
# IP they were given for what comes back
sync_paused() {
    {
        echo "flush set ip dusk_hotspot paused"
        echo "flush set ip dusk_hotspot paused_ip"
        while read -r m; do
            echo "add element ip dusk_hotspot paused { $m }"
            awk -v m="$m" '$2 == m && $3 ~ /^[0-9.]+$/ { print "add element ip dusk_hotspot paused_ip { " $3 " }" }' $RUN/leases 2>/dev/null
        done <$RUN/paused
    } | nft -f -
}

pause() { # MAC on|off
    is_mac "$1" || die "Bad address"
    running
    grep -vx "$1" $RUN/paused >$RUN/paused.new
    [ "$2" = off ] || echo "$1" >>$RUN/paused.new
    mv $RUN/paused.new $RUN/paused
    sync_paused || die "Couldn't change the sharing rules"
}

lock() {
    running
    ap accept_acl CLEAR
    for m in $(iw dev $IF station dump | awk '$1 == "Station" { m = $2 } $1 == "authorized:" && $2 == "yes" { print m }'); do
        ap accept_acl ADD_MAC "$m" || die "Couldn't lock the hotspot"
    done
    ap set macaddr_acl 1 || die "Couldn't lock the hotspot"
    : >$RUN/locked
}

unlock() {
    running
    # open first: clearing the list while it counts would throw everyone off
    ap set macaddr_acl 0 || die "Couldn't unlock the hotspot"
    ap accept_acl CLEAR
    rm -f $RUN/locked
}

alive() { # pidfile name
    [ -f "$1" ] || return 1
    p=$(cat "$1" 2>/dev/null)
    case "$p" in '' | *[!0-9]*) return 1 ;; esac
    [ "$(cat /proc/"$p"/comm 2>/dev/null)" = "$2" ]
}

stop() {
    alive $RUN/hostapd.pid hostapd && kill "$(cat $RUN/hostapd.pid)"
    alive $RUN/dnsmasq.pid dnsmasq && kill "$(cat $RUN/dnsmasq.pid)"
    nft delete table ip dusk_hotspot 2>/dev/null
    if [ -f $RUN/ip_forward ]; then
        cat $RUN/ip_forward >/proc/sys/net/ipv4/ip_forward
    fi
    if [ -e /sys/class/net/$IF ]; then
        # give hostapd a moment to say goodbye to the clients
        i=0
        while alive $RUN/hostapd.pid hostapd && [ $i -lt 20 ]; do
            sleep 0.1
            i=$((i + 1))
        done
        iw dev $IF del 2>/dev/null
    fi
    rm -rf $RUN
}

# NAT, what each device may do, the limit and the count
sharing() { # LIMIT USED
    {
        cat <<EOF
table ip dusk_hotspot {
    set paused { type ether_addr; }
    set paused_ip { type ipv4_addr; }
    counter used { packets 0 bytes $2 }
    chain postrouting {
        type nat hook postrouting priority srcnat; policy accept;
        ip saddr $NET.0/24 oifname != "$IF" masquerade
    }
    chain total {
    }
    chain forward {
        type filter hook forward priority filter; policy accept;
        iifname != "$IF" oifname != "$IF" accept
        iifname "$IF" ether saddr @paused drop
        oifname "$IF" ip daddr @paused_ip drop
        jump total
        counter name used
        iifname "$IF" accept
        oifname "$IF" ct state established,related accept
    }
}
EOF
        limit_rules "$1" "$2"
    } | nft -f -
}

start() {
    card=$1 ch=$2 mac=$3 max=$4 used=$5
    case "$card" in '' | -* | *[!A-Za-z0-9_.-]*) die "Bad Wi-Fi device name" ;; esac
    [ -d "/sys/class/net/$card/phy80211" ] || die "$card isn't a Wi-Fi card"
    case "$ch" in '' | *[!0-9]*) die "Bad channel" ;; esac
    is_mac "$mac" || die "Bad address"
    { is_bytes "$max" && is_bytes "$used"; } || die "Bad limit"
    IFS= read -r ssid || die "No hotspot name given"
    IFS= read -r psk || die "No hotspot password given"
    echo "$ssid" | grep -Eqx '([0-9a-f]{2}){1,32}' || die "The name must be 1–32 bytes"
    n=${#psk}
    { [ "$n" -ge 8 ] && [ "$n" -le 63 ]; } || die "The password must be 8–63 characters"
    case "$psk" in *[![:print:]]*) die "The password must be plain printable characters" ;; esac
    command -v hostapd >/dev/null || die "Needs hostapd: sudo pacman -S hostapd"
    command -v dnsmasq >/dev/null || die "Needs dnsmasq: sudo pacman -S dnsmasq"

    stop
    mkdir -m 755 $RUN || die "Can't create $RUN"
    : >$RUN/paused

    # NetworkManager must not hand the interface to wpa_supplicant, even for a moment
    if [ ! -f $NMCONF ]; then
        mkdir -p /etc/NetworkManager/conf.d
        printf '# Written by Dusk: the hotspot interface is run by hostapd.\n[keyfile]\nunmanaged-devices=interface-name:%s\n' $IF >$NMCONF
        nmcli general reload conf 2>/dev/null
    fi
    iw dev "$card" interface add $IF type __ap addr "$mac" 2>$RUN/err ||
        die "Couldn't create the hotspot interface: $(head -n 1 $RUN/err)"
    nmcli device set $IF managed no 2>/dev/null
    ip addr flush dev $IF
    ip addr add $NET.1/24 dev $IF || die "Couldn't give the hotspot its address"

    if [ "$ch" -le 14 ]; then mode=g; else mode=a; fi
    cat >$RUN/hostapd.conf <<EOF
interface=$IF
driver=nl80211
ctrl_interface=$RUN/ctrl
ssid2=$ssid
utf8_ssid=1
hw_mode=$mode
channel=$ch
ieee80211n=1
wmm_enabled=1
auth_algs=1
wpa=2
wpa_key_mgmt=WPA-PSK
rsn_pairwise=CCMP
wpa_passphrase=$psk
EOF
    chmod 600 $RUN/hostapd.conf
    # not -B: its log tells us when the AP is up, or why it isn't
    setsid hostapd $RUN/hostapd.conf </dev/null >$RUN/hostapd.log 2>&1 &
    echo $! >$RUN/hostapd.pid
    i=0
    until grep -q AP-ENABLED $RUN/hostapd.log; do
        if ! alive $RUN/hostapd.pid hostapd || [ $i -ge 100 ]; then
            why=$(grep -v -e AP-DISABLED -e '^$' $RUN/hostapd.log | tail -n 1)
            stop
            die "The access point didn't start: ${why:-hostapd gave no reason}"
        fi
        sleep 0.1
        i=$((i + 1))
    done

    dnsmasq --conf-file=/dev/null --no-hosts --interface=$IF --bind-interfaces --except-interface=lo \
        --listen-address=$NET.1 --dhcp-range=$NET.10,$NET.250,255.255.255.0,12h \
        --dhcp-option=option:router,$NET.1 --dhcp-option=option:dns-server,$NET.1 \
        --dhcp-leasefile=$RUN/leases --pid-file=$RUN/dnsmasq.pid </dev/null >$RUN/dnsmasq.log 2>&1 || {
        why=$(tail -n 1 $RUN/dnsmasq.log)
        stop
        die "dnsmasq didn't start: $why"
    }

    cat /proc/sys/net/ipv4/ip_forward >$RUN/ip_forward
    echo 1 >/proc/sys/net/ipv4/ip_forward
    sharing "$max" "$used" || { stop; die "Couldn't set up sharing (nftables)"; }
}

case "${1:-}" in
start)
    [ $# -eq 6 ] || die "usage: hotspot start CARD CHANNEL MAC LIMIT USED"
    start "$2" "$3" "$4" "$5" "$6"
    ;;
stop) stop ;;
pause) pause "${2:-}" on ;;
resume) pause "${2:-}" off ;;
lock) lock ;;
unlock) unlock ;;
limit) limit "${2:-}" ;;
status)
    echo "used $(used)"
    echo "over $(over)"
    ;;
*) die "usage: hotspot start … | stop | pause MAC | resume MAC | lock | unlock | limit BYTES | status" ;;
esac
