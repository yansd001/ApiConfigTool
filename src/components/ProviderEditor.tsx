import { useEffect, useMemo, useRef, useState } from "react";
import {
  Code2,
  Eye,
  EyeOff,
  FileSliders,
  Loader2,
  Wallet,
  X,
} from "lucide-react";
import {
  api,
  appNames,
  desktop,
  isServiceApp,
  type ModelInfo,
  errorText,
  type AppId,
  type Profile,
  type Snapshot,
} from "@/lib/api";
import { Button } from "./ui/button";
import { Input, fieldClass } from "./ui/input";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
} from "./ui/dialog";
import { AppGlyph } from "./shell/AppGlyph";
import { ConfirmDialog } from "./ConfirmDialog";
import { BalanceSettings } from "./BalanceSettings";
import { CodexSessionSyncOption } from "./CodexSessionSyncOption";

function modelInfoFor(profile: Profile, rows: ModelInfo[]) {
  const id = profile.model.trim();
  const previous = profile.modelInfo?.id === id ? profile.modelInfo : undefined;
  const found = rows.find((m) => m.id === id);
  if (!found || !previous) return found ?? previous;
  return {
    id,
    vision: found.vision ?? previous.vision,
    contextWindow: found.contextWindow ?? previous.contextWindow,
    maxTokens: found.maxTokens ?? previous.maxTokens,
    reasoning: found.reasoning ?? previous.reasoning,
  };
}

