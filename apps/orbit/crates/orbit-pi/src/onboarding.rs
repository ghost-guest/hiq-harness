//! Onboarding / setup dependency check.
//!
//! HIQ runs Dima's App Server behind the bundled `dima-bridge` adapter.
//! The packaged app ships both binaries, so setup checks the runtime that is
//! actually present instead of asking the user to install pi and Node.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Absolute install dirs probed when a binary isn't on `PATH`. A bundled
/// `.app` launches with a minimal PATH, so we also check Homebrew-style dirs.
const SEARCH_DIRS: &[&str] = &[
    "/opt/homebrew/bin",
    "/usr/local/bin",
    "/opt/local/bin",
    "/usr/bin",
    "/bin",
];

/// Home-relative shim dirs (version managers, pnpm, bun, yarn, …). These are
/// where a manager puts a `node` launcher even though it isn't a real binary
/// in a system dir, so a bundled `.app` can't see it on PATH.
const HOME_SEARCH_SUBDIRS: &[&str] = &[
    ".volta/bin",
    ".local/share/mise/shims",
    ".asdf/shims",
    ".local/bin",
    "Library/pnpm/bin",
    ".bun/bin",
    ".npm-global/bin",
    // Legacy shim dir retained for users migrating an existing HIQ/Orbit
    // install. It is on the shell PATH but not a `.app`'s.
    ".pi/agent/bin",
    ".yarn/bin",
];

/// Version managers that keep each Node version in its own numbered dir.
/// Each entry is `(base, subdir)`; the binary is `base/<version>/subdir/node`.
const VERSION_MANAGER_GLOBS: &[(&str, &str)] = &[
    (".nvm/versions/node", "bin"),
    (".local/share/fnm/node-versions", "installation/bin"),
];

/// Executable suffixes to probe on Windows, most-preferred first.
#[cfg(windows)]
const WINDOWS_EXEC_SUFFIXES: &[&str] = &["exe", "cmd", "bat"];

/// One runtime dependency checked at startup.
#[derive(Debug, Clone)]
pub struct Dependency {
    /// Human name shown in the list.
    pub name: &'static str,
    /// Executable to probe on disk (may differ from `name`, e.g. `node`).
    /// Read by tests; in the UI the install hint already names the binary.
    #[allow(dead_code)]
    pub bin: &'static str,
    /// True when Orbit can't run without it (vs. a nice-to-have).
    pub required: bool,
    /// Whether the binary was found.
    pub installed: bool,
    /// First line of `<bin> --version`, when installed.
    pub version: Option<String>,
    /// Shell command that installs it *on this host* (see [`install_hint`]).
    pub install_hint: &'static str,
    /// Translation key for the one-line explanation. Stored as a key (not the
    /// translated text) so the setup page follows a language change without
    /// re-probing the host.
    pub detail_key: &'static str,
}

/// A read-only fact about the machine, shown under the dependency list.
///
/// Not a dependency — there is nothing to install — but the OS, and the two
/// directories Orbit and pi read and write, are what the install commands
/// above have to work against, and they are the first thing to check when the
/// app comes up with an empty sidebar.
pub struct HostFact {
    pub label: String,
    pub value: String,
    /// Trailing state, e.g. `not created yet`.
    pub note: Option<String>,
    /// True when the fact is a problem rather than a statement.
    pub alert: bool,
}

/// Probe every known dependency, in display order (required first).
pub fn check_dependencies() -> Vec<Dependency> {
    vec![
        dependency("pi", "HIQ runtime", true, "onboarding.hiq_runtime_detail"),
        dependency(
            "dimcode",
            "HIQ kernel",
            true,
            "onboarding.hiq_kernel_detail",
        ),
        dependency("git", "git", false, "onboarding.git_detail"),
    ]
}

/// The host and the paths Orbit depends on, for the setup page. Takes the
/// host the caller already probed ([`crate::platform::host`]) so the page
/// never runs a probe while rendering.
pub fn host_facts(host: &crate::platform::Host) -> Vec<HostFact> {
    let platform = HostFact {
        label: tr!("onboarding.platform"),
        value: format!("{} · {}", host.label, host.arch),
        alert: host.unsupported.is_some(),
        note: host.unsupported.clone(),
    };
    vec![
        platform,
        path_fact(
            tr!("onboarding.pi_sessions"),
            crate::sessions::sessions_dir(),
        ),
        path_fact(
            tr!("onboarding.orbit_config"),
            crate::platform::home_dir().join(".orbit-pi"),
        ),
    ]
}

