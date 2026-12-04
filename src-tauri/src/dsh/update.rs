use super::{
    installation::{npm_prefix, package_version},
    quiet_command, run_npm, stage_install, start, terminate, Installation, Paths, Result, Server,
    Service, Source,
};
use semver::Version;
use serde::Serialize;
use std::cmp::Ordering;
use std::{fs, path::Path};

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", content = "version", rename_all = "camelCase")]
pub enum ReleaseStatus {
    Latest,
    Available(String),
    Ahead,
}

fn compare_versions(installed: &Version, latest: &Version) -> ReleaseStatus {
    match installed.cmp_precedence(latest) {
        Ordering::Less => ReleaseStatus::Available(latest.to_string()),
        Ordering::Equal => ReleaseStatus::Latest,
        Ordering::Greater => ReleaseStatus::Ahead,
    }
}

fn published_version(npm: &Path, service: Service) -> Result<Version> {
    let output = run_npm(
        quiet_command(npm)
            .arg("view")
            .arg(format!("{}@latest", service.package()))
            .args([
                "version",
                "--json",
                "--prefer-online",
                "--fetch-retries=0",
                "--fetch-timeout=10000",
            ]),
    )?;
    let version: String =
        serde_json::from_slice(&output).map_err(|_| "npm 返回的版本信息无效。")?;
    Version::parse(&version).map_err(|_| "npm 返回的版本号无效。".into())
}

#[tauri::command]
pub async fn harness_check_version(app: Service, version: String) -> Result<ReleaseStatus> {
    let installed = Version::parse(&version).map_err(|_| "本机版本号无效。")?;
    tauri::async_runtime::spawn_blocking(move || {
        let latest = published_version(&Installation::npm()?, app)?;
        Ok(compare_versions(&installed, &latest))
    })
    .await
    .map_err(|_| "版本检查中断。")?
}

fn replace_managed(current: &Path, stage: &Path) -> Result<()> {
    let backup = tempfile::Builder::new()
        .prefix("cli-backup-")
        .tempdir_in(current.parent().ok_or("安装目录无效。")?)
        .map_err(|e| format!("无法创建更新备份：{e}"))?;
    let previous = backup.path().join("previous");
    fs::rename(current, &previous)
        .map_err(|e| format!("无法移动旧版本，请检查程序是否被占用：{e}"))?;
    if let Err(e) = fs::rename(stage, current) {
        if let Err(restore) = fs::rename(&previous, current) {
            let recovery = backup.keep().join("previous");
            return Err(format!(
                "更新失败（{e}），旧版本保存在 {}，恢复失败：{restore}",
                recovery.display()
            ));
        }
        return Err(format!("更新失败，已还原旧版本：{e}"));
    }
    Ok(())
}

