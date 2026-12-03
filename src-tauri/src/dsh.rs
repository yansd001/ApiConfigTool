use crate::{files::Result, store::Paths, workspace::quiet_command};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tauri::State;
mod installation;
use installation::{Installation, Source};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Install,
    Uninstall,
    Start,
    Restart,
    Stop,
}

#[derive(Serialize)]
pub struct Status {
    installed: bool,
    installation: Option<Installation>,
    url: Option<String>,
}

struct Server {
    child: Child,
    url: String,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = terminate(&mut self.child);
    }
}

#[derive(Clone, Default)]
pub struct Harness(Arc<Mutex<Option<Server>>>);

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

fn launcher(paths: &Paths) -> Result<Command> {
    let installation = Installation::detect(paths).ok_or("请先安装 DeepSeek Harness。")?;
    if installation.source == Source::Managed {
        let private = installation
            .path
            .join("runtime/node_modules/node/bin")
            .join(node_name());
        let node = if private.is_file() {
            private
        } else {
            search(node_name()).ok_or("请安装 Node.js 后重试。")?
        };
        let mut cmd = quiet_command(&node);
        set_node_path(&mut cmd, &node)?;
        cmd.arg(installation.path.join(installation::MANAGED_ENTRY));
        return Ok(cmd);
    }
    Ok(quiet_command(installation.path))
}

fn run_npm(cmd: &mut Command) -> Result<()> {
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
            "安装失败（{}）。请检查 npm 网络连接和 Node.js 版本。\n{detail}",
            output.status
        ));
    }
    Ok(())
}

fn install(paths: &Paths) -> Result<()> {
    if Installation::detect(paths).is_some() {
        return Ok(());
    }
    let npm = search(if cfg!(windows) { "npm.cmd" } else { "npm" })
        .ok_or("请先安装 Node.js 和 npm，然后重新打开本工具。")?;
    fs::create_dir_all(&paths.state).map_err(|_| "无法创建安装目录。")?;
    let stage = tempfile::Builder::new()
        .prefix("dsh-install-")
        .tempdir_in(&paths.state)
        .map_err(|_| "无法创建安装临时目录。")?;
    // Use an isolated runtime when the user's Node is older than the published CLI requires.
    let compatible = search(node_name()).is_some_and(|node| quiet_command(node)
        .args(["-e", "const [a,b]=process.versions.node.split('.').map(Number);process.exit(a>24||a===24&&b>=9?0:1)"])
        .status().is_ok_and(|s| s.success()));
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
        .arg("@deepseek-ai/dsh@latest"),
    )?;
    if !stage
        .path()
        .join("node_modules/@deepseek-ai/dsh/lib/bin.js")
        .is_file()
    {
        return Err("安装包缺少 dsh 启动入口。".into());
    }
    fs::rename(stage.path(), paths.state.join("deepseek-harness"))
        .map_err(|e| format!("无法完成 Harness 安装：{e}"))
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

