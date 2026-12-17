//! Loads the shared save without a click by the player once the game that
//! Sims4Friends started is in its main menu.
//!
//! The launcher looks at the game's window and presses "Spiel fortsetzen".
//! It has to be the button: the menu itself puts up the loading screen that
//! stays until the household is complete. Looking and pressing both go to the
//! window, so the game may be behind others and the pointer is left alone.
//! It presses only what it recognises, again if the menu comes back, and
//! stops for good once the household is there.
//!
//! Where that fails, e.g. after the menu got a new look, the mod calls the
//! game's own function (`native.py`). That loads just as well, but the player
//! watches the empty house being furnished.

use sims4friends_net::ipc::Bridge;
use sims4friends_proto::ModState;
use std::sync::Mutex;
#[cfg(any(windows, test))]
use std::time::{Duration, Instant};

/// What the mod told since the game was started.
#[derive(Default)]
struct FromMod {
    /// Asks it to load the save.
    ask: Option<Box<dyn Fn() + Send>>,
    /// The scripts run, so the menu is about to appear or there.
    at_menu: bool,
    in_world: bool,
    /// The game was started once more meanwhile.
    once_more: bool,
}

/// Set while the menu of a game just started is awaited.
static WAITING: Mutex<Option<FromMod>> = Mutex::new(None);

fn waiting() -> std::sync::MutexGuard<'static, Option<FromMod>> {
    WAITING.lock().unwrap_or_else(|e| e.into_inner())
}

/// The mod has connected.
pub fn connected(bridge: &Bridge) {
    if let Some(now) = waiting().as_mut() {
        *now = FromMod { ask: Some(Box::new(bridge.resumer())), ..FromMod::default() };
    }
}

/// What the mod reports about itself.
pub fn reported(state: &ModState) {
    if let Some(loading) = state.loading {
        log::info!("direct loading by the mod: {loading}");
    }
    if let Some(now) = waiting().as_mut() {
        now.at_menu = !state.in_world;
        now.in_world = state.in_world;
    }
}

/// Tells when the window alone does not lead anywhere.
#[cfg(any(windows, test))]
#[derive(Debug, Default)]
struct Blind {
    recognised: bool,
    since: Option<Instant>,
}

#[cfg(any(windows, test))]
impl Blind {
    /// Short enough that a player facing an unknown menu hardly gets ahead.
    const PATIENCE: Duration = Duration::from_secs(10);

    /// `at_menu` as in [`FromMod`]. `seen` is `None` if the window cannot be read.
    fn too_long(&mut self, at_menu: bool, seen: Option<Seen>, now: Instant) -> bool {
        self.recognised |= matches!(seen, Some(Seen::Menu | Seen::Advert));
        // The loading screen: the menu comes later, or the player has started.
        if self.recognised || !at_menu || seen == Some(Seen::Loading) {
            self.since = None;
            return false;
        }
        now.duration_since(*self.since.get_or_insert(now)) >= Self::PATIENCE
    }
}

/// Red, green, blue.
pub type Pixel = [u8; 3];

/// A part of the game's window, in pixels of its inside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    /// The main menu, free to be clicked.
    Menu,
    /// A full-page advertisement in front of it.
    Advert,
    /// The game's plain blue loading screen.
    Loading,
    Other,
}

/// Where things are: measured at 1920 x 1080; the menu grows with the height.
/// `x` counts from the right edge if negative.
fn place(size: (i32, i32), x: i32, y: i32) -> (i32, i32) {
    let scale = |v: i32| (v as i64 * size.1 as i64 / 1080) as i32;
    (if x < 0 { size.0 + scale(x) } else { scale(x) }, scale(y))
}

fn area(size: (i32, i32), from: (i32, i32), to: (i32, i32)) -> Rect {
    let ((x, y), (x2, y2)) = (place(size, from.0, from.1), place(size, to.0, to.1));
    Rect { x, y, w: (x2 - x).max(1), h: (y2 - y).max(1) }
}

fn share(pixels: &[Pixel], is: impl Fn(&Pixel) -> bool) -> f32 {
    pixels.iter().filter(|p| is(p)).count() as f32 / pixels.len().max(1) as f32
}

fn white(p: &Pixel) -> bool {
    p.iter().all(|c| *c >= 225)
}

