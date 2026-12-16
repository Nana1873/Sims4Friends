//! sims4friends – the launcher that makes The Sims 4 LAN sessions usable:
//! diagnoses and repairs the installation, installs the script mod, hosts or
//! joins a session and bridges the in-game mod to the other players.
//!
//! Texts for the player come from `sims4friends-lang` (`t!`).

mod app;
mod autoload;
mod config;
mod discover;
mod doctor_cmd;
mod files;
mod gui;
mod hosting;
mod interactive;
mod joining;
mod lobby;
mod packnames;
mod play;
mod sharelog;
mod starts;
mod system;
mod ui;
mod update;

use app::{App, Globals};
use clap::{ArgAction, Args, CommandFactory, FromArgMatches, Parser, Subcommand};
use sims4friends_doctor::{modinstall, selfupdate};
use sims4friends_lang::t;
use sims4friends_proto::{ModConfig, DEFAULT_IPC_PORT};
use std::net::IpAddr;
use std::path::PathBuf;
use ui::say;

const HELP_TEMPLATE: &str = "{about-with-newline}\nUsage: {usage}\n\n{all-args}{after-help}";

#[derive(Parser)]
#[command(
    name = "sims4friends",
    version,
    override_usage = "sims4friends [OPTIONS] [COMMAND]",
    about = "Sims4Friends – play The Sims 4 together, only in the LAN or over WireGuard (no account, no internet service).",
    after_help = "Without a command the window opens.",
    disable_help_flag = true,
    disable_version_flag = true,
    disable_help_subcommand = true
)]
struct Cli {
    /// Installation folder of the game (otherwise searched for)
    #[arg(long, global = true, value_name = "FOLDER")]
    game_dir: Option<PathBuf>,
    /// The game's user folder in Documents\Electronic Arts (otherwise searched for)
    #[arg(long, global = true, value_name = "FOLDER")]
    user_dir: Option<PathBuf>,
    /// Local port for the connection to the mod in the game (default 27462)
    #[arg(long, global = true, value_name = "PORT")]
    ipc_port: Option<u16>,
    /// Print more details (-vv: everything)
    #[arg(short = 'v', long = "verbose", global = true, action = ArgAction::Count)]
    verbose: u8,
    /// Language of the texts: en or de (default: the settings, then the system)
    #[arg(long, global = true, value_name = "en|de", value_parser = ["en", "de"], hide_possible_values = true)]
    language: Option<String>,
    /// Show help
    #[arg(short = 'h', long = "help", global = true, action = ArgAction::Help)]
    help: Option<bool>,
    /// Show the version
    #[arg(short = 'V', long = "version", action = ArgAction::Version)]
    version: Option<bool>,
    #[arg(long, global = true, hide = true, value_name = "SHA256")]
    updated_from: Option<String>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Open the window (as without a command)
    #[command(override_usage = "sims4friends gui")]
    Gui {
        /// Join the last lobby again right away (after a self-update)
        #[arg(long, hide = true)]
        rejoin: bool,
    },
    /// Guided mode in the console: host or join
    #[command(override_usage = "sims4friends console")]
    #[command(alias = "konsole")]
    Console,
    /// Host a session (the other players join you)
    #[command(override_usage = "sims4friends host [OPTIONS]")]
    Host(HostCli),
    /// Join a session: sims4friends join <IP[:PORT]>
    #[command(override_usage = "sims4friends join <IP[:PORT]> [OPTIONS]")]
    Join(JoinCli),
    /// Check the installation; with --fix repair problems
    #[command(override_usage = "sims4friends doctor [--fix [--yes]]")]
    Doctor {
        /// Repair the problems found (delicate repairs ask first)
        #[arg(long)]
        fix: bool,
        /// Answer all questions with yes
        #[arg(long, requires = "fix")]
        yes: bool,
    },
    /// Search for hosts in the local network and the tunnel
    #[command(override_usage = "sims4friends discover")]
    Discover,
    /// Install the Sims4Friends mod into the Mods folder
    #[command(name = "install-mod", override_usage = "sims4friends install-mod")]
    InstallMod,
    /// Remove the Sims4Friends mod again
    #[command(name = "uninstall-mod", override_usage = "sims4friends uninstall-mod")]
    UninstallMod,
    /// Put the other multiplayer mod that Sims4Friends moved aside back into the Mods folder
    #[command(name = "restore-mods", override_usage = "sims4friends restore-mods")]
    RestoreMods,
}

