import { useEffect, useRef, useState } from "react";
import {
  Download,
  ExternalLink,
  Loader2,
  Play,
  RotateCw,
  Square,
  Trash2,
} from "lucide-react";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  api,
  desktop,
  errorText,
  type HarnessAction,
  type HarnessStatus,
} from "@/lib/api";
import { Button } from "../ui/button";

const actions = [
  {
    id: "install",
    label: "安装 DeepSeek Harness",
    busy: "正在安装…",
    icon: Download,
  },
  { id: "uninstall", label: "卸载", busy: "正在卸载…", icon: Trash2 },
  { id: "start", label: "启动", busy: "正在启动…", icon: Play },
  { id: "restart", label: "重启", busy: "正在重启…", icon: RotateCw },
  { id: "stop", label: "停止", busy: "正在停止…", icon: Square },
] as const;

const sourceNames = {
  managed: "工具独立安装",
  globalNpm: "npm 全局安装",
  external: "外部安装",
};

export function HarnessActions() {
  const [state, setState] = useState<HarnessStatus | null>(null);
  const [pending, setPending] = useState<HarnessAction | null>(null);
  const [error, setError] = useState("");
  const [statusError, setStatusError] = useState("");
  const version = useRef(0);
  useEffect(() => {
    if (!desktop || pending) return;
    let checking = false;
    const current = ++version.current;
    async function refresh() {
      if (checking || document.hidden) return;
      checking = true;
      try {
        const result = await api.harnessStatus();
        if (current === version.current) {
          setState(result);
          setStatusError("");
        }
      } catch (e) {
        if (current === version.current) {
          setState(null);
          setStatusError(errorText(e));
        }
      } finally {
        checking = false;
      }
    }
    void refresh();
    const timer = window.setInterval(refresh, 4000);
    window.addEventListener("focus", refresh);
    return () => {
      ++version.current;
      window.clearInterval(timer);
      window.removeEventListener("focus", refresh);
    };
  }, [pending]);

  async function run(id: HarnessAction) {
    ++version.current;
    setPending(id);
    setError("");
    try {
      setState(
        await api.harnessControl(
          id,
          id === "uninstall" ? (state?.installation ?? undefined) : undefined,
        ),
      );
    } catch (e) {
      setError(errorText(e));
    } finally {
      setPending(null);
    }
  }

  const installation = state?.installation;
  const url =
    pending === "stop" || pending === "restart" || pending === "uninstall"
      ? null
      : state?.url;
  const enabled = {
    install: !state?.installed,
    uninstall: installation && installation.source !== "external",
    start: state?.installed && !url,
    restart: !!url,
    stop: !!url,
  };
  const status = !desktop
    ? "仅桌面端可检测"
    : statusError
      ? "检测失败"
      : !state
        ? "正在检测…"
        : url
          ? "运行中"
          : state.installed
            ? "已安装 · 未启动"
            : "未安装";
  return (
    <nav className="harness-toolbar" aria-label="DeepSeek Harness 服务">
      <span className="harness-status" role="status" title={installation?.path}>
        <i data-running={!!url} />
        {status}
        {installation && <span>· {sourceNames[installation.source]}</span>}
      </span>
      <div className="harness-buttons">
        {actions
          .filter(
            ({ id }) => id !== (state?.installed ? "install" : "uninstall"),
          )
          .map(({ id, label, busy, icon: Icon }) => (
            <Button
              key={id}
              variant="quiet"
              size="compact"
              title={
                id === "uninstall"
                  ? installation?.source === "external"
                    ? "请使用原安装工具卸载"
                    : installation?.path
                  : undefined
              }
              disabled={!desktop || !state || !!pending || !enabled[id]}
              onClick={() => void run(id)}
            >
              {pending === id ? (
                <Loader2 size={14} className="animate-spin" />
              ) : (
                <Icon size={14} />
              )}
              {pending === id ? busy : label}
            </Button>
          ))}
      </div>
      {installation?.source === "external" && (
        <span className="harness-status">请使用原安装工具卸载</span>
      )}
      {url && (
        <a
          className="harness-url"
          href={url}
          title="使用默认浏览器打开"
          onClick={(event) => {
            event.preventDefault();
            void openUrl(url).catch((e) => setError(errorText(e)));
          }}
        >
          {new URL(url).origin}
          <ExternalLink size={13} />
        </a>
      )}
      {(error || statusError) && (
        <div className="error-message harness-error" role="alert">
          {error || statusError}
        </div>
      )}
    </nav>
  );
}
