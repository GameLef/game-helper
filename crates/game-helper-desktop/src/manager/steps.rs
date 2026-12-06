//! 点位、独立动作组和共享组定义使用同一份步骤编辑器。
use super::*;
use game_helper_core::route::{ActionGroup, Route, Variable, VariableKind, field_kind};
use serde_json::{Value, json};

#[derive(Clone)]
pub(super) enum StepAction {
    Add(OpKind, Option<usize>),
    Remove(usize),
    Move(usize, usize),
    Copy(usize),
    Toggle(usize),
    Enter(usize),
    Back,
    Choose(Option<usize>),
    Preview(String),
    PreviewValue(String, Option<Value>),
    Insert(bool),
    Detach(usize),
    PackStart,
    PackSelect(usize),
    Pack,
    Dismiss,
    SetValue(usize, String, Option<Value>),
    FinishDefinition(bool),
    DiscardDefinition,
    ResumeDefinition,
}

pub(super) struct GroupChooser {
    pub(super) position: usize,
    pub(super) selected: Option<String>,
    pub(super) arguments: BTreeMap<String, OperationInput>,
}

pub(super) struct PackDraft {
    pub(super) name: Entity<InputState>,
    pub(super) anchor: Option<usize>,
    pub(super) end: Option<usize>,
}

#[derive(Default)]
pub(super) struct StepEditor {
    pub(super) definition: Option<ActionGroup>,
    pub(super) path: Vec<usize>,
    ancestors: Vec<Operation>,
    parameters: Vec<Variable>,
    pub(super) chooser: Option<GroupChooser>,
    pub(super) pack: Option<PackDraft>,
    pub(super) definition_session: Option<Box<DefinitionSession>>,
}

pub(super) struct DefinitionSession {
    dirty: bool,
    pub(super) ui_baseline: Vec<OperationUiState>,
    working_steps: StepEditor,
    pub(super) working_fields: Vec<OperationFields>,
    working_subscriptions: Vec<Subscription>,
    working_scroll: ScrollHandle,
    back_focus: FocusHandle,
}

impl StepEditor {
    pub(super) fn definition_back_focus(&self) -> Option<&FocusHandle> {
        self.definition_session
            .as_ref()
            .map(|session| &session.back_focus)
    }
    pub(super) fn reset_context(&mut self) {
        *self = Self::default();
    }
    pub(super) fn at_point_root(&self) -> bool {
        self.definition.is_none() && self.path.is_empty()
    }
}

fn is_group(op: &Operation) -> bool {
    matches!(op.kind, OpKind::Group | OpKind::GroupRef)
}

pub(super) fn members(op: &Operation) -> Result<Vec<Operation>> {
    ensure!(op.kind == OpKind::Group, "请选择独立动作组");
    serde_json::from_value(op.params.get("operations").cloned().context("缺少子步骤")?)
        .context("读取子步骤失败")
}

fn replace_at(root: &mut Vec<Operation>, path: &[usize], list: Vec<Operation>) -> Result<()> {
    if let Some((&index, rest)) = path.split_first() {
        let group = root.get_mut(index).context("动作组已不存在")?;
        let mut children = members(group)?;
        replace_at(&mut children, rest, list)?;
        group
            .params
            .insert("operations".into(), serde_json::to_value(children)?);
    } else {
        *root = list;
    }
    Ok(())
}

impl Manager {
    pub(super) fn definition_steps_open(&self) -> bool {
        self.steps.definition.is_some()
    }

    pub(super) fn root_steps(&self) -> &[Operation] {
        if let Some(group) = &self.steps.definition {
            &group.operations
        } else {
            self.document
                .as_ref()
                .and_then(|d| self.selected.and_then(|i| d.route().points.get(i)))
                .map_or(&[], |p| p.operations.as_slice())
        }
    }

    pub(super) fn group_parameters(&self, op: &Operation) -> Vec<Variable> {
        if op.kind == OpKind::GroupRef {
            self.reference_definition(op)
                .map_or_else(Vec::new, |g| g.parameters.clone())
        } else {
            op.params
                .get("parameters")
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default()
        }
    }

