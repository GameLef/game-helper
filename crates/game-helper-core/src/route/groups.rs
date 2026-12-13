use super::*;
use anyhow::ensure;
use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VariableKind {
    Position,
    Duration,
    Integer,
    Number,
    Key,
    Button,
    Bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Variable {
    pub id: String,
    pub name: String,
    pub kind: VariableKind,
    #[serde(default)]
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionGroup {
    pub id: String,
    pub name: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub parameters: Vec<Variable>,
    pub operations: Vec<Operation>,
}
fn default_enabled() -> bool {
    true
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SharedLibrary {
    #[serde(default)]
    pub variables: Vec<Variable>,
    #[serde(default)]
    pub groups: Vec<ActionGroup>,
}

pub fn fields_for(kind: OpKind) -> &'static [&'static str] {
    match kind {
        OpKind::Click => &["pos", "button", "clicks", "jitter"],
        OpKind::Key => &["key", "up", "jitter"],
        OpKind::Tap => &["key", "jitter"],
        OpKind::Press => &["key", "ms", "jitter"],
        OpKind::Wait => &["ms", "jitter"],
        OpKind::Wheel => &["delta", "jitter"],
        OpKind::Drag => &["from", "to", "duration", "jitter"],
        OpKind::DragNative => &[
            "from",
            "to",
            "speed",
            "pre_drag_distance",
            "pre_drag_speed",
            "pre_drag_delay",
            "jitter",
        ],
        OpKind::Group | OpKind::GroupRef => &[],
    }
}
pub fn field_kind(kind: OpKind, field: &str) -> Option<VariableKind> {
    if !fields_for(kind).contains(&field) {
        return None;
    }
    Some(match field {
        "pos" | "from" | "to" => VariableKind::Position,
        "ms" | "duration" | "pre_drag_delay" => VariableKind::Duration,
        "key" => VariableKind::Key,
        "button" => VariableKind::Button,
        "up" => VariableKind::Bool,
        "jitter" => VariableKind::Number,
        _ => VariableKind::Integer,
    })
}
impl VariableKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Position => "坐标",
            Self::Duration => "时长",
            Self::Integer => "整数",
            Self::Number => "数值",
            Self::Key => "按键",
            Self::Button => "鼠标按钮",
            Self::Bool => "布尔值",
        }
    }
    pub fn default_value(self) -> Value {
        match self {
            Self::Position => json!([0.5, 0.5]),
            Self::Duration => json!(100),
            Self::Integer | Self::Number => json!(1),
            Self::Key => json!("w"),
            Self::Button => json!("left"),
            Self::Bool => json!(false),
        }
    }
    /// 检查固定值是否符合声明的类型，字段特定范围在编译时进一步校验。
    pub fn check(self, value: &Value, location: &str) -> Result<()> {
        let valid = match self {
            Self::Position => value.as_array().is_some_and(|a| {
                a.len() == 2
                    && a.iter()
                        .all(|x| x.as_f64().is_some_and(|n| (0.0..=1.0).contains(&n)))
            }),
            Self::Duration => value.as_f64().is_some_and(|v| v >= 0.0 && v.fract() == 0.0),
            Self::Integer => value.as_f64().is_some_and(|v| v.fract() == 0.0),
            Self::Number => value.is_number(),
            Self::Key => value.as_str().is_some_and(|s| !s.trim().is_empty()),
            Self::Button => matches!(value.as_str(), Some("left" | "middle" | "right")),
            Self::Bool => value.is_boolean(),
        };
        ensure!(valid, "{location}: 值不符合{}类型", self.label());
        Ok(())
    }
}

pub fn new_id(prefix: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let clock = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{prefix}-{clock:x}-{:x}-{:x}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

pub(super) fn binding<'a>(value: &'a Value, loc: &str) -> Result<Option<(&'a str, &'a str)>> {
    let Some(map) = value.as_object() else {
        return Ok(None);
    };
    let (scope, id) = map
        .iter()
        .next()
        .with_context(|| format!("{loc}: 变量引用为空"))?;
    ensure!(
        map.len() == 1 && matches!(scope.as_str(), "global" | "var" | "param"),
        "{loc}: 变量引用应包含 global、var 或 param 中的一项"
    );
    let id = id
        .as_str()
        .filter(|v| !v.trim().is_empty())
        .with_context(|| format!("{loc}: 变量引用缺少 ID"))?;
    Ok(Some((scope, id)))
}

