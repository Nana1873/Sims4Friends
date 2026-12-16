//! Starting The Sims 4 for a session, only the regular way: through Steam
//! (`steam.exe -applaunch 1222670 …`). The game executable is never started
//! directly and nothing in the game folder is touched. Where arguments cannot be
//! passed (EA app, unknown store, Steam not found) the plan is an
//! instruction for the player instead, in the player's language.

use crate::packs::clean;
use crate::sys::{RealSystem, System};
use crate::{Install, Platform};
use anyhow::{anyhow, bail, Context, Result};
use sims4friends_lang::t;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Prefix of the start argument that switches packs off; the codes follow,
/// comma-separated: `-disablepacks:EP01,GP02`.
///
/// STILL TO BE CONFIRMED IN THE REAL GAME: neither the spelling nor that the
/// game honours it when passed through `steam.exe -applaunch` has been verified.
pub const DISABLE_PACKS_ARG: &str = "-disablepacks:";

/// If set, [`start`] appends the command line (program and arguments,
/// tab-separated) to this file and starts nothing.
pub const ENV_TEST_LAUNCH_LOG: &str = "SIMS4FRIENDS_TEST_LAUNCH_LOG";

/// File name of the Steam client inside the Steam folder.
#[cfg(windows)]
pub const STEAM_EXE: &str = "steam.exe";
/// File name of the Steam client inside the Steam folder.
#[cfg(not(windows))]
pub const STEAM_EXE: &str = "steam.sh";

/// How the game gets started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchPlan {
    /// Start `program` (the Steam client) with `args`.
    Start {
        program: PathBuf,
        args: Vec<String>,
        /// The packs switched off by `args` (empty: none).
        disabled: Vec<String>,
    },
    /// Arguments cannot be passed here; the player starts the game themselves.
    Manual {
        /// What the player has to do, in the player's language.
        instruction: String,
    },
}

impl LaunchPlan {
    /// One line for the console, in the player's language.
    pub fn text(&self) -> String {
        match self {
            LaunchPlan::Start { disabled, .. } if disabled.is_empty() => t!("The Sims 4 is being started through Steam."),
            LaunchPlan::Start { disabled, .. } => {
                t!("The Sims 4 is being started through Steam. These packs stay off: {packs}.", packs = disabled.join(", "))
            }
            LaunchPlan::Manual { instruction } => instruction.clone(),
        }
    }
}

/// The start argument for `disabled`; `None` if nothing is switched off.
/// Invalid codes are dropped (they could otherwise smuggle in arguments).
pub fn disable_arg(disabled: &[String]) -> Option<String> {
    let codes = clean(disabled);
    if codes.is_empty() {
        None
    } else {
        Some(format!("{DISABLE_PACKS_ARG}{}", codes.join(",")))
    }
}

/// What the player has to do to start the game by hand, in the player's language.
pub fn instructions(i: &Install, disabled: &[String]) -> String {
    let codes = clean(disabled);
    let packs = codes.join(", ");
    match (&i.platform, disable_arg(&codes)) {
        (Platform::Steam { .. }, None) => t!("Please start The Sims 4 yourself through Steam now."),
        (Platform::Steam { .. }, Some(arg)) => t!(
            "Please start The Sims 4 yourself through Steam, without these packs: {packs}. To do so, enter “{arg}” in Steam at \
             The Sims 4 under Properties → General → Launch Options, and take it out again after the round.",
            packs,
            arg
        ),
        (Platform::Ea, None) => t!("Please start The Sims 4 yourself through the EA App now."),
        (Platform::Ea, Some(_)) => t!(
            "Sims4Friends cannot switch packs off through the EA App. Please switch these packs off by hand: {packs}. \
             Then start The Sims 4 yourself through the EA App.",
            packs
        ),
        (Platform::Unknown, None) => t!("Please start The Sims 4 yourself now, the way you usually do."),
        (Platform::Unknown, Some(_)) => t!(
            "Sims4Friends does not know whether The Sims 4 was installed through Steam or the EA App, so it cannot switch \
             packs off. Please switch these packs off by hand: {packs}. Then start The Sims 4 yourself.",
            packs
        ),
    }
}

/// The Steam client for this install: next to the game's Steam library first
/// (the default library is the Steam folder itself), then the Steam folders
/// known to the system. `None` for other stores or if not found.
pub fn steam_exe(i: &Install) -> Option<PathBuf> {
    let Platform::Steam { library, .. } = &i.platform else { return None };
    std::iter::once(library.clone()).chain(crate::steam_roots()).map(|root| root.join(STEAM_EXE)).find(|p| p.is_file())
}

