//! Route-manager presentation state, stored separately from executable routes.
use crate::{
    route::{OpKind, Operation, Point},
    storage::{AppPaths, DiskSnapshot, json_bytes, save_atomic},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
};

pub const FORMAT: &str = "manager-ui/v1";

/// A point ID is not required to be unique in route/v2. Occurrence is zero-based
/// among points with this ID, rather than the point's absolute list position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PointUiKey {
    pub id: u64,
    pub occurrence: usize,
}

impl PointUiKey {
    pub fn new(id: u64, occurrence: usize) -> Self {
        Self { id, occurrence }
    }

    pub fn for_index(points: &[Point], index: usize) -> Option<Self> {
        let id = points.get(index)?.id;
        Some(Self::new(
            id,
            points[..index]
                .iter()
                .filter(|point| point.id == id)
                .count(),
        ))
    }
}

/// Move this entire value when reordering actions. Update `descriptor` after a
/// successful form edit to keep its identity even when its parameters change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OperationUiState {
    pub id: u64,
    pub expanded: bool,
    pub descriptor: Operation,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<OperationUiState>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PointUiState {
    pub key: PointUiKey,
    pub operations: Vec<OperationUiState>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagerUiState {
    pub format: String,
    /// The next identity to allocate; never decreases when entries are removed.
    pub next_id: u64,
    pub routes: BTreeMap<String, Vec<PointUiState>>,
    /// Shared group IDs are stored verbatim, including case.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub groups: BTreeMap<String, Vec<OperationUiState>>,
}

impl Default for ManagerUiState {
    fn default() -> Self {
        Self {
            format: FORMAT.into(),
            next_id: 1,
            routes: BTreeMap::new(),
            groups: BTreeMap::new(),
        }
    }
}

/// Produce a portable, case-folded key without requiring a route to exist.
/// Absolute paths must be inside the app root. Relative paths are rooted at the
/// app root, and `..` may not escape it. Both Windows separators are accepted.
pub fn normalize_route_key(paths: &AppPaths, path: impl AsRef<Path>) -> Result<String> {
    let path = path
        .as_ref()
        .to_str()
        .context("路线文件路径不是有效 Unicode")?;
    let path = path.replace('\\', "/");
    if is_absolute(&path) {
        let root = paths.root.to_str().context("应用路径不是有效 Unicode")?;
        let root = normalize_path(&root.replace('\\', "/"), true)?;
        let path = normalize_path(&path, true)?;
        let relative = path
            .strip_prefix(&format!("{}/", root.trim_end_matches('/')))
            .context("路线文件不在应用目录内")?;
        normalize_relative_key(relative)
    } else {
        normalize_relative_key(&path)
    }
}

fn is_absolute(path: &str) -> bool {
    path.starts_with('/') || path.as_bytes().get(1) == Some(&b':')
}

fn normalize_path(path: &str, absolute: bool) -> Result<String> {
    let path = path.strip_prefix("//?/").unwrap_or(path);
    let prefix = if path.starts_with("//") {
        "//"
    } else if path.starts_with('/') {
        "/"
    } else {
        ""
    };
    let mut components = Vec::new();
    for component in path.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                ensure!(
                    components
                        .last()
                        .is_some_and(|part: &String| !part.ends_with(':')),
                    "路径超出根目录"
                );
                components.pop();
            }
            value => {
                ensure!(!value.chars().any(char::is_control), "路径包含控制字符");
                ensure!(
                    absolute || !value.contains(':'),
                    "路线状态路径必须相对于应用目录"
                );
                components.push(value.to_lowercase());
            }
        }
    }
    ensure!(!components.is_empty(), "路线状态路径为空");
    Ok(format!("{prefix}{}", components.join("/")))
}

fn normalize_relative_key(path: &str) -> Result<String> {
    let path = path.replace('\\', "/");
    ensure!(!is_absolute(&path), "路线状态路径必须相对于应用目录");
    normalize_path(&path, false)
}