/// Tells what the window shows. By colours, not words: the menu has the same
/// ones in every language. A dialog in front dims them and is `Other`.
pub fn look(size: (i32, i32), pixels: &mut dyn FnMut(Rect) -> Option<Vec<Pixel>>) -> Seen {
    let mut see = || -> Option<Seen> {
        // The selected tab is bright green.
        let tab = pixels(area(size, (495, 50), (740, 62)))?;
        let green = share(&tab, |[r, g, b]| *g > 200 && *g as i32 > *r as i32 + 60 && *g as i32 > *b as i32 + 60);
        if green > 0.8 {
            // White letters on blue where the button is.
            let button = pixels(area(size, (120, 465), (480, 505)))?;
            let letters = share(&button, white);
            let blue = share(&button, |[r, g, b]| !white(&[*r, *g, *b]) && *b as i32 > *r as i32 + 30 && *b as i32 > *g as i32 + 30);
            // Under the pointer the button turns green: still the menu (after a
            // click it came too early for; seen in the game 16.12.).
            let lit = share(&button, |[r, g, b]| *g > 150 && *g as i32 > *r as i32 + 40 && *g as i32 > *b as i32 + 40);
            let menu = ((0.08..0.6).contains(&letters) && blue > 0.35) || lit > 0.5;
            return Some(if menu { Seen::Menu } else { Seen::Other });
        }
        // A black cross on white in the corner.
        let corner = pixels(area(size, (-30, 4), (-2, 34)))?;
        let plain = |p: &[Pixel]| share(p, |c| c.iter().zip([36, 58, 99]).all(|(a, b)| a.abs_diff(b) <= 8)) > 0.95;
        if plain(&tab) && plain(&corner) {
            return Some(Seen::Loading);
        }
        let (paper, ink) = (share(&corner, white), share(&corner, |p| p.iter().all(|c| *c < 60)));
        Some(if green < 0.1 && paper > 0.7 && (0.03..0.2).contains(&ink) { Seen::Advert } else { Seen::Other })
    };
    see().unwrap_or(Seen::Other)
}

/// Where to click for what is seen.
fn target(size: (i32, i32), seen: Seen) -> Option<(i32, i32)> {
    match seen {
        Seen::Menu => Some(place(size, 296, 485)),
        Seen::Advert => Some(place(size, -19, 19)),
        Seen::Loading | Seen::Other => None,
    }
}

/// What to do after each look. Kept apart from the window for the tests.
#[derive(Debug, Default)]
pub struct Plan {
    last: Option<Seen>,
    menu_clicks: u32,
    advert_clicks: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Wait,
    Click,
    /// It does not react.
    GiveUp,
}

impl Plan {
    const MENU_TRIES: u32 = 4;
    const ADVERT_TRIES: u32 = 8;

    /// `seen` is `None` while the window cannot be read.
    pub fn next(&mut self, seen: Option<Seen>) -> Step {
        let Some(seen) = seen else {
            self.last = None;
            return Step::Wait;
        };
        // Two looks in a row: the menu fades in.
        let steady = self.last.replace(seen) == Some(seen);
        if !steady {
            return Step::Wait;
        }
        match seen {
            Seen::Menu if self.menu_clicks < Self::MENU_TRIES => self.menu_clicks += 1,
            Seen::Advert if self.advert_clicks < Self::ADVERT_TRIES => self.advert_clicks += 1,
            Seen::Menu | Seen::Advert => return Step::GiveUp,
            Seen::Loading | Seen::Other => return Step::Wait,
        }
        self.last = None;
        Step::Click
    }
}

/// Waits in the background for the menu of the game just started, until the
/// household is there. Whatever still waited begins anew.
#[cfg(windows)]
pub fn spawn() {
    {
        let mut waiting = waiting();
        if let Some(now) = waiting.as_mut() {
            *now = FromMod { once_more: true, ..FromMod::default() };
            return;
        }
        *waiting = Some(FromMod::default());
    }
    let made = std::thread::Builder::new().name("sims4friends-autoload".into()).spawn(|| {
        window::run();
        *waiting() = None;
    });
    if made.is_err() {
        *waiting() = None;
    }
}

#[cfg(not(windows))]
pub fn spawn() {}

/// Whether this system can do it at all.
pub fn available() -> bool {
    cfg!(windows)
}

