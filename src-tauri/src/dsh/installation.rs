use super::{quiet_command, search, Paths, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const PACKAGE: &str = "@deepseek-ai/dsh";
pub(super) const MANAGED_ENTRY: &str = "node_modules/@deepseek-ai/dsh/lib/bin.js";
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

// Resolve the prefix of this specific launcher. The npm on PATH can have a different
// global prefix, particularly with nvm or multiple Node installations.
fn npm_prefix(binary: &Path) -> Option<&Path> {
    let bin_dir = binary.parent()?;
    #[cfg(windows)]
    let (prefix, modules) = (bin_dir, bin_dir.join("node_modules"));
    #[cfg(not(windows))]
    let (prefix, modules) = {
        if bin_dir.file_name()? != "bin" {
            return None;
        }
        let prefix = bin_dir.parent()?;
        (prefix, prefix.join("lib/node_modules"))
    };
    let package = modules.join(PACKAGE);
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(package.join("package.json")).ok()?).ok()?;
    if manifest["name"] != PACKAGE {
        return None;
    }
    let entry = manifest["bin"]["dsh"].as_str()?.trim_start_matches("./");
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
                "\"{base}node_modules/{PACKAGE}/{}\" %*",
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

impl Installation {
    pub(super) fn detect(paths: &Paths) -> Option<Self> {
        let path = paths.state.join("deepseek-harness");
        if path.join(MANAGED_ENTRY).is_file() || path.join(REMOVING).is_file() {
            return Some(Self {
                source: Source::Managed,
                path,
            });
        }
        let binary = if cfg!(windows) {
            search("dsh.exe").or_else(|| search("dsh.cmd"))
        } else {
            search("dsh")
        }?;
        Some(Self::external(binary))
    }

    fn external(path: PathBuf) -> Self {
        let source = if npm_prefix(&path).is_some() {
            Source::GlobalNpm
        } else {
            Source::External
        };
        Self { path, source }
    }

    pub(super) fn check_uninstall(&self, paths: &Paths) -> Result<()> {
        match self.source {
            Source::Managed => {
                let root = fs::canonicalize(&self.path)
                    .map_err(|e| format!("无法访问 Harness 安装目录：{e}"))?;
                let expected = fs::canonicalize(&paths.state)
                    .map_err(|e| e.to_string())?
                    .join("deepseek-harness");
                if root != expected {
                    return Err("独立安装目录指向其他位置，请检查安装路径。".into());
                }
                if paths.dsh.starts_with(&self.path)
                    || fs::canonicalize(&paths.dsh).is_ok_and(|data| data.starts_with(&root))
                {
                    return Err(
                        "DSH_HOME 位于程序目录内，请先将 Harness 用户数据迁出，再卸载程序。".into(),
                    );
                }
            }
            Source::GlobalNpm => {
                Self::npm()?;
            }
            Source::External => {
                return Err(format!(
                    "请使用安装此命令的工具卸载：{}",
                    self.path.display()
                ))
            }
        }
        Ok(())
    }

    fn npm() -> Result<PathBuf> {
        search(if cfg!(windows) { "npm.cmd" } else { "npm" })
            .ok_or_else(|| "找不到 npm，无法卸载全局安装。".into())
    }

    pub(super) fn uninstall(&self, paths: &Paths) -> Result<()> {
        self.check_uninstall(paths)?;
        if self.source == Source::GlobalNpm {
            let prefix = npm_prefix(&self.path).ok_or("dsh 安装来源已变化，请刷新后重试。")?;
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
                .arg(PACKAGE)
                .output()
                .map_err(|e| format!("无法运行 npm：{e}"))?;
            if !result.status.success() || npm_prefix(&self.path).is_some() {
                return Err(format!(
                    "npm 未能从 {} 卸载 Harness，请检查写入权限或文件占用。",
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
        remove().map_err(|e| format!("卸载失败，请关闭占用 Harness 的进程后重试：{e}"))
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
        let install = Installation::external(binary.clone());
        assert_eq!(install.source, Source::GlobalNpm);
        install.uninstall(&Paths::test(temp.path())).unwrap();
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
        let package = modules.join(PACKAGE);
        let entry = package.join("lib/bin.js");
        fs::create_dir_all(entry.parent().unwrap()).unwrap();
        fs::create_dir_all(binary.parent().unwrap()).unwrap();
        fs::write(&entry, "").unwrap();
        fs::write(
            package.join("package.json"),
            r#"{"name":"@deepseek-ai/dsh","bin":{"dsh":"lib/bin.js"}}"#,
        )
        .unwrap();
        fs::write(&binary, "other launcher").unwrap();
        assert!(npm_prefix(&binary).is_none());
        fs::remove_file(&binary).unwrap();
        #[cfg(windows)]
        fs::write(
            &binary,
            r#""%_prog%" "%dp0%\node_modules\@deepseek-ai\dsh\lib\bin.js" %*"#,
        )
        .unwrap();
        #[cfg(not(windows))]
        std::os::unix::fs::symlink(&entry, &binary).unwrap();
        assert_eq!(npm_prefix(&binary), Some(prefix));
    }
}
