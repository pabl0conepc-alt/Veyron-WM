#!/bin/sh
# The lock screen's cards: hyprlock runs `lockinfo.sh <topic>` and shows what
# it prints (Pango markup). Written by Veryon next to hyprlock.conf.
# `calendar` takes the colour of today as its second argument (rrggbb).

dir="${XDG_RUNTIME_DIR:-/tmp}/veryon-lock"
mkdir -p "$dir"

pt=false
case "${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}" in pt*) pt=true ;; esac
say() { if $pt; then printf '%s\n' "$1"; else printf '%s\n' "$2"; fi; }

# Text from outside (song titles) must not break the markup.
escape() { sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'; }

# wttr.in, as the dashboard reads it, kept for 30 minutes.
weather() {
    file="$dir/weather"
    if [ -z "$(find "$file" -mmin -30 2>/dev/null)" ]; then
        lang=en
        $pt && lang=pt
        answer=$(curl -s --max-time 5 "https://wttr.in/?format=%t|%C|%f|%h|%w&lang=$lang")
        case "$answer" in
            *'|'*'|'*) printf '%s\n' "$answer" >"$file" ;;
            *) [ -f "$file" ] || : >"$file" ;;
        esac
    fi
    cut -d'|' -f"$1" "$file" 2>/dev/null | escape
}

symbol() { printf '<span font_desc="Material Symbols Rounded">%s</span>' "$1"; }

case "$1" in
    weather-desc)
        desc=$(weather 2)
        if [ -n "$desc" ]; then printf '%s\n' "$desc"; else say "Sem clima" "No weather"; fi ;;
    weather-big)
        temp=$(weather 1 | tr -d '+')
        printf '%s  %s\n' "${temp:---°C}" "$(symbol partly_cloudy_day)" ;;
    weather-feels)
        feels=$(weather 3 | tr -d '+')
        say "Sensação ${feels:---°C}" "Feels like ${feels:---°C}" ;;
    weather-hilo)
        humidity=$(weather 4)
        wind=$(weather 5)
        say "Umidade ${humidity:---} • Vento ${wind:---}" "Humidity ${humidity:---} • Wind ${wind:---}" ;;
    logo)
        id=$(. /etc/os-release 2>/dev/null; printf '%s' "$ID")
        case "$id" in
            arch) printf '\357\214\203\n' ;;      # nf-linux-archlinux
            debian) printf '\357\214\206\n' ;;    # nf-linux-debian
            ubuntu) printf '\357\214\233\n' ;;    # nf-linux-ubuntu
            fedora) printf '\357\214\212\n' ;;    # nf-linux-fedora
            *) printf '\357\214\232\n' ;;         # nf-linux-tux
        esac ;;
    fetch)
        os=$(. /etc/os-release 2>/dev/null; printf '%s' "${PRETTY_NAME:-Linux}")
        up=$(uptime -p 2>/dev/null | sed -e 's/^up //' -e 's/ weeks\{0,1\}/w/' -e 's/ days\{0,1\}/d/' \
            -e 's/ hours\{0,1\}/h/' -e 's/ minutes\{0,1\}/m/' -e 's/,//g')
        {
            printf 'OS  : %.14s\n' "$os"
            printf 'WM  : Veryon\n'
            printf 'USER: %.14s\n' "$(id -un)"
            printf 'UP  : %.20s\n' "$up"
        } | escape ;;
    media-title)
        title=$(playerctl metadata title 2>/dev/null | escape)
        if [ -n "$title" ]; then printf '%.40s\n' "$title"; else say "Nada tocando" "Nothing playing"; fi ;;
    media-artist)
        artist=$(playerctl metadata artist 2>/dev/null | escape)
        if [ -n "$artist" ]; then printf '%.40s\n' "$artist"; else say "Toque uma música!" "Try playing some music!"; fi ;;
    media-icon)
        if [ "$(playerctl status 2>/dev/null)" = Playing ]; then symbol pause; else symbol play_arrow; fi
        echo ;;
    date)
        date +'%A • %-d %b' | tr '[:lower:]' '[:upper:]' ;;
    cpu)
        # Busy share since the last reading, kept in a file between calls.
        read -r _ user nice system idle iowait irq softirq steal _ </proc/stat
        busy=$((user + nice + system + irq + softirq + steal))
        total=$((busy + idle + iowait))
        last="$dir/cpu"
        if [ -f "$last" ] && read -r last_busy last_total <"$last" && [ "$total" -gt "$last_total" ]; then
            percent=$(( (busy - last_busy) * 100 / (total - last_total) ))
        else
            percent=$(( busy * 100 / total ))
        fi
        printf '%s %s\n' "$busy" "$total" >"$last"
        printf '%s%%\n' "$percent" ;;
    mem)
        awk '/^MemTotal:/ {t=$2} /^MemAvailable:/ {a=$2} END {printf "%d%%\n", (t-a)*100/t}' /proc/meminfo ;;
    disk)
        df -P / | awk 'NR==2 {print $5}' ;;
    calendar)
        today=$(date +%-d)
        cal 2>/dev/null | sed -e 's/[[:space:]]*$//' | escape | awk -v d="$today" -v c="${2:-ffffff}" '
            NR <= 2 { print; next }
            {
                line = " " $0 " "
                if (!done && match(line, "[^0-9]" d "[^0-9]")) {
                    line = substr(line, 1, RSTART) "<span foreground=\"#" c "\"><b>" d "</b></span>" substr(line, RSTART + RLENGTH - 1)
                    done = 1
                }
                print substr(line, 2, length(line) - 2)
            }' ;;
    *)
        echo "lockinfo: unknown topic '$1'" >&2
        exit 1 ;;
esac
