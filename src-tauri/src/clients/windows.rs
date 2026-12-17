use super::{wait_for, ChatGPTStatus, Client, Result};
use std::{
    ffi::OsString,
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use windows::{
    core::{Owned, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::{ERROR_NO_MORE_FILES, FILETIME, HANDLE},
        Storage::Packaging::Appx::GetApplicationUserModelId,
        System::{
            Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            RemoteDesktop::ProcessIdToSessionId,
            RestartManager::{
                RmEndSession, RmRegisterResources, RmShutdown, RmStartSession, CCH_RM_SESSION_KEY,
                RM_UNIQUE_PROCESS,
            },
            Threading::{
                GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, CREATE_NO_WINDOW,
                PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
};

struct Process {
    client: Client,
    pid: u32,
    parent: u32,
    path: PathBuf,
    handle: Owned<HANDLE>,
}

fn client_for(name: &str) -> Option<Client> {
    match name.to_ascii_lowercase().as_str() {
        "code.exe" => Some(Client::VSCode),
        "chatgpt.exe" => Some(Client::ChatGPT),
        "claude.exe" => Some(Client::Claude),
        _ => None,
    }
}

fn desktop_install(client: Client, dir: &Path) -> bool {
    match client {
        // Both products also distribute a standalone CLI with the same executable name.
        Client::VSCode => {
            !dir.join(crate::workspace::MANAGED_MARKER).is_file()
                && (dir.join("bin/code.cmd").is_file()
                    || dir.join("resources/app/product.json").is_file())
        }
        Client::Claude => dir.join("resources/app.asar").is_file(),
        Client::ChatGPT => true,
    }
}

fn identify(entry: &PROCESSENTRY32W, session: u32) -> Option<Process> {
    let end = entry.szExeFile.iter().position(|&c| c == 0)?;
    let client = client_for(&String::from_utf16_lossy(&entry.szExeFile[..end]))?;
    let pid = entry.th32ProcessID;
    let mut process_session = 0;
    unsafe { ProcessIdToSessionId(pid, &mut process_session) }.ok()?;
    if process_session != session {
        return None;
    }
    let handle =
        unsafe { Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?) };
    let mut image = vec![0u16; 32768];
    let mut length = image.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            *handle,
            PROCESS_NAME_WIN32,
            PWSTR(image.as_mut_ptr()),
            &mut length,
        )
    }
    .ok()?;
    let path = PathBuf::from(OsString::from_wide(&image[..length as usize]));
    // Recheck the image on the open handle in case the snapshot PID was reused.
    if client_for(path.file_name()?.to_str()?) != Some(client)
        || !desktop_install(client, path.parent()?)
    {
        return None;
    }
    Some(Process {
        client,
        pid,
        parent: entry.th32ParentProcessID,
        handle,
        path,
    })
}

fn processes() -> Result<Vec<Process>> {
    let error = |_| "无法读取本机应用进程。";
    let mut session = 0;
    let mut found = Vec::new();
    unsafe {
        ProcessIdToSessionId(std::process::id(), &mut session).map_err(error)?;
        let snapshot = Owned::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map_err(error)?);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        Process32FirstW(*snapshot, &mut entry).map_err(error)?;
        loop {
            if let Some(process) = identify(&entry, session) {
                found.push(process);
            }
            match Process32NextW(*snapshot, &mut entry) {
                Ok(()) => (),
                Err(e) if e.code() == ERROR_NO_MORE_FILES.to_hresult() => break,
                Err(_) => return Err("无法读取完整的应用进程列表。".into()),
            }
        }
    }
    Ok(found)
}

pub fn running() -> Result<Vec<Client>> {
    let mut result = Vec::new();
    for process in processes()? {
        if !result.contains(&process.client) {
            result.push(process.client);
        }
    }
    Ok(result)
}

fn packaged_id(handle: HANDLE) -> Option<String> {
    let mut id = [0u16; 256];
    let mut size = id.len() as u32;
    unsafe { GetApplicationUserModelId(handle, &mut size, Some(PWSTR(id.as_mut_ptr()))) }
        .ok()
        .ok()?;
    String::from_utf16(id.get(..size.checked_sub(1)? as usize)?).ok()
}

