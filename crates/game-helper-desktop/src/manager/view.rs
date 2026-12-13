//! Route workspace presentation. All document mutations stay in the parent actions.
use super::*;
use crate::workspace_theme::*;
use game_helper_core::{
    config::hotkey_display,
    storage::{StepPhase, StepPoint},
};
use gpui_kit::base::{h_resizable, resizable_panel};
use gpui_kit::component::{
    Selectable, Sizable,
    button::{ButtonCustomVariant, ButtonVariants},
    input::{Editor, Input},
    menu::{DropdownMenu, PopupMenuItem},
    select::Select,
    switch::Switch,
};
use gpui_kit::{
    Div, FontWeight, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
#[path = "steps_view.rs"]
mod steps_view;

fn column() -> Div {
    div().flex().flex_col().min_w_0()
}
fn row() -> Div {
    div().flex().items_center().gap_2().min_w_0()
}
fn muted(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(color(MUTED))
        .child(text.into())
}
fn list_detail(text: impl Into<SharedString>, selected: bool) -> Div {
    muted(text).text_color(color(if selected { LIST_SELECTED_MUTED } else { MUTED }))
}
fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}
fn empty(title: &str, detail: &str) -> Div {
    column()
        .gap_2()
        .p_5()
        .child(
            heading(title.to_owned())
                .id("empty-state-title")
                .role(gpui_kit::Role::Status)
                .aria_label(title.to_owned()),
        )
        .child(muted(detail.to_owned()))
}
fn op_name(kind: OpKind) -> &'static str {
    match kind {
        OpKind::Click => "点击",
        OpKind::Key => "按下 / 松开",
        OpKind::Tap => "点按",
        OpKind::Press => "按住按键",
        OpKind::Wheel => "滚轮",
        OpKind::Drag => "拖动",
        OpKind::Wait => "等待",
        OpKind::DragNative => "原生拖动",
        OpKind::Group => "独立动作组",
        OpKind::GroupRef => "共享组引用",
    }
}
fn parameter_name(key: &str) -> &str {
    match key {
        "pos" => "点击坐标 [x, y]",
        "button" => "鼠标按键",
        "clicks" => "点击次数",
        "key" => "按键",
        "up" => "按键动作",
        "ms" => "时长（ms）",
        "delta" => "滚动量",
        "from" => "起点 [x, y]",
        "to" => "终点 [x, y]",
        "duration" => "拖动时长（ms）",
        "speed" => "移动速度（0～100）",
        "pre_drag_distance" => "预拖动距离（物理像素）",
        "pre_drag_speed" => "预拖动速度（1～100）",
        "pre_drag_delay" => "预拖动后等待（ms）",
        "jitter" => "随机偏移",
        _ => key,
    }
}

// Defer the edit until PopupMenu has dismissed and restored its trigger;
// otherwise dismiss would steal focus from the newly inserted name input.
fn enqueue_operation_add(
    manager: &gpui_kit::WeakEntity<Manager>,
    action: Action,
    epoch: u64,
    window: &mut Window,
    cx: &mut App,
) {
    let _ = manager.update(cx, |_, cx| {
        cx.defer_in(window, move |view, window, cx| {
            if view.drag_epoch == epoch
                && !view.busy
                && !view.opening_route
                && !view.ui_closing
                && view.confirmation.is_none()
            {
                view.action(action, window, cx);
            }
        });
    });
}

impl Manager {
    fn field(&self, key: &'static str, label: &'static str) -> Div {
        column()
            .gap_1()
            .flex_1()
            .min_w(px(140.))
            .child(muted(label))
            .child(
                Input::new(&self.fields[key])
                    .accessibility_id(key)
                    .aria_label(label)
                    .disabled(self.controls_busy() || self.confirmation.is_some())
                    .w_full(),
            )
    }