/// 某个定义被移除前，需要在路线草稿里排查的引用。
#[derive(Clone, Copy)]
pub enum RouteReference<'a> {
    GlobalVariable(&'a str),
    RouteVariable(&'a str),
    SharedGroup(&'a str),
    SharedGroupArgument { group: &'a str, parameter: &'a str },
}

impl RouteReference<'_> {
    fn matches_binding(self, value: &Value) -> bool {
        let (scope, id) = match self {
            Self::GlobalVariable(id) => ("global", id),
            Self::RouteVariable(id) => ("var", id),
            _ => return false,
        };
        value.get(scope).and_then(Value::as_str) == Some(id)
    }

    fn matches_operation(self, kind: &str, fields: &Map<String, Value>) -> bool {
        let arguments = fields.get("arguments").and_then(Value::as_object);
        match kind {
            "group_ref" => {
                let group_id = fields.get("groupId").and_then(Value::as_str);
                match self {
                    Self::SharedGroup(id) => group_id == Some(id),
                    Self::SharedGroupArgument { group, parameter } => {
                        group_id == Some(group)
                            && arguments.is_some_and(|args| args.contains_key(parameter))
                    }
                    _ => {
                        arguments.is_some_and(|args| args.values().any(|v| self.matches_binding(v)))
                    }
                }
            }
            "group" => {
                arguments.is_some_and(|args| args.values().any(|v| self.matches_binding(v)))
                    || fields
                        .get("parameters")
                        .and_then(Value::as_array)
                        .is_some_and(|params| {
                            params.iter().any(|param| {
                                param.get("value").is_some_and(|v| self.matches_binding(v))
                            })
                        })
                    || fields
                        .get("operations")
                        .and_then(Value::as_array)
                        .is_some_and(|ops| {
                            ops.iter().filter_map(Value::as_object).any(|op| {
                                op.get("type")
                                    .and_then(Value::as_str)
                                    .is_some_and(|kind| self.matches_operation(kind, op))
                            })
                        })
            }
            _ => OpKind::ALL
                .into_iter()
                .find(|op| op.label() == kind)
                .is_some_and(|op| {
                    fields_for(op)
                        .iter()
                        .any(|field| fields.get(*field).is_some_and(|v| self.matches_binding(v)))
                }),
        }
    }
}

impl Route {
    /// 在内存模型中检查引用，包含尚未保存的步骤和已禁用的步骤。
    pub fn first_reference(&self, reference: RouteReference<'_>) -> Option<&Point> {
        self.points.iter().find(|point| {
            point
                .operations
                .iter()
                .any(|op| reference.matches_operation(op.kind.label(), &op.params))
        })
    }
}

impl Operation {
    pub fn enabled(&self) -> bool {
        self.params
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true)
    }
    pub fn set_enabled(&mut self, enabled: bool) {
        if enabled {
            self.params.remove("enabled");
        } else {
            self.params.insert("enabled".into(), json!(false));
        }
    }
    pub fn group_ref(id: &str) -> Self {
        let mut op = Self::new(OpKind::GroupRef, [0.5, 0.5]);
        op.params.insert("groupId".into(), json!(id));
        op
    }
    pub fn group(group: &ActionGroup) -> Self {
        let mut op = Self::new(OpKind::Group, [0.5, 0.5]);
        op.name = group.name.clone();
        op.set_enabled(group.enabled);
        op.params
            .insert("parameters".into(), json!(group.parameters));
        op.params
            .insert("operations".into(), json!(group.operations));
        op
    }
}

pub(super) fn unique_ids<'a>(
    items: impl Iterator<Item = (&'a str, &'a str)>,
    loc: &str,
) -> Result<()> {
    let mut ids = HashSet::new();
    for (id, name) in items {
        ensure!(
            !id.trim().is_empty() && !name.trim().is_empty(),
            "{loc}: ID 和名称不能为空"
        );
        ensure!(ids.insert(id), "{loc}: ID {id} 重复");
    }
    Ok(())
}

impl SharedLibrary {
    pub fn detached_copy(&self, op: &Operation) -> Result<Operation> {
        self.detach(op, &mut Vec::new(), &mut 0, 0)
    }
    fn detach(
        &self,
        op: &Operation,
        path: &mut Vec<String>,
        count: &mut usize,
        depth: usize,
    ) -> Result<Operation> {
        *count += 1;
        ensure!(
            *count <= MAX_EXPANDED_STEPS && depth < MAX_GROUP_DEPTH,
            "独立副本过大或嵌套过深"
        );
        let mut result = op.clone();
        if op.kind == OpKind::GroupRef {
            let id = op
                .params
                .get("groupId")
                .and_then(Value::as_str)
                .context("组引用缺少 ID")?;
            let group = self
                .groups
                .iter()
                .find(|g| g.id == id)
                .with_context(|| format!("找不到动作组 {id}"))?;
            ensure!(
                !path.iter().any(|s| s == id),
                "循环引用 {} → {id}",
                path.join(" → ")
            );
            path.push(id.into());
            result = Operation::group(group);
            if !op.name.is_empty() {
                result.name = op.name.clone();
            }
            result.set_enabled(group.enabled && op.enabled());
            if let Some(args) = op.params.get("arguments") {
                result.params.insert("arguments".into(), args.clone());
            }
        }
        if result.kind == OpKind::Group {
            let children: Vec<Operation> = serde_json::from_value(
                result
                    .params
                    .get("operations")
                    .context("独立组缺少动作列表")?
                    .clone(),
            )?;
            let children = children
                .iter()
                .map(|child| self.detach(child, path, count, depth + 1))
                .collect::<Result<Vec<_>>>()?;
            result.params.insert("operations".into(), json!(children));
        }
        if op.kind == OpKind::GroupRef {
            path.pop();
        }
        Ok(result)
    }