fn start(paths: &Paths) -> Result<Server> {
    let mut cmd = launcher(paths)?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    if let Some(home) = dirs::home_dir() {
        cmd.current_dir(home);
    }
    let mut child = cmd
        .args(["web", "--no-open", "--host", "127.0.0.1", "--port", "0"])
        .env("DSH_HOME", &paths.dsh)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("无法启动 DeepSeek Harness：{e}"))?;
    let (send, receive) = mpsc::sync_channel(1);
    let stdout = child.stdout.take().unwrap();
    thread::spawn(move || {
        // Continue draining stdout after readiness so later plugin output cannot block the server.
        for line in BufReader::new(stdout)
            .lines()
            .map_while(std::result::Result::ok)
        {
            if let Some(url) = entry_url(&line) {
                let _ = send.try_send(url);
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Err(format!(
                "Harness 启动时退出（{status}）。请检查 Node.js 版本和 Harness Web 配置。"
            ));
        }
        if let Ok(url) = receive.recv_timeout(Duration::from_millis(150)) {
            return Ok(Server { child, url });
        }
        if Instant::now() >= deadline {
            terminate(&mut child)?;
            return Err("等待 Harness 返回 Web 地址超时，已停止本次启动。".into());
        }
    }
}

impl Harness {
    fn operate(
        &self,
        paths: &Paths,
        action: Option<Action>,
        target: Option<&Installation>,
    ) -> Result<Status> {
        let mut server = self.0.lock().map_err(|_| "Harness 状态不可用。")?;
        if let Some(s) = server.as_mut() {
            if s.child.try_wait().map_err(|e| e.to_string())?.is_some() {
                *server = None;
            }
        }
        let installation = Installation::detect(paths);
        if matches!(action, Some(Action::Uninstall)) {
            let current = installation
                .as_ref()
                .ok_or("未找到 DeepSeek Harness 安装。")?;
            if Some(current) != target {
                return Err("安装位置已变化，请刷新后重新卸载。".into());
            }
            current.check_uninstall(paths)?;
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
        match action {
            Some(Action::Install) => install(paths)?,
            Some(Action::Uninstall) => installation.as_ref().unwrap().uninstall(paths)?,
            Some(Action::Start | Action::Restart) if server.is_none() => {
                *server = Some(start(paths)?)
            }
            _ => {}
        }
        let installation = if matches!(action, Some(Action::Install | Action::Uninstall)) {
            Installation::detect(paths)
        } else {
            installation
        };
        Ok(Status {
            installed: installation.is_some(),
            installation,
            url: server.as_ref().map(|s| s.url.clone()),
        })
    }
    pub fn shutdown(&self) {
        if let Ok(mut state) = self.0.lock() {
            state.take();
        }
    }
}

async fn operate(
    harness: State<'_, Harness>,
    paths: State<'_, Paths>,
    action: Option<Action>,
    target: Option<Installation>,
) -> Result<Status> {
    let harness = harness.inner().clone();
    let paths = paths.inner().clone();
    tauri::async_runtime::spawn_blocking(move || harness.operate(&paths, action, target.as_ref()))
        .await
        .map_err(|_| "Harness 操作失败。")?
}

#[tauri::command]
pub async fn harness_status(
    harness: State<'_, Harness>,
    paths: State<'_, Paths>,
) -> Result<Status> {
    operate(harness, paths, None, None).await
}

#[tauri::command]
pub async fn harness_control(
    harness: State<'_, Harness>,
    paths: State<'_, Paths>,
    action: Action,
    target: Option<Installation>,
) -> Result<Status> {
    operate(harness, paths, Some(action), target).await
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
        let bin = root.join(installation::MANAGED_ENTRY);
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        fs::write(&bin, "").unwrap();
        fs::create_dir_all(root.join("runtime")).unwrap();
        let store = paths.state.join("dsh.json");
        fs::write(&store, "profiles").unwrap();
        let target = Installation::detect(&paths).unwrap();
        let harness = Harness::default();
        assert!(harness
            .operate(&paths, Some(Action::Uninstall), None)
            .is_err());
        let data = paths.dsh.clone();
        paths.dsh = root.join("users");
        assert!(harness
            .operate(&paths, Some(Action::Uninstall), Some(&target))
            .is_err());
        assert!(bin.is_file());
        paths.dsh = data;
        fs::create_dir_all(&paths.dsh).unwrap();
        let key = paths.dsh.join(".credentials.yaml");
        fs::write(&key, "fixture").unwrap();
        harness
            .operate(&paths, Some(Action::Uninstall), Some(&target))
            .unwrap();
        assert!(!root.exists());
        assert_eq!(fs::read_to_string(store).unwrap(), "profiles");
        assert_eq!(fs::read_to_string(key).unwrap(), "fixture");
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
                .operate(&paths, Some(Action::Install), None)
                .unwrap()
                .installed
        );
        for action in [Action::Start, Action::Restart] {
            let state = harness.operate(&paths, Some(action), None).unwrap();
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
        let install = Installation::detect(&paths).unwrap();
        // Only uninstall the disposable instance the test itself installed.
        if install.source == Source::Managed {
            let after = harness
                .operate(&paths, Some(Action::Uninstall), Some(&install))
                .unwrap();
            assert!(after.url.is_none());
            assert!(!install.path.exists());
            assert!(paths.config(crate::store::AppId::Dsh).is_file());
        } else {
            assert!(harness
                .operate(&paths, Some(Action::Stop), None)
                .unwrap()
                .url
                .is_none());
        }
    }
}
