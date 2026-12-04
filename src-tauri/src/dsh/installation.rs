use super::{quiet_command, search, terminate, Paths, Result, Service};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Seek},
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

const REMOVING: &str = ".api-config-tool-uninstalling";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    Managed,
    GlobalNpm,
    External,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installation {
    pub source: Source,
    pub path: PathBuf,
}

fn global_modules(prefix: &Path) -> PathBuf {
    prefix.join(if cfg!(windows) {
        "node_modules"
    } else {
        "lib/node_modules"
    })
}

// The npm on PATH can have a different global prefix, particularly with nvm.
pub(super) fn npm_prefix(binary: &Path, service: Service) -> Option<&Path> {
    let bin_dir = binary.parent()?;
    #[cfg(windows)]
    let prefix = bin_dir;
    #[cfg(not(windows))]
    let prefix = {
        if bin_dir.file_name()? != "bin" {
            return None;
        }
        bin_dir.parent()?
    };
    let package = global_modules(prefix).join(service.package());
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(package.join("package.json")).ok()?).ok()?;
    if manifest["name"] != service.package() {
        return None;
    }
    let entry = manifest["bin"][service.bin()]
        .as_str()
        .or_else(|| manifest["bin"].as_str())?
        .trim_start_matches("./");
    if !Path::new(entry)
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
        || !package.join(entry).is_file()
    {
        return None;
    }
    #[cfg(windows)]
    {
        if !binary.extension()?.eq_ignore_ascii_case("cmd") {
            return None;
        }
        let shim = fs::read_to_string(binary)
            .ok()?
            .replace('\\', "/")
            .to_ascii_lowercase();
        let points_to_package = ["%dp0%/", "%~dp0"].iter().any(|base| {
            let command = format!(
                "\"{base}node_modules/{}/{}\" %*",
                service.package(),
                entry.to_ascii_lowercase()
            );
            shim.lines().any(|line| line.trim_end().ends_with(&command))
        });
        if !points_to_package {
            return None;
        }
    }
    #[cfg(not(windows))]
    if fs::canonicalize(binary).ok()? != fs::canonicalize(package.join(entry)).ok()? {
        return None;
    }
    Some(prefix)
}

pub(super) fn package_version(modules: &Path, service: Service) -> Option<Version> {
    let manifest = fs::read(modules.join(service.package()).join("package.json")).ok()?;
    let package: serde_json::Value = serde_json::from_slice(&manifest).ok()?;
    if package["name"] != service.package() {
        return None;
    }
    Version::parse(package["version"].as_str()?).ok()
}

pub(super) struct ExternalVersion {
    path: PathBuf,
    checked: Instant,
    version: Option<String>,
}

impl ExternalVersion {
    pub(super) fn lookup(path: &Path, cache: &mut Option<Self>) -> Option<String> {
        if let Some(hit) = cache {
            if hit.path == path && hit.checked.elapsed() < Duration::from_secs(60) {
                return hit.version.clone();
            }
        }
        let version = Self::query(path);
        *cache = Some(Self {
            path: path.to_owned(),
            checked: Instant::now(),
            version: version.clone(),
        });
        version
    }

    fn query(path: &Path) -> Option<String> {
        let mut output = tempfile::tempfile().ok()?;
        let mut cmd = quiet_command(path);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let mut child = cmd
            .arg("--version")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(output.try_clone().ok()?)
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                _ => {
                    let _ = terminate(&mut child);
                    return None;
                }
            }
        }
        let mut text = String::new();
        output.rewind().ok()?;
        output.take(4096).read_to_string(&mut text).ok()?;
        text.split_whitespace()
            .find_map(|word| Version::parse(word.trim_start_matches('v')).ok())
            .map(|v| v.to_string())
    }
}

impl Installation {
    pub(super) fn detect(paths: &Paths, service: Service) -> Option<Self> {
        let path = paths.state.join(service.dir());
        if path.join(service.entry()).is_file() || path.join(REMOVING).is_file() {
            return Some(Self {
                source: Source::Managed,
                path,
            });
        }
        let binary = if cfg!(windows) {
            search(&format!("{}.exe", service.bin()))
                .or_else(|| search(&format!("{}.cmd", service.bin())))
        } else {
            search(service.bin())
        }?;
        Some(Self::external(binary, service))
    }

    fn external(path: PathBuf, service: Service) -> Self {
        let source = if npm_prefix(&path, service).is_some() {
            Source::GlobalNpm
        } else {
            Source::External
        };
        Self { path, source }
    }

    pub(super) fn version(&self, service: Service) -> Option<Version> {
        let modules = match self.source {
            Source::Managed => self.path.join("node_modules"),
            Source::GlobalNpm => global_modules(npm_prefix(&self.path, service)?),
            Source::External => return None,
        };
        package_version(&modules, service)
    }

    pub(super) fn check_change(&self, paths: &Paths, service: Service) -> Result<()> {
        match self.source {
            Source::Managed => {
                let root = fs::canonicalize(&self.path)
                    .map_err(|e| format!("无法访问 Harness 安装目录：{e}"))?;
                let expected = fs::canonicalize(&paths.state)
                    .map_err(|e| e.to_string())?
                    .join(service.dir());
                if root != expected {
                    return Err("独立安装目录指向其他位置，请检查安装路径。".into());
                }
                let protected = [&paths.dsh, &paths.openclaw_config, &paths.openclaw_state];
                if protected.iter().any(|p| {
                    p.starts_with(&self.path)
                        || fs::canonicalize(p).is_ok_and(|data| data.starts_with(&root))
                }) {
                    return Err("用户配置位于程序目录内，请先将用户数据迁出，再操作。".into());
                }
            }
            Source::GlobalNpm => {
                Self::npm()?;
            }
            Source::External => {
                return Err(format!(
                    "请使用原安装工具更新或卸载：{}",
                    self.path.display()
                ))
            }
        }
        Ok(())
    }

