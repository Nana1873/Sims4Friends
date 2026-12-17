# quit_test.sh: the game as host with two fake players in a locked lobby. A window goes to Anna. Anna is out of the world
# for a while and then ready (unready, ready; with the real launcher only while her game is still loading, the main menu
# in the middle of the round makes everybody load anew): the window waits for her and is shown to her again. Then Anna leaves the session
# (its launcher is gone): the host player gets the window at once and nobody is waited for. Then the counter-check:
# Anna is in the session again but not in the world yet, so the host waits, until she is there.
# Exit code 1 if something is missing.
. "$(dirname "$0")/common.sh"
stop_tools; no_game; host_home
rm -f "$WORK/fh.log"; (python -B "$HERE/fakehost.py" "$M/sims4friends.json" "$WORK/fh.log" "$WORK/fcmd" > "$WORK/fh.err" 2>&1 &)
t=0; until [ "$(grep -c "control.*assign" "$WORK/fh.log" 2>/dev/null)" -ge 2 ] 2>/dev/null || [ $t -gt 90 ]; do sleep 1; t=$((t+1)); done
I() { powershell -ExecutionPolicy Bypass -File "$HERE/input.ps1" "$@" || exit 1; }
sleep 5; echo "session 1 - 1,2" >> "$WORK/fcmd"; sleep 3
n0=$(wc -l < "$L")
I combo ctrl+shift+c; sleep 1; I text "sims4friends.window Anna"; I key enter; sleep 2; I combo ctrl+shift+c; sleep 4
shot quit-1
echo "unready 1" >> "$WORK/fcmd"; sleep 4; n2=$(wc -l < "$L"); echo "ready 1" >> "$WORK/fcmd"; sleep 6
away=$(tail -n +$((n0+1)) "$L" | head -n $((n2-n0)))
echo "session 1 - 2" >> "$WORK/fcmd"; sleep 6; shot quit-2
n1=$(wc -l < "$L")
echo "session 1 1 1,2" >> "$WORK/fcmd"; sleep 6; shot quit-3
echo "session 1 - 1,2" >> "$WORK/fcmd"; sleep 6
I click 1277 755; sleep 2      # OK in the test window, else it holds up quitting the game
echo "--- expected: window to Anna; away: it waits, back: again to Anna; Anna gone, window taken over, no waiting; Anna expected again: waiting, then lifted"
new=$(tail -n +$((n0+1)) "$L"); left=$(tail -n +$((n0+1)) "$L" | head -n $((n1-n0)))
echo "$new" | grep -a "window\|ready\|left the world\|is gone\|is new\|waiting for\|waited for\|WARN\|ERR" | cut -c1-200
ok=1
echo "$new" | grep -aq "Host: window (.*) -> .*Anna" || { echo "MISSING: window to Anna"; ok=0; }
echo "$away" | grep -aq "Host: window no. .* waits for Anna" || { echo "MISSING: window waits for Anna"; ok=0; }
echo "$away" | grep -aq "taken over" && { echo "WRONG: window taken over while Anna was only away"; ok=0; }
echo "$new" | grep -aq "Host: window no. .* again to Anna" || { echo "MISSING: window again to Anna"; ok=0; }
echo "$left" | grep -aq "Host: player Anna (1) is gone" || { echo "MISSING: Anna gone"; ok=0; }
echo "$left" | grep -aq "Host: window no. .* taken over" || { echo "MISSING: window taken over"; ok=0; }
echo "$left" | grep -aq "waiting for Anna" && { echo "WRONG: waited for Anna after she left"; ok=0; }
echo "$new" | grep -aq "Game paused: waiting for Anna" || { echo "MISSING: waiting for Anna when expected"; ok=0; }
echo "$new" | grep -aq "Nobody is waited for any more" || { echo "MISSING: pause lifted"; ok=0; }
[ $ok = 1 ] && echo "quitting: all there" || exit 1
