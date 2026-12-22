//! Updates from the GitHub releases: look for a newer version, download and verify it, replace the
//! exe files. Uses only what Windows brings along (WinHTTP, BCrypt).
//!
//! `check` and `install` block and therefore run in a background thread (see `tray`).

use crate::ui::wide;
use serde::Deserialize;
use std::io::Error as IoError;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Networking::WinHttp::*;
use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Argument for the restarted app: wait until the old instance has exited.
pub const AFTER_UPDATE_ARG: &str = "--after-update";

const LATEST_RELEASE_URL: &str = "https://api.github.com/repos/Jack0r/DisplaySwitch/releases/latest";
/// Files are only downloaded from here, whatever the answer of the API says.
const DOWNLOAD_PREFIX: &str = "https://github.com/Jack0r/DisplaySwitch/releases/download/";
const TRAY_ASSET: &str = "displayswitch.exe";
const CLI_ASSET: &str = "displayswitch-cli.exe";
/// Limits in case the server sends nonsense; the exe files are well below 1 MB.
const MAX_JSON_BYTES: usize = 4 << 20;
const MAX_EXE_BYTES: usize = 32 << 20;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    /// "sha256:…", calculated by GitHub when the file was uploaded.
    digest: Option<String>,
}

/// A newer version that can be installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub version: String,
    assets: Vec<Asset>,
}

/// Asks GitHub for the latest release. `None` if it is not newer than this version.
pub fn check() -> Result<Option<Update>, String> {
    newer_release(&download(LATEST_RELEASE_URL, MAX_JSON_BYTES)?, CURRENT_VERSION)
}

fn newer_release(json: &[u8], current: &str) -> Result<Option<Update>, String> {
    let release: Release = serde_json::from_slice(json).map_err(|e| format!("Unexpected answer from GitHub: {e}"))?;
    let version = release.tag_name.trim_start_matches('v');
    let latest = parse_version(version).ok_or_else(|| format!("Unexpected version on GitHub: {version}"))?;
    if Some(latest) <= parse_version(current) {
        return Ok(None);
    }
    Ok(Some(Update { version: version.to_string(), assets: release.assets }))
}

fn parse_version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.split('.').map(|p| p.parse().ok());
    let version = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(version)
}

/// Downloads and verifies all files first and only then replaces them. `exe` is the running tray
/// app; the command line version next to it is updated as well if it is there.
pub fn install(update: &Update, exe: &Path) -> Result<(), String> {
    let mut files = Vec::new();
    for (name, target) in targets(exe) {
        let asset = asset(update, name)?;
        let data = download(&asset.browser_download_url, MAX_EXE_BYTES)?;
        verify(asset, &data)?;
        files.push((target, data));
    }
    replace(&files)
}

/// Which release file replaces which local one. The tray app may have been renamed by the user.
fn targets(exe: &Path) -> Vec<(&'static str, PathBuf)> {
    let mut targets = vec![(TRAY_ASSET, exe.to_path_buf())];
    let cli = exe.with_file_name(CLI_ASSET);
    if cli.exists() {
        targets.push((CLI_ASSET, cli));
    }
    targets
}

fn asset<'a>(update: &'a Update, name: &str) -> Result<&'a Asset, String> {
    let asset = update.assets.iter().find(|a| a.name == name);
    let asset = asset.ok_or_else(|| format!("The release does not contain {name}."))?;
    if !asset.browser_download_url.starts_with(DOWNLOAD_PREFIX) {
        return Err(format!("Unexpected download address for {name}."));
    }
    Ok(asset)
}

