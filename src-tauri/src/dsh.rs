use crate::{files::Result, store::Paths, workspace::quiet_command};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tauri::State;
mod installation;
mod output;
pub(crate) mod config_check;
pub(crate) mod update;
use installation::{ExternalVersion, Installation, Source};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    #[default]
    Dsh,
    OpenClaw,
}

impl Service {
    fn bin(self) -> &'static str {
        match self {
            Self::Dsh => "dsh",
            Self::OpenClaw => "openclaw",
        }
    }
    fn dir(self) -> &'static str {
        match self {
            Self::Dsh => "deepseek-harness",
            Self::OpenClaw => "openclaw-cli",
        }
    }
    fn package(self) -> &'static str {
        match self {
            Self::Dsh => "@deepseek-ai/dsh",
            Self::OpenClaw => "openclaw",
        }
    }
    fn entry(self) -> &'static str {
        match self {
            Self::Dsh => "node_modules/@deepseek-ai/dsh/lib/bin.js",
            Self::OpenClaw => "node_modules/openclaw/openclaw.mjs",
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Install,
    Update,
    Uninstall,
    Start,
    Restart,
    Stop,
    Dashboard,
}

#[derive(Serialize)]
pub struct Status {
    running: bool,
    installed: bool,
    version: Option<String>,
    installation: Option<Installation>,
    url: Option<String>,
    #[serde(rename = "lastFailure")]
    last_failure: Option<String>,
}

struct Server {
    child: Child,
    url: String,
    output: output::Output,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = terminate(&mut self.child);
    }
}

#[derive(Clone, Default)]
pub struct Harness {
    dsh: Arc<Mutex<ServiceState>>,
    openclaw: Arc<Mutex<ServiceState>>,
}

#[derive(Default)]
struct ServiceState {
    server: Option<Server>,
    external_version: Option<ExternalVersion>,
    last_failure: Option<String>,
}

fn search(name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<_> = env::split_paths(&env::var_os("PATH").unwrap_or_default()).collect();
    #[cfg(windows)]
    if let Some(roaming) = dirs::data_dir() {
        dirs.push(roaming.join("npm"));
    }
    #[cfg(unix)]
    dirs.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]);
    dirs.into_iter()
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|file| file.is_file())
}

fn node_name() -> &'static str {
    if cfg!(windows) {
        "node.exe"
    } else {
        "node"
    }
}

fn set_node_path(cmd: &mut Command, node: &Path) -> Result<()> {
    let path = env::var_os("PATH").unwrap_or_default();
    let dirs = node
        .parent()
        .into_iter()
        .map(Path::to_owned)
        .chain(env::split_paths(&path));
    cmd.env(
        "PATH",
        env::join_paths(dirs).map_err(|_| "Node.js 路径无效。")?,
    );
    Ok(())
}

fn launcher(paths: &Paths, service: Service) -> Result<Command> {
    let installation = Installation::detect(paths, service)
        .ok_or_else(|| format!("请先安装 {}。", service.bin()))?;
    command_for(&installation, service)
}

fn command_for(installation: &Installation, service: Service) -> Result<Command> {
    if installation.source == Source::Managed {
        let private = installation.path.join("runtime/node_modules/node/bin")
            .join(node_name());
        let node = if private.is_file() {
            private
        } else {
            search(node_name()).ok_or("请安装 Node.js 后重试。")?
        };
        let mut cmd = quiet_command(&node);
        set_node_path(&mut cmd, &node)?;
        cmd.arg(installation.path.join(service.entry()));
        return Ok(cmd);
    }
    Ok(quiet_command(&installation.path))
}

fn run_npm(cmd: &mut Command) -> Result<Vec<u8>> {
    let output = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("无法运行 npm：{e}"))?;
    if !output.status.success() {
        let errors = String::from_utf8_lossy(&output.stderr);
        let detail = errors
            .lines()
            .filter(|line| line.to_ascii_lowercase().contains("error"))
            .take(5)
            .collect::<Vec<_>>()
            .join("\n");
        return Err(format!(
            "npm 操作失败（{}）。请检查网络连接、写入权限和 Node.js 版本。\n{detail}",
            output.status
        ));
    }
    Ok(output.stdout)
}

