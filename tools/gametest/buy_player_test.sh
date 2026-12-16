# buy_player_test.sh: the game as player, the host is replayed from $WORK/buy.bin (buy_test.sh with
# sims4friends.record on: the host buys an armchair and moves it). Checks that the armchair appears at the player.
# buy_answer.py answers the player's own purchase with the host's create under the player's object id.
# Then it buys an armchair with the eyedropper, moves it and sells another one (screen positions for the test
# copy of the save at 2560x1440), and checks what the player sent the host. Exit code 1 if something is missing.
. "$(dirname "$0")/common.sh"
stop_tools; no_game; host_home
rm -f "$WORK/km.log"; n0=$(wc -l < "$L")
(python -B "$HERE/buy_answer.py" "$M/sims4friends.json" "$WORK/buy.bin" "$WORK/km.log" > "$WORK/km.err" 2>&1 &)
t=0; until grep -q "completely" "$WORK/km.log" 2>/dev/null || [ $t -gt 200 ]; do sleep 2; t=$((t+2)); done
sleep 3; shot buy-player
echo "--- expected: the second armchair stands at the player (buy-player.png), no WARN/ERR"
grep -a "connected\|ready\|completely" "$WORK/km.log" | cut -c1-160
tail -n +$((n0+1)) "$L" | grep -a "WARN\|ERR" | tail -5 | cut -c1-220

I() { powershell -ExecutionPolicy Bypass -File "$HERE/input.ps1" "$@" || exit 1; }
ARMCHAIR=$(grep -a "recorded armchair" "$WORK/km.err" | grep -o "[0-9]*$")
n1=$(wc -l < "$L")
I combo ctrl+shift+c; sleep 1; I text "sims4friends.trace on"; I key enter; sleep 2; I combo ctrl+shift+c; sleep 1
I move 1280 700; I key f2; sleep 6
# the armchair only the host bought: move it, then sell it
I move 1050 1195; sleep 1; I click 1050 1195; sleep 2; I move 900 1100; sleep 1; I click 900 1100; sleep 3; shot buy-host-moved
I move 900 1100; sleep 1; I click 900 1100; sleep 2; I key delete; sleep 3; shot buy-host-sold
I move 1224 1036; I key e; sleep 1; I click 1224 1036; sleep 2; I move 860 1140; sleep 1; I click 860 1140; sleep 4
I key esc; sleep 2; shot buy-bought
I click 1196 1160; sleep 2; I move 1000 1160; sleep 1; I click 1000 1160; sleep 3; shot buy-moved
# a second armchair where the first stood: the host refuses it, it goes again
I move 1224 1036; I key e; sleep 1; I click 1224 1036; sleep 2; I move 860 1140; sleep 1; I click 860 1140; sleep 4
I key esc; sleep 3; shot buy-refused
I click 1230 1040; sleep 2; I key delete; sleep 3; shot buy-sold
I key f1; sleep 2
echo "--- expected: create/place/funds -160, then move, then funds/destroy; the host answers the purchase"
new=$(tail -n +$((n1+1)) "$L")
echo "$new" | grep -a "buy mode\|Notice\|WARN\|ERR" | grep -v "Trace" | cut -c1-200
grep -a "answer:" "$WORK/km.log" | tail -1 | cut -c1-160
ok=1
echo "$new" | grep -aq "buy mode to the host: create .*place .*funds -" || { echo "MISSING: purchase"; ok=0; }
echo "$new" | grep -aq "buy mode refused by the host (refused: Not enough money (test)), removed here: \[[0-9]" || { echo "MISSING: refusal, copy removed"; ok=0; }
echo "$new" | grep -aq "Notice: That does not work: Not enough money" || { echo "MISSING: hint"; ok=0; }
echo "$new" | grep -aq "objects of the host ready for the buy mode" || { echo "MISSING: copy of the host's armchair"; ok=0; }
echo "$new" | grep -aq "buy mode to the host: move $ARMCHAIR" || { echo "MISSING: host's armchair moved"; ok=0; }
echo "$new" | grep -aq "buy mode to the host: funds [0-9]*, destroy $ARMCHAIR" || { echo "MISSING: host's armchair sold"; ok=0; }
echo "$new" | grep -aq "buy mode to the host: move " || { echo "MISSING: move"; ok=0; }
echo "$new" | grep -aq "buy mode to the host: funds [0-9]*, destroy " || { echo "MISSING: sale"; ok=0; }
[ $ok = 1 ] && echo "buy mode of the player: all there" || exit 1
