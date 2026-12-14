use super::*;
use crate::store::Profile;
use tempfile::TempDir;

fn fixture() -> (TempDir, Paths, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::test(dir.path());
    fs::create_dir_all(&paths.codex).unwrap();
    let db = Connection::open(paths.codex.join("state_5.sqlite")).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE threads (
           id TEXT PRIMARY KEY, model_provider TEXT NOT NULL, model TEXT, reasoning_effort TEXT,
           rollout_path TEXT NOT NULL, history_mode TEXT NOT NULL, archived INTEGER, updated_at INTEGER, title TEXT
         );
         INSERT INTO threads VALUES
          ('a','old','before','low','sessions/a.jsonl','paginated',0,15,'private'),
          ('b','custom',NULL,NULL,'archived_sessions/b.jsonl','paginated',1,16,'archive');",
    ).unwrap();
    (dir, paths, db)
}

const CODEX: AppId = AppId::Codex;

fn api() -> Profile {
    Profile {
        name: "new".into(),
        base_url: "https://example.org/v1".into(),
        model: "next-model".into(),
        api_key: "fixture-secret".into(),
        ..Default::default()
    }
}

fn report(snapshot: &Snapshot) -> (usize, usize) {
    let sync = snapshot
        .session_sync
        .as_ref()
        .unwrap_or_else(|| panic!("{:?}", snapshot.warning));
    (sync.updated, sync.skipped)
}

fn matches(db: &Connection, provider: &str, model: Option<&str>, effort: Option<&str>) -> usize {
    db.query_row(
        "SELECT count(*) FROM threads WHERE model_provider=?1 AND model IS ?2 AND reasoning_effort IS ?3",
        params![provider, model, effort], |row| row.get(0),
    ).unwrap()
}

#[test]
fn only_activation_syncs_and_retry_uses_live_config() {
    let (_dir, paths, db) = fixture();
    let config = paths.config(CODEX);
    fs::write(&config, "model_reasoning_effort='high'\n").unwrap();
    let saved = paths.save(CODEX, api(), false).unwrap();
    let id = &saved.profiles[0].id;
    assert!(saved.session_sync.is_none());
    let disabled = paths.for_activation(Some(false));
    assert!(disabled.activate(CODEX, id).unwrap().session_sync.is_none());
    assert!(paths.import(CODEX).unwrap().session_sync.is_none());
    assert!(paths.list(CODEX).unwrap().session_sync.is_none());
    assert_eq!(matches(&db, "old", Some("before"), Some("low")), 1);
    let state = paths.activate(CODEX, id).unwrap();
    assert_eq!(report(&state), (2, 0));
    assert_eq!(matches(&db, "custom", Some("next-model"), Some("high")), 2);
    let before = fs::read_to_string(&config).unwrap();
    let live = before.replace("high", "medium") + "\n[projects.example]\ntrust_level='trusted'\n";
    fs::write(&config, &live).unwrap();
    assert_eq!(report(&paths.sync_codex_sessions().unwrap()), (2, 0));
    assert_eq!(fs::read_to_string(&config).unwrap(), live);
    assert_eq!(
        matches(&db, "custom", Some("next-model"), Some("medium")),
        2
    );
    let backups = paths.state.join("backups");
    let count = fs::read_dir(&backups).unwrap().count();
    assert_eq!(report(&paths.sync_codex_sessions().unwrap()), (0, 0));
    assert_eq!(fs::read_dir(&backups).unwrap().count(), count);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM threads WHERE
        (id='a' AND archived=0 AND updated_at=15 AND title='private') OR
        (id='b' AND archived=1 AND updated_at=16 AND title='archive')",
            [],
            |row| row.get::<_, usize>(0)
        )
        .unwrap(),
        2
    );
    let previous = fs::read_dir(backups)
        .unwrap()
        .flatten()
        .filter_map(|d| fs::read_to_string(d.path().join("codex-sessions.json")).ok())
        .find(|s| s.contains("before"))
        .unwrap();
    assert!(!previous.contains("fixture-secret") && !previous.contains("private"));
    assert!(previous.contains("\"model_provider\": \"old\""));
    assert_eq!(report(&paths.switch_to_account(CODEX).unwrap()), (2, 0));
    assert_eq!(matches(&db, "openai", None, Some("medium")), 2);
}

#[test]
fn selected_profile_and_sqlite_home_override_defaults() {
    let (dir, mut paths, db) = fixture();
    paths.codex_sqlite_home = dir.path().join("unused");
    fs::write(paths.config(CODEX),
        "sqlite_home='.'\nprofile='work'\nmodel_reasoning_effort='low'\n[profiles.work]\nmodel_reasoning_effort='high'\n"
    ).unwrap();
    let snapshot = paths.save(CODEX, api(), true).unwrap();
    assert_eq!(report(&snapshot), (2, 0));
    assert_eq!(matches(&db, "custom", Some("next-model"), Some("high")), 2);
    assert!(!paths.codex_sqlite_home.exists());
    let mut profile = snapshot.profiles[0].clone();
    profile.model = "changed".into();
    profile.api_key = "new-secret".into();
    assert_eq!(report(&paths.save(CODEX, profile, true).unwrap()), (2, 0));
    assert_eq!(matches(&db, "custom", Some("changed"), Some("high")), 2);
}

