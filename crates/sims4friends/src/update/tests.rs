use super::*;
use ed25519_dalek::{Signer, SigningKey};
use std::collections::HashMap;
use std::io::Write;
use std::net::TcpListener;

impl Release {
    pub fn example(version: &str, news: &str) -> Release {
        Release {
            program: "sims4friends".into(),
            version: version.into(),
            news: BTreeMap::from([("en".into(), news.into()), ("de".into(), format!("DE {news}"))]),
            zip_size: 4_000_000,
            zip_sha256: String::new(),
            exe_size: 0,
            exe_sha256: String::new(),
        }
    }
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

fn secret(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}

fn zip_with(exe: &[u8]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let files: [(&str, &[u8]); 4] =
        [(EXE_IN_ZIP, exe), ("Sims4Friends/LICENSE.txt", b"license"), ("Sims4Friends/sub/x.txt", b"no"), ("elsewhere.txt", b"no")];
    for (name, bytes) in files {
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn manifest(version: &str, zip: &[u8], exe: &[u8]) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "program": "sims4friends", "version": version, "news": { "en": "New", "fr": "Nouveau" },
        "zip_size": zip.len(), "zip_sha256": sha256_hex(zip), "exe_size": exe.len(), "exe_sha256": sha256_hex(exe),
    }))
    .unwrap()
}

fn listed(tag: &str, draft: bool, files: &[&str]) -> serde_json::Value {
    let assets: Vec<_> = files.iter().map(|f| serde_json::json!({ "name": f })).collect();
    serde_json::json!({ "tag_name": tag, "draft": draft, "prerelease": true, "assets": assets })
}

/// A web server for these tests; whoever signs with `secret(1)` is believed.
fn server(files: HashMap<String, Vec<u8>>) -> Place {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = Vec::new();
            let mut part = [0; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut part) {
                    Ok(n) if n > 0 => request.extend_from_slice(&part[..n]),
                    _ => break,
                }
            }
            let request = String::from_utf8_lossy(&request).into_owned();
            let path = request.split(' ').nth(1).unwrap_or_default();
            let (status, body) = files.get(path).map_or(("404 Not Found", &b""[..]), |b| ("200 OK", b));
            let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = stream.write_all(body);
        }
    });
    Place { list: format!("{base}/list"), files: format!("{base}/files"), keys: vec![secret(1).verifying_key()] }
}

const ALL: [&str; 2] = [MANIFEST, SIGNATURE];

/// Version 0.9.0 with `exe`, its file signed by `signer`.
fn release(signer: &SigningKey, exe: &[u8], served_zip: &[u8]) -> HashMap<String, Vec<u8>> {
    let facts = manifest("0.9.0", &zip_with(exe), exe);
    let list = [listed("v0.4.0", false, &ALL), listed("v0.9.0", false, &ALL), listed("v1.0.0", true, &ALL), listed("v0.9.5", false, &[]), listed("v2/../x", false, &ALL)];
    HashMap::from([
        ("/list".into(), serde_json::to_vec(&list).unwrap()),
        (format!("/files/v0.9.0/{SIGNATURE}"), hex(&signer.sign(&facts).to_bytes()).into_bytes()),
        (format!("/files/v0.9.0/{MANIFEST}"), facts),
        ("/files/v0.9.0/Sims4Friends-0.9.0.zip".into(), served_zip.to_vec()),
    ])
}

#[cfg(windows)]
#[test]
fn the_newest_signed_release_is_found_and_fetched() {
    let exe = vec![7u8; 300_000];
    let place = server(release(&secret(1), &exe, &zip_with(&exe)));
    let found = place.newer_than("0.5.1").unwrap().expect("a newer one");
    assert_eq!((found.version.as_str(), found.news()), ("0.9.0", "New"));
    assert!(place.newer_than("0.9.0").unwrap().is_none());
    assert!(place.newer_than("0.10.0").unwrap().is_none());
    let mut seen = 0;
    let fetched = place.fetch(&found, &mut |n| { seen = n; true }).unwrap().expect("fetched");
    assert_eq!(fetched.program, exe);
    assert_eq!(fetched.beside, vec![("LICENSE.txt".to_owned(), b"license".to_vec())], "only files right next to the program");
    assert_eq!(seen, found.zip_size);
    assert!(place.fetch(&found, &mut |_| false).unwrap().is_none(), "stopped by the player");
}

#[cfg(windows)]
#[test]
fn the_release_of_one_version_is_found_for_who_joins_a_host() {
    let exe = b"program".to_vec();
    let place = server(release(&secret(1), &exe, &zip_with(&exe)));
    let found = place.exactly("0.9.0").unwrap();
    assert!(found.is_program(&sha256_hex(&exe).to_uppercase()) && !found.is_program(&sha256_hex(b"another")));
    assert!(place.exactly("0.4.0").is_err(), "listed, but its files are not there");
    // A version from the network does not become an address.
    assert!(place.exactly("0.9.0/../x").unwrap_err().to_string().contains("is not a version"));
}

