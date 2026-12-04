//! Finding out whether a newer WinApps-Manager exists and installing it.
//!
//! The check reads the latest stable release of this project on GitHub, or,
//! when the "beta updates" setting is on, the newest release including beta
//! pre-releases. Nothing is downloaded without a click. Installing downloads the file that matches
//! how this copy was installed, checks the release's `SHA256SUMS` against its
//! signature (`SHA256SUMS.minisig`, made by the Release workflow with this
//! project's minisign key, whose signed comment names the release's tag) and
//! the file against those sums, and then either hands a `.deb` or `.rpm` to the
//! system's package manager (the desktop asks for the password through
//! `pkexec`) or replaces the AppImage file in place. No valid signature or
//! checksum means no install.
//!
//! The download guard, the signature check and the release-file rules follow
//! linux_util_desktop's `update.rs`, which has been through its own issues
//! (a download that stalled forever; a beta's files passing as the stable
//! release's).

use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use minisign_verify::{PublicKey, Signature};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{time, Buffers, ConnectionDetails, Connector, DefaultConnector, NextTimeout, Transport};

const REPO: &str = "acebmxer/winapps_manager";
/// Replaces the GitHub API address for the release check and lifts the
/// download address restriction, for testing against a local server. Read by
/// debug builds only; a release build always uses GitHub.
const RELEASES_URL_ENV: &str = "WAM_RELEASES_URL";
/// With `WAM_RELEASES_URL` in a debug build: a minisign public key file to check
/// the local server's signature with, instead of the project's own key. Its
/// signatures must name the release as the Release workflow's do
/// (`minisign -S -t "tag:<tag>"`).
const RELEASES_KEY_ENV: &str = "WAM_RELEASES_KEY";
const SUMS_NAME: &str = "SHA256SUMS";
const SIG_NAME: &str = "SHA256SUMS.minisig";
/// The public half of the key the Release workflow signs `SHA256SUMS` with
/// (repo secret `MINISIGN_SECRET_KEY`). The workflow checks its signature with
/// this same file before publishing. A new key pair means apps built with the
/// old public key can no longer verify updates.
const SIGNING_KEY: &str = include_str!("../minisign.pub");
/// Largest download accepted: the AppImage is well under this.
const MAX_DOWNLOAD: u64 = 1 << 30;
const MAX_NOTES: usize = 20_000;
/// A download that receives nothing at all for this long fails. A slow line
/// that keeps sending is never cut off.
const DOWNLOAD_STALL: Duration = Duration::from_secs(60);
/// How often a download waiting for data looks whether Cancel was pressed.
const CANCEL_CHECK: Duration = Duration::from_millis(250);
/// The error a download stopped by Cancel ends with.
const CANCELLED: &str = "Cancelled";
/// Set by the dev-branch release build to its beta number; a stable build has
/// none. It tells the update check which beta this copy is (a beta and the
/// stable release of one version carry the same version number).
const BETA_BUILD: Option<&str> = option_env!("WAM_BETA_BUILD");
/// Sorts a stable release above every beta of the same version.
const STABLE: u64 = u64::MAX;
/// The window listens for this event to show how far the update is.
const PROGRESS_EVENT: &str = "update-progress";

/// Set by Cancel; read by the download.
#[derive(Default)]
pub struct UpdateState {
    cancel: AtomicBool,
    running: AtomicBool,
}

#[derive(Serialize)]
pub struct Update {
    version: String,
    /// The release notes as written on GitHub (plain text, not rendered).
    notes: String,
    page: String,
    can_install: bool,
    /// How the update would be installed, or why it cannot be from here.
    note: String,
}

/// A release's place in time: version numbers, then beta number (`STABLE` for
/// a stable release).
type Rank = ((u64, u64, u64), u64);

#[derive(Debug)]
struct Release {
    /// The release's tag as published, such as `v0.2.1-beta.3`.
    tag: String,
    /// The version the release's files are named after, such as `0.2.1`.
    version: String,
    /// The tag without its `v`, such as `0.2.1` or `0.2.1-beta.3`.
    label: String,
    rank: Rank,
    notes: String,
    page: String,
    /// (file name, download address)
    assets: Vec<(String, String)>,
}

enum Method {
    AppImage(PathBuf),
    Deb,
    /// The package manager's program: `dnf` or `zypper`.
    Rpm(&'static str),
}

struct Plan {
    /// The tag of the release the files belong to.
    tag: String,
    method: Method,
    file: (String, String),
    sums: String,
    sig: String,
}

impl Plan {
    fn describe(&self) -> String {
        match &self.method {
            Method::AppImage(path) => format!("Replaces the AppImage at {}.", path.display()),
            Method::Deb => "Installs the .deb with apt-get; the desktop asks for your password.".to_string(),
            Method::Rpm(pm) => format!("Installs the .rpm with {pm}; the desktop asks for your password."),
        }
    }
}

/// `1.2.3` or `v1.2.3` as numbers. A pre-release or build suffix is ignored.
fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let core = text.trim().trim_start_matches('v').split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    let v = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(v)
}

/// A release tag as a `Rank`: `v0.2.1` is stable, `v0.2.1-beta.3` is beta 3,
/// any other pre-release suffix sorts below every beta.
fn parse_release(tag: &str) -> Option<Rank> {
    let version = parse_version(tag)?;
    let tag = tag.trim().trim_start_matches('v');
    let beta = match tag.split_once('-') {
        None => STABLE,
        Some((_, pre)) => pre.strip_prefix("beta.").and_then(|n| n.split('+').next()).and_then(|n| n.parse().ok()).unwrap_or(0),
    };
    Some((version, beta))
}

/// The running app's `Rank` from its version and its beta build number, if any.
fn running_rank(version: &str, beta: Option<&str>) -> Option<Rank> {
    let version = parse_version(version)?;
    Some((version, beta.and_then(|n| n.parse().ok()).unwrap_or(STABLE)))
}

/// The running app's version as shown: `0.2.1`, or `0.2.1-beta.3` for a beta build.
fn running_label(version: &str, beta: Option<&str>) -> String {
    match beta.and_then(|n| n.parse::<u64>().ok()) {
        Some(n) => format!("{version}-beta.{n}"),
        None => version.to_string(),
    }
}

fn config_builder() -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    ureq::Agent::config_builder().user_agent(format!("winapps-manager/{}", env!("CARGO_PKG_VERSION")))
}

/// For the release check and the small checksum files: all of it within 20 s.
fn agent() -> ureq::Agent {
    config_builder().timeout_global(Some(Duration::from_secs(20))).build().into()
}

