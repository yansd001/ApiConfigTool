use super::{wait_for, ChatGPTStatus, Client, Result};
use objc2::rc::{autoreleasepool, Retained};
use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use objc2_foundation::{NSString, NSURL};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

fn bundles(client: Client) -> &'static [&'static str] {
    match client {
        Client::VSCode => &["com.microsoft.VSCode"],
        Client::ChatGPT => &["com.openai.codex", "com.openai.chat"],
        Client::Claude => &["com.anthropic.claudefordesktop"],
    }
}

fn external_bundle(id: &str, path: Option<Retained<NSString>>) -> bool {
    match id {
        // Current ChatGPT and the older Codex.app share this bundle identifier.
        "com.openai.codex" => {
            path.is_some_and(|p| Path::new(&p.to_string()).ends_with("ChatGPT.app"))
        }
        "com.microsoft.VSCode" => path.is_some_and(|p| {
            PathBuf::from(p.to_string())
                .parent()
                .is_some_and(|dir| !dir.join(crate::workspace::MANAGED_MARKER).is_file())
        }),
        _ => true,
    }
}

fn instances(client: Client) -> Vec<Retained<NSRunningApplication>> {
    let mut apps = Vec::new();
    for &id in bundles(client) {
        let running =
            NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(id));
        apps.extend(
            running
                .to_vec()
                .into_iter()
                .filter(|app| external_bundle(id, app.bundleURL().and_then(|url| url.path()))),
        );
    }
    apps
}

fn installed_url(client: Client) -> Option<Retained<NSURL>> {
    let workspace = NSWorkspace::sharedWorkspace();
    bundles(client).iter().find_map(|&id| {
        let identifier = NSString::from_str(id);
        if id != "com.openai.codex" {
            return workspace
                .URLForApplicationWithBundleIdentifier(&identifier)
                .filter(|url| external_bundle(id, url.path()));
        }
        workspace
            .URLsForApplicationsWithBundleIdentifier(&identifier)
            .to_vec()
            .into_iter()
            .find(|url| external_bundle(id, url.path()))
    })
}

pub fn running() -> Result<Vec<Client>> {
    autoreleasepool(|_| {
        Ok([Client::VSCode, Client::ChatGPT, Client::Claude]
            .into_iter()
            .filter(|&client| !instances(client).is_empty())
            .collect())
    })
}

pub fn launch(client: Client, restart: bool) -> Result<()> {
    autoreleasepool(|_| {
        let apps = instances(client);
        let url = apps
            .first()
            .and_then(|app| app.bundleURL())
            .or_else(|| installed_url(client))
            .ok_or_else(|| format!("未找到 {}，请先安装桌面应用。", client.name()))?;
        if restart && !apps.is_empty() {
            for app in apps {
                if !app.terminate() && !app.isTerminated() {
                    return Err(format!("无法退出 {}。", client.name()));
                }
            }
            wait_for(client, false)?;
        }
        if NSWorkspace::sharedWorkspace().openURL(&url) {
            Ok(())
        } else {
            Err(format!("无法打开 {}。", client.name()))
        }
    })
}

const CASK: &str = "homebrew/cask/chatgpt";

fn brew_path() -> Option<&'static str> {
    ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"]
        .into_iter()
        .find(|path| Path::new(path).is_file())
}

