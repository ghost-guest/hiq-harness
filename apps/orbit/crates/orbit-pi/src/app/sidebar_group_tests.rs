use super::sidebar::*;
use super::*;

fn store_session(name: &str, cwd: &str, modified_secs: u64) -> SessionInfo {
    SessionInfo {
        path: PathBuf::from(format!("/store/{name}.jsonl")),
        id: name.into(),
        cwd: PathBuf::from(cwd),
        title: format!("{name} title"),
        first_message: "preview".into(),
        modified: SystemTime::UNIX_EPOCH + Duration::from_secs(modified_secs),
    }
}

fn session_indices(rows: &[SideRow]) -> Vec<usize> {
    rows.iter()
        .filter_map(|row| match row {
            SideRow::Session(ix) => Some(*ix),
            _ => None,
        })
        .collect()
}

#[test]
fn flat_rows_hold_every_session_without_headers() {
    let sessions = vec![
        store_session("a1", "/work/alpha", 30),
        store_session("b1", "/work/beta", 20),
        store_session("a2", "/work/alpha", 10),
    ];
    let rows = build_flat_sidebar_rows(&sessions, &HashSet::new(), &None, &HashSet::new());

    // Every session lands as a row, in the store's order, and no group
    // headers, show-more, or collapse rows appear.
    assert_eq!(session_indices(&rows), vec![0, 1, 2]);
    assert!(rows.iter().all(|row| matches!(row, SideRow::Session(_))));
}

#[test]
fn flat_rows_lead_with_pinned_sessions() {
    let sessions = vec![
        store_session("a1", "/work/alpha", 30),
        store_session("b1", "/work/beta", 20),
        store_session("a2", "/work/alpha", 10),
    ];
    let pinned: HashSet<PathBuf> = [PathBuf::from("/store/a2.jsonl")].into_iter().collect();
    let rows = build_flat_sidebar_rows(&sessions, &pinned, &None, &HashSet::new());

    // The pinned session rises to the top; the rest keep newest-first order.
    assert_eq!(session_indices(&rows), vec![2, 0, 1]);
}

#[test]
fn flat_rows_do_not_promote_the_open_session() {
    // The store hands sessions over newest-first. Opening the older one
    // leaves that order alone. Pins still lead.
    let sessions = vec![
        store_session("background", "/work/alpha", 30),
        store_session("active", "/work/alpha", 10),
    ];
    let running: HashSet<PathBuf> = [sessions[0].path.clone()].into_iter().collect();
    let active = Some(sessions[1].path.clone());
    let rows = build_flat_sidebar_rows(&sessions, &HashSet::new(), &active, &running);
    assert_eq!(session_indices(&rows), vec![0, 1]);
}

#[test]
fn flat_rows_keep_pins_ahead_without_promoting_open_or_running() {
    let sessions = vec![
        store_session("running", "/work/alpha", 40),
        store_session("idle", "/work/alpha", 30),
        store_session("open", "/work/alpha", 20),
        store_session("pinned", "/work/alpha", 10),
    ];
    let pinned = HashSet::from([sessions[3].path.clone()]);
    let running = HashSet::from([sessions[0].path.clone()]);
    let active = Some(sessions[2].path.clone());
    let rows = build_flat_sidebar_rows(&sessions, &pinned, &active, &running);
    // Pin first, then newest activity. The open row and the running row
    // stay where their last message put them.
    assert_eq!(session_indices(&rows), vec![3, 0, 1, 2]);
}

#[test]
fn flat_rows_are_empty_without_sessions() {
    let rows = build_flat_sidebar_rows(&[], &HashSet::new(), &None, &HashSet::new());
    assert!(rows.is_empty());
}

