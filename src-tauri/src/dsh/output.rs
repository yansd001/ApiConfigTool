use super::{entry_url, Paths, Service};
use regex::Regex;
use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Read},
    sync::{mpsc, Arc, LazyLock, Mutex},
    thread,
    time::Duration,
};

const MAX_LINES: usize = 40;
const MAX_LINE_BYTES: u64 = 4096;
const STREAMS: [&str; 2] = ["stderr", "stdout"];

#[derive(Default)]
struct Tail {
    lines: VecDeque<String>,
    omitted: bool,
}

pub(super) struct Output {
    tails: Arc<Mutex<[Tail; 2]>>,
    drained: mpsc::Receiver<()>,
}

pub(super) fn clean(line: &str) -> String {
    static ANSI: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap());
    static CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r#"(?i)(\b(?:bearer|basic)\s+|(?:api[_-]?key|access[_-]?token|refresh[_-]?token|token|password|secret)["']?\s*[:=]\s*|--(?:api-key|token|password)\s+)(?:"[^"]*"|'[^']*'|[^\s,;&#}\]]+)"#
    ).unwrap()
    });
    static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bsk-[A-Za-z0-9_-]{8,}").unwrap());
    let plain = ANSI.replace_all(line, "");
    let plain: String = plain
        .chars()
        .filter(|c| !c.is_control() || *c == '\t')
        .collect();
    let masked = CREDENTIAL.replace_all(plain.trim(), "${1}[已隐藏]");
    KEY.replace_all(&masked, "[已隐藏]").into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn captures_final_unterminated_error_and_bounds_each_stream() {
        let paths = Paths::test(Path::new("test"));
        let (ready, _receiver) = mpsc::sync_channel(1);
        let stdout = format!(
            "{}invalid byte: \u{fffd}\n{}",
            "booting\n".repeat(90),
            "x".repeat(20000)
        );
        let stderr = b"\x1b[31mInvalid config\x1b[0m\nmeta: Unrecognized key lastTouchedAt\napiKey=\"private value\"";
        let output = Output::capture(Service::OpenClaw, &stderr[..], Cursor::new(stdout), ready);
        let report = output.failure(&paths, Service::OpenClaw, "exit code: 78".into());
        assert!(report.starts_with("exit code: 78：meta: Unrecognized key lastTouchedAt\n"));
        assert!(report.contains("[stderr]\nInvalid config"));
        assert!(report.contains("[stdout]\n（已省略较早的输出）"));
        assert!(report.contains("（已省略过长的日志行）"));
        assert!(report.contains("apiKey=[已隐藏]"));
        assert!(!report.contains("private value"));
        assert_eq!(report.matches("booting").count(), MAX_LINES - 2);
    }

    #[test]
    fn readiness_url_is_preserved_but_its_login_token_is_hidden_in_logs() {
        let (ready, url) = mpsc::sync_channel(1);
        let line = b"dsh web: http://127.0.0.1:3100/#token=fixture-secret\n";
        let output = Output::capture(Service::Dsh, std::io::empty(), &line[..], ready);
        assert!(url
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .ends_with("token=fixture-secret"));
        let report = output.failure(&Paths::test(Path::new("test")), Service::Dsh, "exit".into());
        assert!(report.contains("token=[已隐藏]"));
        assert!(!report.contains("fixture-secret"));
    }

    use std::path::Path;
}

impl Output {
    pub(super) fn capture(
        service: Service,
        stderr: impl Read + Send + 'static,
        stdout: impl Read + Send + 'static,
        ready: mpsc::SyncSender<String>,
    ) -> Self {
        let tails = Arc::new(Mutex::new([Tail::default(), Tail::default()]));
        let (done, drained) = mpsc::channel::<()>();
        let streams: [Box<dyn Read + Send>; 2] = [Box::new(stderr), Box::new(stdout)];
        for (index, stream) in streams.into_iter().enumerate() {
            let tails = Arc::clone(&tails);
            let ready = ready.clone();
            let done = done.clone();
            thread::spawn(move || {
                let mut reader = BufReader::new(stream);
                let mut bytes = Vec::new();
                loop {
                    bytes.clear();
                    match reader
                        .by_ref()
                        .take(MAX_LINE_BYTES + 1)
                        .read_until(b'\n', &mut bytes)
                    {
                        Ok(0) | Err(_) => break,
                        Ok(_) => (),
                    }
                    let line = if bytes.len() as u64 > MAX_LINE_BYTES {
                        if !bytes.ends_with(b"\n") && reader.skip_until(b'\n').is_err() {
                            break;
                        }
                        "（已省略过长的日志行）".into()
                    } else {
                        String::from_utf8_lossy(&bytes)
                    };
                    let url = match service {
                        Service::Dsh => entry_url(&line),
                        Service::OpenClaw
                            if line.contains("http server listening")
                                || line.contains("listening on ws") =>
                        {
                            Some(String::new())
                        }
                        _ => None,
                    };
                    let line = clean(&line);
                    if !line.is_empty() {
                        let mut tails = tails.lock().unwrap();
                        let tail = &mut tails[index];
                        if tail.lines.len() == MAX_LINES {
                            tail.lines.pop_front();
                            tail.omitted = true;
                        }
                        tail.lines.push_back(line);
                    }
                    if let Some(url) = url {
                        let _ = ready.try_send(url);
                    }
                }
                drop(done);
            });
        }
        Self { tails, drained }
    }

    pub(super) fn failure(&self, paths: &Paths, service: Service, mut summary: String) -> String {
        // After exit the last pipe reads may still be pending. Descendants can keep pipes open.
        let _ = self.drained.recv_timeout(Duration::from_millis(500));
        let tails = self.tails.lock().unwrap();
        let lines = || tails.iter().flat_map(|tail| tail.lines.iter());
        let reason = lines()
            .find(|line| {
                let text = line.to_lowercase();
                [
                    "unrecognized key",
                    "invalid value",
                    "eaddrinuse",
                    "address already in use",
                    "permission denied",
                    "cannot find module",
                ]
                .iter()
                .any(|pattern| text.contains(pattern))
            })
            .or_else(|| {
                lines().find(|line| {
                    let text = line.to_lowercase();
                    ["error", "invalid", "failed", "blocked", "requires"]
                        .iter()
                        .any(|pattern| text.contains(pattern))
                })
            })
            .or_else(|| lines().find(|line| !line.starts_with("（已省略")));
        if let Some(reason) = reason {
            summary.push_str("：");
            summary.extend(reason.chars().take(220));
        }
        let config = match service {
            Service::Dsh => paths.config(crate::store::AppId::Dsh),
            Service::OpenClaw => paths.openclaw_config.clone(),
        };
        let mut details = vec![summary, format!("配置文件：{}", config.display())];
        for (label, tail) in STREAMS.iter().zip(tails.iter()) {
            if tail.lines.is_empty() {
                continue;
            }
            details.push(format!("[{label}]"));
            if tail.omitted {
                details.push("（已省略较早的输出）".into());
            }
            details.extend(tail.lines.iter().cloned());
        }
        if tails.iter().all(|tail| tail.lines.is_empty()) {
            details.push("进程未输出启动日志。".into());
        }
        details.join("\n")
    }
}