#[cfg(windows)]
mod window {
    use super::{look, target, waiting, Blind, Pixel, Plan, Rect, Step};
    use crate::ui;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC,
        SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
    };
    use windows_sys::Win32::Storage::Xps::{PrintWindow, PW_CLIENTONLY};
    use windows_sys::Win32::System::SystemServices::MK_LBUTTON;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetClientRect, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW,
        PW_RENDERFULLCONTENT, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    };

    /// Slow disks and many mods; after that the player has long clicked.
    const PATIENCE: Duration = Duration::from_secs(20 * 60);
    const PAUSE: Duration = Duration::from_millis(500);
    /// While the household loads: looking takes time from the game.
    const LONG_PAUSE: Duration = Duration::from_secs(2);

    pub fn run() {
        // Real pixels, whatever the scaling of the display is.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let mut since = Instant::now();
        let mut plan = Plan::default();
        let mut blind = Blind::default();
        let mut before = None;
        while !ui::stopped() && since.elapsed() < PATIENCE {
            std::thread::sleep(if plan.menu_clicks > 0 { LONG_PAUSE } else { PAUSE });
            if waiting().as_mut().is_some_and(|m| std::mem::take(&mut m.once_more)) {
                (since, plan, blind) = (Instant::now(), Plan::default(), Blind::default());
            }
            let (at_menu, in_world) = waiting().as_ref().map_or((false, false), |m| (m.at_menu, m.in_world));
            if in_world {
                return;
            }
            let game = find();
            let picture = game.as_ref().and_then(Game::picture);
            let seen = game.as_ref().zip(picture.as_ref()).map(|(g, p)| look(g.size, &mut |r| part(g.size, p, r)));
            if plan.menu_clicks > 0 && before != seen {
                log::debug!("after the click: {seen:?}");
            }
            before = seen;
            if blind.too_long(at_menu, seen, Instant::now()) {
                log::warn!("main menu not recognised: {seen:?}");
                return ask_mod();
            }
            match plan.next(seen) {
                Step::Wait => {}
                Step::GiveUp => {
                    log::warn!("main menu does not react: {seen:?}");
                    return ask_mod();
                }
                Step::Click => {
                    let (Some(game), Some(seen)) = (game, seen) else { continue };
                    if let Some(at) = target(game.size, seen) {
                        log::info!("main menu: {seen:?}, click at {at:?} of {:?}", game.size);
                        game.click(at);
                        std::thread::sleep(Duration::from_secs(2));
                    }
                }
            }
        }
    }

    fn ask_mod() {
        if let Some(ask) = waiting().as_ref().and_then(|m| m.ask.as_ref()) {
            ask();
        }
    }

    struct Game {
        window: HWND,
        size: (i32, i32),
    }

    /// The game's window, in front or not.
    fn find() -> Option<Game> {
        let mut window: HWND = std::ptr::null_mut();
        for _ in 0..10_000 {
            // SAFETY: plain queries; a window that is gone meanwhile makes them fail.
            unsafe {
                window = FindWindowExW(std::ptr::null_mut(), window, std::ptr::null(), std::ptr::null());
                if window.is_null() {
                    return None;
                }
                let mut inside = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                if IsWindowVisible(window) != 0
                    && IsIconic(window) == 0
                    && GetClientRect(window, &mut inside) != 0
                    && inside.right >= 640
                    && inside.bottom >= 480
                    && is_game(window)
                {
                    return Some(Game { window, size: (inside.right, inside.bottom) });
                }
            }
        }
        None
    }

    /// A part of a picture of the whole inside.
    fn part(size: (i32, i32), picture: &[Pixel], r: Rect) -> Option<Vec<Pixel>> {
        if r.x < 0 || r.y < 0 || r.x + r.w > size.0 || r.y + r.h > size.1 {
            return None;
        }
        let row = |y: i32| (y * size.0 + r.x) as usize..(y * size.0 + r.x + r.w) as usize;
        Some((r.y..r.y + r.h).flat_map(|y| picture[row(y)].iter().copied()).collect())
    }

    fn is_game(window: HWND) -> bool {
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(window, &mut pid);
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return false;
            }
            let mut name = [0u16; 1024];
            let mut len = name.len() as u32;
            let ok = QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut len);
            CloseHandle(process);
            let path = String::from_utf16_lossy(&name[..if ok == 0 { 0 } else { len as usize }]);
            let file = path.rsplit('\\').next().unwrap_or_default();
            ["TS4_x64.exe", "TS4_DX9_x64.exe"].iter().any(|g| g.eq_ignore_ascii_case(file))
        }
    }

    impl Game {
        /// The inside of the window. Windows has it even if others are in
        /// front; only exclusive full screen may come out black, then the
        /// screen itself is asked.
        fn picture(&self) -> Option<Vec<Pixel>> {
            let print = |memory| unsafe { PrintWindow(self.window, memory, PW_CLIENTONLY | PW_RENDERFULLCONTENT) != 0 };
            let picture = self.paint(|memory, _| print(memory));
            match picture {
                Some(p) if p.iter().any(|c| *c != [0; 3]) => Some(p),
                _ if unsafe { GetForegroundWindow() } == self.window => self.paint(|memory, screen| unsafe {
                    let mut origin = POINT { x: 0, y: 0 };
                    ClientToScreen(self.window, &mut origin) != 0
                        && BitBlt(memory, 0, 0, self.size.0, self.size.1, screen, origin.x, origin.y, SRCCOPY) != 0
                }),
                _ => None,
            }
        }

        /// `fill` gets a bitmap of the window's size and the screen to draw from.
        fn paint(&self, fill: impl FnOnce(*mut std::ffi::c_void, *mut std::ffi::c_void) -> bool) -> Option<Vec<Pixel>> {
            let (w, h) = self.size;
            unsafe {
                let screen = GetDC(std::ptr::null_mut());
                if screen.is_null() {
                    return None;
                }
                let memory = CreateCompatibleDC(screen);
                let bitmap = CreateCompatibleBitmap(screen, w, h);
                let before = SelectObject(memory, bitmap);
                let filled = fill(memory, screen);
                SelectObject(memory, before);
                let mut info: BITMAPINFO = std::mem::zeroed();
                info.bmiHeader = BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..std::mem::zeroed()
                };
                let mut raw = vec![[0u8; 4]; (w * h) as usize];
                let lines = GetDIBits(memory, bitmap, 0, h as u32, raw.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS);
                DeleteObject(bitmap);
                DeleteDC(memory);
                ReleaseDC(std::ptr::null_mut(), screen);
                (filled && lines == h).then(|| raw.iter().map(|[b, g, r, _]| [*r, *g, *b]).collect())
            }
        }

        /// Tells the window of a click there. The real pointer stays where it is.
        fn click(&self, at: (i32, i32)) {
            let place = ((at.1 as u32) << 16 | (at.0 as u32 & 0xffff)) as LPARAM;
            let tell = |message, keys: u32| {
                unsafe { PostMessageW(self.window, message, keys as usize, place) };
                std::thread::sleep(Duration::from_millis(80));
            };
            // The menu reacts to the pointer first, then to the button.
            tell(WM_MOUSEMOVE, 0);
            tell(WM_MOUSEMOVE, 0);
            tell(WM_LBUTTONDOWN, MK_LBUTTON);
            tell(WM_LBUTTONUP, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GREEN: Pixel = [106, 255, 108];
    const BLUE: Pixel = [31, 35, 104];
    const LIGHT: Pixel = [255, 255, 255];

    /// A window whose parts have these mixtures: (colour, parts of a hundred).
    fn seen(size: (i32, i32), tab: &[(Pixel, usize)], button: &[(Pixel, usize)], corner: &[(Pixel, usize)]) -> Seen {
        let mix = |m: &[(Pixel, usize)]| m.iter().flat_map(|(p, n)| std::iter::repeat_n(*p, *n)).collect::<Vec<_>>();
        look(size, &mut |r| {
            assert!(r.x >= 0 && r.y >= 0 && r.x + r.w <= size.0 && r.y + r.h <= size.1, "{r:?} outside {size:?}");
            Some(mix(if r.x > size.0 / 2 { corner } else if r.y > size.1 / 3 { button } else { tab }))
        })
    }

    #[test]
    fn knows_menu_advert_and_the_rest() {
        let (tab, letters, plain) = (vec![(GREEN, 96), (BLUE, 4)], vec![(LIGHT, 29), (BLUE, 71)], vec![(BLUE, 100)]);
        let cross = vec![(LIGHT, 88), ([0, 0, 0], 8), (BLUE, 4)];
        for size in [(1920, 1080), (2560, 1440), (3440, 1440), (1280, 720)] {
            assert_eq!(seen(size, &tab, &letters, &plain), Seen::Menu);
            assert_eq!(seen(size, &plain, &letters, &cross), Seen::Advert);
            // Loading screen; a window with white bars; a dialog dims the menu.
            assert_eq!(seen(size, &plain, &plain, &plain), Seen::Other);
            assert_eq!(seen(size, &[(LIGHT, 100)], &[(LIGHT, 100)], &[(LIGHT, 100)]), Seen::Other);
            assert_eq!(seen(size, &[([42, 100, 43], 100)], &[([100, 100, 100], 29), (BLUE, 71)], &plain), Seen::Other);
            // Another tab's page is open under a green bar.
            assert_eq!(seen(size, &tab, &plain, &plain), Seen::Other);
        }
        assert_eq!(look((1920, 1080), &mut |_| None), Seen::Other);
    }

    #[test]
    fn clicks_where_the_button_is() {
        assert_eq!(target((1920, 1080), Seen::Menu), Some((296, 485)));
        assert_eq!(target((2560, 1440), Seen::Menu), Some((394, 646)));
        assert_eq!(target((2560, 1440), Seen::Advert), Some((2535, 25)));
        assert_eq!(target((2560, 1440), Seen::Other), None);
    }

    #[test]
    fn closes_the_advert_and_presses_until_the_menu_is_gone() {
        let mut plan = Plan::default();
        let mut go = |s| plan.next(s);
        assert_eq!(go(None), Step::Wait);
        assert_eq!(go(Some(Seen::Other)), Step::Wait);
        assert_eq!(go(Some(Seen::Other)), Step::Wait);
        assert_eq!(go(Some(Seen::Advert)), Step::Wait);
        assert_eq!(go(Some(Seen::Advert)), Step::Click);
        assert_eq!(go(Some(Seen::Menu)), Step::Wait);
        // The player looks at something else in between.
        assert_eq!(go(None), Step::Wait);
        assert_eq!(go(Some(Seen::Menu)), Step::Wait);
        assert_eq!(go(Some(Seen::Menu)), Step::Click);
        assert_eq!(go(Some(Seen::Other)), Step::Wait);
        assert_eq!(go(Some(Seen::Other)), Step::Wait);
        // The click led nowhere and the menu is back.
        assert_eq!(go(Some(Seen::Menu)), Step::Wait);
        assert_eq!(go(Some(Seen::Menu)), Step::Click);
    }

    #[test]
    fn a_lit_button_is_still_the_menu() {
        let tab = [(GREEN, 100)];
        assert_eq!(seen((2560, 1440), &tab, &[(GREEN, 80), ([20, 90, 30], 20)], &[(BLUE, 100)]), Seen::Menu);
    }

    #[test]
    fn knows_the_loading_screen() {
        let blue = vec![([36, 58, 99], 100)];
        assert_eq!(seen((2560, 1440), &blue, &blue, &blue), Seen::Loading);
        assert_eq!(seen((2560, 1440), &blue, &blue, &[(LIGHT, 100)]), Seen::Other);
    }

    #[test]
    fn the_mod_loads_if_the_menu_is_not_recognised() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut blind = Blind::default();
        // The game starts; its own loading screen may take long.
        assert!(!blind.too_long(false, Some(Seen::Other), at(0)));
        assert!(!blind.too_long(false, Some(Seen::Other), at(100)));
        assert!(!blind.too_long(true, Some(Seen::Loading), at(101)));
        assert!(!blind.too_long(true, Some(Seen::Loading), at(200)));
        assert!(!blind.too_long(true, Some(Seen::Other), at(201)));
        // The player has pressed the button.
        assert!(!blind.too_long(true, Some(Seen::Loading), at(205)));
        assert!(!blind.too_long(true, None, at(206)));
        assert!(!blind.too_long(true, Some(Seen::Other), at(215)));
        assert!(blind.too_long(true, Some(Seen::Other), at(216)));
        // Once recognised it is left to the clicks.
        let mut blind = Blind::default();
        assert!(!blind.too_long(true, Some(Seen::Menu), at(0)));
        assert!(!blind.too_long(true, Some(Seen::Other), at(1)));
        assert!(!blind.too_long(true, Some(Seen::Other), at(99)));
    }

    #[test]
    fn gives_up_on_a_menu_that_does_not_react() {
        let mut plan = Plan::default();
        let steps: Vec<Step> = (0..40).map(|_| plan.next(Some(Seen::Menu))).collect();
        assert_eq!(steps.iter().filter(|s| **s == Step::Click).count(), Plan::MENU_TRIES as usize);
        assert_eq!(steps.last(), Some(&Step::GiveUp));
    }
}
