//! Dima kernel updates for the HIQ desktop app.
//
// The update contract is Dima's own npm release channel, not an invented HIQ
// version scheme:
//
// - `crates/dim-cli/src/update.rs`: alpha builds follow the `alpha` dist-tag
//   of `dimcode-alpha`, and the native payload comes from the per-platform
//   package (`dimcode-darwin-arm64`, `dimcode-linux-x64`, ...).
// - npm's package metadata supplies the tarball URL and SHA-512 `integrity`.
// - Dima's app server advertises `daemon.shutdown.ifIdle`; the bridge asks for
//   that shutdown before switching daemons, so a running turn is never killed.
//
// HIQ installs a verified payload under
// `~/Library/Application Support/Dima/updates/versions/<version>` and switches
// the `current` symlink atomically. The running daemon keeps its old inode; the
// next bridge start observes the version mismatch and swaps the daemon only
// when it is idle. This is the same install-beside-live-then-switch shape as
// Dima's staged updater, adapted to a bundled desktop app.

use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use gpui::Global;
use sha2::{Digest, Sha512};

const ALPHA_PACKAGE: &str = "dimcode-alpha";
const REGISTRY_MIRROR: &str = "https://registry.npmmirror.com";
const REGISTRY_OFFICIAL: &str = "https://registry.npmjs.org";
const CHECK_TIMEOUT: Duration = Duration::from_secs(8);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const MAX_METADATA_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_UNPACKED_BYTES: u64 = 700 * 1024 * 1024;

/// App-wide handle. `None` means this process has no Dima binary to update
/// (for example a bare test binary); the Settings controls then stay hidden.
pub struct UpdaterState(pub Option<Updater>);

impl Global for UpdaterState {}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Available,
    Downloading,
    Ready,
    Updating,
}

#[derive(Clone, Debug)]
pub enum UpdaterEvent {
    StatusChanged(UpdateStatus),
    Progress {
        downloaded: u64,
        total: u64,
    },
    UpToDate,
    Installed {
        version: String,
    },
    Failed(String),
    #[cfg(unix)]
    QuitAndInstall,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub notes: Option<String>,
}

#[derive(Clone, Debug)]
struct Offer {
    version: String,
    tarball: String,
    integrity: String,
}

struct StagedUpdate {
    version: String,
    directory: PathBuf,
    notes: Option<String>,
}

pub struct Updater {
    status: Arc<Mutex<UpdateStatus>>,
    staged: Arc<Mutex<Option<StagedUpdate>>>,
    offer: Arc<Mutex<Option<Offer>>>,
    history: Arc<Mutex<Vec<Release>>>,
    current_version: Arc<Mutex<Option<String>>>,
    current_bin: PathBuf,
    install_root: PathBuf,
    checking: Arc<AtomicBool>,
    explicit_check: Arc<AtomicBool>,
    downloading: Arc<AtomicBool>,
    cancel_download: Arc<AtomicBool>,
    automatic: Arc<AtomicBool>,
    preference_path: PathBuf,
    events: mpsc::Sender<UpdaterEvent>,
    receiver: mpsc::Receiver<UpdaterEvent>,
}

impl Updater {
    pub fn init() -> Option<Self> {
        if !updates_enabled() {
            return None;
        }
        let current_bin = discover_current_binary()?;
        let install_root = update_root()?;
        fs::create_dir_all(&install_root).ok()?;
        let preference_path = install_root.join("updater.json");
        let automatic = Arc::new(AtomicBool::new(read_automatic_preference(&preference_path)));
        let (events, receiver) = mpsc::channel();
        let updater = Self {
            status: Arc::new(Mutex::new(UpdateStatus::Idle)),
            staged: Arc::new(Mutex::new(None)),
            offer: Arc::new(Mutex::new(None)),
            history: Arc::new(Mutex::new(Vec::new())),
            current_version: Arc::new(Mutex::new(None)),
            current_bin,
            install_root,
            checking: Arc::new(AtomicBool::new(false)),
            explicit_check: Arc::new(AtomicBool::new(false)),
            downloading: Arc::new(AtomicBool::new(false)),
            cancel_download: Arc::new(AtomicBool::new(false)),
            automatic,
            preference_path,
            events,
            receiver,
        };
        if updater.automatically_checks_for_updates() {
            updater.start_check(false);
        }
        Some(updater)
    }

    pub fn check_for_updates(&self) {
        self.start_check(true);
    }

