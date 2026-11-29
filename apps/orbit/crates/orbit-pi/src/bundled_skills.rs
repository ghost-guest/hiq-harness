//! Skill suites HIQ ships in the app bundle.
//!
//! The first suite is Dead Internet Studios' `100x-engineer-skill` v0.1.2
//! (MIT), pinned at `66fed571e8a69e9aab4b159c19101bc55355c925`. Its thirteen
//! folders are copied byte-for-byte under `apps/orbit/bundled-skills/`.
//!
//! The second suite is Asymptote Labs' agent-beacon v1.3.68 memory skills
//! (MIT), pinned at `bb827b99d0ef6089db2e9d6b5c959ed426cc6dd8`. They live under
//! `bundled-skills/beacon/` so each suite can carry its own LICENSE/NOTICE
//! instead of inheriting the 100x license.
//!
//! They land in `~/.agents/skills`, pi's lowest-precedence discovery root.
//! A project skill with the same name wins, and an unmarked existing copy is
//! never overwritten — that is how a user can replace the bundled suite with
//! their own upstream checkout without HIQ fighting them.
//!
//! The root stamp makes installation once-per-bundle-version, not once per
//! launch. Deleting a bundled skill therefore stays deleted until the next
//! bundle update, while an update still repairs a partial install.
//!
//! The `100x` skills call the separate `100x` command line tool (Node 22+).
//! HIQ does not bundle that tool: HIQ's own runtime stays Rust + Go, and the
//! skill's Stage 0 already tells the agent how to install the pinned CLI when
//! it is absent. This module only makes the skill text available by default.

use std::fs;
use std::path::Path;

use include_dir::{include_dir, Dir};

static BUNDLED: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/../../bundled-skills");

struct SkillSuite {
    dir: &'static str,
    id: &'static str,
    version: &'static str,
    commit: &'static str,
    license: &'static str,
    notice: &'static str,
}

const SUITES: &[SkillSuite] = &[
    SkillSuite {
        dir: "",
        id: "100x-engineer-skill",
        version: "0.1.2",
        commit: "66fed571e8a69e9aab4b159c19101bc55355c925",
        license: "LICENSE",
        notice: "NOTICE.md",
    },
    SkillSuite {
        dir: "beacon",
        id: "agent-beacon-skills",
        version: "1.3.68",
        commit: "bb827b99d0ef6089db2e9d6b5c959ed426cc6dd8",
        license: "beacon/LICENSE",
        notice: "beacon/NOTICE.md",
    },
];
/// Bump when the materialization rules change without an upstream version
/// change (for example, a new license file or a path-safety fix).
const BUNDLE_REVISION: &str = "2";
const SKILL_MARKER: &str = ".hiq-bundled";
const ROOT_MARKER: &str = ".hiq-bundled-skills";

/// Materialize the bundled skills for the current user. Best-effort: a
/// read-only or malformed skills directory degrades to "not installed", never
/// a blocked launch. Returns how many skill directories were written.
pub(crate) fn install() -> usize {
    let Some(home) = crate::platform::home_dir_opt() else {
        return 0;
    };
    install_to(&home.join(".agents").join("skills"))
}

fn stamp() -> String {
    SUITES
        .iter()
        .map(|suite| {
            format!(
                "{} {} ({}) hiq-bundle {BUNDLE_REVISION}\n",
                suite.id, suite.version, suite.commit
            )
        })
        .collect()
}

fn install_to(root: &Path) -> usize {
    let stamp = stamp();
    if fs::read_to_string(root.join(ROOT_MARKER)).is_ok_and(|current| current == stamp) {
        return 0;
    }
    if fs::create_dir_all(root).is_err() {
        return 0;
    }

    let mut written = 0;
    let mut failed = false;
    for suite in SUITES {
        let Some(dir) = suite_dir(suite) else {
            failed = true;
            continue;
        };
        for skill in dir.dirs() {
            if skill.get_file(skill.path().join("SKILL.md")).is_none() {
                continue;
            }
            let Some(name) = skill.path().file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let dest = root.join(name);
            match fs::symlink_metadata(&dest) {
                Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => continue,
                // An unmarked folder belongs to the user or to the upstream
                // installer. It keeps the higher-precedence copy and HIQ never
                // writes it.
                Ok(_) if !dest.join(SKILL_MARKER).is_file() => continue,
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => {
                    failed = true;
                    continue;
                }
            }

            if write_tree(skill, &dest).is_err() {
                failed = true;
                continue;
            }
            if write_notice_files(&dest, suite).is_err() {
                failed = true;
                continue;
            }
            if write_bytes_if_changed(&dest.join(SKILL_MARKER), stamp.as_bytes()).is_err() {
                failed = true;
                continue;
            }
            written += 1;
        }
    }

    // Written last: a crash mid-install is retried on the next launch.
    if !failed {
        let _ = write_bytes_if_changed(&root.join(ROOT_MARKER), stamp.as_bytes());
    }
    written
}