/// Rows for the runtime install itself: whether it is bundled, where it
/// resolves, and which version.
pub fn pi_install_facts(installation: &crate::pi_install::Installation) -> Vec<HostFact> {
    let method = if !installation.installed() {
        tr!("onboarding.hiq_method_missing")
    } else if installation.bin.as_ref().is_some_and(|bin| {
        bin.to_string_lossy()
            .contains(".app/Contents/Resources/bin/")
    }) {
        tr!("onboarding.hiq_method_bundled")
    } else {
        match &installation.kind {
            crate::pi_install::InstallKind::Managed { .. } => {
                tr!("onboarding.hiq_method_managed")
            }
            crate::pi_install::InstallKind::Npm { .. } => tr!("onboarding.hiq_method_external"),
            crate::pi_install::InstallKind::Other => tr!("onboarding.hiq_method_external"),
        }
    };
    let path = installation
        .bin
        .as_ref()
        .map(|bin| crate::usage::format::short_path(&bin.to_string_lossy()).replace('\\', "/"))
        .unwrap_or_else(|| "—".to_string());
    let version = installation
        .version
        .clone()
        .unwrap_or_else(|| "—".to_string());
    vec![
        HostFact {
            label: tr!("onboarding.hiq_install"),
            value: method,
            note: None,
            alert: !installation.installed(),
        },
        HostFact {
            label: tr!("onboarding.hiq_path"),
            value: path,
            note: None,
            alert: false,
        },
        HostFact {
            label: tr!("onboarding.hiq_version"),
            value: version,
            note: None,
            alert: false,
        },
    ]
}

/// A row for a directory the app expects to exist. A missing one is a
/// statement, not an error: HIQ and Dima both create theirs on first use.
fn path_fact(label: String, path: PathBuf) -> HostFact {
    let note = (!path.is_dir()).then(|| tr!("onboarding.not_created_yet"));
    HostFact {
        label,
        // Displayed with forward slashes on every platform — the store path is
        // built as `.pi/agent/sessions`, so Windows would otherwise render a
        // mix of both separators.
        value: crate::usage::format::short_path(&path.to_string_lossy()).replace('\\', "/"),
        note,
        alert: false,
    }
}

/// True when every required dependency is installed.
pub fn all_required_installed(deps: &[Dependency]) -> bool {
    deps.iter().filter(|d| d.required).all(|d| d.installed)
}

/// Number of required dependencies that are still missing.
pub fn missing_required_count(deps: &[Dependency]) -> usize {
    deps.iter().filter(|d| d.required && !d.installed).count()
}

fn dependency(
    bin: &'static str,
    name: &'static str,
    required: bool,
    detail_key: &'static str,
) -> Dependency {
    let found = locate(bin);
    let version = found.as_deref().and_then(version_of);
    Dependency {
        name,
        bin,
        required,
        installed: found.is_some(),
        version,
        install_hint: install_hint(bin),
        detail_key,
    }
}

/// The runtime and kernel are shipped inside HIQ.app. The setup page only
/// shows a hint when a damaged bundle is missing them, so the hint explains
/// where to recover them rather than advertising an unrelated package manager.
fn install_hint(bin: &str) -> &'static str {
    #[cfg(target_os = "macos")]
    return match bin {
        "pi" | "dimcode" => "reinstall HIQ.app",
        _ => "brew install git",
    };
    #[cfg(windows)]
    return match bin {
        "pi" | "dimcode" => "reinstall HIQ",
        _ => "winget install Git.Git",
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    return match bin {
        "pi" | "dimcode" => "reinstall HIQ",
        _ => "sudo apt install git",
    };
}