#[test]
fn archived_filter_hides_shows_or_limits() {
    let sessions = vec![
        store_session("a1", "/work/alpha", 30),
        store_session("b1", "/work/beta", 20),
    ];
    let archived: HashSet<PathBuf> = [PathBuf::from("/store/a1.jsonl")].into_iter().collect();

    let hidden = filter_archived(sessions.clone(), SidebarArchivedFilter::Hide, &archived);
    assert_eq!(
        hidden.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        vec!["b1"]
    );

    let shown = filter_archived(sessions.clone(), SidebarArchivedFilter::Show, &archived);
    assert_eq!(shown.len(), 2, "show keeps archived sessions in place");

    let only = filter_archived(sessions, SidebarArchivedFilter::Only, &archived);
    assert_eq!(
        only.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        vec!["a1"]
    );
}

#[test]
fn workspace_store_defaults_to_grouped_and_hiding_archived() {
    let store = WorkspaceStore::default();
    assert_eq!(store.group_by, SidebarGroupBy::Workspace);
    assert_eq!(store.archived_filter, SidebarArchivedFilter::Hide);

    let parsed = parse_workspace_store(&serde_json::json!({ "workspaces": [] }));
    assert_eq!(parsed.group_by, SidebarGroupBy::Workspace);
    assert_eq!(parsed.archived_filter, SidebarArchivedFilter::Hide);
}

#[test]
fn sidebar_first_message_is_hidden_by_default() {
    assert!(!WorkspaceStore::default().show_first_message);
    let legacy = parse_workspace_store(&serde_json::json!({ "workspaces": [] }));
    assert!(!legacy.show_first_message);
}

#[test]
fn sidebar_first_message_ignores_malformed_preferences() {
    for invalid in [
        serde_json::json!("false"),
        serde_json::json!(0),
        Value::Null,
    ] {
        let store = parse_workspace_store(&serde_json::json!({
            "show_first_message": invalid,
        }));
        assert!(!store.show_first_message);
    }
}

#[test]
fn sidebar_first_message_hidden_choice_survives_a_round_trip() {
    let store = WorkspaceStore {
        show_first_message: false,
        group_by: SidebarGroupBy::OneList,
        archived_filter: SidebarArchivedFilter::Only,
        ..WorkspaceStore::default()
    };
    let saved = workspace_store_json(&store);
    assert_eq!(saved["show_first_message"], false);
    let restored = parse_workspace_store(&saved);
    assert!(!restored.show_first_message);
    assert_eq!(restored.group_by, SidebarGroupBy::OneList);
    assert_eq!(restored.archived_filter, SidebarArchivedFilter::Only);
}

#[test]
fn sidebar_row_preferences_are_independent_and_backward_compatible() {
    for summary in [false, true] {
        for updated in [false, true] {
            let store = WorkspaceStore {
                show_first_message: summary,
                show_updated: updated,
                ..WorkspaceStore::default()
            };
            let saved = workspace_store_json(&store);
            let restored = parse_workspace_store(&saved);
            assert_eq!(
                (restored.show_first_message, restored.show_updated),
                (summary, updated)
            );
        }
    }
    for invalid in [
        Value::Null,
        serde_json::json!("false"),
        serde_json::json!(0),
    ] {
        let store = parse_workspace_store(
            &serde_json::json!({"show_first_message": false, "show_updated": invalid}),
        );
        assert!(!store.show_first_message);
        assert!(store.show_updated);
    }
    assert!(parse_workspace_store(&serde_json::json!({"show_first_message": false})).show_updated);
}

#[test]
fn sidebar_first_message_can_be_enabled_again() {
    let mut store = parse_workspace_store(&serde_json::json!({
        "show_first_message": false,
    }));
    store.show_first_message = true;
    let saved = workspace_store_json(&store);
    assert_eq!(saved["show_first_message"], true);
    assert!(parse_workspace_store(&saved).show_first_message);
}

