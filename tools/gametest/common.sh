# Sourced by the test scripts: settings, the paths, and helpers.
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"; REPO="$(cd "$HERE/../.." && pwd)"
[ -f "$HERE/local.env" ] || { echo "tools/gametest/local.env is missing (template: local.example.env)"; exit 1; }
. "$HERE/local.env"; export HOME_ZONE PLAYER_SIM
export SIMS4FRIENDS_LANG=en   # the scripts look for the English lines of the launcher
M="$USER_DIR/Mods/Sims4Friends"; L="$M/sims4friends_mod.log"; EXE="$REPO/dist/sims4friends.exe"
mkdir -p "$WORK"; cd "$REPO"
count() { local c; c=$(grep -c "$1" "$L" 2>/dev/null); echo "${c:-0}"; }
stop_tools() {   # only the test scripts' own python processes
    powershell -c "Get-CimInstance Win32_Process | ? {\$_.CommandLine -match 'gametest|replay_host' -and \$_.Name -like 'python*'} | % { Stop-Process -Id \$_.ProcessId -Force }"
}
stop_launcher() {   # only the one from this folder's dist/
    powershell -c "Get-Process sims4friends -ErrorAction SilentlyContinue | ? { \$_.Path -eq '$(cygpath -w "$EXE")' } | Stop-Process -Force"; sleep 2
}
quit_game() {   # only the game this test started (no_game): closes its window, nothing is saved
    powershell -ExecutionPolicy Bypass -File "$HERE/quit.ps1"
    if tasklist | grep -qi ts4_x64; then echo "The game is still running: quit it by hand"; exit 1; fi
}
I() { powershell -ExecutionPolicy Bypass -File "$HERE/input.ps1" "$@" || exit 1; }
cheat() {   # one line into the game's cheat console
    I combo ctrl+shift+c; sleep 1; I text "$1"; I key enter; sleep 1; I combo ctrl+shift+c; sleep 1
}
# Starts the launcher as host on SLOT and waits until the home lot is loaded. Then the launcher is stopped, so that a
# script can take its place; "host_home keep" leaves it running.
host_home() {
    # The other multiplayer mod goes aside first (by its names only); never start the game with it.
    "$EXE" doctor --fix --yes > /dev/null 2>&1
    if ls "$USER_DIR/Mods" | grep -i "s4mp\|sims4multiplayer" | grep -viq "^S4MP_logs$"; then
        echo "S4MP is still in the Mods folder: stopped"; exit 1
    fi
    local n0; n0=$(count "World ready (zone $HOME_ZONE")
    export SIMS4FRIENDS_CONFIG="$WORK/config.json"
    (python "$HERE/drive.py" "$WORK/launcher.log" "$WORK/cmd" "$EXE" host --name Host --save "$SLOT" --bind 127.0.0.1 \
        --no-discovery -v > /dev/null 2>&1 &)
    sleep 7; echo lock >> "$WORK/cmd"; sleep 2; echo start >> "$WORK/cmd"
    local t=0; until [ "$(count "World ready (zone $HOME_ZONE")" -gt "$n0" ] || [ $t -gt 400 ]; do sleep 3; t=$((t+3)); done
    [ $t -gt 400 ] && { echo "home lot not loaded"; exit 1; }
    sleep 5; [ "$1" = keep ] || stop_launcher
}
shot() { powershell -ExecutionPolicy Bypass -File "$HERE/shot.ps1" "$1" "$WORK" > /dev/null 2>&1; }
# At the start of a test: a running game may be somebody's; do not touch it.
# A host or player with the test channel records by itself into the mod folder: records_note before the game starts,
# records_away after it has quit moves the new files to $WORK.
records_note() { ls "$M" | grep "^sims4friends_record-" > "$WORK/records-before.txt"; }
records_away() {
    for f in $(ls "$M" | grep "^sims4friends_record-" | grep -vxFf "$WORK/records-before.txt"); do mv "$M/$f" "$WORK/"; done
}
no_game() {
    if tasklist | grep -qi ts4_x64; then echo "The Sims 4 is already running: quit it first, then start the test"; exit 1; fi
}