    pub(super) fn reference_definition(&self, op: &Operation) -> Option<&ActionGroup> {
        let id = op.params.get("groupId")?.as_str()?;
        self.library.value.groups.iter().find(|g| g.id == id)
    }

    pub(super) fn context_groups(&self) -> &[Operation] {
        &self.steps.ancestors
    }

    fn load_context(&mut self) -> Result<Vec<Operation>> {
        let mut list = self.root_steps().to_vec();
        self.steps.ancestors.clear();
        self.steps.parameters = self
            .steps
            .definition
            .as_ref()
            .map(|g| g.parameters.clone())
            .unwrap_or_default();
        for &index in &self.steps.path.clone() {
            let mut group = list.get(index).cloned().context("选中的动作组已不存在")?;
            list = members(&group)?;
            group.params.remove("operations");
            let mut parameters = self.group_parameters(&group);
            if let Some(args) = group.params.get("arguments") {
                for param in &mut parameters {
                    if let Some(value) = args.get(&param.id) {
                        param.value = self.step_literal(value, param.kind);
                    }
                }
            }
            self.steps.parameters = parameters;
            self.steps.ancestors.push(group);
        }
        Ok(list)
    }

    fn parent_parameters(&self) -> Vec<Variable> {
        self.context_groups()
            .last()
            .map(|g| self.group_parameters(g))
            .or_else(|| self.steps.definition.as_ref().map(|g| g.parameters.clone()))
            .unwrap_or_default()
    }

    pub(super) fn step_sources(&self, kind: VariableKind) -> Vec<(&'static str, Variable)> {
        let mut vars = Vec::new();
        vars.extend(self.steps.parameters.iter().cloned().map(|v| ("param", v)));
        if self.steps.definition.is_none()
            && let Some(doc) = &self.document
        {
            vars.extend(doc.route().variables.iter().cloned().map(|v| ("var", v)));
        }
        vars.extend(
            self.library
                .value
                .variables
                .iter()
                .cloned()
                .map(|v| ("global", v)),
        );
        vars.retain(|(_, v)| v.kind == kind);
        vars
    }

    pub(super) fn step_field_kind(&self, op: &Operation, key: &str) -> Option<VariableKind> {
        if is_group(op) {
            self.group_parameters(op)
                .into_iter()
                .find(|v| v.id == key)
                .map(|v| v.kind)
        } else {
            field_kind(op.kind, key)
        }
    }

    pub(super) fn open_definition_steps(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.flush(cx)?;
        let group = self
            .library
            .value
            .groups
            .iter()
            .find(|g| g.id == id)
            .cloned()
            .context("共享动作组已不存在")?;
        self.cancel_list_drag(cx);
        let session = DefinitionSession {
            dirty: false,
            ui_baseline: Vec::new(),
            working_steps: std::mem::take(&mut self.steps),
            working_fields: std::mem::take(&mut self.operation_fields),
            working_subscriptions: std::mem::take(&mut self.operation_subscriptions),
            working_scroll: std::mem::replace(&mut self.operation_scroll, ScrollHandle::new()),
            back_focus: cx.focus_handle(),
        };
        session.back_focus.focus(window, cx);
        self.steps.definition_session = Some(Box::new(session));
        self.steps.definition = Some(group);
        self.sync_steps(window, cx);
        let group_id = &self.steps.definition.as_ref().unwrap().id;
        self.steps.definition_session.as_mut().unwrap().ui_baseline = self
            .ui_state
            .groups
            .get(group_id)
            .cloned()
            .unwrap_or_default();
        Ok(())
    }

    fn leave_definition_steps(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let session = self
            .steps
            .definition_session
            .take()
            .context("请选择共享动作组")?;
        self.cancel_list_drag(cx);
        self.drag_epoch = self.drag_epoch.wrapping_add(1);
        self.steps = session.working_steps;
        self.operation_fields = session.working_fields;
        self.operation_subscriptions = session.working_subscriptions;
        self.operation_scroll = session.working_scroll;
        self.focus_catalog_back(window, cx);
        Ok(())
    }