    fn start_check(&self, user_initiated: bool) {
        if matches!(
            self.status(),
            UpdateStatus::Downloading | UpdateStatus::Updating
        ) {
            return;
        }
        if self
            .checking
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            if user_initiated {
                self.explicit_check.store(true, Ordering::Relaxed);
            }
            return;
        }
        self.explicit_check.store(user_initiated, Ordering::Relaxed);

        let status = self.status.clone();
        let staged = self.staged.clone();
        let offer = self.offer.clone();
        let history = self.history.clone();
        let current_version = self.current_version.clone();
        let checking = self.checking.clone();
        let explicit_check = self.explicit_check.clone();
        let automatic = self.automatic.clone();
        let install_root = self.install_root.clone();
        let cancel = self.cancel_download.clone();
        let events = self.events.clone();
        let current_bin = self.current_bin.clone();

        let spawned = std::thread::Builder::new()
            .name("hiq-dima-update-check".into())
            .spawn(move || {
                let current = probe_binary_version(&current_bin);
                let Some(current) = current else {
                    checking.store(false, Ordering::Release);
                    if explicit_check.load(Ordering::Relaxed) {
                        let _ = events.send(UpdaterEvent::Failed(
                            "无法读取当前 Dima 内核版本".to_string(),
                        ));
                    }
                    return;
                };
                *current_version
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(current.clone());

                match fetch_newer_offer(&current) {
                    Ok(Some(next)) => {
                        *offer
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(next.clone());
                        *history
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) = vec![Release {
                            version: next.version.clone(),
                            notes: next.notes().map(str::to_owned),
                        }];

                        if !explicit_check.load(Ordering::Relaxed)
                            && automatic.load(Ordering::Relaxed)
                        {
                            publish(&status, &events, UpdateStatus::Downloading);
                            match stage_and_activate(&next, &install_root, &cancel, &events) {
                                Ok(directory) => {
                                    *staged
                                        .lock()
                                        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                        Some(StagedUpdate {
                                            version: next.version.clone(),
                                            directory,
                                            notes: next.notes().map(str::to_owned),
                                        });
                                    publish(&status, &events, UpdateStatus::Ready);
                                }
                                Err(error) => {
                                    publish(&status, &events, UpdateStatus::Available);
                                    if explicit_check.load(Ordering::Relaxed) {
                                        let _ =
                                            events.send(UpdaterEvent::Failed(format!("{error:#}")));
                                    } else {
                                        eprintln!("HIQ Dima update: {error:#}");
                                    }
                                }
                            }
                        } else {
                            publish(&status, &events, UpdateStatus::Available);
                        }
                    }
                    Ok(None) => {
                        publish(&status, &events, UpdateStatus::Idle);
                        if explicit_check.load(Ordering::Relaxed) {
                            let _ = events.send(UpdaterEvent::UpToDate);
                        }
                    }
                    Err(error) => {
                        publish(&status, &events, UpdateStatus::Idle);
                        if explicit_check.load(Ordering::Relaxed) {
                            let _ = events.send(UpdaterEvent::Failed(format!("{error:#}")));
                        } else {
                            eprintln!("HIQ Dima update check: {error:#}");
                        }
                    }
                }
                checking.store(false, Ordering::Release);
            });
        if spawned.is_err() {
            self.checking.store(false, Ordering::Release);
        }
    }

    pub fn download_available_update(&self) -> bool {
        if !self.can_install() || self.status() != UpdateStatus::Available {
            return false;
        }
        if self
            .downloading
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        let Some(offer) = self
            .offer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        else {
            self.downloading.store(false, Ordering::Release);
            return false;
        };

        self.cancel_download.store(false, Ordering::Release);
        self.set_status(UpdateStatus::Downloading);

        let status = self.status.clone();
        let staged = self.staged.clone();
        let events = self.events.clone();
        let cancel = self.cancel_download.clone();
        let downloading = self.downloading.clone();
        let install_root = self.install_root.clone();
        let spawned = std::thread::Builder::new()
            .name("hiq-dima-update-download".into())
            .spawn(move || {
                let outcome = stage_and_activate(&offer, &install_root, &cancel, &events);
                let next = match outcome {
                    Ok(directory) => {
                        *staged
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                            Some(StagedUpdate {
                                version: offer.version.clone(),
                                directory,
                                notes: offer.notes().map(str::to_owned),
                            });
                        UpdateStatus::Ready
                    }
                    Err(error) => {
                        if !cancel.load(Ordering::Relaxed) {
                            let _ = events.send(UpdaterEvent::Failed(format!("{error:#}")));
                        }
                        UpdateStatus::Available
                    }
                };
                *status
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = next;
                let _ = events.send(UpdaterEvent::StatusChanged(next));
                downloading.store(false, Ordering::Release);
            });
        if spawned.is_err() {
            self.downloading.store(false, Ordering::Release);
            self.fail("could not start the Dima update download");
            return false;
        }
        true
    }

    pub fn cancel_download(&self) {
        if self.status() == UpdateStatus::Downloading {
            self.cancel_download.store(true, Ordering::Release);
        }
    }

    pub fn can_install(&self) -> bool {
        true
    }

    pub fn status(&self) -> UpdateStatus {
        *self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn available_version(&self) -> Option<String> {
        if let Some(version) = self
            .staged
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(|update| update.version.clone())
        {
            return Some(version);
        }
        self.offer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(|offer| offer.version.clone())
    }

    pub fn available_notes(&self) -> Option<String> {
        if let Some(notes) = self
            .staged
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .and_then(|update| update.notes.clone())
        {
            return Some(notes);
        }
        self.offer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .and_then(|offer| offer.notes().map(str::to_owned))
    }

    pub fn current_version(&self) -> Option<String> {
        self.current_version
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn history(&self) -> Vec<Release> {
        self.history
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn try_recv_event(&self) -> Option<UpdaterEvent> {
        self.receiver.try_recv().ok()
    }

    pub fn automatically_checks_for_updates(&self) -> bool {
        self.automatic.load(Ordering::Relaxed)
    }

    pub fn set_automatically_checks_for_updates(&self, enabled: bool) {
        if self.automatic.swap(enabled, Ordering::Relaxed) == enabled {
            return;
        }
        let path = self.preference_path.clone();
        let _ = std::thread::Builder::new()
            .name("hiq-dima-update-preference".into())
            .spawn(move || write_automatic_preference(&path, enabled));
        if enabled {
            self.start_check(false);
        }
    }

    pub fn install_available_update(&self) -> bool {
        if self.status() != UpdateStatus::Ready {
            return false;
        }
        if let Some(update) = self
            .staged
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
        {
            if let Err(error) = activate(&self.install_root, &update.version, &update.directory) {
                self.fail(format!("无法切换到新的 Dima 内核：{error:#}"));
                return false;
            }
        }
        self.set_status(UpdateStatus::Updating);
        #[cfg(unix)]
        {
            if let Some(app) = current_app_bundle() {
                if let Err(error) = relaunch_after_exit(&app) {
                    eprintln!("HIQ updater: could not schedule relaunch: {error:#}");
                }
            }
            let events = self.events.clone();
            let spawned = std::thread::Builder::new()
                .name("hiq-dima-update-handoff".into())
                .spawn(move || {
                    std::thread::sleep(Duration::from_millis(100));
                    let _ = events.send(UpdaterEvent::QuitAndInstall);
                });
            if spawned.is_err() {
                self.fail("could not start the Dima update handoff");
                return false;
            }
        }
        #[cfg(not(unix))]
        {
            let version = self
                .staged
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .as_ref()
                .map(|update| update.version.clone());
            if let Some(version) = version {
                *self
                    .staged
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                *self
                    .offer
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                *self
                    .current_version
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(version.clone());
                self.set_status(UpdateStatus::Idle);
                let _ = self.events.send(UpdaterEvent::Installed { version });
            } else {
                self.fail("staged Dima update is missing");
                return false;
            }
        }
        true
    }

    fn set_status(&self, next: UpdateStatus) {
        publish(&self.status, &self.events, next);
    }

    fn fail(&self, error: impl Into<String>) {
        self.set_status(UpdateStatus::Idle);
        let _ = self.events.send(UpdaterEvent::Failed(error.into()));
    }
}

impl Offer {
    fn notes(&self) -> Option<&'static str> {
        Some("来自 Dima 官方 npm alpha 通道。更新已验证并暂存，重启 HIQ 后生效。")
    }
}

fn publish(
    status: &Arc<Mutex<UpdateStatus>>,
    events: &mpsc::Sender<UpdaterEvent>,
    next: UpdateStatus,
) {
    let mut status = status
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if *status == next {
        return;
    }
    *status = next;
    let _ = events.send(UpdaterEvent::StatusChanged(next));
}

fn updates_enabled() -> bool {
    let is = |name: &str, value: &str| std::env::var_os(name).is_some_and(|v| v == value);
    !is("HIQ_DIMA_UPDATE_CHECK", "0")
        && !is("HIQ_DIMA_AUTOUPDATE", "0")
        && !is("DIMCODE_UPDATE_CHECK", "0")
        && !is("DIMCODE_DISABLE_AUTOUPDATE", "1")
        && !is("DIMCODE_AUTOUPDATE", "0")
}

fn registries() -> Vec<String> {
    if let Ok(registry) = std::env::var("HIQ_DIMA_REGISTRY") {
        let registry = registry.trim().trim_end_matches('/');
        if !registry.is_empty() {
            return vec![registry.to_string()];
        }
    }
    vec![REGISTRY_MIRROR.to_string(), REGISTRY_OFFICIAL.to_string()]
}

fn update_root() -> Option<PathBuf> {
    if let Some(root) = std::env::var_os("HIQ_DIMA_UPDATE_ROOT") {
        return Some(PathBuf::from(root));
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        Some(home.join("Library/Application Support/Dima/updates"))
    }
    #[cfg(windows)]
    {
        let root = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)?;
        Some(root.join("HIQ").join("dima").join("updates"))
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        Some(
            std::env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local/state"))
                .join("dima/updates"),
        )
    }
}

