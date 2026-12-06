//! 共享定义、便携路线和执行缓存的发布边界。
use crate::{
    route::{Route, SharedLibrary},
    storage::{AppPaths, DiskSnapshot, json_bytes, list_routes, save_atomic},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

static WRITER: Mutex<()> = Mutex::new(());
static SEQUENCE: AtomicU64 = AtomicU64::new(1);
pub(crate) fn write_guard() -> Result<MutexGuard<'static, ()>> {
    WRITER
        .lock()
        .map_err(|_| anyhow::anyhow!("存储写入中断，请重新打开管理器"))
}

#[derive(Serialize, Deserialize)]
struct PublishedLibrary {
    format: String,
    revision: String,
    #[serde(flatten)]
    library: SharedLibrary,
}

#[derive(Clone, Debug)]
pub struct SharedLibraryFile {
    pub value: SharedLibrary,
    revision: String,
    snapshot: DiskSnapshot,
}

impl Default for SharedLibraryFile {
    fn default() -> Self {
        Self {
            value: SharedLibrary::default(),
            revision: "initial".into(),
            snapshot: DiskSnapshot(None),
        }
    }
}

pub(crate) struct Publication {
    revision: String,
    directory: Option<PathBuf>,
    sources: Vec<(PathBuf, DiskSnapshot)>,
}

impl Drop for Publication {
    fn drop(&mut self) {
        // 只清理本次新建、尚未发布的目录。
        if let Some(directory) = &self.directory {
            clear_cache_dir(directory);
        }
    }
}

impl SharedLibraryFile {
    pub fn open(paths: &AppPaths) -> Result<Self> {
        let snapshot = DiskSnapshot::read(&paths.library_path())?;
        let Some(bytes) = snapshot.0.as_deref() else {
            return Ok(Self::default());
        };
        let published: PublishedLibrary = json_bytes(bytes).context("共享动作库无法读取")?;
        ensure!(
            published.format == "action-library/v2",
            "共享动作库版本无效"
        );
        ensure!(
            !published.revision.is_empty()
                && published.revision != "initial"
                && published
                    .revision
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "共享动作库缓存版本无效"
        );
        published.library.validate()?;
        Ok(Self {
            value: published.library,
            revision: published.revision,
            snapshot,
        })
    }

    pub fn revision(&self) -> &str {
        &self.revision
    }

    pub(crate) fn ensure_current(&self, paths: &AppPaths) -> Result<()> {
        ensure!(
            self.snapshot.unchanged(&paths.library_path())?,
            "共享动作库已被其他程序修改，请重新加载"
        );
        Ok(())
    }

    pub fn save(&mut self, paths: &AppPaths) -> Result<()> {
        let _guard = write_guard()?;
        self.ensure_current(paths)?;
        if self.value == Self::open(paths)?.value {
            return Ok(());
        }
        let publication = self.prepare(paths, None)?;
        self.publish(paths, publication)
    }

    // 所有路线缓存都先写入不可见的新目录，最后一次原子替换才切换生效版本。
    pub(crate) fn prepare(
        &self,
        paths: &AppPaths,
        replacement: Option<(&Path, &Route)>,
    ) -> Result<Publication> {
        self.ensure_current(paths)?;
        self.value.validate()?;
        let revision = format!(
            "r{:x}-{:x}-{:x}",
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        );
        fs::create_dir_all(paths.cache())?;
        let directory = paths.cache().join(&revision);
        fs::create_dir(&directory)?;
        let mut publication = Publication {
            revision,
            directory: Some(directory),
            sources: vec![],
        };
        let mut stems = BTreeSet::new();
        let mut failures = Vec::new();
        for entry in list_routes(paths)? {
            if replacement.is_some_and(|(path, _)| path == entry.path) {
                continue;
            }
            let snapshot = DiskSnapshot::read(&entry.path)?;
            let Some(bytes) = &snapshot.0 else {
                continue;
            };
            // 旧版本或损坏的原文保留在磁盘，新缓存集中没有它们的可执行入口。
            let Some(route) = std::str::from_utf8(bytes)
                .ok()
                .and_then(|source| Route::parse_local(source).ok())
            else {
                continue;
            };
            ensure!(
                stems.insert(entry.stem.to_lowercase()),
                "同名路线共用缓存，请解决文件名冲突：{}",
                entry.stem
            );
            match self.cache_bytes(&route) {
                Ok(json) => {
                    let path = paths.cache_in_revision(&publication.revision, &entry.stem)?;
                    save_atomic(&path, &DiskSnapshot(None), json.as_bytes(), false)?;
                }
                Err(error) => failures.push(format!("{}：{error:#}", entry.stem)),
            }
            publication.sources.push((entry.path, snapshot));
        }
        ensure!(
            failures.is_empty(),
            "共享库修改影响以下路线：\n{}",
            failures.join("\n")
        );
        if let Some((path, route)) = replacement {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .context("导入路线文件名无效")?;
            ensure!(
                stems.insert(stem.to_lowercase()),
                "同名路线共用缓存：{stem}"
            );
            let target = paths.cache_in_revision(&publication.revision, stem)?;
            let json = self.cache_bytes(route)?;
            save_atomic(&target, &DiskSnapshot(None), json.as_bytes(), false)?;
        }
        Ok(publication)
    }