    fn read_step_rows(&self, cx: &App) -> Result<Vec<Operation>> {
        self.operation_fields
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let mut op = row.descriptor.clone();
                op.name = row.name.read(cx).value().to_string();
                let group = is_group(&op);
                let mut args = op
                    .params
                    .get("arguments")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                for (key, input) in &row.fields {
                    let val = input
                        .value(cx)
                        .with_context(|| format!("第 {} 个动作的 {} 格式错误", i + 1, key))?;
                    if group {
                        args.insert(key.clone(), val);
                    } else if key == "jitter" && val.as_f64() == Some(0.) {
                        op.params.remove(key);
                    } else {
                        op.params.insert(key.clone(), val);
                    }
                }
                if group && !args.is_empty() {
                    op.params.insert("arguments".into(), Value::Object(args));
                }
                Ok(op)
            })
            .collect()
    }

    pub(super) fn flush_steps(&self, route: &mut Route, cx: &App) -> Result<()> {
        if self.steps.definition.is_none()
            && let Some(index) = self.selected
        {
            let point = route.points.get_mut(index).context("点位已不存在")?;
            replace_at(
                &mut point.operations,
                &self.steps.path,
                self.read_step_rows(cx)?,
            )?;
        }
        Ok(())
    }

    fn mark_step_input(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = &mut self.steps.definition_session {
            session.dirty = true;
        } else {
            self.form_pending = true;
        }
        cx.notify();
    }

    fn step_input(
        &mut self,
        key: &str,
        value: Value,
        kind: Option<VariableKind>,
        watch_document: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> OperationInput {
        if value.is_object() {
            return OperationInput::Binding(value);
        }
        let choice_key = match kind {
            Some(VariableKind::Button) => "button",
            Some(VariableKind::Bool) => "up",
            _ => "",
        };
        if let Some(mut choices) = parameter_choices(choice_key) {
            if choice_key == "up" && key != "up" {
                for c in &mut choices {
                    c.label = if c.value == json!(true) { "是" } else { "否" }.into();
                }
            }
            let selected = choices
                .iter()
                .position(|c| c.value == value)
                .map(gpui_kit::component::IndexPath::new);
            let state = cx.new(|cx| SelectState::new(choices, selected, window, cx));
            if watch_document {
                self.operation_subscriptions.push(cx.subscribe(
                    &state,
                    |v, _, event: &SelectEvent<Vec<ParameterChoice>>, cx| {
                        if matches!(event, SelectEvent::Confirm(Some(_))) {
                            v.mark_step_input(cx);
                        }
                    },
                ));
            }
            return OperationInput::Choice(state);
        }
        let is_text = value.is_string();
        let text = value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| value.to_string());
        let input = cx.new(|cx| InputState::new(window, cx).default_value(text));
        if watch_document {
            self.operation_subscriptions.push(cx.subscribe(
                &input,
                |v, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        v.mark_step_input(cx);
                    }
                },
            ));
        }
        OperationInput::Text(input, is_text)
    }

    pub(super) fn sync_steps(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_list_drag(cx);
        self.drag_epoch = self.drag_epoch.wrapping_add(1);
        let restored = self.restore_operation_states();
        let operations = match self.load_context() {
            Ok(operations) => operations,
            Err(error) => {
                self.error(error);
                Vec::new()
            }
        };
        self.operation_fields.clear();
        self.operation_subscriptions.clear();
        for (i, op) in operations.into_iter().enumerate() {
            let name = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("动作名称")
                    .default_value(op.name.clone())
            });
            self.operation_subscriptions.push(cx.subscribe(
                &name,
                |v, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        v.mark_step_input(cx);
                    }
                },
            ));
            let values = if is_group(&op) {
                op.params
                    .get("arguments")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default()
            } else {
                let mut params = Operation::new(op.kind, [0.5, 0.5]).params;
                for (key, val) in &op.params {
                    if field_kind(op.kind, key).is_some() {
                        params.insert(key.clone(), val.clone());
                    }
                }
                params.entry("jitter".to_owned()).or_insert(json!(0));
                params
            };
            let fields = values
                .into_iter()
                .map(|(k, v)| {
                    let kind = self.step_field_kind(&op, &k);
                    let input = self.step_input(&k, v, kind, true, window, cx);
                    (k, input)
                })
                .collect();
            self.operation_fields.push(OperationFields {
                ui_id: restored.get(i).map_or(i as u64 + 1, |s| s.id),
                drag_focus: cx.focus_handle(),
                kind: op.kind,
                name,
                expanded: restored.get(i).is_none_or(|s| s.expanded),
                toggle_focus: cx.focus_handle(),
                fields,
                descriptor: op,
            });
        }
    }

    fn commit_step_rows(&mut self, rows: Vec<Operation>) -> Result<()> {
        if let Some(group) = &mut self.steps.definition {
            return replace_at(&mut group.operations, &self.steps.path, rows);
        }
        let doc = self.document.as_mut().context("请选择路线")?;
        let index = self.selected.context("请选择点位")?;
        let mut root = doc
            .route()
            .points
            .get(index)
            .context("点位已不存在")?
            .operations
            .clone();
        replace_at(&mut root, &self.steps.path, rows)?;
        if doc.route().points[index].operations != root {
            doc.edit(|route| route.points[index].operations = root)?;
        }
        Ok(())
    }

    pub(super) fn perform_step(
        &mut self,
        action: StepAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        use StepAction::*;
        match &action {
            Dismiss => {
                self.steps.chooser = None;
                self.steps.pack = None;
                return Ok(());
            }
            Choose(at) => {
                self.steps.pack = None;
                self.steps.chooser = Some(GroupChooser {
                    position: at.unwrap_or(self.operation_fields.len()),
                    selected: self.library.value.groups.first().map(|g| g.id.clone()),
                    arguments: BTreeMap::new(),
                });
                return Ok(());
            }
            Preview(id) => {
                let chooser = self.steps.chooser.as_mut().context("请先选择动作组")?;
                if chooser.selected.as_ref() != Some(id) {
                    chooser.selected = Some(id.clone());
                    chooser.arguments.clear();
                }
                return Ok(());
            }
            PreviewValue(key, value) => {
                let group_id = self
                    .steps
                    .chooser
                    .as_ref()
                    .and_then(|c| c.selected.as_ref())
                    .context("请先选择动作组")?;
                let parameter = self
                    .library
                    .value
                    .groups
                    .iter()
                    .find(|g| &g.id == group_id)
                    .and_then(|g| g.parameters.iter().find(|p| p.id == *key))
                    .context("选择的参数已不存在")?;
                let kind = Some(parameter.kind);
                let input = value
                    .clone()
                    .map(|v| self.step_input(key, v, kind, false, window, cx));
                let arguments = &mut self.steps.chooser.as_mut().unwrap().arguments;
                if let Some(input) = input {
                    arguments.insert(key.clone(), input);
                } else {
                    arguments.remove(key);
                }
                return Ok(());
            }
            PackStart => {
                self.steps.chooser = None;
                let name = cx.new(|cx| InputState::new(window, cx).placeholder("例如：打开地图"));
                name.read(cx).focus_handle(cx).focus(window, cx);
                self.steps.pack = Some(PackDraft {
                    name,
                    anchor: None,
                    end: None,
                });
                return Ok(());
            }
            PackSelect(i) => {
                let p = self.steps.pack.as_mut().context("请先开始打包")?;
                if p.anchor.is_none() || p.end.is_some() {
                    p.anchor = Some(*i);
                    p.end = None;
                } else {
                    p.end = Some(*i);
                }
                return Ok(());
            }
            FinishDefinition(false) => {
                let session = self
                    .steps
                    .definition_session
                    .as_ref()
                    .context("请选择共享动作组")?;
                if !session.dirty {
                    return self.leave_definition_steps(window, cx);
                }
                self.confirmation = Some(Confirmation {
                    message: "动作组步骤有未保存的修改。放弃修改并返回动作组库？".into(),
                    choices: vec![
                        ("放弃并返回", Action::Step(DiscardDefinition)),
                        ("继续编辑", Action::Step(ResumeDefinition)),
                    ],
                });
                return Ok(());
            }
            DiscardDefinition => {
                self.restore_discarded_group_ui()?;
                return self.leave_definition_steps(window, cx);
            }
            ResumeDefinition => {
                if let Some(focus) = self.steps.definition_back_focus() {
                    focus.focus(window, cx);
                }
                return Ok(());
            }
            _ => {}
        }
        if self.steps.definition.is_none() {
            self.flush(cx)?;
        }
        let mut rows = self.read_step_rows(cx)?;
        // 内容相同的相邻步骤也各有身份。结构编辑同步移动这些身份；
        // 新引用与新副本在提交后分配自己的身份。
        let mut layout: Vec<_> = self
            .operation_fields
            .iter()
            .map(|row| (Some(row.ui_id), row.expanded))
            .collect();
        let focus;
        let mut library_change = None;
        let mut copied = None;
        match action {
            Enter(index) => {
                members(rows.get(index).context("动作组已不存在")?)?;
                self.commit_step_rows(rows)?;
                self.remember_operation_state()?;
                self.steps.path.push(index);
                self.steps.chooser = None;
                self.steps.pack = None;
                self.sync_steps(window, cx);
                self.operation_scroll.scroll_to_top_of_item(0);
                self.all_ops_focus.focus(window, cx);
                return Ok(());
            }
            Back => {
                self.commit_step_rows(rows)?;
                self.remember_operation_state()?;
                focus = self.steps.path.pop();
                self.steps.chooser = None;
                self.steps.pack = None;
                self.sync_steps(window, cx);
                self.focus_step(focus, window, cx);
                return Ok(());
            }
            FinishDefinition(true) => {
                self.commit_step_rows(rows)?;
                self.remember_operation_state()?;
                let group = self.steps.definition.clone().context("请选择共享动作组")?;
                let mut library = self.library.value.clone();
                *library
                    .groups
                    .iter_mut()
                    .find(|g| g.id == group.id)
                    .context("共享组已不存在")? = group.clone();
                return self.publish_library(library, window, cx, |view, window, cx| {
                    view.leave_definition_steps(window, cx)
                });
            }
            Add(kind, position) => {
                let pos = position.unwrap_or(rows.len());
                ensure!(pos <= rows.len(), "插入位置已失效");
                let anchor = self.step_anchor(&rows);
                rows.insert(pos, Operation::new(kind, anchor));
                layout.insert(pos, (None, true));
                focus = Some(pos);
            }
            Remove(i) => {
                ensure!(i < rows.len(), "步骤已不存在");
                rows.remove(i);
                layout.remove(i);
                focus = Some(i.min(rows.len().saturating_sub(1)));
            }
            Move(from, to) => {
                ensure!(from < rows.len() && to < rows.len(), "步骤位置已变化");
                let op = rows.remove(from);
                rows.insert(to, op);
                let presentation = layout.remove(from);
                layout.insert(to, presentation);
                focus = Some(to);
            }
            Copy(i) => {
                let op = rows.get(i).context("步骤已不存在")?.clone();
                rows.insert(i + 1, op);
                layout.insert(i + 1, (None, layout[i].1));
                copied = layout[i].0.map(|id| (i + 1, id));
                focus = Some(i + 1);
            }
            Toggle(i) => {
                let op = rows.get_mut(i).context("步骤已不存在")?;
                op.set_enabled(!op.enabled());
                focus = Some(i);
            }
            Detach(i) => {
                let original = rows.get(i).context("步骤已不存在")?;
                ensure!(original.kind == OpKind::GroupRef, "请选择共享组引用");
                rows[i] = self.library.value.detached_copy(original)?;
                focus = Some(i);
            }
            Insert(independent) => {
                let chooser = self.steps.chooser.as_ref().context("请先选择动作组")?;
                let id = chooser.selected.as_deref().context("请先选择动作组")?;
                let group = self
                    .library
                    .value
                    .groups
                    .iter()
                    .find(|g| g.id == id)
                    .context("选择的动作组已不存在")?;
                ensure!(chooser.position <= rows.len(), "插入位置已变化");
                let mut reference = Operation::group_ref(id);
                let mut args = serde_json::Map::new();
                for param in &group.parameters {
                    if let Some(input) = chooser.arguments.get(&param.id) {
                        let value = input
                            .value(cx)
                            .with_context(|| format!("组参数「{}」格式有误", param.name))?;
                        param.kind.check(
                            &self.step_literal(&value, param.kind),
                            &format!("组参数「{}」", param.name),
                        )?;
                        args.insert(param.id.clone(), value);
                    }
                }
                if !args.is_empty() {
                    reference
                        .params
                        .insert("arguments".into(), Value::Object(args));
                }
                let new_op = if independent {
                    self.library.value.detached_copy(&reference)?
                } else {
                    reference
                };
                rows.insert(chooser.position, new_op);
                layout.insert(chooser.position, (None, true));
                focus = Some(chooser.position);
            }
            Pack => {
                let draft = self.steps.pack.as_ref().context("请先选中要打包的步骤")?;
                let name = draft.name.read(cx).value().trim().to_owned();
                ensure!(!name.is_empty(), "请输入动作组名称");
                let a = draft.anchor.context("请选择要打包的连续步骤")?;
                let b = draft.end.unwrap_or(a);
                let mut candidate = self.library.value.clone();
                let vars = if self.steps.definition.is_none() {
                    self.document
                        .as_ref()
                        .map_or(&[][..], |d| d.route().variables.as_slice())
                } else {
                    &[]
                };
                candidate.pack_operations(
                    &mut rows,
                    a.min(b)..=a.max(b),
                    &name,
                    vars,
                    &self.parent_parameters(),
                )?;
                library_change = Some(candidate);
                layout.splice(a.min(b)..=a.max(b), [(None, true)]);
                focus = Some(a.min(b));
            }
            SetValue(i, key, value) => {
                let op = rows.get_mut(i).context("步骤已不存在")?;
                if is_group(op) {
                    let mut arguments = op
                        .params
                        .get("arguments")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    if let Some(value) = value {
                        arguments.insert(key, value);
                    } else {
                        arguments.remove(&key);
                    }
                    if arguments.is_empty() {
                        op.params.remove("arguments");
                    } else {
                        op.params
                            .insert("arguments".into(), Value::Object(arguments));
                    }
                } else {
                    op.params.insert(key, value.context("动作字段需要一个值")?);
                }
                focus = Some(i);
            }
            _ => unreachable!(),
        }
        let apply = move |view: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            view.commit_step_rows(rows)?;
            if let Some(session) = &mut view.steps.definition_session {
                session.dirty = true;
            }
            view.steps.chooser = None;
            view.steps.pack = None;
            let presentation = view.remember_step_layout(&layout, copied);
            view.sync_steps(window, cx);
            view.focus_step(focus, window, cx);
            presentation
        };
        if let Some(lib) = library_change {
            self.publish_library(lib, window, cx, apply)
        } else {
            apply(self, window, cx)
        }
    }

    fn focus_step(&self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = index
            && let Some(op) = self.operation_fields.get(i)
        {
            self.operation_scroll
                .scroll_to_top_of_item(i + self.operation_child_offset());
            op.toggle_focus.focus(window, cx);
        }
    }

    pub(super) fn step_anchor(&self, rows: &[Operation]) -> [f64; 2] {
        for op in rows {
            let key = match op.kind {
                OpKind::Click => "pos",
                OpKind::Drag | OpKind::DragNative => "from",
                _ => continue,
            };
            if let Some(v) = op.params.get(key) {
                let resolved = self.step_literal(v, VariableKind::Position);
                if let Ok(pair) = serde_json::from_value(resolved) {
                    return pair;
                }
            }
        }
        [0.5, 0.5]
    }

    pub(super) fn step_literal(&self, value: &Value, kind: VariableKind) -> Value {
        for (scope, variable) in self.step_sources(kind) {
            if value.get(scope).and_then(Value::as_str) == Some(variable.id.as_str()) {
                return variable.value;
            }
        }
        value.clone()
    }
}
