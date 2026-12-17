import { useCallback, useEffect, useRef, useState } from "react";
import { DownloadCloud, ExternalLink, Loader2, RefreshCw, RotateCw } from "lucide-react";
import {
  api,
  desktop,
  errorText,
  type AppId,
  type ChatGPTStatus,
  type DesktopClient,
} from "@/lib/api";
import { Button } from "../ui/button";

const clients: Record<AppId, DesktopClient[]> = {
  codex: ["vscode", "chatgpt"],
  claude: ["vscode"],
  "claude-desktop": ["claude"],
  dsh: [],
  openclaw: [],
};
const names = { vscode: "VSCode", chatgpt: "ChatGPT", claude: "Claude" };

const checkMessages: Record<ChatGPTStatus, string> = {
  notInstalled: "尚未安装 ChatGPT。",
  latest: "ChatGPT 暂无可用更新。",
  available: "ChatGPT 有新版本可用。",
  external: "请在 ChatGPT 应用内检查更新。",
};

export function ClientActions({
  app,
  disabled,
  installingChatGPT,
  onInstallChatGPT,
  onNotice,
  onError,
}: {
  app: AppId;
  disabled: boolean;
  installingChatGPT: boolean;
  onInstallChatGPT: () => Promise<void>;
  onNotice: (message: string) => void;
  onError: (message: string) => void;
}) {
  const [running, setRunning] = useState<DesktopClient[] | null>(null);
  const [pending, setPending] = useState<DesktopClient | null>(null);
  const [statusError, setStatusError] = useState("");
  const [chatgpt, setChatGPT] = useState<ChatGPTStatus | null>(null);
  const [checking, setChecking] = useState(false);
  const [checkError, setCheckError] = useState("");
  const [manualCheck, setManualCheck] = useState(0);
  const requested = useRef(false);
  const active = desktop && app === "codex" && !installingChatGPT;

  useEffect(() => {
    if (!active) {
      setChatGPT(null);
      setChecking(false);
      setCheckError("");
      requested.current = false;
      return;
    }
    let cancelled = false;
    let timer: number;
    async function check() {
      const manual = requested.current;
      requested.current = false;
      setChecking(true);
      try {
        const result = await api.checkChatGPTUpdate();
        if (cancelled) return;
        setChatGPT(result);
        setCheckError("");
        if (manual) onNotice(checkMessages[result]);
      } catch (e) {
        if (cancelled) return;
        setChatGPT(null);
        setCheckError(errorText(e));
      } finally {
        if (!cancelled) {
          setChecking(false);
          timer = window.setTimeout(check, 10 * 60_000);
        }
      }
    }
    timer = window.setTimeout(check, 0);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [active, manualCheck, onNotice]);
  const version = useRef(0);
  const refresh = useCallback(async () => {
    const current = ++version.current;
    try {
      const next = await api.runningClients();
      if (current === version.current) {
        setRunning(next);
        setStatusError("");
      }
    } catch (reason) {
      if (current === version.current) {
        setRunning(null);
        setStatusError(errorText(reason));
      }
    }
  }, []);

  useEffect(() => {
    onError("");
    if (!desktop) return;
    const update = () => {
      if (!document.hidden) void refresh();
    };
    update();
    const timer = window.setInterval(update, 5000);
    window.addEventListener("focus", update);
    document.addEventListener("visibilitychange", update);
    return () => {
      ++version.current;
      window.clearInterval(timer);
      window.removeEventListener("focus", update);
      document.removeEventListener("visibilitychange", update);
    };
  }, [app, refresh, onError]);

  const missing = chatgpt === "notInstalled" && !running?.includes("chatgpt");
  const available = chatgpt === "available";
  const checkTitle = checkError
    ? `检查 ChatGPT 更新失败，点击重试。\n${checkError}`
    : "检查 ChatGPT 更新";

  async function launch(client: DesktopClient, restart: boolean) {
    setPending(client);
    onError("");
    try {
      await api.launchClient(client, restart);
    } catch (reason) {
      onError(errorText(reason));
    } finally {
      await refresh();
      setPending(null);
    }
  }

  return (
    <>
      {clients[app].map((client) => {
        const restart = running?.includes(client) ?? false;
        if (client === "chatgpt" && missing) return null;
        const Icon =
          pending === client ? Loader2 : restart ? RotateCw : ExternalLink;
        return (
          <Button
            key={client}
            variant="quiet"
            size="compact"
            title={statusError || undefined}
            disabled={
              disabled || !desktop || running === null || pending !== null ||
              (client === "chatgpt" && installingChatGPT)
            }
            onClick={() => void launch(client, restart)}
          >
            <Icon
              size={14}
              className={pending === client ? "animate-spin" : undefined}
            />
            {restart ? "重启" : "打开"} {names[client]}
          </Button>
        );
      })}
      {app === "codex" && (installingChatGPT || missing || available) && (
        <Button
          variant="quiet"
          size="compact"
          title={missing
            ? navigator.platform.startsWith("Mac")
              ? "通过 Homebrew 安装 ChatGPT"
              : "通过 WinGet 从 Microsoft Store 安装 ChatGPT"
            : "更新会强制退出 ChatGPT 并静默安装，未保存的内容将丢失"}
          disabled={disabled || !desktop || installingChatGPT || checking || pending === "chatgpt"}
          onClick={() => void onInstallChatGPT()}
        >
          {installingChatGPT ? <Loader2 size={14} className="animate-spin" /> : <DownloadCloud size={14} />}
          {installingChatGPT
            ? "正在静默处理 ChatGPT…"
            : missing
              ? "安装 ChatGPT"
              : "更新 ChatGPT"}
        </Button>
      )}
      {app === "codex" && !missing && !installingChatGPT && (
        <Button
          variant="quiet"
          size={available ? "icon-compact" : "compact"}
          title={checkTitle}
          aria-label="检查 ChatGPT 更新"
          disabled={disabled || !desktop || checking}
          onClick={() => {
            onNotice("");
            requested.current = true;
            setManualCheck((n) => n + 1);
          }}
        >
          <RefreshCw size={14} className={checking ? "animate-spin" : undefined} />
          {!available && (checking ? "检查中…" : checkError ? "检查失败，重试" : "检查更新")}
        </Button>
      )}
    </>
  );
}
