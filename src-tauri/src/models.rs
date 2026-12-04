use crate::{
    config,
    files::Result,
    store::{AppId, Profile},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::LazyLock};

// models.dev snapshot: image input, context tokens, output tokens, reasoning.
type CatalogEntry = (bool, u64, u64, bool);
static CATALOG: LazyLock<BTreeMap<String, CatalogEntry>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../model-catalog.json")).expect("bundled model catalog")
});

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    pub vision: Option<bool>,
    pub context_window: Option<u64>,
    pub max_tokens: Option<u64>,
    pub reasoning: Option<bool>,
}

impl ModelInfo {
    fn from_row(id: &str, row: &Value) -> Self {
        let positive = |paths: &[&str]| {
            paths
                .iter()
                .filter_map(|p| row.pointer(p)?.as_u64())
                .find(|n| *n > 0)
        };
        let inputs = [
            "/architecture/input_modalities",
            "/modalities/input",
            "/input_modalities",
            "/inputModalities",
            "/modalities",
            "/input",
        ]
        .iter()
        .find_map(|p| row.pointer(p)?.as_array());
        let vision = inputs
            .filter(|v| v.iter().any(|m| m.as_str().is_some()))
            .map(|v| v.iter().any(|m| m == "image"))
            .or_else(|| {
                [
                    "/supports_vision",
                    "/supportsVision",
                    "/vision",
                    "/capabilities/vision",
                    "/capabilities/image_input/supported",
                ]
                .iter()
                .find_map(|p| row.pointer(p)?.as_bool())
            });
        let vision = vision.or_else(|| {
            row["capabilities"]
                .as_array()
                .filter(|v| v.iter().any(|cap| cap == "vision"))
                .map(|_| true)
        });
        Self {
            id: id.into(),
            vision,
            context_window: positive(&[
                "/contextWindow",
                "/context_length",
                "/context_window",
                "/context_window_size",
                "/max_context_length",
                "/max_input_tokens",
                "/inputTokenLimit",
                "/limit/context",
            ]),
            max_tokens: positive(&[
                "/maxTokens",
                "/max_output_tokens",
                "/top_provider/max_completion_tokens",
                "/max_completion_tokens",
                "/outputTokenLimit",
                "/max_tokens",
                "/limit/output",
            ]),
            reasoning: row["reasoning"].as_bool(),
        }
    }
    fn fill(&mut self, other: &Self) {
        self.vision = self.vision.or(other.vision);
        self.context_window = self.context_window.or(other.context_window);
        self.max_tokens = self.max_tokens.or(other.max_tokens);
        self.reasoning = self.reasoning.or(other.reasoning);
    }
    fn resolve(&mut self, discovered: Option<&Self>) {
        if let Some(info) = discovered.filter(|info| info.id == self.id) {
            self.fill(info);
        }
        if let Some(&(vision, context, output, reasoning)) =
            CATALOG.get(&self.id.to_ascii_lowercase())
        {
            self.vision.get_or_insert(vision);
            self.context_window.get_or_insert(context);
            self.max_tokens.get_or_insert(output);
            self.reasoning.get_or_insert(reasoning);
        }
    }
}

#[tauri::command]
pub fn inspect_model(profile: Profile) -> Result<ModelInfo> {
    resolved(&profile)
}

pub fn resolved(profile: &Profile) -> Result<ModelInfo> {
    let id = profile.model.trim();
    let source = profile
        .config_text
        .as_deref()
        .map(crate::files::json)
        .transpose()?;
    let entry = source
        .as_ref()
        .and_then(|s| s["provider"]["models"].as_array())
        .and_then(|models| models.iter().find(|m| m["id"] == id));
    let mut info = ModelInfo::from_row(id, entry.unwrap_or(&Value::Null));
    info.resolve(profile.model_info.as_ref());
    Ok(info)
}

pub fn complete(row: &mut Value, discovered: Option<&ModelInfo>, openclaw: bool) -> Result<()> {
    let id = row["id"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .ok_or("模型缺少有效的 ID。")?;
    let mut info = ModelInfo::from_row(id, row);
    info.resolve(discovered);
    let obj = row.as_object_mut().unwrap();
    if let Some(input) = obj.get("input") {
        if !input
            .as_array()
            .is_some_and(|v| v.iter().all(|m| m == "text" || m == "image"))
        {
            return Err("模型 input 必须是由 text 和 image 组成的列表。".into());
        }
    }
    if let Some(vision) = info.vision {
        obj.entry("input").or_insert_with(|| {
            if vision {
                json!(["text", "image"])
            } else {
                json!(["text"])
            }
        });
    }
    for (key, value) in [
        ("contextWindow", info.context_window),
        ("maxTokens", info.max_tokens),
    ] {
        if let Some(value) = value {
            obj.entry(key).or_insert(json!(value));
        }
        if obj
            .get(key)
            .is_some_and(|v| !v.as_u64().is_some_and(|n| n > 0))
        {
            return Err(format!("{key} 必须是正整数。"));
        }
    }
    if openclaw {
        obj.entry("name").or_insert(json!(info.id));
        if let Some(reasoning) = info.reasoning {
            obj.entry("reasoning").or_insert(json!(reasoning));
        }
    }
    Ok(())
}

pub fn from_response(app: AppId, gemini: bool, value: &Value) -> Result<Vec<ModelInfo>> {
    let mut models = BTreeMap::<String, ModelInfo>::new();
    let mut insert = |id: &str, row: &Value| {
        let id = if gemini {
            id.strip_prefix("models/").unwrap_or(id)
        } else {
            id
        };
        if id.trim().is_empty() || (app == AppId::Desktop && !config::desktop_model(id)) {
            return;
        }
        let info = ModelInfo::from_row(id, row);
        models
            .entry(id.into())
            .and_modify(|current| current.fill(&info))
            .or_insert(info);
    };
    let rows = value.get("data").or_else(|| value.get("models"));
    match rows {
        Some(Value::Array(rows)) => {
            for row in rows {
                if gemini
                    && row["supportedGenerationMethods"]
                        .as_array()
                        .is_some_and(|methods| !methods.iter().any(|m| m == "generateContent"))
                {
                    continue;
                }
                if let Some(id) = row["id"].as_str().or_else(|| row["name"].as_str()) {
                    insert(id, row);
                }
            }
        }
        Some(Value::Object(rows)) => {
            for (id, row) in rows {
                if row.is_object() {
                    insert(id, row);
                }
            }
        }
        _ => return Err("模型响应中缺少 data 或 models 列表。".into()),
    }
    if models.is_empty() {
        return Err("接口未返回适用于当前应用的模型，请手动填写。".into());
    }
    Ok(models.into_values().collect())
}