// OpenAI.Codex_2p2nqsd0c76g0 is listed as ChatGPT in the Microsoft Store.
const CHATGPT_STORE_ID: &str = "9PLM9XGG6VKS";

#[derive(serde::Deserialize)]
struct InstalledChatGPT {
    version: String,
    arch: String,
    market: String,
    windows: String,
}

enum WindowsChatGPT {
    Missing,
    External,
    Store(InstalledChatGPT),
}

fn chatgpt_package() -> Result<WindowsChatGPT> {
    let script = r#"
$ErrorActionPreference = 'Stop'
$pkg = Get-AppxPackage -Name OpenAI.Codex | Where-Object PackageFamilyName -eq 'OpenAI.Codex_2p2nqsd0c76g0' | Select-Object -First 1
if ($pkg) {
    [PSCustomObject]@{
        version = $pkg.Version.ToString()
        arch = $pkg.Architecture.ToString()
        market = [Globalization.RegionInfo]::CurrentRegion.TwoLetterISORegionName
        windows = [Environment]::OSVersion.Version.ToString()
    } | ConvertTo-Json -Compress
} elseif (Get-StartApps | Where-Object Name -eq 'ChatGPT') {
    'external'
} else {
    'missing'
}
"#;
    let output = Command::new("powershell.exe")
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
        .map_err(|_| "无法启动 PowerShell 检查 ChatGPT。")?;
    if !output.status.success() {
        return Err("无法读取 ChatGPT 安装状态。".into());
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    match value.as_str() {
        "missing" => Ok(WindowsChatGPT::Missing),
        "external" => Ok(WindowsChatGPT::External),
        _ => serde_json::from_str(&value)
            .map(WindowsChatGPT::Store)
            .map_err(|_| "无法读取本机 ChatGPT 版本。".into()),
    }
}

// Store package versions contain four 16-bit components, including the revision.
fn packed_version(version: &str) -> Result<u64> {
    let mut parts = version.split('.');
    let mut number = 0u64;
    for _ in 0..4 {
        let part = parts
            .next()
            .and_then(|p| p.parse::<u16>().ok())
            .ok_or("无法读取系统或 ChatGPT 版本。")?;
        number = (number << 16) | u64::from(part);
    }
    if parts.next().is_some() {
        return Err("无法读取系统或 ChatGPT 版本。".into());
    }
    Ok(number)
}

fn latest_store_version(local: &InstalledChatGPT, catalog: &serde_json::Value) -> Result<u64> {
    let windows = packed_version(&local.windows)?;
    catalog["Product"]["DisplaySkuAvailabilities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|sku| sku["Sku"]["Properties"]["Packages"].as_array())
        .flatten()
        .filter(|pkg| pkg["PackageFamilyName"] == "OpenAI.Codex_2p2nqsd0c76g0")
        .filter(|pkg| {
            pkg["Architectures"].as_array().is_some_and(|archs| {
                archs.iter().any(|a| {
                    a.as_str()
                        .is_some_and(|a| a.eq_ignore_ascii_case(&local.arch) || a == "neutral")
                })
            })
        })
        .filter(|pkg| {
            pkg["PlatformDependencies"].as_array().is_some_and(|deps| {
                deps.iter().any(|dep| {
                    dep["PlatformName"] == "Windows.Desktop"
                        && dep["MinVersion"].as_u64().is_some_and(|min| min <= windows)
                })
            })
        })
        .filter_map(|pkg| pkg["Version"].as_str()?.parse::<u64>().ok())
        .max()
        .ok_or_else(|| "Microsoft Store 未返回适用于本机的 ChatGPT 版本。".into())
}

async fn store_catalog(local: &InstalledChatGPT) -> Result<serde_json::Value> {
    // WinGet reports an unknown version for Store packages even when an update exists.
    let url = format!("https://displaycatalog.mp.microsoft.com/v7.0/products/{CHATGPT_STORE_ID}");
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|_| "无法创建 Microsoft Store 请求。")?
        .get(url)
        .query(&[("market", local.market.as_str()), ("languages", "en-US")])
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| "无法连接 Microsoft Store，请检查网络后重试。")?
        .json()
        .await
        .map_err(|_| "无法读取 Microsoft Store 版本信息。".into())
}