/// Protects against incomplete or damaged downloads. Without a checksum nothing is installed.
fn verify(asset: &Asset, data: &[u8]) -> Result<(), String> {
    let expected = asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:"));
    let expected = expected.ok_or_else(|| format!("GitHub reports no checksum for {}.", asset.name))?;
    if data.len() as u64 != asset.size || !sha256(data)?.eq_ignore_ascii_case(expected) {
        return Err(format!("The downloaded file {} is damaged (wrong checksum).", asset.name));
    }
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// Windows does not allow overwriting a running exe, but renaming it is fine. The old files stay as
/// `*.old` until the new version has started. If anything fails, everything is as before.
fn replace(files: &[(PathBuf, Vec<u8>)]) -> Result<(), String> {
    let result = files
        .iter()
        .try_for_each(|(target, data)| {
            std::fs::write(with_suffix(target, ".new"), data).map_err(|e| write_error(target, &e))
        })
        .and_then(|_| swap(files));
    if result.is_err() {
        for (target, _) in files {
            let _ = std::fs::remove_file(with_suffix(target, ".new"));
        }
    }
    result
}

fn swap(files: &[(PathBuf, Vec<u8>)]) -> Result<(), String> {
    for (i, (target, _)) in files.iter().enumerate() {
        let old = with_suffix(target, ".old");
        // `rename` replaces a leftover *.old file.
        let result = std::fs::rename(target, &old).and_then(|_| {
            std::fs::rename(with_suffix(target, ".new"), target).inspect_err(|_| {
                let _ = std::fs::rename(&old, target);
            })
        });
        if let Err(e) = result {
            for (done, _) in &files[..i] {
                let _ = std::fs::rename(with_suffix(done, ".old"), done);
            }
            return Err(write_error(target, &e));
        }
    }
    Ok(())
}

fn write_error(path: &Path, e: &IoError) -> String {
    format!("{} cannot be replaced: {e}", path.display())
}

/// Removes the files of the previous version. Without an update there are none.
pub fn remove_old_files(exe: &Path) {
    for (_, target) in targets(exe) {
        let _ = std::fs::remove_file(with_suffix(&target, ".old"));
    }
}

/// Starts the new version; the caller must then exit.
pub fn restart(exe: &Path) -> Result<(), String> {
    std::process::Command::new(exe)
        .arg(AFTER_UPDATE_ARG)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("The update is installed but could not be started: {e}"))
}

// ---------------------------------------------------------------------------------------------
// Windows calls from here on.

/// Closes a WinHTTP handle automatically.
struct Handle(*mut core::ffi::c_void);

impl Handle {
    fn new(raw: *mut core::ffi::c_void) -> Result<Handle, String> {
        if raw.is_null() { Err(connection_error()) } else { Ok(Handle(raw)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn connection_error() -> String {
    let code = IoError::last_os_error().raw_os_error().unwrap_or(0);
    format!("No connection to GitHub (error {code}).")
}

/// Splits a URL into (https?, host, port, path).
fn split_url(url: &str) -> Option<(bool, &str, u16, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    let secure = match scheme {
        "https" => true,
        "http" => false,
        _ => return None,
    };
    let (host, path) = rest.split_at(rest.find('/')?);
    match host.split_once(':') {
        Some((host, port)) => Some((secure, host, port.parse().ok()?, path)),
        None => Some((secure, host, if secure { 443 } else { 80 }, path)),
    }
}

/// GET request. Redirects are followed (GitHub uses them for downloads), but by default WinHTTP
/// never goes from https to http.
fn download(url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let (secure, host, port, path) = split_url(url).ok_or_else(|| format!("Invalid address: {url}"))?;
    let check = |ok: i32| if ok == 0 { Err(connection_error()) } else { Ok(()) };
    unsafe {
        // GitHub requires a user agent.
        let agent = wide(&format!("DisplaySwitch/{CURRENT_VERSION}"));
        let session = Handle::new(WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, null(), null(), 0))?;
        check(WinHttpSetTimeouts(session.0, 10_000, 10_000, 30_000, 30_000))?;
        let connection = Handle::new(WinHttpConnect(session.0, wide(host).as_ptr(), port, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            wide("GET").as_ptr(),
            wide(path).as_ptr(),
            null(),
            null(),
            null(),
            if secure { WINHTTP_FLAG_SECURE } else { 0 },
        ))?;
        check(WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0))?;
        check(WinHttpReceiveResponse(request.0, null_mut()))?;

        let mut status = 0u32;
        let mut size = size_of::<u32>() as u32;
        check(WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&raw mut status).cast(),
            &mut size,
            null_mut(),
        ))?;
        if status != 200 {
            return Err(format!("GitHub answered with error {status}."));
        }

        let mut data = Vec::new();
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0;
            check(WinHttpReadData(request.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut read))?;
            if read == 0 {
                return Ok(data);
            }
            data.extend_from_slice(&buffer[..read as usize]);
            if data.len() > max_bytes {
                return Err("The answer from GitHub is too large.".into());
            }
        }
    }
}

