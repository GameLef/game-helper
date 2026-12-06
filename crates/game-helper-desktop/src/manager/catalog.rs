//! 全局变量、路线变量以及共享动作组的定义编辑器。
use super::*;
use crate::workspace_theme::*;
use game_helper_core::route::{ActionGroup, Variable, VariableKind, new_id};
use gpui_kit::component::{Selectable, Sizable, input::Input};
use gpui_kit::{
    FontWeight, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use serde_json::Value;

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
    Close,
    Edit(Option<String>),
    Kind(VariableKind),
    Save,
    Cancel,
    Toggle(String),
    Copy(String),
    Steps(String),
}

pub(super) struct Catalog {
    section: Option<Section>,
    editing: bool,
    id: Option<String>,
    name: Entity<InputState>,
    value: Entity<InputState>,
    kind: VariableKind,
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

impl Catalog {
    pub(super) fn new(w: &mut Window, cx: &mut Context<Manager>) -> Self {
        Self {
            section: None,
            editing: false,
            id: None,
            kind: VariableKind::Position,
            name: cx.new(|cx| InputState::new(w, cx).placeholder("名称")),
            value: cx.new(|cx| InputState::new(w, cx).placeholder("预设值")),
        }
    }

    pub(super) fn close(&mut self) {
        self.section = None;
        self.editing = false;
        self.id = None;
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
        self.publish_library(candidate, window, cx, |view, _, _| {
            view.catalog.editing = false;
            Ok(())
        })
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
                self.catalog.close();
                self.catalog.section = Some(to);
            }
            CatalogAction::Close => {
                self.catalog.close();
                self.sync_steps(w, cx);
            }
            CatalogAction::Cancel => self.catalog.editing = false,
            CatalogAction::Edit(id) => {
                let (name, kind, value) = match &id {
                    Some(id) if section == Section::Groups => (
                        self.catalog_group(id)?.name.clone(),
                        VariableKind::Position,
                        String::new(),
                    ),
                    Some(id) => {
                        let var = self
                            .catalog_variables(&section)?
                            .iter()
                            .find(|v| v.id == *id)
                            .context("变量已不存在")?;
                        (var.name.clone(), var.kind, literal(&var.value))
                    }
                    None => (
                        String::new(),
                        VariableKind::Position,
                        literal(&VariableKind::Position.default_value()),
                    ),
                };
                self.catalog
                    .name
                    .update(cx, |s, cx| s.set_value(name, w, cx));
                self.catalog
                    .value
                    .update(cx, |s, cx| s.set_value(value, w, cx));
                self.catalog.kind = kind;
                self.catalog.id = id;
                self.catalog.editing = true;
                self.catalog.name.read(cx).focus_handle(cx).focus(w, cx);
            }
            CatalogAction::Kind(kind) => {
                if self.catalog.kind != kind {
                    self.catalog.kind = kind;
                    self.catalog.value.update(cx, |s, cx| {
                        s.set_value(literal(&kind.default_value()), w, cx)
                    });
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
                    let text = self.catalog.value.read(cx).value().trim().to_owned();
                    let value = match kind {
                        VariableKind::Key | VariableKind::Button => Value::String(text),
                        _ => serde_json::from_str(&text)
                            .context("请输入该类型的有效值，例如坐标 [0.5, 0.5]")?,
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
                self.catalog.editing = false;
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
                self.catalog.close();
            }
        }
        Ok(())
    }

    pub(super) fn catalog_open(&self) -> bool {
        self.catalog.section.is_some()
    }

