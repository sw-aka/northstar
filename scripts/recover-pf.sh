#!/bin/sh
# Explicit emergency recovery. This removes only Northstar's filter rules and
# enable reference. It does not disable PF or remove another product's rules.
set -eu
[ "$(/usr/bin/id -u)" = 0 ] || { echo 'Run firewall recovery as administrator.' >&2; exit 1; }
[ "$#" = 0 ] || { echo 'Usage: recover-pf.sh' >&2; exit 1; }
PF=/sbin/pfctl
JOURNAL=/var/db/northstar/firewall.json
"$PF" -a dev.northstar -f /dev/null
if [ -f "$JOURNAL" ] && [ ! -L "$JOURNAL" ]; then
    # The token is a PF reference, not an account secret. Read only this narrow
    # journal; never inspect or change Northstar's private account.json.
    TOKEN=$(/usr/bin/plutil -extract token raw -o - "$JOURNAL" 2>/dev/null || true)
    case "$TOKEN" in
        ''|*[!0-9]*) ;;
        *)
            if "$PF" -s References | /usr/bin/awk -v token="$TOKEN" '
                { line = $0; gsub(/[^0-9]+/, " ", line); n = split(line, values, " "); for (i = 1; i <= n; i++) if (values[i] == token) found = 1 }
                END { exit !found }
            '; then
                "$PF" -X "$TOKEN"
            fi
            ;;
    esac
    # Do not retain an active journal after emergency recovery; the app should
    # verify/re-arm protection explicitly on its next service start.
    /bin/rm "$JOURNAL"
fi
echo 'Northstar firewall rules released. Other PF rules and references were preserved.'
echo 'If Northstar is running with protection enabled, it may restore those rules. Disable protection in Northstar to keep it off.'