/// Plans the start for this machine (looks up the Steam client, starts nothing).
pub fn plan(i: &Install, disabled_packs: &[String]) -> LaunchPlan {
    plan_with(i, disabled_packs, steam_exe(i).as_deref())
}

/// [`plan`] with the Steam client given; pure.
pub fn plan_with(i: &Install, disabled_packs: &[String], steam_exe: Option<&Path>) -> LaunchPlan {
    match (&i.platform, steam_exe) {
        (Platform::Steam { appid, .. }, Some(program)) => {
            let disabled = clean(disabled_packs);
            let mut args = vec!["-applaunch".to_string(), appid.to_string()];
            args.extend(disable_arg(&disabled));
            LaunchPlan::Start { program: program.to_path_buf(), args, disabled }
        }
        (Platform::Steam { .. }, None) => LaunchPlan::Manual {
            instruction: t!("Steam was not found. {instructions}", instructions = instructions(i, disabled_packs)),
        },
        _ => LaunchPlan::Manual { instruction: instructions(i, disabled_packs) },
    }
}

/// Carries out the plan on the real machine. A [`LaunchPlan::Manual`] starts
/// nothing. Honours [`ENV_TEST_LAUNCH_LOG`].
pub fn start(plan: &LaunchPlan) -> Result<()> {
    let log = std::env::var_os(ENV_TEST_LAUNCH_LOG).filter(|v| !v.is_empty()).map(PathBuf::from);
    start_with(plan, log.as_deref(), &RealSystem)
}

