#!/bin/sh
# Install Northstar's filter and NAT traversal hooks without replacing Apple's
# child anchors, PF options, states, or enable references.
set -eu
[ "$(/usr/bin/id -u)" = 0 ] || { echo 'Run the firewall installer as administrator.' >&2; exit 1; }
PF=/sbin/pfctl
CONFIG=/etc/pf.conf
BACKUP=/etc/pf.conf.northstar-before
[ -f "$CONFIG" ] && [ ! -L "$CONFIG" ] || { echo 'The PF configuration is not a regular file.' >&2; exit 1; }
WORK=$(/usr/bin/mktemp -d /private/tmp/northstar-pf.XXXXXX)
NEW=
trap '/bin/rm -rf "$WORK" ${NEW:+"$NEW"}' EXIT HUP INT TERM

# A known configuration is intentional. Reloading an arbitrary PF root ruleset
# could remove dynamically attached system/third-party rules. Leave it untouched
# and refuse installation rather than claiming a hook that packets cannot reach.
/usr/bin/awk '
    /^[[:space:]]*#/ || /^[[:space:]]*$/ { next }
    { gsub(/^[[:space:]]+|[[:space:]]+$/, ""); print }
' "$CONFIG" > "$WORK/config.lines"
cat > "$WORK/stock.lines" <<'EOF'
scrub-anchor "com.apple/*"
nat-anchor "com.apple/*"
rdr-anchor "com.apple/*"
dummynet-anchor "com.apple/*"
anchor "com.apple/*"
load anchor "com.apple" from "/etc/pf.anchors/com.apple"
EOF
/usr/bin/sed -e '/^anchor "dev\.northstar"$/d' -e '/^anchor "dev\.northstar\.host"$/d' -e '/^nat-anchor "dev\.northstar\.host"$/d' "$WORK/config.lines" > "$WORK/without-own.lines"
if ! /usr/bin/cmp -s "$WORK/without-own.lines" "$WORK/stock.lines"; then
    echo 'Northstar requires the standard macOS PF configuration. Its existing configuration was left untouched.' >&2
    exit 1
fi