    pub(super) fn catalog_panel(&self, cx: &Context<Self>) -> impl IntoElement {
        let section = self.catalog.section.as_ref().expect("当前资源页");
        let button = |id: String, label: &str, action: CatalogAction| {
            self.button(id, label.to_owned(), Action::Catalog(action), false, cx)
                .small()
        };
        let group_mode = *section == Section::Groups;
        let mut tabs = div().flex().flex_wrap().items_center().gap_2();
        for (i, (tab, name)) in [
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
            tabs = tabs.child(
                button(
                    format!("catalog-tab-{i}"),
                    name,
                    CatalogAction::Open(tab.clone()),
                )
                .selected(*section == tab)
                .disabled(disabled),
            );
        }
        tabs = tabs.child(div().flex_1()).child(button(
            "catalog-close".into(),
            "返回",
            CatalogAction::Close,
        ));
        let title = match section {
            Section::Groups => "共享动作组".to_owned(),
            Section::Global => "全局变量".to_owned(),
            Section::Route => "当前路线的变量".to_owned(),
            Section::Parameters(id) => format!(
                "{} · 组参数",
                self.catalog_group(id).map_or("动作组", |g| g.name.as_str())
            ),
        };
        let mut content = div()
            .id("catalog-items")
            .flex()
            .flex_col()
            .gap_2()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        if self.catalog.editing {
            content = content.child(div().child("名称")).child(
                Input::new(&self.catalog.name)
                    .disabled(self.controls_busy())
                    .accessibility_id("catalog-name")
                    .aria_label("名称"),
            );
            if !group_mode {
                let mut types = div().flex().flex_wrap().gap_2();
                for (i, (kind, label)) in KINDS.into_iter().enumerate() {
                    types = types.child(
                        button(
                            format!("catalog-kind-{i}"),
                            label,
                            CatalogAction::Kind(kind),
                        )
                        .selected(self.catalog.kind == kind),
                    );
                }
                let label = if matches!(section, Section::Parameters(_)) {
                    "默认值"
                } else {
                    "预设值"
                };
                content = content.child(types).child(label).child(
                    Input::new(&self.catalog.value)
                        .disabled(self.controls_busy())
                        .accessibility_id("catalog-value")
                        .aria_label(label),
                );
            }
            content = content.child(
                div()
                    .flex()
                    .gap_2()
                    .child(button("catalog-save".into(), "保存", CatalogAction::Save))
                    .child(button(
                        "catalog-cancel".into(),
                        "取消",
                        CatalogAction::Cancel,
                    )),
            );
        } else {
            let add_label = if group_mode {
                "新建动作组"
            } else if matches!(section, Section::Parameters(_)) {
                "添加参数"
            } else {
                "添加变量"
            };
            content = content.child(div().child(button(
                "catalog-add".into(),
                add_label,
                CatalogAction::Edit(None),
            )));
            if group_mode {
                for (i, group) in self.library.value.groups.iter().enumerate() {
                    let id = &group.id;
                    let row = div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .py_1()
                        .child(div().min_w(px(130.)).flex_1().child(format!(
                            "{} · {} 步",
                            group.name,
                            group.operations.len()
                        )))
                        .child(button(
                            format!("group-enabled-{i}"),
                            if group.enabled {
                                "已启用"
                            } else {
                                "已禁用"
                            },
                            CatalogAction::Toggle(id.clone()),
                        ))
                        .child(button(
                            format!("group-steps-{i}"),
                            "编辑步骤",
                            CatalogAction::Steps(id.clone()),
                        ))
                        .child(button(
                            format!("group-args-{i}"),
                            "组参数",
                            CatalogAction::Open(Section::Parameters(id.clone())),
                        ))
                        .child(button(
                            format!("group-rename-{i}"),
                            "改名",
                            CatalogAction::Edit(Some(id.clone())),
                        ))
                        .child(button(
                            format!("group-copy-{i}"),
                            "复制",
                            CatalogAction::Copy(id.clone()),
                        ));
                    content = content.child(row);
                }
            } else if let Ok(vars) = self.catalog_variables(section) {
                for (i, var) in vars.iter().enumerate() {
                    content = content.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .py_1()
                            .child(div().flex_1().child(format!(
                                "{} · {} · {}",
                                var.name,
                                kind_name(var.kind),
                                literal(&var.value)
                            )))
                            .child(button(
                                format!("var-edit-{i}"),
                                "编辑",
                                CatalogAction::Edit(Some(var.id.clone())),
                            )),
                    );
                }
            }
        }
        div()
            .id("catalog-panel")
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .bg(color(SURFACE))
            .p_4()
            .child(tabs)
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(content)
    }
}