fn discover_current_binary() -> Option<PathBuf> {
    if let Some(bin) = std::env::var_os("HIQ_DIM_BIN").map(PathBuf::from) {
        if bin.is_file() {
            return Some(bin);
        }
    }
    if let Some(root) = update_root() {
        let managed = dim_binary_path(&root.join("current"));
        if managed.is_file() {
            return Some(managed);
        }
    }
    let executable = std::env::current_exe().ok()?.canonicalize().ok()?;
    let dir = executable.parent()?;
    let name = dim_binary_name();
    for candidate in [
        dir.join(name),
        dir.join("../Resources/bin").join(name),
        dir.join("../../Resources/bin").join(name),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn dim_binary_name() -> &'static str {
    if cfg!(windows) {
        "dimcode.exe"
    } else {
        "dimcode"
    }
}

fn dim_binary_path(root: &Path) -> PathBuf {
    root.join("bin").join(dim_binary_name())
}

fn preference_path() -> PathBuf {
    update_root()
        .unwrap_or_else(|| std::env::temp_dir().join("hiq-dima-updates"))
        .join("updater.json")
}

fn read_automatic_preference(path: &Path) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return true;
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return true;
    };
    value
        .get("automaticUpdates")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true)
}

fn write_automatic_preference(path: &Path, enabled: bool) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let value = serde_json::json!({ "automaticUpdates": enabled });
    if let Err(error) = fs::write(path, serde_json::to_vec_pretty(&value).unwrap_or_default()) {
        eprintln!("HIQ updater: could not save preference: {error}");
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PreId {
    Num(u64),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Version {
    core: [u64; 3],
    pre: Vec<PreId>,
}

fn parse_version(raw: &str) -> Option<Version> {
    let token = version_token(raw)?;
    let token = token.trim_start_matches('v');
    let main = token.split('+').next()?;
    let (core, pre) = match main.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (main, None),
    };
    let mut parts = core.split('.');
    let core = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    if parts.next().is_some() {
        return None;
    }
    let pre = pre
        .map(|pre| {
            pre.split('.')
                .filter(|part| !part.is_empty())
                .map(|part| {
                    let digits = part
                        .chars()
                        .take_while(|ch| ch.is_ascii_digit())
                        .collect::<String>();
                    if !digits.is_empty()
                        && part[digits.len()..]
                            .chars()
                            .next()
                            .is_none_or(|ch| !ch.is_ascii_alphabetic())
                    {
                        PreId::Num(digits.parse().unwrap_or(0))
                    } else {
                        PreId::Text(part.to_ascii_lowercase())
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Version { core, pre })
}

fn version_token(raw: &str) -> Option<&str> {
    raw.split_whitespace().find(|token| {
        let token = token.trim_start_matches('v');
        token.chars().next().is_some_and(|ch| ch.is_ascii_digit()) && token.contains('.')
    })
}

fn newer(current: &str, candidate: &str) -> bool {
    let Some(current) = parse_version(current) else {
        return false;
    };
    let Some(candidate) = parse_version(candidate) else {
        return false;
    };
    match candidate.core.cmp(&current.core) {
        std::cmp::Ordering::Greater => return true,
        std::cmp::Ordering::Less => return false,
        std::cmp::Ordering::Equal => {}
    }
    if current.pre.is_empty() {
        return false;
    }
    if candidate.pre.is_empty() {
        return true;
    }
    for (left, right) in candidate.pre.iter().zip(current.pre.iter()) {
        match compare_pre(left, right) {
            std::cmp::Ordering::Greater => return true,
            std::cmp::Ordering::Less => return false,
            std::cmp::Ordering::Equal => {}
        }
    }
    candidate.pre.len() > current.pre.len()
}

fn compare_pre(left: &PreId, right: &PreId) -> std::cmp::Ordering {
    match (left, right) {
        (PreId::Num(left), PreId::Num(right)) => left.cmp(right),
        (PreId::Text(left), PreId::Text(right)) => left.cmp(right),
        (PreId::Num(_), PreId::Text(_)) => std::cmp::Ordering::Less,
        (PreId::Text(_), PreId::Num(_)) => std::cmp::Ordering::Greater,
    }
}

fn same_version(left: &str, right: &str) -> bool {
    parse_version(left).is_some() && parse_version(left) == parse_version(right)
}

fn validate_version(version: &str) -> Result<()> {
    if version.is_empty()
        || version.len() > 128
        || !version
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '+'))
    {
        bail!("invalid Dima version: {version:?}");
    }
    Ok(())
}

fn probe_binary_version(bin: &Path) -> Option<String> {
    let output = Command::new(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    version_token(&text).map(str::to_owned)
}

fn native_package() -> Result<&'static str> {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Ok("dimcode-darwin-arm64")
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        Ok("dimcode-darwin-x64")
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        Ok("dimcode-linux-arm64")
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        Ok("dimcode-linux-x64")
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        Ok("dimcode-windows-arm64")
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        Ok("dimcode-windows-x64")
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "aarch64"),
        all(target_os = "windows", target_arch = "x86_64")
    )))]
    {
        bail!("Dima has no native package for this platform")
    }
}

