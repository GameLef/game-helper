use super::*;
use anyhow::{bail, ensure};

pub(super) fn route(raw: &Value) -> Result<Route> {
    ensure!(raw.is_object(), "路线文件必须是 YAML 对象");
    ensure!(raw["format"] == FORMAT, "仅支持 route/v2 格式（format）");
    let name = required_string(&raw["name"], "路线.name")?;
    let target = &raw["target"];
    ensure!(target.is_object(), "target 必须是对象");
    let target = Target {
        process: text(&target["process"]),
        window_class: text(&target["windowClass"]),
        title: text(&target["title"]),
    };
    ensure!(
        !target.process.is_empty() || !target.window_class.is_empty() || !target.title.is_empty(),
        "target 中 process/windowClass/title 至少填一个"
    );
    let points = raw["points"].as_array().context("points 必须是列表")?;
    let points = points
        .iter()
        .enumerate()
        .map(|(index, point)| {
            let location = format!(
                "points[{index}] #{}({})",
                text(&point["id"]),
                text(&point["name"])
            );
            ensure!(point.is_object(), "{location}: 点位必须是对象");
            let id = point["id"]
                .as_u64()
                .filter(|n| *n > 0)
                .with_context(|| format!("{location}: id 必须是正整数"))?;
            // 点位仅组织动作，坐标属于具体动作。
            let operations = match point.get("operations") {
                None | Some(Value::Null) => Vec::new(),
                Some(value) => value
                    .as_array()
                    .with_context(|| format!("{location}.operations 必须是列表"))?
                    .iter()
                    .enumerate()
                    .map(|(i, op)| source_operation(op, &format!("{location}.operations[{i}]"), 0))
                    .collect::<Result<_>>()?,
            };
            Ok(Point {
                id,
                name: text(&point["name"]),
                note: text(&point["note"]),
                operations,
            })
        })
        .collect::<Result<_>>()?;
    Ok(Route {
        format: raw["format"].as_str().unwrap().into(),
        name,
        note: text(&raw["note"]),
        target,
        variables: declarations(raw.get("variables"), "variables", false)?,
        points,
    })
}

