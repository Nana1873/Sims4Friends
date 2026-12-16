//! `sims4friends discover`: look for hosts in the local network and in tunnels.

use crate::ui::say;
use sims4friends_lang::t;
use sims4friends_net::discovery::{self, Found};
use std::time::Duration;

pub fn probe(timeout: Duration) -> Vec<Found> {
    let mut found = discovery::probe(timeout);
    found.sort_by_key(|f| f.addr);
    found.dedup_by_key(|f| f.addr);
    found
}

pub fn describe(f: &Found) -> String {
    t!(
        "{name} – {address} (game version {version}, {players} players)",
        name = &f.announce.name,
        address = f.addr,
        version = if f.announce.game_version.is_empty() { t!("unknown") } else { f.announce.game_version.clone() },
        players = f.announce.players
    )
}

pub fn command() -> i32 {
    say(t!("Looking for Sims4Friends hosts in the LAN and in the tunnel …"));
    let found = probe(Duration::from_secs(2));
    if found.is_empty() {
        say(t!("No host found."));
        say(t!("Joining directly still works: sims4friends join <IP of the host>"));
        return 1;
    }
    for f in &found {
        say(format!("  {}", describe(f)));
    }
    say(t!("Join with: sims4friends join <address>"));
    0
}
