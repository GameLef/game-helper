//! 全局变量、路线变量以及共享动作组的定义编辑器。
use super::*;
use crate::workspace_theme::*;
use game_helper_core::route::{ActionGroup, RouteReference, Variable, VariableKind, new_id};
use gpui_kit::component::{
    IndexPath, Selectable, Sizable, button::ButtonVariants, input::Input, select::Select,
    tooltip::Tooltip,
};
use gpui_kit::{
    Div, FontWeight, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use serde_json::{Value, json};

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Section {
    Global,
    Route,
    Groups,
    Parameters(String),
}

#[derive(Clone)]
pub(super) enum CatalogAction {
    Open(Section),
    Back,
    Edit(Option<String>),
    Kind(VariableKind),
    Save,
    Toggle(String),
    Copy(String),
    Steps(String),
    Delete {
        section: Section,
        id: String,
        confirmed: bool,
    },
}

pub(super) struct Catalog {
    section: Option<Section>,
    editing: bool,
    id: Option<String>,
    name: Entity<InputState>,
    value: Entity<InputState>,
    choice: Option<Entity<SelectState<Vec<ParameterChoice>>>>,
    kind: VariableKind,
    list_scroll: ScrollHandle,
    parameter_scroll: ScrollHandle,
    form_scroll: ScrollHandle,
    back_focus: FocusHandle,
    add_focus: FocusHandle,
    pub(super) launch_focus: FocusHandle,
}

const KINDS: [(VariableKind, &str); 7] = [
    (VariableKind::Position, "坐标"),
    (VariableKind::Duration, "毫秒"),
    (VariableKind::Integer, "整数"),
    (VariableKind::Number, "数值"),
    (VariableKind::Key, "按键"),
    (VariableKind::Button, "鼠标按钮"),
    (VariableKind::Bool, "布尔值"),
];

fn kind_name(kind: VariableKind) -> &'static str {
    KINDS.iter().find(|(k, _)| *k == kind).unwrap().1
}

fn literal(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}

fn variable_choices(kind: VariableKind) -> Option<Vec<ParameterChoice>> {
    match kind {
        VariableKind::Button => parameter_choices("button"),
        VariableKind::Bool => Some(vec![
            ParameterChoice {
                label: "否".into(),
                value: json!(false),
            },
            ParameterChoice {
                label: "是".into(),
                value: json!(true),
            },
        ]),
        _ => None,
    }
}

fn display_variable_value(variable: &Variable) -> String {
    variable_choices(variable.kind)
        .and_then(|choices| {
            choices
                .into_iter()
                .find(|choice| choice.value == variable.value)
        })
        .map_or_else(
            || literal(&variable.value),
            |choice| choice.label.to_string(),
        )
}

impl Catalog {
    pub(super) fn new(w: &mut Window, cx: &mut Context<Manager>) -> Self {
        Self {
            section: None,
            editing: false,
            id: None,
            kind: VariableKind::Position,
            name: cx.new(|cx| InputState::new(w, cx).placeholder("名称")),
            value: cx.new(|cx| InputState::new(w, cx).placeholder("预设值")),
            choice: None,
            list_scroll: ScrollHandle::new(),
            parameter_scroll: ScrollHandle::new(),
            form_scroll: ScrollHandle::new(),
            back_focus: cx.focus_handle(),
            add_focus: cx.focus_handle(),
            launch_focus: cx.focus_handle(),
        }
    }

    fn set_value(
        &mut self,
        kind: VariableKind,
        value: Value,
        w: &mut Window,
        cx: &mut Context<Manager>,
    ) {
        self.kind = kind;
        self.choice = variable_choices(kind).map(|choices| {
            let selected = choices.iter().position(|choice| choice.value == value);
            cx.new(|cx| SelectState::new(choices, selected.map(IndexPath::new), w, cx))
        });
        if self.choice.is_none() {
            self.value
                .update(cx, |s, cx| s.set_value(literal(&value), w, cx));
        }
    }

    fn finish_edit(&mut self) {
        self.editing = false;
        self.id = None;
        self.choice = None;
    }

