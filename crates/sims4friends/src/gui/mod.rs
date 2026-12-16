//! The window. The sessions themselves run on a worker thread exactly as on
//! the console; they talk to the window through [`crate::ui`].

mod checks;
mod state;
mod system;
mod theme;
mod view;

#[cfg(test)]
mod tests;

pub use system::{game_date, leave_own_console, local_time};

use crate::app::Globals;
use crate::config::{self, Config};
use crate::ui;
use eframe::egui;
use state::Gui;
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::Duration;

pub const LOG_FILE: &str = "sims4friends-log.txt";
/// The log of the run before.
pub const LOG_BEFORE: &str = "sims4friends-log-before.txt";

/// A message when there is no window to show it in.
pub fn message(text: &str) {
    rfd::MessageDialog::new().set_title("Sims4Friends").set_description(text).show();
}

/// The log of this run, next to the settings. The one before is kept once.
fn open_log() -> Option<std::fs::File> {
    let sandbox = crate::system::LauncherSystem::from_env().is_sandbox();
    config::state_dirs(sandbox).into_iter().find_map(|d| {
        let _ = std::fs::create_dir_all(&d);
        let _ = std::fs::rename(d.join(LOG_FILE), d.join(LOG_BEFORE));
        std::fs::File::create(d.join(LOG_FILE)).ok()
    })
}

struct Shell {
    gui: Gui,
    title: String,
    /// Something was waiting for the player at the last look.
    called: bool,
}

impl eframe::App for Shell {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.gui.update();
        if ctx.input(|i| i.viewport().close_requested()) && !self.gui.may_close && (self.gui.session.is_some() || self.gui.fixing || self.gui.installing.is_some()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.gui.ask_to_leave(true);
        }
        view::show(&mut self.gui, ctx);
        let title = view::window_title(&self.gui);
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
        // The player is probably elsewhere: make the taskbar button blink.
        let call = self.gui.session.as_ref().is_some_and(|s| !s.knocks.is_empty());
        if call && !self.called {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Critical));
        }
        self.called = call;
        if self.gui.may_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // Timers (search, checks, winding down) need a look now and then.
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.gui.leave(true);
    }
}

/// Two lit windows in a green square: small enough to draw by hand.
fn icon() -> egui::IconData {
    const N: usize = 32;
    let mut rgba = Vec::with_capacity(N * N * 4);
    for y in 0..N {
        for x in 0..N {
            let window = (10..22).contains(&y) && ((6..14).contains(&x) || (18..26).contains(&x));
            let corner = [0, N - 1].contains(&x) && [0, N - 1].contains(&y);
            let pixel: [u8; 4] = match (corner, window) {
                (true, _) => [0, 0, 0, 0],
                (_, true) => [0xff, 0xff, 0xff, 0xff],
                _ => [0x2f, 0x82, 0x50, 0xff],
            };
            rgba.extend_from_slice(&pixel);
        }
    }
    egui::IconData { rgba, width: N as u32, height: N as u32 }
}

pub fn run(globals: Globals, rejoin: bool) -> anyhow::Result<i32> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Sims4Friends")
            .with_inner_size([1120.0, 700.0])
            .with_min_inner_size([1120.0, 700.0])
            .with_icon(icon()),
        centered: true,
        ..Default::default()
    };
    let result = eframe::run_native(
        "Sims4Friends",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
            let (tx, rx) = channel();
            let ctx = cc.egui_ctx.clone();
            let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || ctx.request_repaint());
            let session_wake = wake.clone();
            ui::attach_window(tx, move || session_wake(), open_log());
            log::set_max_level(log::LevelFilter::Debug.max(log::max_level())); // only goes to the file
            let mut gui = Gui::new(globals, Config::load(), rx, wake);
            if rejoin && gui.can_join() {
                gui.join();
            }
            gui.look_for_update();
            Ok(Box::new(Shell { gui, title: String::new(), called: false }))
        }),
    );
    match result {
        Ok(()) => Ok(0),
        Err(e) => {
            message(&sims4friends_lang::t!(
                "The window could not be opened ({error}).\n\nIt works in the console with: sims4friends console",
                error = e
            ));
            Ok(1)
        }
    }
}
