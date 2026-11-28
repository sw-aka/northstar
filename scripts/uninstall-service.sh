#!/bin/sh
set -eu
[ "$(id -u)" -eq 0 ] || { echo 'Run with administrator privileges.' >&2; exit 1; }
OWNER_UID=${1:-${SUDO_UID:-}}
case "$OWNER_UID" in ''|*[!0-9]*|0) echo 'Pass the non-root client account UID.' >&2; exit 2 ;; esac
case "${2:-}" in ''|--purge) ;; *) echo 'Optional second argument: --purge' >&2; exit 2 ;; esac
# Log out in the app/CLI first to unregister the account's Meshnet device.
launchctl bootout system/dev.northstar.daemon 2>/dev/null || true
HELPER=/Library/PrivilegedHelperTools/dev.northstar.daemon
if [ -x "$HELPER" ]; then
    CLEANUP_ATTEMPTS=0
    until "$HELPER" --owner-uid "$OWNER_UID" --cleanup 2>/dev/null; do
        CLEANUP_ATTEMPTS=$((CLEANUP_ATTEMPTS + 1))
        [ "$CLEANUP_ATTEMPTS" -lt 30 ] || { echo 'Service cleanup failed; files were preserved for recovery.' >&2; exit 1; }
        sleep 1
    done
fi
rm -f /Library/LaunchDaemons/dev.northstar.daemon.plist "$HELPER" /Library/PrivilegedHelperTools/dev.northstar.transfer /Library/PrivilegedHelperTools/dev.northstar.openvpn
# Remove the command and, from earlier builds, its old nordvpn name. A link is
# removed only when it points at Northstar's own copy.
for COMMAND in northstar nordvpn; do
    if [ -L "/usr/local/bin/$COMMAND" ] && [ "$(readlink "/usr/local/bin/$COMMAND")" = "/usr/local/libexec/northstar/$COMMAND" ]; then rm "/usr/local/bin/$COMMAND"; fi
    if [ -f "/usr/local/libexec/northstar/$COMMAND" ] || [ -L "/usr/local/libexec/northstar/$COMMAND" ]; then rm "/usr/local/libexec/northstar/$COMMAND"; fi
done
rmdir /usr/local/libexec/northstar 2>/dev/null || true
rm -f /var/run/northstar/control.sock /var/run/northstar/control.pid /var/run/northstar/control.pid.new
rmdir /var/run/northstar 2>/dev/null || true
if [ "${2:-}" = --purge ]; then
    for JOURNAL in account.json network-vpn.json network-mesh.json network-mesh-exit.json mesh-host.json firewall.json; do
        rm -f "/var/db/northstar/$JOURNAL" "/var/db/northstar/.$JOURNAL.new"
    done
    rm -f /var/db/northstar/service.lock
    rmdir /var/db/northstar 2>/dev/null || true
    rm -f /var/log/northstar-service.log
fi
echo 'Northstar service removed. Account state is retained unless --purge was supplied.'