    /// 连续动作提取后，原位置保留一个传入原变量的组引用。
    pub fn pack_operations(
        &mut self,
        ops: &mut Vec<Operation>,
        range: RangeInclusive<usize>,
        name: &str,
        route_variables: &[Variable],
        parent_parameters: &[Variable],
    ) -> Result<String> {
        ensure!(!name.trim().is_empty(), "动作组名称不能为空");
        let selected = ops
            .get(range.clone())
            .filter(|s| !s.is_empty())
            .context("请选择连续动作")?;
        let mut group = ActionGroup {
            id: new_id("group"),
            name: name.trim().into(),
            enabled: true,
            parameters: vec![],
            operations: selected.to_vec(),
        };

        let mut captures = Captures::default();
        lift_operations(
            &mut group.operations,
            route_variables,
            Some(parent_parameters),
            &mut captures,
            0,
        )?;
        group.parameters = captures.parameters;
        let args = captures.arguments;
        let mut instance = Operation::group_ref(&group.id);
        if !args.is_empty() {
            instance
                .params
                .insert("arguments".into(), Value::Object(args));
        }
        let id = group.id.clone();
        self.groups.push(group);
        ops.splice(range, [instance]);
        Ok(id)
    }
}

#[derive(Default)]
struct Captures {
    ids: HashMap<(String, String), String>,
    parameters: Vec<Variable>,
    arguments: Map<String, Value>,
}

impl Captures {
    fn lift(
        &mut self,
        value: &mut Value,
        route: &[Variable],
        parent: Option<&[Variable]>,
    ) -> Result<()> {
        let Some((scope, id)) = binding(value, "打包动作")? else {
            return Ok(());
        };
        let definitions = match scope {
            "var" => route,
            "param" if parent.is_some() => parent.unwrap_or_default(),
            _ => return Ok(()),
        };
        let origin = (scope.to_string(), id.to_string());
        let local_id = if let Some(local_id) = self.ids.get(&origin) {
            local_id.clone()
        } else {
            let origin_variable = definitions
                .iter()
                .find(|v| v.id == id)
                .with_context(|| format!("找不到 {scope} 变量 {id}"))?;
            let mut parameter = origin_variable.clone();
            parameter.id = new_id("param");
            let id = parameter.id.clone();
            self.arguments.insert(id.clone(), value.clone());
            self.ids.insert(origin, id.clone());
            self.parameters.push(parameter);
            id
        };
        *value = json!({"param":local_id});
        Ok(())
    }
}

/// 自内向外传递路线变量；子组内部的 param 属于子组，只有调用处的实参属于父组。
fn lift_operations(
    ops: &mut [Operation],
    route: &[Variable],
    parent: Option<&[Variable]>,
    captures: &mut Captures,
    depth: usize,
) -> Result<()> {
    ensure!(depth < MAX_GROUP_DEPTH, "组嵌套超过 64 层");
    for op in ops {
        if op.kind == OpKind::Group {
            let children = op.params.get("operations").context("独立组缺少动作列表")?;
            let mut children: Vec<Operation> = serde_json::from_value(children.clone())?;
            let mut nested = Captures::default();
            lift_operations(&mut children, route, None, &mut nested, depth + 1)?;
            op.params.insert("operations".into(), json!(children));
            if !nested.parameters.is_empty() {
                op.params
                    .entry("parameters")
                    .or_insert_with(|| json!([]))
                    .as_array_mut()
                    .context("组形参必须是列表")?
                    .extend(nested.parameters.iter().map(|v| json!(v)));
                op.params
                    .entry("arguments")
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .context("组实参必须是对象")?
                    .extend(nested.arguments);
            }
        }
        if matches!(op.kind, OpKind::Group | OpKind::GroupRef) {
            if let Some(args) = op.params.get_mut("arguments") {
                for value in args
                    .as_object_mut()
                    .context("组实参必须是对象")?
                    .values_mut()
                {
                    captures.lift(value, route, parent)?;
                }
            }
        } else {
            for &field in fields_for(op.kind) {
                if let Some(value) = op.params.get_mut(field) {
                    captures.lift(value, route, parent)?;
                }
            }
        }
    }
    Ok(())
}