#[test]
fn locked_and_damaged_legacy_files_are_retryable() {
    let (_dir, paths, db) = fixture();
    db.execute_batch("UPDATE threads SET history_mode='legacy', model_provider='old'")
        .unwrap();
    let locks = paths.codex.join("thread-writer-locks");
    fs::create_dir_all(&locks).unwrap();
    let writer = File::create(locks.join("a.lock")).unwrap();
    writer.try_lock_exclusive().unwrap();
    let a = paths.codex.join("sessions/a.jsonl");
    let b = paths.codex.join("archived_sessions/b.jsonl");
    for path in [&a, &b] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
    }
    let before = "{\"type\":\"session_meta\",\"payload\":{\"id\":\"a\",\"model_provider\":\"old\"}}\n{\"message\":\"old\"}\n";
    fs::write(&a, before).unwrap();
    fs::write(&b, "malformed").unwrap();
    let snapshot = paths.save(CODEX, api(), true).unwrap();
    assert_eq!(report(&snapshot), (0, 2));
    assert!(snapshot.warning.is_some());
    assert_eq!(fs::read_to_string(&a).unwrap(), before);
    assert_eq!(fs::read_to_string(&b).unwrap(), "malformed");
    drop(writer);
    assert_eq!(report(&paths.sync_codex_sessions().unwrap()), (1, 1));
    assert_eq!(
        fs::read_to_string(&a).unwrap(),
        before.replacen("old", "custom", 1)
    );
    assert_eq!(matches(&db, "custom", Some("next-model"), None), 1);
    fs::write(&b, before.replace("\"a\"", "\"b\"")).unwrap();
    assert_eq!(report(&paths.sync_codex_sessions().unwrap()), (1, 0));
    assert_eq!(matches(&db, "custom", Some("next-model"), None), 2);
    // An old migration changed the index but not the header. A retry must
    // repair this even though all three database settings already match.
    db.execute_batch("ALTER TABLE threads DROP COLUMN history_mode")
        .unwrap();
    fs::write(&a, before).unwrap();
    assert_eq!(report(&paths.sync_codex_sessions().unwrap()), (1, 0));
    assert_eq!(
        fs::read_to_string(&a).unwrap(),
        before.replacen("old", "custom", 1)
    );
    let count = || fs::read_dir(paths.state.join("backups")).unwrap().count();
    let after = count();
    assert_eq!(report(&paths.sync_codex_sessions().unwrap()), (0, 0));
    assert_eq!(count(), after);
}

#[test]
fn skips_unrecognized_modes_and_can_retry_after_coordinator_unlocks() {
    let (_dir, paths, db) = fixture();
    db.execute_batch("UPDATE threads SET history_mode='future' WHERE id='a'")
        .unwrap();
    let lock = coordinate(&paths.codex.join("thread-writer-locks")).unwrap();
    let state = paths.save(CODEX, api(), true).unwrap();
    assert!(state.warning.is_some() && state.session_sync.is_none());
    drop(lock);
    let state = paths.sync_codex_sessions().unwrap();
    assert_eq!(report(&state), (1, 1));
    assert!(state.warning.unwrap().contains("会话格式"));
    assert_eq!(matches(&db, "old", Some("before"), Some("low")), 1);
}

#[test]
fn sql_failure_rolls_back_session_changes_without_undoing_configuration() {
    let (_dir, paths, db) = fixture();
    db.execute_batch(
        "CREATE TRIGGER stop BEFORE UPDATE ON threads WHEN old.id='b'
        BEGIN SELECT RAISE(ABORT, 'private error'); END;",
    )
    .unwrap();
    let state = paths.save(CODEX, api(), true).unwrap();
    assert!(state.active_id.is_some() && state.session_sync.is_none());
    assert!(!state.warning.unwrap().contains("private error"));
    assert_eq!(matches(&db, "old", Some("before"), Some("low")), 1);
    db.execute_batch("DROP TRIGGER stop;").unwrap();
    assert_eq!(report(&paths.sync_codex_sessions().unwrap()), (2, 0));
}

#[test]
fn missing_or_unsupported_state_is_never_created_or_replaced() {
    let (dir, paths, _db) = fixture();
    let mut separate = Paths::test(&dir.path().join("separate"));
    let snapshot = separate.save(CODEX, api(), true).unwrap();
    assert_eq!(report(&snapshot), (0, 0));
    assert!(!separate.codex.join("state_5.sqlite").exists());
    separate.codex_sqlite_home = paths.codex.clone();
    assert_eq!(report(&separate.sync_codex_sessions().unwrap()), (2, 0));
    let file = separate.codex.join("state_5.sqlite");
    fs::write(&file, "broken database").unwrap();
    separate.codex_sqlite_home = separate.codex.clone();
    let state = separate.sync_codex_sessions().unwrap();
    assert!(state.session_sync.is_none() && state.warning.is_some());
    assert_eq!(fs::read_to_string(file).unwrap(), "broken database");
}
