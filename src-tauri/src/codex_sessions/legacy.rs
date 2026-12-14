use crate::files::{Edit, Result};
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    ops::Range,
    path::{Component, Path, PathBuf},
};

const MAX_HEADER: u64 = 4 * 1024 * 1024;
// files::commit retains both versions and re-reads the file before replacement.
const MAX_ROLLOUT: u64 = 128 * 1024 * 1024;
const INVALID: &str = "Codex 会话文件首行无效或与索引不匹配。";
const BAD_PATH: &str = "Codex 会话文件路径无效。";
const READ_ERROR: &str = "无法读取 Codex 会话文件。";

fn rollout_path(home: &Path, path: &Path) -> Result<PathBuf> {
    let path = home.join(path);
    if path.extension().is_none_or(|ext| ext != "jsonl")
        || path.components().any(|c| matches!(c, Component::ParentDir))
    {
        return Err(BAD_PATH.into());
    }
    #[cfg(windows)]
    for component in path.components() {
        use std::path::Prefix;
        match component {
            Component::Prefix(p)
                if !matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) =>
            {
                return Err(BAD_PATH.into());
            }
            Component::Normal(name) if name.to_string_lossy().contains(':') => {
                return Err(BAD_PATH.into());
            }
            _ => {}
        }
    }
    let home = home.canonicalize().map_err(|_| BAD_PATH)?;
    let resolved = path.canonicalize().map_err(|_| BAD_PATH)?;
    if !(resolved.starts_with(home.join("sessions"))
        || resolved.starts_with(home.join("archived_sessions")))
        || !fs::symlink_metadata(path).map_err(|_| BAD_PATH)?.is_file()
    {
        return Err(BAD_PATH.into());
    }
    Ok(resolved)
}

#[derive(Deserialize)]
struct Header<'a> {
    #[serde(rename = "type")]
    kind: String,
    #[serde(borrow)]
    payload: &'a RawValue,
}

#[derive(Deserialize)]
struct Meta<'a> {
    id: String,
    history_mode: Option<String>,
    #[serde(default, borrow, deserialize_with = "present")]
    model_provider: Option<&'a RawValue>,
}

// A literal null must be replaced in place, not treated as an absent key.
fn present<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<&'de RawValue>, D::Error> {
    <&RawValue>::deserialize(d).map(Some)
}

fn patch(line: &[u8], id: &str, provider: &str) -> Result<Option<(Range<usize>, String)>> {
    let json = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
    if !json.trim_ascii_start().starts_with(b"{") {
        return Err(INVALID.into());
    }
    let header: Header = serde_json::from_slice(json).map_err(|_| INVALID)?;
    let payload = header.payload.get();
    let meta: Meta = serde_json::from_str(payload).map_err(|_| INVALID)?;
    if header.kind != "session_meta" || id.is_empty() || meta.id != id || !payload.starts_with('{')
    {
        return Err(INVALID.into());
    }
    match meta.history_mode.as_deref() {
        Some("paginated") => return Ok(None),
        Some("legacy") | None => {}
        _ => return Err(INVALID.into()),
    }
    // Both borrowed RawValue slices point into the original line. Splice only
    // the relevant token, even when other fields contain identical strings.
    let offset = |s: &str| s.as_ptr() as usize - line.as_ptr() as usize;
    let encoded = serde_json::to_string(provider).map_err(|_| INVALID)?;
    if let Some(raw) = meta.model_provider {
        let value = raw.get();
        let old: Option<String> = serde_json::from_str(value).map_err(|_| INVALID)?;
        if old.as_deref() == Some(provider) {
            return Ok(None);
        }
        let start = offset(value);
        Ok(Some((start..start + value.len(), encoded)))
    } else {
        let start = offset(payload) + 1;
        Ok(Some((
            start..start,
            format!("\"model_provider\":{encoded},"),
        )))
    }
}