fn text(value: &Value) -> String {
    match value {
        Value::Null | Value::Bool(false) => String::new(),
        Value::String(text) => text.clone(),
        Value::Bool(true) => "True".into(),
        Value::Number(n) if n.as_f64() == Some(0.0) => String::new(),
        value => value.to_string(),
    }
}
fn required_string(value: &Value, location: &str) -> Result<String> {
    let value = value
        .as_str()
        .with_context(|| format!("{location}: 必须是字符串"))?;
    ensure!(!value.trim().is_empty(), "{location}: 不能为空");
    Ok(value.into())
}
fn pair(value: &Value, location: &str) -> Result<[f64; 2]> {
    let pair = value
        .as_array()
        .filter(|v| v.len() == 2)
        .with_context(|| format!("{location}: 坐标必须是 [x, y] 两个数字"))?;
    let mut result = [0.0; 2];
    for (i, value) in pair.iter().enumerate() {
        let n = value
            .as_f64()
            .with_context(|| format!("{location}: 坐标必须是数字"))?;
        ensure!(
            n.is_finite() && (0.0..=1.0).contains(&n),
            "{location}: 坐标超出 0~1 范围"
        );
        result[i] = n;
    }
    Ok(result)
}
fn number(value: &Value, location: &str, integer: bool, min: Option<f64>) -> Result<Value> {
    let n = value
        .as_f64()
        .with_context(|| format!("{location}: 缺少必填字段或字段必须是数字"))?;
    ensure!(n.is_finite(), "{location}: 必须是有限数字");
    ensure!(!integer || n.fract() == 0.0, "{location}: 必须是整数");
    ensure!(min.is_none_or(|m| n >= m), "{location}: 小于允许的最小值");
    Ok(value.clone())
}
pub(super) fn atomic(raw: &Value, location: &str) -> Result<Operation> {
    ensure!(raw.is_object(), "{location}: 操作必须是对象");
    let kind = raw["type"]
        .as_str()
        .and_then(|s| OpKind::ALL.into_iter().find(|k| k.label() == s))
        .with_context(|| {
            format!(
                "{location}: 未知操作类型（支持 click/key/tap/press/wheel/drag/wait/drag_native）"
            )
        })?;
    let name = match raw.get("name") {
        None => String::new(),
        Some(value) => value
            .as_str()
            .with_context(|| format!("{location}.name: 必须是字符串"))?
            .to_owned(),
    };
    let mut params = Map::new();
    if let Some(jitter) = raw.get("jitter") {
        let value = number(jitter, &format!("{location}.jitter"), false, Some(0.0))?;
        if value.as_f64() != Some(0.0) {
            params.insert("jitter".into(), value);
        }
    }
    match kind {
        OpKind::Group | OpKind::GroupRef => bail!("{location}: 执行缓存中不能含组节点"),
        OpKind::Click => {
            params.insert(
                "pos".into(),
                json!(pair(&raw["pos"], &format!("{location}.pos"))?),
            );
            let button = raw.get("button").cloned().unwrap_or(json!("left"));
            ensure!(
                matches!(button.as_str(), Some("left" | "right" | "middle")),
                "{location}: button 只能是 left/right/middle"
            );
            let clicks = raw.get("clicks").cloned().unwrap_or(json!(1));
            ensure!(
                clicks.as_u64().is_some_and(|n| n > 0),
                "{location}: clicks 必须是 ≥1 的整数"
            );
            params.insert("button".into(), button);
            params.insert("clicks".into(), clicks);
        }
        OpKind::Key | OpKind::Tap | OpKind::Press => {
            params.insert(
                "key".into(),
                json!(required_string(&raw["key"], &format!("{location}.key"))?),
            );
            if kind == OpKind::Key {
                let up = raw.get("up").cloned().unwrap_or(json!(false));
                ensure!(up.is_boolean(), "{location}: up 必须是布尔值");
                params.insert("up".into(), up);
            } else if kind == OpKind::Press {
                params.insert(
                    "ms".into(),
                    number(&raw["ms"], &format!("{location}.ms"), true, Some(1.0))?,
                );
            }
        }
        OpKind::Wheel => {
            let delta = number(&raw["delta"], &format!("{location}.delta"), true, None)?;
            ensure!(delta.as_f64() != Some(0.0), "{location}: delta 不能为 0");
            params.insert("delta".into(), delta);
        }
        OpKind::Drag | OpKind::DragNative => {
            for field in ["from", "to"] {
                params.insert(
                    field.into(),
                    json!(pair(&raw[field], &format!("{location}.{field}"))?),
                );
            }
            if kind == OpKind::Drag {
                let duration = raw.get("duration").cloned().unwrap_or(json!(200));
                params.insert(
                    "duration".into(),
                    number(&duration, &format!("{location}.duration"), true, Some(1.0))?,
                );
            } else {
                let speed = raw.get("speed").cloned().unwrap_or(json!(2));
                let speed = number(&speed, &format!("{location}.speed"), true, Some(0.0))?;
                ensure!(
                    speed.as_f64().is_some_and(|n| n <= 100.0),
                    "{location}.speed: 必须是 0~100 的整数"
                );
                params.insert("speed".into(), speed);
                for (field, default, min, max) in [
                    ("pre_drag_distance", 16, 0.0, 1000.0),
                    ("pre_drag_speed", 10, 1.0, 100.0),
                    ("pre_drag_delay", 80, 0.0, 5000.0),
                ] {
                    let value = raw.get(field).cloned().unwrap_or(json!(default));
                    let value = number(&value, &format!("{location}.{field}"), true, Some(min))?;
                    ensure!(
                        value.as_f64().is_some_and(|n| n <= max),
                        "{location}.{field}: 必须是 {min}~{max} 的整数"
                    );
                    params.insert(field.into(), value);
                }
            }
        }
        OpKind::Wait => {
            params.insert(
                "ms".into(),
                number(&raw["ms"], &format!("{location}.ms"), true, Some(1.0))?,
            );
        }
    }
    // Normalize all parameters here; unknown operation fields are not inserted
    // into executable caches.
    if params.contains_key("type") {
        bail!("{location}: 参数不能覆盖操作类型");
    }
    Ok(Operation { kind, name, params })
}