fn stage_install(
    paths: &Paths,
    service: Service,
    npm: &Path,
    version: &str,
) -> Result<tempfile::TempDir> {
    fs::create_dir_all(&paths.state).map_err(|_| "无法创建安装目录。")?;
    let stage = tempfile::Builder::new()
        .prefix(&format!("{}-install-", service.bin()))
        .tempdir_in(&paths.state)
        .map_err(|_| "无法创建安装临时目录。")?;
    // Use an isolated runtime when the user's Node is older than the published CLI requires.
    let version_check = match service {
        Service::Dsh => "const [a,b]=process.versions.node.split('.').map(Number);process.exit(a>24||a===24&&b>=9?0:1)",
        Service::OpenClaw => "const [a,b]=process.versions.node.split('.').map(Number);process.exit(a>26||a===26&&b>=1||a===24&&b>=16?0:1)",
    };
    let compatible = search(node_name()).is_some_and(|node| {
        quiet_command(node)
            .args(["-e", version_check])
            .status()
            .is_ok_and(|s| s.success())
    });
    let mut cmd = if compatible {
        quiet_command(npm)
    } else {
        let runtime = stage.path().join("runtime");
        run_npm(
            quiet_command(npm)
                .args(["install", "--no-fund", "--no-audit", "--prefix"])
                .arg(&runtime)
                .args(["node@24", "npm@11"]),
        )?;
        let node = runtime.join("node_modules/node/bin").join(node_name());
        let mut cmd = quiet_command(&node);
        set_node_path(&mut cmd, &node)?;
        cmd.arg(runtime.join("node_modules/npm/bin/npm-cli.js"));
        cmd
    };
    run_npm(
        cmd.args([
            "install",
            "--engine-strict",
            "--no-fund",
            "--no-audit",
            "--prefix",
        ])
        .arg(stage.path())
        .arg(format!("{}@{version}", service.package())),
    )?;
    if !stage.path().join(service.entry()).is_file() {
        return Err(format!("安装包缺少 {} 启动入口。", service.bin()));
    }
    Ok(stage)
}

fn install(paths: &Paths, service: Service) -> Result<()> {
    if Installation::detect(paths, service).is_some() {
        return Ok(());
    }
    let stage = stage_install(paths, service, &Installation::npm()?, "latest")?;
    fs::rename(stage.path(), paths.state.join(service.dir()))
        .map_err(|e| format!("无法完成 {} 安装：{e}", service.bin()))
}

fn entry_url(line: &str) -> Option<String> {
    let (label, address) = line.trim().split_once(": ")?;
    if !label.starts_with("dsh web") {
        return None;
    }
    let url = url::Url::parse(address.trim()).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str() == Some("127.0.0.1")
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.to_string())
}

fn terminate(child: &mut Child) -> Result<()> {
    if child.try_wait().map_err(|e| e.to_string())?.is_some() {
        return Ok(());
    }
    #[cfg(windows)]
    {
        let taskkill = PathBuf::from(env::var_os("SystemRoot").ok_or("无法定位系统目录。")?)
            .join("System32/taskkill.exe");
        let status = quiet_command(taskkill)
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .output()
            .map_err(|e| e.to_string())?
            .status;
        if !status.success() && child.try_wait().map_err(|e| e.to_string())?.is_none() {
            return Err("无法停止 Harness 进程。".into());
        }
    }
    #[cfg(unix)]
    {
        // The web launcher and its workers have a dedicated process group.
        quiet_command("/bin/kill")
            .args(["-TERM", "--", &format!("-{}", child.id())])
            .status()
            .map_err(|e| e.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while child.try_wait().map_err(|e| e.to_string())?.is_none() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(80));
        }
        if child.try_wait().map_err(|e| e.to_string())?.is_none() {
            quiet_command("/bin/kill")
                .args(["-KILL", "--", &format!("-{}", child.id())])
                .status()
                .map_err(|e| e.to_string())?;
            child.kill().ok();
        }
    }
    child.wait().map_err(|e| e.to_string())?;
    Ok(())
}