    pub(crate) fn cache_bytes(&self, route: &Route) -> Result<String> {
        // 即使某个调用被禁用，保存的定义仍需存在，以便用户稍后重新启用。
        dependency_subset(route, &self.value)?;
        route.cache_json_with(&self.value)
    }

    pub(crate) fn is_self_contained(&self, route: &Route) -> Result<bool> {
        let dependencies = dependency_subset(route, &self.value)?;
        route.cache_json_with(&self.value)?;
        Ok(dependencies.variables.is_empty() && dependencies.groups.is_empty())
    }

    pub(crate) fn publish(&mut self, paths: &AppPaths, mut publication: Publication) -> Result<()> {
        for (path, snapshot) in &publication.sources {
            ensure!(
                snapshot.unchanged(path)?,
                "生成缓存期间路线已变化，请重试：{}",
                path.display()
            );
        }
        let bytes = serde_json::to_vec_pretty(&PublishedLibrary {
            format: "action-library/v2".into(),
            revision: publication.revision.clone(),
            library: self.value.clone(),
        })?;
        let snapshot = save_atomic(&paths.library_path(), &self.snapshot, &bytes, true)?;
        publication.directory = None;
        let previous = std::mem::replace(&mut self.revision, publication.revision.clone());
        self.snapshot = snapshot;
        prune_old_cache_dirs(paths, &previous, &self.revision);
        Ok(())
    }

    pub fn export_route(&self, route: &Route) -> Result<String> {
        route.cache_json_with(&self.value)?;
        let dependencies = dependency_subset(route, &self.value)?;
        let mut value = serde_json::to_value(route)?;
        value["dependencies"] = serde_json::to_value(dependencies)?;
        Ok(yaml_serde::to_string(&value)?)
    }

    pub fn import_route(&self, source: &str) -> Result<(Route, SharedLibrary)> {
        let route = Route::parse(source)?;
        let raw: Value = yaml_serde::from_str(source.trim_start_matches('\u{feff}'))?;
        let Some(deps) = raw.get("dependencies") else {
            self.cache_bytes(&route)?;
            return Ok((route, self.value.clone()));
        };
        let supplied: SharedLibrary =
            serde_json::from_value(deps.clone()).context("便携路线依赖格式无效")?;
        supplied.validate()?;
        let dependencies = dependency_subset(&route, &supplied).context("导入文件依赖不完整")?;
        let (route, library) = merge_dependencies(route, &dependencies, &self.value)?;
        route.cache_json_with(&library)?;
        Ok((route, library))
    }
}

fn revision_time(name: &str) -> Option<u128> {
    let mut fields = name.strip_prefix('r')?.split('-');
    let timestamp = u128::from_str_radix(fields.next()?, 16).ok()?;
    u32::from_str_radix(fields.next()?, 16).ok()?;
    u64::from_str_radix(fields.next()?, 16).ok()?;
    fields.next().is_none().then_some(timestamp)
}

fn prune_old_cache_dirs(paths: &AppPaths, previous: &str, active: &str) {
    let Some(previous_time) = revision_time(previous) else {
        return;
    };
    let Ok(dirs) = fs::read_dir(paths.cache()) else {
        return;
    };
    for dir in dirs.flatten() {
        let name = dir.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        // 保留当前和上一代，也避开其他进程正在准备但尚未发布的新版本。
        if name == active
            || name == previous
            || (name != "initial" && revision_time(name).is_none_or(|t| t >= previous_time))
        {
            continue;
        }
        if !dir.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        clear_cache_dir(&dir.path());
    }
}

