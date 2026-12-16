# player_test.sh: the game as player, the host is replayed (rcopy.py from RECORD) and travels to TARGET_ZONE;
# on the early "ready" it sends the copy from $WORK/copy.bin (host_test.sh). Pictures twice a second in
# $WORK/player/, the end in $WORK/player.png. Environment: DELAY=s (host arrives later), NOCOPY=1 (never),
# ONLYDEL=1 (deletes only: the lot must be empty).
. "$(dirname "$0")/common.sh"
stop_tools; no_game; host_home
rm -f "$WORK/rc.log" "$WORK/travel_go"
(python -B "$HERE/rcopy.py" "$M/sims4friends.json" "$RECORD" "$RECORD_CUT" 8 "$WORK/rc.log" "$WORK/copy.bin" "$WORK/travel_go" \
    > "$WORK/rc.err" 2>&1 &)
t=0; until grep -q "completely" "$WORK/rc.log" 2>/dev/null || [ $t -gt 90 ]; do sleep 1; t=$((t+1)); done; sleep 3
n1=$(count "World ready (zone $TARGET_ZONE"); rm -rf "$WORK/player"
(python -B "$HERE/rec.py" "$WORK/player" 250 > /dev/null 2>&1 &); sleep 1
echo -n "$TARGET_ZONE:${TRAVEL_SIMS// /,}" > "$WORK/travel_go"
t=0; until [ "$(count "World ready (zone $TARGET_ZONE")" -gt "$n1" ] || [ $t -gt 220 ]; do sleep 2; t=$((t+2)); done
sleep 8; touch "$WORK/player/stop"; shot player
echo "--- expected: 'loading screen waits', 'host's world played in', 'World ready', no WARN/ERR"
grep -a "copy\|host arrives" "$WORK/rc.log" | cut -c1-200
grep -a "loading screen\|played in\|World ready (\|shown\|WARN\|ERR" "$L" | tail -8 | cut -c1-220
