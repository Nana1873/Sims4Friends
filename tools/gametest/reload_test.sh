# reload_test.sh: the game as host alone. The host player quits the game in the middle of the round: the launcher
# notices it, reads the save in again and ends the round; the next `start` starts the game once more over Steam
# (same launcher process) and the household loads by itself. Nothing is saved.
. "$(dirname "$0")/common.sh"
stop_tools; no_game
"$EXE" doctor --fix --yes > /dev/null 2>&1
if ls "$USER_DIR/Mods" | grep -i "s4mp\|sims4multiplayer" | grep -viq "^S4MP_logs$"; then echo "S4MP is still in the Mods folder: stopped"; exit 1; fi
D="$WORK/launcher.log"; export SIMS4FRIENDS_CONFIG="$WORK/config.json"
lines() { local c; c=$(grep -ac "$1" "$D" 2>/dev/null); echo "${c:-0}"; }
wait_for() {   # text, count, seconds
    local t=0; until [ "$(lines "$1")" -ge "$2" ] || [ $t -gt "$3" ]; do sleep 3; t=$((t+3)); done
    [ $t -gt "$3" ] && { echo "not seen: $1"; tail -20 "$D" | cut -c1-200; exit 1; }
}
n0=$(count "World ready (zone $HOME_ZONE")
(python "$HERE/drive.py" "$D" "$WORK/cmd" "$EXE" host --name Host --save "$SLOT" --bind 127.0.0.1 --no-discovery -v \
    > /dev/null 2>&1 &)
sleep 7; echo lock >> "$WORK/cmd"; sleep 2; echo start >> "$WORK/cmd"
t=0; until [ "$(count "World ready (zone $HOME_ZONE")" -gt "$n0" ] || [ $t -gt 400 ]; do sleep 3; t=$((t+3)); done
sleep 8; shot reload-1
powershell -ExecutionPolicy Bypass -File "$HERE/quit.ps1"
wait_for "The host left the round. Loading anew" 1 120
wait_for "The game is closed for everybody and the newest save is handed out" 1 120
n1=$(count "World ready (zone $HOME_ZONE")
echo start >> "$WORK/cmd"
wait_for "Start! All players get the start signal now." 2 30
t=0; until [ "$(count "World ready (zone $HOME_ZONE")" -gt "$n1" ] || [ $t -gt 400 ]; do sleep 3; t=$((t+3)); done
sleep 8; shot reload-2
echo "--- expected: “World ready” twice, in between “left the round. Loading anew” and the end of the round"
grep -a "left the round\|Loading anew\|closed for everybody\|Start!\|started through Steam\|loading\|!" "$D" | cut -c1-200
echo "World ready: $(( $(count "World ready (zone $HOME_ZONE") - n0 ))x"
quit_game; taskkill //F //IM sims4friends.exe > /dev/null 2>&1
