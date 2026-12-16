//! Fetching a file over HTTPS with what Windows brings along (WinHTTP): its
//! certificates and its proxy settings. Nothing else of the launcher uses the internet.

use std::io;

fn failed(text: impl Into<String>) -> io::Error {
    io::Error::other(text.into())
}

/// Host, port, path and whether it is HTTPS.
fn parts(url: &str) -> Option<(&str, u16, String, bool)> {
    let (rest, secure) = match url.strip_prefix("https://") {
        Some(rest) => (rest, true),
        None => (url.strip_prefix("http://")?, false),
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = match host.split_once(':') {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (host, if secure { 443 } else { 80 }),
    };
    (!host.is_empty()).then(|| (host, port, format!("/{path}"), secure))
}

/// The content of `url`, at most `limit` bytes. `on_part` hears how many bytes
/// are there and ends the transfer by returning false.
pub fn get(url: &str, limit: u64, on_part: &mut dyn FnMut(u64) -> bool) -> io::Result<Vec<u8>> {
    let parts = parts(url).ok_or_else(|| failed(format!("not an address: {url}")))?;
    let mut body = Vec::new();
    fetch(parts, &mut |part| {
        body.extend_from_slice(part);
        if body.len() as u64 > limit {
            return Err(failed("the answer is too long"));
        }
        match on_part(body.len() as u64) {
            true => Ok(()),
            false => Err(io::Error::new(io::ErrorKind::Interrupted, "stopped")),
        }
    })?;
    Ok(body)
}

#[cfg(windows)]
fn fetch((host, port, path, secure): (&str, u16, String, bool), take: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Networking::WinHttp::*;

    struct Handle(*mut c_void);
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: opened by WinHTTP (see `handle`) and closed only here.
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
    fn handle(h: *mut c_void) -> io::Result<Handle> {
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Handle(h))
    }
    fn ok(result: i32) -> io::Result<()> {
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain([0]).collect() };
    let (agent, host, verb, path) = (wide("Sims4Friends"), wide(host), wide("GET"), wide(&path));
    let flags = if secure { WINHTTP_FLAG_SECURE } else { 0 };
    // SAFETY: all strings end with 0 and, like the buffers, live until the end
    // of the function; the handles are closed in reverse order.
    // Redirects are followed, but never from HTTPS to HTTP (the default).
    unsafe {
        let session = handle(WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, null(), null(), 0))?;
        ok(WinHttpSetTimeouts(session.0, 10_000, 10_000, 10_000, 15_000))?;
        let connection = handle(WinHttpConnect(session.0, host.as_ptr(), port, 0))?;
        let request = handle(WinHttpOpenRequest(connection.0, verb.as_ptr(), path.as_ptr(), null(), null(), null(), flags))?;
        ok(WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0))?;
        ok(WinHttpReceiveResponse(request.0, null_mut()))?;
        let (mut status, mut size) = (0u32, 4u32);
        let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        ok(WinHttpQueryHeaders(request.0, what, null(), (&raw mut status).cast(), &mut size, null_mut()))?;
        if status != 200 {
            return Err(failed(format!("the server answers {status}")));
        }
        let mut part = vec![0u8; 64 * 1024];
        loop {
            let mut n = 0u32;
            ok(WinHttpReadData(request.0, part.as_mut_ptr().cast(), part.len() as u32, &mut n))?;
            if n == 0 {
                return Ok(());
            }
            take(&part[..n as usize])?;
        }
    }
}

#[cfg(not(windows))]
fn fetch(_: (&str, u16, String, bool), _: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
    Err(failed("updates are only looked for on Windows"))
}

#[test]
fn addresses_are_taken_apart() {
    assert_eq!(parts("https://github.com/a/b?c=1"), Some(("github.com", 443, "/a/b?c=1".into(), true)));
    assert_eq!(parts("http://127.0.0.1:8080"), Some(("127.0.0.1", 8080, "/".into(), false)));
    assert_eq!(parts("ftp://x/"), None);
    assert_eq!(parts("https:///x"), None);
}