pub async fn check_chatgpt_update() -> Result<ChatGPTStatus> {
    match tauri::async_runtime::spawn_blocking(chatgpt_package)
        .await
        .map_err(|_| "无法检查 ChatGPT 安装状态。")??
    {
        WindowsChatGPT::Missing => Ok(ChatGPTStatus::NotInstalled),
        WindowsChatGPT::External => Ok(ChatGPTStatus::External),
        WindowsChatGPT::Store(local) => {
            let catalog = store_catalog(&local).await?;
            let latest = latest_store_version(&local, &catalog)?;
            Ok(if has_chatgpt_update(&local.version, latest)? {
                ChatGPTStatus::Available
            } else {
                ChatGPTStatus::Latest
            })
        }
    }
}

fn store_install_arguments(force: bool) -> Vec<String> {
    let mut args = vec![
        "install",
        "--id",
        CHATGPT_STORE_ID,
        "--exact",
        "--source",
        "msstore",
        "--silent",
        "--accept-source-agreements",
        "--accept-package-agreements",
        "--authentication-mode",
        "silent",
        "--disable-interactivity",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    if force {
        args.push("--force".into());
    }
    args
}

fn run_store_install(force: bool) -> Result<()> {
    let winget = dirs::data_local_dir()
        .ok_or("无法定位 WinGet，请在 Microsoft Store 中安装或更新 ChatGPT。")?
        .join(r"Microsoft\WindowsApps\winget.exe");
    // WinGet install upgrades an existing package unless --no-upgrade is set.
    let mut command = Command::new(winget);
    command.args(store_install_arguments(force));
    let status = command
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| "无法启动 WinGet，请在 Microsoft Store 中安装或更新“应用安装程序”后重试。")?;
    winget_result(status.code().unwrap_or(-1) as u32)
}

fn taskkill_arguments(pid: u32) -> [String; 4] {
    ["/F".into(), "/T".into(), "/PID".into(), pid.to_string()]
}

fn root_process_ids(processes: &[(Client, u32, u32)], client: Client) -> Vec<u32> {
    processes
        .iter()
        .filter(|(kind, _, parent_pid)| {
            *kind == client
                && !processes
                    .iter()
                    .any(|(parent_kind, pid, _)| *parent_kind == client && pid == parent_pid)
        })
        .map(|(_, pid, _)| *pid)
        .collect()
}