#[cfg(windows)]
#[test]
fn nothing_from_somebody_else_is_taken() {
    let exe = b"program".to_vec();
    let place = server(release(&secret(2), &exe, &zip_with(&exe)));
    assert!(place.newer_than("0.5.1").unwrap_err().to_string().contains("not from the project"));
    // Signed, but the zip was exchanged: for one of the same size, then for a longer one.
    for other in [b"prograM".to_vec(), vec![1; 100_000]] {
        let mut zip = zip_with(&other);
        if other.len() == exe.len() {
            zip.resize(zip_with(&exe).len(), 0);
        } else {
            zip.extend_from_slice(&[0; 100]);
        }
        let place = server(release(&secret(1), &exe, &zip));
        let found = place.newer_than("0.5.1").unwrap().unwrap();
        assert!(place.fetch(&found, &mut |_| true).is_err());
    }
    // No internet, or the list is not there.
    assert!(server(HashMap::new()).newer_than("0.5.1").is_err());
}

#[test]
fn a_signed_file_counts_only_for_its_own_version() {
    let place = Place { list: String::new(), files: String::new(), keys: vec![secret(1).verifying_key()] };
    let sign = |m: &[u8]| hex(&secret(1).sign(m).to_bytes()).into_bytes();
    let old = manifest("0.4.0", b"", b"");
    assert!(place.read(&old, &sign(&old), "0.4.0").is_ok());
    assert!(place.read(&old, &sign(&old), "0.9.0").is_err(), "an old release as a new one");
    let mut changed = old.clone();
    *changed.last_mut().unwrap() = b' ';
    assert!(place.read(&changed, &sign(&old), "0.4.0").is_err());
    assert!(place.read(&old, b"abc", "0.4.0").is_err());
    let other = String::from_utf8(old).unwrap().replace("sims4friends", "something").into_bytes();
    assert!(place.read(&other, &sign(&other), "0.4.0").is_err());
}

#[test]
fn every_line_of_the_key_file_is_a_key() {
    for line in KEYS.lines().filter(|l| !l.starts_with('#')) {
        assert!(key(line).is_some(), "{line}");
    }
    assert!(is_version("0.5.2") && !is_version("0.5.x") && !is_version("1/../2") && !is_version("") && !is_version("1."));
}

#[test]
fn a_program_that_does_not_start_is_taken_back() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("sims4friends.exe");
    std::fs::write(&exe, b"old").unwrap();
    let release = Release { exe_sha256: sha256_hex(b"no program"), ..Release::example("0.9.0", "") };
    let fetched = |program: &[u8]| Fetched { program: program.to_vec(), beside: vec![("LICENSE.txt".into(), b"new".to_vec())] };
    assert!(install(&exe, &release, &fetched(b"no program"), &[], &start).is_err());
    assert!(install(&exe, &release, &fetched(b"something else"), &[], &start).is_err());
    assert_eq!(std::fs::read(&exe).unwrap(), b"old");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn the_files_next_to_the_program_are_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("sims4friends.exe");
    std::fs::write(dir.path().join("LICENSE.txt"), b"old").unwrap();
    put_beside(&exe, &[("LICENSE.txt".into(), b"new".to_vec()), ("THIRD-PARTY.txt".into(), b"libs".to_vec())]);
    assert_eq!(std::fs::read(dir.path().join("LICENSE.txt")).unwrap(), b"new");
    assert_eq!(std::fs::read(dir.path().join("THIRD-PARTY.txt")).unwrap(), b"libs");
}

#[test]
fn only_plain_names_are_taken_from_the_zip() {
    for ok in ["LICENSE.txt", "Clean up after testing.cmd", "..txt"] {
        assert!(is_plain_name(ok), "{ok}");
    }
    for bad in ["", ".", "..", "a/b.txt", "..\\x.txt", "C:x.txt"] {
        assert!(!is_plain_name(bad), "{bad}");
    }
}

#[cfg(windows)]
#[test]
#[ignore = "asks GitHub; run by hand"]
fn the_real_list_can_be_read() {
    let project = env!("CARGO_PKG_REPOSITORY");
    let name = project.strip_prefix("https://github.com/").unwrap();
    let list = http::get(&format!("https://api.github.com/repos/{name}/releases?per_page=20"), 5_000_000, &mut |_| true).unwrap();
    let list: Vec<Listed> = serde_json::from_slice(&list).unwrap();
    let newest = list.iter().find(|r| !r.draft).expect("a release");
    let zip = newest.assets.iter().find(|a| a.name.ends_with(".zip")).expect("its zip");
    // Goes through a redirect to another server.
    let zip = http::get(&format!("{project}/releases/download/{}/{}", newest.tag_name, zip.name), MAX_SIZE, &mut |_| true).unwrap();
    println!("{}: {} bytes, {}", newest.tag_name, zip.len(), sha256_hex(&zip));
    assert!(zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap().by_name(EXE_IN_ZIP).is_ok());
}