fn dashboard_url(paths: &Paths) -> Result<String> {
    let run = |flag| -> Result<std::process::Output> {
        launcher(paths, Service::OpenClaw)?
            .args(["dashboard", flag])
            .env("OPENCLAW_CONFIG_PATH", &paths.openclaw_config)
            .env("OPENCLAW_STATE_DIR", &paths.openclaw_state)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .map_err(|_| "无法获取 OpenClaw 控制台地址。".into())
    };
    let output = run("--json")?;
    let address = if output.status.success() {
        let data: serde_json::Value = serde_json::from_slice(&output.stdout)
            .map_err(|_| "OpenClaw 返回的控制台信息无效。")?;
        data["browserUrl"]
            .as_str()
            .or_else(|| data["url"].as_str())
            .map(str::to_owned)
    } else if String::from_utf8_lossy(&output.stderr).contains("unknown option") {
        // Older releases print the authenticated URL and do not support JSON output.
        let output = run("--no-open")?;
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|line| {
                line.trim()
                    .strip_prefix("Dashboard URL: ")
                    .map(str::to_owned)
            })
    } else {
        None
    };
    address
        .and_then(|s| url::Url::parse(s.trim()).ok())
        .filter(|u| {
            matches!(u.scheme(), "http" | "https")
                && matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
        })
        .map(String::from)
        .ok_or_else(|| "未获取到 OpenClaw 本机控制台地址。".into())
}

fn start(paths: &Paths, service: Service) -> Result<Server> {
    let mut cmd = launcher(paths, service)?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    if let Some(home) = dirs::home_dir() {
        cmd.current_dir(home);
    }
    match service {
        Service::Dsh => {
            cmd.args(["web", "--no-open", "--host", "127.0.0.1", "--port", "0"])
                .env("DSH_HOME", &paths.dsh);
        }
        Service::OpenClaw => {
            cmd.args([
                "gateway",
                "run",
                "--bind",
                "loopback",
                "--allow-unconfigured",
            ])
            .env("OPENCLAW_CONFIG_PATH", &paths.openclaw_config)
            .env("OPENCLAW_STATE_DIR", &paths.openclaw_state)
            .env("NO_COLOR", "1");
        }
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("无法启动 {}：{e}", service.bin()))?;
    let (send, receive) = mpsc::sync_channel(1);
    let output = output::Output::capture(
        service,
        child.stderr.take().unwrap(),
        child.stdout.take().unwrap(),
        send,
    );
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Err(output.failure(
                paths,
                service,
                format!("{} 启动时退出（{status}）", service.bin()),
            ));
        }
        match receive.recv_timeout(Duration::from_millis(150)) {
            Ok(url) => return Ok(Server { child, url, output }),
            Err(mpsc::RecvTimeoutError::Disconnected) => thread::sleep(Duration::from_millis(50)),
            Err(mpsc::RecvTimeoutError::Timeout) => (),
        }
        if Instant::now() >= deadline {
            let stopped = terminate(&mut child).map_or_else(
                |e| format!("停止进程失败：{e}"),
                |_| "已停止本次启动".into(),
            );
            return Err(output.failure(
                paths,
                service,
                format!("{} 启动超时（90 秒），{stopped}", service.bin()),
            ));
        }
    }
}