fn silently_close_chatgpt() -> Result<()> {
    let active: Vec<_> = processes()?
        .into_iter()
        .filter(|process| process.client == Client::ChatGPT)
        .collect();
    if active.is_empty() {
        return Ok(());
    }
    let graph: Vec<_> = active
        .iter()
        .map(|process| (process.client, process.pid, process.parent))
        .collect();
    let roots = root_process_ids(&graph, Client::ChatGPT);
    if roots.is_empty() {
        return Err("无法确定 ChatGPT 主进程，更新已取消。".into());
    }
    let taskkill =
        PathBuf::from(std::env::var_os("SystemRoot").ok_or("无法定位 Windows 进程管理工具。")?)
            .join("System32/taskkill.exe");
    for root in roots {
        let [force, tree, process_flag, process_id] = taskkill_arguments(root);
        let status = Command::new(&taskkill)
            .args([
                force.as_str(),
                tree.as_str(),
                process_flag.as_str(),
                process_id.as_str(),
            ])
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|_| "无法静默退出 ChatGPT，更新已取消。")?;
        if !status.success()
            && processes()?
                .iter()
                .any(|process| process.client == Client::ChatGPT && process.pid == root)
        {
            return Err("无法静默退出 ChatGPT，更新已取消。".into());
        }
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
    loop {
        if processes()?
            .iter()
            .all(|process| process.client != Client::ChatGPT)
        {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            return Err("ChatGPT 尚未完全退出，更新已取消。".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

fn winget_result(code: u32) -> Result<()> {
    match code {
        0 => Ok(()),
        0x80073D02 => Err("Windows 仍检测到 ChatGPT 正在使用，静默更新未完成。".into()),
        0x8A15002B => {
            Err("WinGet 未完成 ChatGPT 更新。请重试，或在 Microsoft Store 中更新。".into())
        }
        _ => Err(format!(
            "安装或更新 ChatGPT 失败（0x{code:08X}），请检查网络或在 Microsoft Store 中重试。"
        )),
    }
}

fn has_chatgpt_update(installed: &str, latest: u64) -> Result<bool> {
    Ok(latest > packed_version(installed)?)
}

pub async fn install_or_update_chatgpt() -> Result<String> {
    match tauri::async_runtime::spawn_blocking(chatgpt_package)
        .await
        .map_err(|_| "无法检查 ChatGPT 安装状态。")??
    {
        WindowsChatGPT::Missing => {
            tauri::async_runtime::spawn_blocking(|| run_store_install(false))
                .await
                .map_err(|_| "ChatGPT 安装任务中断。")??;
            match tauri::async_runtime::spawn_blocking(chatgpt_package)
                .await
                .map_err(|_| "无法验证 ChatGPT 安装状态。")??
            {
                WindowsChatGPT::Store(_) => Ok("ChatGPT 已安装。".into()),
                _ => Err("Microsoft Store 未确认 ChatGPT 安装完成，请检查安装状态后重试。".into()),
            }
        }
        WindowsChatGPT::External => {
            Err("检测到其他渠道安装的 ChatGPT，请在该应用内检查更新。".into())
        }
        WindowsChatGPT::Store(local) => {
            let catalog = store_catalog(&local).await?;
            let latest = latest_store_version(&local, &catalog)?;
            if !has_chatgpt_update(&local.version, latest)? {
                return Ok("ChatGPT 暂无可用更新。".into());
            }
            tauri::async_runtime::spawn_blocking(silently_close_chatgpt)
                .await
                .map_err(|_| "无法关闭 ChatGPT，更新已取消。")??;
            // Store listings use "Unknown" versions, so WinGet's normal update path
            // rejects the package before Store receives the update request. Force the
            // documented Store install flow, then verify the installed package version.
            tauri::async_runtime::spawn_blocking(|| run_store_install(true))
                .await
                .map_err(|_| "ChatGPT 更新任务中断。")??;
            match tauri::async_runtime::spawn_blocking(chatgpt_package)
                .await
                .map_err(|_| "无法验证 ChatGPT 更新状态。")??
            {
                WindowsChatGPT::Store(updated) if packed_version(&updated.version)? >= latest => {
                    Ok("ChatGPT 已更新。".into())
                }
                _ => Err("Microsoft Store 尚未确认 ChatGPT 更新完成，请检查商店或重试。".into()),
            }
        }
    }
}

fn start_menu_id(client: Client) -> Result<String> {
    let name = match client {
        Client::VSCode => "Visual Studio Code",
        _ => client.name(),
    };
    let script = format!(
        "$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.UTF8Encoding]::new($false); \
         (Get-StartApps | Where-Object Name -eq '{name}' | Select-Object -First 1).AppID"
    );
    let output = Command::new("powershell.exe")
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &script,
        ])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
        .map_err(|_| "无法读取 Windows 开始菜单。")?;
    if !output.status.success() {
        return Err("无法读取 Windows 开始菜单。".into());
    }
    let id = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if id.is_empty() {
        return Err(format!(
            "未找到 {}，请检查桌面应用是否已安装。",
            client.name()
        ));
    }
    Ok(id)
}

fn close(processes: &[&Process], client: Client) -> Result<()> {
    let mut apps = Vec::new();
    for process in processes {
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        unsafe { GetProcessTimes(*process.handle, created, exited, kernel, user) }
            .map_err(|_| "无法确认应用进程。")?;
        apps.push(RM_UNIQUE_PROCESS {
            dwProcessId: process.pid,
            ProcessStartTime: *created,
        });
    }
    let mut session = 0;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    unsafe {
        RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr()))
            .ok()
            .map_err(|_| "无法创建 Windows 重启管理器会话。")?;
        let result = RmRegisterResources(session, None, Some(&apps), None)
            .ok()
            .and_then(|_| RmShutdown(session, 0, None).ok());
        let _ = RmEndSession(session);
        result
            .map_err(|_| format!("{} 未能正常退出，请处理应用中的提示后重试。", client.name()))?;
    }
    wait_for(client, false)
}

