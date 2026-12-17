# stock_test.sh: the game as host with two fake players. Ben puts a sofa into the household inventory (the steps of a
# player's buy mode), then Anna travels along with everybody and reports, when ready at the destination, a household
# inventory that does not know the sofa but has an object 111 that is not there. Expected: the host sends her the
# difference ("stock": the sofa in, 111 out). Exit code 1 if something is missing.
. "$(dirname "$0")/common.sh"
stop_tools; no_game; host_home
rm -f "$WORK/fh.log"; (python -B "$HERE/fakehost.py" "$M/sims4friends.json" "$WORK/fh.log" "$WORK/fcmd" > "$WORK/fh.err" 2>&1 &)
t=0; until [ "$(grep -c "control.*assign" "$WORK/fh.log" 2>/dev/null)" -ge 2 ] 2>/dev/null || [ $t -gt 90 ]; do sleep 1; t=$((t+1)); done
ID=37180694367043999; Z=$HOME_ZONE; AT=${BUY_AT:-490.6877,150.2508,475.2135}
echo "2 sims4friends.buy [[\"create\",$ID,27756,0,1,0],[\"place\",$ID,[$Z,0,1],[$AT,0.0,-0.382683,0.0,0.92388],0,[0,0],0],[\"funds\",-180,5]]" >> "$WORK/fcmd"; sleep 4
echo "2 sims4friends.buy [[\"store\",$ID,\"\"]]" >> "$WORK/fcmd"; sleep 4
echo "stockids 1 111" >> "$WORK/fcmd"
n0=$(wc -l < "$L"); n1=$(count "World ready (zone $TARGET_ZONE")
first=${TRAVEL_SIMS%% *}; rest=${TRAVEL_SIMS#* }
echo "1 travel.travel_sims_to_zone $first $TARGET_ZONE $rest" >> "$WORK/fcmd"
t=0; until [ "$(count "World ready (zone $TARGET_ZONE")" -gt "$n1" ] || [ $t -gt 220 ]; do sleep 2; t=$((t+2)); done
sleep 30; shot stock
echo "--- expected: Anna's inventory differs, 1 in, 1 out; the stock message to Anna names the sofa and 111"
new=$(tail -n +$((n0+1)) "$L"); echo "$new" | grep -a "inventory\|travelled along\|WARN\|ERR" | cut -c1-200
grep -a "<- 1 stock" "$WORK/fh.log" | tail -2
ok=1
echo "$new" | grep -aq "Host: household inventory of Anna differs" || { echo "MISSING: difference noticed"; ok=0; }
echo "$new" | grep -aq "Host: household inventory: 1 in, 1 out" || { echo "MISSING: difference sent"; ok=0; }
grep -aq "<- 1 stock in \[$ID\] gone \[111\]" "$WORK/fh.log" || { echo "MISSING: stock to Anna"; ok=0; }
[ $ok = 1 ] && echo "household inventory after travelling: all there" || exit 1