fn fetch_newer_offer(current: &str) -> Result<Option<Offer>> {
    let mut failures = Vec::new();
    for registry in registries() {
        match fetch_latest(&registry) {
            Ok(Some(version)) if newer(current, &version) => {
                return fetch_offer(&registry, &version).map(Some);
            }
            Ok(_) => return Ok(None),
            Err(error) => failures.push(format!("{registry}: {error:#}")),
        }
    }
    Err(anyhow!(
        "all Dima registries failed:\n{}",
        failures.join("\n")
    ))
}

fn fetch_latest(registry: &str) -> Result<Option<String>> {
    let url = format!("{registry}/-/package/{ALPHA_PACKAGE}/dist-tags");
    let value = get_json(registry, &url)?;
    let Some(version) = value.get("alpha").and_then(serde_json::Value::as_str) else {
        bail!("registry has no alpha dist-tag for {ALPHA_PACKAGE}");
    };
    validate_version(version)?;
    Ok(Some(version.to_string()))
}

fn fetch_offer(registry: &str, version: &str) -> Result<Offer> {
    let package = native_package()?;
    let url = format!("{registry}/{package}/{version}");
    let value = get_json(registry, &url)?;
    let tarball = value
        .pointer("/dist/tarball")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow!("npm metadata has no tarball for {package}@{version}"))?;
    let integrity = value
        .pointer("/dist/integrity")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow!("npm metadata has no integrity for {package}@{version}"))?;
    if !tarball.starts_with("https://") {
        bail!("refusing non-HTTPS Dima tarball: {tarball}");
    }
    if !integrity.starts_with("sha512-") {
        bail!("refusing Dima tarball without a SHA-512 integrity");
    }
    Ok(Offer {
        version: version.to_string(),
        tarball: tarball.to_string(),
        integrity: integrity.to_string(),
    })
}

