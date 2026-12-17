# host_test.sh: the game as host with two fake players (fakehost.py). Player 1 travels to TARGET_ZONE with all
# TRAVEL_SIMS. Checks: the host keeps its sim, sends the copy to player 1, waits for both, also after their "ready"
# until their launchers report that the loading screens are gone. The stream to player 1 is kept in
# $WORK/copy.bin (input of player_test.sh), the host's view in $WORK/host.png.
. "$(dirname "$0")/common.sh"
stop_tools; no_game; host_home
# The round changes PLAYER_SIM (the player's own game does not know that): nothing in the pockets, another mood (a buff of
# the base game), the aspiration one step on. The player has to show the same after the travel.
sleep 5; cheat "testingcheats true"; cheat "inventory.purge $PLAYER_SIM"; cheat "sims.add_buff 232134 $PLAYER_SIM"
cheat "aspirations.complete_current_milestone $PLAYER_SIM"
rm -f "$WORK/fh.log"; (python -B "$HERE/fakehost.py" "$M/sims4friends.json" "$WORK/fh.log" "$WORK/fcmd" > "$WORK/fh.err" 2>&1 &)
t=0; until [ "$(grep -c "control.*assign" "$WORK/fh.log" 2>/dev/null)" -ge 2 ] 2>/dev/null || [ $t -gt 90 ]; do sleep 1; t=$((t+1)); done
n1=$(count "World ready (zone $TARGET_ZONE"); n2=$(count "travelled along, arrived"); n3=$(count "travels along")
n0=$(count "waited for any more")
first=${TRAVEL_SIMS%% *}; rest=${TRAVEL_SIMS#* }
echo "cap $(cygpath -m "$WORK")/copy.bin" >> "$WORK/fcmd"; sleep 1
echo "1 travel.travel_sims_to_zone $first $TARGET_ZONE $rest" >> "$WORK/fcmd"
t=0; until [ "$(count "travels along")" -gt "$n3" ] || [ $t -gt 60 ]; do sleep 1; t=$((t+1)); done
echo "session 1 1,2 1,2" >> "$WORK/fcmd"      # what the launcher tells as soon as the players leave their worlds
t=0; until [ "$(count "World ready (zone $TARGET_ZONE")" -gt "$n1" ] || [ $t -gt 220 ]; do sleep 2; t=$((t+2)); done
t=0; until [ "$(count "travelled along, arrived")" -ge $((n2+2)) ] || [ $t -gt 60 ]; do sleep 1; t=$((t+1)); done
sleep 5; shot host; n4=$(count "waited for any more"); echo "session 1 2 1,2" >> "$WORK/fcmd"; sleep 3; n5=$(count "waited for any more")
echo "session 1 - 1,2" >> "$WORK/fcmd"; sleep 5; n6=$(count "waited for any more"); echo "cap off" >> "$WORK/fcmd"; sleep 2
echo "--- expected: 'own Sim after the travel again', 'world sent to Anna', 'Nobody is waited for any more'"
grep -a "own Sim after the travel\|world sent to \|travel.* along\|waited for any more\|WARN\|ERR" "$L" | tail -8 | cut -c1-220
[ "$n4 $n5 $n6" = "$n0 $n0 $((n0+1))" ] || { echo "WRONG: the pause did not last until both loading screens were gone"; exit 1; }
echo "--- what the copy holds for the panels of each Sim"
python -B "$HERE/check_copy.py" "$WORK/copy.bin" "$L"