/// For the update file itself. A big file on a slow line has no overall time
/// limit, so every wait for data goes through `WaitGuard`: it fails after
/// `stall` with nothing received, and as soon as `cancelled` says so.
fn download_agent(cancelled: Cancelled, stall: Duration) -> ureq::Agent {
    let config =
        config_builder().timeout_connect(Some(Duration::from_secs(15))).timeout_recv_response(Some(Duration::from_secs(30))).build();
    ureq::Agent::with_parts(config, DefaultConnector::new().chain(WaitGuard { cancelled, stall }), DefaultResolver::default())
}

/// Says whether the download should stop now.
type Cancelled = Arc<dyn Fn() -> bool + Send + Sync>;

/// Wraps each connection a download makes (TLS included) in `Guarded`.
struct WaitGuard {
    cancelled: Cancelled,
    stall: Duration,
}

impl std::fmt::Debug for WaitGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaitGuard").field("stall", &self.stall).finish_non_exhaustive()
    }
}

impl Connector<Box<dyn Transport>> for WaitGuard {
    type Out = Guarded;

    fn connect(&self, _: &ConnectionDetails, chained: Option<Box<dyn Transport>>) -> Result<Option<Guarded>, ureq::Error> {
        Ok(chained.map(|inner| Guarded { inner, cancelled: self.cancelled.clone(), stall: self.stall }))
    }
}

/// A connection whose reads wait in short steps, so a blocked read can be
/// given up when Cancel is pressed or nothing arrives for `stall`. ureq on its
/// own waits for the body's data with no limit (issue #29).
struct Guarded {
    inner: Box<dyn Transport>,
    cancelled: Cancelled,
    stall: Duration,
}

impl std::fmt::Debug for Guarded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Guarded").field("inner", &self.inner).field("stall", &self.stall).finish_non_exhaustive()
    }
}

impl Transport for Guarded {
    fn buffers(&mut self) -> &mut dyn Buffers {
        self.inner.buffers()
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        self.inner.transmit_output(amount, timeout)
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        let started = Instant::now();
        // ureq's own limit for this step (the response headers), if it has one.
        let limit = timeout.not_zero().map(|d| *d);
        loop {
            if (self.cancelled)() {
                // Not `Interrupted`: readers take that as "try again".
                return Err(std::io::Error::other(CANCELLED).into());
            }
            let waited = started.elapsed();
            let left = match limit {
                Some(limit) if waited >= limit => return Err(ureq::Error::Timeout(timeout.reason)),
                Some(limit) => limit - waited,
                None => Duration::MAX,
            };
            if waited >= self.stall {
                let message = format!("nothing was received for {} s", self.stall.as_secs());
                return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, message).into());
            }
            let step = left.min(CANCEL_CHECK).min(self.stall - waited);
            match self.inner.await_input(NextTimeout { after: time::Duration::Exact(step), reason: timeout.reason }) {
                // The step ran out with nothing read; nothing was lost, so wait again.
                Err(ureq::Error::Timeout(_)) => continue,
                other => return other,
            }
        }
    }

    fn is_open(&mut self) -> bool {
        self.inner.is_open()
    }

    fn is_tls(&self) -> bool {
        self.inner.is_tls()
    }
}

/// The release check's address, and whether it is the test override.
fn releases_url(beta: bool) -> (String, bool) {
    releases_url_from(std::env::var(RELEASES_URL_ENV).ok(), cfg!(debug_assertions), beta)
}

fn releases_url_from(override_url: Option<String>, debug_build: bool, beta: bool) -> (String, bool) {
    match override_url {
        Some(url) if debug_build && !url.is_empty() => (url, true),
        // `latest` never returns a pre-release; the list does.
        _ if beta => (format!("https://api.github.com/repos/{REPO}/releases?per_page=30"), false),
        _ => (format!("https://api.github.com/repos/{REPO}/releases/latest"), false),
    }
}

/// Files may only come from this repo's own release `tag` (unless testing).
/// A beta and the stable release of one version have files of the same names,
/// so the tag in the address is what keeps one from passing as the other.
fn download_allowed(url: &str, tag: &str, overridden: bool) -> bool {
    overridden || url.starts_with(&format!("https://github.com/{REPO}/releases/download/{tag}/"))
}

fn release_from(doc: &serde_json::Value, overridden: bool) -> Result<Release, String> {
    let tag = doc["tag_name"].as_str().ok_or("The release has no tag")?.trim();
    let rank = parse_release(tag).ok_or_else(|| format!("Cannot read the release version {tag}"))?;
    let ((major, minor, patch), _) = rank;
    let assets = doc["assets"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|a| Some((a["name"].as_str()?.to_string(), a["browser_download_url"].as_str()?.to_string())))
                .filter(|(_, url)| download_allowed(url, tag, overridden))
                .collect()
        })
        .unwrap_or_default();
    Ok(Release {
        tag: tag.to_string(),
        version: format!("{major}.{minor}.{patch}"),
        label: tag.trim_start_matches('v').to_string(),
        rank,
        notes: doc["body"].as_str().unwrap_or("").chars().take(MAX_NOTES).collect(),
        page: doc["html_url"].as_str().unwrap_or("").to_string(),
        assets,
    })
}

/// The newest release of the chosen channel: the latest stable one, or the
/// newest of all (betas included) when `beta` is set.
fn fetch_release(beta: bool) -> Result<Release, String> {
    let (url, overridden) = releases_url(beta);
    let mut response = agent()
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("Could not check for updates: {e}"))?;
    let text = response.body_mut().read_to_string().map_err(|e| format!("Could not read the release information: {e}"))?;
    let doc: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("Unexpected release information: {e}"))?;
    let release = match doc.as_array() {
        None => release_from(&doc, overridden)?,
        Some(list) => newest(list, overridden)?,
    };
    stable_channel_check(&release, beta)?;
    Ok(release)
}

/// The newest published release in GitHub's list of releases.
fn newest(list: &[serde_json::Value], overridden: bool) -> Result<Release, String> {
    list.iter()
        .filter(|d| d["draft"].as_bool() != Some(true))
        .filter_map(|d| release_from(d, overridden).ok())
        .max_by_key(|r| r.rank)
        .ok_or_else(|| "No releases were found".to_string())
}

/// With beta versions off, only a stable release is offered, even if the
/// reply for the latest release names a beta.
fn stable_channel_check(release: &Release, beta: bool) -> Result<(), String> {
    if beta || release.rank.1 == STABLE {
        Ok(())
    } else {
        Err(format!("The latest release is reported as {}, a beta, while beta versions are off. Nothing is offered.", release.label))
    }
}

fn find_in_path(program: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(program)).find(|p| p.is_file())
}

