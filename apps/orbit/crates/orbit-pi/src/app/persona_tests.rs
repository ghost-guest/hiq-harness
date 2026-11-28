//! Composer-level `@` persona selection.
//!
//! Dima fixes `SessionConfig.system_prompt` when the session is created
//! (`dim-agent-runtime/src/config.rs:39`) and `session.prompt.refresh` does not
//! reload `dim/session` (`dim-agent-capabilities/src/prompt_sources.rs:120`).
//! The tests therefore pin the UI contract: a persona is a chip, not prompt
//! text, and the bridge must receive `set_persona` before the first prompt.
#![cfg(unix)]

use super::*;
use crate::theme::{Theme, ThemeId};
use std::os::unix::fs::PermissionsExt as _;

fn test_app(cx: &mut gpui::TestAppContext) -> Entity<OrbitApp> {
    cx.update(|cx| {
        cx.set_global(Theme::for_id(ThemeId::Orbit));
        cx.new(OrbitApp::new)
    })
}

fn persona() -> mentions::PersonaChoice {
    mentions::PersonaChoice {
        id: "xiaomajiang".into(),
        name: "小码酱".into(),
        description: "前端工程师".into(),
    }
}

/// The `@` catalog keeps roles ahead of files, while still filling the rest of
/// the menu with the workspace paths the old menu offered.
#[gpui::test]
fn persona_rows_precede_files_in_the_at_menu(cx: &mut gpui::TestAppContext) {
    let app = test_app(cx);
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            let workspace = PathBuf::from("/tmp/persona-workspace");
            app.current_workspace = Some(workspace.clone());
            app.mention_index_workspace = Some(workspace);
            app.mention_index = Some(std::sync::Arc::new(mentions::MentionIndex::from_paths(
                vec!["src/main.rs".into()],
            )));
            app.mention_index_stale = false;
            app.persona_choices = vec![persona()];

            let entries = app.at_entries("", cx);
            assert!(matches!(
                entries.first(),
                Some(AcEntry::Persona { id, .. }) if id == "xiaomajiang"
            ));
            assert!(entries.iter().any(|entry| matches!(
                entry,
                AcEntry::File { path } if path == "src/main.rs"
            )));
        });
    });
}

/// Selecting a role removes the `@query` token and leaves a chip instead. An
/// existing session cannot receive a new system prompt, so the next send is
/// marked as a new task rather than silently doing nothing.
#[gpui::test]
fn selecting_a_persona_uses_a_chip_and_marks_an_existing_session_for_new_task(
    cx: &mut gpui::TestAppContext,
) {
    let app = test_app(cx);
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.current_session_path = Some(PathBuf::from("/tmp/persona-existing.jsonl"));
            app.composer_is_new_task = false;
            app.input
                .update(cx, |input, cx| input.set_text("帮我 @小码", cx));

            app.commit_entry(
                AcEntry::Persona {
                    id: "xiaomajiang".into(),
                    name: "小码酱".into(),
                    description: "前端工程师".into(),
                },
                cx,
            );

            assert_eq!(app.input.read(cx).text(), "帮我 ");
            assert_eq!(app.selected_persona, Some(persona()));
            assert!(app.persona_needs_new_task);
            assert!(app.persona_sync_needed);
        });
    });
}

/// A persona chip is part of the draft: leaving the page and coming back must
/// restore it, including the pending bridge binding.
#[gpui::test]
fn a_persona_chip_survives_a_parked_draft(cx: &mut gpui::TestAppContext) {
    let app = test_app(cx);
    let path = PathBuf::from("/tmp/persona-draft.jsonl");
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.current_session_path = Some(path.clone());
            app.composer_is_new_task = false;
            app.input.update(cx, |input, cx| input.set_text("继续", cx));
            app.selected_persona = Some(persona());
            app.persona_sync_needed = true;
            app.save_composer_draft(cx);

            app.restore_composer_draft(Some(&path), cx);

            assert_eq!(app.selected_persona, Some(persona()));
            assert_eq!(app.input.read(cx).text(), "继续");
            assert!(
                app.persona_sync_needed,
                "a restored chip was never bound to a session"
            );
            assert!(
                app.persona_needs_new_task,
                "the target session is already running"
            );
        });
    });
}

/// A fake pi that records every JSONL command so tests can prove ordering on
/// the same stdin pipe the real bridge consumes.
struct LoggingPi {
    dir: PathBuf,
    bin: PathBuf,
    log: PathBuf,
}

impl LoggingPi {
    fn start() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "orbit-persona-{}-{:?}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create persona-pi dir");
        let bin = dir.join("fake-pi");
        let log = dir.join("stdin.log");
        std::fs::write(
            &bin,
            format!("#!/bin/sh\nexec cat >> \"{}\"\n", log.display()),
        )
        .expect("write fake pi");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake pi");
        Self { dir, bin, log }
    }

    fn stdin_until(&self, markers: &[&str]) -> String {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let text = std::fs::read_to_string(&self.log).unwrap_or_default();
            if markers.iter().all(|marker| text.contains(marker)) || Instant::now() > deadline {
                return text;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for LoggingPi {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The bridge applies a role during `session.create`, so the persona request
/// must be on the wire before the first `prompt`.
#[gpui::test]
fn persona_binding_is_written_before_the_prompt(cx: &mut gpui::TestAppContext) {
    let app = test_app(cx);
    let fake = LoggingPi::start();
    let workspace = fake.dir.clone();
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            let client = PiClient::spawn_with_bin(
                fake.bin.to_str().expect("utf-8 fake pi"),
                &workspace,
                None,
            )
            .expect("spawn logging pi");
            app.adopt_client(client);
            app.current_workspace = Some(workspace.clone());
            app.current_session_path = None;
            app.composer_is_new_task = true;
            app.selected_persona = Some(persona());
            app.persona_sync_needed = true;

            app.submit_as("检查缓存".into(), SendMode::FollowUp, cx);
        });
    });

    let stdin = fake.stdin_until(&["\"type\":\"set_persona\"", "\"type\":\"prompt\""]);
    let set_persona = stdin
        .find("\"type\":\"set_persona\"")
        .expect("set_persona should be written");
    let prompt = stdin
        .find("\"type\":\"prompt\"")
        .expect("prompt should be written");
    assert!(
        set_persona < prompt,
        "set_persona must precede the prompt, got: {stdin:?}"
    );
    assert!(stdin.contains("\"personaId\":\"xiaomajiang\""));
}
