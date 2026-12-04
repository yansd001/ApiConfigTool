use crate::{
    config,
    files::{self, Edit, Result},
    store::{AppId, Paths, Profile},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{fs, io::Write, str::FromStr};
use yaml_edit::{Document, Mapping, Sequence};

const ADAPTER: &str = "llm-pi-ai";
const DEFAULT_MODEL: &str = "agent-default-model";

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Protocol {
    #[default]
    OpenaiCompletions,
    OpenaiResponses,
    AnthropicMessages,
    GoogleGenerativeAi,
}

fn yaml(text: &str) -> Result<serde_yaml_ng::Value> {
    serde_yaml_ng::from_str(text).map_err(|_| "Harness YAML 格式无效，请检查本机配置。".into())
}

fn document(text: &str) -> Result<Document> {
    yaml(text)?;
    Document::from_str(text).map_err(|_| "无法编辑 Harness YAML。".into())
}

fn child(parent: &Mapping, field: &str) -> Result<Mapping> {
    if !parent.contains_key(field) {
        parent.set(field, Mapping::new());
    }
    parent
        .get_mapping(field)
        .ok_or_else(|| format!("Harness 的 {field} 必须是映射。"))
}

fn plugin_config(rows: &Sequence, id: &str) -> Result<Mapping> {
    let mut matches = rows
        .values()
        .filter_map(|node| node.as_mapping().cloned())
        .filter(|row| {
            row.get("id")
                .and_then(|v| v.as_scalar().map(|s| s.as_string()))
                .as_deref()
                == Some(id)
        });
    let row = matches.next();
    if matches.next().is_some() {
        return Err(format!("Harness 配置含重复的 {id} 补丁。"));
    }
    let row = match row {
        Some(row) => row,
        None => {
            let row = Mapping::new();
            row.set("id", id);
            rows.push(row);
            rows.get(rows.len() - 1)
                .and_then(|n| n.as_mapping().cloned())
                .ok_or("无法添加 Harness 插件配置。")?
        }
    };
    child(&row, "config")
}

// Source editing is scoped to one provider. Native YAML keeps only a credential reference.
pub fn route(app: AppId, p: &Profile) -> Result<Value> {
    let mut route = match &p.config_text {
        Some(text) => files::json(text)?["provider"].clone(),
        None => json!({}),
    };
    let obj = route.as_object_mut().ok_or("provider 必须是对象。")?;
    let openclaw = app == AppId::OpenClaw;
    if !openclaw {
        obj.remove("apiKeyEnv");
    }
    obj.insert("api".into(), json!(p.protocol.unwrap_or_default()));
    let url_key = if openclaw { "baseUrl" } else { "baseURL" };
    obj.insert(url_key.into(), json!(p.base_url));
    if openclaw {
        obj.insert("apiKey".into(), json!(p.api_key));
    }
    let models = obj
        .entry("models")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or("models 必须是列表。")?;
    if !models.iter().any(|m| m["id"] == p.model) {
        models.insert(0, json!({"id": p.model}));
    }
    for model in models {
        crate::models::complete(model, p.model_info.as_ref(), openclaw)?;
    }
    Ok(route)
}

pub fn preview(app: AppId, p: &Profile) -> Result<String> {
    serde_json::to_string_pretty(&if app == AppId::OpenClaw {
        json!({"provider": route(app, p)?, "model": p.model})
    } else {
        json!({"provider": route(app, p)?, "model": p.model, "apiKey": p.api_key})
    })
    .map_err(|_| "无法生成提供商配置。".into())
}

pub fn parse(app: AppId, source: &str, mut p: Profile) -> Result<Profile> {
    let data = files::json(source)?;
    let route = &data["provider"];
    let previous = (
        p.base_url.clone(),
        p.api_key.clone(),
        p.protocol.unwrap_or_default(),
    );
    p.protocol =
        Some(serde_json::from_value(route["api"].clone()).map_err(|_| "不支持的 API 协议。")?);
    let openclaw = app == AppId::OpenClaw;
    p.base_url = route[if openclaw { "baseUrl" } else { "baseURL" }]
        .as_str()
        .unwrap_or_default()
        .into();
    p.api_key = (if openclaw {
        &route["apiKey"]
    } else {
        &data["apiKey"]
    })
    .as_str()
    .unwrap_or_default()
    .into();
    p.model = data["model"].as_str().unwrap_or_default().into();
    if previous.0 != p.base_url || previous.1 != p.api_key || Some(previous.2) != p.protocol {
        p.model_info = None;
    }
    if !route["models"].as_array().is_some_and(|models| {
        models
            .iter()
            .all(|m| m["id"].as_str().is_some_and(|s| !s.is_empty()))
            && models.iter().any(|m| m["id"] == p.model)
    }) {
        return Err("请在 provider.models 中声明选用的模型 ID。".into());
    }
    p.config_text = Some(source.into());
    let p = config::validate(app, p)?;
    self::route(app, &p)?;
    Ok(p)
}

fn credentials(paths: &Paths) -> Result<Edit> {
    Edit::load(paths.dsh.join(".credentials.yaml"))
}

// DSH writers use exclusive sibling .lock files containing a PID. Keep both guards until
// the native files and local store have either committed or rolled back.
pub fn writer_locks(paths: &Paths) -> Result<Vec<tempfile::TempPath>> {
    let mut locks = Vec::new();
    for path in [
        paths.dsh.join(".credentials.yaml"),
        paths.config(AppId::Dsh),
    ] {
        let parent = path.parent().ok_or("Harness 配置路径无效。")?;
        fs::create_dir_all(parent).map_err(|_| "无法创建 Harness 配置目录。")?;
        let mut lock =
            tempfile::NamedTempFile::new_in(parent).map_err(|_| "无法创建 Harness 写入锁。")?;
        writeln!(lock, "{}", std::process::id()).map_err(|_| "无法写入 Harness 配置锁。")?;
        let mut name = path.into_os_string();
        name.push(".lock");
        lock.into_temp_path()
            .persist_noclobber(&name)
            .map_err(|_| "Harness 配置正在被占用，请稍后重试。")?;
        locks
            .push(tempfile::TempPath::try_from_path(name).map_err(|_| "Harness 锁文件路径无效。")?);
    }
    Ok(locks)
}

pub fn projection(paths: &Paths, mut patch: Edit, p: &Profile) -> Result<Vec<Edit>> {
    let id = format!("api-config-{}", p.id);
    let key = format!("API_CONFIG_{}", p.id.replace('-', "_").to_ascii_uppercase());
    let mut provider = route(AppId::Dsh, p)?;
    provider["apiKeyEnv"] = json!(key);
    provider["displayName"] = json!(p.name);
    let patch_text = files::text(&patch.before)?;
    let doc = document(if patch_text.trim().is_empty() {
        "[]"
    } else {
        patch_text
    })?;
    let rows = doc
        .as_sequence()
        .ok_or("Harness Web 补丁必须是 YAML 列表。")?;
    let providers = child(&plugin_config(&rows, ADAPTER)?, "providers")?;
    let native_route = document(&provider.to_string())?
        .as_mapping()
        .ok_or("无效的 Harness 提供商。")?;
    providers.set(id.as_str(), native_route);
    let default = plugin_config(&rows, DEFAULT_MODEL)?;
    default.set("provider", id.as_str());
    default.set("model", p.model.as_str());
    default.remove("reasoningEffort");
    patch.after = doc.to_string().into_bytes();

    let mut keys = credentials(paths)?;
    let key_text = files::text(&keys.before)?;
    let doc = document(if key_text.trim().is_empty() {
        "version: 1\n"
    } else {
        key_text
    })?;
    let root = doc
        .as_mapping()
        .ok_or("Harness 凭据文件必须是 YAML 映射。")?;
    if yaml(&doc.to_string())?["version"].as_u64() != Some(1) {
        return Err("请先用 DeepSeek Harness 打开现有凭据文件以完成版本迁移。".into());
    }
    if root.contains_key("refs") && yaml(&doc.to_string())?["refs"].is_null() {
        root.remove("refs");
    }
    child(&root, "refs")?.set(key.as_str(), p.api_key.as_str());
    keys.after = doc.to_string().into_bytes();
    // Validate the emitted YAML and the resolved model/credential before committing either file.
    let current = selected(
        std::str::from_utf8(&patch.after).unwrap(),
        &keys.after,
        false,
    )?;
    if !same_api(&current, p) {
        return Err("Harness 未能正确写入提供商配置。".into());
    }
    Ok(vec![keys, patch])
}

fn selected(patch: &str, credentials: &[u8], allow_only_provider: bool) -> Result<Profile> {
    let patches = yaml(patch)?;
    let rows = patches
        .as_sequence()
        .ok_or("Harness Web 补丁必须是 YAML 列表。")?;
    let config = |id: &str| {
        rows.iter()
            .find(|row| row["id"].as_str() == Some(id))
            .map(|r| &r["config"])
    };
    let providers = config(ADAPTER)
        .and_then(|cfg| cfg["providers"].as_mapping())
        .ok_or("未找到 Harness Web 自定义 API 提供商。")?;
    let default = config(DEFAULT_MODEL);
    let selected = default.and_then(|cfg| cfg["provider"].as_str());
    let (name, route) = providers
        .iter()
        .find(|(id, _)| id.as_str() == selected)
        .or_else(|| {
            if allow_only_provider && selected.is_none() && providers.len() == 1 {
                providers.iter().next()
            } else {
                None
            }
        })
        .ok_or("请先在 Harness Web 中选择要导入的自定义 API 模型。")?;
    let mut route = serde_json::to_value(route).map_err(|_| "无法读取 Harness 提供商。")?;
    let reference = route
        .as_object_mut()
        .and_then(|o| o.remove("apiKeyEnv"))
        .ok_or("提供商缺少 apiKeyEnv 凭据引用。")?;
    let key = std::str::from_utf8(credentials).map_err(|_| "凭据文件编码无效。")?;
    let keys = yaml(key)?;
    let secret = keys["refs"][reference.as_str().ok_or("无效的凭据引用。")?]
        .as_str()
        .ok_or("本机凭据文件中未找到此 API Key。")?;
    let model = default
        .and_then(|cfg| cfg["model"].as_str())
        .or_else(|| route["models"][0]["id"].as_str());
    let source = json!({"provider": route, "apiKey": secret, "model": model}).to_string();
    parse(
        AppId::Dsh,
        &source,
        Profile {
            name: route["displayName"]
                .as_str()
                .or(name.as_str())
                .unwrap_or("本机配置")
                .into(),
            ..Default::default()
        },
    )
}

pub fn import(paths: &Paths, source: &str) -> Result<Profile> {
    selected(
        source,
        credentials(paths)?.before.as_deref().unwrap_or_default(),
        true,
    )
}

fn same_api(a: &Profile, b: &Profile) -> bool {
    a.base_url == b.base_url
        && a.api_key == b.api_key
        && a.model == b.model
        && a.protocol.unwrap_or_default() == b.protocol.unwrap_or_default()
}

pub fn active(paths: &Paths, p: &Profile) -> bool {
    let read = || {
        let bytes = files::read(&paths.config(AppId::Dsh))?;
        selected(
            files::text(&bytes)?,
            credentials(paths)?.before.as_deref().unwrap_or_default(),
            false,
        )
    };
    read().is_ok_and(|current| {
        if !same_api(&current, p) {
            return false;
        }
        let actual = current
            .config_text
            .as_deref()
            .and_then(|text| files::json(text).ok());
        route(AppId::Dsh, p).is_ok_and(|expected| {
            actual.is_some_and(|a| a["provider"]["models"] == expected["models"])
        })
    })
}
