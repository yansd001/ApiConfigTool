use crate::{
    dsh_config,
    files::{self, Edit, Result},
    store::{AppId, Paths, Profile},
};
use json_five::rt::parser::{
    from_str, JSONArrayValue, JSONKeyValuePair, JSONValue, KeyValuePairContext,
};
use serde_json::{json, Value};

fn read(source: &str) -> Result<Value> {
    json_five::from_str::<Value>(source).map_err(|_| "OpenClaw 配置不是有效的 JSON5。".into())
}

// Edit only the named paths so comments, quotes and unrelated settings survive a switch.
fn field<'a>(node: &'a mut JSONValue, path: &[&str]) -> Result<&'a mut JSONValue> {
    let Some((key, rest)) = path.split_first() else {
        return Ok(node);
    };
    let JSONValue::JSONObject {
        key_value_pairs: pairs,
        ..
    } = node
    else {
        return Err(format!("OpenClaw 的 {key} 所在配置必须是对象。"));
    };
    let mut found = None;
    for (idx, pair) in pairs.iter().enumerate() {
        let name = match &pair.key {
            JSONValue::Identifier(s) => s.clone(),
            quoted => json_five::from_str::<String>(&quoted.to_string())
                .map_err(|_| "无效的 OpenClaw 属性名。")?,
        };
        if name == *key && found.replace(idx).is_some() {
            return Err(format!("OpenClaw 配置包含重复的 {key}。"));
        }
    }
    let idx = match found {
        Some(idx) => idx,
        None => {
            if let Some(last) = pairs.last_mut() {
                if let Some(ctx) = &mut last.context {
                    ctx.wsc.3.get_or_insert_with(|| "\n".into());
                }
            }
            pairs.push(JSONKeyValuePair {
                key: from_str(&json!(key).to_string()).unwrap().value,
                value: from_str("{}").unwrap().value,
                context: Some(KeyValuePairContext {
                    wsc: ("".into(), " ".into(), "".into(), None),
                }),
            });
            pairs.len() - 1
        }
    };
    field(&mut pairs[idx].value, rest)
}

fn set(node: &mut JSONValue, path: &[&str], value: &Value) -> Result<()> {
    *field(node, path)? = from_str(&serde_json::to_string_pretty(value).unwrap())
        .unwrap()
        .value;
    Ok(())
}

pub fn projection(mut edit: Edit, p: &Profile) -> Result<Vec<Edit>> {
    let text = if edit.before.is_none() {
        "{}"
    } else {
        files::text(&edit.before)?
    };
    let live = read(text)?;
    let mut doc = from_str(text).map_err(|_| "无法编辑 OpenClaw JSON5 配置。")?;
    let id = format!("api-config-{}", p.id);
    let primary = format!("{id}/{}", p.model);
    let provider = dsh_config::route(AppId::OpenClaw, p)?;
    if live["models"].get("mode").is_none() {
        set(&mut doc.value, &["models", "mode"], &json!("merge"))?;
    }
    set(&mut doc.value, &["models", "providers", &id], &provider)?;
    let defaults = &live["agents"]["defaults"];
    if defaults["model"].is_string() {
        set(
            &mut doc.value,
            &["agents", "defaults", "model"],
            &json!(primary),
        )?;
    } else {
        set(
            &mut doc.value,
            &["agents", "defaults", "model", "primary"],
            &json!(primary),
        )?;
    }
    if let Some(allow) = defaults["modelPolicy"]["allow"].as_array() {
        let covered = allow.iter().filter_map(Value::as_str).any(|rule| {
            rule == primary
                || rule.strip_suffix("/*").is_some_and(|prefix| {
                    primary
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.starts_with('/'))
                })
        });
        if !allow.is_empty() && !covered {
            let JSONValue::JSONArray { values, .. } = field(
                &mut doc.value,
                &["agents", "defaults", "modelPolicy", "allow"],
            )?
            else {
                return Err("OpenClaw 模型白名单必须是数组。".into());
            };
            if let Some(ctx) = values.last_mut().and_then(|v| v.context.as_mut()) {
                ctx.wsc.1.get_or_insert_with(|| " ".into());
            }
            values.push(JSONArrayValue {
                value: from_str(&json!(primary).to_string()).unwrap().value,
                context: None,
            });
        }
    } else if live["meta"]["migrations"]["modelPolicyAllowlist"] != true
        && defaults["models"]
            .as_object()
            .is_some_and(|o| !o.is_empty() && !o.contains_key(&primary))
    {
        set(
            &mut doc.value,
            &["agents", "defaults", "models", &primary],
            &json!({}),
        )?;
    }
    let result = if edit.before.is_none() {
        files::encode(&read(&doc.to_string())?)
    } else {
        doc.to_string().into_bytes()
    };
    let (written, model) = selected(&read(std::str::from_utf8(&result).unwrap())?)?;
    if written != provider || model != p.model {
        return Err("OpenClaw 配置校验失败。".into());
    }
    edit.after = result;
    Ok(vec![edit])
}

fn selected(root: &Value) -> Result<(Value, String)> {
    let model = &root["agents"]["defaults"]["model"];
    let (provider, id) = model
        .as_str()
        .or_else(|| model["primary"].as_str())
        .and_then(|s| s.split_once('/'))
        .ok_or("请先在 OpenClaw 中设置默认模型。")?;
    let route = &root["models"]["providers"][provider];
    if !route.is_object() {
        return Err("当前 OpenClaw 模型未使用自定义提供商。".into());
    }
    Ok((route.clone(), id.into()))
}

pub fn import(source: &str) -> Result<Profile> {
    let (route, model) = selected(&read(source)?)?;
    dsh_config::parse(
        AppId::OpenClaw,
        &json!({"provider":route,"model":model}).to_string(),
        Profile {
            name: "本机配置".into(),
            ..Default::default()
        },
    )
}

pub fn active(paths: &Paths, profile: &Profile) -> bool {
    let matches = || -> Result<bool> {
        let bytes = files::read(&paths.config(AppId::OpenClaw))?;
        let (actual, id) = selected(&read(files::text(&bytes)?)?)?;
        let expected = dsh_config::route(AppId::OpenClaw, profile)?;
        let original = profile
            .config_text
            .as_deref()
            .map(files::json)
            .transpose()?;
        Ok(profile.model == id
            && (actual == expected
                || original.is_some_and(|s| {
                    s["provider"] == actual
                        && actual["baseUrl"] == profile.base_url
                        && actual["apiKey"] == profile.api_key
                        && actual["api"] == expected["api"]
                })))
    };
    matches().unwrap_or(false)
}
