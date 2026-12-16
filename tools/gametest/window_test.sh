# window_test.sh: the game as host with two fake players (fakehost.py). The host player opens the Esc menu: the
# world goes on for the players (the stream keeps coming, the clock in window-1.png runs on). Then the same
# without players is not tested here: there the window pauses as always.
. "$(dirname "$0")/common.sh"
stop_tools; no_game; host_home
rm -f "$WORK/fh.log"; (python -B "$HERE/fakehost.py" "$M/sims4friends.json" "$WORK/fh.log" "$WORK/fcmd" > "$WORK/fh.err" 2>&1 &)
t=0; until [ "$(grep -c "control.*assign" "$WORK/fh.log" 2>/dev/null)" -ge 2 ] 2>/dev/null || [ $t -gt 90 ]; do sleep 1; t=$((t+1)); done
key() { powershell -ExecutionPolicy Bypass -File "$HERE/key.ps1" "$@"; }
n=$(count "window of the host skipped")
key 1; sleep 5; shot window-0
key esc; sleep 3; shot window-1; a=$(wc -c < "$WORK/fh.log"); sleep 10; b=$(wc -c < "$WORK/fh.log"); shot window-2
key esc; sleep 2
echo "--- expected: pause skipped; what counts is the clock: earlier in window-1.png than in window-2.png"
echo "pause skipped: $(( $(count "window of the host skipped") - n ))x; data stream in the Esc menu: $((b - a)) bytes in 10 s"
grep -a "window of the host\|own menu\|WARN\|ERR" "$L" | tail -6 | cut -c1-200
