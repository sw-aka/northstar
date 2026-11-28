#!/bin/sh
# Run from the packaged app's Resources directory. All system paths are fixed.
set -eu
[ "$(id -u)" -eq 0 ] || { echo 'Run with administrator privileges.' >&2; exit 1; }
OWNER_UID=${1:-${SUDO_UID:-}}
case "$OWNER_UID" in ''|*[!0-9]*|0) echo 'Pass the non-root client account UID.' >&2; exit 2 ;; esac
RESOURCES=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
[ -x "$RESOURCES/northstard" ] && [ -x "$RESOURCES/northstar" ] && [ -x "$RESOURCES/northstar-transfer" ] && [ -x "$RESOURCES/openvpn" ] || { echo 'Use the installer inside a complete Northstar.app/Contents/Resources.' >&2; exit 1; }
/bin/sh "$RESOURCES/install-pf.sh"
umask 022
PLIST=/Library/LaunchDaemons/dev.northstar.daemon.plist
HELPER=/Library/PrivilegedHelperTools/dev.northstar.daemon
# Shared system folders are created when missing but never re-owned: another
# tool may own /usr/local/bin. Northstar's own folders always belong to root.
for DIRECTORY in /Library/PrivilegedHelperTools /usr/local/libexec /usr/local/bin; do
    [ -d "$DIRECTORY" ] || install -d -o root -g wheel -m 755 "$DIRECTORY"
done
install -d -o root -g wheel -m 755 /usr/local/libexec/northstar /var/run/northstar
install -o root -g wheel -m 755 "$RESOURCES/northstard" "$HELPER.new"
mv "$HELPER.new" "$HELPER"
install -o root -g wheel -m 755 "$RESOURCES/northstar-transfer" /Library/PrivilegedHelperTools/dev.northstar.transfer.new
mv /Library/PrivilegedHelperTools/dev.northstar.transfer.new /Library/PrivilegedHelperTools/dev.northstar.transfer
install -o root -g wheel -m 755 "$RESOURCES/openvpn" /Library/PrivilegedHelperTools/dev.northstar.openvpn.new
mv /Library/PrivilegedHelperTools/dev.northstar.openvpn.new /Library/PrivilegedHelperTools/dev.northstar.openvpn
install -o root -g wheel -m 755 "$RESOURCES/northstar" /usr/local/libexec/northstar/northstar
if [ ! -e /usr/local/bin/northstar ] && [ ! -L /usr/local/bin/northstar ]; then
    ln -s /usr/local/libexec/northstar/northstar /usr/local/bin/northstar
elif [ -L /usr/local/bin/northstar ] && [ "$(readlink /usr/local/bin/northstar)" = /usr/local/libexec/northstar/northstar ]; then
    chmod -h 755 /usr/local/bin/northstar
fi
# Earlier builds installed the command as nordvpn. Remove only Northstar's own
# copy and link, and only once the new command is in place: any other
# /usr/local/bin/nordvpn belongs to someone else.
if [ -L /usr/local/bin/northstar ] && [ "$(readlink /usr/local/bin/northstar)" = /usr/local/libexec/northstar/northstar ]; then
    if [ -L /usr/local/bin/nordvpn ] && [ "$(readlink /usr/local/bin/nordvpn)" = /usr/local/libexec/northstar/nordvpn ]; then
        rm /usr/local/bin/nordvpn
    fi
    if [ -f /usr/local/libexec/northstar/nordvpn ] || [ -L /usr/local/libexec/northstar/nordvpn ]; then
        rm /usr/local/libexec/northstar/nordvpn
    fi
else
    echo 'Existing /usr/local/bin/northstar belongs to another program and was kept.'
    echo 'Run Northstar as /usr/local/libexec/northstar/northstar.'
fi
cat > "$PLIST.new" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>dev.northstar.daemon</string>
<key>ProgramArguments</key><array><string>$HELPER</string><string>--owner-uid</string><string>$OWNER_UID</string></array>
<key>RunAtLoad</key><true/>
<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
<key>Sockets</key><dict><key>Control</key><dict>
<key>SockPathName</key><string>/var/run/northstar/control.sock</string>
<key>SockPathOwner</key><integer>$OWNER_UID</integer>
<key>SockPathMode</key><integer>384</integer>
</dict></dict>
<key>ThrottleInterval</key><integer>5</integer><key>ExitTimeOut</key><integer>30</integer>
<key>ProcessType</key><string>Background</string><key>Umask</key><integer>63</integer>
<key>StandardErrorPath</key><string>/var/log/northstar-service.log</string>
<key>StandardOutPath</key><string>/var/log/northstar-service.log</string>
</dict></plist>
PLIST
chown root:wheel "$PLIST.new"
chmod 644 "$PLIST.new"
plutil -lint "$PLIST.new" >/dev/null
# Everything is staged: stop the previous service only now, so a failure above
# leaves it running.
launchctl bootout system/dev.northstar.daemon 2>/dev/null || true
mv "$PLIST.new" "$PLIST"
touch /var/log/northstar-service.log
chown root:wheel /var/log/northstar-service.log
chmod 600 /var/log/northstar-service.log
# bootout may return while the previous job is still shutting down.
ATTEMPT=0
until launchctl bootstrap system "$PLIST" 2>/dev/null; do
    ATTEMPT=$((ATTEMPT + 1))
    [ "$ATTEMPT" -lt 30 ] || { echo 'Could not start the background service.' >&2; exit 1; }
    sleep 1
done
# bootstrap registers the job before its socket and listener are ready. Wait
# for an authenticated reply so the app's first refresh cannot race startup.
ATTEMPT=0
until "$RESOURCES/northstar" service start --json >/dev/null 2>&1; do
    ATTEMPT=$((ATTEMPT + 1))
    [ "$ATTEMPT" -lt 30 ] || { echo 'The service was registered but did not become ready.' >&2; exit 1; }
    sleep 1
done
echo 'Northstar background service installed.'
