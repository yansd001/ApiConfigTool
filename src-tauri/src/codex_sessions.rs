//! Codex app-server restores per-thread settings ahead of config.toml. Modern
//! (paginated) threads take all three from state_5.sqlite. Legacy resume also
//! validates the provider in the rollout header. Never rewrite turn history.
mod legacy;
#[cfg(test)]
mod tests;

use crate::{
    config,
    files::{self, Result},
    store::{AppId, Paths, Snapshot},
};
use fs2::FileExt;
use rusqlite::{params, Connection, OpenFlags, TransactionBehavior};
use serde::Serialize;
use std::{
    fs::{self, File, OpenOptions},
    io::ErrorKind,
    path::{Path, PathBuf},
    time::Duration,
};
use toml_edit::Item;

#[derive(Default, Serialize)]
pub struct Report {
    pub updated: usize,
    pub skipped: usize,
    #[serde(skip)]
    issue: Option<String>,
}

impl Report {
    fn skip(&mut self, reason: impl Into<String>) {
        self.skipped += 1;
        self.issue.get_or_insert_with(|| reason.into());
    }
}

#[derive(PartialEq, Serialize)]
struct Settings {
    model_provider: String,
    model: Option<String>,
    reasoning_effort: Option<String>,
}

#[derive(Serialize)]
struct Thread {
    id: String,
    #[serde(flatten)]
    settings: Settings,
    #[serde(skip)]
    mode: String,
    #[serde(skip)]
    path: PathBuf,
}

pub fn sync(paths: &Paths, snapshot: &mut Snapshot) {
    let warning = match synchronize(paths, snapshot) {
        Ok(mut report) => {
            let warning = report.issue.take().map(|issue| {
                format!(
                    "跳过 {} 个会话。{issue} 处理后可点击「同步会话」重试。",
                    report.skipped
                )
            });
            snapshot.session_sync = Some(report);
            let Some(warning) = warning else { return };
            warning
        }
        Err(reason) => format!("会话未同步。{reason}"),
    };
    snapshot.warning = Some(match snapshot.warning.take() {
        Some(existing) => format!("{warning} {existing}"),
        None => warning,
    });
}

fn synchronize(paths: &Paths, snapshot: &Snapshot) -> Result<Report> {
    // Read the actual config, including preference changes made by Codex since
    // import. A manual retry must never reapply a stored config or credential.
    let source = files::read(&paths.config(AppId::Codex))?;
    let doc = config::toml(files::text(&source)?)?;
    let profile = doc
        .get("profile")
        .and_then(Item::as_str)
        .and_then(|name| doc.get("profiles")?.get(name));
    let setting = |key: &str| {
        profile
            .and_then(|p| p.get(key))
            .or_else(|| doc.get(key))
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or("Codex 的模型设置格式无效。")
            })
            .transpose()
    };
    let target = Settings {
        model_provider: setting("model_provider")?.unwrap_or_else(|| "openai".into()),
        model: setting("model")?,
        reasoning_effort: setting("model_reasoning_effort")?,
    };
    let valid = if snapshot.account_mode {
        target.model_provider == "openai"
    } else {
        target.model_provider == "custom"
            && snapshot.profiles.iter().any(|p| {
                Some(&p.id) == snapshot.active_id.as_ref()
                    && target.model.as_ref() == Some(&p.model)
            })
    };
    if !valid {
        return Err("本机配置与当前选择不一致，请先启用配置。".into());
    }
    let directory = match doc.get("sqlite_home") {
        Some(item) => paths
            .codex
            .join(item.as_str().ok_or("sqlite_home 路径无效。")?),
        None => paths.codex_sqlite_home.clone(),
    };
    let database = directory.join("state_5.sqlite");
    if !database
        .try_exists()
        .map_err(|_| "无法检查 Codex 会话数据库。")?
    {
        if paths.codex.join("sessions").exists() || paths.codex.join("archived_sessions").exists() {
            return Err(
                "未找到支持的 state_5.sqlite。请先用新版 Codex 打开本地会话再同步。".into(),
            );
        }
        return Ok(Report::default());
    }
    let mut db = Connection::open_with_flags(
        &database,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| "无法打开 Codex 会话数据库，请检查文件权限。")?;
    db.busy_timeout(Duration::from_secs(2))
        .map_err(|_| DB_ERROR)?;
    db.pragma_update(None, "trusted_schema", false)
        .map_err(|_| DB_ERROR)?;

    // Match Codex's WriterLockCoordinator: block new writers while inspecting
    // existing locks. Do not delete or forcibly unlock any client's files.
    let locks = paths.codex.join("thread-writer-locks");
    let _coordination = coordinate(&locks)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| DB_ERROR)?;
    let mut report = Report::default();
    let mut changes =
        candidates(&tx, &target).map_err(|_| "无法读取 Codex 会话设置，请确认会话库版本兼容。")?;
    changes.retain(|thread| {
        if !matches!(thread.mode.as_str(), "paginated" | "legacy") {
            report.skip("暂不支持此版本的会话格式。");
            return false;
        }
        if !writer_idle(&locks, &thread.id) {
            report.skip("会话正在使用或无法加锁，请完全退出 Codex。");
            return false;
        }
        true
    });
    if changes.is_empty() {
        return Ok(report);
    }

    // Keep the old values only. Copying the SQLite file would miss the WAL,
    // include unrelated private data and make later restores destructive.
    let previous: Vec<_> = changes.iter().filter(|t| t.settings != target).collect();
    if !previous.is_empty() {
        let backup = paths
            .state
            .join("backups")
            .join(uuid::Uuid::new_v4().to_string())
            .join("codex-sessions.json");
        let metadata = serde_json::json!({
            "database": database, "target": target, "threads": previous,
        });
        files::replace(&backup, &files::encode(&metadata))
            .map_err(|_| "无法备份原会话设置，已停止同步。")?;
    }

    // Commit the indexed sessions together, including archived threads. Do
    // not touch updated_at, archive flags, user identities, or message bodies.
    for thread in changes.iter().filter(|t| t.mode == "paginated") {
        update(&tx, thread, &target)?;
        report.updated += 1;
    }
    tx.commit().map_err(|_| DB_ERROR)?;

    // One file at a time bounds memory and isolates missing or damaged rollouts.
    for thread in changes.iter().filter(|t| t.mode == "legacy") {
        match update_legacy(paths, &mut db, thread, &target) {
            Ok(changed) => report.updated += usize::from(changed),
            Err(reason) => report.skip(reason),
        }
    }
    Ok(report)
}