fn canonicalize_operation(operation: &mut Operation) {
    let defaults = Operation::new(operation.kind, [0.5, 0.5]);
    // These fields are optional in route/v2 and materialized by the form/parser.
    // Required coordinates, keys and durations must not be invented here.
    for key in [
        "button",
        "clicks",
        "up",
        "duration",
        "speed",
        "pre_drag_distance",
        "pre_drag_speed",
        "pre_drag_delay",
    ] {
        if let Some(value) = defaults.params.get(key) {
            operation
                .params
                .entry(key.to_owned())
                .or_insert_with(|| value.clone());
        }
    }
    if operation.params.get("jitter").and_then(Value::as_f64) == Some(0.0) {
        operation.params.remove("jitter");
    }
    operation.params.sort_keys();
    for value in operation.params.values_mut() {
        value.sort_all_objects();
    }
}

fn operations_in_tree(roots: &[OperationUiState]) -> impl Iterator<Item = &OperationUiState> {
    let mut levels = vec![roots.iter()];
    std::iter::from_fn(move || {
        loop {
            if let Some(operation) = levels.last_mut()?.next() {
                if !operation.children.is_empty() {
                    levels.push(operation.children.iter());
                }
                return Some(operation);
            }
            levels.pop();
        }
    })
}

fn canonicalize_operations(operations: &mut [OperationUiState]) {
    for operation in operations {
        canonicalize_operation(&mut operation.descriptor);
        canonicalize_operations(&mut operation.children);
    }
}

fn allocate_id(next_id: &mut u64) -> Result<u64> {
    let id = *next_id;
    *next_id = id.checked_add(1).context("动作界面身份已耗尽")?;
    Ok(id)
}

fn reconcile_operation_list(
    previous: &[OperationUiState],
    operations: impl Iterator<Item = Operation>,
    next_id: &mut u64,
) -> Result<Vec<OperationUiState>> {
    let mut consumed = vec![false; previous.len()];
    operations
        .map(|mut descriptor| {
            canonicalize_operation(&mut descriptor);
            let matched = previous
                .iter()
                .enumerate()
                .find(|(index, stored)| !consumed[*index] && stored.descriptor == descriptor)
                .map(|(index, stored)| {
                    consumed[index] = true;
                    stored
                });
            reconcile_operation(matched, descriptor, next_id)
        })
        .collect()
}

fn reconcile_operation(
    previous: Option<&OperationUiState>,
    descriptor: Operation,
    next_id: &mut u64,
) -> Result<OperationUiState> {
    let (id, expanded, previous_children) = match previous {
        Some(row) => (row.id, row.expanded, row.children.as_slice()),
        None => (allocate_id(next_id)?, true, &[][..]),
    };
    let mut children = Vec::new();
    if descriptor.kind == OpKind::Group
        && let Some(value) = descriptor.params.get("operations")
        && let Ok(operations) = Vec::<Operation>::deserialize(value)
    {
        // Read the child list directly from the descriptor value. Route validation
        // reports malformed lists separately, so they may have no UI rows here.
        children = reconcile_operation_list(previous_children, operations.into_iter(), next_id)?;
    }
    Ok(OperationUiState {
        id,
        expanded,
        descriptor,
        children,
    })
}