impl Harness {
    fn operate(
        &self,
        paths: &Paths,
        service: Service,
        action: Option<Action>,
        target: Option<&Installation>,
    ) -> Result<Status> {
        let slot = match service {
            Service::Dsh => &self.dsh,
            Service::OpenClaw => &self.openclaw,
        };
        let mut state = slot.lock().map_err(|_| "服务状态不可用。")?;
        let ServiceState {
            server,
            external_version,
            last_failure,
        } = &mut *state;
        if let Some(s) = server.as_mut() {
            if let Some(status) = s.child.try_wait().map_err(|e| e.to_string())? {
                if !status.success() {
                    *last_failure = Some(s.output.failure(
                        paths,
                        service,
                        format!("{} 进程退出（{status}）", service.bin()),
                    ));
                }
                *server = None;
            }
        }
        let installation = Installation::detect(paths, service);
        if matches!(action, Some(Action::Uninstall | Action::Update)) {
            let current = installation.as_ref().ok_or("未找到当前服务的安装。")?;
            if Some(current) != target {
                return Err("安装位置已变化，请刷新后重试。".into());
            }
            current.check_change(paths, service)?;
        }
        if matches!(
            action,
            Some(Action::Restart | Action::Stop | Action::Uninstall)
        ) {
            if let Some(s) = server.as_mut() {
                terminate(&mut s.child)?;
            }
            *server = None;
        }
        let mut url = None;
        match action {
            Some(Action::Dashboard) if service == Service::OpenClaw => {
                if server.is_none() {
                    return Err("OpenClaw 服务已经停止。".into());
                }
                url = Some(dashboard_url(paths)?);
            }
            Some(Action::Install) => install(paths, service)?,
            Some(Action::Update) => {
                update::update(paths, service, installation.as_ref().unwrap(), server)?
            }
            Some(Action::Uninstall) => {
                installation.as_ref().unwrap().uninstall(paths, service)?;
                *last_failure = None;
            }
            Some(Action::Start | Action::Restart) if server.is_none() => {
                *last_failure = None;
                *server = Some(
                    start(paths, service)
                        .inspect_err(|error| *last_failure = Some(error.clone()))?,
                );
            }
            _ => {}
        }
        let installation = if matches!(
            action,
            Some(Action::Install | Action::Update | Action::Uninstall)
        ) {
            Installation::detect(paths, service)
        } else {
            installation
        };
        Ok(Status {
            running: server.is_some(),
            last_failure: if server.is_none() {
                last_failure.clone()
            } else {
                None
            },
            installed: installation.is_some(),
            version: installation.as_ref().and_then(|i| match i.source {
                Source::External => ExternalVersion::lookup(&i.path, external_version),
                _ => i.version(service).map(|v| v.to_string()),
            }),
            installation,
            url: url.or_else(|| {
                server
                    .as_ref()
                    .filter(|s| !s.url.is_empty())
                    .map(|s| s.url.clone())
            }),
        })
    }
    pub fn shutdown(&self) {
        for slot in [&self.dsh, &self.openclaw] {
            if let Ok(mut state) = slot.lock() {
                state.server.take();
            }
        }
    }
}

async fn operate(
    harness: State<'_, Harness>,
    paths: State<'_, Paths>,
    service: Service,
    action: Option<Action>,
    target: Option<Installation>,
) -> Result<Status> {
    let harness = harness.inner().clone();
    let paths = paths.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        harness.operate(&paths, service, action, target.as_ref())
    })
    .await
    .map_err(|_| "Harness 操作失败。")?
}

#[tauri::command]
pub async fn harness_status(
    harness: State<'_, Harness>,
    paths: State<'_, Paths>,
    app: Option<Service>,
) -> Result<Status> {
    operate(harness, paths, app.unwrap_or_default(), None, None).await
}