pub fn launch(client: Client, restart: bool) -> Result<()> {
    let mut instances = processes()?;
    instances.retain(|p| p.client == client);
    // Electron renderers and utility processes exit with their owning desktop process.
    let roots: Vec<_> = instances
        .iter()
        .filter(|p| !instances.iter().any(|other| other.pid == p.parent))
        .collect();
    let target = match roots.first() {
        Some(process) => match packaged_id(*process.handle) {
            Some(id) => HSTRING::from(format!(r"shell:AppsFolder\{id}")),
            None => HSTRING::from(process.path.as_os_str()),
        },
        None => HSTRING::from(format!(r"shell:AppsFolder\{}", start_menu_id(client)?)),
    };
    if restart && !roots.is_empty() {
        close(&roots, client)?;
    }
    let result = unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|_| "无法初始化 Windows 应用启动服务。")?;
        let result = ShellExecuteW(None, PCWSTR::null(), &target, None, None, SW_SHOWNORMAL);
        CoUninitialize();
        result
    };
    if result.0 as isize <= 32 {
        return Err(format!("Windows 无法打开 {}。", client.name()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_only_offers_compatible_newer_chatgpt_packages() {
        let local = InstalledChatGPT {
            version: "26.12.99.0".into(),
            arch: "X64".into(),
            market: "CN".into(),
            windows: "10.0.22631.0".into(),
        };
        let package = |arch: &str, version: &str, min: &str| {
            serde_json::json!({
                "PackageFamilyName": "OpenAI.Codex_2p2nqsd0c76g0",
                "Architectures": [arch],
                "Version": packed_version(version).unwrap().to_string(),
                "PlatformDependencies": [{"PlatformName":"Windows.Desktop","MinVersion":packed_version(min).unwrap()}]
            })
        };
        let catalog = |version: &str| {
            serde_json::json!({"Product":{"DisplaySkuAvailabilities":[
                {"Sku":{"Properties":{"Packages":[
                    package("arm64", "27.0.0.0", "10.0.19041.0"),
                    package("x64", "27.0.0.0", "10.0.25000.0"),
                    package("x64", version, "10.0.19041.0")
                ]}}}
            ]}})
        };
        let current = packed_version("26.12.99.0").unwrap();
        let newer = packed_version("26.12.100.0").unwrap();
        assert_eq!(
            latest_store_version(&local, &catalog("26.12.99.0")),
            Ok(current)
        );
        assert_eq!(
            latest_store_version(&local, &catalog("26.12.100.0")),
            Ok(newer)
        );
        assert!(!has_chatgpt_update(&local.version, current).unwrap());
        assert!(has_chatgpt_update(&local.version, newer).unwrap());
        assert!(latest_store_version(&local, &serde_json::Value::Null).is_err());
    }

    #[tokio::test]
    #[ignore = "queries the current Windows user and the live Microsoft Store catalog"]
    async fn check_local_chatgpt_in_store() {
        println!("{:?}", check_chatgpt_update().await.unwrap());
    }

    #[test]
    fn winget_must_not_report_unknown_version_as_a_successful_update() {
        assert!(winget_result(0).is_ok());
        assert!(winget_result(0x8A15002B).unwrap_err().contains("未完成"));
        assert!(winget_result(0x80073D02).unwrap_err().contains("使用"));
        assert!(winget_result(0x80072EE7)
            .unwrap_err()
            .contains("0x80072EE7"));
    }

    #[test]
    fn update_terminates_only_the_verified_chatgpt_process_tree() {
        assert_eq!(
            taskkill_arguments(4711),
            [
                "/F".to_owned(),
                "/T".to_owned(),
                "/PID".to_owned(),
                "4711".to_owned()
            ]
        );
        let graph = [
            (Client::ChatGPT, 10, 1),
            (Client::ChatGPT, 11, 10),
            (Client::VSCode, 20, 1),
            (Client::ChatGPT, 12, 2),
        ];
        assert_eq!(root_process_ids(&graph, Client::ChatGPT), [10, 12]);
        let install = store_install_arguments(false);
        assert!(install.contains(&"--silent".to_owned()));
        assert!(install.contains(&"--disable-interactivity".to_owned()));
        assert!(install.contains(&"silent".to_owned()));
        assert!(!install.contains(&"--force".to_owned()));
        assert!(store_install_arguments(true).contains(&"--force".to_owned()));
    }
}