fn get_json(registry: &str, url: &str) -> Result<serde_json::Value> {
    let client = reqwest::blocking::Client::builder()
        .timeout(CHECK_TIMEOUT)
        .build()
        .context("build Dima registry client")?;
    let response = client
        .get(url)
        .header("accept", "application/json")
        .header(
            "user-agent",
            concat!("hiq-dima-updater/", env!("CARGO_PKG_VERSION")),
        )
        .send()
        .with_context(|| format!("request {url} from {registry}"))?
        .error_for_status()
        .with_context(|| format!("registry refused {url}"))?;
    let bytes = response
        .bytes()
        .with_context(|| format!("read registry response {url}"))?;
    if bytes.len() as u64 > MAX_METADATA_BYTES {
        bail!("registry response for {url} is implausibly large");
    }
    serde_json::from_slice(&bytes).with_context(|| format!("parse registry JSON {url}"))
}

fn stage_and_activate(
    offer: &Offer,
    install_root: &Path,
    cancel: &AtomicBool,
    events: &mpsc::Sender<UpdaterEvent>,
) -> Result<PathBuf> {
    validate_version(&offer.version)?;
    let versions = install_root.join("versions");
    let final_dir = versions.join(&offer.version);
    let final_binary = dim_binary_path(&final_dir);
    if final_binary.is_file()
        && probe_binary_version(&final_binary)
            .is_some_and(|version| same_version(&version, &offer.version))
    {
        activate(install_root, &offer.version, &final_dir)?;
        return Ok(final_dir);
    }

    let nonce = format!("{}-{}", std::process::id(), unique_nonce());
    let staging = install_root.join(".staging").join(&nonce);
    let package_dir = staging.join("package");
    let archive = staging.join("payload.tgz");
    fs::create_dir_all(&staging)
        .with_context(|| format!("create update staging {}", staging.display()))?;

    let result = (|| -> Result<()> {
        download(&offer.tarball, &archive, cancel, events)?;
        if cancel.load(Ordering::Relaxed) {
            bail!("Dima update cancelled");
        }
        verify_integrity(&archive, &offer.integrity)?;
        fs::create_dir_all(&package_dir)?;
        extract_package(&archive, &package_dir)?;
        let binary = dim_binary_path(&package_dir);
        let staged_version = probe_binary_version(&binary)
            .ok_or_else(|| anyhow!("staged Dima binary does not answer --version"))?;
        if !same_version(&staged_version, &offer.version) {
            bail!(
                "staged Dima is {staged_version}, expected {}",
                offer.version
            );
        }
        fs::create_dir_all(&versions)?;
        if final_dir.exists() {
            fs::remove_dir_all(&final_dir).with_context(|| {
                format!("replace incomplete Dima runtime {}", final_dir.display())
            })?;
        }
        fs::rename(&package_dir, &final_dir).with_context(|| {
            format!("install Dima {} at {}", offer.version, final_dir.display())
        })?;
        activate(install_root, &offer.version, &final_dir)?;
        Ok(())
    })();

    let _ = fs::remove_dir_all(&staging);
    if result.is_err() && final_dir.exists() {
        let _ = fs::remove_dir_all(&final_dir);
    }
    result.map(|()| final_dir)
}