fn install_method() -> Result<Method, String> {
    if let Some(path) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file()) {
        return Ok(Method::AppImage(path));
    }
    let exe = std::env::current_exe().map_err(|e| format!("Cannot find the running app: {e}"))?;
    if !exe.starts_with("/usr/") {
        return Err("This copy was not installed from a release file, so it cannot update itself.".to_string());
    }
    if find_in_path("pkexec").is_none() {
        return Err("pkexec is not installed, so the app cannot ask for the password to install a package.".to_string());
    }
    if find_in_path("apt-get").is_some() {
        Ok(Method::Deb)
    } else if find_in_path("dnf").is_some() {
        Ok(Method::Rpm("dnf"))
    } else if find_in_path("zypper").is_some() {
        Ok(Method::Rpm("zypper"))
    } else {
        Err("No supported package manager (apt-get, dnf or zypper) was found.".to_string())
    }
}

fn plan(release: &Release) -> Result<Plan, String> {
    if std::env::consts::ARCH != "x86_64" {
        return Err("Releases are built for x86_64 only.".to_string());
    }
    let method = install_method()?;
    if let Method::AppImage(path) = &method {
        appimage_folder_writable(path)?;
    }
    let v = &release.version;
    let name = match &method {
        Method::AppImage(_) => format!("winapps-manager_{v}_amd64.AppImage"),
        Method::Deb => format!("winapps-manager_{v}_amd64.deb"),
        Method::Rpm(_) => format!("winapps-manager-{v}-1.x86_64.rpm"),
    };
    let (file, sums, sig) = release_files(release, &name)?;
    Ok(Plan { tag: release.tag.clone(), method, file, sums, sig })
}

/// The new AppImage is written next to the running one and renamed over it,
/// so its folder must be one this user can write to (not `/opt`, say).
fn appimage_folder_writable(appimage: &Path) -> Result<(), String> {
    let dir = appimage.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let writable = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes())
        .is_ok_and(|c| unsafe { libc::access(c.as_ptr(), libc::W_OK | libc::X_OK) } == 0);
    if writable {
        Ok(())
    } else {
        Err(format!(
            "This AppImage is in {}, which you cannot write to, so it cannot replace itself. Download the new version from the release page.",
            dir.display()
        ))
    }
}

/// The release's file `name` (name, address) and the addresses of its
/// `SHA256SUMS` and the signature. A release without either cannot be checked.
fn release_files(release: &Release, name: &str) -> Result<((String, String), String, String), String> {
    let v = &release.label;
    let find = |wanted: &str| release.assets.iter().find(|(n, _)| n == wanted).cloned();
    let file = find(name).ok_or_else(|| format!("Release {v} has no {name}."))?;
    let sums = find(SUMS_NAME).ok_or_else(|| format!("Release {v} has no {SUMS_NAME}, so the download cannot be checked."))?;
    let sig = find(SIG_NAME).ok_or_else(|| format!("Release {v} has no {SIG_NAME}, so the download cannot be checked."))?;
    Ok((file, sums.1, sig.1))
}

/// The hash `sums` (the `sha256sum` format) lists for `name`.
fn expected_hash(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*');
        (file == name && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hash.to_ascii_lowercase())
    })
}

/// The minisign public key file release signatures are checked with: the
/// project's own, or in a debug build pointed at a local server, the file
/// named by `WAM_RELEASES_KEY` when it is set.
fn signing_key() -> Result<String, String> {
    match std::env::var(RELEASES_KEY_ENV).ok().filter(|k| !k.is_empty()) {
        Some(path) if releases_url(false).1 => std::fs::read_to_string(&path).map_err(|e| format!("Could not read {path}: {e}")),
        _ => Ok(SIGNING_KEY.to_string()),
    }
}

/// Checks that `sig` (the text of a `.minisig` file) is a signature of `sums`
/// by `key` (the text of a minisign public key file), made for release `tag`:
/// its signed ("trusted") comment must be `tag:<tag>`, as the Release workflow
/// writes it. Without that, a beta's validly signed files could pass as the
/// stable release of the same version. Only the prehashed signatures current
/// minisign makes are accepted.
fn check_signature(key: &str, sums: &[u8], sig: &str, tag: &str) -> Result<(), String> {
    let key = PublicKey::decode(key).map_err(|e| format!("The release signing key is unreadable: {e}"))?;
    let sig = Signature::decode(sig).map_err(|e| format!("{SIG_NAME} is not a minisign signature: {e}. Nothing was installed."))?;
    key.verify(sums, &sig, false)
        .map_err(|e| format!("{SUMS_NAME} is not signed with this project's release key ({e}). Nothing was installed."))?;
    let signed_for = sig.trusted_comment().trim();
    if signed_for == format!("tag:{tag}") {
        Ok(())
    } else {
        Err(format!("{SUMS_NAME} is not signed for release {tag} (its signature says \"{signed_for}\"). Nothing was installed."))
    }
}

/// Tells the window how the update is going (one line of plain text).
fn tell(app: &AppHandle, text: &str) {
    let _ = app.emit(PROGRESS_EVENT, text);
}

/// Downloads `url` to `dest`, reporting progress in tenths when the size is known.
/// `dest` must not exist yet: it is created exclusively, so a file or link put
/// there beforehand is never written through. Stops when Cancel is pressed.
fn download(progress: &dyn Fn(&str), state: &Arc<UpdateState>, url: &str, dest: &Path) -> Result<(), String> {
    let cancelled: Cancelled = {
        let state = state.clone();
        Arc::new(move || state.cancel.load(Ordering::SeqCst))
    };
    // A download that ended because Cancel was pressed says so, not what the connection reported.
    let failed = |e: &dyn std::fmt::Display| {
        if state.cancel.load(Ordering::SeqCst) {
            CANCELLED.to_string()
        } else {
            format!("Download failed: {e}")
        }
    };
    let mut response = download_agent(cancelled, DOWNLOAD_STALL).get(url).call().map_err(|e| failed(&e))?;
    let total = response.body().content_length();
    let mut reader = response.body_mut().with_config().limit(MAX_DOWNLOAD).reader();
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dest)
        .map_err(|e| format!("Could not write {}: {e}", dest.display()))?;
    let (mut done, mut reported) = (0u64, 0u64);
    let mut buf = [0u8; 64 * 1024];
    loop {
        if state.cancel.load(Ordering::SeqCst) {
            return Err(CANCELLED.to_string());
        }
        let n = reader.read(&mut buf).map_err(|e| failed(&e))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| format!("Could not write {}: {e}", dest.display()))?;
        done += n as u64;
        if let Some(total) = total.filter(|t| *t > 0) {
            let tenth = done * 10 / total;
            if tenth > reported {
                reported = tenth;
                progress(&format!("Downloading… {}%", tenth * 10));
            }
        }
    }
    file.flush().map_err(|e| format!("Could not write {}: {e}", dest.display()))
}

