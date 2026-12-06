use super::*;
use std::collections::HashMap;

/// 在生成缓存前解析作用域和形参，将一个组展开到调用点的动作序列。
struct Compiler<'a> {
    library: &'a SharedLibrary,
    visited: usize,
    stack: Vec<String>,
}

type Arguments = HashMap<String, (VariableKind, Value)>;

struct Scope<'a> {
    route: &'a [Variable],
    parameters: &'a Arguments,
}

impl Compiler<'_> {
    fn resolve(
        &self,
        input: &Value,
        kind: VariableKind,
        scope: &Scope<'_>,
        loc: &str,
    ) -> Result<Value> {
        let Some((source, id)) = binding(input, loc)? else {
            kind.check(input, loc)?;
            return Ok(input.clone());
        };
        let (actual, value) = match source {
            "param" => scope.parameters.get(id).map(|(kind, v)| (*kind, v)),
            "global" => self
                .library
                .variables
                .iter()
                .find(|v| v.id == id)
                .map(|v| (v.kind, &v.value)),
            "var" => scope
                .route
                .iter()
                .find(|v| v.id == id)
                .map(|v| (v.kind, &v.value)),
            _ => None,
        }
        .with_context(|| format!("{loc}: 找不到 {source} 变量 {id}"))?;
        ensure!(
            actual == kind,
            "{loc}: 变量 {id} 类型为{}，字段需要{}",
            actual.label(),
            kind.label()
        );
        kind.check(value, loc)?;
        Ok(value.clone())
    }

    fn arguments(
        &self,
        definitions: &[Variable],
        values: Option<&Value>,
        outer: &Scope<'_>,
        loc: &str,
    ) -> Result<Arguments> {
        let empty = Map::new();
        let args = match values {
            Some(v) => v
                .as_object()
                .with_context(|| format!("{loc}.arguments: 必须是对象"))?,
            None => &empty,
        };
        for key in args.keys() {
            ensure!(
                definitions.iter().any(|v| v.id == *key),
                "{loc}.arguments: 未定义形参 {key}"
            );
        }
        definitions
            .iter()
            .map(|param| {
                let loc = format!("{loc}.arguments.{}", param.name);
                // 即便调用处覆盖了默认值，定义的默认绑定也必须可用。
                let default = self.resolve(&param.value, param.kind, outer, &loc)?;
                let value = match args.get(&param.id) {
                    Some(argument) => self.resolve(argument, param.kind, outer, &loc)?,
                    None => default,
                };
                Ok((param.id.clone(), (param.kind, value)))
            })
            .collect()
    }

    fn expand(
        &mut self,
        ops: &[Operation],
        scope: &Scope<'_>,
        active: bool,
        loc: &str,
        output: &mut Vec<Operation>,
        depth: usize,
    ) -> Result<()> {
        ensure!(depth < MAX_GROUP_DEPTH, "{loc}: 组嵌套超过 64 层");
        for (i, op) in ops.iter().enumerate() {
            self.visited += 1;
            ensure!(
                self.visited <= MAX_EXPANDED_STEPS,
                "{loc}: 展开动作超过 100000 项"
            );
            let loc = format!("{loc}.operations[{i}]");
            let active = active && op.enabled();
            match op.kind {
                OpKind::GroupRef => {
                    let id = op
                        .params
                        .get("groupId")
                        .and_then(Value::as_str)
                        .with_context(|| format!("{loc}: 缺少组 ID"))?;
                    let group = self
                        .library
                        .groups
                        .iter()
                        .find(|g| g.id == id)
                        .with_context(|| format!("{loc}: 找不到动作组 {id}"))?;
                    ensure!(
                        !self.stack.iter().any(|s| s == id),
                        "{loc}: 循环引用 {} → {id}",
                        self.stack.join(" → ")
                    );
                    let args =
                        self.arguments(&group.parameters, op.params.get("arguments"), scope, &loc)?;
                    self.stack.push(id.into());
                    self.expand(
                        &group.operations,
                        &Scope {
                            route: &[],
                            parameters: &args,
                        },
                        active && group.enabled,
                        &format!("{loc} → {}", group.name),
                        output,
                        depth + 1,
                    )?;
                    self.stack.pop();
                }
                OpKind::Group => {
                    let defs = validate::declarations(
                        op.params.get("parameters"),
                        &format!("{loc}.parameters"),
                        true,
                    )?;
                    let args = self.arguments(&defs, op.params.get("arguments"), scope, &loc)?;
                    let children: Vec<Operation> = serde_json::from_value(
                        op.params
                            .get("operations")
                            .with_context(|| format!("{loc}: 独立组缺少动作列表"))?
                            .clone(),
                    )
                    .with_context(|| format!("{loc}: 组动作格式错误"))?;
                    self.expand(
                        &children,
                        &Scope {
                            route: scope.route,
                            parameters: &args,
                        },
                        active,
                        &loc,
                        output,
                        depth + 1,
                    )?;
                }
                _ => {
                    let mut concrete = serde_json::to_value(op)?;
                    for &field in fields_for(op.kind) {
                        if let Some(val) = op.params.get(field) {
                            concrete[field] = self.resolve(
                                val,
                                field_kind(op.kind, field).unwrap(),
                                scope,
                                &format!("{loc}.{field}"),
                            )?;
                        }
                    }
                    let compiled = validate::atomic(&concrete, &loc)?;
                    if active {
                        output.push(compiled);
                    }
                }
            }
        }
        Ok(())
    }
}

impl SharedLibrary {
    pub fn validate(&self) -> Result<()> {
        validate::declarations(Some(&json!(self.variables)), "共享变量", false)?;
        unique_ids(
            self.groups.iter().map(|g| (g.id.as_str(), g.name.as_str())),
            "共享动作组",
        )?;
        let empty = Arguments::new();
        let outer = Scope {
            route: &[],
            parameters: &empty,
        };
        for group in &self.groups {
            let loc = format!("共享组 {} ({})", group.name, group.id);
            let mut compiler = Compiler {
                library: self,
                visited: 0,
                stack: vec![group.id.clone()],
            };
            validate::declarations(
                Some(&json!(group.parameters)),
                &format!("{loc}.parameters"),
                true,
            )?;
            let args = compiler.arguments(&group.parameters, None, &outer, &loc)?;
            let ops = group
                .operations
                .iter()
                .enumerate()
                .map(|(i, op)| {
                    validate::source_operation(
                        &serde_json::to_value(op)?,
                        &format!("{loc}.operations[{i}]"),
                        0,
                    )
                })
                .collect::<Result<Vec<_>>>()?;
            compiler.expand(
                &ops,
                &Scope {
                    route: &[],
                    parameters: &args,
                },
                false,
                &loc,
                &mut vec![],
                0,
            )?;
        }
        Ok(())
    }
}

impl Route {
    /// 执行缓存仅包含具体且启用的原子动作，点位序号完整保留。
    pub fn compile(&self, library: &SharedLibrary) -> Result<Route> {
        let mut result = validate::route(&serde_json::to_value(self)?)?;
        library.validate()?;
        let empty = Arguments::new();
        let scope = Scope {
            route: &result.variables,
            parameters: &empty,
        };
        let mut compiler = Compiler {
            library,
            visited: 0,
            stack: vec![],
        };
        for (i, point) in result.points.iter_mut().enumerate() {
            let mut output = Vec::new();
            compiler.expand(
                &point.operations,
                &scope,
                true,
                &format!("points[{i}] #{}({})", point.id, point.name),
                &mut output,
                0,
            )?;
            point.operations = output;
        }
        result.variables.clear();
        Ok(result)
    }
}
