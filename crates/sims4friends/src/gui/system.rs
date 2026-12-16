//! The few things the window needs from the operating system directly.

use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(windows)]
mod win {
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    pub struct FileTime {
        pub low: u32,
        pub high: u32,
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    pub struct SystemTimeParts {
        pub year: u16,
        pub month: u16,
        pub weekday: u16,
        pub day: u16,
        pub hour: u16,
        pub minute: u16,
        pub second: u16,
        pub milliseconds: u16,
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
        pub fn FreeConsole() -> i32;
        pub fn SetStdHandle(which: u32, handle: *mut std::ffi::c_void) -> i32;
        pub fn FileTimeToSystemTime(time: *const FileTime, out: *mut SystemTimeParts) -> i32;
        pub fn SystemTimeToTzSpecificLocalTime(
            zone: *const std::ffi::c_void,
            utc: *const SystemTimeParts,
            out: *mut SystemTimeParts,
        ) -> i32;
    }
}

/// Year, month, day, hour and minute of `time` on this machine's clock.
#[cfg(windows)]
pub fn local_time(time: SystemTime) -> Option<[u16; 5]> {
    // 100 ns steps since 1601.
    let ticks = (time.duration_since(UNIX_EPOCH).ok()?.as_nanos() / 100) as u64 + 116_444_736_000_000_000;
    let file_time = win::FileTime { low: ticks as u32, high: (ticks >> 32) as u32 };
    let (mut utc, mut local) = (win::SystemTimeParts::default(), win::SystemTimeParts::default());
    // SAFETY: all pointers are to live values of the layout Windows expects;
    // a null zone means "the current one".
    let ok = unsafe {
        win::FileTimeToSystemTime(&file_time, &mut utc) != 0
            && win::SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) != 0
    };
    ok.then_some([local.year, local.month, local.day, local.hour, local.minute])
}

/// Elsewhere: UTC (the standard library knows no time zones).
#[cfg(not(windows))]
pub fn local_time(time: SystemTime) -> Option<[u16; 5]> {
    let secs = time.duration_since(UNIX_EPOCH).ok()?.as_secs();
    let (days, rest) = ((secs / 86_400) as i64, secs % 86_400);
    // Civil date from days since 1970 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let day = doy - (153 * mp + 2) / 5 + 1;
    Some([year as u16, month as u16, day as u16, (rest / 3600) as u16, (rest % 3600 / 60) as u16])
}

/// German: "14.12.26 - 16:33", the way the game's list of saves shows a date.
/// English: "2026-12-14 16:33", which cannot be misread. By the game's language.
pub fn game_date(time: SystemTime) -> Option<String> {
    local_time(time).map(|[y, mo, d, h, mi]| match sims4friends_lang::of_game() {
        sims4friends_lang::Language::German => format!("{d:02}.{mo:02}.{:02} - {h:02}:{mi:02}", y % 100),
        sims4friends_lang::Language::English => format!("{y}-{mo:02}-{d:02} {h:02}:{mi:02}"),
    })
}

/// Gives up a console that Windows opened only for this program (double click
/// on a Windows that ignores the manifest's console policy). A console
/// somebody else uses stays.
pub fn leave_own_console() {
    #[cfg(windows)]
    {
        let mut list = [0u32; 2];
        // SAFETY: the list has room for the two entries announced.
        unsafe {
            if win::GetConsoleProcessList(list.as_mut_ptr(), 2) == 1 {
                win::FreeConsole();
                // The handles of input, output and errors went with it. Left in
                // place, every program started from here would fail.
                for which in [-10i32, -11, -12] {
                    win::SetStdHandle(which as u32, std::ptr::null_mut());
                }
            }
        }
    }
}