fn download(
    url: &str,
    destination: &Path,
    cancel: &AtomicBool,
    events: &mpsc::Sender<UpdaterEvent>,
) -> Result<()> {
    let client = reqwest::blocking::Client::builder()
        .timeout(DOWNLOAD_TIMEOUT)
        .build()
        .context("build Dima download client")?;
    let mut response = client
        .get(url)
        .header(
            "user-agent",
            concat!("hiq-dima-updater/", env!("CARGO_PKG_VERSION")),
        )
        .send()
        .with_context(|| format!("download {url}"))?
        .error_for_status()
        .with_context(|| format!("download refused {url}"))?;
    let total = response.content_length().unwrap_or(0);
    if total > MAX_ARCHIVE_BYTES {
        bail!("Dima tarball is larger than the allowed {MAX_ARCHIVE_BYTES} bytes");
    }
    let mut file =
        File::create(destination).with_context(|| format!("create {}", destination.display()))?;
    let mut hasher = Sha512::new();
    let mut downloaded = 0u64;
    let mut throttle = ProgressThrottle::default();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            bail!("Dima update cancelled");
        }
        let read = response.read(&mut buffer).context("read Dima tarball")?;
        if read == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(read as u64);
        if downloaded > MAX_ARCHIVE_BYTES {
            bail!("Dima tarball exceeded the size limit while downloading");
        }
        hasher.update(&buffer[..read]);
        file.write_all(&buffer[..read])
            .context("write Dima tarball")?;
        if throttle.should_emit(downloaded, total) {
            let _ = events.send(UpdaterEvent::Progress { downloaded, total });
        }
    }
    if downloaded == 0 {
        bail!("Dima tarball was empty");
    }
    if total > 0 && downloaded != total {
        bail!("Dima tarball ended at {downloaded} of {total} bytes");
    }
    let digest = hasher.finalize();
    let encoded = base64::engine::general_purpose::STANDARD.encode(digest);
    let combined = format!("sha512-{encoded}");
    fs::write(destination.with_extension("sha512"), combined)
        .context("write Dima tarball digest")?;
    Ok(())
}