check_runtime() {
    "$PF" -sr > "$WORK/live.rules"
    # Current macOS prints `all`; accept an empty root before PF has first loaded.
    /usr/bin/sed '/^[[:space:]]*$/d' "$WORK/live.rules" > "$WORK/live.lines"
    printf 'anchor "com.apple/*" all\n' > "$WORK/stock.rules"
    printf 'anchor "dev.northstar.host" all\nanchor "dev.northstar" all\nanchor "com.apple/*" all\n' > "$WORK/own.rules"
    printf 'scrub-anchor "com.apple/*" all fragment reassemble\n' > "$WORK/scrub.rules"
    /bin/cat "$WORK/scrub.rules" "$WORK/stock.rules" > "$WORK/stock-scrub.rules"
    /bin/cat "$WORK/scrub.rules" "$WORK/own.rules" > "$WORK/own-scrub.rules"
    /usr/bin/sed -e '/^anchor "dev\.northstar" all$/d' -e '/^anchor "dev\.northstar\.host" all$/d' "$WORK/live.lines" > "$WORK/base-live.rules"
    if [ -s "$WORK/live.lines" ] && ! /usr/bin/cmp -s "$WORK/base-live.rules" "$WORK/stock.rules" && ! /usr/bin/cmp -s "$WORK/base-live.rules" "$WORK/stock-scrub.rules"; then
        echo 'PF has custom or dynamically attached root rules. Northstar left them untouched; firewall installation cannot continue.' >&2
        exit 1
    fi
    # A translation-only transaction is safe only for the stock root traversal,
    # with our optional existing NAT hook. Named children remain untouched.
    "$PF" -sn > "$WORK/live.nat"
    /usr/bin/sed 's/ all$//' "$WORK/live.nat" > "$WORK/live-normal.nat"
    /usr/bin/sed -e '/^[[:space:]]*$/d' -e '/^nat-anchor "dev\.northstar\.host" all$/d' "$WORK/live.nat" > "$WORK/base-live.nat"
    printf 'nat-anchor "com.apple/*" all\nrdr-anchor "com.apple/*" all\n' > "$WORK/stock.nat"
    if [ -s "$WORK/base-live.nat" ] && ! /usr/bin/cmp -s "$WORK/base-live.nat" "$WORK/stock.nat"; then
        echo 'PF has custom root translation rules. Northstar left them untouched; hosting installation cannot continue.' >&2
        exit 1
    fi
    # macOS -a '*' -sn does not recursively print named translation children.
    # Walk the actual kernel hierarchy, bounding depth/count and validating each
    # name before passing it as an argv value. Never evaluate names as shell code.
    printf '@root\n' > "$WORK/anchors.queue"
    anchor_index=1
    anchor_count=1
    while [ "$anchor_index" -le "$anchor_count" ]; do
        anchor=$(/usr/bin/sed -n "${anchor_index}p" "$WORK/anchors.queue")
        if [ "$anchor" = '@root' ]; then
            "$PF" -sn > "$WORK/translation.rules"
            "$PF" -s Anchors > "$WORK/anchor.children"
        else
            "$PF" -a "$anchor" -sn > "$WORK/translation.rules"
            "$PF" -a "$anchor" -s Anchors > "$WORK/anchor.children"
        fi
        if ! /usr/bin/awk '
        $1 == "nat" || $1 == "rdr" || $1 == "binat" {
            for (i = 2; i <= NF; i++) if ($i == "pass") found = 1
        }
        END { exit found ? 1 : 0 }
        ' "$WORK/translation.rules"; then
            echo 'PF has translation rules that bypass filtering. Disable the conflicting network sharing or firewall configuration before installing protection.' >&2
            exit 1
        fi
        /usr/bin/awk -v parent="$anchor" '
            NF {
                name=$0; gsub(/^[[:space:]]+|[[:space:]]+$/, "", name)
                depth=split(name, parts, "/")
                if (length(name)>1024 || depth>16 || name ~ /[^A-Za-z0-9_.\/-]/) exit 1
                for (i=1; i<=depth; i++) if (parts[i]=="" || parts[i]=="." || parts[i]=="..") exit 1
                if (parent!="@root" && index(name,parent "/")!=1) exit 1
                print name
            }
        ' "$WORK/anchor.children" > "$WORK/anchor.validated" || {
            echo 'Northstar cannot safely inspect the existing PF anchor hierarchy.' >&2
            exit 1
        }
        /bin/cat "$WORK/anchor.validated" >> "$WORK/anchors.queue"
        anchor_count=$(/usr/bin/wc -l < "$WORK/anchors.queue" | /usr/bin/tr -d ' ')
        [ "$anchor_count" -le 1025 ] || {
            echo 'Too many PF anchors to verify protection safely.' >&2
            exit 1
        }
        anchor_index=$((anchor_index + 1))
    done
}
check_runtime
cat > "$WORK/root.rules" <<'EOF'
scrub-anchor "com.apple/*"
anchor "dev.northstar.host"
anchor "dev.northstar"
anchor "com.apple/*"
EOF
"$PF" -n -R -f "$WORK/root.rules"
cat > "$WORK/root.nat" <<'EOF'
nat-anchor "dev.northstar.host"
nat-anchor "com.apple/*"
rdr-anchor "com.apple/*"
EOF
"$PF" -n -N -f "$WORK/root.nat"

    /usr/bin/awk '
        /^anchor "dev\.northstar"$/ || /^anchor "dev\.northstar\.host"$/ || /^nat-anchor "dev\.northstar\.host"$/ { next }
        /^nat-anchor "com\.apple\/\*"$/ { print "nat-anchor \"dev.northstar.host\"" }
        /^anchor "com\.apple\/\*"$/ { print "anchor \"dev.northstar.host\""; print "anchor \"dev.northstar\"" }
        { print }
    ' "$CONFIG" > "$WORK/pf.conf"
if ! /usr/bin/cmp -s "$WORK/pf.conf" "$CONFIG"; then
    [ -e "$BACKUP" ] || /bin/cp -p "$CONFIG" "$BACKUP"
    /usr/sbin/chown root:wheel "$WORK/pf.conf"
    /bin/chmod 644 "$WORK/pf.conf"
    # Same filesystem is not guaranteed for temporary files, so install into a
    # root-owned sibling before the final atomic rename. Its name is unique: the
    # running service may restore the hooks during an installation.
    NEW=$(/usr/bin/mktemp /etc/pf.conf.northstar-new.XXXXXX)
    /usr/bin/install -o root -g wheel -m 644 "$WORK/pf.conf" "$NEW"
    /bin/mv "$NEW" "$CONFIG"
    NEW=
fi

# Recheck immediately before a filter-only root transaction. In particular do
# not load /etc/pf.conf: its `load anchor com.apple` could replace child contents.
check_runtime
if ! /usr/bin/cmp -s "$WORK/live-normal.nat" "$WORK/root.nat"; then
    "$PF" -N -f "$WORK/root.nat"
fi
if ! /usr/bin/cmp -s "$WORK/live.lines" "$WORK/own-scrub.rules"; then
    "$PF" -R -f "$WORK/root.rules"
fi
"$PF" -sn > "$WORK/final.nat"
/usr/bin/sed 's/ all$//' "$WORK/final.nat" > "$WORK/final-normal.nat"
if ! /usr/bin/cmp -s "$WORK/final-normal.nat" "$WORK/root.nat"; then
    echo 'Northstar could not verify its hosting NAT hook. Hosting has not been enabled.' >&2
    exit 1
fi
"$PF" -sr > "$WORK/final.rules"
if ! /usr/bin/cmp -s "$WORK/final.rules" "$WORK/own-scrub.rules"; then
    echo 'Northstar could not verify its firewall hook. Protection has not been enabled.' >&2
    exit 1
fi
echo 'Northstar firewall hook installed. Protection remains controlled by Northstar settings.'