/// Downloads the plan's file into `dest_dir` and checks it against the
/// release's checksums, whose signature is checked with `key` (a minisign
/// public key file's text). Returns the verified file's path.
fn fetch_verified(
    progress: &dyn Fn(&str),
    state: &Arc<UpdateState>,
    key: &str,
    plan: &Plan,
    dest_dir: &Path,
    file_name: &str,
) -> Result<PathBuf, String> {
    let (name, url) = &plan.file;
    let fetch_text = |url: &str, what: &str| {
        progress(&format!("Downloading {what}…"));
        agent().get(url).call().and_then(|mut r| r.body_mut().read_to_string()).map_err(|e| format!("Could not download {what}: {e}"))
    };
    let sums = fetch_text(&plan.sums, SUMS_NAME)?;
    let sig = fetch_text(&plan.sig, SIG_NAME)?;
    check_signature(key, sums.as_bytes(), &sig, &plan.tag)?;
    let expected = expected_hash(&sums, name).ok_or_else(|| format!("{SUMS_NAME} does not list {name}."))?;
    progress("Downloading…");
    let dest = dest_dir.join(file_name);
    if let Err(e) = download(progress, state, url, &dest) {
        let _ = std::fs::remove_file(&dest);
        return Err(e);
    }
    progress("Checking the download…");
    let actual = crate::guest_update::sha256_file(&dest)?;
    if actual != expected {
        let _ = std::fs::remove_file(&dest);
        return Err(format!("The download does not match its checksum (expected {expected}, got {actual}). Nothing was installed."));
    }
    Ok(dest)
}

/// A private (mode 0700) folder for the download, removed afterwards. The file
/// is installed as root, so nobody else may be able to swap it after the check.
struct Scratch(PathBuf);

impl Scratch {
    fn create(app: &AppHandle) -> Result<Self, String> {
        let base = app.path().app_cache_dir().map_err(|e| format!("No cache directory: {e}"))?;
        std::fs::create_dir_all(&base).map_err(|e| format!("Could not create {}: {e}", base.display()))?;
        Self::new_in(&base)
    }