export function ProviderEditor({
  app,
  syncSessions,
  onSyncChange,
  initial,
  onClose,
  onSaved,
  onDirty,
  onBusy,
  initialTab = "basic",
}: {
  app: AppId;
  syncSessions?: boolean;
  onSyncChange: (enabled: boolean) => void;
  initial: Profile;
  onClose: () => void;
  onSaved: (value: Snapshot, activated: boolean) => void;
  onDirty: (dirty: boolean) => void;
  onBusy: (busy: boolean) => void;
  initialTab?: "basic" | "balance";
}) {
  const [draft, setDraft] = useState(initial);
  const [source, setSource] = useState("");
  const baseline = useRef("");
  const [tab, setTab] = useState<"basic" | "source" | "balance">(initialTab);
  const sourceMode = tab === "source";
  const [showKey, setShowKey] = useState(false);
  const [busy, setBusy] = useState(false);
  const [fetching, setFetching] = useState(false);
  const service = isServiceApp(app);
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [info, setInfo] = useState<ModelInfo | null>(null);
  const [lookup, setLookup] = useState(false);
  const request = useRef(0);
  const { baseUrl, apiKey, protocol } = draft;
  const loadModels = useMemo(() => {
    let pending: Promise<ModelInfo[]> | undefined;
    return (refresh = false) => {
      if (!pending || refresh)
        pending = api.models(app, baseUrl, apiKey, protocol);
      return pending;
    };
  }, [app, baseUrl, apiKey, protocol]);

  useEffect(() => {
    setModels([]);
    setFetching(false);
    request.current++;
  }, [loadModels]);

  useEffect(() => {
    if (
      !lookup ||
      !service ||
      !desktop ||
      !baseUrl ||
      !apiKey ||
      !draft.model.trim()
    )
      return;
    let cancelled = false;
    const timer = window.setTimeout(() => {
      void loadModels()
        .then((rows) => {
          if (!cancelled) setModels(rows);
        })
        .catch(() => {});
    }, 450);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [lookup, service, baseUrl, apiKey, draft.model, loadModels]);

  const candidate = useMemo(() => modelInfoFor(draft, models), [draft, models]);
  useEffect(() => {
    if (!service || !desktop || !draft.model.trim()) return;
    let cancelled = false;
    void api
      .inspectModel({ ...draft, modelInfo: candidate })
      .then((result) => {
        if (!cancelled) setInfo(result);
      })
      .catch(() => {
        if (!cancelled) setInfo(null);
      });
    return () => {
      cancelled = true;
    };
  }, [service, draft, candidate]);

  async function prepared(profile: Profile) {
    if (!service || !profile.model.trim()) return profile;
    const sameEndpoint =
      profile.baseUrl === baseUrl &&
      profile.apiKey === apiKey &&
      profile.protocol === protocol;
    const rows = await (
      sameEndpoint
        ? loadModels()
        : api.models(app, profile.baseUrl, profile.apiKey, profile.protocol)
    ).catch(() => []);
    return { ...profile, modelInfo: modelInfoFor(profile, rows) };
  }
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [discard, setDiscard] = useState(false);
  const dirty =
    JSON.stringify(initial) !== JSON.stringify(draft) ||
    (sourceMode && source !== baseline.current);
  useEffect(() => {
    onDirty(dirty);
    return () => onDirty(false);
  }, [dirty, onDirty]);
  useEffect(
    () => () => {
      request.current++;
    },
    [],
  );
  useEffect(() => {
    onBusy(busy);
    return () => onBusy(false);
  }, [busy, onBusy]);
  const update = (key: keyof Profile, value: string) => {
    setDraft((old) => ({
      ...old,
      ...(key === "model" ||
      key === "baseUrl" ||
      key === "apiKey" ||
      key === "protocol"
        ? { modelInfo: undefined }
        : {}),
      [key]: value,
    }));
    setError("");
    setNotice("");
    if (key === "baseUrl" || key === "apiKey") setLookup(false);
    if (key === "baseUrl" || key === "apiKey" || key === "protocol") {
      request.current++;
      setFetching(false);
      setModels([]);
    }
  };
  const close = () => {
    if (!busy) {
      if (dirty) setDiscard(true);
      else onClose();
    }
  };
  async function switchMode(next: "basic" | "source" | "balance") {
    if (next === tab) return;
    setError("");
    setNotice("");
    setBusy(true);
    try {
      if (next === "source") {
        const preview = await api.preview(app, await prepared(draft));
        setSource(preview);
        baseline.current = preview;
      } else if (sourceMode && source !== baseline.current) {
        setDraft(await api.parse(app, draft, source));
      }
      setTab(next);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  }
  async function save(activate: boolean) {
    setError("");
    setNotice("");
    setBusy(true);
    try {
      let profile = draft;
      const editedSource = sourceMode && source !== baseline.current;
      if (editedSource) {
        profile = await api.parse(app, draft, source);
      }
      profile = await prepared(profile);
      if (profile.configText !== null && (!editedSource || service)) {
        profile = { ...profile, configText: await api.preview(app, profile) };
      }
      const snapshot = await api.save(app, profile, activate, syncSessions);
      onSaved(snapshot, activate);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  }
  async function fetchModels() {
    const generation = ++request.current;
    setFetching(true);
    setError("");
    setNotice("");
    try {
      const rows = await loadModels(true);
      if (generation === request.current) {
        setModels(rows);
        setNotice(`已获取 ${rows.length} 个模型，可在模型输入框中选择。`);
      }
    } catch (e) {
      if (generation === request.current) setError(errorText(e));
    } finally {
      if (generation === request.current) setFetching(false);
    }
  }
  async function validateSource() {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await api.parse(app, draft, source);
      setNotice("配置校验通过。");
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  }
  const fileName = service
    ? `${appNames[app]} 提供商 · JSON`
    : app === "codex"
      ? "config.toml"
      : app === "claude"
        ? "settings.json"
        : "configLibrary / profile.json";
  return (
    <>
      <Dialog
        open
        onOpenChange={(open) => {
          if (!open) close();
        }}
      >
        <DialogContent
          className="editor-dialog max-w-[640px]"
          onEscapeKeyDown={(e) => {
            e.preventDefault();
            close();
          }}
        >
          <DialogHeader className="border-b pb-4">
            <div className="flex items-center gap-3">
              <span className="editor-app-icon">
                <AppGlyph app={app} size={23} />
              </span>
              <div className="flex-1">
                <DialogTitle>
                  {initial.id ? "编辑提供商" : "添加提供商"}
                </DialogTitle>
                <DialogDescription className="mt-0.5 text-caption">
                  {appNames[app]} 的 API 配置
                </DialogDescription>
              </div>
              <Button
                variant="ghost"
                size="icon"
                aria-label="关闭编辑器"
                onClick={close}
                disabled={busy}
              >
                <X size={18} />
              </Button>
            </div>
          </DialogHeader>
          <div className="editor-tabs" role="tablist" aria-label="配置编辑方式">
            <button
              role="tab"
              aria-selected={tab === "basic"}
              onClick={() => void switchMode("basic")}
              disabled={busy}
            >
              <FileSliders size={15} />
              基础配置
            </button>
            <button
              role="tab"
              aria-selected={sourceMode}
              onClick={() => void switchMode("source")}
              disabled={busy || !desktop}
            >
              <Code2 size={15} />
              配置源码
            </button>
            <button
              role="tab"
              aria-selected={tab === "balance"}
              onClick={() => void switchMode("balance")}
              disabled={busy}
            >
              <Wallet size={15} />
              余额查询
            </button>
          </div>
          <form
            id="provider-form"
            className="editor-body"
            onSubmit={(e) => {
              e.preventDefault();
              void save(false);
            }}
          >
            <fieldset disabled={busy} className="min-w-0">
              {tab === "balance" ? (
                <BalanceSettings
                  profile={draft}
                  onChange={(balance) =>
                    setDraft((old) => ({ ...old, balance }))
                  }
                />
              ) : !sourceMode ? (
                <div className="form-fields">
                  <div>
                    <label className="form-label" htmlFor="provider-name">
                      配置名称 <span>可选</span>
                    </label>
                    <Input
                      id="provider-name"
                      value={draft.name}
                      onChange={(e) => update("name", e.target.value)}
                      placeholder="例如：日常开发"
                      maxLength={120}
                    />
                  </div>
                  <div>
                    <label className="form-label" htmlFor="base-url">
                      Base URL <span className="required">*</span>
                    </label>
                    <Input
                      id="base-url"
                      onBlur={() => setLookup(true)}
                      value={draft.baseUrl}
                      onChange={(e) => update("baseUrl", e.target.value)}
                      placeholder={
                        app === "dsh"
                          ? "https://api.deepseek.com/v1"
                          : app === "codex"
                            ? "https://api.example.com/v1"
                            : "https://api.example.com"
                      }
                      required
                    />
                    <p className="field-hint">
                      填写服务商提供的完整接口地址，自定义路径会原样保留。
                    </p>
                  </div>
                  {service && (
                    <div>
                      <label className="form-label" htmlFor="dsh-protocol">
                        API 协议
                      </label>
                      <select
                        id="dsh-protocol"
                        className={`${fieldClass} h-control`}
                        value={draft.protocol ?? "openai-completions"}
                        onChange={(e) => update("protocol", e.target.value)}
                      >
                        <option value="openai-completions">
                          OpenAI Chat Completions
                        </option>
                        <option value="openai-responses">
                          OpenAI Responses
                        </option>
                        <option value="anthropic-messages">
                          Anthropic Messages
                        </option>
                        <option value="google-generative-ai">Gemini API</option>
                      </select>
                    </div>
                  )}
                  <div>
                    <label className="form-label" htmlFor="api-key">
                      API Key <span className="required">*</span>
                    </label>
                    <div className="key-input">
                      <Input
                        id="api-key"
                        onBlur={() => setLookup(true)}
                        aria-label="API Key"
                        type={showKey ? "text" : "password"}
                        value={draft.apiKey}
                        onChange={(e) => update("apiKey", e.target.value)}
                        placeholder="输入 API Key"
                        className="pr-11"
                        required
                      />
                      <button
                        type="button"
                        aria-label={showKey ? "隐藏 API Key" : "显示 API Key"}
                        title={showKey ? "隐藏 API Key" : "显示 API Key"}
                        onClick={() => setShowKey(!showKey)}
                      >
                        {showKey ? <EyeOff size={16} /> : <Eye size={16} />}
                      </button>
                    </div>
                  </div>
                  <div>
                    <div className="flex items-center justify-between mb-2">
                      <label className="form-label !mb-0" htmlFor="model">
                        模型名称{" "}
                        {app === "claude-desktop" ? (
                          <span>可选</span>
                        ) : (
                          <span className="required">*</span>
                        )}
                      </label>
                      <button
                        type="button"
                        className="text-action-text text-caption inline-flex items-center gap-1"
                        disabled={
                          fetching ||
                          !draft.baseUrl ||
                          !draft.apiKey ||
                          !desktop
                        }
                        onClick={() => void fetchModels()}
                      >
                        {fetching && (
                          <Loader2 size={13} className="animate-spin" />
                        )}
                        {fetching ? "获取中…" : "获取模型列表"}
                      </button>
                    </div>
                    <div className="relative">
                      <Input
                        id="model"
                        onFocus={() => setLookup(true)}
                        list="available-models"
                        value={draft.model}
                        onChange={(e) => update("model", e.target.value)}
                        placeholder={
                          app === "claude-desktop"
                            ? "留空使用服务端模型发现"
                            : "输入或选择模型 ID"
                        }
                        required={app !== "claude-desktop"}
                      />
                      <datalist id="available-models">
                        {models.map((model) => (
                          <option key={model.id} value={model.id} />
                        ))}
                      </datalist>
                    </div>
                    <p className="field-hint">
                      {app === "claude-desktop"
                        ? "需要支持 Anthropic 协议的服务；指定模型时请使用 Claude 模型 ID。"
                        : "模型名称需与服务商提供的模型 ID 一致。"}
                    </p>
                  </div>
                  {service && draft.model.trim() && (
                    <div
                      className="field-hint"
                      aria-live="polite"
                      aria-label="模型能力"
                    >
                      {info?.id === draft.model.trim() ? (
                        <>
                          <div>
                            图片输入 ·{" "}
                            {info.vision == null
                              ? "未知"
                              : info.vision
                                ? "支持"
                                : "不支持"}
                          </div>
                          <div>
                            上下文窗口 ·{" "}
                            {info.contextWindow?.toLocaleString() ?? "未知"}
                            　最大输出 ·{" "}
                            {info.maxTokens?.toLocaleString() ?? "未知"} tokens
                          </div>
                          {(info.vision == null ||
                            !info.contextWindow ||
                            !info.maxTokens) && (
                            <div>未识别的能力可在配置源码中补充。</div>
                          )}
                        </>
                      ) : (
                        "正在识别模型能力…"
                      )}
                    </div>
                  )}
                  <div>
                    <label className="form-label" htmlFor="notes">
                      备注 <span>可选</span>
                    </label>
                    <Input
                      id="notes"
                      value={draft.notes}
                      onChange={(e) => update("notes", e.target.value)}
                      placeholder="为这套配置添加简短说明"
                      maxLength={240}
                    />
                  </div>
                </div>
              ) : (
                <div className="source-panel">
                  <div className="source-toolbar">
                    <span>{fileName}</span>
                    <Button
                      type="button"
                      variant="neutral"
                      size="compact"
                      onClick={() => void validateSource()}
                      disabled={busy}
                    >
                      校验配置
                    </Button>
                  </div>
                  <p className="field-hint mb-3">
                    {app === "dsh"
                      ? "此处编辑单个提供商。启用时，API Key 会单独写入 Harness 凭据库。"
                      : app === "openclaw"
                        ? "此处编辑单个提供商，API Key 将写入 OpenClaw 配置。"
                        : "源码包含明文密钥。手动修改后，启用时将写入这份完整配置。"}
                  </p>
                  <textarea
                    aria-label="配置源码"
                    className={`${fieldClass} source-input`}
                    spellCheck={false}
                    value={source}
                    onChange={(e) => {
                      setSource(e.target.value);
                      setError("");
                      setNotice("");
                    }}
                  />
                </div>
              )}
            </fieldset>
          </form>
          <div className="editor-feedback" aria-live="polite">
            {error && (
              <div role="alert" className="error-message">
                {error}
              </div>
            )}
            {notice && (
              <div role="status" className="success-message">
                {notice}
              </div>
            )}
          </div>
          <div className="editor-footer">
            {syncSessions !== undefined ? (
              <CodexSessionSyncOption
                compact
                checked={syncSessions}
                disabled={busy || !desktop}
                onChange={onSyncChange}
              />
            ) : (
              <span className="text-caption text-fg-3">保存后可随时切换</span>
            )}
            <div className="flex items-center gap-2">
              <Button
                type="button"
                variant="quiet"
                onClick={close}
                disabled={busy}
              >
                取消
              </Button>
              <Button
                type="submit"
                form="provider-form"
                variant="neutral"
                disabled={busy || !desktop}
              >
                保存
              </Button>
              <Button
                type="button"
                onClick={() => {
                  const form = document.getElementById(
                    "provider-form",
                  ) as HTMLFormElement;
                  if (form.reportValidity()) void save(true);
                }}
                disabled={busy || !desktop}
              >
                {busy && <Loader2 size={14} className="animate-spin" />}
                保存并启用
              </Button>
            </div>
          </div>
        </DialogContent>
      </Dialog>
      {discard && (
        <ConfirmDialog
          title="放弃未保存的修改？"
          description="这次修改还没有保存到配置列表。"
          confirm="放弃修改"
          onCancel={() => setDiscard(false)}
          onConfirm={onClose}
        />
      )}
    </>
  );
}