    pub(super) fn npm() -> Result<PathBuf> {
        search(if cfg!(windows) { "npm.cmd" } else { "npm" })
            .ok_or_else(|| "找不到 npm，请安装 Node.js 和 npm 后重新打开本工具。".into())
    }

    pub(super) fn uninstall(&self, paths: &Paths, service: Service) -> Result<()> {
        self.check_change(paths, service)?;
        if self.source == Source::GlobalNpm {
            let prefix = npm_prefix(&self.path, service).ok_or("安装来源已变化，请刷新后重试。")?;
            let result = quiet_command(Self::npm()?)
                .args([
                    "uninstall",
                    "--global",
                    "--ignore-scripts",
                    "--no-audit",
                    "--no-fund",
                    "--prefix",
                ])
                .arg(prefix)
                .arg(service.package())
                .output()
                .map_err(|e| format!("无法运行 npm：{e}"))?;
            if !result.status.success() || npm_prefix(&self.path, service).is_some() {
                return Err(format!(
                    "npm 未能从 {} 卸载程序，请检查写入权限或文件占用。",
                    prefix.display()
                ));
            }
            return Ok(());
        }
        // Keep the marker until the last step so interrupted removals remain retryable
        // even after node_modules, the bundled npm, or the launcher has been removed.
        let remove = || -> io::Result<()> {
            let marker = self.path.join(REMOVING);
            match fs::File::create_new(&marker) {
                Ok(_) => (),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e),
            }
            for entry in fs::read_dir(&self.path)? {
                let entry = entry?;
                if entry.file_name() == REMOVING {
                    continue;
                }
                if entry.file_type()?.is_dir() {
                    fs::remove_dir_all(entry.path())?;
                } else {
                    fs::remove_file(entry.path())?;
                }
            }
            fs::remove_file(marker)?;
            fs::remove_dir(&self.path)
        };
        remove().map_err(|e| format!("卸载失败，请关闭占用程序 的进程后重试：{e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "exercises npm global install and uninstall in a temporary prefix"]
    fn removes_only_the_selected_npm_package() {
        let temp = tempfile::tempdir().unwrap();
        let fixture = temp.path().join("fixture");
        let prefix = temp.path().join("global prefix");
        fs::create_dir(&fixture).unwrap();
        fs::write(
            fixture.join("package.json"),
            r#"{"name":"@deepseek-ai/dsh","version":"0.0.0","bin":{"dsh":"cli.js"}}"#,
        )
        .unwrap();
        fs::write(fixture.join("cli.js"), "#!/usr/bin/env node\n").unwrap();
        let result = quiet_command(Installation::npm().unwrap())
            .args([
                "install",
                "--global",
                "--install-links",
                "--ignore-scripts",
                "--no-audit",
                "--no-fund",
                "--prefix",
            ])
            .arg(&prefix)
            .arg(&fixture)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let binary = prefix.join(if cfg!(windows) { "dsh.cmd" } else { "bin/dsh" });
        let keep = prefix.join("keep.txt");
        fs::write(&keep, "keep").unwrap();
        let install = Installation::external(binary.clone(), Service::Dsh);
        assert_eq!(install.source, Source::GlobalNpm);
        install
            .uninstall(&Paths::test(temp.path()), Service::Dsh)
            .unwrap();
        assert!(!binary.exists());
        assert!(keep.is_file());
    }

    #[test]
    fn matches_the_actual_npm_launch_target() {
        let temp = tempfile::tempdir().unwrap();
        let prefix = temp.path();
        #[cfg(windows)]
        let (modules, binary) = (prefix.join("node_modules"), prefix.join("dsh.cmd"));
        #[cfg(not(windows))]
        let (modules, binary) = (prefix.join("lib/node_modules"), prefix.join("bin/dsh"));
        let package = modules.join(Service::Dsh.package());
        let entry = package.join("lib/bin.js");
        fs::create_dir_all(entry.parent().unwrap()).unwrap();
        fs::create_dir_all(binary.parent().unwrap()).unwrap();
        fs::write(&entry, "").unwrap();
        fs::write(
            package.join("package.json"),
            r#"{"name":"@deepseek-ai/dsh","version":"0.2.2-rc.5","bin":{"dsh":"lib/bin.js"}}"#,
        )
        .unwrap();
        fs::write(&binary, "other launcher").unwrap();
        assert!(npm_prefix(&binary, Service::Dsh).is_none());
        fs::remove_file(&binary).unwrap();
        #[cfg(windows)]
        fs::write(
            &binary,
            r#""%_prog%" "%dp0%\node_modules\@deepseek-ai\dsh\lib\bin.js" %*"#,
        )
        .unwrap();
        #[cfg(not(windows))]
        std::os::unix::fs::symlink(&entry, &binary).unwrap();
        assert_eq!(npm_prefix(&binary, Service::Dsh), Some(prefix));
        assert_eq!(
            Installation::external(binary, Service::Dsh).version(Service::Dsh),
            Version::parse("0.2.2-rc.5").ok()
        );
    }
}
