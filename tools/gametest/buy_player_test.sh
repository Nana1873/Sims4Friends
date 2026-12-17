# buy_player_test.sh: the game as player, the host is replayed from $WORK/buy.bin (buy_test.sh with
# sims4friends.record on: the host buys an armchair and moves it). Checks that the armchair appears at the player.
# buy_answer.py answers the player's own purchase with the host's create under the player's object id.
# Then it moves and sells the host's sofa, buys one with the eyedropper, moves it, has a second one refused and
# sells its own (screen positions for the test copy of the save at 2560x1440, base game, Oasis Springs), and
# checks what the player sent the host. Exit code 1 if something is missing.
. "$(dirname "$0")/common.sh"
stop_tools; no_game; host_home
rm -f "$WORK/km.log"; n0=$(wc -l < "$L")
(python -B "$HERE/buy_answer.py" "$M/sims4friends.json" "$WORK/buy.bin" "$WORK/km.log" "$BUY_ARMCHAIR" > "$WORK/km.err" 2>&1 &)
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
for i in 1 2 3 4; do I key x; sleep 1; done; sleep 2   # zoomed out: the host's sofa on the terrace is in the picture
# the sofa only the host bought: move it to the right end of the terrace
I move 1453 140; sleep 1; I click 1453 140; sleep 2; I move 1933 267; sleep 1; I click 1933 267; sleep 3; shot buy-host-moved
# buy one like it with the eyedropper, in front of the house
I move 1933 300; I key e; sleep 1; I click 1933 300; sleep 2; I move 400 440; sleep 1; I move 420 450; sleep 1
I click 420 450; sleep 4; shot buy-bought
I move 380 367; sleep 1; I click 380 367; sleep 2; I move 380 420; sleep 1; I move 380 483; sleep 1; I click 380 483
sleep 3; shot buy-moved
# a second one where the host's sofa stood: the host refuses it, it goes again (also from the screen)
I move 1933 300; I key e; sleep 1; I click 1933 300; sleep 2; I move 1480 170; sleep 1; I move 1506 183; sleep 1
I click 1506 183; sleep 5; I click 1280 1150; sleep 2; shot buy-refused
# sell the host's sofa, then the own one
I move 1933 300; sleep 1; I click 1933 300; sleep 2; I key delete; sleep 3; shot buy-host-sold
I move 387 470; sleep 1; I click 387 470; sleep 2; I key delete; sleep 3; shot buy-sold
I key f1; sleep 2
echo "--- expected: create/place/funds -160, then move, then funds/destroy; the host answers the purchase"
new=$(tail -n +$((n1+1)) "$L")
echo "$new" | grep -a "buy mode\|Notice\|WARN\|ERR" | grep -v "Trace" | cut -c1-200
grep -a "answer:" "$WORK/km.log" | tail -1 | cut -c1-160
ok=1
echo "$new" | grep -aq "buy mode to the host: create .*place .*funds -" || { echo "MISSING: purchase"; ok=0; }
echo "$new" | grep -aq "buy mode refused by the host (refused: Not enough money (test)), removed here: \[[0-9]" || { echo "MISSING: refusal, copy removed"; ok=0; }
echo "$new" | grep -aq "Notice: That does not work: Not enough money" || { echo "MISSING: hint"; ok=0; }
# told when the player became ready, so before the buy mode
tail -n +$((n0+1)) "$L" | grep -aq "objects of the host ready for the buy mode" || { echo "MISSING: copy of the host's armchair"; ok=0; }
echo "$new" | grep -aq "buy mode to the host: move $ARMCHAIR" || { echo "MISSING: host's armchair moved"; ok=0; }
echo "$new" | grep -aq "buy mode to the host: funds [0-9]*, destroy $ARMCHAIR" || { echo "MISSING: host's armchair sold"; ok=0; }
echo "$new" | grep -aq "buy mode to the host: move " || { echo "MISSING: move"; ok=0; }
echo "$new" | grep -aq "buy mode to the host: funds [0-9]*, destroy " || { echo "MISSING: sale"; ok=0; }
[ $ok = 1 ] && echo "buy mode of the player: all there" || exit 1