pub(super) fn update(
    paths: &Paths,
    service: Service,
    target: &Installation,
    server: &mut Option<Server>,
) -> Result<()> {
    let npm = Installation::npm()?;
    let latest = published_version(&npm, service)?;
    if target
        .version(service)
        .is_some_and(|installed| !installed.cmp_precedence(&latest).is_lt())
    {
        return Ok(());
    }

    // Download and verify the managed replacement while the existing service is still available.
    let stage = match target.source {
        Source::Managed => {
            let stage = stage_install(paths, service, &npm, &latest.to_string())?;
            if package_version(&stage.path().join("node_modules"), service).as_ref()
                != Some(&latest)
            {
                return Err("下载的安装包与目标版本不匹配。".into());
            }
            Some(stage)
        }
        Source::GlobalNpm => None,
        Source::External => return Err("请使用原安装工具更新。".into()),
    };
    if Installation::detect(paths, service).as_ref() != Some(target) {
        return Err("安装位置已变化，请刷新后重试。".into());
    }
    target.check_change(paths, service)?;
    let running = server.is_some();
    if let Some(s) = server.as_mut() {
        terminate(&mut s.child)?;
        *server = None;
    }
    let apply = || -> Result<()> {
        if let Some(stage) = stage {
            replace_managed(&target.path, stage.path())?;
        } else {
            let prefix = npm_prefix(&target.path, service).ok_or("npm 安装来源已变化。")?;
            run_npm(
                quiet_command(npm)
                    .args([
                        "install",
                        "--global",
                        "--engine-strict",
                        "--no-fund",
                        "--no-audit",
                        "--prefix",
                    ])
                    .arg(prefix)
                    .arg(format!("{}@{latest}", service.package())),
            )?;
        }
        if target.version(service).as_ref() != Some(&latest) {
            return Err(format!("更新完成后未能在原安装位置检测到 v{latest}。"));
        }
        Ok(())
    };
    let result = apply();
    if running && Installation::detect(paths, service).as_ref() == Some(target) {
        match start(paths, service) {
            Ok(s) => *server = Some(s),
            Err(e) => {
                return Err(match result {
                    Ok(()) => format!("已更新到 v{latest}，服务重启失败：{e}"),
                    Err(update_error) => format!("{update_error}\n服务重启失败：{e}"),
                })
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsh::{Action, Harness};

    #[test]
    fn compares_calendar_and_prerelease_versions_by_semver_precedence() {
        let check = |installed, latest| {
            compare_versions(
                &Version::parse(installed).unwrap(),
                &Version::parse(latest).unwrap(),
            )
        };
        assert_eq!(check("2026.12.2", "2026.12.2"), ReleaseStatus::Latest);
        assert_eq!(
            check("0.2.2-rc.5+local", "0.2.2-rc.5"),
            ReleaseStatus::Latest
        );
        assert_eq!(
            check("0.2.2-rc.5", "0.2.2-rc.10"),
            ReleaseStatus::Available("0.2.2-rc.10".into())
        );
        assert_eq!(check("2026.12.10", "2026.12.2"), ReleaseStatus::Ahead);
    }

    #[test]
    fn failed_managed_swap_restores_original_directory() {
        let temp = tempfile::tempdir().unwrap();
        let current = temp.path().join("cli");
        fs::create_dir(&current).unwrap();
        fs::write(current.join("version"), "old").unwrap();
        assert!(replace_managed(&current, &temp.path().join("missing")).is_err());
        assert_eq!(fs::read_to_string(current.join("version")).unwrap(), "old");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    #[ignore = "downloads both published packages into disposable managed installations"]
    fn updates_managed_services_in_place() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::test(temp.path());
        let harness = Harness::default();
        for service in [Service::Dsh, Service::OpenClaw] {
            let root = paths.state.join(service.dir());
            let entry = root.join(service.entry());
            fs::create_dir_all(entry.parent().unwrap()).unwrap();
            fs::write(
                entry,
                "console.log('dsh web: http://127.0.0.1:3100'); setInterval(() => {}, 60000);",
            )
            .unwrap();
            let manifest = root
                .join("node_modules")
                .join(service.package())
                .join("package.json");
            fs::write(
                manifest,
                serde_json::json!({"name":service.package(), "version":"0.0.0"}).to_string(),
            )
            .unwrap();
            let before = harness.operate(&paths, service, None, None).unwrap();
            assert_eq!(before.version.as_deref(), Some("0.0.0"));
            assert!(harness
                .operate(&paths, service, Some(Action::Update), None)
                .is_err());
            let running = service == Service::Dsh;
            if running {
                harness
                    .operate(&paths, service, Some(Action::Start), None)
                    .unwrap();
            }
            let after = harness
                .operate(
                    &paths,
                    service,
                    Some(Action::Update),
                    before.installation.as_ref(),
                )
                .unwrap();
            assert!(after.version.as_ref().is_some_and(|v| v != "0.0.0"));
            assert_eq!(after.installation, before.installation);
            assert_eq!(after.running, running);
            let current = harness
                .operate(
                    &paths,
                    service,
                    Some(Action::Update),
                    after.installation.as_ref(),
                )
                .unwrap();
            assert_eq!(current.url, after.url);
            assert_eq!(current.version, after.version);
            harness
                .operate(&paths, service, Some(Action::Stop), None)
                .unwrap();
        }
    }
}
