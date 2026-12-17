# menu_test.sh: the game as host alone, through the real launcher. First a travel with all TRAVEL_SIMS (typed in the
# cheat console): out of the world for a moment, no reload. Then back to the main menu without saving: that is the end
# of the round's world, the launcher asks everybody to load anew. Quitting the game from the main menu then ends the
# round. Clicks for 2560x1440 in German. Nothing is saved. Exit code 1 if something is missing.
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
I() { powershell -ExecutionPolicy Bypass -File "$HERE/input.ps1" "$@" || exit 1; }
n0=$(count "World ready (zone $HOME_ZONE")
(python "$HERE/drive.py" "$D" "$WORK/cmd" "$EXE" host --name Host --save "$SLOT" --bind 127.0.0.1 --no-discovery -v \
    > /dev/null 2>&1 &)
sleep 7; echo lock >> "$WORK/cmd"; sleep 2; echo start >> "$WORK/cmd"
t=0; until [ "$(count "World ready (zone $HOME_ZONE")" -gt "$n0" ] || [ $t -gt 400 ]; do sleep 3; t=$((t+3)); done
sleep 8
n1=$(count "World ready (zone $TARGET_ZONE")
first=${TRAVEL_SIMS%% *}; rest=${TRAVEL_SIMS#* }
I combo ctrl+shift+c; sleep 1; I text "travel.travel_sims_to_zone $first $TARGET_ZONE $rest"; I key enter; sleep 1
t=0; until [ "$(count "World ready (zone $TARGET_ZONE")" -gt "$n1" ] || [ $t -gt 220 ]; do sleep 3; t=$((t+3)); done
[ $t -gt 220 ] && { echo "travel did not arrive"; exit 1; }
sleep 15; shot menu-1
travel_reload=$(lines "left the round")
I click 2539 16; sleep 3; I click 1280 943; sleep 3; shot menu-2; I click 1277 775    # menu, back to the main menu, without saving
wait_for "The host left the round. Loading anew" 1 120
sleep 20; shot menu-3
I click 2472 46; sleep 3; I click 1280 992; sleep 3; I click 1424 775            # quit from the main menu
wait_for "The game is closed for everybody and the newest save is handed out" 1 120
echo "--- expected: the travel arrives without a reload; the main menu: “left the round”, then the end of the round"
grep -a "left the round\|Loading anew\|closed for everybody\|Start!\|!" "$D" | cut -c1-200
quit_game; taskkill //F //IM sims4friends.exe > /dev/null 2>&1
[ "$travel_reload" = 0 ] || { echo "WRONG: the travel made everybody load anew"; exit 1; }
echo "main menu mid-round: all there"
