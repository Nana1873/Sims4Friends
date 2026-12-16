//! Running the diagnostics and applying fixes according to a policy.

use crate::app::App;
use crate::ui::{self, say};
use sims4friends_lang::t;
use sims4friends_doctor::{apply, diagnose, Ctx, Finding, Fix, Severity};

/// How the result of a successfully applied fix is introduced. Only fixes
/// whose effect is certain are called "fixed"; asking the store or Windows
/// for something is just that, and the finding stays open until a later
/// check no longer sees it.
fn outcome_label(fix: &Fix, elevation_allowed: bool) -> String {
    match fix {
        Fix::AddFirewallRule { .. } if !elevation_allowed => t!("Needed by hand"),
        Fix::AddFirewallRule { .. } => t!("Requested (not confirmed yet)"),
        _ if fix.only_requests() => t!("Started (not done yet)"),
        _ => t!("Fixed"),
    }
}

/// `Options.ini` belongs to the running game: it writes the file again when
/// it exits, so a change made now would be lost (and leave one more backup
/// file behind on every launcher start).
pub fn must_wait_for_game_exit(fix: &Fix, game_running: bool) -> bool {
    game_running && matches!(fix, Fix::SetOption { .. })
}

/// Which fixes may be applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// Only report.
    Report,
    /// Apply trivially safe fixes; ask for the others (skipped without a terminal).
    Safe,
    /// Apply everything without asking (`--yes`). Still never elevates.
    All,
}

/// How much is printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    /// Everything (the `doctor` command).
    Full,
    /// Only warnings, blockers and what was done (host / join flows).
    Brief,
}

/// Fixes that only create or adjust Sims4Friends's own things or flip the two mod
/// switches (with a backup). Everything else changes more and is asked for.
pub fn is_trivially_safe(fix: &Fix) -> bool {
    matches!(
        fix,
        Fix::SetOption { .. } | Fix::CreateModsFolder | Fix::CreateResourceCfg | Fix::InstallMod | Fix::RemoveLeftovers { .. }
    )
}

fn label(sev: Severity) -> String {
    match sev {
        Severity::Blocker => t!("PROBLEM"),
        Severity::Warn => t!("WARNING"),
        Severity::Info => t!("NOTE"),
    }
}

fn shown(f: &Finding, detail: Detail, verbose: bool) -> bool {
    detail == Detail::Full || verbose || f.severity > Severity::Info || f.id == "net.tunnel"
}

/// Diagnoses, prints, fixes what the policy allows and returns what is left afterwards.
pub fn run(app: &App, ctx: &Ctx, policy: Policy, detail: Detail) -> Vec<Finding> {
    let verbose = app.globals.verbose > 0;
    let findings = diagnose(&app.install, ctx);
    if findings.is_empty() {
        if detail == Detail::Full {
            say(t!("All fine – no problems found."));
        }
        return findings;
    }
    let mut applied: Vec<Fix> = Vec::new();
    let mut changed = false;
    for f in &findings {
        let visible = shown(f, detail, verbose);
        if visible {
            say(format!("[{}] {}", label(f.severity), f.text));
        }
        let Some(fix) = &f.fix else { continue };
        if applied.contains(fix) {
            continue;
        }
        if policy == Policy::Report {
            if visible {
                say(t!("    Can be fixed: {fix} (with “sims4friends doctor --fix”)", fix = fix.describe()));
            }
            continue;
        }
        if must_wait_for_game_exit(fix, ctx.system.game_running()) {
            say(t!(
                "    Not changed while The Sims 4 is running (the game overwrites Options.ini when it closes): {fix} \
                 Please close the game and start Sims4Friends again.",
                fix = fix.describe()
            ));
            applied.push(fix.clone());
            continue;
        }
        // The window only asks about what matters, and never for an update in
        // passing: that has its own question, with a backup of the saves.
        if ui::in_window() && !is_trivially_safe(fix) && (f.severity == Severity::Info || *fix == Fix::UpdateGame) {
            continue;
        }
        let mut ctx = ctx.clone();
        let go = if is_trivially_safe(fix) || policy == Policy::All {
            true
        } else if ui::can_ask() {
            if !visible {
                say(format!("[{}] {}", label(f.severity), f.text));
            }
            let yes = ui::confirm_as(
                &t!("Installation"),
                &format!("{}\n\n{}", f.text, fix.describe()),
                &t!("Run"),
                &t!("    {fix} Run it now?", fix = fix.describe()),
            );
            // Only a person at the keyboard may allow the Windows elevation prompt.
            ctx.allow_elevation = yes && matches!(fix, Fix::AddFirewallRule { .. });
            yes
        } else {
            if visible {
                say(t!("    Not fixed automatically: {fix} (confirm with “sims4friends doctor --fix --yes”)", fix = fix.describe()));
            }
            false
        };
        if !go {
            continue;
        }
        // No update of the game without a copy of the saves.
        let ready = if *fix == Fix::UpdateGame { crate::play::back_up_all(app) } else { Ok(()) };
        match ready.and_then(|()| apply(&app.install, fix, &ctx)) {
            Ok(done) => {
                say(format!("    {}: {done}", outcome_label(fix, ctx.allow_elevation)));
                changed = true;
            }
            Err(e) => say(t!("    Could not be fixed: {error}", error = format!("{e:#}"))),
        }
        applied.push(fix.clone());
    }
    if changed {
        diagnose(&app.install, ctx)
    } else {
        findings
    }
}