/// [`start`] with the test log and the [`System`] given. With `test_log` the
/// command line is appended there (one line, tab-separated) and nothing is
/// started. Refuses while the game is already running (the packs could not
/// change any more).
pub fn start_with(plan: &LaunchPlan, test_log: Option<&Path>, sys: &dyn System) -> Result<()> {
    let LaunchPlan::Start { program, args, .. } = plan else { return Ok(()) };
    if let Some(log) = test_log {
        let mut line = program.to_string_lossy().into_owned();
        for a in args {
            line.push('\t');
            line.push_str(a);
        }
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .with_context(|| t!("Could not open the start log {path}", path = log.display()))?;
        writeln!(f, "{line}").with_context(|| t!("Could not write the start log {path}", path = log.display()))?;
        return Ok(());
    }
    if sys.game_running() {
        bail!("{}", t!("The Sims 4 is already running. Please quit the game so that it can start again with the right packs."));
    }
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    sys.spawn(program, &args)
        .map_err(|e| anyhow!("{}", t!("Could not start Steam ({error}). Please start The Sims 4 yourself through Steam.", error = e)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{write, Fixture};

    fn codes(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    const STEAM: &str = "C:\\Steam\\steam.exe";

    #[test]
    fn steam_plan_without_packs_adds_no_argument() {
        let fx = Fixture::steam("1.0.0.0");
        let p = plan_with(&fx.install(), &[], Some(Path::new(STEAM)));
        assert_eq!(
            p,
            LaunchPlan::Start { program: PathBuf::from(STEAM), args: codes(&["-applaunch", "1222670"]), disabled: Vec::new() }
        );
        assert_eq!(p.text(), "The Sims 4 is being started through Steam.");
        // Nothing valid to switch off is the same as nothing.
        assert_eq!(plan_with(&fx.install(), &codes(&["", "junk"]), Some(Path::new(STEAM))), p);
    }

    #[test]
    fn steam_plan_switches_packs_off_with_one_clean_argument() {
        let fx = Fixture::steam("1.0.0.0");
        let p = plan_with(&fx.install(), &codes(&["gp02", "EP01", "EP01", "EP01 -foo", "SP03,FP01"]), Some(Path::new(STEAM)));
        let LaunchPlan::Start { program, args, disabled } = &p else { panic!("{p:?}") };
        assert_eq!(program, Path::new(STEAM));
        assert_eq!(args, &codes(&["-applaunch", "1222670", "-disablepacks:EP01,GP02"]));
        assert_eq!(disabled, &codes(&["EP01", "GP02"]));
        assert!(p.text().contains("EP01, GP02"), "{}", p.text());
        assert_eq!(disable_arg(&[]), None);
    }

    #[test]
    fn ea_and_unknown_never_start_anything() {
        let fx = Fixture::ea("1.0.0.0");
        let mut i = fx.install();
        for platform in [Platform::Ea, Platform::Unknown] {
            i.platform = platform;
            // Even a Steam client found somewhere must not be used for these.
            let p = plan_with(&i, &codes(&["EP01", "GP02"]), Some(Path::new(STEAM)));
            let LaunchPlan::Manual { instruction } = &p else { panic!("{p:?}") };
            assert!(instruction.contains("EP01, GP02") && instruction.contains("by hand"), "{instruction}");
            let p = plan_with(&i, &[], None);
            let LaunchPlan::Manual { instruction } = &p else { panic!("{p:?}") };
            assert!(instruction.contains("yourself") && !instruction.contains("packs"), "{instruction}");
        }
        assert!(instructions(&fx.install(), &[]).contains("EA App"));
    }

    #[test]
    fn steam_without_client_tells_the_launch_option() {
        let fx = Fixture::steam("1.0.0.0");
        let p = plan_with(&fx.install(), &codes(&["EP01"]), None);
        let LaunchPlan::Manual { instruction } = &p else { panic!("{p:?}") };
        assert!(instruction.starts_with("Steam was not found."), "{instruction}");
        assert!(instruction.contains("“-disablepacks:EP01”") && instruction.contains("Launch Options"), "{instruction}");
    }

    #[test]
    fn steam_client_is_found_next_to_the_library() {
        let fx = Fixture::steam("1.0.0.0");
        let exe = fx.root().join("SteamLibrary").join(STEAM_EXE);
        write(&exe, b"steam");
        assert_eq!(steam_exe(&fx.install()), Some(exe.clone()));
        let LaunchPlan::Start { program, .. } = plan(&fx.install(), &[]) else { panic!() };
        assert_eq!(program, exe);
        assert_eq!(steam_exe(&Fixture::ea("1.0.0.0").install()), None);
    }

    #[test]
    fn test_log_records_the_command_line_and_starts_nothing() {
        let fx = Fixture::steam("1.0.0.0");
        let log = fx.root().join("launch.log");
        let p = plan_with(&fx.install(), &codes(&["GP02"]), Some(Path::new(STEAM)));
        start_with(&p, Some(&log), fx.sys.as_ref()).unwrap();
        start_with(&plan_with(&fx.install(), &[], Some(Path::new(STEAM))), Some(&log), fx.sys.as_ref()).unwrap();
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            format!("{STEAM}\t-applaunch\t1222670\t-disablepacks:GP02\n{STEAM}\t-applaunch\t1222670\n")
        );
        assert!(fx.sys.spawned.lock().unwrap().is_empty() && fx.sys.urls.lock().unwrap().is_empty());
        // A manual plan neither logs nor starts.
        start_with(&LaunchPlan::Manual { instruction: "x".into() }, Some(&log), fx.sys.as_ref()).unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 2);
    }

    /// `start` itself honours the environment variable. The only test that sets
    /// it; the program does not exist, so a broken hook fails instead of starting anything.
    #[test]
    fn start_honours_the_test_log_variable() {
        let fx = Fixture::steam("1.0.0.0");
        let log = fx.root().join("env-launch.log");
        let program = fx.root().join("no-such-steam.exe");
        let p = plan_with(&fx.install(), &codes(&["EP01"]), Some(&program));
        std::env::set_var(ENV_TEST_LAUNCH_LOG, &log);
        let result = start(&p);
        std::env::remove_var(ENV_TEST_LAUNCH_LOG);
        result.unwrap();
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            format!("{}\t-applaunch\t1222670\t-disablepacks:EP01\n", program.display())
        );
    }

    #[test]
    fn start_spawns_steam_only_and_refuses_while_the_game_runs() {
        let fx = Fixture::steam("1.0.0.0");
        let p = plan_with(&fx.install(), &codes(&["EP01"]), Some(Path::new(STEAM)));
        *fx.sys.running.lock().unwrap() = true;
        let err = start_with(&p, None, fx.sys.as_ref()).unwrap_err().to_string();
        assert!(err.contains("already running"), "{err}");
        assert!(fx.sys.spawned.lock().unwrap().is_empty());

        *fx.sys.running.lock().unwrap() = false;
        start_with(&p, None, fx.sys.as_ref()).unwrap();
        let spawned = fx.sys.spawned.lock().unwrap();
        assert_eq!(spawned.len(), 1);
        assert_eq!(spawned[0].0, PathBuf::from(STEAM));
        assert_eq!(spawned[0].1, vec![OsString::from("-applaunch"), "1222670".into(), "-disablepacks:EP01".into()]);

        let fx = Fixture::ea("1.0.0.0");
        start_with(&plan_with(&fx.install(), &[], None), None, fx.sys.as_ref()).unwrap();
        assert!(fx.sys.spawned.lock().unwrap().is_empty());
    }
}