fn brew(path: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(path)
        .args(args)
        .env("HOMEBREW_NO_INSTALL_CLEANUP", "1")
        .env("HOMEBREW_NO_ENV_HINTS", "1")
        .env("NONINTERACTIVE", "1")
        .stdin(Stdio::null())
        .output()
        .map_err(|_| "无法启动 Homebrew，请在终端运行 brew doctor 检查安装。")?;
    if !output.status.success() {
        return Err(format!(
            "Homebrew 操作失败，请在终端运行 brew {} 查看详情。",
            args.join(" ")
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn silently_close_chatgpt() -> Result<()> {
    autoreleasepool(|_| {
        for app in instances(Client::ChatGPT) {
            if !app.forceTerminate() && !app.isTerminated() {
                return Err("无法静默退出 ChatGPT，更新已取消。".into());
            }
        }
        Ok(())
    })?;
    wait_for(Client::ChatGPT, false)
}

fn chatgpt_path() -> Result<Option<PathBuf>> {
    let default = PathBuf::from("/Applications/ChatGPT.app");
    if default
        .try_exists()
        .map_err(|_| "无法读取 ChatGPT 安装目录。")?
    {
        return Ok(Some(default));
    }
    autoreleasepool(|_| {
        let Some(url) = installed_url(Client::ChatGPT) else {
            return Ok(None);
        };
        let path = PathBuf::from(url.path().ok_or("无法读取 ChatGPT 路径。")?.to_string());
        Ok(path
            .try_exists()
            .map_err(|_| "无法读取 ChatGPT 安装目录。")?
            .then_some(path))
    })
}

fn managed(casks: &str) -> bool {
    casks.lines().any(|name| name == "chatgpt" || name == CASK)
}

fn version(raw: &str) -> Result<[u64; 3]> {
    // Calendar versions may contain a zero-padded month.
    let mut components = raw.trim().split('.');
    let mut values = [0; 3];
    for value in &mut values {
        *value = components
            .next()
            .and_then(|v| v.parse().ok())
            .ok_or("无法识别 ChatGPT 版本号。")?;
    }
    if components.next().is_some() {
        return Err("无法识别 ChatGPT 版本号。".into());
    }
    Ok(values)
}

pub fn check_chatgpt_update() -> Result<ChatGPTStatus> {
    let Some(path) = chatgpt_path()? else {
        return Ok(ChatGPTStatus::NotInstalled);
    };
    let Some(bin) = brew_path() else {
        return Ok(ChatGPTStatus::External);
    };
    if !managed(&brew(bin, &["list", "--cask", "--full-name", "-1"])?) {
        return Ok(ChatGPTStatus::External);
    }
    // ChatGPT can update itself independently of Homebrew's installation receipt.
    let output = Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
        .arg(path.join("Contents/Info.plist"))
        .output()
        .map_err(|_| "无法读取 ChatGPT 版本。")?;
    if !output.status.success() {
        return Err("无法读取 ChatGPT 版本。".into());
    }
    let installed = version(&String::from_utf8_lossy(&output.stdout))?;
    let cask: serde_json::Value = tauri::async_runtime::block_on(async {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .build()?
            .get("https://formulae.brew.sh/api/cask/chatgpt.json")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
    })
    .map_err(|_| "无法获取 Homebrew 的 ChatGPT 最新版本，请检查网络后重试。")?;
    let latest = version(
        cask["version"]
            .as_str()
            .ok_or("Homebrew 未返回 ChatGPT 版本。")?,
    )?;
    Ok(if installed < latest {
        ChatGPTStatus::Available
    } else {
        ChatGPTStatus::Latest
    })
}

pub fn install_or_update_chatgpt() -> Result<String> {
    let bin = brew_path()
        .ok_or("未找到 Homebrew，请先从 brew.sh 安装。已有 ChatGPT 可在应用内检查更新。")?;
    let casks = brew(bin, &["list", "--cask", "--full-name", "-1"])?;
    if managed(&casks) {
        match check_chatgpt_update()? {
            ChatGPTStatus::Available => {}
            ChatGPTStatus::Latest => return Ok("ChatGPT 暂无可用更新。".into()),
            _ => return Err("无法确认 ChatGPT 更新来源，已取消更新。".into()),
        }
        silently_close_chatgpt()?;
        brew(bin, &["upgrade", "--cask", "--greedy", "--no-quit", CASK])?;
        return match check_chatgpt_update()? {
            ChatGPTStatus::Latest => Ok("ChatGPT 已静默更新。".into()),
            _ => Err("未能确认 ChatGPT 更新完成，请在应用内检查更新。".into()),
        };
    }
    if casks.lines().any(|name| name.ends_with("/chatgpt")) || chatgpt_path()?.is_some() {
        return Err("已检测到其他渠道安装的 ChatGPT，请在应用内检查更新。".into());
    }
    brew(bin, &["install", "--cask", CASK])?;
    Ok("ChatGPT 已安装。".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_chatgpt_calendar_versions_numerically() {
        assert!(version("26.912.99999").unwrap() < version("26.1212.42035").unwrap());
        assert_eq!(version("26.0912.1").unwrap(), version("26.912.1").unwrap());
        assert!(version("26.0912").is_err());
        assert!(version("26.0912.1-beta").is_err());
        assert!(version("26.0912.1.2").is_err());
    }

    #[test]
    fn chatgpt_does_not_match_the_older_codex_app() {
        autoreleasepool(|_| {
            let matches =
                |path| external_bundle("com.openai.codex", Some(NSString::from_str(path)));
            assert!(matches("/Applications/ChatGPT.app"));
            assert!(!matches("/Applications/Codex.app"));
            assert!(!matches("/Applications/MyChatGPT.app"));
        });
    }
}