#[test]
fn workspace_store_reads_the_view_choices() {
    let parsed = parse_workspace_store(&serde_json::json!({
        "workspaces": [],
        "group_by": "one_list",
        "archived_filter": "only",
    }));
    assert_eq!(parsed.group_by, SidebarGroupBy::OneList);
    assert_eq!(parsed.archived_filter, SidebarArchivedFilter::Only);

    // A store written during the two-mode experiment still loads: the legacy
    // boolean maps onto the current enum.
    let legacy = parse_workspace_store(&serde_json::json!({
        "workspaces": [],
        "group_by_workspace": false,
    }));
    assert_eq!(legacy.group_by, SidebarGroupBy::OneList);

    // A store written while the tree mode existed falls back to grouped.
    let tree = parse_workspace_store(&serde_json::json!({
        "workspaces": [],
        "group_by": "workspace_tree",
    }));
    assert_eq!(tree.group_by, SidebarGroupBy::Workspace);

    // Non-string values fall back to the defaults.
    let bad = parse_workspace_store(&serde_json::json!({
        "workspaces": [],
        "group_by": 7,
        "archived_filter": false,
    }));
    assert_eq!(bad.group_by, SidebarGroupBy::Workspace);
    assert_eq!(bad.archived_filter, SidebarArchivedFilter::Hide);
}

/// Local noon today: far enough from midnight that whole-day offsets (even
/// across a DST change) land on the intended calendar date.
fn local_noon() -> SystemTime {
    let noon = chrono::Local::now()
        .date_naive()
        .and_hms_opt(12, 0, 0)
        .expect("noon is a valid time");
    SystemTime::from(
        noon.and_local_timezone(chrono::Local)
            .earliest()
            .expect("noon exists in the local zone"),
    )
}

fn days_before(now: SystemTime, days: u64) -> SystemTime {
    now - Duration::from_secs(days * 86_400)
}

#[test]
fn date_buckets_follow_local_calendar_days() {
    let now = local_noon();
    for (days, expected) in [
        (0, DateBucket::Today),
        (1, DateBucket::Yesterday),
        (2, DateBucket::ThisWeek),
        (6, DateBucket::ThisWeek),
        (7, DateBucket::ThisMonth),
        (29, DateBucket::ThisMonth),
        (30, DateBucket::Older),
        (400, DateBucket::Older),
    ] {
        assert_eq!(
            DateBucket::of(days_before(now, days), now),
            expected,
            "{days} day(s) ago"
        );
    }
    // A timestamp ahead of the clock still lists, as today.
    assert_eq!(
        DateBucket::of(now + Duration::from_secs(3_600), now),
        DateBucket::Today
    );
}

#[test]
fn date_rows_section_sessions_newest_first_with_pins_on_top() {
    let now = local_noon();
    let at = |days| {
        days_before(now, days)
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("after the epoch")
            .as_secs()
    };
    let sessions = vec![
        store_session("old", "/work/alpha", at(45)),
        store_session("today_early", "/work/alpha", at(0) - 3_600),
        store_session("yesterday", "/work/beta", at(1)),
        store_session("today_late", "/work/beta", at(0)),
        store_session("pinned_old", "/work/beta", at(90)),
    ];
    let pinned: HashSet<PathBuf> = [sessions[4].path.clone()].into_iter().collect();
    let rows = build_date_sidebar_rows(&sessions, &pinned, now);

    let shape: Vec<String> = rows
        .iter()
        .map(|row| match row {
            SideRow::DateSection { bucket, count } => format!("{bucket:?}:{count}"),
            SideRow::Session(ix) => sessions[*ix].id.clone(),
            _ => "other".into(),
        })
        .collect();
    assert_eq!(
        shape,
        [
            "Pinned:1",
            "pinned_old",
            "Today:2",
            "today_late",
            "today_early",
            "Yesterday:1",
            "yesterday",
            "Older:1",
            "old",
        ]
    );
    // Every session is listed exactly once, and empty buckets get no label.
    let mut listed = session_indices(&rows);
    listed.sort_unstable();
    assert_eq!(listed, vec![0, 1, 2, 3, 4]);
    assert!(build_date_sidebar_rows(&[], &HashSet::new(), now).is_empty());
}

#[test]
fn group_by_date_round_trips_through_its_store_key() {
    assert_eq!(
        SidebarGroupBy::from_key(SidebarGroupBy::Date.as_str()),
        SidebarGroupBy::Date
    );
    assert!(SidebarGroupBy::ALL.contains(&SidebarGroupBy::Date));
}
