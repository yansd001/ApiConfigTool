import { useEffect, useRef, useState } from "react";
import {
  Download,
  DownloadCloud,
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
  appNames,
  type ServiceApp,
  desktop,
  errorText,
  type HarnessAction,
  type HarnessInstallation,
  type HarnessRelease,
  type HarnessStatus,
} from "@/lib/api";
import { Button } from "../ui/button";
import { ConfirmDialog } from "../ConfirmDialog";

const installationActions = [
  {
    id: "install",
    label: "安装",
    busy: "正在安装…",
    icon: Download,
  },
  { id: "update", label: "更新", busy: "正在更新…", icon: DownloadCloud },
  { id: "uninstall", label: "卸载", busy: "正在卸载…", icon: Trash2 },
] as const;
const serviceActions = [
  { id: "start", label: "启动", busy: "正在启动…", icon: Play },
  { id: "restart", label: "重启", busy: "正在重启…", icon: RotateCw },
  { id: "stop", label: "停止", busy: "正在停止…", icon: Square },
] as const;

const sourceNames = {
  managed: "工具独立安装",
  globalNpm: "npm 全局安装",
  external: "外部安装",
};

export function HarnessActions({ app }: { app: ServiceApp }) {
  const [state, setState] = useState<HarnessStatus | null>(null);
  const [pending, setPending] = useState<HarnessAction | null>(null);
  const [uninstallTarget, setUninstallTarget] =
    useState<HarnessInstallation | null>(null);
  const [error, setError] = useState("");
  const [check, setCheck] = useState<{
    installed: string;
    result: HarnessRelease | { status: "failed"; message: string };
  } | null>(null);
  const [checkRevision, setCheckRevision] = useState(0);
  const [statusError, setStatusError] = useState("");
  const installedVersion = state?.version;
  const release =
    check?.installed === installedVersion ? check?.result : undefined;
  useEffect(() => {
    if (!desktop || !installedVersion) return;
    let active = true;
    let timer: number;
    async function checkVersion(version: string) {
      let delay = 10 * 60_000;
      try {
        const result = await api.harnessCheckVersion(app, version);
        if (active) setCheck({ installed: version, result });
      } catch (e) {
        delay = 60_000;
        if (active)
          setCheck({
            installed: version,
            result: { status: "failed", message: errorText(e) },
          });
      } finally {
        if (active)
          timer = window.setTimeout(() => void checkVersion(version), delay);
      }
    }
    setCheck(null);
    void checkVersion(installedVersion);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [app, installedVersion, checkRevision]);

  const version = useRef(0);
  useEffect(() => {
    if (!desktop || pending) return;
    let checking = false;
    const current = ++version.current;
    async function refresh() {
      if (checking || document.hidden) return;
      checking = true;
      try {
        const result = await api.harnessStatus(app);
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
  }, [app, pending]);

  async function run(id: HarnessAction, target?: HarnessInstallation) {
    ++version.current;
    setPending(id);
    setError("");
    try {
      const result = await api.harnessControl(app, id, target);
      setState(result);
      if (id === "update" && result.version === installedVersion) {
        // The registry tag may have moved since the button was displayed.
        setCheck(null);
        setCheckRevision((previous) => previous + 1);
      }
      if (id === "dashboard" && result.url) await openUrl(result.url);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setPending(null);
    }
  }

  const installation = state?.installation;
  const message =
    error || statusError || (!pending && state?.lastFailure) || "";
  const [summary, ...details] = message.split("\n");
  const url =
    pending === "stop" ||
    pending === "restart" ||
    pending === "update" ||
    pending === "uninstall"
      ? null
      : state?.url;
  const running = !!state?.running;
  const enabled = {
    install: !state?.installed,
    update: installation && installation.source !== "external",
    uninstall: installation && installation.source !== "external",
    start: state?.installed && !running,
    restart: running,
    stop: running,
  };
  const status = !desktop
    ? "仅桌面端可检测"
    : statusError
      ? "检测失败"
      : !state
        ? "正在检测…"
        : running
          ? "运行中"
          : state.installed
            ? "已安装 · 未启动"
            : "未安装";
  function actionButton({
    id,
    label,
    busy,
    icon: Icon,
  }: (typeof serviceActions | typeof installationActions)[number]) {
    return (
      <Button
        key={id}
        variant="quiet"
        size="compact"
        title={
          id === "update" && release?.status === "available"
            ? `更新至 v${release.version}`
            : id === "uninstall"
              ? installation?.source === "external"
                ? `请使用原安装工具${label}`
                : installation?.path
              : undefined
        }
        disabled={!desktop || !state || !!pending || !enabled[id]}
        onClick={() => {
          if (id === "uninstall") setUninstallTarget(installation ?? null);
          else
            void run(
              id,
              id === "update" ? (installation ?? undefined) : undefined,
            );
        }}
      >
        {pending === id ? (
          <Loader2 size={14} className="animate-spin" />
        ) : (
          <Icon size={14} />
        )}
        {pending === id
          ? busy
          : id === "install"
            ? `安装 ${appNames[app]}`
            : label}
      </Button>
    );
  }
  return (
    <nav className="harness-toolbar" aria-label={`${appNames[app]} 服务`}>
      <div className="harness-buttons" role="group" aria-label="运行控制">
        <span className="harness-status" role="status">
          <i data-running={running} />
          <span>{status}</span>
        </span>
        {serviceActions.map(actionButton)}
        {app === "openclaw" && running && (
          <Button
            variant="quiet"
            size="compact"
            disabled={!!pending}
            onClick={() => void run("dashboard")}
          >
            {pending === "dashboard" ? (
              <Loader2 size={14} className="animate-spin" />
            ) : (
              <ExternalLink size={14} />
            )}
            打开控制台
          </Button>
        )}
        {app === "dsh" && url && (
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
      </div>
      <div
        className="harness-buttons harness-installation"
        role="group"
        aria-label="安装管理"
      >
        {state?.installed && (
          <span className="harness-status" title={installation?.path}>
            <span>
              {installedVersion ? `v${installedVersion}` : "版本未知"}
              {release?.status === "latest" && "（最新版）"}
              {release?.status === "failed" && (
                <span title={release.message}>（检查更新失败）</span>
              )}
              {release?.status === "available" &&
                installation?.source === "external" &&
                `（可更新至 v${release.version}）`}
            </span>
            {installation && <span>· {sourceNames[installation.source]}</span>}
          </span>
        )}
        {installationActions
          .filter(({ id }) =>
            id === "update"
              ? pending === "update" ||
                (release?.status === "available" && enabled.update)
              : id !== (state?.installed ? "install" : "uninstall"),
          )
          .map(actionButton)}
        {installation?.source === "external" && (
          <span className="harness-status">请使用原安装工具更新或卸载</span>
        )}
      </div>
      {uninstallTarget && (
        <ConfirmDialog
          title={`卸载 ${appNames[app]}？`}
          description={`将卸载位于 ${uninstallTarget.path} 的${sourceNames[uninstallTarget.source]}。卸载会停止由本工具启动的服务，并保留用户配置和会话。`}
          confirm="确认卸载"
          destructive
          onCancel={() => setUninstallTarget(null)}
          onConfirm={() => {
            setUninstallTarget(null);
            void run("uninstall", uninstallTarget);
          }}
        />
      )}
      {message && (
        <div className="error-message harness-error">
          <div role="alert">{summary}</div>
          {details.length > 0 && (
            <details key={message}>
              <summary>查看错误详情</summary>
              <pre>{details.join("\n")}</pre>
            </details>
          )}
        </div>
      )}
    </nav>
  );
}