/// The `sims4friends doctor` command. Exit code 0 when no blocker is left.
pub fn command(app: &App, fix: bool, yes: bool) -> i32 {
    let ctx = app.doctor_ctx(sims4friends_proto::Role::Idle, None);
    say(t!("Game folder:     {path}", path = app.install.game_dir.display()));
    say(t!("User folder:     {path}", path = app.install.user_dir.display()));
    say(t!(
        "Game version:    {version} ({store})",
        version = if app.game_version().is_empty() { t!("unknown") } else { app.game_version() },
        store = app.platform_text()
    ));
    say("");
    let policy = match (fix, yes) {
        (false, _) => Policy::Report,
        (true, false) => Policy::Safe,
        (true, true) => Policy::All,
    };
    let left = run(app, &ctx, policy, Detail::Full);
    let blockers = left.iter().filter(|f| f.severity == Severity::Blocker).count();
    let warnings = left.iter().filter(|f| f.severity == Severity::Warn).count();
    say("");
    if blockers == 0 && warnings == 0 {
        say(t!("Result: ready for Sims4Friends."));
    } else {
        say(t!("Result: {blockers} problem(s), {warnings} warning(s) open.", blockers, warnings));
        if fix {
            for f in left.iter().filter(|f| f.severity >= Severity::Warn) {
                say(format!("  [{}] {}", label(f.severity), f.text));
            }
        }
    }
    if blockers == 0 {
        0
    } else {
        1
    }
}

/// The diagnostics step of the host / join flows: fix what is safe, mention the rest.
pub fn preflight(app: &App, ctx: &Ctx) {
    let left = run(app, ctx, Policy::Safe, Detail::Brief);
    let blockers = left.iter().filter(|f| f.severity == Severity::Blocker).count();
    if blockers > 0 {
        say(t!(
            "Attention: {blockers} problem(s) are still open. Sims4Friends goes on, but multiplayer works in the game \
             only once they are fixed (Details: “sims4friends doctor”).",
            blockers
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn only_certain_results_are_called_fixed() {
        let firewall = Fix::AddFirewallRule { program: PathBuf::from("sims4friends.exe"), replace: false };
        assert!(outcome_label(&Fix::UpdateGame, false).starts_with("Started"));
        assert!(outcome_label(&firewall, true).starts_with("Requested"));
        assert_eq!(outcome_label(&firewall, false), "Needed by hand");
        for certain in [
            Fix::SetOption { key: "scriptmodsenabled".into(), value: "1".into() },
            Fix::CreateModsFolder,
            Fix::CreateResourceCfg,
            Fix::InstallMod,
            Fix::RemoveLeftovers { files: vec![] },
        ] {
            assert_eq!(outcome_label(&certain, false), "Fixed", "{certain:?}");
        }
    }

    #[test]
    fn options_are_not_edited_under_a_running_game() {
        let option = Fix::SetOption { key: "scriptmodsenabled".into(), value: "1".into() };
        assert!(must_wait_for_game_exit(&option, true));
        assert!(!must_wait_for_game_exit(&option, false));
        assert!(!must_wait_for_game_exit(&Fix::InstallMod, true));
    }
}