#[tauri::command]
pub async fn harness_control(
    harness: State<'_, Harness>,
    paths: State<'_, Paths>,
    app: Option<Service>,
    action: Action,
    target: Option<Installation>,
) -> Result<Status> {
    operate(
        harness,
        paths,
        app.unwrap_or_default(),
        Some(action),
        target,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_the_local_login_url_from_the_web_launcher() {
        assert_eq!(
            entry_url("dsh web: http://127.0.0.1:3100/#token=test").as_deref(),
            Some("http://127.0.0.1:3100/#token=test")
        );
        assert!(entry_url("dsh web: https://example.org").is_none());
        assert!(entry_url("plugin: http://127.0.0.1:3100/").is_none());
    }

    #[test]
    fn uninstall_targets_the_displayed_install_and_preserves_user_data() {
        let temp = tempfile::tempdir().unwrap();
        let mut paths = Paths::test(temp.path());
        let root = paths.state.join("deepseek-harness");
        let bin = root.join(Service::Dsh.entry());
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        fs::write(&bin, "").unwrap();
        fs::create_dir_all(root.join("runtime")).unwrap();
        let store = paths.state.join("dsh.json");
        fs::write(&store, "profiles").unwrap();
        let target = Installation::detect(&paths, Service::Dsh).unwrap();
        let harness = Harness::default();
        assert!(harness
            .operate(&paths, Service::Dsh, Some(Action::Uninstall), None)
            .is_err());
        let data = paths.dsh.clone();
        paths.dsh = root.join("users");
        assert!(harness
            .operate(&paths, Service::Dsh, Some(Action::Uninstall), Some(&target))
            .is_err());
        assert!(bin.is_file());
        paths.dsh = data;
        fs::create_dir_all(&paths.dsh).unwrap();
        let key = paths.dsh.join(".credentials.yaml");
        fs::write(&key, "fixture").unwrap();
        harness
            .operate(&paths, Service::Dsh, Some(Action::Uninstall), Some(&target))
            .unwrap();
        assert!(!root.exists());
        assert_eq!(fs::read_to_string(store).unwrap(), "profiles");
        assert_eq!(fs::read_to_string(key).unwrap(), "fixture");
    }

    #[tokio::test]
    #[ignore = "starts an installed OpenClaw CLI with a disposable local gateway"]
    async fn installed_openclaw_gateway_lifecycle() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::test(temp.path());
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let config = serde_json::json!({
            "gateway":{"mode":"local","port":port,"auth":{"mode":"token","token":"only-for-this-local-test"}},
            "agents":{"defaults":{"workspace":temp.path().join("workspace")}},
            "plugins":{"enabled":false}
        });
        fs::create_dir_all(&paths.openclaw_state).unwrap();
        fs::write(&paths.openclaw_config, config.to_string()).unwrap();
        let profile = crate::store::Profile {
            model: "gpt-4o".into(),
            base_url: "http://127.0.0.1:9/v1".into(),
            api_key: "fixture".into(),
            ..Default::default()
        };
        paths
            .save(crate::store::AppId::OpenClaw, profile, true)
            .unwrap();
        let harness = Harness::default();
        for action in [Action::Start, Action::Restart] {
            assert!(
                harness
                    .operate(&paths, Service::OpenClaw, Some(action), None)
                    .unwrap()
                    .running
            );
            let client = reqwest::Client::builder().no_proxy().build().unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if client
                    .get(format!("http://127.0.0.1:{port}/healthz"))
                    .send()
                    .await
                    .is_ok_and(|r| r.status().is_success())
                {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "OpenClaw healthz did not become ready"
                );
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        assert!(
            !harness
                .operate(&paths, Service::OpenClaw, Some(Action::Stop), None)
                .unwrap()
                .running
        );
    }

    #[tokio::test]
    #[ignore = "installs the published npm package and starts the real web server"]
    async fn published_harness_lifecycle() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::test(temp.path());
        let harness = Harness::default();
        let profile = crate::store::Profile {
            name: "Test relay".into(),
            base_url: "http://127.0.0.1:9/v1".into(),
            api_key: "fixture-key".into(),
            model: "test-model".into(),
            ..Default::default()
        };
        paths.save(crate::store::AppId::Dsh, profile, true).unwrap();
        assert!(
            harness
                .operate(&paths, Service::Dsh, Some(Action::Install), None)
                .unwrap()
                .installed
        );
        for action in [Action::Start, Action::Restart] {
            let state = harness
                .operate(&paths, Service::Dsh, Some(action), None)
                .unwrap();
            let url = state.url.unwrap();
            let client = reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap();
            let entry = client.get(&url).send().await.unwrap();
            assert!(entry.status().is_redirection());
            let cookie = entry.headers()["set-cookie"]
                .to_str()
                .unwrap()
                .split(';')
                .next()
                .unwrap();
            let origin = url::Url::parse(&url)
                .unwrap()
                .origin()
                .ascii_serialization();
            let index = client
                .get(origin)
                .header("cookie", cookie)
                .send()
                .await
                .unwrap();
            assert!(
                index.status().is_success(),
                "Web UI HTTP {}",
                index.status()
            );
        }
        let install = Installation::detect(&paths, Service::Dsh).unwrap();
        // Only uninstall the disposable instance the test itself installed.
        if install.source == Source::Managed {
            let after = harness
                .operate(
                    &paths,
                    Service::Dsh,
                    Some(Action::Uninstall),
                    Some(&install),
                )
                .unwrap();
            assert!(after.url.is_none());
            assert!(!install.path.exists());
            assert!(paths.config(crate::store::AppId::Dsh).is_file());
        } else {
            assert!(harness
                .operate(&paths, Service::Dsh, Some(Action::Stop), None)
                .unwrap()
                .url
                .is_none());
        }
    }
}