#[derive(Args)]
struct HostCli {
    /// Your player name
    #[arg(long)]
    name: Option<String>,
    /// Only let players in with this room code (otherwise Sims4Friends asks for each one)
    #[arg(long, value_name = "ROOMCODE")]
    code: Option<String>,
    /// TCP port (default 27460)
    #[arg(long)]
    port: Option<u16>,
    /// Offer this save (e.g. Slot_00000002), otherwise the newest
    #[arg(long, value_name = "SLOT", conflicts_with = "no_save")]
    save: Option<String>,
    /// Send no save to the other players
    #[arg(long)]
    no_save: bool,
    /// Listen on this address only (can be repeated); default: all LAN and tunnel addresses
    #[arg(long, value_name = "IP")]
    bind: Vec<IpAddr>,
    #[arg(long, hide = true)]
    no_discovery: bool,
    /// Lock the lobby by itself once this many players are ready (1 to 8)
    #[arg(long, value_name = "COUNT", value_parser = clap::value_parser!(u8).range(1..=8))]
    auto_lock: Option<u8>,
    /// Start the game by itself once the lobby is locked
    #[arg(long)]
    auto_start: bool,
    /// Do not launch The Sims 4 at the start (Sims4Friends says what to do)
    #[arg(long)]
    no_launch: bool,
}

#[derive(Args)]
struct JoinCli {
    /// Address of the host: IP or IP:PORT (over WireGuard the tunnel IP)
    #[arg(value_name = "IP[:PORT]")]
    addr: String,
    /// Your player name
    #[arg(long)]
    name: Option<String>,
    /// Room code, if the host wants one
    #[arg(long, value_name = "ROOMCODE")]
    code: Option<String>,
    /// Copy missing and differing mod files from the host (nothing is deleted)
    #[arg(long)]
    sync_mods: bool,
    /// Do not launch The Sims 4 at the start (Sims4Friends says what to do)
    #[arg(long)]
    no_launch: bool,
}

fn run(cli: Cli) -> anyhow::Result<i32> {
    let globals = Globals {
        game_dir: cli.game_dir,
        user_dir: cli.user_dir,
        ipc_port: cli.ipc_port,
        verbose: cli.verbose,
        updated_from: cli.updated_from,
    };
    if matches!(cli.cmd, Some(Cmd::Discover)) {
        return Ok(discover::command());
    }
    if let Some(Cmd::Gui { rejoin }) = cli.cmd {
        return gui::run(globals, rejoin);
    }
    let guided = matches!(cli.cmd, None | Some(Cmd::Console));
    let app = match App::new(globals) {
        Ok(app) => app,
        Err(e) => {
            if guided && ui::stdin_is_terminal() {
                // Started by double click: do not let the window vanish with the message.
                ui::complain(t!("Error: {error}", error = format!("{e:#}")));
                let _ = ui::ask(&t!("Press Enter to quit"), None);
                return Ok(1);
            }
            return Err(e);
        }
    };
    if app.sandbox() && !guided {
        ui::stop_on_stdin_eof();
    }
    match cli.cmd {
        None | Some(Cmd::Gui { .. }) | Some(Cmd::Console) => {
            let result = interactive::run(&app);
            if ui::stdin_is_terminal() {
                if let Err(e) = &result {
                    ui::complain(t!("Error: {error}", error = format!("{e:#}")));
                }
                // Started by double click: keep the window open until the player has read it.
                let _ = ui::ask(&t!("Press Enter to quit"), None);
                return Ok(result.unwrap_or(1));
            }
            result
        }
        Some(Cmd::Host(h)) => hosting::run(
            &app,
            hosting::HostArgs {
                name: h.name,
                code: h.code,
                port: h.port,
                save: h.save,
                no_save: h.no_save,
                bind: h.bind,
                no_discovery: h.no_discovery,
                auto_lock: h.auto_lock,
                auto_start: h.auto_start,
                no_launch: h.no_launch,
            },
        ),
        Some(Cmd::Join(j)) => {
            let args = joining::JoinArgs { addr: j.addr, name: j.name, code: j.code, sync_mods: j.sync_mods, no_launch: j.no_launch };
            joining::run(&app, args)
        }
        Some(Cmd::Doctor { fix, yes }) => Ok(doctor_cmd::command(&app, fix, yes)),
        Some(Cmd::Discover) => Ok(discover::command()),
        Some(Cmd::InstallMod) => {
            let cfg = modinstall::installed_config(&app.install).unwrap_or(ModConfig {
                ipc_port: app.globals.ipc_port.unwrap_or(DEFAULT_IPC_PORT),
                token: String::new(),
                language: sims4friends_lang::current().code().into(),
            });
            if !app.install.mods_dir.is_dir() {
                anyhow::bail!(t!(
                    "The Mods folder {folder} is missing. Please run “sims4friends doctor --fix” first.",
                    folder = app.install.mods_dir.display()
                ));
            }
            let dir = modinstall::install(&app.install, app::MOD_ARCHIVE, &cfg)?;
            say(t!("The Sims4Friends mod was installed to {folder}.", folder = dir.display()));
            say(t!("It is loaded the next time the game starts (script mods must be allowed in the game options – “sims4friends doctor” checks that)."));
            Ok(0)
        }
        Some(Cmd::UninstallMod) => {
            if modinstall::installed_sha256(&app.install).is_none() && modinstall::installed_config(&app.install).is_none() {
                say(t!("The Sims4Friends mod is not installed; nothing to do."));
                return Ok(0);
            }
            modinstall::uninstall(&app.install)?;
            say(t!("The Sims4Friends mod was removed from {folder}.", folder = app.install.mods_dir.display()));
            Ok(0)
        }
        Some(Cmd::RestoreMods) => {
            if sims4friends_doctor::System::game_running(app.system.as_ref()) {
                anyhow::bail!(t!("The Sims 4 is still running. Please quit the game and run the command again."));
            }
            say(sims4friends_doctor::restore_conflicts(&app.install, None)?);
            Ok(0)
        }
    }
}