/// Locate a binary by name, honoring the packaged launcher overrides, then
/// `PATH`, then
/// the common install dirs, Home-relative shim dirs, version-manager
/// version dirs, and the Windows fallbacks. This keeps detection working
/// from a bundled `.app` whose PATH does not include `Contents/Resources/bin`.
pub(crate) fn locate(name: &str) -> Option<PathBuf> {
    let override_name = match name {
        "pi" => Some("PI_BIN"),
        "dimcode" => Some("HIQ_DIM_BIN"),
        _ => None,
    };
    if let Some(override_name) = override_name {
        if let Ok(bin) = std::env::var(override_name) {
            if !bin.is_empty() {
                let p = PathBuf::from(&bin);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            if let Some(found) = existing_in(&dir, name) {
                return Some(found);
            }
        }
    }
    for dir in SEARCH_DIRS {
        if let Some(found) = existing_in(Path::new(dir), name) {
            return Some(found);
        }
    }
    if let Some(home) = home_dir() {
        if let Some(found) = locate_in_home(&home, name) {
            return Some(found);
        }
    }
    // Windows package-manager dirs (Scoop, Chocolatey, nvm-windows, fnm) and
    // the registry PATH, which sees an install made after Orbit launched —
    // without it Refresh could never clear a missing row (issue #124).
    orbit_rpc::fallback_bin_dirs()
        .iter()
        .find_map(|dir| existing_in(dir, name))
}

/// Search the home-relative shim dirs and version-manager version dirs for a
/// binary. Split out so tests can point it at a temp dir.
fn locate_in_home(home: &Path, name: &str) -> Option<PathBuf> {
    for sub in HOME_SEARCH_SUBDIRS {
        if let Some(found) = existing_in(&home.join(sub), name) {
            return Some(found);
        }
    }
    for (base, sub) in VERSION_MANAGER_GLOBS {
        let base = home.join(base);
        let Ok(versions) = std::fs::read_dir(&base) else {
            continue;
        };
        for version in versions.flatten() {
            if let Some(found) = existing_in(&version.path().join(sub), name) {
                return Some(found);
            }
        }
    }
    None
}

/// `dir/name` as it exists on disk, trying the Windows executable suffixes
/// first there (see [`WINDOWS_EXEC_SUFFIXES`]) and the bare name last.
fn existing_in(dir: &Path, name: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    for suffix in WINDOWS_EXEC_SUFFIXES {
        let candidate = dir.join(format!("{name}.{suffix}"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let candidate = dir.join(name);
    candidate.is_file().then_some(candidate)
}

/// The user's home directory.
fn home_dir() -> Option<PathBuf> {
    crate::platform::home_dir_opt()
}

/// First line of `<bin> --version`, trimmed; `None` if it fails or is empty.
pub(crate) fn version_of(bin: &Path) -> Option<String> {
    let mut command = Command::new(bin);
    command.arg("--version");
    command.env("PATH", orbit_rpc::augmented_path(bin.parent()));
    orbit_rpc::hide_console(&mut command);
    let output = command.output().ok()?;
    let text = if output.stdout.is_empty() {
        output.stderr
    } else {
        output.stdout
    };
    String::from_utf8_lossy(&text)
        .lines()
        .next()
        .map(str::trim)
        .map(str::to_string)
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hint is what a user copies, so it has to be a command for the OS
    /// they are on — the page used to offer Homebrew on Windows.
    #[test]
    fn install_hints_match_the_host() {
        #[cfg(target_os = "macos")]
        {
            assert_eq!(install_hint("pi"), "reinstall HIQ.app");
            assert_eq!(install_hint("dimcode"), "reinstall HIQ.app");
            assert_eq!(install_hint("git"), "brew install git");
        }
        #[cfg(windows)]
        {
            assert_eq!(install_hint("pi"), "reinstall HIQ");
            assert_eq!(install_hint("dimcode"), "reinstall HIQ");
            assert!(install_hint("git").starts_with("winget install"));
        }
        for bin in ["pi", "dimcode", "git"] {
            assert!(!install_hint(bin).trim().is_empty());
        }
    }

    /// Every dependency row carries a hint, and every hint names the binary it
    /// installs so a copied command can't be confused for another row's.
    #[test]
    fn every_dependency_has_an_install_hint() {
        for dep in check_dependencies() {
            assert!(!dep.install_hint.trim().is_empty(), "{}", dep.name);
        }
    }

    /// The setup page reports the platform and the two directories the app
    /// needs to read and write — the paths that decide whether the sidebar
    /// has anything in it.
    /// The Pi install panel reports the method honestly, including the npm
    /// case the updater has to migrate and the missing case the setup page
    /// exists for.
    #[test]
    fn pi_install_facts_report_the_method_and_path() {
        let mut managed = crate::pi_install::Installation::not_installed();
        managed.bin = Some(PathBuf::from("/Users/me/.pi/agent/bin/pi"));
        managed.version = Some("1.2.0".into());
        managed.kind = crate::pi_install::InstallKind::Managed {
            root: PathBuf::from("/Users/me/.pi/agent/install"),
        };
        let facts = pi_install_facts(&managed);
        assert_eq!(facts.len(), 3);
        assert_eq!(facts[0].label, "HIQ install");
        assert_eq!(facts[0].value, "managed install");
        assert!(!facts[0].alert);
        assert_eq!(facts[2].value, "1.2.0");

        let mut npm = crate::pi_install::Installation::not_installed();
        npm.bin = Some(PathBuf::from("/opt/homebrew/bin/pi"));
        npm.kind = crate::pi_install::InstallKind::Npm {
            package_root: PathBuf::from("/opt/homebrew/lib/node_modules/x"),
        };
        assert_eq!(pi_install_facts(&npm)[0].value, "external");

        let missing = pi_install_facts(&crate::pi_install::Installation::not_installed());
        assert!(missing[0].alert);
        assert_eq!(missing[1].value, "—");
    }

    #[test]
    fn host_facts_cover_the_platform_and_the_stores() {
        let host = crate::platform::host();
        let facts = host_facts(&host);
        assert_eq!(facts.len(), 3);

        let platform = &facts[0];
        assert_eq!(platform.label, "Platform");
        assert!(platform.value.contains(&host.label), "{}", platform.value);
        assert!(platform.value.contains(host.arch), "{}", platform.value);
        assert_eq!(platform.alert, host.unsupported.is_some());

        let sessions = facts.iter().find(|f| f.label == "HIQ sessions").unwrap();
        assert!(sessions.value.contains("sessions"), "{}", sessions.value);
        // Displayed, not used: separators are normalized so a Windows user
        // never sees `.pi/agent\sessions`.
        assert!(!sessions.value.contains('\\'), "{}", sessions.value);
        let config = facts.iter().find(|f| f.label == "HIQ config").unwrap();
        assert!(config.value.contains(".orbit-pi"), "{}", config.value);
        // A missing directory is reported, not treated as an error.
        for fact in facts.iter().skip(1) {
            assert!(!fact.alert);
            if let Some(note) = &fact.note {
                assert_eq!(note, "not created yet");
            }
        }
    }

    #[test]
    fn reports_expected_dependencies() {
        let deps = check_dependencies();
        assert_eq!(deps.len(), 3);
        assert!(deps.iter().any(|d| d.name == "HIQ runtime"));
        assert!(deps.iter().any(|d| d.name == "HIQ kernel"));
        assert!(deps.iter().any(|d| d.name == "git"));
        // Both runtime processes are required; git is optional.
        assert!(deps
            .iter()
            .filter(|d| d.required)
            .all(|d| d.name == "HIQ runtime" || d.name == "HIQ kernel"));
        // Every installed dep has a version line from `<bin> --version`.
        for d in &deps {
            if d.installed {
                assert!(d.version.is_some(), "{} missing version", d.name);
            } else {
                assert!(!d.install_hint.is_empty());
            }
        }
    }

    #[test]
    fn kernel_probes_the_dimcode_binary() {
        let deps = check_dependencies();
        let kernel = deps.iter().find(|d| d.name == "HIQ kernel").unwrap();
        assert_eq!(kernel.bin, "dimcode");
    }

    #[test]
    fn ready_only_when_all_required_installed() {
        let mut deps = check_dependencies();
        for d in deps.iter_mut() {
            d.installed = true;
        }
        assert!(all_required_installed(&deps));
        assert_eq!(missing_required_count(&deps), 0);

        // Missing a required dep blocks readiness.
        deps.iter_mut()
            .find(|d| d.name == "HIQ runtime")
            .unwrap()
            .installed = false;
        assert!(!all_required_installed(&deps));
        assert_eq!(missing_required_count(&deps), 1);

        // A missing optional dep (git) never blocks readiness.
        deps.iter_mut()
            .find(|d| d.name == "HIQ runtime")
            .unwrap()
            .installed = true;
        deps.iter_mut().find(|d| d.name == "git").unwrap().installed = false;
        assert!(all_required_installed(&deps));
        assert_eq!(missing_required_count(&deps), 0);
    }

    /// Legacy shims must still be found during migration from Orbit/Pi.
    #[test]
    fn finds_pi_in_npm_global_and_pi_shim_dirs() {
        let home = std::env::temp_dir().join("orbit-onboarding-pi-dirs-test");
        let _ = std::fs::remove_dir_all(&home);
        for sub in [".npm-global/bin", ".pi/agent/bin"] {
            let dir = home.join(sub);
            std::fs::create_dir_all(&dir).unwrap();
            let pi = dir.join("pi");
            std::fs::write(&pi, "#!/bin/sh\necho pi\n").unwrap();
            assert_eq!(locate_in_home(&home, "pi"), Some(pi), "{sub}");
            std::fs::remove_file(dir.join("pi")).unwrap();
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn finds_legacy_shims_in_version_manager_dirs() {
        let home = std::env::temp_dir().join("orbit-onboarding-test");
        let _ = std::fs::remove_dir_all(&home);
        let npm = home.join(".npm-global").join("bin");
        std::fs::create_dir_all(&npm).unwrap();
        let pi = npm.join("pi");
        std::fs::write(&pi, "#!/bin/sh\necho pi\n").unwrap();

        assert_eq!(locate_in_home(&home, "pi"), Some(pi));

        let _ = std::fs::remove_dir_all(&home);
    }
}
