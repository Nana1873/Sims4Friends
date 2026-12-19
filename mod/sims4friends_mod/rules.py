"""Which command runs where. Pure functions, one table per side.

Command names are the first alias the game registered (GAME_API 4.1).
"""

LOCAL = "local"        # client: run in the local game only
FORWARD = "forward"    # client: send to the host, do not run locally
DROP = "drop"          # refuse
RUN = "run"            # host: execute for the remote player
SET_ACTIVE = "set_active"   # host: remote player wants another sim
SET_NEXT = "set_next"

# Client side: purely local presentation / the mod's own commands.
CLIENT_LOCAL_PREFIXES = ("sims4friends.", "camera.", "tutorial.", "profanity_filter.", "user_account_data.")
# sims.send_gameplay_options_to_client only reads: the answer
# (MSG_GAMEPLAY_OPTIONS) belongs to the instance that asked.
# update.camera.information: where this player is looking. Run on the host it
# would replace the host player's own camera.
CLIENT_LOCAL_NAMES = ("clock.restore_saved_clock_speed", "sims.send_gameplay_options_to_client",
                      "update.camera.information")
# Not possible for a client in v1: native state that never passes omega.send
# (build/buy, CAS), saving, game options, zone management.
BLOCKED_PREFIXES = ("persistence.", "bb.", "build_buy.", "cas.", "misc_options.", "zone.", "qa.",
                    "festival_notification_options.")
# Entries into Create-a-Sim that do not start with "cas." (every Live command
# of server_commands/cas_commands.pyc plus custom_schedule.exit_to_cas).
# VERIFIED (name index of the game's bytecode): these functions call
# sims4.commands.client_cheat with a "sims.exit2cas..." command line, a native
# call that bypasses omega.send. ASSUMED: run on the host for a remote player
# it would throw the HOST player into CAS (the connection is the host's client).
CAS_NAMES = (
    "sims.modify_in_cas", "sims.modify_outfit_in_cas", "sims.modify_in_cas_with_householdId",
    "sims.modify_career_outfit_in_cas", "sims.modify_small_business_outfit_in_cas",
    "sims.modify_disguise_in_cas", "sims.modify_gender_in_cas", "sims.modify_preferences_in_cas",
    "sims.modify_sim_customization_options_in_cas", "sims.modify_tattoos",
    "custom_schedule.exit_to_cas",
)
# Game options outside of "misc_options.": Live commands that switch a
# setting of a whole service (what the options panel changes), as opposed to
# something a sim does. They are the host's decision. The cheat switch too.
OPTION_NAMES = (
    "burglar.set_burglar_enabled", "autonomy.set_autonomy_infants_caregiver_disabled",
    "autonomy.set_autonomy_for_active_sim_option", "autonomy.household",
    "sims.set_age_speed_option", "sims.set_aging_enabled_option",
    "animals.set_creature_aging_enabled", "body_type_level.set_acne_enabled",
    "careers.set_career_lay_off_enabled", "careers.set_noble_career_auto_promotion_enabled",
    "civic_policy.set_npc_voting_enabled", "dust.set_dust_enabled",
    "dynasty.set_dynasty_prestige_decay_enabled", "eco_footprint.set_eco_footprint_enabled",
    "fame.set_start_all_sims_opted_out_of_fame",
    "lifestyles.set_lifestyles_effects_enabled", "luck.set_luck_enabled",
    "lunar_cycle.set_cycle_length", "lunar_cycle.set_lunar_effects_disabled", "lunar_cycle.set_locked_phase",
    "matchmaking.toggle_gallery_sims_enabled", "matchmaking.toggle_occult_sims_enabled",
    "matchmaking.toggle_gallery_sims_favorites_only_enabled",
    "pivotal_moments.toggle_enable", "pivotal_moments.disable",
    "seasons.set_season_length",
    "sim_secrets.set_blackmail_system_enabled", "sim_secrets.set_scandal_system_enabled",
    "story_progression.set_story_progression_effects_enabled",
    "weather.set_weather_option", "weather.set_temperature_effects_enabled",
    "weather.set_icy_conditions_enabled", "weather.set_thunder_snow_storms_enabled",
    "whims.set_whims_enabled",
    "testingcheats", "AutomationTestingCheats",
)
BLOCKED_NAMES = frozenset(("clock.build_buy_pause_unpause",) + CAS_NAMES + OPTION_NAMES)

# Pause handles the UI uses for its windows (clock_commands._get_speed_source; "travelMap" seen in the game, 1.130).
MODAL_HANDLES = ("Layout Manager Set Modal Visible", "Dialog Manager Set Dialog Visible", "travelMap")
_CLOCK_HANDLE_ARG = {
    "clock.request_pause": 0, "clock.pause": 0,
    "clock.unrequest_pause": 0, "clock.unpause": 0,
    "clock.toggle_pause_unpause": 0,
    "clock.setspeed": 1,
}


# SEEN IN THE GAME (1.130): sent by the game's own UI right after loading. They
# are refused like the others, but the player did nothing and gets no notice.
# The game also sends clock.build_buy_pause_unpause by itself (seen at the
# players' test on 15.12. without anybody opening build mode).
SILENT_NAMES = frozenset(("zone.trigger_test_event", "clock.build_buy_pause_unpause"))


def enters_cas(name):
    """True for a command that sends whoever owns the game into Create-a-Sim."""
    # The pattern: whatever else leads there after a game patch.
    return name in CAS_NAMES or name.startswith("cas.") or name.endswith("_in_cas") or name.endswith("exit_to_cas")


def _blocked(name):
    return name in BLOCKED_NAMES or name.startswith(BLOCKED_PREFIXES) or enters_cas(name)


def client_verdict(name):
    """What a client does with a command its own UI issued."""
    if name in CLIENT_LOCAL_NAMES or name.startswith(CLIENT_LOCAL_PREFIXES):
        return LOCAL
    if _blocked(name):
        return DROP
    return FORWARD


def is_modal_clock_request(name, args):
    """True for pause requests caused by an open menu/dialog of a player.
    Those must not stop the game for everybody."""
    index = _CLOCK_HANDLE_ARG.get(name)
    if index is None:
        return False
    return len(args) > index and args[index] in MODAL_HANDLES


_PAUSING = ("clock.request_pause", "clock.pause", "clock.toggle_pause_unpause")
_STOPPED_SPEEDS = ("zero", "paused", "0")


def is_modal_pause(name, args):
    """True if a window of the host player asks to stop the game. Taking the
    request back (unpause, unrequest, setspeed to a running speed) is not:
    a pause from before the players came must still go away."""
    if not is_modal_clock_request(name, args):
        return False
    if name == "clock.setspeed":
        return str(args[0]).lower() in _STOPPED_SPEEDS
    return name in _PAUSING


def host_verdict(name, args):
    """What the host does with a command received from a remote player."""
    if _blocked(name) or name.startswith(CLIENT_LOCAL_PREFIXES) or name in CLIENT_LOCAL_NAMES:
        return DROP
    if name == "sims.set_active":
        return SET_ACTIVE
    if name == "sims.set_next":
        return SET_NEXT
    if is_modal_clock_request(name, args):
        return DROP
    return RUN
