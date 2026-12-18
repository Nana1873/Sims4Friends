# compare_player_test.sh: the game as player with the test channel on; compare_player.py replays the host from
# $WORK/buy.bin (the host buys an armchair and moves it) and asks the player's mod like a host what its client was
# given, every 15 s and at the end. Checks that the player's table starts from its real world and follows what is
# played into its client. Exit code 1 if something differs. Quits the game at the end, without saving.
. "$(dirname "$0")/common.sh"
stop_tools; no_game; records_note; host_home
rm -f "$WORK/cp.log"; n0=$(wc -l < "$L")
(python -B "$HERE/compare_player.py" "$M/sims4friends.json" "$WORK/buy.bin" "$WORK/cp.log" > "$WORK/cp.err" 2>&1 &)
t=0; until grep -q "comparison at the player" "$WORK/cp.log" 2>/dev/null || [ $t -gt 400 ]; do sleep 2; t=$((t+2)); done
sleep 2; shot compare-player
grep -a "recording\|table\|look \|State\|WRONG\|comparison at" "$WORK/cp.log" | cut -c1-400; cat "$WORK/cp.err"
echo "--- the mod's log: warnings and errors since the start"
tail -n +$((n0+1)) "$L" | grep -a "WARN\|ERR\|test channel" | tail -8 | cut -c1-220
quit_game; stop_tools; records_away
echo "--- what the player kept of it (its recording, lookback.py)"
python -B "$HERE/lookback.py" "$(ls -t "$WORK"/sims4friends_record-*.bin | head -1)" | sed -n '1p;$p' | cut -c1-160
grep -q "comparison at the player: all there" "$WORK/cp.log" || exit 1
