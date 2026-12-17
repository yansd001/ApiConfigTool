# API Config Tool

管理 **Codex、Claude Code、Claude Desktop、DeepSeek Harness 和 OpenClaw** 的 API 配置与余额查询。

使用 **Tauri 2 + React + TypeScript + Rust**。在侧栏选择应用后，可通过提供商卡片添加、编辑和启用配置。

![提供商列表](docs/images/providers-light.png)

## 推荐 API 中转站

正在寻找 API 中转服务？推荐了解 [烟神殿 AI](https://code.yansd666.com)。请前往官网查看服务详情，并根据服务商提供的 Base URL、API Key 和模型信息在本工具中添加配置。

## 功能

- 每个应用均可新增、编辑、复制、删除、搜索和启用自定义提供商。
- 基础配置：名称、Base URL、API Key、模型、备注。应用不内置商业提供商。
- **保存**只更新本地配置库；**启用**才写入应用配置；也可**保存并启用**。
- Codex、Claude Code 和 Claude Desktop 可切换为官方账号登录。DeepSeek Harness 和 OpenClaw 页面提供 API 配置和服务操作。
- Codex 启用配置时可同步本地历史会话的提供商、模型和推理强度，包括已归档会话。
- 从本机导入，获取模型列表，编辑 TOML / JSON 源码，浅色 / 深色主题。
- 添加配置后默认查询 New API 账号余额 / Key 额度；支持自定义余额脚本、测试查询、刷新间隔与关闭查询。
- 内置多会话终端，支持选择项目文件夹、跳转工作目录，以及进入 Codex / Claude Code 终端。
- 可选安装内置 VS Code，一次配好 Codex、Claude Code、Git 和简体中文界面。
- Skills 管理支持搜索 skills.sh、安装到 Codex 或 Claude Code，以及卸载本机 Skills。
- 对支持 API 令牌充值接口的服务商显示“充值”，可选择美元金额并展示支付二维码。
- 当前使用状态按本机实际文件核对，窗口重新获得焦点时刷新。
- 兼容旧版工具的 Codex / Claude Code 多配置列表，保留旧文件。
- 写入前校验和备份；替换失败时恢复本次已修改文件；外部修改冲突时停止写入。

应用配置里已有的其他设置在基础配置切换时保留。提示词、会话内容编辑、MCP 管理、代理服务、本地路由、模型映射、多账号托管和请求用量统计不属于本工具的管理范围。

## 使用

Windows 用户运行 `ApiConfigTool.exe`。Mac 用户先按下方说明在本机生成并打开 `API Config Tool.app`。[macOS 本机编译与打包](#macos-本机编译与打包)

打开工具后，选择应用，点击“添加提供商”，填写服务商给出的完整地址、密钥和模型。点击“保存并启用”后重启对应应用或会话。

![配置编辑器](docs/images/provider-editor.png)

- Base URL 的路径原样保留，请按服务商要求填写 `/v1` 等路径。
- API Key 默认隐藏，不出现在卡片、搜索结果或错误日志中。密钥会写入本地配置库、应用配置及备份文件。
- 删除只删除工具中的条目，保留已经写入应用的配置。
- 源码编辑必须通过校验；手动源码作为完整配置保存和启用，其中的额外字段与删除操作会生效。
- 切换后不需要工具持续运行。没有常驻 API 转发服务。

### 安装或更新 ChatGPT 桌面应用

进入 Codex 页时，工具会在后台检查 ChatGPT 的安装状态和可用更新，停留在该页期间每 10 分钟检查一次。未安装时显示“安装 ChatGPT”。已安装时可点击“检查更新”，有新版时才会显示“更新 ChatGPT”，旁边的刷新图标可重新检查。只有点击安装或更新按钮才会下载。更新时会强制退出 ChatGPT 并静默安装，未保存内容将丢失。完成后重新打开应用。

- Windows 通过 WinGet 从 [Microsoft Store](https://apps.microsoft.com/detail/9PLM9XGG6VKS) 安装 OpenAI 发布的 ChatGPT，并自动接受该来源和软件包的协议。若缺少 WinGet，请在商店中安装或更新“应用安装程序”。
- macOS 通过 [Homebrew](https://brew.sh/) 安装或更新 [ChatGPT](https://formulae.brew.sh/cask/chatgpt)。其他渠道安装的版本请在 ChatGPT 内检查更新。

### 让 Codex 历史会话使用当前配置

Codex 恢复对话时可能沿用会话保存的提供商、模型和推理强度。遇到新会话正常、旧会话仍请求旧模型时，先等正在执行的任务结束，完全退出 Codex 桌面端、终端中的 Codex 和使用 Codex 扩展的编辑器，再进行以下操作。

- **要切换配置**，保留默认勾选的“启用时同步所有本地会话”，点击“启用”“保存并启用”或“切换到账号登录”。单独“保存”、导入和预览不会同步。工具会记住勾选状态。
- **配置已经生效**，直接点击“同步会话”。工具按本机当前配置更新会话，保留 Codex 后来写入的其他偏好设置。即使关闭了自动同步，也可手动同步。
- 完成后重新打开 Codex，继续原对话。若有会话被占用，退出相应客户端及后台服务后再点“同步会话”。同步失败时，已启用的配置仍然生效。

**隐私提示**　同步会覆盖本地会话各自的模型选择，包括其他提供商和官方账号创建的会话。同步操作在本机完成。继续对话时，Codex 可能把历史上下文发给新提供商，请确认目标 API 可信。若要保留原会话设置，请在切换前取消勾选。

支持 Codex 的 `state_5.sqlite` 会话索引，位置依次取自 `config.toml` 的 `sqlite_home`、`CODEX_SQLITE_HOME`、Codex 用户目录。修改前将原会话 ID 和这三项设置备份到工具配置库的 `backups/<操作 ID>/codex-sessions.json`。新版分页会话只更新索引。旧版会话跨提供商切换时还需修改 `sessions/` 或 `archived_sessions/` 下 JSONL 首行的提供商，原文件会单独完整备份，备份可能包含对话，请妥善保管。无法校验、受占用或过大的旧文件会跳过。云端、其他设备及未被索引的会话不在同步范围内。

### 切换账号登录

点击页面上方的“切换到账号登录”，重启对应应用。已有账号继续由应用管理；尚未登录时，在 Codex 中使用 ChatGPT 登录，在 Claude Code 中运行 `/login`，或在 Claude Desktop 登录 Claude 账号。“已选择账号登录”只表示配置方式，不表示已经完成登录或验证账号。

- Codex 清理第三方连接与模型覆盖，保留 `auth.json` 中当前登录令牌。默认 profile 的非连接设置继续保留。
- Claude Code 清理 API 地址、密钥、模型覆盖及第三方协议选择，使用 `claudeai` 登录方式，保留 `.credentials.json`、系统凭据和已有官方 OAuth token。
- Claude Desktop 切回 `1p`，移除工具的 gateway 配置引用；其他配置项和账号数据保留。
- 切换前会备份，并与配置库一起提交；后续写入失败时回滚。API 配置列表保留，点击条目的“启用”即可切回。

切换针对本文列出的用户配置文件；终端环境变量、项目配置或启动参数若另外指定 API，需要在相应位置调整。

### Claude Desktop

使用 **3P gateway 直连配置方式**，写入 `Claude-3p/configLibrary` 并切换 `deploymentMode`，与 Claude Code 的 `settings.json` 分开。

需要支持第三方 gateway 配置的 Claude Desktop 版本，以及兼容 Anthropic 协议的服务端。模型可留空以使用服务端模型发现；手动指定时必须是 Desktop 接受的 Claude 模型 ID，例如 `claude-sonnet-4-6`。本工具不转换协议、不映射模型，因此不能将任意 OpenAI 模型直接配置成 Claude Desktop 的模型。是否能实际请求还取决于服务商与已安装 Desktop 版本。

使用独立的 Desktop profile ID，保留已有的其他 Desktop 配置项。

### DeepSeek Harness

进入侧栏的 **DeepSeek Harness** 即可查看本机版本和安装来源，将鼠标停在状态上可查看实际路径。点击 **安装** 会通过 npm 将官方 `@deepseek-ai/dsh` 包独立安装到 `~/.api-config-tool/deepseek-harness/`。设置 `API_CONFIG_TOOL_HOME` 可以更改工具数据目录。现有 Node.js 版本较低时，工具会一起安装专用的 Node.js 24。已有可用的 `dsh` 命令时，工具可直接使用它。

点击 **卸载** 会停止由本工具启动的服务，并移除当前显示的安装。独立安装会一并移除随附的 Node.js，识别出的 npm 全局安装通过 npm 从对应位置卸载。其他来源的外部命令请使用原安装工具卸载。API 配置和会话继续保存在 Harness 用户数据目录中。

添加提供商时填写 Base URL、API Key、接口协议和模型 ID。启用后，新会话默认使用所选模型。工具将提供商写入 `$DSH_HOME/profiles/web/cordis.patch.yml`，并将密钥写入 `$DSH_HOME/.credentials.yaml`。`DSH_HOME` 默认是 `~/.dsh`。

点击 **启动** 后，使用工具栏中的本机地址在默认浏览器中打开 Web 界面。**重启** 和 **停止** 管理由本工具启动的服务，退出本工具也会停止该服务。

### OpenClaw

在侧栏选择 **OpenClaw**，可以查看本机版本，安装、更新、卸载、启动、重启、停止服务，或打开本机控制台。工具优先使用独立安装，其次使用已有的 OpenClaw 命令。独立安装目录是 `~/.api-config-tool/openclaw-cli/`。启动、停止和重启管理本工具启动的网关进程。

**保存并启用**会在 `openclaw.json` 的 `models.providers` 中添加提供商，并将 `agents.defaults.model` 指向所选模型。已有模型白名单会加入所选模型，JSON5 注释和其他提供商配置会保留。

启用配置时，工具使用本机已安装的 OpenClaw 校验即将写入的文件。遇到当前版本已移除的 `meta.lastTouchedAt`、`commands.ownerDisplay` 或 `plugins.installs` 时，工具先备份原文件，再运行官方非交互迁移。如果官方迁移要求 2026.9.5 过渡版本，工具会通过 npm 临时下载该版本。迁移可能按 OpenClaw 的规则更新本机状态库并重新格式化旧配置。迁移后工具重新合并所选提供商，校验通过才启用。仅点“保存”只更新工具自己的配置库。

打开这两个配置页时，工具会自动核对 npm 的 `latest` 版本。版本一致时，顶部显示“最新版”。独立安装或 npm 全局安装有新版时，顶部才会显示 **更新** 按钮。点击后会更新当前安装，并重启原本由本工具运行的服务。其他来源的外部安装请使用原安装工具更新。

### DSH 和 OpenClaw 的模型能力

输入模型 ID 或从列表选择模型后，编辑器会显示图片输入支持情况、上下文窗口和最大输出 token 数。识别优先使用当前服务商模型接口的元数据，缺失字段按完整模型 ID 查询内置的 models.dev 目录。自定义别名缺少元数据时显示“未知”，可在配置源码的对应模型中填写 `input`、`contextWindow` 或 `maxTokens`。手动填写的字段优先。旧 DSH 配置可通过“保存并启用”补齐。

### 余额查询


配置卡片默认使用该配置的 API Key 查询 New API `GET /api/usage/token/`。优先显示账号余额，站点未返回 `user_quota` 时仅显示 Key 额度，并提示账号查询未开放；Key 不限额不代表账号余额无限。金额按站点公开的 `/api/status` 参数换算，无法取得参数时显示原始额度。

点击卡片的钱包图标，或编辑器的“余额查询”页，可选择自动查询、自定义脚本或关闭。默认在配置显示后查询，每 5 分钟刷新；间隔可设为 0–1440 分钟，0 表示仅手动查询。查询相同地址、密钥与查询设置时共享缓存；手动刷新至少间隔 10 秒，HTTP 429 按 Retry-After 延后。失败保留上次结果，并明确标为更新失败。

自定义模式支持 `({ request: {...}, extractor: function(response) {...} })` 格式、GET / POST、请求头、JSON 或字符串请求体，以及 `{{baseUrl}}`、`{{apiKey}}`、`{{accessToken}}`、`{{userId}}` 占位符。查询 Base URL / API Key 留空时使用基础配置；也可填写独立的面板 Access Token 和 User ID。内置通用模板与 New API 账号模板，点击“测试余额查询”可在保存前检查结果。提取器返回对象或数组，每项包含 `remaining`、`used`、`total` 中至少一个数值，可附 `unit`、`planName`、`extra`；失败可返回 `isValid: false`。详情与示例见 [余额查询说明](docs/balance-query.md)。

余额设置仅保存在工具配置库，不写入 Codex / Claude 配置。查询凭据与 API Key 一样以明文保存在本机配置库及备份中。脚本运行于独立 QuickJS 环境，无文件、进程或系统凭据访问；每次执行最多 2 秒、16 MiB 内存。HTTP 请求不跟随重定向，不共享 Cookie，不回显远端错误正文。

### 终端和 Skills

侧栏的“终端”使用本机 PTY 创建多个独立会话。选择文件夹后新会话会以该路径为工作目录。目录栏下方的快捷按钮可以在当前会话中进入 Codex、进入 Claude 或切换目录。“更新 Codex”和“更新 Claude Code”分别在新终端中运行 `codex update` 和 `claude update`，可直接查看输出并响应提示。

“Skills 管理”从 skills.sh 搜索公开 Skill，安装时从对应的 GitHub 仓库下载包含 `SKILL.md` 的目录，分别保存到 `~/.codex/skills` 或 `~/.claude/skills`。安装需要本机可用 Git 和网络连接。

### 内置 VS Code

侧栏选择“内置 VS Code”，点击“安装 VS Code”才开始下载。一次安装包括微软官方 Visual Studio Code、Codex、Claude Code、Git 版本控制和微软简体中文语言包。Git 视图由编辑器自带，同时安装便携 Git。首次打开时默认显示简体中文，安装约需下载 1 GB。

安装完成后，点击“打开 VS Code”进入编辑器，或点击“打开项目”选择文件夹。下方“最近打开的项目”会列出内置编辑器的本地文件夹和工作区，点击即可重新打开。右侧栏默认选中 Codex，Claude Code 排在其后。内置编辑器自动信任打开的项目。用户设置、扩展和程序保存在工具配置库下的 `vscode/`，支持 `API_CONFIG_TOOL_HOME`。Codex 和 Claude Code 沿用各自的用户配置和登录流程。

内置编辑器使用独立的简体中文启动配置，默认关闭 Copilot Chat 和欢迎页。升级后请退出所有内置 VS Code 窗口，再从工具打开，以便新进程加载中文。使用编辑器和本地 Git 无需登录微软或 GitHub。

扩展视图允许自行选择和安装其他扩展。更新 Codex、Claude Code 或语言包后，工具仍会识别已安装的编辑器。

支持 Windows x64 和 macOS 12 及以上的 Intel / Apple Silicon。安装时会校验每个下载包的 SHA-256，中断后再次点击安装会复用已安装的完整组件。版本和来源见[组件清单](src-tauri/workspace/packages.json)。

### API 令牌充值

配置工具会使用当前配置的 API Key 探测 `GET /api/usage/topup/info`。只有服务端返回已启用的在线支付方式时，余额刷新按钮旁才显示“充值”。充值金额按美元整数处理，创建订单后在工具内展示支付二维码。yansdapi 和 lumikeji 提供对应的 `GET /api/usage/topup/info` 与 `POST /api/usage/topup`，由 API 令牌鉴权并复用站点已有的易支付回调。

### Windows 下载与更新

GitHub Actions 在 Windows x64 上构建，发布 `ApiConfigTool.exe` 和仅包含该程序的 ZIP。每次构建成功后更新固定的 `v1.0` Release。Release 说明中的提交链接对应本次构建，GitHub 自动生成的源码压缩包对应固定标签的提交。应用内部版本为 `1.0.0`。[下载 Windows 版](https://github.com/yansd001/ApiConfigTool/releases/tag/v1.0)

Windows 版启动时会自动检查该 Release 的构建号，左下角显示检查结果。点击版本入口可以重新检查，或选择“更新并重启”。确认后应用下载新版 EXE，校验 SHA-256 后替换程序并重启。重启会结束内置终端会话。

### macOS 本机编译与打包

Apple Silicon 和 Intel Mac 均可在本机编译。请在原生终端使用与芯片匹配的 Node.js 和 Rust 工具链，脚本会按本机工具链生成应用，个人使用无需 Apple 开发者证书。

1. 在“终端”运行 `xcode-select --install` 并等待 Xcode Command Line Tools 安装完成。安装 Node.js 22.12 或更高版本（含 npm）和 Rust stable（含 Cargo），然后重新打开终端。[Node.js 下载](https://nodejs.org/zh-cn/download) · [Rust 安装](https://rustup.rs/)
2. 获取当前源码并执行打包脚本。第一次构建需要联网下载依赖。

   ```sh
   git clone https://github.com/yansd001/ApiConfigTool.git
   cd ApiConfigTool
   bash scripts/build-macos.sh
   ```

3. 构建完成后，终端会显示应用和 DMG 的实际路径。使用默认输出目录时，可直接打开应用。

   ```sh
   open "src-tauri/target/release/bundle/macos/API Config Tool.app"
   ```

   要安装到“应用程序”，也可以在 Finder 打开 `src-tauri/target/release/bundle/dmg/` 下的 DMG，将其中的应用拖入“应用程序”。

后续更新时，在源码目录执行 `git pull --ff-only` 和 `bash scripts/build-macos.sh`，退出旧版本后打开新构建或替换“应用程序”里的旧副本。使用过旧版 Release 安装包的用户也可按此方式更新。

### 配置文件

| 应用 | 默认配置位置 |
| --- | --- |
| Codex | `~/.codex/config.toml`，支持 `CODEX_HOME` |
| Claude Code | `~/.claude/settings.json`，支持 `CLAUDE_CONFIG_DIR` |
| Claude Desktop / Windows | `%LOCALAPPDATA%/Claude/claude_desktop_config.json`、`%LOCALAPPDATA%/Claude-3p/claude_desktop_config.json`、`Claude-3p/configLibrary/` |
| Claude Desktop / macOS | `~/Library/Application Support/Claude/`、`Claude-3p/` |
| Claude Desktop / Linux | `$XDG_CONFIG_HOME/Claude/`、`Claude-3p/`，默认 `~/.config/` |
| DeepSeek Harness | `~/.dsh/profiles/web/cordis.patch.yml` 和 `~/.dsh/.credentials.yaml`，支持 `DSH_HOME` |
| OpenClaw | `~/.openclaw/openclaw.json`，支持 `OPENCLAW_CONFIG_PATH` 和 `OPENCLAW_STATE_DIR` |
| 工具配置库 | `~/.api-config-tool/{codex,claude,claude-desktop,dsh,openclaw}.json` |
| 修改前备份 | `~/.api-config-tool/backups/<操作 ID>/`，`manifest.json` 记录原路径 |

`API_CONFIG_TOOL_HOME` 可自定义工具配置库目录。旧版 `apiconfig_state.json` / `apiconfig_claude_state.json` 在对应新版配置库尚不存在时读取，首次保存后写入新版配置库；旧版文件不改动。

Codex 向 `model_providers.custom.experimental_bearer_token` 写入第三方密钥，官方登录令牌保留在 `auth.json`。存在默认 profile 冲突时停止启用并提示修复。

每个文件以同目录临时文件替换；运行时多文件失败会回滚，并留下修改前备份。该机制不保证断电时的跨文件事务。

## 开发和构建

需要 Node.js 22.12+ 和 Rust stable。Windows 需要 C++ Build Tools 和 WebView2 Runtime，macOS 需要 Xcode Command Line Tools。在项目目录运行以下命令可从源码启动桌面开发版。[Tauri 系统依赖](https://v2.tauri.app/start/prerequisites/)

```powershell
npm ci
npm run dev             # 桌面程序
npm run dev:renderer    # 浏览器界面预览，不读写本机配置
npm run build           # Windows 可执行文件，无安装包
```

也可运行 `build-exe.bat`，输出目录中只有 `publish/ApiConfigTool.exe`，开源许可内置于程序。Windows 版使用系统 WebView2，自动发布流程使用 Tauri 构建。

开发时可按需手动运行以下检查：

```powershell
npm run typecheck
npm test
npm run test:backend
npm run test:e2e
npm run test:native      # Windows 发布构建后，验证真实 EXE 与 WebView2
```

Rust 测试使用临时目录，覆盖三种应用的真实文件结构、保存 / 切换、旧配置导入、源码、错误保护、备份与回滚。Playwright 使用模拟的 Tauri IPC 验证界面交互，截图输出 `artifacts/ui/`，不使用真实密钥。Windows 本地默认使用 Edge，其他环境可安装 Chromium。原生检查通过独立子进程的环境覆盖，将三种应用的写入目标和 WebView2 数据全部隔离到临时目录，验证真实 EXE 的配置切换和关闭提醒。真实服务商 API 和已安装客户端的联网效果需在本机启用后验证。

手动运行原生检查前需安装 WebView2 Runtime。启动器在隔离 `LOCALAPPDATA` 前确定运行时路径，并通过 `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` 明确指定，兼容按用户安装的运行时。调试端口就绪后才连接，应用提前退出或等待超时会给出诊断；启动日志保存到 `artifacts/native/`，不包含配置库或凭据文件。

## 开源许可

复用组件和依赖的版权声明与许可统一保存在[第三方许可](licenses/THIRD-PARTY-NOTICES.txt)中，并随程序和发布包提供。
