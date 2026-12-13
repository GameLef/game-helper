//! 路线源模型与执行缓存转换。
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

mod compile;
mod groups;
mod validate;
pub use groups::*;
pub const FORMAT: &str = "route/v2";
// 防止重复嵌套使有限的源文件展开成不可执行的巨大缓存。
const MAX_GROUP_DEPTH: usize = 64;
const MAX_EXPANDED_STEPS: usize = 100_000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub process: String,
    #[serde(rename = "windowClass")]
    pub window_class: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Route {
    pub format: String,
    pub name: String,
    pub note: String,
    pub target: Target,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<Variable>,
    pub points: Vec<Point>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub id: u64,
    pub name: String,
    pub note: String,
    pub operations: Vec<Operation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpKind {
    Click,
    Key,
    Tap,
    Press,
    Wheel,
    Drag,
    Wait,
    #[serde(rename = "drag_native")]
    DragNative,
    #[serde(rename = "group_ref")]
    GroupRef,
    Group,
}
impl OpKind {
    pub const ALL: [Self; 8] = [
        Self::Click,
        Self::Key,
        Self::Press,
        Self::Wheel,
        Self::Drag,
        Self::Wait,
        Self::DragNative,
        Self::Tap,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Click => "click",
            Self::Key => "key",
            Self::Tap => "tap",
            Self::Press => "press",
            Self::Wheel => "wheel",
            Self::Drag => "drag",
            Self::Wait => "wait",
            Self::DragNative => "drag_native",
            Self::GroupRef => "group_ref",
            Self::Group => "group",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Operation {
    #[serde(rename = "type")]
    pub kind: OpKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(flatten)]
    pub params: Map<String, Value>,
}
impl Operation {
    pub fn new(kind: OpKind, anchor: [f64; 2]) -> Self {
        let value = match kind {
            OpKind::Click => json!({"pos": anchor, "button": "left", "clicks": 1}),
            OpKind::Key => json!({"key": "w", "up": false}),
            OpKind::Tap => json!({"key": "w"}),
            OpKind::Press => json!({"key": "w", "ms": 500}),
            OpKind::Wheel => json!({"delta": 1}),
            OpKind::Drag => json!({"from": anchor, "to": anchor, "duration": 200}),
            OpKind::Wait => json!({"ms": 100}),
            OpKind::DragNative => json!({
                "from": anchor, "to": anchor, "speed": 2,
                "pre_drag_distance": 16, "pre_drag_speed": 10, "pre_drag_delay": 80
            }),
            OpKind::GroupRef => json!({"groupId":""}),
            OpKind::Group => json!({"operations":[]}),
        };
        Self {
            kind,
            name: String::new(),
            params: value.as_object().cloned().unwrap_or_default(),
        }
    }
}

impl Point {
    /// Initial position for new spatial actions, inferred from existing actions.
    /// Points without a click/drag start at the center of the target window.
    pub fn action_position(&self) -> [f64; 2] {
        self.operations
            .iter()
            .find_map(|op| {
                let key = match op.kind {
                    OpKind::Click => "pos",
                    OpKind::Drag | OpKind::DragNative => "from",
                    _ => return None,
                };
                let pair = op.params.get(key)?.as_array()?;
                Some([pair.first()?.as_f64()?, pair.get(1)?.as_f64()?])
            })
            .unwrap_or([0.5, 0.5])
    }
    pub fn new(id: u64) -> Self {
        Self {
            id,
            name: format!("点位 {id}"),
            note: String::new(),
            operations: Vec::new(),
        }
    }
}

impl Route {
    /// A draft may have an empty target; it cannot be saved/executed until valid.
    pub fn draft(name: impl Into<String>) -> Self {
        Self {
            format: FORMAT.into(),
            name: name.into(),
            note: String::new(),
            target: Target::default(),
            variables: Vec::new(),
            points: Vec::new(),
        }
    }
    pub fn parse(source: &str) -> Result<Self> {
        validate::route(&Self::parse_source(source)?)
    }

    /// 普通路线仅使用本地库；带快照的便携文件必须先经导入流程重映射依赖。
    pub fn parse_local(source: &str) -> Result<Self> {
        let raw = Self::parse_source(source)?;
        ensure!(
            raw.get("dependencies").is_none(),
            "便携路线包请通过导入载入"
        );
        validate::route(&raw)
    }

    fn parse_source(source: &str) -> Result<Value> {
        ensure!(!source.trim().is_empty(), "路线文件为空");
        let source = source.trim_start_matches('\u{feff}');
        let raw: Value = yaml_serde::from_str(source).map_err(|error| {
            let line = error
                .location()
                .map(|p| format!("（第 {} 行，第 {} 列）", p.line(), p.column()))
                .unwrap_or_default();
            anyhow::anyhow!("YAML 语法错误{line}: {error}")
        })?;
        Ok(raw)
    }
    pub fn from_value(value: &Value) -> Result<Self> {
        validate::route(value)
    }
    pub fn validate(&self) -> Result<()> {
        validate::route(&serde_json::to_value(self)?)?;
        Ok(())
    }
    pub fn yaml(&self) -> Result<String> {
        let route = validate::route(&serde_json::to_value(self)?)?;
        yaml_serde::to_string(&route).context("生成 YAML 失败")
    }
    pub fn cache_json(&self) -> Result<String> {
        self.cache_json_with(&SharedLibrary::default())
    }
    pub fn cache_json_with(&self, library: &SharedLibrary) -> Result<String> {
        serde_json::to_string(&self.compile(library)?).context("生成路线缓存失败")
    }
    pub fn next_id(&self) -> u64 {
        self.points
            .iter()
            .map(|p| p.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }
}