fn clear_cache_dir(path: &Path) {
    // AppPaths.root 已规范化。每代目录只存本应用写入的普通 JSON；不跟随目录联接或链接。
    if !dunce::canonicalize(path).is_ok_and(|resolved| resolved == path) {
        return;
    }
    let Ok(files) = fs::read_dir(path) else {
        return;
    };
    for file in files.flatten() {
        if file.file_type().is_ok_and(|kind| kind.is_file())
            && file.path().extension().is_some_and(|ext| ext == "json")
        {
            let _ = fs::remove_file(file.path());
        }
    }
    let _ = fs::remove_dir(path);
}

#[derive(Default)]
struct References {
    globals: BTreeSet<String>,
    groups: BTreeSet<String>,
}

#[derive(Clone, Copy)]
enum RefKind {
    Global,
    Group,
}

// 只访问动作的绑定字段和组实例实参；实参 ID 本身允许叫 global、type 或 groupId。
fn visit_bindings(value: &mut Value, visit: &mut impl FnMut(RefKind, &mut String)) {
    if let Some(Value::String(id)) = value.get_mut("global") {
        visit(RefKind::Global, id);
    }
}

fn visit_definition(node: &mut Value, visit: &mut impl FnMut(RefKind, &mut String)) {
    let kind = node
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if kind == "group_ref"
        && let Some(Value::String(id)) = node.get_mut("groupId")
    {
        visit(RefKind::Group, id);
    }
    if !kind.is_empty() && kind != "group_ref" && kind != "group" {
        if let Some(fields) = node.as_object_mut() {
            for field in fields.values_mut() {
                visit_bindings(field, visit);
            }
        }
        return;
    }
    if let Some(arguments) = node.get_mut("arguments").and_then(Value::as_object_mut) {
        for argument in arguments.values_mut() {
            visit_bindings(argument, visit);
        }
    }
    if let Some(value) = node.get_mut("value") {
        visit_bindings(value, visit);
    }
    for field in ["points", "operations", "variables", "parameters"] {
        if let Some(items) = node.get_mut(field).and_then(Value::as_array_mut) {
            for item in items {
                visit_definition(item, visit);
            }
        }
    }
}

fn references(mut node: Value, found: &mut References) {
    visit_definition(&mut node, &mut |kind, id| {
        match kind {
            RefKind::Global => found.globals.insert(id.clone()),
            RefKind::Group => found.groups.insert(id.clone()),
        };
    });
}

fn dependency_subset(route: &Route, library: &SharedLibrary) -> Result<SharedLibrary> {
    let mut found = References::default();
    references(serde_json::to_value(route)?, &mut found);
    let mut variables = BTreeSet::new();
    let mut groups = BTreeSet::new();
    while !found.globals.is_empty() || !found.groups.is_empty() {
        if let Some(id) = found.groups.pop_first() {
            if groups.insert(id.clone()) {
                let group = library
                    .groups
                    .iter()
                    .find(|g| g.id == id)
                    .with_context(|| format!("找不到共享动作组 {id}"))?;
                references(serde_json::to_value(group)?, &mut found);
            }
        } else if let Some(id) = found.globals.pop_first()
            && variables.insert(id.clone())
        {
            let variable = library
                .variables
                .iter()
                .find(|v| v.id == id)
                .with_context(|| format!("找不到全局变量 {id}"))?;
            references(serde_json::to_value(variable)?, &mut found);
        }
    }
    Ok(SharedLibrary {
        variables: library
            .variables
            .iter()
            .filter(|v| variables.contains(&v.id))
            .cloned()
            .collect(),
        groups: library
            .groups
            .iter()
            .filter(|g| groups.contains(&g.id))
            .cloned()
            .collect(),
    })
}

#[derive(Default)]
struct IdMapping {
    global: BTreeMap<String, String>,
    group: BTreeMap<String, String>,
}
impl IdMapping {
    fn rewrite(&self, value: &mut Value) {
        visit_definition(value, &mut |kind, id| {
            let table = match kind {
                RefKind::Global => &self.global,
                RefKind::Group => &self.group,
            };
            if let Some(new) = table.get(id) {
                id.clone_from(new);
            }
        });
    }
}