fn usage(cmd: &clap::Command) -> String {
    cmd.clone().render_usage().to_string().trim_start_matches("Usage: ").to_string()
}

/// The command line with its help in the player's language.
fn translated(cmd: clap::Command) -> clap::Command {
    let tr = |s: &clap::builder::StyledStr| sims4friends_lang::text(&s.to_string()).to_string();
    let template = HELP_TEMPLATE.replace("Usage:", &t!("Usage:"));
    let mut cmd = cmd.help_template(template).subcommand_help_heading(t!("Commands"));
    let usage = usage(&cmd);
    cmd = cmd.override_usage(sims4friends_lang::text(&usage).to_string());
    if let Some(text) = cmd.get_about().map(tr) {
        cmd = cmd.about(text);
    }
    if let Some(text) = cmd.get_after_help().map(tr) {
        cmd = cmd.after_help(text);
    }
    cmd = cmd.mut_args(|arg| {
        let names: Vec<clap::builder::Str> = arg
            .get_value_names()
            .unwrap_or_default()
            .iter()
            .map(|n| sims4friends_lang::text(n).to_string().into())
            .collect();
        let help = arg.get_help().map(tr);
        let arg = arg.help_heading(t!("Options"));
        let arg = if names.is_empty() || !arg.get_action().takes_values() { arg } else { arg.value_names(names) };
        match help {
            Some(text) => arg.help(text),
            None => arg,
        }
    });
    cmd.mut_subcommands(translated)
}

/// `--language` before the command line is understood: its mistakes and the
/// help are in that language too.
fn wanted_language(args: impl Iterator<Item = String>) -> Option<String> {
    let args: Vec<String> = args.collect();
    args.iter().enumerate().find_map(|(n, a)| match a.strip_prefix("--language") {
        Some("") => args.get(n + 1).cloned(),
        Some(rest) => rest.strip_prefix('=').map(str::to_string),
        None => None,
    })
}

