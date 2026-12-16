//! `sims4friends` without arguments: a few questions, then host or join.

use crate::app::{clean_name, default_name, App};
use crate::config::Config;
use crate::hosting::{self, HostArgs};
use crate::joining::{self, JoinArgs};
use crate::ui::{self, say};
use crate::{discover, doctor_cmd};
use anyhow::{anyhow, Result};
use sims4friends_lang::t;
use sims4friends_net::addr::{self, IfaceKind};
use std::time::Duration;

fn ended() -> anyhow::Error {
    anyhow!(t!("Input ended."))
}

fn show_own_addresses() {
    let list: Vec<_> = addr::list_interfaces()
        .into_iter()
        .filter(|i| matches!(i.kind, IfaceKind::Lan | IfaceKind::Tunnel) && i.ip.is_ipv4() && !i.internal)
        .collect();
    if list.is_empty() {
        say(t!("This computer has no LAN or tunnel address right now (network / WireGuard connected?)."));
        return;
    }
    say(t!("Addresses of this computer:"));
    for i in list {
        let kind = if i.kind == IfaceKind::Tunnel { "Tunnel (WireGuard/VPN)" } else { "LAN" };
        say(format!("  {:<16} {kind} – {}", i.ip, i.name));
    }
}

pub fn run(app: &App) -> Result<i32> {
    let mut cfg = Config::load();
    say(t!("Sims4Friends {version} – The Sims 4 together in the LAN or over WireGuard", version = env!("CARGO_PKG_VERSION")));
    say("");
    show_own_addresses();
    say("");
    say(t!("What would you like to do?"));
    say(t!("  [1] Host a game (the others join you)"));
    say(t!("  [2] Join a game"));
    say(t!("  [3] Check and repair the installation"));
    let last = match cfg.mode.as_str() {
        "host" => "1",
        "join" => "2",
        _ => "",
    };
    let choice = loop {
        let a = ui::ask(&t!("Choice (1/2/3)"), Some(last)).ok_or_else(ended)?;
        match a.to_lowercase().as_str() {
            "1" | "h" | "host" | "hosten" => break 1,
            "2" | "b" | "join" | "beitreten" => break 2,
            "3" | "d" | "doctor" => break 3,
            _ => say(t!("Please type 1, 2 or 3.")),
        }
    };
    if choice == 3 {
        let fix = ui::is_yes(&ui::ask(&t!("Fix the problems found right away? (y/n)"), Some(&t!("y"))).ok_or_else(ended)?);
        return Ok(doctor_cmd::command(app, fix, false));
    }

    let default = if cfg.name.is_empty() { default_name() } else { cfg.name.clone() };
    let name = clean_name(&ui::ask(&t!("Your name"), Some(&default)).ok_or_else(ended)?);
    cfg.name = name.clone();

    if choice == 1 {
        cfg.mode = "host".into();
        cfg.save();
        say("");
        return hosting::run(app, HostArgs { name: Some(name), ..HostArgs::default() });
    }

    // Join: offer what answers in the LAN, or take an address.
    let mut found = Vec::new();
    if !app.sandbox() {
        say(t!("Looking for hosts in the LAN and in the tunnel …"));
        found = discover::probe(Duration::from_millis(1500));
        if found.is_empty() {
            say(t!("  No host found."));
        }
        for (n, f) in found.iter().enumerate() {
            say(format!("  [{}] {}", n + 1, discover::describe(f)));
        }
    }
    let target = loop {
        let question = if found.is_empty() { t!("IP address of the host") } else { t!("Choose a number or type the IP address of the host") };
        let a = ui::ask(&question, Some(&cfg.join_addr)).ok_or_else(ended)?;
        if let Some(f) = a.parse::<usize>().ok().and_then(|n| n.checked_sub(1)).and_then(|n| found.get(n)) {
            // Anyone in the LAN can answer the search under any name.
            say(t!(
                "  Chosen: {name} at {address}. The search is not secured. If in doubt, compare the address with the host.",
                name = &f.announce.name,
                address = f.addr.ip()
            ));
            break f.addr.to_string();
        }
        match joining::parse_addr(&a) {
            Ok(_) if !a.is_empty() => break a,
            _ => say(t!("That is not a valid address (example: 192.168.1.20 or 10.8.0.4).")),
        }
    };
    let sync_default = if cfg.sync_mods { t!("y") } else { "n".to_string() };
    let sync_mods =
        ui::is_yes(&ui::ask(&t!("Copy missing mods from the host? (y/n)"), Some(&sync_default)).ok_or_else(ended)?);
    cfg.mode = "join".into();
    cfg.join_addr = target.clone();
    cfg.sync_mods = sync_mods;
    cfg.save();
    say("");
    joining::run(app, JoinArgs { addr: target, name: Some(name), code: None, sync_mods, no_launch: false })
}
