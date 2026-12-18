# watch_test.sh: the game as host with two fake players that keep a real player's table (fakehost.py tables).
# watch_test.py runs the watch (testchannel.py watch) while Anna buys, moves and sells an armchair and Ben misses the
# move, and then looks back at the armchair in the recording the host started by itself (lookback.py). Exit code 1
# if something is missing. Quits the game at the end, without saving.
. "$(dirname "$0")/common.sh"
stop_tools; no_game; records_note; host_home; n0=$(wc -l < "$L")
rm -f "$WORK/fh.log"; (python -B "$HERE/fakehost.py" "$M/sims4friends.json" "$WORK/fh.log" "$WORK/fcmd" tables > "$WORK/fh.err" 2>&1 &)
t=0; until [ "$(grep -c "control.*assign" "$WORK/fh.log" 2>/dev/null)" -ge 2 ] 2>/dev/null || [ $t -gt 90 ]; do sleep 1; t=$((t+1)); done
python -B "$HERE/watch_test.py" "$M/sims4friends.json" "$WORK/fcmd" "$M" "$L" "$WORK/watch.log" "$HOME_ZONE" \
    "${BUY_AT:-490.6877,150.2508,475.2135}" "${BUY_TO:-491.0413,150.2508,479.1026}"; code=$?
echo "--- the mod's log: slow ticks, warnings and errors since the players came"
tail -n +$((n0+1)) "$L" | grep -a "WARN\|ERR\|Recording" | tail -12 | cut -c1-220
# The game goes first: a question still open for a player would be taken over by the host and stop its clock.
shot watch; quit_game; stop_tools; records_away; exit $code