fn sha256(data: &[u8]) -> Result<String, String> {
    let mut hash = [0u8; 32];
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            null_mut(),
            0,
            data.as_ptr().cast_mut(),
            data.len() as u32,
            hash.as_mut_ptr(),
            hash.len() as u32,
        )
    };
    if status != 0 {
        return Err(format!("The checksum could not be calculated (error {status:#x})."));
    }
    Ok(hash.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn release(tag: &str) -> Vec<u8> {
        format!(
            r#"{{"tag_name":"{tag}","html_url":"x","assets":[{{"name":"displayswitch.exe","size":3,
            "browser_download_url":"{DOWNLOAD_PREFIX}{tag}/displayswitch.exe","digest":"sha256:{ABC_SHA256}"}}]}}"#
        )
        .into_bytes()
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ds-update-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn only_newer_versions_are_offered() {
        let version = |tag: &str| newer_release(&release(tag), "0.4.0").map(|u| u.map(|u| u.version));
        assert_eq!(version("v0.4.1"), Ok(Some("0.4.1".into())));
        // Numbers are compared, not text.
        assert_eq!(version("v0.10.0"), Ok(Some("0.10.0".into())));
        assert_eq!(version("v0.4.0"), Ok(None));
        assert_eq!(version("v0.3.9"), Ok(None));
        assert!(version("nightly").is_err());
        assert!(newer_release(b"<html>", "0.4.0").is_err());
    }

    #[test]
    fn own_version_is_valid() {
        assert!(parse_version(CURRENT_VERSION).is_some());
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
    }

    #[test]
    fn unexpected_files_are_rejected() {
        let mut update = newer_release(&release("v9.0.0"), "0.4.0").unwrap().unwrap();
        assert!(asset(&update, TRAY_ASSET).is_ok());
        assert!(asset(&update, CLI_ASSET).is_err());
        update.assets[0].browser_download_url = "https://example.com/displayswitch.exe".into();
        assert!(asset(&update, TRAY_ASSET).is_err());
    }

    #[test]
    fn checksum_and_size_are_verified() {
        let update = newer_release(&release("v9.0.0"), "0.4.0").unwrap().unwrap();
        let mut asset = update.assets[0].clone();
        assert_eq!(verify(&asset, b"abc"), Ok(()));
        assert!(verify(&asset, b"abd").is_err());
        assert!(verify(&asset, b"abcd").is_err());
        asset.digest = None;
        assert!(verify(&asset, b"abc").is_err());
    }

    #[test]
    fn files_are_replaced_and_old_ones_removed() {
        let dir = temp_dir("replace");
        let (exe, cli) = (dir.join("My Switch.exe"), dir.join(CLI_ASSET));
        std::fs::write(&exe, "old tray").unwrap();
        assert_eq!(targets(&exe).len(), 1, "no command line version there");
        std::fs::write(&cli, "old cli").unwrap();
        let targets = targets(&exe);
        assert_eq!(targets, [(TRAY_ASSET, exe.clone()), (CLI_ASSET, cli.clone())]);
        // A leftover from an earlier update does not get in the way.
        std::fs::write(with_suffix(&exe, ".old"), "very old").unwrap();

        replace(&[(exe.clone(), b"new tray".to_vec()), (cli.clone(), b"new cli".to_vec())]).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new tray");
        assert_eq!(std::fs::read(&cli).unwrap(), b"new cli");
        assert_eq!(std::fs::read(with_suffix(&exe, ".old")).unwrap(), b"old tray");
        remove_old_files(&exe);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failed_replacement_restores_everything() {
        let dir = temp_dir("rollback");
        let (exe, missing) = (dir.join("displayswitch.exe"), dir.join("missing.exe"));
        std::fs::write(&exe, "old").unwrap();
        // The second file does not exist, so moving it aside fails after the first was replaced.
        assert!(replace(&[(exe.clone(), b"new".to_vec()), (missing, b"new".to_vec())]).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn url_parts() {
        assert_eq!(split_url("https://a.b/c/d"), Some((true, "a.b", 443, "/c/d")));
        assert_eq!(split_url("http://a.b:81/"), Some((false, "a.b", 81, "/")));
        assert_eq!(split_url("ftp://a.b/"), None);
    }

    /// Real request against a small local server.
    #[test]
    fn download_over_http() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for answer in [
                "HTTP/1.1 302 Found\r\nLocation: /file\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc",
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc",
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0u8; 2048];
                let n = stream.read(&mut request).unwrap();
                assert!(String::from_utf8_lossy(&request[..n]).contains("DisplaySwitch/"), "user agent is sent");
                stream.write_all(answer.as_bytes()).unwrap();
            }
        });
        let url = format!("http://127.0.0.1:{port}/start");
        assert_eq!(download(&url, 100), Ok(b"abc".to_vec()), "follows redirects");
        assert_eq!(download(&url, 100), Err("GitHub answered with error 404.".into()));
        assert!(download(&url, 2).is_err(), "too large");
        server.join().unwrap();
        assert!(download(&url, 100).is_err(), "nobody is listening any more");
    }
}