    pub(super) fn close(&mut self) {
        self.section = None;
        self.finish_edit();
    }
}

impl Manager {
    fn library_for_document(&self, doc: Option<&RouteDocument>) -> Result<SharedLibraryFile> {
        let mut file = SharedLibraryFile::open(&self.paths)?;
        if let Some(doc) = doc.filter(|d| d.pending_import()) {
            file.value = doc.library_for_edit(&self.paths)?;
        }
        Ok(file)
    }

    pub(super) fn refresh_library(&mut self, doc: Option<&RouteDocument>) {
        match self.library_for_document(doc) {
            Ok(file) => self.library = file,
            Err(e) => self.error(e),
        }
    }

    pub(super) fn publish_library(
        &mut self,
        candidate: SharedLibrary,
        window: &mut Window,
        cx: &mut Context<Self>,
        published: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) -> Result<()> + 'static,
    ) -> Result<()> {
        ensure!(
            !self
                .document
                .as_ref()
                .is_some_and(RouteDocument::pending_import),
            "请先保存导入的路线，再修改共享库"
        );
        let mut file = self.library.clone();
        file.value = candidate;
        let paths = self.paths.clone();
        self.worker(
            window,
            cx,
            move || {
                file.save(&paths)?;
                Ok(file)
            },
            move |view, result, window, cx| match result {
                Ok(file) => {
                    view.library = file;
                    view.status = "共享库和关联路线的执行缓存已保存".into();
                    if let Err(error) = published(view, window, cx) {
                        view.error(error);
                    }
                }
                Err(error) => view.error(error),
            },
        );
        Ok(())
    }

    fn save_catalog(
        &mut self,
        candidate: SharedLibrary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.publish_library(candidate, window, cx, |view, window, cx| {
            if view.catalog.editing {
                view.finish_catalog_edit(window, cx);
            }
            Ok(())
        })
    }

    fn finish_catalog_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.catalog.finish_edit();
        self.catalog.add_focus.focus(window, cx);
    }

    pub(super) fn focus_catalog_back(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.catalog.back_focus.focus(window, cx);
    }

    fn catalog_group(&self, id: &str) -> Result<&ActionGroup> {
        self.library
            .value
            .groups
            .iter()
            .find(|g| g.id == id)
            .context("动作组已不存在")
    }

    fn catalog_variables(&self, section: &Section) -> Result<&[Variable]> {
        match section {
            Section::Global => Ok(&self.library.value.variables),
            Section::Route => Ok(&self
                .document
                .as_ref()
                .context("请选择路线")?
                .route()
                .variables),
            Section::Parameters(id) => Ok(&self.catalog_group(id)?.parameters),
            Section::Groups => anyhow::bail!("请选择变量范围"),
        }
    }

    fn catalog_variable(&self, section: &Section, id: &str) -> Result<&Variable> {
        self.catalog_variables(section)?
            .iter()
            .find(|v| v.id == id)
            .context("变量或组参数已不存在")
    }

    fn delete_catalog_item(
        &mut self,
        section: Section,
        id: String,
        confirmed: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(
            self.catalog.section.as_ref() == Some(&section),
            "请返回对应列表后重试"
        );
        if confirmed {
            self.focus_catalog_back(w, cx);
        }
        let (kind, detail, reference) = match &section {
            Section::Groups => (
                "动作组",
                "组内步骤和参数将一并删除。",
                RouteReference::SharedGroup(&id),
            ),
            Section::Global => ("全局变量", "", RouteReference::GlobalVariable(&id)),
            Section::Route => (
                "路线变量",
                "删除将在保存路线后生效。",
                RouteReference::RouteVariable(&id),
            ),
            Section::Parameters(group) => (
                "组参数",
                "",
                RouteReference::SharedGroupArgument {
                    group,
                    parameter: &id,
                },
            ),
        };
        let name = if section == Section::Groups {
            self.catalog_group(&id)?.name.clone()
        } else {
            self.catalog_variable(&section, &id)?.name.clone()
        };
        if !confirmed {
            self.confirmation = Some(Confirmation {
                message: format!("删除{kind}「{name}」？{detail}若该条目仍被引用，请先解除引用。")
                    .into(),
                choices: vec![
                    (
                        "确认删除",
                        Action::Catalog(CatalogAction::Delete {
                            section,
                            id,
                            confirmed: true,
                        }),
                    ),
                    ("取消", Action::Cancel),
                ],
            });
            return Ok(());
        }

        if let Some(doc) = self
            .document
            .as_ref()
            .filter(|doc| doc.dirty() || section == Section::Route)
        {
            // Form drafts may not have a target yet. Inspect their model without compiling.
            let source_route;
            let route = if doc.mode() == EditMode::Source {
                source_route = game_helper_core::route::Route::parse_local(doc.source())
                    .context("无法检查当前 YAML 草稿中的引用，请先修复或放弃修改")?;
                &source_route
            } else {
                doc.route()
            };
            if let Some(point) = route.first_reference(reference) {
                anyhow::bail!(
                    "无法删除{kind}「{name}」：当前路线「{}」的点位 #{}「{}」仍在使用它，请先解除引用",
                    route.name,
                    point.id,
                    point.name
                );
            }
        }

        if section == Section::Route {
            self.document
                .as_mut()
                .context("请选择路线")?
                .edit(|route| route.variables.retain(|var| var.id != id))?;
            self.status = format!("已删除路线变量「{name}」，保存路线后生效").into();
            return Ok(());
        }
        let deleting_group = section == Section::Groups;
        let mut next = self.library.value.clone();
        match section {
            Section::Groups => next.groups.retain(|group| group.id != id),
            Section::Global => next.variables.retain(|var| var.id != id),
            Section::Parameters(group) => next
                .groups
                .iter_mut()
                .find(|g| g.id == group)
                .context("动作组已不存在")?
                .parameters
                .retain(|parameter| parameter.id != id),
            Section::Route => unreachable!(),
        }
        self.publish_library(next, w, cx, move |view, w, cx| {
            if deleting_group && view.ui_state.groups.remove(&id).is_some() {
                view.ui_changed();
            }
            view.status = format!("已删除{kind}「{name}」").into();
            view.focus_catalog_back(w, cx);
            Ok(())
        })
    }

    pub(super) fn perform_catalog(
        &mut self,
        action: CatalogAction,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let section = self.catalog.section.clone().unwrap_or(Section::Global);
        match action {
            CatalogAction::Open(to) => {
                self.flush(cx)?;
                if !self.catalog_open() {
                    self.library = self.library_for_document(self.document.as_ref())?;
                }
                if to == Section::Route {
                    ensure!(
                        self.document
                            .as_ref()
                            .is_some_and(|d| d.mode() == EditMode::Form),
                        "请先打开路线并切换到表单编辑"
                    );
                }
                self.catalog.finish_edit();
                if matches!(to, Section::Parameters(_)) {
                    self.catalog.parameter_scroll = ScrollHandle::new();
                } else if self.catalog.section.as_ref() != Some(&to) {
                    self.catalog.list_scroll = ScrollHandle::new();
                }
                self.catalog.section = Some(to);
                self.focus_catalog_back(w, cx);
            }
            CatalogAction::Back => {
                if self.catalog.editing {
                    self.finish_catalog_edit(w, cx);
                } else if matches!(section, Section::Parameters(_)) {
                    self.catalog.section = Some(Section::Groups);
                    self.focus_catalog_back(w, cx);
                } else {
                    self.catalog.close();
                    self.catalog.launch_focus.focus(w, cx);
                }
            }
            CatalogAction::Edit(id) => {
                let (name, kind, value) = match &id {
                    Some(id) if section == Section::Groups => (
                        self.catalog_group(id)?.name.clone(),
                        VariableKind::Position,
                        Value::Null,
                    ),
                    Some(id) => {
                        let var = self.catalog_variable(&section, id)?;
                        (var.name.clone(), var.kind, var.value.clone())
                    }
                    None => (
                        String::new(),
                        VariableKind::Position,
                        VariableKind::Position.default_value(),
                    ),
                };
                self.catalog
                    .name
                    .update(cx, |s, cx| s.set_value(name, w, cx));
                if section != Section::Groups {
                    self.catalog.set_value(kind, value, w, cx);
                }
                self.catalog.id = id;
                self.catalog.editing = true;
                self.catalog.form_scroll = ScrollHandle::new();
                self.catalog.name.read(cx).focus_handle(cx).focus(w, cx);
            }
            CatalogAction::Kind(kind) => {
                if self.catalog.kind != kind {
                    self.catalog.set_value(kind, kind.default_value(), w, cx);
                }
            }
            CatalogAction::Save => {
                let name = self.catalog.name.read(cx).value().trim().to_owned();
                ensure!(!name.is_empty(), "名称不能为空");
                let mut next = self.library.value.clone();
                if section == Section::Groups {
                    if let Some(id) = self.catalog.id.as_deref() {
                        next.groups
                            .iter_mut()
                            .find(|g| g.id == id)
                            .context("组已不存在")?
                            .name = name;
                    } else {
                        next.groups.push(ActionGroup {
                            id: new_id("group"),
                            name,
                            enabled: true,
                            parameters: vec![],
                            operations: vec![],
                        });
                    }
                    return self.save_catalog(next, w, cx);
                } else {
                    let kind = self.catalog.kind;
                    let value = if let Some(choice) = &self.catalog.choice {
                        choice
                            .read(cx)
                            .selected_value()
                            .cloned()
                            .context("请选择值")?
                    } else {
                        let text = self.catalog.value.read(cx).value().trim().to_owned();
                        if kind == VariableKind::Key {
                            Value::String(text)
                        } else {
                            serde_json::from_str(&text)
                                .context("请输入该类型的有效值，例如坐标 [0.5, 0.5]")?
                        }
                    };
                    let variable = Variable {
                        id: self.catalog.id.clone().unwrap_or_else(|| new_id("var")),
                        name,
                        kind,
                        value,
                    };
                    let valid = SharedLibrary {
                        variables: vec![variable.clone()],
                        groups: vec![],
                    };
                    valid.validate()?;
                    let replace = |items: &mut Vec<Variable>| {
                        if let Some(found) = items.iter_mut().find(|v| v.id == variable.id) {
                            *found = variable;
                        } else {
                            items.push(variable);
                        }
                    };
                    match &section {
                        Section::Route => {
                            self.document
                                .as_mut()
                                .context("请选择路线")?
                                .edit(|r| replace(&mut r.variables))?;
                            self.status = "路线变量已更新，保存路线后生效".into();
                        }
                        Section::Global => {
                            replace(&mut next.variables);
                            return self.save_catalog(next, w, cx);
                        }
                        Section::Parameters(id) => {
                            replace(
                                &mut next
                                    .groups
                                    .iter_mut()
                                    .find(|g| g.id == *id)
                                    .context("组已不存在")?
                                    .parameters,
                            );
                            return self.save_catalog(next, w, cx);
                        }
                        Section::Groups => unreachable!(),
                    }
                }
                self.finish_catalog_edit(w, cx);
            }
            CatalogAction::Toggle(id) => {
                let mut next = self.library.value.clone();
                let group = next
                    .groups
                    .iter_mut()
                    .find(|g| g.id == id)
                    .context("组已不存在")?;
                group.enabled = !group.enabled;
                return self.save_catalog(next, w, cx);
            }
            CatalogAction::Copy(id) => {
                let mut next = self.library.value.clone();
                let index = next
                    .groups
                    .iter()
                    .position(|g| g.id == id)
                    .context("组已不存在")?;
                let mut copy = next.groups[index].clone();
                copy.id = new_id("group");
                copy.name.push_str("（副本）");
                next.groups.insert(index + 1, copy);
                return self.save_catalog(next, w, cx);
            }
            CatalogAction::Steps(id) => {
                self.open_definition_steps(id, w, cx)?;
            }
            CatalogAction::Delete {
                section,
                id,
                confirmed,
            } => {
                self.delete_catalog_item(section, id, confirmed, w, cx)?;
            }
        }
        Ok(())
    }

    pub(super) fn catalog_open(&self) -> bool {
        self.catalog.section.is_some()
    }

    pub(super) fn catalog_panel(&self, cx: &Context<Self>) -> impl IntoElement {
        let section = self.catalog.section.as_ref().expect("当前资源页");
        let editing = self.catalog.editing;
        let group = matches!(section, Section::Groups);
        let parameters = matches!(section, Section::Parameters(_));
        let list_title = match section {
            Section::Groups => "动作组库",
            Section::Global => "全局变量",
            Section::Route => "路线变量",
            Section::Parameters(_) => "组参数",
        };
        let add_label = if group {
            "新建动作组"
        } else if parameters {
            "添加参数"
        } else {
            "添加变量"
        };
        let title = if !editing || self.catalog.id.is_none() {
            if editing { add_label } else { list_title }
        } else if group {
            "重命名动作组"
        } else if parameters {
            "编辑参数"
        } else {
            "编辑变量"
        };
        let back_label = if editing {
            match section {
                Section::Groups => "返回动作组库",
                Section::Global => "返回全局变量",
                Section::Route => "返回路线变量",
                Section::Parameters(_) => "返回组参数",
            }
        } else if parameters {
            "返回动作组库"
        } else {
            "返回主界面"
        };
        let back = self
            .catalog_button("catalog-back", back_label, CatalogAction::Back, cx)
            .track_focus(&self.catalog.back_focus)
            .ghost();
        let mut navigation = div().flex().flex_wrap().items_center().gap_2().child(back);
        if !parameters && !editing {
            navigation = navigation.child(div().flex_1());
            for (i, (tab, label)) in [
                (Section::Groups, "动作组库"),
                (Section::Global, "全局变量"),
                (Section::Route, "路线变量"),
            ]
            .into_iter()
            .enumerate()
            {
                let disabled = tab == Section::Route
                    && !self
                        .document
                        .as_ref()
                        .is_some_and(|d| d.mode() == EditMode::Form);
                let id = format!("catalog-tab-{i}");
                navigation = navigation.child(
                    self.button(
                        id.clone(),
                        label,
                        Action::Catalog(CatalogAction::Open(tab.clone())),
                        disabled,
                        cx,
                    )
                    .accessibility_id(id)
                    .small()
                    .selected(*section == tab),
                );
            }
        }
        let variables = (!group).then(|| self.catalog_variables(section).unwrap_or_default());
        let context = match section {
            Section::Parameters(id) => self.catalog_group(id).ok().map(|g| g.name.clone()),
            _ if editing => Some(list_title.to_owned()),
            _ => None,
        };
        let count = if group {
            self.library.value.groups.len()
        } else {
            variables.unwrap_or_default().len()
        };
        let header = div()
            .flex()
            .flex_col()
            .gap_3()
            .flex_shrink_0()
            .px_5()
            .py_3()
            .bg(color(SURFACE))
            .border_b_1()
            .border_color(color(BORDER))
            .child(navigation)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(context.map(|name| {
                                catalog_text("catalog-context", name)
                                    .text_size(px(12.))
                                    .text_color(color(MUTED))
                            }))
                            .child(
                                div()
                                    .id("catalog-title")
                                    .accessibility_id("catalog-title")
                                    .role(gpui_kit::Role::Heading)
                                    .aria_label(title)
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            ),
                    )
                    .children((!editing).then(|| {
                        self.catalog_button("catalog-add", add_label, CatalogAction::Edit(None), cx)
                            .track_focus(&self.catalog.add_focus)
                            .primary()
                            .border_1()
                            .border_color(color(EMPHASIS))
                    })),
            );
        let root = div()
            .id("catalog-panel")
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(color(CANVAS))
            .child(header);
        if editing {
            root.child(self.catalog_form(section, cx))
        } else {
            let rows = if group {
                self.catalog_group_rows(cx)
            } else {
                self.catalog_variable_rows(section, variables.unwrap_or_default(), cx)
            };
            let unit = if group {
                "个动作组"
            } else if parameters {
                "个参数"
            } else {
                "个变量"
            };
            let scroll = if parameters {
                &self.catalog.parameter_scroll
            } else {
                &self.catalog.list_scroll
            };
            let mut list = div()
                .id("catalog-items")
                .accessibility_id("catalog-items")
                .role(gpui_kit::Role::Group)
                .aria_label(list_title)
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .px_5()
                .py_3()
                .gap_2()
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(12.))
                        .text_color(color(MUTED))
                        .child(format!("{count} {unit}")),
                );
            if count == 0 {
                let (title, detail) = if group {
                    (
                        "还没有动作组",
                        "新建动作组后，可以编排步骤、定义参数，并在路线中复用。",
                    )
                } else if parameters {
                    ("还没有组参数", "添加参数后，可以在组内的动作中引用它。")
                } else {
                    (
                        "还没有变量",
                        "添加变量后，可以在匹配类型的动作字段中引用它。",
                    )
                };
                list = list.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .flex_shrink_0()
                        .p_4()
                        .rounded(px(8.))
                        .bg(color(SURFACE))
                        .border_1()
                        .border_color(color(BORDER))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(color(MUTED))
                                .child(detail),
                        ),
                );
            }
            root.child(list.children(rows))
        }
    }

    fn catalog_button(
        &self,
        id: impl Into<SharedString>,
        label: &'static str,
        action: CatalogAction,
        cx: &Context<Self>,
    ) -> Button {
        let id = id.into();
        self.button(id.clone(), label, Action::Catalog(action), false, cx)
            .accessibility_id(id)
            .small()
    }

    fn catalog_delete_button(
        &self,
        control_id: String,
        section: &Section,
        item_id: &str,
        cx: &Context<Self>,
    ) -> Button {
        self.catalog_button(
            control_id,
            "删除",
            CatalogAction::Delete {
                section: section.clone(),
                id: item_id.to_owned(),
                confirmed: false,
            },
            cx,
        )
        .ghost()
        .text_color(color(DANGER))
    }

    fn catalog_form(&self, section: &Section, cx: &Context<Self>) -> Div {
        let disabled = self.controls_busy() || self.confirmation.is_some();
        let mut fields = div()
            .w_full()
            .max_w(px(600.))
            .flex()
            .flex_col()
            .gap_4()
            .flex_shrink_0()
            .p_4()
            .bg(color(SURFACE))
            .rounded(px(8.))
            .border_1()
            .border_color(color(BORDER))
            .child(catalog_field(
                "名称",
                Input::new(&self.catalog.name)
                    .w_full()
                    .disabled(disabled)
                    .accessibility_id("catalog-name")
                    .aria_label("名称"),
            ));
        if *section != Section::Groups {
            let mut types = div().flex().flex_wrap().gap_2();
            for (i, (kind, label)) in KINDS.into_iter().enumerate() {
                types = types.child(
                    self.catalog_button(
                        format!("catalog-kind-{i}"),
                        label,
                        CatalogAction::Kind(kind),
                        cx,
                    )
                    .selected(self.catalog.kind == kind),
                );
            }
            let label = if matches!(section, Section::Parameters(_)) {
                "默认值"
            } else {
                "预设值"
            };
            let value = if let Some(state) = &self.catalog.choice {
                Select::new(state)
                    .id("catalog-value-choice")
                    .accessibility_label(label)
                    .w_full()
                    .disabled(disabled)
                    .into_any_element()
            } else {
                Input::new(&self.catalog.value)
                    .w_full()
                    .disabled(disabled)
                    .accessibility_id("catalog-value")
                    .aria_label(label)
                    .into_any_element()
            };
            fields = fields
                .child(catalog_field("类型", types))
                .child(catalog_field(label, value));
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                // The scroll viewport clips painting. Leave room for all sides of the focus ring.
                div()
                    .id("catalog-form-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.catalog.form_scroll)
                    .px_5()
                    .py_4()
                    .child(fields),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .px_5()
                    .py_3()
                    .bg(color(SURFACE))
                    .border_t_1()
                    .border_color(color(BORDER))
                    .child(
                        self.catalog_button("catalog-save", "保存", CatalogAction::Save, cx)
                            .primary()
                            .border_1()
                            .border_color(color(EMPHASIS)),
                    )
                    .child(
                        self.catalog_button("catalog-cancel", "取消", CatalogAction::Back, cx)
                            .ghost(),
                    ),
            )
    }

    fn catalog_group_rows(&self, cx: &Context<Self>) -> Vec<Div> {
        self.library
            .value
            .groups
            .iter()
            .enumerate()
            .map(|(i, group)| {
                let id = &group.id;
                let state = if group.enabled {
                    "已启用"
                } else {
                    "已禁用"
                };
                catalog_row()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(155.))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                catalog_text(format!("group-name-{i}"), group.name.clone())
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(div().text_size(px(12.)).text_color(color(MUTED)).child(
                                format!(
                                    "{} 步    {} 个参数",
                                    group.operations.len(),
                                    group.parameters.len()
                                ),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .flex_wrap()
                            .child(
                                self.catalog_button(
                                    format!("group-enabled-{i}"),
                                    state,
                                    CatalogAction::Toggle(id.clone()),
                                    cx,
                                )
                                .ghost()
                                .text_color(color(if group.enabled { SUCCESS } else { MUTED })),
                            )
                            .child(
                                self.catalog_button(
                                    format!("group-steps-{i}"),
                                    "编辑步骤",
                                    CatalogAction::Steps(id.clone()),
                                    cx,
                                )
                                .secondary(),
                            )
                            .child(
                                self.catalog_button(
                                    format!("group-args-{i}"),
                                    "组参数",
                                    CatalogAction::Open(Section::Parameters(id.clone())),
                                    cx,
                                )
                                .ghost(),
                            )
                            .child(
                                self.catalog_button(
                                    format!("group-rename-{i}"),
                                    "重命名",
                                    CatalogAction::Edit(Some(id.clone())),
                                    cx,
                                )
                                .ghost(),
                            )
                            .child(
                                self.catalog_button(
                                    format!("group-copy-{i}"),
                                    "复制",
                                    CatalogAction::Copy(id.clone()),
                                    cx,
                                )
                                .ghost(),
                            )
                            .child(self.catalog_delete_button(
                                format!("group-delete-{i}"),
                                &Section::Groups,
                                id,
                                cx,
                            )),
                    )
            })
            .collect()
    }

    fn catalog_variable_rows(
        &self,
        section: &Section,
        variables: &[Variable],
        cx: &Context<Self>,
    ) -> Vec<Div> {
        variables
            .iter()
            .enumerate()
            .map(|(i, variable)| {
                catalog_row()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .flex_1()
                            .min_w(px(180.))
                            .child(
                                catalog_text(format!("var-name-{i}"), variable.name.clone())
                                    .flex_1()
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(4.))
                                    .text_size(px(12.))
                                    .bg(color(SELECTED))
                                    .text_color(color(EMPHASIS))
                                    .child(kind_name(variable.kind)),
                            )
                            .child(
                                catalog_text(
                                    format!("var-value-{i}"),
                                    display_variable_value(variable),
                                )
                                .flex_1()
                                .text_color(color(MUTED)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                self.catalog_button(
                                    format!("var-edit-{i}"),
                                    "编辑",
                                    CatalogAction::Edit(Some(variable.id.clone())),
                                    cx,
                                )
                                .ghost(),
                            )
                            .child(self.catalog_delete_button(
                                format!("var-delete-{i}"),
                                section,
                                &variable.id,
                                cx,
                            )),
                    )
            })
            .collect()
    }
}

fn catalog_field(label: &'static str, control: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .min_w_0()
        .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
        .child(control)
}

fn catalog_row() -> Div {
    catalog_card()
        .items_center()
        .flex_wrap()
        .gap_3()
        .px_4()
        .py_2()
}

pub(super) fn catalog_card() -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .w_full()
        .rounded(px(6.))
        .bg(color(SURFACE))
        .border_1()
        .border_color(color(BORDER))
}

fn catalog_text(id: impl Into<gpui_kit::ElementId>, value: String) -> gpui_kit::Stateful<Div> {
    let tooltip = value.clone();
    div()
        .id(id)
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .tooltip(move |w, cx| Tooltip::new(tooltip.clone()).build(w, cx))
        .child(value)
}
