import { useId } from "react";

export function CodexSessionSyncOption({
  checked,
  disabled,
  onChange,
  compact = false,
}: {
  checked: boolean;
  disabled: boolean;
  onChange: (value: boolean) => void;
  compact?: boolean;
}) {
  const hint = useId();
  return (
    <div>
      <label className="inline-flex items-center gap-2 font-medium">
        <input
          type="checkbox"
          className="size-3.5 accent-action"
          checked={checked}
          disabled={disabled}
          onChange={(e) => onChange(e.target.checked)}
          aria-describedby={hint}
        />
        启用时同步所有本地会话
      </label>
      <p id={hint} className="mt-0.5 text-caption text-fg-2">
        {compact
          ? "重启后继续对话，历史上下文可能发给新提供商。"
          : "启用 API 或切换账号后请重启 Codex。继续对话时，历史上下文可能发送给新提供商。"}
      </p>
    </div>
  );
}
