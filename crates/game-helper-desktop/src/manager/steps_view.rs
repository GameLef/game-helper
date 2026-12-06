//! 共享组选择、打包和参数来源都在编排列表中完成。
use super::*;
use game_helper_core::route::VariableKind;
use serde_json::{Value, json};

fn scope_name(scope: &str) -> &'static str {
    match scope {
        "param" => "组参数",
        "var" => "路线变量",
        _ => "全局变量",
    }
}

fn display_value(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}

impl Manager {
    pub(super) fn step_title(&self, op: &Operation) -> String {
        if !op.name.trim().is_empty() {
            return op.name.clone();
        }
        if op.kind == OpKind::GroupRef {
            return self
                .reference_definition(op)
                .map(|g| g.name.clone())
                .unwrap_or_else(|| "缺失的共享动作组".into());
        }
        op_name(op.kind).into()
    }

    pub(super) fn step_status(&self, op: &Operation) -> String {
        let mut text = op_name(op.kind).to_owned();
        if !op.enabled() {
            text.push_str(" · 已禁用");
        }
        if self.context_groups().iter().any(|g| !g.enabled())
            || self.steps.definition.as_ref().is_some_and(|g| !g.enabled)
        {
            text.push_str(" · 上级组已禁用");
        }
        if op.kind == OpKind::GroupRef {
            match self.reference_definition(op) {
                Some(g) if !g.enabled => text.push_str(" · 共享定义已禁用"),
                None => text.push_str(" · 找不到组定义"),
                _ => {}
            }
        }
        text
    }

    pub(super) fn pack_selection_button(&self, index: usize, cx: &Context<Self>) -> Option<Button> {
        let pack = self.steps.pack.as_ref()?;
        let selected = pack.anchor.is_some_and(|a| {
            let b = pack.end.unwrap_or(a);
            (a.min(b)..=a.max(b)).contains(&index)
        });
        Some(
            self.button(
                ("pack-select", index),
                if selected { "✓ 已选" } else { "选择" },
                Action::Step(StepAction::PackSelect(index)),
                false,
                cx,
            )
            .small()
            .ghost()
            .toggled(selected)
            .accessibility_label(format!("选择第 {} 步作为打包边界", index + 1)),
        )
    }

