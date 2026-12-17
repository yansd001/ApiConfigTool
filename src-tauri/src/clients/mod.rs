use crate::files::Result;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

static CHATGPT_OPERATION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ChatGPTStatus {
    NotInstalled,
    Latest,
    Available,
    External,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Client {
    VSCode,
    ChatGPT,
    Claude,
}

impl Client {
    fn name(self) -> &'static str {
        match self {
            Self::VSCode => "VSCode",
            Self::ChatGPT => "ChatGPT",
            Self::Claude => "Claude",
        }
    }
}

fn wait_for(client: Client, running: bool) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if platform::running()?.contains(&client) == running {
            return Ok(());
        }
        if Instant::now() >= deadline {
            let state = if running {
                "启动"
            } else {
                "退出，请处理应用中的提示后重试"
            };
            return Err(format!("{} 尚未{}。", client.name(), state));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[tauri::command]
pub async fn running_clients() -> Result<Vec<Client>> {
    tauri::async_runtime::spawn_blocking(platform::running)
        .await
        .map_err(|_| "无法读取应用运行状态。")?
}

#[tauri::command]
pub async fn launch_client(client: Client, restart: bool) -> Result<()> {
    let _chatgpt = if client == Client::ChatGPT {
        Some(
            CHATGPT_OPERATION
                .try_lock()
                .map_err(|_| "正在操作 ChatGPT，请稍候。")?,
        )
    } else {
        None
    };
    static LAUNCH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = LAUNCH
        .try_lock()
        .map_err(|_| "正在操作桌面应用，请稍候。")?;
    tauri::async_runtime::spawn_blocking(move || {
        platform::launch(client, restart)?;
        wait_for(client, true)
    })
    .await
    .map_err(|_| "无法打开桌面应用。")?
}

#[tauri::command]
pub async fn check_chatgpt_update() -> Result<ChatGPTStatus> {
    #[cfg(windows)]
    return platform::check_chatgpt_update().await;
    #[cfg(target_os = "macos")]
    return tauri::async_runtime::spawn_blocking(platform::check_chatgpt_update)
        .await
        .map_err(|_| "无法检查 ChatGPT 更新。")?;
    #[cfg(not(any(windows, target_os = "macos")))]
    Err("此功能支持 Windows 和 macOS。".into())
}

#[tauri::command]
pub async fn install_or_update_chatgpt() -> Result<String> {
    let _guard = CHATGPT_OPERATION
        .try_lock()
        .map_err(|_| "正在操作 ChatGPT，请稍候。")?;
    #[cfg(windows)]
    return platform::install_or_update_chatgpt().await;
    #[cfg(target_os = "macos")]
    return tauri::async_runtime::spawn_blocking(platform::install_or_update_chatgpt)
        .await
        .map_err(|_| "无法安装或更新 ChatGPT。")?;
    #[cfg(not(any(windows, target_os = "macos")))]
    platform::install_or_update_chatgpt()
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use super::*;
    pub fn running() -> Result<Vec<Client>> {
        Ok(Vec::new())
    }
    pub fn launch(_: Client, _: bool) -> Result<()> {
        Err("此功能支持 Windows 和 macOS。".into())
    }
    pub fn install_or_update_chatgpt() -> Result<String> {
        Err("此功能支持 Windows 和 macOS。".into())
    }
}