/// Command line mistakes in the player's language. Help and version output pass through.
fn parse_cli() -> Cli {
    use clap::error::{ContextKind, ErrorKind};
    let e = match translated(Cli::command()).try_get_matches().and_then(|m| Cli::from_arg_matches(&m)) {
        Ok(cli) => return cli,
        Err(e) => e,
    };
    if matches!(
        e.kind(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
    ) {
        e.exit();
    }
    let get = |kind: ContextKind| e.get(kind).map(|v| v.to_string()).unwrap_or_default();
    let text = match e.kind() {
        ErrorKind::UnknownArgument => t!("Unknown option “{what}”.", what = get(ContextKind::InvalidArg)),
        ErrorKind::InvalidSubcommand => t!("Unknown command “{what}”.", what = get(ContextKind::InvalidSubcommand)),
        ErrorKind::MissingRequiredArgument => t!("Something is missing: {what}", what = get(ContextKind::InvalidArg)),
        ErrorKind::InvalidValue | ErrorKind::ValueValidation => t!(
            "Invalid value “{value}” for {what}.",
            value = get(ContextKind::InvalidValue),
            what = get(ContextKind::InvalidArg)
        ),
        ErrorKind::ArgumentConflict => t!(
            "{what} cannot be combined with {other}.",
            what = get(ContextKind::InvalidArg),
            other = get(ContextKind::PriorArg)
        ),
        ErrorKind::NoEquals | ErrorKind::TooFewValues | ErrorKind::TooManyValues | ErrorKind::WrongNumberOfValues => {
            t!("Wrong number of values for {what}.", what = get(ContextKind::InvalidArg))
        }
        _ => t!("Invalid command line."),
    };
    ui::complain(t!("Error: {error}", error = text));
    ui::complain(t!("Help: sims4friends --help"));
    std::process::exit(2);
}

fn main() {
    config::take_over_old_names();
    let wanted = wanted_language(std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()));
    if let Some(code) = &wanted {
        // Also for the launcher that takes over after a self-update.
        std::env::set_var(config::ENV_LANG, code);
    }
    sims4friends_lang::set(config::language(wanted.as_deref()));
    let mut cli = parse_cli();
    // Tests of the guided mode run without a command in the sandbox.
    if cli.cmd.is_none() && !system::LauncherSystem::from_env().is_sandbox() {
        cli.cmd = Some(Cmd::Gui { rejoin: false });
    }
    let in_window = matches!(cli.cmd, Some(Cmd::Gui { .. }));
    if in_window {
        gui::leave_own_console();
    }
    ui::init_logger(cli.verbose);
    ui::install_ctrlc();
    ui::stdin_is_terminal();
    // Started under a parked name (`sims4friends.exe.old`) because a self-update was
    // cut off between its two renames: put the program back under its name.
    if let Some(restored) = selfupdate::recover_interrupted_swap() {
        let text = t!(
            "An interrupted Sims4Friends update was repaired: {file} is back. Please start Sims4Friends again from there.",
            file = restored.display()
        );
        if in_window {
            gui::message(&text);
            std::process::exit(0);
        }
        say(text);
        if ui::stdin_is_terminal() {
            let _ = ui::ask(&t!("Press Enter to quit"), None);
        }
        std::process::exit(0);
    }
    selfupdate::cleanup_old();
    let code = match run(cli) {
        Ok(code) => code,
        Err(e) => {
            ui::complain(t!("Error: {error}", error = format!("{e:#}")));
            1
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All texts of the help are in `cli.json`, and nothing else is.
    #[test]
    fn the_help_has_a_translation() {
        fn texts(cmd: &clap::Command, out: &mut std::collections::BTreeSet<String>) {
            out.extend([cmd.get_about(), cmd.get_after_help()].into_iter().flatten().map(|s| s.to_string()));
            for a in cmd.get_arguments() {
                out.extend(a.get_help().map(|s| s.to_string()));
                if a.get_action().takes_values() {
                    out.extend(a.get_value_names().unwrap_or_default().iter().map(|n| n.to_string()));
                }
            }
            for s in cmd.get_subcommands() {
                out.insert(usage(s));
                texts(s, out);
            }
        }
        let cmd = Cli::command();
        let mut used = std::collections::BTreeSet::from([usage(&cmd)]);
        texts(&cmd, &mut used);
        let german: std::collections::BTreeMap<String, String> =
            serde_json::from_str(include_str!("../../sims4friends-lang/de/cli.json")).unwrap();
        // The same in both languages.
        let same = |t: &String| !t.contains(' ') && ["IP", "IP[:PORT]", "PORT", "SLOT", "SHA256", "NAME", "CODE", "en|de"].contains(&t.as_str());
        let missing: Vec<_> = used.iter().filter(|t| !german.contains_key(*t) && !same(t) && (!t.starts_with("sims4friends ") || t.contains("OPTIONS"))).collect();
        let unused: Vec<_> = german.keys().filter(|t| !used.contains(*t)).collect();
        assert!(missing.is_empty() && unused.is_empty(), "missing: {missing:#?}\nunused: {unused:#?}");
    }

    #[test]
    fn the_language_is_found_before_the_command_line_is_understood() {
        let find = |args: &[&str]| wanted_language(args.iter().map(|a| a.to_string()));
        assert_eq!(find(&["doctor", "--language", "de"]).as_deref(), Some("de"));
        assert_eq!(find(&["--language=en", "--wrong"]).as_deref(), Some("en"));
        assert_eq!(find(&["host"]), None);
    }
}