pub(super) fn prepare(home: &Path, path: &Path, id: &str, provider: &str) -> Result<Option<Edit>> {
    let path = rollout_path(home, path)?;
    let file = File::open(&path).map_err(|_| READ_ERROR)?;
    let size = file.metadata().map_err(|_| READ_ERROR)?.len();
    let mut reader = BufReader::new(file);
    let mut before = Vec::new();
    reader
        .by_ref()
        .take(MAX_HEADER + 1)
        .read_until(b'\n', &mut before)
        .map_err(|_| READ_ERROR)?;
    if before.len() as u64 > MAX_HEADER {
        return Err(INVALID.into());
    }
    let Some((range, value)) = patch(&before, id, provider)? else {
        return Ok(None);
    };
    if size > MAX_ROLLOUT {
        return Err("旧版 Codex 会话文件超过 128 MiB，已跳过。".into());
    }
    let remaining = size.saturating_sub(before.len() as u64) + 1;
    before
        .try_reserve_exact(remaining as usize)
        .map_err(|_| READ_ERROR)?;
    reader
        .take(remaining)
        .read_to_end(&mut before)
        .map_err(|_| READ_ERROR)?;
    if before.len() as u64 != size {
        return Err("Codex 会话文件正在变化，请退出 Codex 后重试。".into());
    }
    let mut after = Vec::new();
    after
        .try_reserve_exact(before.len() - range.len() + value.len())
        .map_err(|_| READ_ERROR)?;
    after.extend_from_slice(&before[..range.start]);
    after.extend_from_slice(value.as_bytes());
    after.extend_from_slice(&before[range.end..]);
    Ok(Some(Edit {
        path,
        before: Some(before),
        after,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(home: &Path, name: &str, content: &str) -> PathBuf {
        let path = home.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn replaces_only_the_legacy_header_token_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let content = concat!(
            "\u{feff}  {\"type\":\"session_meta\",\"payload\":{\"id\":\"a\",",
            "\"history_mode\":\"legacy\",\"nested\":{\"model_provider\":\"old\"},",
            "\"model_provider\" : \"ol\\u0064\", \"text\":\"保留\"}}\r\n",
            "{\"type\":\"turn_context\",\"payload\":{\"model_provider\":\"old\"}}\n"
        );
        let path = write(home, "sessions/2026/rollout-a.jsonl", content);
        let edit = prepare(home, &path, "a", "custom").unwrap().unwrap();
        assert_eq!(fs::read(&path).unwrap(), content.as_bytes());
        assert_eq!(edit.before.unwrap(), content.as_bytes());
        let expected = content.replace("ol\\u0064", "custom");
        assert_eq!(edit.after, expected.as_bytes());
        fs::write(&path, edit.after).unwrap();
        assert!(prepare(home, &path, "a", "custom").unwrap().is_none());
    }

    #[test]
    fn accepts_relative_archived_rollouts_with_missing_or_null_provider() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let path = Path::new("archived_sessions/a.jsonl");
        for field in ["", "\"model_provider\":null,"] {
            let header = format!(r#"{{"type":"session_meta","payload":{{{field}"id":"a"}}}}"#);
            write(home, path.to_str().unwrap(), &header);
            let edit = prepare(home, path, "a", "openai").unwrap().unwrap();
            assert_eq!(
                edit.after,
                br#"{"type":"session_meta","payload":{"model_provider":"openai","id":"a"}}"#
            );
        }
    }

    #[test]
    fn rejects_outside_paths_mismatches_and_corrupt_headers() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let valid = r#"{"type":"session_meta","payload":{"id":"a"}}"#;
        for path in [
            "outside.jsonl",
            "sessions/x.txt",
            "sessions/../outside.jsonl",
        ] {
            let path = write(home, path, valid);
            assert!(prepare(home, &path, "a", "custom").is_err());
        }
        for content in [
            "",
            "\n{}",
            r#"["session_meta",{"id":"a"}]"#,
            r#"{"type":"session_meta","payload":{"id":"b"}}"#,
            r#"{"type":"turn_context","payload":{"id":"a"}}"#,
            r#"{"type":"session_meta","payload":{"id":"a","model_provider":"a","model_provider":"b"}}"#,
            r#"{"type":"session_meta","payload":{"id":"a","model_provider":2}}"#,
        ] {
            let path = write(home, "sessions/a.jsonl", content);
            assert!(prepare(home, &path, "a", "custom").is_err());
        }
    }

    #[test]
    fn never_rewrites_paginated_or_oversized_rollouts() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let header = r#"{"type":"session_meta","payload":{"id":"a","history_mode":"paginated"}}"#;
        let path = write(home, "sessions/a.jsonl", header);
        assert!(prepare(home, &path, "a", "custom").unwrap().is_none());
        fs::write(&path, header.replace("paginated", "legacy") + "\n").unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(MAX_ROLLOUT + 1)
            .unwrap();
        assert!(prepare(home, &path, "a", "custom").is_err());
    }
}
