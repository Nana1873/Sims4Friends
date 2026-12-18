# compare_test.sh: the game as host with two fake players that keep a real player's table (fakehost.py tables).
# compare_test.py asks the host to compare (testchannel.py): same after ready and after a purchase, the right
# difference when Ben misses a move and a sale or does not answer, and no false alarm while the round idles.
# Exit code 1 if something differs. IDLE=<seconds> sets how long it idles. Quits the game at the end, without saving.
. "$(dirname "$0")/common.sh"
stop_tools; no_game; records_note; host_home
rm -f "$WORK/fh.log"; (python -B "$HERE/fakehost.py" "$M/sims4friends.json" "$WORK/fh.log" "$WORK/fcmd" tables > "$WORK/fh.err" 2>&1 &)
t=0; until [ "$(grep -c "control.*assign" "$WORK/fh.log" 2>/dev/null)" -ge 2 ] 2>/dev/null || [ $t -gt 90 ]; do sleep 1; t=$((t+1)); done
echo "cap $(cygpath -m "$WORK")/compare-cap.bin" >> "$WORK/fcmd"   # what Anna gets, for looking up a difference
python -B "$HERE/compare_test.py" "$M/sims4friends.json" "$WORK/fcmd" "$WORK/fh.log" "$HOME_ZONE" \
    "${BUY_AT:-490.6877,150.2508,475.2135}" "${BUY_TO:-491.0413,150.2508,479.1026}" ${IDLE:-150}; code=$?
# The game goes first: a question still open for a player would be taken over by the host and stop its clock.
shot compare; quit_game; stop_tools; records_away; exit $code