fn write_tree(dir: &Dir<'_>, dest: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dest)?;
    for entry in dir.entries() {
        let Some(relative) = entry.path().strip_prefix(dir.path()).ok() else {
            continue;
        };
        if let Some(subdir) = entry.as_dir() {
            write_tree(subdir, &dest.join(relative))?;
        } else if let Some(file) = entry.as_file() {
            write_bytes_if_changed(&dest.join(relative), file.contents())?;
        }
    }
    Ok(())
}

fn suite_dir(suite: &SkillSuite) -> Option<&'static Dir<'static>> {
    if suite.dir.is_empty() {
        Some(&BUNDLED)
    } else {
        BUNDLED.get_dir(suite.dir)
    }
}

fn write_notice_files(dest: &Path, suite: &SkillSuite) -> std::io::Result<()> {
    for (name, source) in [("LICENSE", suite.license), ("NOTICE.md", suite.notice)] {
        if let Some(file) = BUNDLED.get_file(source) {
            write_bytes_if_changed(&dest.join(name), file.contents())?;
        }
    }
    Ok(())
}

/// Write only when the bytes differ, so relaunches do not churn mtimes (the
/// Skills page shows modified times, and Dima watches its resource tree).
fn write_bytes_if_changed(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    if fs::read(path).is_ok_and(|current| current == contents) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, contents)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir() -> std::path::PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let unique = format!(
            "orbit-bundled-skills-{}-{n}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let dir = std::env::temp_dir().join(unique);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn installs_every_bundled_skill_once() {
        let root = scratch_dir();
        let count = install_to(&root);
        assert_eq!(count, 15);
        assert!(root.join(ROOT_MARKER).is_file());
        for name in [
            "100x",
            "100x-adhd",
            "100x-bakeoff",
            "100x-continue",
            "100x-grind",
            "100x-judge",
            "100x-mockup",
            "100x-overnight",
            "100x-report",
            "100x-setup",
            "100x-solo",
            "100x-status",
            "100x-wrapup",
            "beacon-memory-distill",
            "beacon-memory-recall",
        ] {
            let dir = root.join(name);
            assert!(dir.join("SKILL.md").is_file(), "{name} has SKILL.md");
            assert!(dir.join(SKILL_MARKER).is_file(), "{name} is marked");
            assert!(dir.join("LICENSE").is_file(), "{name} carries the license");
        }
        assert!(root.join("100x/references/properties.md").is_file());
        assert!(root.join("100x/assets/property-checker.mjs").is_file());
        assert!(root
            .join("beacon-memory-distill/references/lesson-quality.md")
            .is_file());
        // A second launch must not rewrite anything.
        assert_eq!(install_to(&root), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn leaves_an_unmarked_user_copy_untouched() {
        let root = scratch_dir();
        let user = root.join("100x");
        fs::create_dir_all(&user).unwrap();
        fs::write(user.join("SKILL.md"), "user-owned\n").unwrap();

        let count = install_to(&root);
        assert_eq!(count, 14, "the user's 100x folder is skipped");
        assert_eq!(
            fs::read_to_string(user.join("SKILL.md")).unwrap(),
            "user-owned\n"
        );
        assert!(!user.join(SKILL_MARKER).exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_new_bundle_updates_only_managed_folders() {
        let root = scratch_dir();
        assert_eq!(install_to(&root), 15);
        fs::remove_file(root.join(ROOT_MARKER)).unwrap();
        assert_eq!(install_to(&root), 15);
        assert!(root.join("100x/SKILL.md").is_file());
        assert!(root.join("beacon-memory-recall/SKILL.md").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn every_skill_has_frontmatter_name_and_description() {
        for suite in SUITES {
            let Some(dir) = suite_dir(suite) else {
                continue;
            };
            for skill in dir.dirs() {
                let Some(file) = skill.get_file(skill.path().join("SKILL.md")) else {
                    continue;
                };
                let text = std::str::from_utf8(file.contents()).expect("SKILL.md is UTF-8");
                assert!(
                    text.starts_with("---\n"),
                    "{} opens frontmatter",
                    file.path().display()
                );
                assert!(
                    text.contains("\nname: "),
                    "{} declares a name",
                    file.path().display()
                );
                assert!(
                    text.contains("\ndescription:"),
                    "{} declares a description",
                    file.path().display()
                );
                let frontmatter = crate::skills::parse_frontmatter(text);
                assert!(
                    frontmatter
                        .description
                        .as_deref()
                        .is_some_and(|description| !description.trim().is_empty()),
                    "{} has a loadable description",
                    file.path().display()
                );
            }
        }
    }
}