const DB_ERROR: &str = "无法写入 Codex 会话库，请完全退出 Codex 后点击「同步会话」重试。";

fn coordinate(directory: &Path) -> Result<File> {
    fs::create_dir_all(directory).map_err(|_| DB_ERROR)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(".coordination.lock"))
        .map_err(|_| DB_ERROR)?;
    file.try_lock_exclusive().map_err(|_| DB_ERROR)?;
    Ok(file)
}

fn writer_idle(directory: &Path, id: &str) -> bool {
    if id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return false;
    }
    match OpenOptions::new()
        .read(true)
        .write(true)
        .open(directory.join(format!("{id}.lock")))
    {
        Ok(file) => file.try_lock_exclusive().is_ok(),
        Err(e) => e.kind() == ErrorKind::NotFound,
    }
}

fn candidates(db: &Connection, target: &Settings) -> rusqlite::Result<Vec<Thread>> {
    // Prior to Codex's paginated history migration all rollouts were legacy.
    let has_mode: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('threads') WHERE name='history_mode')",
        [],
        |row| row.get(0),
    )?;
    let mode = if has_mode { "history_mode" } else { "'legacy'" };
    // Also inspect legacy headers when the index already matches. A previous
    // migration may have updated SQLite but left session_meta pointing elsewhere.
    let mut query = db.prepare(&format!(
        "SELECT id, model_provider, model, reasoning_effort, rollout_path, {mode}
         FROM threads
         WHERE {mode} IS NOT 'paginated' OR model_provider IS NOT ?1
            OR model IS NOT ?2 OR reasoning_effort IS NOT ?3"
    ))?;
    let rows = query.query_map(
        params![target.model_provider, target.model, target.reasoning_effort],
        |row| {
            Ok(Thread {
                id: row.get(0)?,
                settings: Settings {
                    model_provider: row.get(1)?,
                    model: row.get(2)?,
                    reasoning_effort: row.get(3)?,
                },
                path: PathBuf::from(row.get::<_, String>(4)?),
                mode: row.get(5)?,
            })
        },
    )?;
    rows.collect()
}

fn update(db: &Connection, thread: &Thread, target: &Settings) -> Result<()> {
    let old = &thread.settings;
    let changed = db
        .prepare_cached(
            "UPDATE threads SET model_provider=?1, model=?2, reasoning_effort=?3
         WHERE id=?4 AND model_provider IS ?5 AND model IS ?6 AND reasoning_effort IS ?7",
        )
        .and_then(|mut query| {
            query.execute(params![
                target.model_provider,
                target.model,
                target.reasoning_effort,
                thread.id,
                old.model_provider,
                old.model,
                old.reasoning_effort,
            ])
        })
        .map_err(|_| DB_ERROR)?;
    if changed != 1 {
        return Err("会话已被其他程序修改。".into());
    }
    Ok(())
}

fn update_legacy(
    paths: &Paths,
    db: &mut Connection,
    thread: &Thread,
    target: &Settings,
) -> Result<bool> {
    let edit = legacy::prepare(
        &paths.codex,
        &thread.path,
        &thread.id,
        &target.model_provider,
    )?;
    if edit.is_none() && thread.settings == *target {
        return Ok(false);
    }
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| DB_ERROR)?;
    update(&tx, thread, target)?;
    if let Some(edit) = &edit {
        files::commit(std::slice::from_ref(edit), &paths.state.join("backups"))?;
    }
    if tx.commit().is_err() {
        if let Some(edit) = edit {
            if files::read(&edit.path)?.as_ref() == Some(&edit.after) {
                if let Some(before) = edit.before {
                    files::replace(&edit.path, &before)?;
                }
            }
        }
        return Err(DB_ERROR.into());
    }
    Ok(true)
}