    /// A new private folder inside `base`. Created exclusively under a fresh
    /// name, so nothing another user put in `base` can be reused or followed.
    fn new_in(base: &Path) -> Result<Self, String> {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
        let mut last = None;
        for n in 0..16 {
            let dir = base.join(format!(".winapps-manager-update-{}-{stamp}-{n}", std::process::id()));
            match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => return Ok(Scratch(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
                Err(e) => return Err(format!("Could not create {}: {e}", dir.display())),
            }
        }
        Err(format!("Could not create a folder in {}: {}", base.display(), last.map(|e| e.to_string()).unwrap_or_default()))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Puts the verified AppImage over the running one. The download goes to a
/// private folder next to it (same filesystem, so the rename is atomic) and the
/// running copy keeps working until the app is restarted.
fn replace_appimage(progress: &dyn Fn(&str), state: &Arc<UpdateState>, key: &str, plan: &Plan, target: &Path) -> Result<(), String> {
    let dir = target.parent().ok_or("The AppImage has no folder")?;
    let scratch = Scratch::new_in(dir)?;
    let staged = fetch_verified(progress, state, key, plan, &scratch.0, &plan.file.0)?;
    if state.cancel.load(Ordering::SeqCst) {
        return Err(CANCELLED.to_string());
    }
    std::fs::metadata(target)
        .map(|m| m.permissions().mode() & 0o777 | 0o755)
        .and_then(|mode| std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(mode)))
        .and_then(|_| std::fs::rename(&staged, target))
        .map_err(|e| format!("Could not replace {}: {e}", target.display()))
}

/// The command that installs `file` as root, asking for the password in the
/// desktop's own dialog. `reinstall` is for a file with the same package
/// version as the installed one (a newer beta of the same version, or its
/// stable release): a plain install would do nothing and still succeed.
fn package_command(method: &Method, file: &Path, reinstall: bool) -> Command {
    let mut cmd = Command::new("pkexec");
    match method {
        Method::Deb => {
            cmd.args(["env", "DEBIAN_FRONTEND=noninteractive", "apt-get", "install", "-y"]);
            if reinstall {
                cmd.arg("--reinstall");
            }
        }
        Method::Rpm("zypper") => {
            cmd.args(["zypper", "--non-interactive", "install", "--allow-unsigned-rpm"]);
            if reinstall {
                cmd.arg("--force");
            }
        }
        _ => {
            cmd.args(["dnf", if reinstall { "reinstall" } else { "install" }, "-y"]);
        }
    }
    cmd.arg(file);
    cmd.stdin(std::process::Stdio::null());
    cmd
}

/// What the person is told when the package manager failed.
fn package_failure(code: Option<i32>, output: &str) -> String {
    match code {
        // pkexec: 126 is "the password dialog was dismissed", 127 "not allowed".
        Some(126) => "The password was not given, so nothing was installed.".to_string(),
        Some(127) => "This account is not allowed to install packages, so nothing was installed.".to_string(),
        _ => {
            let text: String = output.trim().chars().rev().take(600).collect::<Vec<_>>().into_iter().rev().collect();
            format!("The package manager failed: {text}")
        }
    }
}

fn run_update(app: &AppHandle, state: &Arc<UpdateState>, version: &str) -> Result<(), String> {
    let installed = app.package_info().version.to_string();
    let progress = |text: &str| tell(app, text);
    progress("Checking the latest release…");
    let release = fetch_release(crate::settings::beta_updates(app))?;
    if release.label != version {
        return Err(format!("Version {} is now the latest, not {version}. Check for updates again.", release.label));
    }
    if running_rank(&installed, BETA_BUILD).is_some_and(|have| have >= release.rank) {
        return Err("This copy is already up to date".to_string());
    }
    let plan = plan(&release)?;
    let key = signing_key()?;
    if state.cancel.load(Ordering::SeqCst) {
        return Err(CANCELLED.to_string());
    }
    match &plan.method {
        Method::AppImage(target) => replace_appimage(&progress, state, &key, &plan, target),
        method => {
            let scratch = Scratch::create(app)?;
            let file = fetch_verified(&progress, state, &key, &plan, &scratch.0, &plan.file.0)?;
            if state.cancel.load(Ordering::SeqCst) {
                return Err(CANCELLED.to_string());
            }
            progress("Installing… the desktop asks for your password");
            let out = package_command(method, &file, release.version == installed)
                .output()
                .map_err(|e| format!("Could not start the package manager: {e}"))?;
            if out.status.success() {
                Ok(())
            } else {
                Err(package_failure(
                    out.status.code(),
                    &format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
                ))
            }
        }
    }
}

/// The version this copy is.
#[tauri::command]
pub fn app_version(app: AppHandle) -> String {
    running_label(&app.package_info().version.to_string(), BETA_BUILD)
}

/// The newest release of the chosen channel when it is newer than the running app, else `None`.
#[tauri::command]
pub async fn check_update(app: AppHandle) -> Result<Option<Update>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let release = fetch_release(crate::settings::beta_updates(&app))?;
        let current = running_rank(&app.package_info().version.to_string(), BETA_BUILD).ok_or("Cannot read the app version")?;
        if release.rank <= current {
            return Ok(None);
        }
        let (can_install, note) = match plan(&release) {
            Ok(p) => (true, p.describe()),
            Err(e) => (false, e),
        };
        Ok(Some(Update { version: release.label, notes: release.notes, page: release.page, can_install, note }))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Installs release `version`. Progress goes to the window as `update-progress`
/// events. The new version runs after the app is started again.
#[tauri::command]
pub async fn install_update(app: AppHandle, state: State<'_, Arc<UpdateState>>, version: String) -> Result<(), String> {
    let state = state.inner().clone();
    if state.running.swap(true, Ordering::SeqCst) {
        return Err("An update is already being installed".to_string());
    }
    state.cancel.store(false, Ordering::SeqCst);
    let result = tauri::async_runtime::spawn_blocking({
        let (app, state) = (app.clone(), state.clone());
        move || run_update(&app, &state, &version)
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    state.running.store(false, Ordering::SeqCst);
    match &result {
        Ok(()) => crate::applog::record(&app, "Updated the app"),
        Err(e) => crate::applog::record(&app, &format!("Update failed: {e}")),
    }
    result
}

/// Stops the download that is running.
#[tauri::command]
pub fn cancel_update(state: State<'_, Arc<UpdateState>>) {
    state.cancel.store(true, Ordering::SeqCst);
}

/// Opens one of this project's pages (GitHub) in the browser. Nothing else is opened.
#[tauri::command]
pub fn open_project_page(url: String) -> Result<(), String> {
    if !is_project_url(&url) {
        return Err("That is not one of this project's pages".to_string());
    }
    Command::new("xdg-open")
        .arg(&url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                format!("xdg-open is not installed; open {url} yourself")
            } else {
                format!("Could not open the browser: {e}")
            }
        })
}

/// An address on this project's own GitHub page.
fn is_project_url(url: &str) -> bool {
    let base = format!("https://github.com/{REPO}");
    url.strip_prefix(&base).is_some_and(|rest| {
        (rest.is_empty() || rest.starts_with('/')) && rest.chars().all(|c| c.is_ascii_alphanumeric() || "/._-?=#".contains(c))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn versions_compare_as_numbers() {
        assert_eq!(parse_version("v0.2.10"), Some((0, 2, 10)));
        assert_eq!(parse_version("1.0.0-rc1"), Some((1, 0, 0)));
        assert!(parse_version("0.10.0") > parse_version("0.9.9"));
        assert_eq!(parse_version("1.0"), None);
        assert_eq!(parse_version("1.0.0.1"), None);
        assert_eq!(parse_version("latest"), None);
    }

    #[test]
    fn releases_are_read_from_their_tags() {
        let doc = |tag: &str| serde_json::json!({"tag_name": tag});
        assert!(release_from(&doc("v0.2.1"), false).is_ok());
        let beta = release_from(&doc("v0.2.1-beta.3"), false).unwrap();
        assert_eq!(
            (beta.label.as_str(), beta.version.as_str()),
            ("0.2.1-beta.3", "0.2.1"),
            "files are named after the version, not the beta"
        );
        assert!(release_from(&doc("latest"), false).is_err());
        assert!(release_from(&serde_json::json!({}), false).is_err());
    }

    #[test]
    fn releases_rank_stable_above_their_betas() {
        let r = |tag: &str| parse_release(tag).unwrap();
        assert!(r("v0.2.1") > r("v0.2.1-beta.12"));
        assert!(r("v0.2.1-beta.12") > r("v0.2.1-beta.9"));
        assert!(r("v0.2.1-beta.1") > r("v0.2.0"));
        assert!(r("v0.2.1-rc1") < r("v0.2.1-beta.1"));
    }

    #[test]
    fn a_beta_build_knows_which_beta_it_is() {
        let stable = running_rank("0.2.1", None);
        let beta = running_rank("0.2.1", Some("12"));
        assert_eq!(stable, parse_release("v0.2.1"));
        assert_eq!(beta, parse_release("v0.2.1-beta.12"));
        assert!(beta < stable, "the stable release is offered to a beta of the same version");
        // An empty build variable (a stable build) is not a beta.
        assert_eq!(running_rank("0.2.1", Some("")), stable);
        assert_eq!(running_label("0.2.1", Some("12")), "0.2.1-beta.12");
        assert_eq!(running_label("0.2.1", Some("")), "0.2.1");
        assert_eq!(running_label("0.2.1", None), "0.2.1");
    }

    #[test]
    fn the_newest_release_wins_and_a_draft_is_skipped() {
        let doc = |tag: &str, draft: bool| serde_json::json!({"tag_name": tag, "draft": draft});
        let list = serde_json::json!([doc("v0.2.1-beta.3", false), doc("v0.2.1", true), doc("v0.2.1-beta.2", false), doc("v0.2.0", false)]);
        assert_eq!(newest(list.as_array().unwrap(), false).unwrap().label, "0.2.1-beta.3");
        assert!(newest(&[], false).is_err());
    }

    #[test]
    fn stable_channel_offers_no_beta() {
        let release = |tag: &str| release_from(&serde_json::json!({"tag_name": tag}), false).unwrap();
        assert!(stable_channel_check(&release("v0.3.4"), false).is_ok());
        assert!(stable_channel_check(&release("v0.3.4-beta.2"), true).is_ok());
        let err = stable_channel_check(&release("v0.3.4-beta.2"), false).unwrap_err();
        assert!(err.contains("0.3.4-beta.2"), "{err}");
    }

    #[test]
    fn checksum_lines() {
        let hash = "a".repeat(64);
        let sums = format!("{hash}  one.deb\n{}  *two.rpm\nshort  three\n", "B".repeat(64));
        assert_eq!(expected_hash(&sums, "one.deb"), Some(hash));
        assert_eq!(expected_hash(&sums, "two.rpm"), Some("b".repeat(64)));
        assert_eq!(expected_hash(&sums, "three"), None);
        assert_eq!(expected_hash(&sums, "missing"), None);
        assert_eq!(expected_hash(&sums, "one"), None);
    }

    #[test]
    fn only_this_repos_releases_download() {
        let ok = format!("https://github.com/{REPO}/releases/download/v1.0.0/x.deb");
        assert!(download_allowed(&ok, "v1.0.0", false));
        assert!(!download_allowed("https://github.com/other/repo/releases/download/v1.0.0/x.deb", "v1.0.0", false));
        assert!(!download_allowed("http://example.com/x.deb", "v1.0.0", false));
        assert!(download_allowed("http://127.0.0.1:1/x.deb", "v1.0.0", true));
    }

    /// A reply that points a stable release's files at one of its betas (same
    /// file names, each validly signed) leaves the stable release with no files
    /// it can be installed from.
    #[test]
    fn files_of_another_release_are_not_taken() {
        let deb = "winapps-manager_0.3.1_amd64.deb";
        let at = |tag: &str, n: &str| serde_json::json!({"name": n, "browser_download_url": format!("https://github.com/{REPO}/releases/download/{tag}/{n}")});
        let assets = |tag: &str| serde_json::json!([at(tag, deb), at(tag, SUMS_NAME), at(tag, SIG_NAME)]);
        let real = serde_json::json!({"tag_name": "v0.3.1", "assets": assets("v0.3.1")});
        assert!(release_files(&release_from(&real, false).unwrap(), deb).is_ok());
        let swapped = serde_json::json!({"tag_name": "v0.3.1", "assets": assets("v0.3.1-beta.1")});
        let err = release_files(&release_from(&swapped, false).unwrap(), deb).unwrap_err();
        assert!(err.contains(deb), "{err}");
    }

    #[test]
    fn appimage_in_a_folder_the_user_cannot_write_is_not_installable() {
        let dir = std::env::temp_dir().join(format!("wam-appimage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let appimage = dir.join("winapps-manager.AppImage");
        std::fs::write(&appimage, b"").unwrap();
        assert_eq!(appimage_folder_writable(&appimage), Ok(()));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let result = appimage_folder_writable(&appimage);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        // Root can write anywhere, so the check cannot fail there.
        if unsafe { libc::geteuid() } != 0 {
            assert!(result.unwrap_err().contains("cannot write to"));
        }
    }

    #[test]
    fn release_builds_ignore_the_test_address() {
        let address = "http://127.0.0.1:1/releases/latest";
        let local = Some(address.to_string());
        let github = format!("https://api.github.com/repos/{REPO}/releases/latest");
        let list = format!("https://api.github.com/repos/{REPO}/releases?per_page=30");
        assert_eq!(releases_url_from(local.clone(), false, false), (github.clone(), false));
        assert_eq!(releases_url_from(local.clone(), false, true), (list.clone(), false));
        assert_eq!(releases_url_from(local.clone(), true, false), (address.to_string(), true));
        assert_eq!(releases_url_from(local.clone(), true, true), (address.to_string(), true));
        assert_eq!(releases_url_from(Some(String::new()), true, false), (github.clone(), false));
        assert_eq!(releases_url_from(None, true, true), (list, false));
        assert_eq!(releases_url_from(None, true, false), (github, false));
    }

    #[test]
    fn the_release_files_are_named_as_the_release_workflow_names_them() {
        // The Release and Build workflows both build the files through this one action.
        let workflow = include_str!("../../.github/actions/build-packages/action.yml");
        for name in
            ["winapps-manager_${version}_amd64.deb", "winapps-manager-${version}-1.x86_64.rpm", "winapps-manager_${version}_amd64.AppImage"]
        {
            assert!(workflow.contains(name), "the build-packages action no longer makes {name}");
        }
    }

    #[test]
    fn only_this_projects_pages_are_opened() {
        for ok in [
            "https://github.com/acebmxer/winapps_manager",
            "https://github.com/acebmxer/winapps_manager/releases/tag/v0.1.0",
            "https://github.com/acebmxer/winapps_manager/issues/new?template=bug_report.md",
            "https://github.com/acebmxer/winapps_manager/blob/main/LICENSE",
        ] {
            assert!(is_project_url(ok), "{ok}");
        }
        for bad in [
            "https://github.com/acebmxer/winapps_manager_evil",
            "https://github.com/acebmxer/winapps_manager.evil.com",
            "https://github.com/other/repo",
            "http://github.com/acebmxer/winapps_manager",
            "https://github.com/acebmxer/winapps_manager/ x",
            "https://github.com/acebmxer/winapps_manager/;rm",
            "file:///etc/passwd",
            "",
        ] {
            assert!(!is_project_url(bad), "{bad}");
        }
    }

    #[test]
    fn a_dismissed_password_dialog_is_said_plainly() {
        assert!(package_failure(Some(126), "").contains("password was not given"));
        assert!(package_failure(Some(127), "").contains("not allowed"));
        let long = "x".repeat(2000) + "THE END";
        let text = package_failure(Some(100), &long);
        assert!(text.ends_with("THE END") && text.len() < 700);
    }

    #[test]
    fn the_package_command_asks_for_the_password_with_pkexec() {
        let args = |m: &Method, reinstall: bool| {
            let c = package_command(m, Path::new("/tmp/x.pkg"), reinstall);
            std::iter::once(c.get_program()).chain(c.get_args()).map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>()
        };
        assert_eq!(
            args(&Method::Deb, false),
            ["pkexec", "env", "DEBIAN_FRONTEND=noninteractive", "apt-get", "install", "-y", "/tmp/x.pkg"]
        );
        assert_eq!(args(&Method::Rpm("dnf"), false), ["pkexec", "dnf", "install", "-y", "/tmp/x.pkg"]);
        assert_eq!(args(&Method::Rpm("zypper"), false)[..3], ["pkexec", "zypper", "--non-interactive"]);
    }

    #[test]
    fn a_file_with_the_installed_package_version_is_reinstalled() {
        // Every beta of a version has the same package version as the one
        // before it: a plain install says "already installed" and does nothing.
        let args = |m: &Method| {
            let c = package_command(m, Path::new("/tmp/x.pkg"), true);
            std::iter::once(c.get_program()).chain(c.get_args()).map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>()
        };
        assert_eq!(
            args(&Method::Deb),
            ["pkexec", "env", "DEBIAN_FRONTEND=noninteractive", "apt-get", "install", "-y", "--reinstall", "/tmp/x.pkg"]
        );
        assert_eq!(args(&Method::Rpm("dnf")), ["pkexec", "dnf", "reinstall", "-y", "/tmp/x.pkg"]);
        assert!(args(&Method::Rpm("zypper")).contains(&"--force".to_string()));
    }

    // Made with minisign 0.11 (Ubuntu 24.04, as the Release workflow uses):
    // `minisign -G -W`, then `minisign -S` on TEST_SUMS.
    const TEST_KEY: &str =
        "untrusted comment: minisign public key D642377EC38CC1F1\nRWTxwYzDfjdC1rHDmfq4zP3g82ShmlHIck1ghjGRh1m5CgQbAsqhuAf6\n";
    const OTHER_KEY: &str =
        "untrusted comment: minisign public key 63D659FA7FE86C55\nRWRVbOh/+lnWY+vHAWmG1rrUctVDLoApco1drR72hDZ1SbWSuzS5jqS6\n";
    const TEST_SUMS: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  linux_util_desktop_9.9.9_amd64.deb\n";
    const TEST_SIG: &str = "untrusted comment: signature from minisign secret key\n\
RUTxwYzDfjdC1ihDjZ4RspJ+UYMRjxUZJuGceLMeRjj3fb2hUDEl1nZZ8C7MTZIG+iqDqWkzCSkJSk5kHJNuHR05XIRJM8G4twY=\n\
trusted comment: timestamp:1792404970\tfile:SUMS\thashed\n\
fzp9YfNPf0p6vwOIvK0zXwTKcRAgXx7TSH2DBfRUOO9eQhpM4ah5pauiaFCRI0uJne2peK2dM9PPRPPr+8eqAg==\n";
    // Made as the Release workflow signs (minisign 0.11, Ubuntu 24.04):
    // `minisign -G -W`, then `minisign -S -t "tag:v9.9.9"` on TEST_SUMS.
    const TAG_KEY: &str =
        "untrusted comment: minisign public key A5E3E8DA127A013A\nRWQ6AXoS2ujjpaWOIbsAg4s8JfF/0nqfcloAWlI+FGAsH3h00byCLxYn\n";
    const TAG_SIG: &str = "untrusted comment: signature from minisign secret key\n\
RUQ6AXoS2ujjpVgtOwUoyHNqPMn3bJGWe+pfVVB5j9RM5mUkE8/6I1eTkH8aPD6JOtjShrLHqZcqb7BUBQgYk9oetPUF5j3QsA0=\n\
trusted comment: tag:v9.9.9\n\
uS0V7oVjd+6Ux4y09D6Kdj7oQjipl0Ac50lrU/NNlz0w0qzkQUetRNJMGAgmnK7VgxU7vQoiFxrSF618IiwgAg==\n";

    // A release signed for real (minisign 0.11): `minisign -G -W`, a file holding
    // "the new version of the app", its SHA256SUMS, and
    // `minisign -S -t "tag:v9.9.9"` on those.
    const RELEASE_KEY: &str =
        "untrusted comment: minisign public key D12654259AEA34A7\nRWSnNOqaJVQm0adE7TWFbse4iIJCrNubZA93gTJpxaPi9EhmI7SAoLky\n";
    const RELEASE_SUMS: &str = "a0ee7a15cdf9b9d7d7151b3076a2d4b6119a15bba8b92833c9c293295799b04c  winapps-manager_9.9.9_amd64.AppImage\n";
    const RELEASE_SIG: &str = "untrusted comment: signature from minisign secret key\nRUSnNOqaJVQm0YS8ZLJDqvV6+6UGaTsFGSd08NmzBDHJuPbfPn0uvUda2P5IMuFQnb71WdaMOCzMzFUpcKuvRUHlnFTFBW0kFQ4=\ntrusted comment: tag:v9.9.9\n4tGbaTrePv7YIf/qAJl/XANWJ+peYix/+qn3gG9TGE8Kcq/oPeXr/mJQHhOEzJnXYBrcbcybkM1iYqYMtyGVDg==\n";
    const RELEASE_FILE: &[u8] = b"the new version of the app";
    const RELEASE_NAME: &str = "winapps-manager_9.9.9_amd64.AppImage";

    /// A local server that sends each of `files` (path, bytes) to anyone who asks.
    fn serve_files(files: Vec<(&'static str, Vec<u8>)>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut conn) = conn else { return };
                let mut request = Vec::new();
                let mut byte = [0u8; 1];
                while !request.ends_with(b"\r\n\r\n") && conn.read(&mut byte).unwrap_or(0) == 1 {
                    request.push(byte[0]);
                }
                let line = String::from_utf8_lossy(&request).lines().next().unwrap_or("").to_string();
                let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                let found = files.iter().find(|(p, _)| *p == path);
                let _ = match found {
                    Some((_, body)) => write!(conn, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())
                        .and_then(|_| conn.write_all(body)),
                    None => write!(conn, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                };
            }
        });
        format!("http://{addr}")
    }

    fn release_plan(base: &str, tag: &str, target: &Path) -> Plan {
        Plan {
            tag: tag.to_string(),
            method: Method::AppImage(target.to_path_buf()),
            file: (RELEASE_NAME.to_string(), format!("{base}/file")),
            sums: format!("{base}/sums"),
            sig: format!("{base}/sig"),
        }
    }

    fn release_server(file: &[u8]) -> String {
        serve_files(vec![("/file", file.to_vec()), ("/sums", RELEASE_SUMS.as_bytes().to_vec()), ("/sig", RELEASE_SIG.as_bytes().to_vec())])
    }

    /// A folder holding an "installed" AppImage with the given content.
    fn installed(name: &str, content: &[u8]) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("wam-install-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("WinApps-Manager.AppImage");
        std::fs::write(&target, content).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700)).unwrap();
        (dir, target)
    }

    fn quiet(_: &str) {}

    #[test]
    fn a_signed_release_replaces_the_appimage() {
        let (dir, target) = installed("ok", b"the old version");
        let plan = release_plan(&release_server(RELEASE_FILE), "v9.9.9", &target);
        let state = Arc::new(UpdateState::default());
        let told = std::sync::Mutex::new(Vec::new());
        replace_appimage(&|t| told.lock().unwrap().push(t.to_string()), &state, RELEASE_KEY, &plan, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), RELEASE_FILE);
        assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o111, 0o111, "still runnable");
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 1, "no download left behind: {names:?}");
        let told = told.lock().unwrap();
        assert!(told.iter().any(|t| t.contains("Checking the download")), "{told:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_download_that_is_not_what_was_signed_changes_nothing() {
        let (dir, target) = installed("tampered", b"the old version");
        let plan = release_plan(&release_server(b"the new version of the app, but changed"), "v9.9.9", &target);
        let err = replace_appimage(&quiet, &Arc::new(UpdateState::default()), RELEASE_KEY, &plan, &target).unwrap_err();
        assert!(err.contains("does not match its checksum"), "{err}");
        assert_eq!(std::fs::read(&target).unwrap(), b"the old version");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no download left behind");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn files_signed_by_another_key_or_for_another_release_are_refused() {
        let (dir, target) = installed("badsig", b"the old version");
        let base = release_server(RELEASE_FILE);
        let state = Arc::new(UpdateState::default());
        let err = replace_appimage(&quiet, &state, OTHER_KEY, &release_plan(&base, "v9.9.9", &target), &target).unwrap_err();
        assert!(err.contains("not signed with this project's release key"), "{err}");
        let err = replace_appimage(&quiet, &state, RELEASE_KEY, &release_plan(&base, "v9.9.8", &target), &target).unwrap_err();
        assert!(err.contains("not signed for release v9.9.8"), "{err}");
        assert_eq!(std::fs::read(&target).unwrap(), b"the old version");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_checksum_list_without_the_file_is_refused() {
        let (dir, target) = installed("unlisted", b"the old version");
        let mut plan = release_plan(&release_server(RELEASE_FILE), "v9.9.9", &target);
        plan.file.0 = "winapps-manager_9.9.9_amd64.deb".to_string();
        let err = replace_appimage(&quiet, &Arc::new(UpdateState::default()), RELEASE_KEY, &plan, &target).unwrap_err();
        assert!(err.contains("does not list"), "{err}");
        assert_eq!(std::fs::read(&target).unwrap(), b"the old version");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cancel_before_the_download_stops_it() {
        let (dir, target) = installed("cancel", b"the old version");
        let plan = release_plan(&release_server(RELEASE_FILE), "v9.9.9", &target);
        let state = Arc::new(UpdateState::default());
        state.cancel.store(true, Ordering::SeqCst);
        let err = replace_appimage(&quiet, &state, RELEASE_KEY, &plan, &target).unwrap_err();
        assert_eq!(err, CANCELLED);
        assert_eq!(std::fs::read(&target).unwrap(), b"the old version");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn signed_sums_are_accepted() {
        assert_eq!(check_signature(TAG_KEY, TEST_SUMS.as_bytes(), TAG_SIG, "v9.9.9"), Ok(()));
    }

    #[test]
    fn changed_sums_wrong_key_or_bad_signature_are_refused() {
        let changed = TEST_SUMS.replacen('a', "b", 1);
        assert!(check_signature(TAG_KEY, changed.as_bytes(), TAG_SIG, "v9.9.9").is_err());
        assert!(check_signature(OTHER_KEY, TEST_SUMS.as_bytes(), TAG_SIG, "v9.9.9").is_err());
        assert!(check_signature(TEST_KEY, changed.as_bytes(), TEST_SIG, "v9.9.9").is_err());
        assert!(check_signature(TAG_KEY, TEST_SUMS.as_bytes(), "", "v9.9.9").is_err());
        assert!(check_signature(TAG_KEY, TEST_SUMS.as_bytes(), "not a signature", "v9.9.9").is_err());
    }

    /// A valid signature made for another release, or one that names no
    /// release (minisign's default comment), is refused.
    #[test]
    fn signature_for_another_release_is_refused() {
        let err = check_signature(TAG_KEY, TEST_SUMS.as_bytes(), TAG_SIG, "v9.9.9-beta.1").unwrap_err();
        assert!(err.contains("not signed for release v9.9.9-beta.1") && err.contains("\"tag:v9.9.9\""), "{err}");
        let err = check_signature(TEST_KEY, TEST_SUMS.as_bytes(), TEST_SIG, "v9.9.9").unwrap_err();
        assert!(err.contains("not signed for release v9.9.9"), "{err}");
    }

    #[test]
    fn the_built_in_key_is_readable() {
        assert!(PublicKey::decode(SIGNING_KEY).is_ok());
    }

    #[test]
    fn release_without_a_signature_cannot_be_installed() {
        let asset = |n: &str| serde_json::json!({"name": n, "browser_download_url": format!("https://github.com/{REPO}/releases/download/v9.9.9/{n}")});
        let deb = "winapps-manager_9.9.9_amd64.deb";
        let unsigned = serde_json::json!({"tag_name": "v9.9.9", "assets": [asset(deb), asset(SUMS_NAME)]});
        let err = release_files(&release_from(&unsigned, false).unwrap(), deb).unwrap_err();
        assert!(err.contains(SIG_NAME), "{err}");
        let signed = serde_json::json!({"tag_name": "v9.9.9", "assets": [asset(deb), asset(SUMS_NAME), asset(SIG_NAME)]});
        let (file, sums, sig) = release_files(&release_from(&signed, false).unwrap(), deb).unwrap();
        assert_eq!(file.0, deb);
        assert!(sums.ends_with(SUMS_NAME) && sig.ends_with(SIG_NAME));
    }

    /// A local server for one request: it sends headers for a `total`-byte
    /// body, then `chunks` of bytes `gap` apart, then holds the connection open
    /// without sending anything more until the test ends. Returns its address.
    fn server(total: usize, chunks: Vec<usize>, gap: Duration) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            while !request.ends_with(b"\r\n\r\n") && conn.read(&mut byte).unwrap() == 1 {
                request.push(byte[0]);
            }
            write!(conn, "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\n\r\n").unwrap();
            for n in chunks {
                std::thread::sleep(gap);
                conn.write_all(&vec![b'x'; n]).unwrap();
                conn.flush().unwrap();
            }
            std::thread::sleep(Duration::from_secs(60));
        });
        format!("http://{addr}/file")
    }

    /// Reads all of `url` with the download agent on a thread. Gives up after
    /// 10 s, so a download that blocks for good fails the test instead of
    /// hanging it. Returns how long the read took and its result.
    fn fetch(url: String, cancelled: Cancelled, stall: Duration) -> (Duration, std::io::Result<Vec<u8>>) {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let started = Instant::now();
            let result = download_agent(cancelled, stall).get(&url).call().map_err(ureq::Error::into_io).and_then(|mut r| {
                let mut body = Vec::new();
                r.body_mut().with_config().limit(MAX_DOWNLOAD).reader().read_to_end(&mut body).map(|_| body)
            });
            let _ = tx.send((started.elapsed(), result));
        });
        rx.recv_timeout(Duration::from_secs(10)).expect("the download was still blocked after 10 s")
    }

    fn never() -> Cancelled {
        Arc::new(|| false)
    }

    #[test]
    fn download_that_stops_sending_fails() {
        let url = server(1_000_000, vec![1000], Duration::ZERO);
        let (took, result) = fetch(url, never(), Duration::from_secs(1));
        let err = result.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut, "{err}");
        assert!(err.to_string().contains("nothing was received for 1 s"), "{err}");
        assert!(took < Duration::from_secs(3), "took {took:?}");
    }

    #[test]
    fn cancel_stops_a_download_waiting_for_data() {
        let url = server(1_000_000, vec![1000], Duration::ZERO);
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (set, read) = (flag.clone(), flag.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            set.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let (took, result) = fetch(url, Arc::new(move || read.load(std::sync::atomic::Ordering::SeqCst)), DOWNLOAD_STALL);
        assert_eq!(result.unwrap_err().to_string(), CANCELLED);
        assert!(took < Duration::from_secs(2), "took {took:?}");
    }

    /// The stall limit is for a gap with nothing received, not for the whole
    /// download: this one takes four times the limit and still finishes.
    #[test]
    fn slow_download_that_keeps_sending_finishes() {
        let url = server(1000, vec![100; 10], Duration::from_millis(400));
        let (took, result) = fetch(url, never(), Duration::from_secs(1));
        assert_eq!(result.unwrap().len(), 1000);
        assert!(took >= Duration::from_secs(4), "took {took:?}");
    }
}