fn verify_integrity(archive: &Path, expected: &str) -> Result<()> {
    let sidecar = archive.with_extension("sha512");
    let actual =
        fs::read_to_string(&sidecar).with_context(|| format!("read {}", sidecar.display()))?;
    if actual.trim() != expected.trim() {
        bail!("Dima tarball integrity mismatch");
    }
    Ok(())
}

fn extract_package(archive: &Path, destination: &Path) -> Result<()> {
    let file = File::open(archive).with_context(|| format!("open {}", archive.display()))?;
    let decoder = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);
    let mut unpacked = 0u64;
    for entry in archive.entries().context("read Dima tarball entries")? {
        let mut entry = entry.context("read Dima tarball entry")?;
        let kind = entry.header().entry_type();
        if !kind.is_file() && !kind.is_dir() {
            continue;
        }
        let path = entry.path().context("read Dima tarball path")?.into_owned();
        let clean = package_relative_path(&path)?;
        if clean.as_os_str().is_empty() {
            continue;
        }
        let output = destination.join(&clean);
        if kind.is_dir() {
            fs::create_dir_all(&output)?;
            continue;
        }
        unpacked = unpacked.saturating_add(entry.size());
        if unpacked > MAX_UNPACKED_BYTES {
            bail!("Dima tarball expands beyond {MAX_UNPACKED_BYTES} bytes");
        }
        if let Some(parent) = output.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out =
            File::create(&output).with_context(|| format!("create {}", output.display()))?;
        std::io::copy(&mut entry, &mut out)
            .with_context(|| format!("extract {}", output.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut mode = entry.header().mode().unwrap_or(0o644) & 0o777;
            if clean == Path::new("bin").join(dim_binary_name()) {
                mode |= 0o755;
            }
            fs::set_permissions(&output, fs::Permissions::from_mode(mode))?;
        }
    }
    let binary = dim_binary_path(destination);
    if !binary.is_file() {
        bail!("Dima tarball does not contain bin/{}", dim_binary_name());
    }
    Ok(())
}

fn package_relative_path(path: &Path) -> Result<PathBuf> {
    let relative = path
        .strip_prefix("package")
        .with_context(|| format!("Dima tarball entry outside package/: {}", path.display()))?;
    let mut clean = PathBuf::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            _ => bail!(
                "Dima tarball entry has an unsafe path: {}",
                relative.display()
            ),
        }
    }
    Ok(clean)
}

#[cfg(unix)]
fn activate(install_root: &Path, version: &str, directory: &Path) -> Result<()> {
    use std::os::unix::fs::symlink;

    validate_version(version)?;
    let current = install_root.join("current");
    let relative = Path::new("versions").join(version);
    let temporary = install_root.join(format!(".current-{}", unique_nonce()));
    let _ = fs::remove_file(&temporary);
    symlink(&relative, &temporary)
        .with_context(|| format!("create runtime link {}", temporary.display()))?;
    fs::rename(&temporary, &current)
        .with_context(|| format!("switch Dima runtime to {}", directory.display()))?;
    Ok(())
}

#[cfg(windows)]
fn activate(install_root: &Path, version: &str, directory: &Path) -> Result<()> {
    validate_version(version)?;
    let current = install_root.join("current");
    let temporary = install_root.join(format!(".current-{}", unique_nonce()));
    let backup = install_root.join(".current-backup");
    let _ = fs::remove_dir_all(&temporary);
    let _ = fs::remove_dir_all(&backup);

    copy_tree(directory, &temporary).with_context(|| {
        format!(
            "stage Dima runtime {} at {}",
            directory.display(),
            temporary.display()
        )
    })?;
    if current.exists() {
        fs::rename(&current, &backup)
            .with_context(|| format!("move old Dima runtime {}", current.display()))?;
    }
    if let Err(error) = fs::rename(&temporary, &current) {
        if backup.exists() {
            let _ = fs::rename(&backup, &current);
        }
        return Err(error)
            .with_context(|| format!("switch Dima runtime to {}", directory.display()));
    }
    let _ = fs::remove_dir_all(&backup);
    Ok(())
}

#[cfg(windows)]
fn copy_tree(source: &Path, destination: &Path) -> Result<()> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)
        .with_context(|| format!("read Dima runtime directory {}", source.display()))?
    {
        let entry = entry?;
        let target = destination.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn current_app_bundle() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?.canonicalize().ok()?;
    let contents = executable.parent()?.parent()?;
    let app = contents.parent()?;
    app.file_name()?
        .to_str()
        .is_some_and(|name| name.ends_with(".app"))
        .then(|| app.to_path_buf())
}

#[cfg(not(target_os = "macos"))]
fn current_app_bundle() -> Option<PathBuf> {
    None
}

