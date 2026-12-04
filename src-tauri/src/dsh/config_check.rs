use super::{command_for, output::clean, stage_install, Installation, Paths, Service, Source};
use crate::{
    files::{self, Edit, Result},
    openclaw_config,
    store::Profile,
};
use serde::Deserialize;
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const SERVICE: Service = Service::OpenClaw;
const BRIDGE: &str = "2026.9.5";

#[derive(Deserialize)]
struct Validation {
    valid: bool,
    #[serde(default)]
    issues: Vec<Issue>,
}

#[derive(Deserialize)]
struct Issue {
    path: String,
    message: String,
}

impl Validation {
    fn retired(&self, parent: &str, key: &str) -> bool {
        self.issues.iter().any(|issue| {
            issue.path == parent
                && issue.message.starts_with("Unrecognized key")
                && issue.message.contains(&format!("\"{key}\""))
        })
    }

    fn has_legacy_fields(&self) -> bool {
        self.retired("meta", "lastTouchedAt")
            || self.retired("commands", "ownerDisplay")
            || self.retired("plugins", "installs")
    }

    fn error(&self) -> String {
        let issues = self
            .issues
            .iter()
            .take(12)
            .map(|issue| clean(&format!("{}: {}", issue.path, issue.message)))
            .collect::<Vec<_>>()
            .join("\n");
        format!("OpenClaw 配置校验失败。\n{issues}")
    }
}

fn cli(installation: &Installation, paths: &Paths, config: &Path) -> Result<Command> {
    let mut cmd = command_for(installation, SERVICE)?;
    cmd.env("OPENCLAW_STATE_DIR", &paths.openclaw_state)
        .env("OPENCLAW_CONFIG_PATH", config)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null());
    Ok(cmd)
}

fn validate(installation: &Installation, paths: &Paths, config: &Path) -> Result<Validation> {
    let output = cli(installation, paths, config)?
        .args(["config", "validate", "--json"])
        .output()
        .map_err(|e| format!("无法运行 OpenClaw 配置校验：{e}"))?;
    let report: Validation = serde_json::from_slice(&output.stdout)
        .map_err(|_| format!("OpenClaw 未返回有效的配置校验结果（{}）。", output.status))?;
    if report.valid && !output.status.success() {
        return Err(format!("OpenClaw 配置校验异常退出（{}）。", output.status));
    }
    Ok(report)
}

fn doctor(installation: &Installation, paths: &Paths) -> Result<()> {
    let out = cli(installation, paths, &paths.openclaw_config)?
        .args(["doctor", "--fix", "--non-interactive"])
        .output()
        .map_err(|e| format!("无法运行 OpenClaw 迁移：{e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let reason = detail
        .lines()
        .chain(stdout.lines())
        .find(|line| line.contains(BRIDGE) && line.contains("doctor --fix"))
        .or_else(|| {
            detail
                .lines()
                .chain(stdout.lines())
                .rfind(|line| !line.trim().is_empty())
        })
        .map(clean)
        .unwrap_or_default();
    Err(format!("OpenClaw 迁移未完成（{}）。{reason}", out.status))
}

fn candidate(installation: &Installation, paths: &Paths, edit: &Edit) -> Result<Validation> {
    // Keep relative $include references relative to the real config directory.
    let dir = edit.path.parent().ok_or("OpenClaw 配置路径无效。")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut temp = tempfile::Builder::new()
        .prefix(".api-config-check-")
        .suffix(".json")
        .tempfile_in(dir)
        .map_err(|e| e.to_string())?;
    temp.write_all(&edit.after)
        .and_then(|_| temp.flush())
        .map_err(|e| e.to_string())?;
    validate(installation, paths, temp.path())
}

pub(crate) fn activation_edits(paths: &Paths, profile: &Profile) -> Result<Vec<Edit>> {
    let project =
        || openclaw_config::projection(Edit::load(paths.openclaw_config.clone())?, profile);
    let edits = project()?;
    let Some(installed) = Installation::detect(paths, SERVICE) else {
        return Ok(edits);
    };
    let report = candidate(&installed, paths, &edits[0])?;
    if report.valid {
        return Ok(edits);
    }
    if !report.has_legacy_fields() {
        return Err(report.error());
    }
    // Only migrate a diagnosed legacy live file. The projected provider can also be invalid.
    let live = validate(&installed, paths, &paths.openclaw_config)?;
    if !live.has_legacy_fields()
        || report.issues.iter().any(|issue| {
            !live
                .issues
                .iter()
                .any(|old| old.path == issue.path && old.message == issue.message)
        })
    {
        return Err(report.error());
    }
    let backup = paths
        .state
        .join("backups")
        .join(uuid::Uuid::new_v4().to_string())
        .join("openclaw.before-migration.json");
    let original = edits[0]
        .before
        .as_deref()
        .ok_or("找不到要迁移的 OpenClaw 配置。")?;
    files::replace(&backup, original)?;
    let ensure_current = || -> Result<()> {
        if files::read(&paths.openclaw_config)? != edits[0].before {
            return Err("迁移前配置已被修改，请重试。".into());
        }
        Ok(())
    };
    let migrate = || -> Result<Vec<Edit>> {
        ensure_current()?;
        if let Err(reason) = doctor(&installed, paths) {
            if !(live.retired("plugins", "installs")
                && reason.contains(BRIDGE)
                && reason.contains("doctor --fix"))
            {
                return Err(reason);
            }
            let stage = stage_install(paths, SERVICE, &Installation::npm()?, BRIDGE)?;
            ensure_current()?;
            doctor(
                &Installation {
                    source: Source::Managed,
                    path: stage.path().to_owned(),
                },
                paths,
            )?;
            doctor(&installed, paths)?;
        }
        let refreshed = project()?;
        let final_check = candidate(&installed, paths, &refreshed[0])?;
        if !final_check.valid {
            return Err(final_check.error());
        }
        Ok(refreshed)
    };
    migrate().map_err(|e| format!("{e}\n迁移前的配置备份位于 {}。", backup.display()))
}
