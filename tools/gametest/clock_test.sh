# clock_test.sh: the game as host alone with the test channel on. Pauses the game with the P key and lets it go on
# again; the test channel has to say each time whether the clock runs ("clock" in the answer). Exit code 1 if not.
# Quits the game at the end, without saving.
. "$(dirname "$0")/common.sh"
stop_tools; no_game; export SIMS4FRIENDS_TEST_CHANNEL=1; host_home keep
clock() { python -B "$HERE/testchannel.py" "$M/sims4friends.json" get compare | grep -o '"clock": [a-z]*'; }
a=$(clock); I move 1280 700; I key p; sleep 3; b=$(clock); shot clock-paused; I key p; sleep 3; c=$(clock)
echo "before: $a | after P: $b | after P again: $c"
quit_game; stop_launcher
[ "$a|$b|$c" = '"clock": true|"clock": false|"clock": true' ] || { echo "WRONG: expected true, false, true"; exit 1; }
echo "the clock is read right"