fn copy_operation_list(
    operations: &[OperationUiState],
    next_id: &mut u64,
) -> Result<Vec<OperationUiState>> {
    operations
        .iter()
        .map(|operation| {
            let id = allocate_id(next_id)?;
            let mut descriptor = operation.descriptor.clone();
            canonicalize_operation(&mut descriptor);
            Ok(OperationUiState {
                id,
                expanded: operation.expanded,
                descriptor,
                children: copy_operation_list(&operation.children, next_id)?,
            })
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OperationScope<'a> {
    Point(&'a str, PointUiKey),
    Group(&'a str),
}

impl ManagerUiState {
    pub fn point(&self, route: &str, key: PointUiKey) -> Option<&PointUiState> {
        self.routes
            .get(&normalize_relative_key(route).ok()?)?
            .iter()
            .find(|point| point.key == key)
    }

    /// Find an identity in any route point or shared group, including descendants.
    pub fn operation(&self, id: u64) -> Option<&OperationUiState> {
        self.operations_except(None)
            .find(|operation| operation.id == id)
    }

    fn operation_lists(&self) -> impl Iterator<Item = (OperationScope<'_>, &[OperationUiState])> {
        self.routes
            .iter()
            .flat_map(|(route, points)| {
                points.iter().map(move |point| {
                    (
                        OperationScope::Point(route, point.key),
                        point.operations.as_slice(),
                    )
                })
            })
            .chain(
                self.groups
                    .iter()
                    .map(|(id, operations)| (OperationScope::Group(id), operations.as_slice())),
            )
    }

    fn operations_except<'a>(
        &'a self,
        excluded: Option<OperationScope<'a>>,
    ) -> impl Iterator<Item = &'a OperationUiState> {
        self.operation_lists()
            .filter(move |(scope, _)| Some(*scope) != excluded)
            .flat_map(|(_, operations)| operations_in_tree(operations))
    }

    fn allocate_operations<T>(
        &mut self,
        detached: &[OperationUiState],
        build: impl FnOnce(&mut u64) -> Result<T>,
    ) -> Result<T> {
        let maximum = self
            .operations_except(None)
            .chain(operations_in_tree(detached))
            .map(|operation| operation.id)
            .max()
            .unwrap_or(0);
        let start = self.next_id.max(maximum.saturating_add(1));
        let mut next_id = start;
        let result = build(&mut next_id)?;
        if next_id != start {
            self.next_id = next_id;
        }
        Ok(result)
    }

    /// Allocate a global stable identity, including identities for a group's
    /// descendants. Exhaustion is reported without modifying the state.
    pub fn fresh_operation(&mut self, descriptor: &Operation) -> Result<OperationUiState> {
        let mut descriptor = descriptor.clone();
        canonicalize_operation(&mut descriptor);
        self.allocate_operations(&[], |next_id| {
            reconcile_operation(None, descriptor, next_id)
        })
    }

    /// Exact descriptor matching consumes stored duplicates from left to right
    /// at each level. Unmatched actions start expanded with fresh identities.
    /// The result is detached until stored with `put_point` or `put_group`.
    pub fn reconcile_operations(
        &mut self,
        previous: &[OperationUiState],
        operations: &[Operation],
    ) -> Result<Vec<OperationUiState>> {
        self.allocate_operations(previous, |next_id| {
            reconcile_operation_list(previous, operations.iter().cloned(), next_id)
        })
    }

    pub fn reconcile_point(
        &mut self,
        route: &str,
        key: PointUiKey,
        operations: &[Operation],
    ) -> Result<Vec<OperationUiState>> {
        normalize_relative_key(route)?;
        ensure!(key.id != 0, "点位界面 ID 必须非零");
        let previous = self
            .point(route, key)
            .map(|point| point.operations.clone())
            .unwrap_or_default();
        self.reconcile_operations(&previous, operations)
    }

    fn prepare_operations(
        &mut self,
        scope: OperationScope<'_>,
        operations: &mut [OperationUiState],
    ) -> Result<()> {
        let mut identities: HashSet<_> = self
            .operations_except(Some(scope))
            .map(|operation| operation.id)
            .collect();
        let mut maximum = 0;
        for operation in operations_in_tree(operations) {
            ensure!(
                operation.id != 0 && identities.insert(operation.id),
                "动作界面身份为零或重复"
            );
            ensure!(operation.id < u64::MAX, "动作界面身份已耗尽");
            maximum = maximum.max(operation.id);
        }
        canonicalize_operations(operations);
        self.next_id = self.next_id.max(maximum + 1);
        Ok(())
    }

    /// Replace one point while retaining the vector's order and identities.
    /// Parameter edits should update descriptors on these same values, rather
    /// than call reconcile (which intentionally matches only exact content).
    pub fn put_point(
        &mut self,
        route: &str,
        key: PointUiKey,
        mut operations: Vec<OperationUiState>,
    ) -> Result<()> {
        let route = normalize_relative_key(route)?;
        ensure!(key.id != 0, "点位界面 ID 必须非零");
        self.prepare_operations(OperationScope::Point(&route, key), &mut operations)?;
        let points = self.routes.entry(route).or_default();
        if let Some(point) = points.iter_mut().find(|point| point.key == key) {
            point.operations = operations;
        } else {
            points.push(PointUiState { key, operations });
        }
        points.sort_by_key(|point| point.key);
        Ok(())
    }

    /// Replace one shared group's operation states under its exact library ID.
    pub fn put_group(&mut self, id: &str, mut operations: Vec<OperationUiState>) -> Result<()> {
        self.prepare_operations(OperationScope::Group(id), &mut operations)?;
        self.groups.insert(id.to_owned(), operations);
        Ok(())
    }

    /// Copy presentation choices while allocating independent identities for the
    /// entire operation tree.
    pub fn copy_operations(
        &mut self,
        operations: &[OperationUiState],
    ) -> Result<Vec<OperationUiState>> {
        self.allocate_operations(operations, |next_id| {
            copy_operation_list(operations, next_id)
        })
    }

    pub fn remove_point(&mut self, route: &str, key: &PointUiKey) {
        if let Ok(route) = normalize_relative_key(route)
            && let Some(points) = self.routes.get_mut(&route)
        {
            points.retain(|point| &point.key != key);
        }
    }

    pub fn remove_route(&mut self, route: &str) {
        if let Ok(route) = normalize_relative_key(route) {
            self.routes.remove(&route);
        }
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(self.format == FORMAT, "不支持的管理器界面状态版本");
        ensure!(self.next_id != 0, "动作界面身份计数必须非零");
        let mut routes = HashSet::new();
        for (route, points) in &self.routes {
            ensure!(
                routes.insert(normalize_relative_key(route)?),
                "管理器界面状态包含重复路线"
            );
            let mut keys = HashSet::new();
            for point in points {
                ensure!(
                    point.key.id != 0 && keys.insert(point.key),
                    "管理器界面状态包含无效或重复点位键"
                );
            }
        }
        let mut identities = HashSet::new();
        for operation in self.operations_except(None) {
            ensure!(
                operation.id != 0 && identities.insert(operation.id),
                "动作界面身份为零或重复"
            );
            ensure!(operation.id < self.next_id, "动作界面身份计数无效");
            ensure!(
                !operation.descriptor.params.contains_key("type")
                    && !operation.descriptor.params.contains_key("name"),
                "动作描述包含保留参数名"
            );
        }
        Ok(())
    }

    fn normalize(&mut self) -> Result<()> {
        self.validate()?;
        let mut routes = BTreeMap::new();
        for (route, mut points) in std::mem::take(&mut self.routes) {
            for point in &mut points {
                canonicalize_operations(&mut point.operations);
            }
            points.sort_by_key(|point| point.key);
            routes.insert(normalize_relative_key(&route)?, points);
        }
        self.routes = routes;
        for operations in self.groups.values_mut() {
            canonicalize_operations(operations);
        }
        Ok(())
    }

    fn parse(bytes: &[u8]) -> Result<Self> {
        let mut state: Self = json_bytes(bytes)?;
        state.normalize()?;
        Ok(state)
    }
}

#[derive(Clone, Debug)]
pub struct ManagerUiFile {
    pub state: ManagerUiState,
    pub snapshot: DiskSnapshot,
}

impl ManagerUiFile {
    /// Missing state is normal. Malformed or unsupported state is never replaced
    /// with a writable empty state: preserve the original and report the error.
    pub fn open(paths: &AppPaths) -> Result<Self> {
        let snapshot = DiskSnapshot::read(&paths.manager_ui_state())?;
        let state = match snapshot.0.as_deref() {
            Some(bytes) => ManagerUiState::parse(bytes).context("管理器界面状态文件无效")?,
            None => ManagerUiState::default(),
        };
        Ok(Self { state, snapshot })
    }

    /// Atomic save with optimistic conflict detection and semantic no-op checks.
    /// A no-op preserves original bytes, BOM, modification time and missing files.
    pub fn save(&mut self, paths: &AppPaths) -> Result<()> {
        let mut state = self.state.clone();
        state.normalize()?;
        let path = paths.manager_ui_state();
        ensure!(
            self.snapshot.unchanged(&path)?,
            "管理器界面状态已被其他程序修改，请重新加载"
        );
        let previous = match self.snapshot.0.as_deref() {
            Some(bytes) => ManagerUiState::parse(bytes).context("原管理器界面状态文件无效")?,
            None => ManagerUiState::default(),
        };
        if previous != state {
            let bytes = serde_json::to_vec_pretty(&state)?;
            self.snapshot = save_atomic(&path, &self.snapshot, &bytes, false)?;
        }
        self.state = state;
        Ok(())
    }
}
