# channel_test.sh: the game as host alone, the launcher stays and has the test channel on. channel_buy_test.py buys an
# armchair through it, moves it and sells it, and asks the game after each step (place, money). No clicks, no pictures
# to compare; channel.png is only for a look. Exit code 1 if something differs.
. "$(dirname "$0")/common.sh"
stop_tools; no_game; export SIMS4FRIENDS_TEST_CHANNEL=1; host_home keep
python -B "$HERE/channel_buy_test.py" "$M/sims4friends.json" "$HOME_ZONE" \
    "${BUY_AT:-490.6877,150.2508,475.2135}" "${BUY_TO:-491.0413,150.2508,479.1026}"; code=$?
shot channel; stop_launcher; exit $code