    fn operation_add_menu(
        &self,
        id: String,
        label: &'static str,
        position: Option<usize>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let manager = cx.weak_entity();
        let epoch = self.drag_epoch;
        Button::new(id.clone())
            .accessibility_id(id)
            .label(label)
            .small()
            .h(px(28.))
            .disabled(
                self.busy || self.opening_route || self.ui_closing || self.confirmation.is_some(),
            )
            .dropdown_menu(move |mut menu, _, popup_cx| {
                let popup = popup_cx.weak_entity();
                let mut actions: Vec<_> = OpKind::ALL
                    .into_iter()
                    .map(|kind| (kind.label(), op_name(kind), Action::AddOp(kind, position)))
                    .collect();
                actions.push((
                    "group",
                    "从动作组库选择…",
                    Action::Step(StepAction::Choose(position)),
                ));
                for (id, name, action) in actions {
                    let button_manager = manager.clone();
                    let item_manager = manager.clone();
                    let popup = popup.clone();
                    let button_action = action.clone();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            let manager = button_manager.clone();
                            let popup = popup.clone();
                            let action = button_action.clone();
                            Button::new(format!("operation-add-{id}"))
                                .accessibility_id(format!("operation-add-{id}"))
                                .accessibility_label(name)
                                .label(name)
                                .ghost()
                                .small()
                                .h(px(28.))
                                .w_full()
                                .justify_start()
                                .on_click(move |_, window, cx| {
                                    // A direct UI Automation invocation does not
                                    // bubble to PopupMenu's outer menu item.
                                    let _ =
                                        popup.update(cx, |_, cx| cx.emit(gpui_kit::DismissEvent));
                                    enqueue_operation_add(
                                        &manager,
                                        action.clone(),
                                        epoch,
                                        window,
                                        cx,
                                    );
                                    cx.stop_propagation();
                                })
                        })
                        .on_click(move |_, window, cx| {
                            enqueue_operation_add(&item_manager, action.clone(), epoch, window, cx);
                        }),
                    );
                }
                menu.min_w(px(150.))
            })
    }

    fn ui_persistence_warning(&self, cx: &Context<Self>) -> Option<Div> {
        let message = self.ui_error.as_ref()?;
        Some(
            row()
                .gap_2()
                .px_3()
                .py_1()
                .flex_shrink_0()
                .bg(color(ERROR_BG))
                .child(
                    div()
                        .id("manager-ui-warning")
                        .accessibility_id("manager-ui-warning")
                        .role(gpui_kit::Role::Status)
                        .aria_label(message.clone())
                        .text_size(px(12.))
                        .text_color(color(DANGER))
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(message.clone()),
                )
                .child(
                    Button::new("manager-ui-retry")
                        .accessibility_id("manager-ui-retry")
                        .label("重试")
                        .small()
                        .h(px(28.))
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.retry_ui_persistence(window, cx);
                        })),
                )
                .children(self.ui_closing.then(|| {
                    Button::new("manager-ui-close-anyway")
                        .accessibility_id("manager-ui-close-anyway")
                        .label("直接关闭")
                        .small()
                        .h(px(28.))
                        .on_click(|_, window, _| window.remove_window())
                })),
        )
    }

    fn route_library(&self, cx: &Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value().to_lowercase();
        let mut entries = column().gap(px(2.));
        let mut visible = 0;
        for (i, entry) in self.routes.iter().enumerate() {
            if !query.is_empty()
                && !entry.name.to_lowercase().contains(&query)
                && !entry.stem.to_lowercase().contains(&query)
            {
                continue;
            }
            visible += 1;
            let selected = self.document.as_ref().is_some_and(|d| d.path == entry.path);
            let route_binding = self
                .config
                .as_ref()
                .and_then(|c| c.value.binding_for(&entry.stem));
            let binding = route_binding
                .map(|b| game_helper_core::config::hotkey_display(&b.hotkey))
                .unwrap_or_else(|| "未绑定".into());
            let enabled = route_binding.is_some_and(|b| b.enabled);
            let file = format!("{}.yaml", entry.stem);
            let detail = format!(
                "{}\n{}\n{} 个点位 · {}{}",
                entry.name,
                file,
                entry.points,
                binding,
                entry
                    .error
                    .as_ref()
                    .map(|e| format!("\n格式有误，打开修复：{e}"))
                    .unwrap_or_default(),
            );
            let tooltip = detail.clone();
            let summary = if entry.error.is_some() {
                list_detail("格式有误", selected).text_color(color(DANGER))
            } else {
                list_detail(format!("{} 点", entry.points), selected)
            };
            let title = column()
                .w_full()
                .gap(px(2.))
                .child(
                    row()
                        .w_full()
                        .line_height(px(20.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(entry.name.clone()),
                        )
                        .child(summary.flex_shrink_0().whitespace_nowrap()),
                )
                .child(
                    row()
                        .w_full()
                        .line_height(px(16.))
                        .child(
                            list_detail(file, selected)
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap(),
                        )
                        .child(
                            list_detail(binding.to_owned(), selected)
                                .flex_shrink_0()
                                .max_w(px(88.))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap(),
                        ),
                );
            let variant = ButtonCustomVariant::new(cx)
                .color(color(SURFACE))
                .foreground(color(TEXT))
                .hover(color(CANVAS))
                .active(color(LIST_SELECTED));
            let stem = entry.stem.clone();
            let switch_disabled = self.controls_busy()
                || self.config.is_none()
                || self.confirmation.is_some()
                || self.capture.is_some()
                || self.daemon.busy
                || self.daemon_error.is_some()
                || route_binding.is_none()
                || (entry.error.is_some() && !enabled);
            entries = entries.child(
                row()
                    .gap(px(4.))
                    .w_full()
                    .child(
                        self.button(
                            ("route", i),
                            "",
                            Action::Open(entry.path.clone()),
                            false,
                            cx,
                        )
                        .accessibility_id(format!("route-{}", entry.stem))
                        .accessibility_label(format!(
                            "{} {}",
                            entry.stem,
                            detail.replace('\n', "，")
                        ))
                        .tooltip(tooltip)
                        .custom(variant)
                        .selected(selected)
                        .w_full()
                        .h(px(48.))
                        .flex_shrink_0()
                        .px_2()
                        .py_1()
                        .border_l_2()
                        .border_color(color(if selected { EMPHASIS } else { SURFACE }))
                        .flex_1()
                        .min_w_0()
                        .child(title),
                    )
                    .child(
                        div()
                            .id(format!("route-hotkey-{}", entry.stem))
                            .accessibility_id(format!("route-hotkey-{}", entry.stem))
                            .role(gpui_kit::Role::Group)
                            .aria_label(format!("{} 快捷键设置", entry.name))
                            .flex_shrink_0()
                            .px_1()
                            .child(
                                Switch::new(("route-switch", i))
                                    .small()
                                    .checked(enabled)
                                    .disabled(switch_disabled)
                                    .accessibility_label(format!("{} 快捷键开关", entry.name))
                                    .tooltip(if route_binding.is_none() {
                                        "请先设置快捷键"
                                    } else if entry.error.is_some() && !enabled {
                                        "请先修复并保存路线"
                                    } else if enabled {
                                        "关闭此路线的快捷键"
                                    } else {
                                        "开启此快捷键，并关闭其他同键路线"
                                    })
                                    .on_change(cx.listener(
                                        move |view, checked: &bool, window, cx| {
                                            view.action(
                                                Action::ToggleHotkey(stem.clone(), *checked),
                                                window,
                                                cx,
                                            );
                                        },
                                    )),
                            ),
                    ),
            );
        }
        if visible == 0 {
            entries = entries.child(if self.routes.is_empty() {
                empty("路线库还是空的", "新建路线，或从 YAML 文件导入。")
            } else {
                empty("没有匹配的路线", "试试其他名称，或清空搜索。")
            });
        }
        let mut tools = column()
            .flex_shrink_0()
            .gap_2()
            .px_3()
            .py_2()
            .child(
                row()
                    .justify_between()
                    .child(heading("路线库"))
                    .child(muted(format!("{} 条", self.routes.len()))),
            )
            .child(Styled::h(
                Input::new(&self.search)
                    .small()
                    .disabled(self.controls_busy() || self.confirmation.is_some())
                    .w_full(),
                px(28.),
            ))
            .child(
                row()
                    .flex_wrap()
                    .child(
                        self.button("new-toggle", "新建路线", Action::ToggleNew, false, cx)
                            .secondary()
                            .small()
                            .h(px(28.)),
                    )
                    .child(
                        self.button("import", "导入", Action::Import, false, cx)
                            .ghost()
                            .small()
                            .h(px(28.)),
                    )
                    .child(
                        self.button("refresh", "刷新", Action::Refresh, false, cx)
                            .ghost()
                            .small()
                            .h(px(28.)),
                    ),
            );
        if self.new_open {
            tools = tools.child(
                column()
                    .gap_2()
                    .p_3()
                    .bg(color(CANVAS))
                    .rounded(px(6.))
                    .child(self.field("stem", "文件名（不含扩展名）"))
                    .child(
                        self.button("new", "创建草稿", Action::New, false, cx)
                            .primary()
                            .border_1()
                            .border_color(color(EMPHASIS))
                            .small(),
                    ),
            );
        }
        column()
            .size_full()
            .bg(color(SURFACE))
            .border_r_1()
            .border_color(color(BORDER))
            .child(tools)
            .child(
                div()
                    .id("route-list")
                    .accessibility_id("route-list")
                    .role(gpui_kit::Role::Group)
                    .aria_label("路线列表")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_3()
                    .child(entries),
            )
            .child(
                muted("路线仅在点击保存后写入文件")
                    .flex_shrink_0()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(color(BORDER)),
            )
    }

    fn workspace_header(&self, source_mode: bool, cx: &Context<Self>) -> impl IntoElement {
        let title = self
            .document
            .as_ref()
            .map(|_| self.text("name", cx))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "未命名路线".into());
        let file = self
            .document
            .as_ref()
            .map(|d| {
                d.path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            })
            .unwrap_or_default();
        let saved = if self.dirty() {
            "有未保存修改"
        } else {
            "已保存"
        };
        let title_tooltip = title.clone();
        let file_tooltip = file.clone();
        let modes = row()
            .gap_1()
            .flex_shrink_0()
            .child(
                self.button(
                    "form",
                    "点位编辑",
                    Action::Switch(EditMode::Form),
                    false,
                    cx,
                )
                .ghost()
                .small()
                .h(px(28.))
                .selected(!source_mode),
            )
            .child(
                self.button(
                    "yaml",
                    "YAML 源码",
                    Action::Switch(EditMode::Source),
                    false,
                    cx,
                )
                .ghost()
                .small()
                .h(px(28.))
                .selected(source_mode),
            );
        let commands = row()
            .gap_1()
            .flex_shrink_0()
            .child(
                self.button(
                    "properties-toggle",
                    "路线属性",
                    Action::ToggleProperties,
                    source_mode,
                    cx,
                )
                .ghost()
                .small()
                .h(px(28.))
                .selected(self.properties_open && !source_mode),
            )
            .child(
                self.button("files-toggle", "文件操作", Action::ToggleFiles, false, cx)
                    .ghost()
                    .small()
                    .h(px(28.))
                    .selected(self.files_open),
            )
            .child(
                self.button("save", "保存", Action::Save(false, None), false, cx)
                    .primary()
                    .small()
                    .h(px(28.))
                    .border_1()
                    .border_color(color(EMPHASIS)),
            );
        let mut header = column()
            .id("workspace-header")
            .accessibility_id("workspace-header")
            .role(gpui_kit::Role::Group)
            .aria_label("路线工具栏")
            .flex_shrink_0()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(color(BORDER))
            .bg(color(SURFACE))
            .child(
                row()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        column()
                            .flex_1()
                            .min_w(px(160.))
                            .overflow_hidden()
                            .child(
                                div()
                                    .id("route-context-name")
                                    .text_size(px(17.))
                                    .line_height(px(22.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .tooltip(move |w, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(
                                            title_tooltip.clone(),
                                        )
                                        .build(w, cx)
                                    })
                                    .child(title),
                            )
                            .child(
                                row()
                                    .gap(px(8.))
                                    .line_height(px(16.))
                                    .child(
                                        muted(file)
                                            .id("route-context-file")
                                            .accessibility_id("route-context-file")
                                            .role(gpui_kit::Role::Label)
                                            .aria_label(file_tooltip.clone())
                                            .flex_shrink_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .tooltip(move |w, cx| {
                                                gpui_kit::component::tooltip::Tooltip::new(
                                                    file_tooltip.clone(),
                                                )
                                                .build(w, cx)
                                            }),
                                    )
                                    .child(
                                        div()
                                            .id("route-save-state")
                                            .accessibility_id("route-save-state")
                                            .role(gpui_kit::Role::Label)
                                            .aria_label(saved)
                                            .flex_shrink_0()
                                            .text_size(px(12.))
                                            .text_color(color(if self.dirty() {
                                                WARNING
                                            } else {
                                                MUTED
                                            }))
                                            .child(saved),
                                    ),
                            ),
                    )
                    .child(row().gap_2().flex_wrap().child(modes).child(commands)),
            );
        if self.files_open {
            header = header.child(
                row()
                    .id("file-operations")
                    .accessibility_id("file-operations")
                    .role(gpui_kit::Role::Group)
                    .aria_label("文件操作")
                    .flex_wrap()
                    .gap_2()
                    .p_2()
                    .bg(color(CANVAS))
                    .rounded(px(4.))
                    .child(
                        self.button("export", "导出", Action::Export, false, cx)
                            .small()
                            .h(px(32.))
                            .border_1()
                            .border_color(color(CONTROL_BORDER)),
                    )
                    .child(
                        self.button("reveal", "定位文件", Action::Reveal, false, cx)
                            .small()
                            .h(px(32.))
                            .border_1()
                            .border_color(color(CONTROL_BORDER)),
                    )
                    .child(
                        self.button(
                            "delete",
                            "删除路线",
                            Action::Delete(false),
                            self.daemon.busy,
                            cx,
                        )
                        .small()
                        .h(px(32.))
                        .border_1()
                        .border_color(color(CONTROL_BORDER))
                        .text_color(color(DANGER)),
                    ),
            );
        }
        if self.properties_open && !source_mode {
            header = header.child(
                column()
                    .id("route-properties")
                    .accessibility_id("route-properties")
                    .role(gpui_kit::Role::Group)
                    .aria_label("路线属性")
                    .max_h(px(160.))
                    .overflow_y_scroll()
                    .flex_shrink_0()
                    .gap_2()
                    .p_2()
                    .bg(color(CANVAS))
                    .rounded(px(4.))
                    .child(
                        row()
                            .flex_wrap()
                            .items_start()
                            .gap_3()
                            .child(self.field("name", "路线名称"))
                            .child(self.field("note", "路线备注")),
                    )
                    .child(
                        row()
                            .flex_wrap()
                            .items_start()
                            .gap_3()
                            .child(self.field("process", "目标进程，如 notepad.exe"))
                            .child(self.field("class", "窗口类（可选）"))
                            .child(self.field("title", "窗口标题（可选）")),
                    )
                    .child(muted(
                        "至少填写一个目标条件；多个条件同时填写时需全部匹配。",
                    )),
            );
        }
        header
    }

    fn point_sequence(&self, cx: &Context<Self>) -> impl IntoElement {
        let points = &self
            .document
            .as_ref()
            .expect("document workspace")
            .route()
            .points;
        let mut sequence = column()
            .id("points")
            .accessibility_id("points")
            .role(gpui_kit::Role::Group)
            .aria_label("点位列表")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.point_scroll)
            .gap(px(2.))
            .px_2()
            .on_drop(cx.listener(
                |view, payload: &super::point_interaction::PointDragPayload, window, cx| {
                    view.finish_point_drag(payload, window, cx);
                },
            ));
        let number_width = px(28. + points.len().to_string().len().saturating_sub(3) as f32 * 8.);
        for (i, point) in points.iter().enumerate() {
            let selected = self.selected == Some(i);
            let name = if selected {
                self.text("point_name", cx)
            } else {
                point.name.clone()
            };
            let detail = format!(
                "第 {} 点 {}，{} 个动作",
                i + 1,
                name,
                point.operations.len()
            );
            let tooltip = detail.clone();
            let handle = self.point_drag_handle(i, &name, cx);
            let mut point_row = row()
                .id(format!("point-row-{i}"))
                .accessibility_id(format!("point-row-{i}"))
                .role(gpui_kit::Role::Group)
                .aria_label(format!("点位 {} 排序与选择", i + 1))
                .relative()
                .w_full()
                .h(px(36.))
                .flex_shrink_0()
                .gap_0()
                .child(handle)
                .child(
                    self.button(("point", i), "", Action::Select(i), false, cx)
                        .accessibility_id(format!("point-{i}"))
                        .accessibility_label(detail)
                        .tooltip(tooltip)
                        .custom(
                            ButtonCustomVariant::new(cx)
                                .color(color(SURFACE))
                                .foreground(color(TEXT))
                                .hover(color(CANVAS))
                                .active(color(LIST_SELECTED)),
                        )
                        .selected(selected)
                        .flex_1()
                        .min_w_0()
                        .h(px(36.))
                        .flex_shrink_0()
                        .border_l_2()
                        .border_color(color(if selected { EMPHASIS } else { SURFACE }))
                        .px_2()
                        .py_1()
                        .child(
                            row()
                                .w_full()
                                .gap_2()
                                .line_height(px(20.))
                                .child(
                                    div()
                                        .w(number_width)
                                        .flex_shrink_0()
                                        .text_right()
                                        .text_color(color(if selected { EMPHASIS } else { MUTED }))
                                        .font_family("Bahnschrift")
                                        .text_size(px(13.))
                                        .child((i + 1).to_string()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .child(name),
                                )
                                .child(
                                    list_detail(
                                        format!("{} 动作", point.operations.len()),
                                        selected,
                                    )
                                    .flex_shrink_0()
                                    .whitespace_nowrap(),
                                ),
                        ),
                );
            if let Some(indicator) = self.point_drop_indicator(i) {
                point_row = point_row.child(
                    indicator
                        .top_0()
                        .id("point-drop-indicator")
                        .accessibility_id("point-drop-indicator")
                        .role(gpui_kit::Role::Status)
                        .aria_label(format!("插入到点位 {} 前", i + 1)),
                );
            }
            if i + 1 == points.len()
                && let Some(indicator) = self.point_drop_indicator(i + 1)
            {
                point_row = point_row.child(
                    indicator
                        .bottom_0()
                        .id("point-drop-indicator")
                        .accessibility_id("point-drop-indicator")
                        .role(gpui_kit::Role::Status)
                        .aria_label("插入到点位列表末尾"),
                );
            }
            sequence = sequence.child(point_row);
        }
        if points.is_empty() {
            sequence = sequence.child(empty("还没有点位", "新增点位开始编排，或使用取点工具。"));
        }
        let index = self.selected;
        column()
            .size_full()
            .bg(color(SURFACE))
            .border_r_1()
            .border_color(color(BORDER))
            .child(
                row()
                    .flex_shrink_0()
                    .gap_1()
                    .px_3()
                    .py_2()
                    .child(heading("点位序列").flex_shrink_0())
                    .child(muted(format!("{}", points.len())).flex_1())
                    .child(
                        self.button("add-point", "新增点位", Action::AddPoint, false, cx)
                            .secondary()
                            .small()
                            .h(px(28.)),
                    ),
            )
            .child(sequence)
            .child(
                row()
                    .flex_wrap()
                    .gap_1()
                    .flex_shrink_0()
                    .px_2()
                    .py_2()
                    .border_t_1()
                    .border_color(color(BORDER))
                    .child(
                        self.button(
                            "up",
                            "上移",
                            Action::Move(-1),
                            index.is_none_or(|i| i == 0),
                            cx,
                        )
                        .ghost()
                        .small()
                        .h(px(28.)),
                    )
                    .child(
                        self.button(
                            "down",
                            "下移",
                            Action::Move(1),
                            index.is_none_or(|i| i + 1 >= points.len()),
                            cx,
                        )
                        .ghost()
                        .small()
                        .h(px(28.)),
                    )
                    .child(
                        self.button("copy-point", "复制", Action::CopyPoint, index.is_none(), cx)
                            .accessibility_id("copy-point")
                            .ghost()
                            .small()
                            .h(px(28.)),
                    )
                    .child(
                        self.button(
                            "remove-point",
                            "删除",
                            Action::RemovePoint,
                            index.is_none(),
                            cx,
                        )
                        .ghost()
                        .small()
                        .h(px(28.))
                        .text_color(color(DANGER)),
                    ),
            )
    }

    fn operation_panel(
        &self,
        index: usize,
        operation: &OperationFields,
        cx: &Context<Self>,
    ) -> Div {
        let editing_group = !self.steps.at_point_root();
        let name = operation.name.read(cx).value().to_string();
        let title = if name.trim().is_empty() {
            self.step_title(&operation.descriptor)
        } else {
            name
        };
        let tooltip = format!(
            "动作 {}：{}（{}）",
            index + 1,
            title,
            op_name(operation.kind)
        );
        let mut panel = if self.definition_steps_open() {
            catalog::catalog_card().flex_col().min_w_0().px_4().py_3()
        } else {
            column()
                .flex_shrink_0()
                .py_3()
                .border_b_1()
                .border_color(color(BORDER))
        }
        .relative()
        .gap_3()
        .child(
            row()
                .flex_wrap()
                .gap_2()
                .child(
                    row()
                        .flex_1()
                        .min_w(px(150.))
                        .gap_2()
                        .child(self.operation_drag_handle(index, operation, cx))
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_family("Bahnschrift")
                                .text_color(color(EMPHASIS))
                                .child(format!("{:02}", index + 1)),
                        )
                        .child(
                            column()
                                .flex_1()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .id(format!("operation-summary-{index}"))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .tooltip(move |w, cx| {
                                            gpui_kit::component::tooltip::Tooltip::new(
                                                tooltip.clone(),
                                            )
                                            .build(w, cx)
                                        })
                                        .child(title),
                                )
                                .child(muted(self.step_status(&operation.descriptor))),
                        ),
                )
                .child(
                    row()
                        .gap_1()
                        .flex_wrap()
                        .children(self.pack_selection_button(index, cx))
                        .children((!editing_group).then(|| {
                            self.button(
                                ("step-enable", index),
                                if operation.descriptor.enabled() {
                                    "禁用"
                                } else {
                                    "启用"
                                },
                                Action::Step(StepAction::Toggle(index)),
                                false,
                                cx,
                            )
                            .small()
                            .ghost()
                            .accessibility_label(format!("切换动作 {} 启用状态", index + 1))
                        }))
                        .children((!editing_group).then(|| {
                            self.button(
                                ("step-copy", index),
                                "复制",
                                Action::Step(StepAction::Copy(index)),
                                false,
                                cx,
                            )
                            .small()
                            .ghost()
                            .accessibility_label(format!("复制动作 {}", index + 1))
                        }))
                        .child(
                            div()
                                .id(format!("operation-expansion-{index}"))
                                .role(gpui_kit::Role::Group)
                                .aria_label(format!("动作 {} 参数", index + 1))
                                .aria_expanded(operation.expanded)
                                .child(
                                    self.button(
                                        ("op-toggle", index),
                                        if operation.expanded {
                                            "收起"
                                        } else {
                                            "展开"
                                        },
                                        Action::ToggleOp(index),
                                        false,
                                        cx,
                                    )
                                    .accessibility_id(format!("operation-toggle-{index}"))
                                    .accessibility_label(format!(
                                        "{}动作 {}",
                                        if operation.expanded {
                                            "收起"
                                        } else {
                                            "展开"
                                        },
                                        index + 1
                                    ))
                                    .track_focus(&operation.toggle_focus)
                                    .ghost()
                                    .small(),
                                ),
                        )
                        .child(self.operation_add_menu(
                            format!("operation-insert-{index}"),
                            "在下方添加 ▾",
                            Some(index + 1),
                            cx,
                        ))
                        .children((!editing_group).then(|| {
                            self.button(
                                ("op-delete", index),
                                "删除",
                                Action::RemoveOp(index),
                                false,
                                cx,
                            )
                            .ghost()
                            .small()
                            .text_color(color(DANGER))
                            .accessibility_label(format!("删除动作 {}", index + 1))
                        }))
                        .children(
                            editing_group.then(|| self.group_step_menu(index, operation, cx)),
                        ),
                ),
        );
        if operation.expanded {
            let mut details = column().gap_3();
            if editing_group {
                details = details
                    .p_3()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color(BORDER))
                    .bg(color(CANVAS));
            }
            details = details.child(
                column().gap_1().child(muted("动作名称（可选）")).child(
                    Input::new(&operation.name)
                        .accessibility_id(format!("operation-{index}-name"))
                        .aria_label(format!("动作 {} 名称", index + 1))
                        .disabled(self.controls_busy() || self.confirmation.is_some())
                        .w_full(),
                ),
            );
            let mut fields = row().items_start().flex_wrap().gap_3();
            if matches!(operation.kind, OpKind::Group | OpKind::GroupRef) {
                details = details.child(self.group_detail(index, &operation.descriptor, cx));
                for param in self.group_parameters(&operation.descriptor) {
                    let input = operation
                        .fields
                        .iter()
                        .find(|(k, _)| k == &param.id)
                        .map(|(_, v)| v);
                    fields = fields.child(self.step_value_control(
                        Some(index),
                        Some(param.kind),
                        &param.id,
                        &param.name,
                        input,
                        Some(param.value.clone()),
                        cx,
                    ));
                }
            } else {
                for (key, input) in &operation.fields {
                    fields = fields.child(self.step_value_control(
                        Some(index),
                        self.step_field_kind(&operation.descriptor, key),
                        key,
                        parameter_name(key),
                        Some(input),
                        None,
                        cx,
                    ));
                }
            }
            details = details.child(fields);
            if operation.kind == OpKind::DragNative {
                details = details
                    .child(muted("速度为整数：0 瞬移，数值越大越慢；非毫秒时长。"))
                    .child(muted(
                        "预拖动默认 16 物理像素、速度 10、移动后等待 80 ms；距离为 0 恢复直接拖动。",
                    ))
                    .child(muted(
                        "预拖动沿起终点方向先移动一小段，全程按住左键；无法检测游戏实际拖动阈值。",
                    ))
                    .child(muted("急停会在本次原生移动返回后停止后续动作。"));
            }
            panel = panel.child(details);
        }
        if let Some(indicator) = self.operation_drop_indicator(index) {
            panel = panel.child(
                indicator
                    .top_0()
                    .id("operation-drop-indicator")
                    .accessibility_id("operation-drop-indicator")
                    .role(gpui_kit::Role::Status)
                    .aria_label(format!("插入到动作 {} 前", index + 1)),
            );
        }
        if index + 1 == self.operation_fields.len()
            && let Some(indicator) = self.operation_drop_indicator(index + 1)
        {
            panel = panel.child(
                indicator
                    .bottom_0()
                    .id("operation-drop-indicator")
                    .accessibility_id("operation-drop-indicator")
                    .role(gpui_kit::Role::Status)
                    .aria_label("插入到动作列表末尾"),
            );
        }
        panel
    }

    pub(super) fn definition_steps_panel(&self, cx: &Context<Self>) -> Div {
        self.point_inspector(cx)
    }
    fn point_inspector(&self, cx: &Context<Self>) -> Div {
        if self.selected.is_none() && self.steps.definition.is_none() {
            return column().size_full().bg(color(SURFACE)).child(empty(
                "选择一个点位",
                "在左侧新增或选择点位，在这里编辑名称、备注与动作。",
            ));
        }
        let index = self.selected.unwrap_or(0);
        let editing_group = !self.steps.at_point_root();
        let library_steps = self.definition_steps_open();
        let point_name = self.text("point_name", cx);
        let title = if let Some(group) = self.context_groups().last() {
            self.step_title(group)
        } else if let Some(group) = &self.steps.definition {
            group.name.clone()
        } else if point_name.trim().is_empty() {
            format!("第 {} 点", index + 1)
        } else {
            point_name
        };
        let title_tooltip = title.clone();
        let any_expanded = self.operation_fields.iter().any(|op| op.expanded);
        let action_count = self.operation_fields.len();
        let title_label = div().flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD);
        let title_label = if library_steps {
            title_label.text_size(px(20.)).line_height(px(26.))
        } else if editing_group {
            title_label.text_size(px(18.)).line_height(px(24.))
        } else {
            title_label
        };
        let title_label = title_label
            .id("point-context-name")
            .overflow_hidden()
            .text_ellipsis()
            .whitespace_nowrap()
            .tooltip(move |w, cx| {
                gpui_kit::component::tooltip::Tooltip::new(title_tooltip.clone()).build(w, cx)
            });
        let title = if library_steps {
            column()
                .gap_1()
                .child(
                    title_label
                        .role(gpui_kit::Role::Heading)
                        .aria_label(title.clone())
                        .child(title),
                )
                .child(muted(format!("{action_count} 个步骤")))
        } else {
            let title = row()
                .flex_1()
                .min_w(px(110.))
                .gap_2()
                .child(title_label.child(title));
            if editing_group {
                title.child(
                    row()
                        .gap_1()
                        .flex_shrink_0()
                        .child(muted(action_count.to_string()).font_family("Bahnschrift"))
                        .child(muted("个动作")),
                )
            } else {
                title.child(muted(format!("{action_count} 个动作")).flex_shrink_0())
            }
        };
        let (group_title, point_title) = if editing_group {
            (Some(title), None)
        } else {
            (None, Some(title))
        };
        let actions = row()
            .gap_2()
            .flex_wrap()
            .children(point_title)
            .children((!editing_group).then(|| {
                div()
                    .id("point-info-expansion")
                    .role(gpui_kit::Role::Group)
                    .aria_label("点位基础信息")
                    .aria_expanded(self.point_info_open)
                    .child(
                        self.button(
                            "point-info-toggle",
                            "点位信息",
                            Action::TogglePointInfo,
                            false,
                            cx,
                        )
                        .accessibility_id("point-info-toggle")
                        .track_focus(&self.point_info_focus)
                        .toggled(self.point_info_open)
                        .small()
                        .h(px(28.))
                        .ghost(),
                    )
            }))
            .child(
                self.button(
                    "operation-toggle-all",
                    if any_expanded {
                        "全部收起"
                    } else {
                        "全部展开"
                    },
                    Action::ToggleAllOps,
                    self.operation_fields.is_empty(),
                    cx,
                )
                .accessibility_id("operation-toggle-all")
                .track_focus(&self.all_ops_focus)
                .small()
                .h(px(28.))
                .ghost(),
            )
            .child(self.operation_add_menu("operation-add-menu".to_owned(), "添加动作 ▾", None, cx))
            .child(
                self.button(
                    "pack-steps",
                    "打包为组",
                    Action::Step(StepAction::PackStart),
                    self.operation_fields.is_empty(),
                    cx,
                )
                .small()
                .ghost(),
            )
            .children(self.definition_save_button(cx));
        let toolbar = column().flex_shrink_0();
        let toolbar = if library_steps {
            toolbar.px_5().py_3()
        } else if editing_group {
            toolbar.gap_2().px_4().py_2()
        } else {
            toolbar.gap(px(3.)).px_4().py_1()
        };
        let toolbar = match group_title {
            Some(title) if library_steps => {
                toolbar.child(self.step_context_toolbar(title, Some(actions), cx))
            }
            Some(title) => toolbar
                .child(self.step_context_toolbar(title, None, cx))
                .child(actions),
            None => toolbar.child(actions),
        };
        let toolbar = if library_steps {
            toolbar
        } else {
            toolbar.border_b_1().border_color(color(BORDER))
        };
        let list_body = column().pb_4();
        let mut list = if library_steps {
            list_body.px_5().pt_3().gap_2()
        } else {
            list_body.px_4()
        }
        .id("operation-list")
        .accessibility_id("operation-list")
        .role(gpui_kit::Role::Group)
        .aria_label("动作编排列表")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&self.operation_scroll)
        .on_drop(cx.listener(
            |view, payload: &super::interaction::OperationDragPayload, window, cx| {
                view.finish_operation_drag(payload, window, cx);
            },
        ));
        if self.point_info_open && self.steps.at_point_root() {
            list = list.child(
                column()
                    .gap_3()
                    .py_3()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(color(BORDER))
                    .child(self.field("point_name", "点位名称"))
                    .child(self.field("point_note", "点位备注")),
            );
        }
        if self.operation_fields.is_empty() {
            list = list.child(if editing_group {
                let state = empty("动作组还没有步骤", "使用上方的「添加动作」添加第一步。");
                if library_steps {
                    catalog::catalog_card().child(state.p_4())
                } else {
                    state
                }
            } else {
                empty(
                    "暂无动作",
                    "添加第一个动作开始编排；拖动手柄可调整顺序，时间单位为毫秒。",
                )
            });
        }
        for (i, op) in self.operation_fields.iter().enumerate() {
            list = list.child(
                column()
                    .id(format!("operation-panel-{i}"))
                    .accessibility_id(format!("operation-panel-{i}"))
                    .role(gpui_kit::Role::Group)
                    .aria_label(format!("动作 {}", i + 1))
                    .flex_shrink_0()
                    .child(self.operation_panel(i, op, cx)),
            );
        }
        let toolbar_shell = div()
            .id("operation-toolbar")
            .accessibility_id("operation-toolbar")
            .role(gpui_kit::Role::Group)
            .aria_label("动作编排工具栏")
            .flex_shrink_0();
        let toolbar_shell = if library_steps {
            toolbar_shell
                .bg(color(SURFACE))
                .border_b_1()
                .border_color(color(BORDER))
        } else {
            toolbar_shell
        };
        column()
            .relative()
            .size_full()
            .min_h_0()
            .bg(color(if library_steps { CANVAS } else { SURFACE }))
            .child(
                toolbar_shell
                    .child(toolbar)
                    .children(self.step_auxiliary_panel(cx)),
            )
            .child(list)
            .children(self.operation_move_dialog(cx))
    }

    fn document_workspace(&self, cx: &Context<Self>) -> Div {
        let source_mode = self
            .document
            .as_ref()
            .is_some_and(|d| d.mode() == EditMode::Source);
        let body = if source_mode {
            div()
                .size_full()
                .p_4()
                .child(
                    Editor::new(&self.source)
                        .aria_label("路线 YAML 源码")
                        .disabled(self.controls_busy() || self.confirmation.is_some())
                        .size_full(),
                )
                .into_any_element()
        } else {
            h_resizable("point-panels")
                .child(
                    resizable_panel()
                        .size(px(250.))
                        .size_range(px(210.)..px(400.))
                        .child(self.point_sequence(cx)),
                )
                .child(resizable_panel().child(self.point_inspector(cx)))
                .into_any_element()
        };
        column()
            .size_full()
            .child(self.workspace_header(source_mode, cx))
            .child(div().flex_1().min_h_0().min_w_0().child(body))
    }

    fn welcome(&self, cx: &Context<Self>) -> Div {
        column().size_full().justify_center().px_5().bg(color(SURFACE))
            .child(column().max_w(px(520.)).gap_4().mx_auto()
                .child(gpui_kit::component::Icon::default().data(&format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64"><path d="M14 47V22a8 8 0 0 1 8-8h20a8 8 0 0 1 8 8v20" fill="none" stroke="#{EMPHASIS:06X}" stroke-width="3"/><circle cx="14" cy="47" r="6" fill="#{PRIMARY:06X}" stroke="#{EMPHASIS:06X}" stroke-width="2"/><circle cx="32" cy="14" r="5" fill="#{SELECTED:06X}" stroke="#{EMPHASIS:06X}" stroke-width="3"/><circle cx="50" cy="47" r="6" fill="#{SURFACE:06X}" stroke="#{EMPHASIS:06X}" stroke-width="3"/></svg>"##).into_bytes()).size(px(64.)))
                .child(div().text_size(px(28.)).font_weight(FontWeight::SEMIBOLD).child("把操作编排成路线"))
                .child(div().text_size(px(15.)).text_color(color(MUTED)).line_height(px(26.)).child("选择一条路线继续编辑，或从取点开始。点位决定操作位置，动作决定每一步做什么。"))
                .child(row().flex_wrap()
                    .child(self.button("welcome-new", "新建路线", Action::ToggleNew, false, cx).primary().border_1().border_color(color(EMPHASIS)))
                    .child(self.button("welcome-picker", "打开取点工具", Action::Picker, false, cx)))
                .child(muted("支持点击、按键、按住、滚轮、拖动和等待。")))
    }

    fn service_header(&self, cx: &Context<Self>) -> impl IntoElement {
        let state = if self.daemon_error.is_some() {
            "状态未知"
        } else if self.daemon.busy {
            "执行中"
        } else if self.daemon.running {
            "已就绪"
        } else {
            "未启动"
        };
        let mut header = column()
            .id("service-header")
            .accessibility_id("service-header")
            .role(gpui_kit::Role::Group)
            .aria_label("执行服务与工具")
            .flex_shrink_0()
            .border_b_1()
            .border_color(color(BORDER))
            .bg(color(CANVAS))
            .child(
                row()
                    .flex_wrap()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .child(
                        self.button("library-toggle", "路线库", Action::ToggleLibrary, false, cx)
                            .ghost()
                            .small()
                            .h(px(28.)),
                    )
                    .child(
                        self.button(
                            "action-catalog",
                            "动作组与变量",
                            Action::Catalog(CatalogAction::Open(catalog::Section::Groups)),
                            false,
                            cx,
                        )
                        .accessibility_id("action-catalog")
                        .track_focus(&self.catalog.launch_focus)
                        .small()
                        .h(px(28.)),
                    )
                    .child(div().flex_1())
                    .child(
                        row()
                            .gap_2()
                            .child(div().size(px(7.)).rounded_full().bg(color(
                                if self.daemon_error.is_some() {
                                    DANGER
                                } else if self.daemon.running {
                                    EMPHASIS
                                } else {
                                    MUTED
                                },
                            )))
                            .child(muted(format!("执行服务{state}"))),
                    )
                    .child(
                        self.button(
                            "service-toggle",
                            "服务控制",
                            Action::ToggleService,
                            false,
                            cx,
                        )
                        .ghost()
                        .small()
                        .h(px(28.))
                        .selected(self.service_open),
                    )
                    .child(
                        self.button(
                            "global-settings",
                            "全局设置",
                            Action::ToggleSettings,
                            false,
                            cx,
                        )
                        .accessibility_id("global-settings")
                        .track_focus(&self.settings_focus)
                        .ghost()
                        .small()
                        .h(px(28.)),
                    )
                    .child(
                        self.button("picker", "取点工具", Action::Picker, false, cx)
                            .small()
                            .h(px(28.)),
                    ),
            );
        if self.service_open {
            let details = if let Some(error) = &self.daemon_error {
                format!("状态未知：{error}")
            } else {
                format!(
                    "服务进程 PID {}，已注册 {} 个热键。",
                    self.daemon.pid, self.daemon.hotkeys
                )
            };
            header = header.child(
                column()
                    .gap_2()
                    .px_4()
                    .pb_3()
                    .child(
                        row()
                            .flex_wrap()
                            .child(
                                self.button(
                                    "start",
                                    "启动服务",
                                    Action::Start,
                                    self.daemon.running,
                                    cx,
                                )
                                .secondary()
                                .small(),
                            )
                            .child(
                                self.button(
                                    "stop",
                                    "停止服务",
                                    Action::Stop,
                                    !self.daemon.running,
                                    cx,
                                )
                                .small(),
                            )
                            .child(
                                self.button(
                                    "reload",
                                    "重载路线",
                                    Action::Reload,
                                    !self.daemon.running || self.daemon.busy,
                                    cx,
                                )
                                .ghost()
                                .small(),
                            )
                            .child(
                                self.button(
                                    "auto",
                                    format!(
                                        "随管理器启动：{}",
                                        if self
                                            .config
                                            .as_ref()
                                            .is_some_and(|c| c.value.auto_start_daemon)
                                        {
                                            "开"
                                        } else {
                                            "关"
                                        }
                                    ),
                                    Action::AutoStart,
                                    self.config.is_none() || self.daemon.busy,
                                    cx,
                                )
                                .ghost()
                                .small(),
                            ),
                    )
                    .child(muted(details))
                    .child(muted("所有路线通过执行服务回放。")),
            );
        }
        header
    }

    fn settings_page(&self, cx: &Context<Self>) -> impl IntoElement {
        let unavailable = self.config.is_none() || self.daemon.busy || self.daemon_error.is_some();
        let mut shortcuts = column()
            .gap_3()
            .p_4()
            .rounded(px(8.))
            .border_1()
            .border_color(color(BORDER))
            .bg(color(SURFACE))
            .child(heading("全局快捷键"));
        for action in GlobalHotkey::ALL {
            let id = action as usize;
            let key = self
                .config
                .as_ref()
                .map(|config| config.value.hotkeys.global(action))
                .unwrap_or_default();
            let assigned = !key.is_empty();
            let display = if assigned {
                hotkey_display(key)
            } else {
                "未设置".into()
            };
            shortcuts = shortcuts.child(
                row()
                    .id(("global-hotkey-row", id))
                    .role(gpui_kit::Role::Group)
                    .aria_label(format!("{}，{display}", action.label()))
                    .flex_wrap()
                    .justify_between()
                    .border_t_1()
                    .border_color(color(BORDER))
                    .pt_3()
                    .child(
                        column()
                            .min_w(px(140.))
                            .flex_1()
                            .child(action.label())
                            .child(muted(display)),
                    )
                    .child(
                        row()
                            .child(
                                self.button(
                                    ("record-global-hotkey", id),
                                    if assigned { "改绑" } else { "录制" },
                                    Action::SetGlobalHotkey(action),
                                    unavailable,
                                    cx,
                                )
                                .accessibility_id(format!("record-global-hotkey-{id}"))
                                .accessibility_label(format!(
                                    "{}{}",
                                    if assigned { "改绑" } else { "录制" },
                                    action.label()
                                ))
                                .track_focus(&self.global_hotkey_focus[id])
                                .small(),
                            )
                            .child(
                                self.button(
                                    ("clear-global-hotkey", id),
                                    "清除",
                                    Action::ClearGlobalHotkey(action),
                                    unavailable || !assigned,
                                    cx,
                                )
                                .accessibility_id(format!("clear-global-hotkey-{id}"))
                                .accessibility_label(format!("清除{}", action.label()))
                                .ghost()
                                .small(),
                            ),
                    ),
            );
        }
        div()
            .id("global-settings-page")
            .size_full()
            .overflow_y_scroll()
            .child(
                column()
                    .max_w(px(760.))
                    .mx_auto()
                    .p_4()
                    .gap_4()
                    .child(
                        row()
                            .child(
                                self.button(
                                    "settings-back",
                                    "返回",
                                    Action::ToggleSettings,
                                    false,
                                    cx,
                                )
                                .accessibility_id("settings-back")
                                .track_focus(&self.settings_focus)
                                .ghost()
                                .small(),
                            )
                            .child(heading("全局设置")),
                    )
                    .child(shortcuts)
                    .child(muted(
                        "点位快捷键调整最近一次通过路线快捷键触发单步的路线。",
                    )),
            )
    }

    fn step_point_text(point: &StepPoint) -> String {
        let name = point.name.trim();
        if name.is_empty() {
            format!("第 {} 点", point.index)
        } else {
            format!("第 {} 点 · {name}", point.index)
        }
    }

    fn execution_progress(&self) -> Option<impl IntoElement> {
        let doc = self.document.as_ref()?;
        let stem = doc.stem().ok();
        let binding = stem
            .as_deref()
            .and_then(|stem| self.config.as_ref()?.value.binding_for(stem));
        let cursor = stem
            .as_deref()
            .and_then(|stem| self.cursor.routes.get(stem));
        let disabled = if self.daemon_error.is_some() {
            Some("执行服务状态未知")
        } else if !self.daemon.running {
            Some("执行服务未启动")
        } else if !binding.is_some_and(|binding| binding.enabled) {
            Some("路线快捷键未启用")
        } else if self.cursor.paused {
            Some("快捷键已暂停")
        } else if cursor.is_none_or(|cursor| cursor.next.is_none()) {
            Some("暂无可执行点位")
        } else {
            None
        };
        let attempt = cursor.and_then(|cursor| cursor.attempt.as_ref());
        let next = cursor.and_then(|cursor| cursor.next.as_ref());
        let active = attempt.is_some_and(|attempt| attempt.phase == StepPhase::Running);
        let current = disabled.map(str::to_owned).unwrap_or_else(|| {
            attempt.map_or_else(
                || "尚未执行".into(),
                |attempt| {
                    let status = match attempt.phase {
                        StepPhase::Running => "正在执行",
                        StepPhase::Completed => "上次完成",
                        StepPhase::Incomplete => "上次未完成",
                    };
                    format!("{status} {}", Self::step_point_text(&attempt.point))
                },
            )
        });
        let upcoming = next.filter(|_| disabled.is_none()).map(|next| {
            let label = if active {
                "成功后执行"
            } else {
                "下次执行"
            };
            format!("{label} {}", Self::step_point_text(next))
        });
        let status_text = match &upcoming {
            Some(upcoming) => format!("{current}，{upcoming}"),
            None => current.clone(),
        };
        Some(
            row()
                .id("execution-progress")
                .accessibility_id("execution-progress")
                .role(gpui_kit::Role::Status)
                .aria_label(status_text)
                .flex_wrap()
                .px_3()
                .py_1()
                .bg(color(SURFACE))
                .child(Self::progress_item("current-step", current, false))
                .children(upcoming.map(|text| Self::progress_item("next-step", text, true))),
        )
    }

    fn progress_item(id: &'static str, text: String, emphasize: bool) -> impl IntoElement {
        let tooltip = text.clone();
        muted(text)
            .id(id)
            .min_w(px(165.))
            .flex_1()
            .pr_2()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .text_color(color(if emphasize { TEXT } else { MUTED }))
            .tooltip(move |w, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(w, cx)
            })
    }

    fn execution_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let has_doc = self.document.is_some();
        let stop_key = self
            .config
            .as_ref()
            .map(|c| c.value.hotkeys.stop_all.as_str())
            .filter(|key| !key.is_empty())
            .map(hotkey_display)
            .unwrap_or_else(|| "未设置".into());
        let disabled =
            !has_doc || !self.daemon.running || self.daemon.busy || self.daemon_error.is_some();
        let inputs_disabled = !has_doc
            || self.controls_busy()
            || self.confirmation.is_some()
            || self.capture.is_some();
        let binding = self
            .document
            .as_ref()
            .and_then(|doc| doc.stem().ok())
            .and_then(|stem| self.config.as_ref()?.value.binding_for(&stem));
        let hotkey_text = binding
            .map(|b| game_helper_core::config::hotkey_display(&b.hotkey))
            .unwrap_or_else(|| "未设置".into());
        row()
            .id("execution-bar")
            .accessibility_id("execution-bar")
            .role(gpui_kit::Role::Group)
            .aria_label("路线执行与热键绑定")
            .flex_shrink_0()
            .flex_wrap()
            .gap_2()
            .px_3()
            .py_1()
            .bg(color(SURFACE))
            .border_t_1()
            .border_color(color(BORDER))
            .child(
                row()
                    .flex_shrink_0()
                    .child(muted("起始点"))
                    .child(
                        div()
                            .id("start-field")
                            .accessibility_id("start-field")
                            .role(gpui_kit::Role::Group)
                            .aria_label("起始点输入区域")
                            .w(px(56.))
                            .child(Styled::h(
                                Input::new(&self.fields["start"])
                                    .accessibility_id("start")
                                    .aria_label("起始点")
                                    .small()
                                    .disabled(inputs_disabled),
                                px(32.),
                            )),
                    )
                    .child(
                        self.button(
                            "only",
                            "试跑选中点",
                            Action::RunPoint(self.selected.map(|i| i + 1).unwrap_or(0)),
                            disabled || self.selected.is_none(),
                            cx,
                        )
                        .small(),
                    ),
            )
            .child(
                row()
                    .flex_1()
                    .justify_end()
                    .min_w(px(290.))
                    .child(muted("路线热键"))
                    .child(
                        div()
                            .id("hotkey-current")
                            .accessibility_id("hotkey-current")
                            .role(gpui_kit::Role::Status)
                            .aria_label(format!("当前快捷键 {hotkey_text}"))
                            .max_w(px(120.))
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_size(px(12.))
                            .child(hotkey_text),
                    )
                    .child(
                        self.button(
                            "hotkey-set",
                            if binding.is_some() {
                                "修改快捷键"
                            } else {
                                "设置快捷键"
                            },
                            Action::SetHotkey,
                            !has_doc || self.daemon.busy || self.daemon_error.is_some(),
                            cx,
                        )
                        .accessibility_id("hotkey-set")
                        .track_focus(&self.hotkey_button_focus)
                        .small(),
                    )
                    .child(
                        self.button(
                            "hotkey-clear",
                            "清除",
                            Action::ClearHotkey,
                            binding.is_none() || self.daemon.busy || self.daemon_error.is_some(),
                            cx,
                        )
                        .accessibility_id("hotkey-clear")
                        .ghost()
                        .small(),
                    )
                    .child(
                        self.button(
                            "bind",
                            "保存起始点",
                            Action::Bind,
                            binding.is_none() || self.daemon.busy || self.daemon_error.is_some(),
                            cx,
                        )
                        .accessibility_id("bind")
                        .small(),
                    ),
            )
            .child(
                row()
                    .flex_shrink_0()
                    .pl_3()
                    .border_l_1()
                    .border_color(color(BORDER))
                    .child(muted("全局急停"))
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .rounded(px(4.))
                            .bg(color(ERROR_BG))
                            .text_color(color(DANGER))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(stop_key.to_owned()),
                    ),
            )
    }

    fn hotkey_dialog(&self, cx: &Context<Self>) -> impl IntoElement {
        let capture = self.capture.as_ref().expect("capture dialog");
        let title = format!("录制{}", capture.target.label());
        let current = capture
            .candidate
            .as_ref()
            .map(|key| game_helper_core::config::hotkey_display(key))
            .unwrap_or_else(|| {
                let mut modifiers = Vec::new();
                if capture.modifiers.control {
                    modifiers.push("Ctrl");
                }
                if capture.modifiers.alt {
                    modifiers.push("Alt");
                }
                if capture.modifiers.shift {
                    modifiers.push("Shift");
                }
                if capture.modifiers.platform {
                    modifiers.push("Win");
                }
                if modifiers.is_empty() {
                    "等待按键…".into()
                } else {
                    format!("{} + …", modifiers.join(" + "))
                }
            });
        let hint = if capture.saving {
            "正在保存快捷键…"
        } else if !capture.armed {
            "请先松开按键，再输入快捷键"
        } else if capture.candidate.is_some() {
            "已捕获，请松开按键"
        } else {
            "请按下一个按键，或 Ctrl / Alt / Shift / Win 与按键的组合"
        };
        div()
            .id("hotkey-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui_kit::rgba(SCRIM))
            .flex()
            .items_center()
            .justify_center()
            .p_5()
            .child(
                column()
                    .id("hotkey-dialog")
                    .accessibility_id("hotkey-dialog")
                    .role(gpui_kit::Role::Dialog)
                    .aria_label(title.clone())
                    .occlude()
                    .w_full()
                    .max_w(px(500.))
                    .gap_4()
                    .p_5()
                    .bg(color(SURFACE))
                    .border_1()
                    .border_color(color(BORDER))
                    .rounded(px(8.))
                    .child(heading(title))
                    .child(
                        div()
                            .id("hotkey-capture-value")
                            .accessibility_id("hotkey-capture-value")
                            .role(gpui_kit::Role::Status)
                            .aria_label(current.clone())
                            .text_size(px(24.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .px_4()
                            .py_3()
                            .rounded(px(6.))
                            .bg(color(CANVAS))
                            .child(current),
                    )
                    .child(muted(hint))
                    .child(muted("松开按键后自动保存。按 Esc 取消。"))
                    .children(capture.error.as_ref().map(|error| {
                        div()
                            .id("hotkey-capture-error")
                            .role(gpui_kit::Role::Alert)
                            .aria_label(error.clone())
                            .text_color(color(DANGER))
                            .text_size(px(12.))
                            .child(error.clone())
                    }))
                    .child(
                        row().justify_end().child(
                            Button::new("hotkey-capture-cancel")
                                .accessibility_id("hotkey-capture-cancel")
                                .label("取消")
                                .ghost()
                                .track_focus(&self.capture_focus)
                                .disabled(capture.saving)
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.cancel_hotkey_capture(window, cx)
                                })),
                        ),
                    ),
            )
    }

    fn confirmation_dialog(&self, cx: &Context<Self>) -> impl IntoElement {
        let confirm = self.confirmation.as_ref().expect("confirmation");
        let mut choices = row().flex_wrap().justify_end();
        for (i, (label, action)) in confirm.choices.iter().enumerate() {
            let action = action.clone();
            let mut button = Button::new(("confirm", i))
                .label(*label)
                .disabled(self.controls_busy())
                .on_click(cx.listener(move |v, _, w, cx| v.action(action.clone(), w, cx)));
            if matches!(*label, "取消" | "继续编辑") {
                button = button.ghost().track_focus(&self.confirmation_focus);
            } else if *label == "确认删除" {
                button = button.danger();
            } else if i == 0 {
                button = button.primary().border_1().border_color(color(EMPHASIS));
            }
            choices = choices.child(button);
        }
        div()
            .id("confirmation-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .bg(gpui_kit::rgba(SCRIM))
            .flex()
            .items_center()
            .justify_center()
            .p_5()
            .child(
                column()
                    .max_w(px(580.))
                    .w_full()
                    .gap_5()
                    .p_5()
                    .bg(color(SURFACE))
                    .border_1()
                    .border_color(color(BORDER))
                    .rounded(px(8.))
                    .id("confirmation-dialog")
                    .role(gpui_kit::Role::Dialog)
                    .aria_label("确认操作")
                    .occlude()
                    .child(heading("请确认此操作"))
                    .child(div().line_height(px(24.)).child(confirm.message.clone()))
                    .child(choices),
            )
    }

    pub(super) fn render_workspace(
        &self,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let show_library = self
            .library_open
            .unwrap_or(window.viewport_size().width >= px(1100.));
        let work = || {
            if self.document.is_some() {
                self.document_workspace(cx)
            } else {
                self.welcome(cx)
            }
        };
        let resource_editor =
            self.settings_open || self.catalog_open() || self.definition_steps_open();
        let body = if self.settings_open {
            self.settings_page(cx).into_any_element()
        } else if self.definition_steps_open() {
            self.definition_steps_panel(cx).into_any_element()
        } else if self.catalog_open() {
            self.catalog_panel(cx).into_any_element()
        } else if show_library {
            h_resizable("manager-panels")
                .child(
                    resizable_panel()
                        .size(px(246.))
                        .size_range(px(215.)..px(390.))
                        .child(self.route_library(cx)),
                )
                .child(resizable_panel().child(work()))
                .into_any_element()
        } else {
            work().into_any_element()
        };
        let status: SharedString = if self.controls_busy() {
            "正在处理…".into()
        } else {
            self.status.clone()
        };
        let status_tooltip = status.clone();
        let mut root = column()
            .relative()
            .size_full()
            .bg(color(CANVAS))
            .text_color(color(TEXT))
            .text_size(px(14.))
            .children((!resource_editor).then(|| self.service_header(cx)))
            .children(self.ui_persistence_warning(cx))
            .child(div().flex_1().min_h_0().min_w_0().child(body))
            .children((!resource_editor).then(|| self.execution_bar(cx)))
            .children(
                (!resource_editor)
                    .then(|| self.execution_progress())
                    .flatten(),
            )
            .child(
                row()
                    .id("manager-status")
                    .role(gpui_kit::Role::Status)
                    .accessibility_id("manager-status")
                    .aria_label(status.clone())
                    .flex_shrink_0()
                    .px_3()
                    .py_1()
                    .line_height(px(20.))
                    .text_size(px(12.))
                    .bg(color(if self.status_is_error {
                        ERROR_BG
                    } else {
                        CANVAS
                    }))
                    .text_color(color(if self.status_is_error { DANGER } else { MUTED }))
                    .child(
                        div()
                            .id("manager-status-message")
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .tooltip(move |w, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(status_tooltip.clone())
                                    .build(w, cx)
                            })
                            .child(status),
                    ),
            );
        if self.opening_route {
            root = root.child(
                div()
                    .id("route-loading-shield")
                    .role(gpui_kit::Role::Status)
                    .accessibility_id("route-loading-shield")
                    .aria_label("正在切换路线")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        muted("正在切换路线…")
                            .px_4()
                            .py_2()
                            .bg(color(SURFACE))
                            .border_1()
                            .border_color(color(BORDER))
                            .rounded(px(6.)),
                    ),
            );
        }
        if self.capture.is_some() {
            root = root.child(gpui_kit::deferred(self.hotkey_dialog(cx)).with_priority(3));
        }
        if self.confirmation.is_some() {
            root = root.child(gpui_kit::deferred(self.confirmation_dialog(cx)).with_priority(2));
        }
        root.id("manager-root")
            .on_drag_move(cx.listener(
                |view,
                 event: &gpui_kit::DragMoveEvent<super::catalog::CatalogDragPayload>,
                 window,
                 cx| {
                    view.move_catalog_drag(event, window, cx);
                },
            ))
            .on_drag_move(cx.listener(
                |view,
                 event: &gpui_kit::DragMoveEvent<super::point_interaction::PointDragPayload>,
                 window,
                 cx| {
                    view.move_point_drag(event, window, cx);
                },
            ))
            .on_drag_move(cx.listener(
                |view,
                 event: &gpui_kit::DragMoveEvent<super::interaction::OperationDragPayload>,
                 window,
                 cx| {
                    view.move_operation_drag(event, window, cx);
                },
            ))
            .on_mouse_up(
                gpui_kit::MouseButton::Left,
                cx.listener(|view, _, window, cx| {
                    view.operation_drag_released(window, cx);
                }),
            )
            .on_mouse_up_out(
                gpui_kit::MouseButton::Left,
                cx.listener(|view, _, window, cx| {
                    view.operation_drag_released(window, cx);
                }),
            )
            .capture_key_down(
                cx.listener(|view, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if view.capture.is_some() {
                        view.capture_key_down(event, window, cx);
                        return;
                    }
                    if event.keystroke.key == "escape" {
                        if view.has_list_drag() {
                            view.cancel_list_drag(cx);
                            cx.stop_active_drag(window);
                            cx.stop_propagation();
                        } else if view.move_target.is_some() {
                            view.cancel_operation_move(window, cx);
                            cx.stop_propagation();
                        }
                    }
                }),
            )
            .on_key_down(cx.listener(|v, event: &gpui_kit::KeyDownEvent, w, cx| {
                if v.opening_route {
                    cx.stop_propagation();
                    return;
                }
                if v.confirmation.is_some() && event.keystroke.key == "escape" {
                    v.action(Action::Cancel, w, cx);
                    cx.stop_propagation();
                }
            }))
    }
}