#[cfg(unix)]
fn relaunch_after_exit(app: &Path) -> Result<()> {
    let pid = std::process::id().to_string();
    Command::new("/bin/sh")
        .arg("-c")
        .arg(
            "pid=$1; app=$2; while kill -0 \"$pid\" 2>/dev/null; do sleep 0.2; done; open -n \"$app\"",
        )
        .arg("hiq-relaunch")
        .arg(pid)
        .arg(app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("spawn HIQ relaunch helper")?;
    Ok(())
}

fn unique_nonce() -> u128 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
}

#[derive(Default)]
struct ProgressThrottle {
    last_percent: Option<u64>,
}

impl ProgressThrottle {
    fn should_emit(&mut self, downloaded: u64, total: u64) -> bool {
        if downloaded == 0 {
            self.last_percent = Some(0);
            return true;
        }
        if total > 0 && downloaded >= total {
            self.last_percent = Some(100);
            return true;
        }
        if total == 0 {
            let first = self.last_percent.is_none();
            self.last_percent = Some(0);
            return first;
        }
        let percent = downloaded.saturating_mul(100) / total;
        if self.last_percent != Some(percent) {
            self.last_percent = Some(percent);
            true
        } else {
            false
        }
    }
}

/// The old desktop updater used a hidden helper subcommand. HIQ now updates the
/// Dima payload beside the app, so there is no self-replacing helper to run.
pub fn run_install_helper() -> Option<i32> {
    None
}

/// Kept for the startup call site: a kernel switch never replaces this build.
pub fn signal_relaunch_ready() {}

pub fn changelog_url(version: &str) -> Option<String> {
    validate_version(version).ok()?;
    Some(format!(
        "https://github.com/arcships/dim/releases/tag/v{version}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dima_alpha_versions_compare_like_semver() {
        assert!(newer("0.1.0-alpha.29", "0.1.0-alpha.30"));
        assert!(!newer("0.1.0-alpha.30", "0.1.0-alpha.29"));
        assert!(newer(
            "dimcode 0.1.0-alpha.29-source+5ce5a580",
            "0.1.0-alpha.30"
        ));
        assert!(newer("0.1.0-alpha.29", "0.1.0"));
        assert!(!newer("0.1.0", "0.1.0-alpha.30"));
        assert!(same_version(
            "dimcode 0.1.0-alpha.29-source+5ce5a580",
            "0.1.0-alpha.29"
        ));
    }

    #[test]
    fn release_versions_cannot_become_paths() {
        assert!(validate_version("0.1.0-alpha.29").is_ok());
        assert!(validate_version("../../tmp/payload").is_err());
        assert!(validate_version("0.1.0/evil").is_err());
        assert!(validate_version("").is_err());
    }

    #[test]
    fn progress_is_throttled_but_always_reports_the_ends() {
        let total = 40 * 1024 * 1024;
        let mut throttle = ProgressThrottle::default();
        let mut emitted = 0;
        for byte in (0..=total).step_by(64 * 1024) {
            if throttle.should_emit(byte, total) {
                emitted += 1;
            }
        }
        assert!((1..=101).contains(&emitted), "{emitted}");
        let mut throttle = ProgressThrottle::default();
        assert!(throttle.should_emit(0, total));
        assert!(throttle.should_emit(total, total));
    }

    #[test]
    fn the_changelog_link_is_dimas_release_page() {
        let url = changelog_url("0.1.0-alpha.29").expect("valid Dima version");
        assert_eq!(
            url,
            "https://github.com/arcships/dim/releases/tag/v0.1.0-alpha.29"
        );
        assert_eq!(changelog_url("../../etc/passwd"), None);
        assert_eq!(changelog_url(""), None);
    }

    #[test]
    fn preference_defaults_on_and_round_trips() {
        let directory =
            std::env::temp_dir().join(format!("hiq-dima-update-preference-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        let path = directory.join("updater.json");
        assert!(read_automatic_preference(&path));
        write_automatic_preference(&path, false);
        assert!(!read_automatic_preference(&path));
        write_automatic_preference(&path, true);
        assert!(read_automatic_preference(&path));
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn extraction_rejects_parent_components() {
        assert!(package_relative_path(Path::new("package/../escape")).is_err());
        assert!(package_relative_path(Path::new("/etc/passwd")).is_err());
        assert_eq!(
            package_relative_path(Path::new("package/bin/dimcode")).unwrap(),
            PathBuf::from("bin/dimcode")
        );
    }
}
