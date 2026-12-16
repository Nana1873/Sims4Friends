# buy_test.sh: the game as host with two fake players. Anna buys an armchair, moves it and sells it with the
# commands a player's buy mode sends (sims4friends.buy). Expected: "buy mode of Anna: … created, … placed,
# money -160", then "moved", then "money +128, … removed"; buy-1..3.png show it, the money goes down 160 and
# up 128. Ben moves it right after Anna: the host logs two players at one object. The trace (sims4friends.trace on in the console) shows the game's own buy mode calls as "Trace: …".
. "$(dirname "$0")/common.sh"
stop_tools; no_game; host_home
rm -f "$WORK/fh.log"; (python -B "$HERE/fakehost.py" "$M/sims4friends.json" "$WORK/fh.log" "$WORK/fcmd" > "$WORK/fh.err" 2>&1 &)
t=0; until [ "$(grep -c "control.*assign" "$WORK/fh.log" 2>/dev/null)" -ge 2 ] 2>/dev/null || [ $t -gt 90 ]; do sleep 1; t=$((t+1)); done
echo "players there: $(grep -c "control.*assign" "$WORK/fh.log" 2>/dev/null)"
n0=$(wc -l < "$L"); ID=37180694367043999; Z=$HOME_ZONE; TURN="0.0,-0.382683,0.0,0.92388"
buy() { echo "1 sims4friends.buy $1" >> "$WORK/fcmd"; sleep 4; shot "$2"; }
echo "watch $ID" >> "$WORK/fcmd"; echo "cap $(cygpath -m "$WORK")/buy-host-answer.bin" >> "$WORK/fcmd"; sleep 1
buy "[[\"create\",$ID,443087,0,1,0],[\"place\",$ID,[$Z,0,1],[490.6877,150.2508,475.2135,$TURN],0,[0,0],0],[\"funds\",-160,5]]" buy-1
buy "[[\"move\",$ID,[$Z,0,1],[491.0413,150.2508,479.1026,$TURN],0,[0,0],0]]" buy-2
echo "2 sims4friends.buy [[\"move\",$ID,[$Z,0,1],[490.6877,150.2508,475.2135,$TURN],0,[0,0],0]]" >> "$WORK/fcmd"; sleep 4
buy "[[\"store\",$ID,\"\"]]" buy-stored
buy "[[\"create\",$ID,443087,0,1,0],[\"place\",$ID,[$Z,0,1],[490.6877,150.2508,475.2135,$TURN],0,[0,0],0],[\"take\",$ID]]" buy-taken
buy "[[\"funds\",128,6],[\"destroy\",$ID]]" buy-3
echo "cap off" >> "$WORK/fcmd"
echo "1 sims4friends.buy [[\"create\",37180694367044111,443087,0,1,0],[\"funds\",-99999999,5]]" >> "$WORK/fcmd"; sleep 4
echo "--- expected: created (owner)/placed/money -160, moved, money +128/removed, too expensive: nothing created at all"
new=$(tail -n +$((n0+1)) "$L"); echo "$new" | grep -a "buy mode of\|WARN\|ERR" | cut -c1-200
ok=1
echo "$new" | grep -aq "buy mode of Anna: $ID created (owner .*placed, money -160" || { echo "MISSING: purchase"; ok=0; }
echo "$new" | grep -aq "buy mode of Anna: $ID moved" || { echo "MISSING: move"; ok=0; }
echo "$new" | grep -aq "Anna and Ben touched object $ID shortly after each other" || { echo "MISSING: two at one object"; ok=0; }
echo "$new" | grep -aq "buy mode of Anna: $ID into the household inventory" || { echo "MISSING: put away"; ok=0; }
echo "$new" | grep -aq "buy mode of Anna: $ID created .*$ID out of the household inventory" || { echo "MISSING: taken out"; ok=0; }
echo "$new" | grep -aq "buy mode of Anna: money +128, $ID removed" || { echo "MISSING: sale"; ok=0; }
echo "$new" | grep -aq "buy mode of Anna stopped: Not enough money" || { echo "MISSING: refusal"; ok=0; }
grep -aq "'result': 'refused: Not enough money" "$WORK/fh.log" || { echo "MISSING: answer to Anna"; ok=0; }
echo "$new" | grep -aq "37180694367044111 created" && { echo "WRONG: the armchair that is too expensive was created"; ok=0; }
[ $ok = 1 ] && echo "buy mode at the host: all there" || exit 1