pub(super) fn declarations(
    value: Option<&Value>,
    loc: &str,
    parameters: bool,
) -> Result<Vec<Variable>> {
    let Some(value) = value else {
        return Ok(vec![]);
    };
    let vars: Vec<Variable> = serde_json::from_value(value.clone())
        .with_context(|| format!("{loc}: 变量定义格式错误"))?;
    unique_ids(vars.iter().map(|v| (v.id.as_str(), v.name.as_str())), loc)?;
    for var in &vars {
        let loc = format!("{loc}.{}", var.name);

        if let Some((scope, _)) = binding(&var.value, &loc)? {
            ensure!(
                parameters && scope == "global",
                "{loc}: 变量须使用固定值，形参默认值可引用全局变量"
            );
        } else {
            var.kind.check(&var.value, &loc)?;
        }
    }
    Ok(vars)
}

pub(super) fn source_operation(raw: &Value, loc: &str, depth: usize) -> Result<Operation> {
    ensure!(depth < MAX_GROUP_DEPTH, "{loc}: 组嵌套超过 64 层");
    ensure!(raw.is_object(), "{loc}: 操作必须是对象");
    let enabled = match raw.get("enabled") {
        Some(v) => v
            .as_bool()
            .with_context(|| format!("{loc}.enabled: 必须是布尔值"))?,
        None => true,
    };
    let name = match raw.get("name") {
        Some(v) => v
            .as_str()
            .with_context(|| format!("{loc}.name: 必须是字符串"))?
            .into(),
        None => String::new(),
    };
    let mut op = match raw["type"].as_str() {
        Some("group" | "group_ref") => {
            let inline = raw["type"] == "group";
            let mut op = if inline {
                let mut op = Operation::new(OpKind::Group, [0.5, 0.5]);
                let params =
                    declarations(raw.get("parameters"), &format!("{loc}.parameters"), true)?;
                if !params.is_empty() {
                    op.params.insert("parameters".into(), json!(params));
                }
                let ops = raw["operations"]
                    .as_array()
                    .with_context(|| format!("{loc}.operations 必须是列表"))?;
                let ops = ops
                    .iter()
                    .enumerate()
                    .map(|(i, o)| source_operation(o, &format!("{loc}.operations[{i}]"), depth + 1))
                    .collect::<Result<Vec<_>>>()?;
                op.params.insert("operations".into(), json!(ops));
                op
            } else {
                Operation::group_ref(&required_string(
                    &raw["groupId"],
                    &format!("{loc}.groupId"),
                )?)
            };
            if let Some(args) = raw.get("arguments") {
                let args = args
                    .as_object()
                    .with_context(|| format!("{loc}.arguments: 必须是形参 ID 到实参的映射"))?;
                for (key, v) in args {
                    ensure!(!key.trim().is_empty(), "{loc}.arguments: 形参 ID 不能为空");
                    binding(v, &format!("{loc}.arguments.{key}"))?;
                }
                if !args.is_empty() {
                    op.params.insert("arguments".into(), json!(args));
                }
            }
            op.name = name;
            op
        }
        _ => {
            let mut concrete = raw.clone();
            let kind: OpKind = serde_json::from_value(raw["type"].clone())
                .with_context(|| format!("{loc}: 未知操作类型"))?;
            let mut bindings = Map::new();
            for &field in fields_for(kind) {
                if let Some(v) = raw.get(field) {
                    if binding(v, &format!("{loc}.{field}"))?.is_some() {
                        bindings.insert(field.into(), v.clone());
                        concrete[field] = field_kind(kind, field).unwrap().default_value();
                    }
                }
            }
            let mut op = atomic(&concrete, loc)?;
            op.params.extend(bindings);
            op
        }
    };
    op.set_enabled(enabled);
    Ok(op)
}