    pub(super) fn group_step_menu(
        &self,
        index: usize,
        operation: &OperationFields,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let id = format!("operation-more-{index}");
        let manager = cx.weak_entity();
        let epoch = self.drag_epoch;
        let enable = if operation.descriptor.enabled() {
            "禁用"
        } else {
            "启用"
        };
        let number = index + 1;
        Button::new(id.clone())
            .accessibility_id(id)
            .accessibility_label(format!("动作 {number} 的更多操作"))
            .label("更多 ▾")
            .small()
            .ghost()
            .h(px(28.))
            .disabled(self.controls_busy() || self.confirmation.is_some() || self.capture.is_some())
            .dropdown_menu(move |mut menu, _, popup_cx| {
                let actions = [
                    ("step-enable", enable, StepAction::Toggle(index)),
                    ("step-copy", "复制", StepAction::Copy(index)),
                    ("op-delete", "删除", StepAction::Remove(index)),
                ];
                for (id, label, step) in actions {
                    let action = Action::Step(step);
                    let button_action = action.clone();
                    let item_manager = manager.clone();
                    let button_manager = manager.clone();
                    let popup = popup_cx.weak_entity();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            let manager = button_manager.clone();
                            let popup = popup.clone();
                            let action = button_action.clone();
                            let mut button = Button::new((id, index))
                                .accessibility_id(format!("{id}-{index}"))
                                .accessibility_label(format!("{label}动作 {number}"))
                                .label(label)
                                .small()
                                .ghost()
                                .h(px(28.))
                                .w_full()
                                .justify_start();
                            if id == "op-delete" {
                                button = button.text_color(color(DANGER));
                            }
                            button.on_click(move |_, window, cx| {
                                // UI Automation invokes the button without bubbling to the item.
                                let _ = popup.update(cx, |_, cx| cx.emit(gpui_kit::DismissEvent));
                                enqueue_operation_add(&manager, action.clone(), epoch, window, cx);
                                cx.stop_propagation();
                            })
                        })
                        .on_click(move |_, window, cx| {
                            enqueue_operation_add(&item_manager, action.clone(), epoch, window, cx);
                        }),
                    );
                }
                menu
            })
    }

    pub(super) fn step_context_toolbar(
        &self,
        title: Div,
        actions: Option<Div>,
        cx: &Context<Self>,
    ) -> Div {
        let mut bar = row().gap_3().flex_wrap();
        let mut context = column().flex_1().min_w(px(150.)).gap_1();
        if !self.steps.path.is_empty() {
            let root = if let Some(group) = &self.steps.definition {
                group.name.clone()
            } else {
                let point_name = self.text("point_name", cx);
                if point_name.trim().is_empty() {
                    format!("第 {} 点", self.selected.unwrap_or(0) + 1)
                } else {
                    point_name
                }
            };
            let mut ancestors = self
                .context_groups()
                .iter()
                .map(|group| self.step_title(group));
            let _ = ancestors.next_back();
            let lineage = std::iter::once(root)
                .chain(ancestors)
                .collect::<Vec<_>>()
                .join("  ›  ");
            let tooltip = lineage.clone();
            context = context.child(
                muted(lineage)
                    .line_height(px(16.))
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .id("group-step-breadcrumb")
                    .tooltip(move |w, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(w, cx)
                    }),
            );
            bar = bar.child(
                self.button(
                    "steps-back",
                    "返回上一级",
                    Action::Step(StepAction::Back),
                    false,
                    cx,
                )
                .accessibility_id("steps-back")
                .small()
                .ghost()
                .flex_shrink_0(),
            );
        } else if let Some(focus) = self.steps.definition_back_focus() {
            bar = bar.child(
                self.button(
                    "return-group-steps",
                    "返回动作组库",
                    Action::Step(StepAction::FinishDefinition(false)),
                    false,
                    cx,
                )
                .accessibility_id("return-group-steps")
                .track_focus(focus)
                .small()
                .ghost()
                .flex_shrink_0(),
            );
        }
        if let Some(actions) = actions {
            column().gap_3().child(bar).child(
                row()
                    .gap_3()
                    .flex_wrap()
                    .child(context.child(title))
                    .child(actions),
            )
        } else {
            bar.child(context.child(title))
        }
    }

    pub(super) fn definition_save_button(&self, cx: &Context<Self>) -> Option<Button> {
        self.steps.definition.as_ref()?;
        Some(
            self.button(
                "save-group-steps",
                "保存组定义",
                Action::Step(StepAction::FinishDefinition(true)),
                false,
                cx,
            )
            .accessibility_id("save-group-steps")
            .small()
            .h(px(28.))
            .primary()
            .border_1()
            .border_color(color(EMPHASIS)),
        )
    }

    pub(super) fn step_auxiliary_panel(&self, cx: &Context<Self>) -> Option<Div> {
        if let Some(pack) = &self.steps.pack {
            let range = pack
                .anchor
                .map(|a| {
                    let b = pack.end.unwrap_or(a);
                    format!("第 {} 至 {} 步", a.min(b) + 1, a.max(b) + 1)
                })
                .unwrap_or_else(|| "依次选择首步和末步".into());
            return Some(
                row()
                    .px_4()
                    .py_2()
                    .flex_wrap()
                    .child(heading("打包为共享动作组"))
                    .child(muted(range))
                    .child(
                        Input::new(&pack.name)
                            .aria_label("新共享动作组名称")
                            .w(px(180.)),
                    )
                    .child(
                        self.button(
                            "pack-confirm",
                            "创建并原位引用",
                            Action::Step(StepAction::Pack),
                            pack.anchor.is_none(),
                            cx,
                        )
                        .small(),
                    )
                    .child(
                        self.button(
                            "pack-dismiss",
                            "取消",
                            Action::Step(StepAction::Dismiss),
                            false,
                            cx,
                        )
                        .small()
                        .ghost(),
                    ),
            );
        }
        let chooser = self.steps.chooser.as_ref()?;
        let definition = chooser
            .selected
            .as_ref()
            .and_then(|id| self.library.value.groups.iter().find(|g| &g.id == id));
        let mut options = column()
            .id("choose-group-list")
            .overflow_y_scroll()
            .min_w(px(130.))
            .max_w(px(230.))
            .max_h(px(150.))
            .gap_1();
        for group in &self.library.value.groups {
            options = options.child(
                self.button(
                    format!("pick-group-{}", group.id),
                    group.name.clone(),
                    Action::Step(StepAction::Preview(group.id.clone())),
                    false,
                    cx,
                )
                .small()
                .ghost()
                .toggled(chooser.selected.as_ref() == Some(&group.id)),
            );
        }
        let mut detail = column().flex_1().gap_1();
        if let Some(group) = definition {
            detail = detail
                .child(heading(group.name.clone()))
                .child(muted(format!(
                    "{} 个步骤 · {} 个参数 · {}",
                    group.operations.len(),
                    group.parameters.len(),
                    if group.enabled {
                        "已启用"
                    } else {
                        "已禁用"
                    }
                )));
            let mut preview = column()
                .id("group-preview")
                .overflow_y_scroll()
                .max_h(px(95.));
            for (i, op) in group.operations.iter().enumerate() {
                preview = preview.child(muted(format!(
                    "{}. {}{}",
                    i + 1,
                    self.step_title(op),
                    if op.enabled() { "" } else { "（已禁用）" }
                )));
            }
            detail = detail.child(preview);
            if !group.parameters.is_empty() {
                let mut arguments = column()
                    .id("group-insert-arguments")
                    .max_h(px(160.))
                    .gap_1()
                    .overflow_y_scroll();
                for p in &group.parameters {
                    arguments = arguments.child(self.step_value_control(
                        None,
                        Some(p.kind),
                        &p.id,
                        &p.name,
                        chooser.arguments.get(&p.id),
                        Some(p.value.clone()),
                        cx,
                    ));
                }
                detail = detail.child(arguments);
            }
            detail = detail.child(
                row()
                    .flex_wrap()
                    .child(
                        self.button(
                            "insert-linked-group",
                            "插入共享引用",
                            Action::Step(StepAction::Insert(false)),
                            false,
                            cx,
                        )
                        .small()
                        .primary(),
                    )
                    .child(
                        self.button(
                            "insert-independent-group",
                            "插入独立副本",
                            Action::Step(StepAction::Insert(true)),
                            false,
                            cx,
                        )
                        .small(),
                    ),
            );
        } else {
            detail = detail.child(muted(
                "组库为空。选择当前点位的连续动作用「打包为组」创建第一个组。",
            ));
        }
        Some(
            column()
                .px_4()
                .py_2()
                .gap_2()
                .border_b_1()
                .border_color(color(BORDER))
                .child(
                    row().justify_between().child(heading("选择动作组")).child(
                        self.button(
                            "close-group-picker",
                            "关闭",
                            Action::Step(StepAction::Dismiss),
                            false,
                            cx,
                        )
                        .small()
                        .ghost(),
                    ),
                )
                .child(row().items_start().child(options).child(detail)),
        )
    }

    pub(super) fn group_detail(&self, index: usize, op: &Operation, cx: &Context<Self>) -> Div {
        let mut panel = row().flex_wrap();
        if op.kind == OpKind::Group {
            let count = op
                .params
                .get("operations")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            panel = panel.child(muted(format!("{count} 个子步骤"))).child(
                self.button(
                    ("edit-children", index),
                    "编辑子步骤",
                    Action::Step(StepAction::Enter(index)),
                    false,
                    cx,
                )
                .small(),
            );
        } else if let Some(group) = self.reference_definition(op) {
            panel = panel
                .child(muted(format!(
                    "共享定义 · {} · {} 个子步骤",
                    group.name,
                    group.operations.len()
                )))
                .child(
                    self.button(
                        ("detach-group", index),
                        "转为独立副本",
                        Action::Step(StepAction::Detach(index)),
                        false,
                        cx,
                    )
                    .small(),
                );
        } else {
            panel = panel.child(muted("组定义缺失，请在组库中恢复定义或替换这一步。"));
        }
        panel
    }

    fn source_menu(
        &self,
        index: Option<usize>,
        key: &str,
        title: &str,
        kind: VariableKind,
        current: Option<&Value>,
        default: Option<&Value>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let mut choices = Vec::new();
        let literal = current
            .map(|v| self.step_literal(v, kind))
            .or_else(|| default.cloned())
            .filter(|v| !v.is_object() && !v.is_null())
            .unwrap_or_else(|| kind.default_value());
        if default.is_some() {
            choices.push(("使用组参数默认值".to_owned(), None));
        }
        choices.push(("使用固定值".to_owned(), Some(literal)));
        for (scope, v) in self.step_sources(kind) {
            choices.push((
                format!(
                    "{} · {}  ({})",
                    scope_name(scope),
                    v.name,
                    display_value(&v.value)
                ),
                Some(json!({(scope):v.id})),
            ));
        }
        let key = key.to_owned();
        let manager = cx.weak_entity();
        let epoch = self.drag_epoch;
        let (id, label) = index.map_or_else(
            || {
                (
                    format!("insert-source-{key}"),
                    format!("更改插入参数 {title} 的值来源"),
                )
            },
            |i| {
                (
                    format!("step-source-{i}-{key}"),
                    format!("更改第 {} 步的 {title} 值来源", i + 1),
                )
            },
        );
        Button::new(id.clone())
            .accessibility_id(id)
            .label("值来源 ▾")
            .small()
            .ghost()
            .accessibility_label(label)
            .disabled(self.controls_busy() || self.confirmation.is_some())
            .dropdown_menu(move |mut menu, _, popup_cx| {
                for (number, (label, value)) in choices.iter().enumerate() {
                    let label = label.clone();
                    let action = Action::Step(match index {
                        Some(i) => StepAction::SetValue(i, key.clone(), value.clone()),
                        None => StepAction::PreviewValue(key.clone(), value.clone()),
                    });
                    let popup = popup_cx.weak_entity();
                    let mgr = manager.clone();
                    let button_action = action.clone();
                    let outer = manager.clone();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            let mgr = mgr.clone();
                            let action = button_action.clone();
                            let popup = popup.clone();
                            Button::new(("step-source-option", number))
                                .label(label.clone())
                                .accessibility_label(label.clone())
                                .small()
                                .ghost()
                                .justify_start()
                                .w_full()
                                .on_click(move |_, w, cx| {
                                    let _ =
                                        popup.update(cx, |_, cx| cx.emit(gpui_kit::DismissEvent));
                                    enqueue_operation_add(&mgr, action.clone(), epoch, w, cx);
                                    cx.stop_propagation();
                                })
                        })
                        .on_click(move |_, w, cx| {
                            enqueue_operation_add(&outer, action.clone(), epoch, w, cx)
                        }),
                    );
                }
                menu
            })
    }

    pub(super) fn step_value_control(
        &self,
        index: Option<usize>,
        kind: Option<VariableKind>,
        key: &str,
        title: &str,
        input: Option<&OperationInput>,
        default: Option<Value>,
        cx: &Context<Self>,
    ) -> Div {
        let (id, label) = index.map_or_else(
            || (format!("insert-value-{key}"), format!("插入参数 {title}")),
            |i| {
                (
                    format!("operation-{i}-{key}"),
                    format!("动作 {} {title}", i + 1),
                )
            },
        );
        let current = input.and_then(|v| v.value(cx).ok());
        let control = match input {
            Some(OperationInput::Text(value, _)) => Input::new(value)
                .accessibility_id(id.clone())
                .aria_label(label)
                .disabled(self.controls_busy() || self.confirmation.is_some())
                .w_full()
                .into_any_element(),
            Some(OperationInput::Choice(value)) => div()
                .id(format!("choice-{id}"))
                .role(gpui_kit::Role::Group)
                .accessibility_id(id.clone())
                .w_full()
                .child(
                    Select::new(value)
                        .id(id)
                        .accessibility_label(label)
                        .disabled(self.controls_busy() || self.confirmation.is_some())
                        .w_full(),
                )
                .into_any_element(),
            Some(OperationInput::Binding(value)) => {
                let bound = kind.and_then(|ty| {
                    self.step_sources(ty).into_iter().find(|(scope, v)| {
                        value.get(*scope).and_then(Value::as_str) == Some(v.id.as_str())
                    })
                });
                let summary = bound
                    .map(|(scope, v)| {
                        format!(
                            "{} · {} = {}",
                            scope_name(scope),
                            v.name,
                            display_value(&v.value)
                        )
                    })
                    .unwrap_or_else(|| format!("找不到匹配的变量 · {value}"));
                muted(summary).into_any_element()
            }
            None => muted(
                default
                    .as_ref()
                    .map(|v| format!("默认值 · {}", display_value(v)))
                    .unwrap_or_default(),
            )
            .into_any_element(),
        };
        let mut header = row().flex_wrap().child(muted(title.to_owned()));
        if let Some(kind) = kind {
            header = header.child(self.source_menu(
                index,
                key,
                title,
                kind,
                current.as_ref(),
                default.as_ref(),
                cx,
            ));
        }
        column()
            .gap_1()
            .flex_1()
            .min_w(px(155.))
            .max_w(px(340.))
            .child(header)
            .child(control)
    }
}
