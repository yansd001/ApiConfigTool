// Third-party notices: licenses/THIRD-PARTY-NOTICES.txt.
import { Monitor, Terminal } from "lucide-react";
import type { AppId } from "@/lib/api";
import claude from "@/assets/claude.svg";
import deepseek from "@/assets/deepseek.svg";
import openclaw from "@/assets/openclaw.svg";
import openai from "@/assets/openai.svg";

const logos: Record<AppId, string> = {
  codex: openai,
  claude,
  "claude-desktop": claude,
  dsh: deepseek,
  openclaw,
};

export function AppGlyph({ app, size = 20 }: { app: AppId; size?: number }) {
  const Badge = app === "claude" ? Terminal : app === "claude-desktop" ? Monitor : null;
  return (
    <span
      className="app-glyph"
      data-app={app}
      style={{ width: size, height: size }}
      aria-hidden="true"
    >
      <img src={logos[app]} alt="" draggable={false} />
      {Badge && (
        <Badge className="app-badge" size={11} strokeWidth={2.5} />
      )}
    </span>
  );
}