fn imported_name(original: &str, index: usize) -> String {
    if index == 1 {
        format!("{original}（导入）")
    } else {
        format!("{original}（导入 {index}）")
    }
}

fn insert_definition(
    mut entry: Value,
    pool: &mut Vec<Value>,
    reserved: &BTreeSet<String>,
) -> Result<String> {
    let id = entry["id"].as_str().context("导入定义缺少 ID")?.to_owned();
    let name = entry["name"]
        .as_str()
        .context("导入定义缺少名称")?
        .to_owned();
    if pool.iter().any(|existing| existing == &entry) {
        return Ok(id);
    }
    let duplicate_prefix = format!("{id}-import-");
    for existing in pool.iter() {
        let other_id = existing["id"].as_str().context("共享库中的 ID 无效")?;
        if other_id != id && reserved.contains(other_id) {
            continue;
        }
        let other_name = existing["name"].as_str().context("共享库中的名称无效")?;
        let same_origin = other_id == id
            || other_id
                .strip_prefix(&duplicate_prefix)
                .is_some_and(|n| n.parse::<usize>().is_ok_and(|i| i > 0));
        if !same_origin {
            continue;
        }
        let suffix = other_name.strip_prefix(&name).unwrap_or_default();
        let renamed_import = suffix == "（导入）"
            || suffix
                .strip_prefix("（导入 ")
                .and_then(|s| s.strip_suffix('）'))
                .is_some_and(|n| n.parse::<usize>().is_ok_and(|i| i >= 2));
        if other_name != name && !renamed_import {
            continue;
        }
        let mut candidate = entry.clone();
        candidate["id"] = existing["id"].clone();
        candidate["name"] = existing["name"].clone();
        if candidate == *existing {
            return Ok(other_id.into());
        }
    }
    let mut chosen = id.clone();
    if pool.iter().any(|item| item["id"] == id) {
        chosen = (1usize..)
            .map(|i| format!("{duplicate_prefix}{i}"))
            .find(|candidate| {
                !reserved.contains(candidate) && !pool.iter().any(|item| item["id"] == *candidate)
            })
            .context("无法生成导入 ID")?;
    }
    if pool.iter().any(|item| item["name"] == name) {
        let display = (1usize..)
            .map(|i| imported_name(&name, i))
            .find(|candidate| !pool.iter().any(|item| item["name"] == *candidate))
            .context("无法生成导入名称")?;
        entry["name"] = Value::String(display);
    }
    entry["id"] = Value::String(chosen.clone());
    pool.push(entry);
    Ok(chosen)
}

fn merge_dependencies(
    route: Route,
    incoming: &SharedLibrary,
    local: &SharedLibrary,
) -> Result<(Route, SharedLibrary)> {
    let mut pool = serde_json::to_value(local)?;
    let mut mapping = IdMapping::default();
    let global_ids = incoming.variables.iter().map(|v| v.id.clone()).collect();
    let globals = pool["variables"]
        .as_array_mut()
        .context("共享变量列表无效")?;
    for variable in &incoming.variables {
        let id = insert_definition(serde_json::to_value(variable)?, globals, &global_ids)?;
        mapping.global.insert(variable.id.clone(), id);
    }
    let group_ids = incoming.groups.iter().map(|g| g.id.clone()).collect();
    let groups = pool["groups"]
        .as_array_mut()
        .context("共享动作组列表无效")?;
    let mut pending = Vec::new();
    for group in &incoming.groups {
        let mut uses = References::default();
        references(serde_json::to_value(group)?, &mut uses);
        pending.push((group, uses.groups));
    }
    // 被引用的组先完成映射，父组比较的是重映射后的内容；重复导入可复用相同定义。
    while !pending.is_empty() {
        let index = pending
            .iter()
            .position(|(_, used)| used.iter().all(|id| mapping.group.contains_key(id)))
            .context("导入的动作组包含循环或缺失引用")?;
        let (group, _) = pending.remove(index);
        let mut value = serde_json::to_value(group)?;
        mapping.rewrite(&mut value);
        let id = insert_definition(value, groups, &group_ids)?;
        mapping.group.insert(group.id.clone(), id);
    }
    let library: SharedLibrary = serde_json::from_value(pool)?;
    library.validate()?;
    let mut value = serde_json::to_value(route)?;
    mapping.rewrite(&mut value);
    Ok((Route::from_value(&value)?, library))
}
