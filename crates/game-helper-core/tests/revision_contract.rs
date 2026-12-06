use game_helper_core::{
    config::Config,
    document::{EditMode, RouteDocument},
    library_store::SharedLibraryFile,
    route::{Route, SharedLibrary},
    storage::{AppPaths, ConfigFile, DiskSnapshot, delete_route},
};
use serde_json::{Value, json};
use std::fs;

fn sandbox() -> (tempfile::TempDir, AppPaths) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tools/tmp");
    fs::create_dir_all(&root).unwrap();
    let dir = tempfile::tempdir_in(root).unwrap();
    fs::create_dir_all(dir.path().join("ahk")).unwrap();
    fs::create_dir_all(dir.path().join("routes")).unwrap();
    fs::write(dir.path().join("ahk/daemon.ahk"), "").unwrap();
    fs::write(dir.path().join("config.json"), "{}").unwrap();
    let paths = AppPaths::new(dir.path()).unwrap();
    (dir, paths)
}
const ROUTE: &str =
    "# original\nformat: route/v2\nname: test\ntarget: {process: harmless.exe}\npoints: []\n";

#[test]
fn no_op_config_preserves_original_formatting_and_missing_defaults() {
    let (_dir, paths) = sandbox();
    let original = "{\n\t\"unknown\": true\n}\n";
    fs::write(paths.config(), original).unwrap();
    let mut config = ConfigFile::open(paths.config()).unwrap();
    config.save().unwrap();
    assert_eq!(fs::read_to_string(paths.config()).unwrap(), original);
    assert!(!paths.root.join(".backups").exists());
    fs::write(paths.config(), "{\"externallyChanged\":true}").unwrap();
    assert!(config.save().is_err());
}
#[test]
fn changing_binding_retains_unknown_binding_fields() {
    let mut config = Config::parse(
        br#"{"hotkeys":{"bindings":[{"hotkey":"F7","route":"test","custom":{"keep":true}}]}}"#,
    )
    .unwrap();
    config.set_binding("test", "Ctrl+Alt+F8", 2).unwrap();
    let binding = config.binding_for("test").unwrap();
    assert_eq!(binding.hotkey, "^!F8");
    assert_eq!(binding.extra["custom"]["keep"], true);
}
#[test]
fn malformed_file_is_repairable_in_source_mode_with_original_snapshot() {
    let (_dir, paths) = sandbox();
    let path = paths.route_path("broken").unwrap();
    fs::write(&path, "format: [").unwrap();
    let mut doc = RouteDocument::open_for_edit(path.clone()).unwrap();
    assert_eq!(doc.mode(), EditMode::Source);
    assert!(!doc.dirty());
    assert_eq!(doc.source(), "format: [");
    assert!(doc.switch(EditMode::Form).is_err());
    assert_eq!(doc.source(), "format: [");
    doc.set_source(ROUTE.into()).unwrap();
    doc.save(&paths, false).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), ROUTE);
}
#[test]
fn yml_without_sibling_can_be_deleted_but_stem_collision_blocks_creation() {
    let (_dir, paths) = sandbox();
    let path = paths.routes().join("only.yml");
    fs::write(&path, ROUTE).unwrap();
    assert!(paths.route_path("only").is_err());
    let expected = DiskSnapshot::read(&path).unwrap();
    let mut config = ConfigFile::open(paths.config()).unwrap();
    delete_route(&paths, &mut config, &path, &expected).unwrap();
    assert!(!path.exists());
}

fn sample_library(wait: u64) -> SharedLibrary {
    serde_json::from_value(json!({
        "variables":[{"id":"delay","name":"停顿","kind":"duration","value":wait}],
        "groups":[
            {"id":"open","name":"打开地图","operations":[{"type":"group_ref","groupId":"pause"}]},
            {"id":"pause","name":"稍候","operations":[{"type":"wait","ms":{"global":"delay"}}]},
            {"id":"unused","name":"未使用","operations":[]}
        ]
    }))
    .unwrap()
}

fn linked_route() -> Route {
    Route::from_value(&json!({
        "format":"route/v2","name":"测试","target":{"process":"test.exe"},
        "points":[{"id":1,"operations":[{"type":"group_ref","groupId":"open"}]}]
    }))
    .unwrap()
}

#[test]
fn publishing_a_library_switches_the_entire_compiled_cache_set() {
    let (_dir, paths) = sandbox();
    let mut library = SharedLibraryFile::open(&paths).unwrap();
    library.value = sample_library(120);
    for name in ["中文", "second"] {
        fs::write(
            paths.route_path(name).unwrap(),
            linked_route().yaml().unwrap(),
        )
        .unwrap();
    }
    let old = paths.route_path("旧版").unwrap();
    fs::write(&old, ROUTE.replace("route/v2", "route/v1")).unwrap();
    library.save(&paths).unwrap();
    let old_cache = paths.cache_path("中文").unwrap();
    assert!(!paths.cache_path("旧版").unwrap().exists());
    assert!(RouteDocument::open_for_edit(old.clone()).is_err());
    assert!(fs::read_to_string(old).unwrap().contains("route/v1"));
    let mut stale = library.clone();
    library.value.variables[0].value = json!(350);
    library.save(&paths).unwrap();
    assert_ne!(old_cache, paths.cache_path("中文").unwrap());
    for name in ["中文", "second"] {
        let flat: Value =
            serde_json::from_slice(&fs::read(paths.cache_path(name).unwrap()).unwrap()).unwrap();
        assert_eq!(flat["points"][0]["operations"][0]["ms"], 350);
    }
    let revision = library.revision().to_owned();
    let manifest = fs::read(paths.library_path()).unwrap();
    stale.value = sample_library(400);
    assert!(stale.save(&paths).is_err());
    library.value.groups.retain(|g| g.id != "open");
    let error = library.save(&paths).unwrap_err().to_string();
    assert!(
        error.contains("中文") && error.contains("second"),
        "{error}"
    );
    assert_eq!(
        SharedLibraryFile::open(&paths).unwrap().revision(),
        revision
    );
    assert_eq!(fs::read(paths.library_path()).unwrap(), manifest);
    let mut valid = SharedLibraryFile::open(&paths).unwrap();
    let previous = paths.cache_path("中文").unwrap();
    valid.value.variables[0].value = json!(500);
    valid.save(&paths).unwrap();
    assert!(previous.is_file());
    assert!(!old_cache.exists());
}

#[test]
fn shared_deletion_only_publishes_when_definitions_and_saved_routes_allow_it() {
    let (_dir, paths) = sandbox();
    let mut library = SharedLibraryFile::open(&paths).unwrap();
    library.value = sample_library(120);
    library.value.groups[0].parameters = serde_json::from_value(json!([
        {"id":"period","name":"时长","kind":"duration","value":100}
    ]))
    .unwrap();
    library.save(&paths).unwrap();
    let mut route = linked_route();
    let call = &mut route.points[0].operations[0];
    call.set_enabled(false);
    call.params
        .insert("arguments".into(), json!({"period": 42}));
    let path = paths.route_path("使用动作组").unwrap();
    fs::write(path, route.yaml().unwrap()).unwrap();

    let mut candidate = library.clone();
    candidate.value.groups.retain(|g| g.id != "unused");
    candidate.save(&paths).unwrap();
    assert_eq!(
        SharedLibraryFile::open(&paths).unwrap().value,
        candidate.value
    );
    let cache = paths.cache_path("使用动作组").unwrap();
    let manifest = fs::read(paths.library_path()).unwrap();
    let cached = fs::read(&cache).unwrap();

    let mut removed_parameter = candidate.clone();
    removed_parameter.value.groups[0].parameters.clear();
    let error = removed_parameter.save(&paths).unwrap_err().to_string();
    assert!(
        error.contains("使用动作组") && error.contains("未定义形参 period"),
        "{error}"
    );

    let mut removed_global = candidate.clone();
    removed_global.value.variables.clear();
    let error = removed_global.save(&paths).unwrap_err().to_string();
    assert!(error.contains("找不到 global 变量 delay"), "{error}");
    assert_eq!(fs::read(paths.library_path()).unwrap(), manifest);
    assert_eq!(paths.cache_path("使用动作组").unwrap(), cache);
    assert_eq!(fs::read(cache).unwrap(), cached);
}

#[test]
fn imported_nested_dependencies_are_staged_remapped_and_reused() {
    let (_dir, paths) = sandbox();
    let mut source = SharedLibraryFile::default();
    source.value = sample_library(123);
    // 验证闭包按实际依赖处理，顺序可先父后子。
    let package = source.export_route(&linked_route()).unwrap();
    assert!(!package.contains("unused"));
    let exported_file = paths.route_path("导出文件").unwrap();
    fs::write(&exported_file, &package).unwrap();
    assert!(
        RouteDocument::open_for_edit(exported_file)
            .unwrap_err()
            .to_string()
            .contains("导入")
    );
    let mut local = SharedLibraryFile::default();
    local.value = sample_library(600);
    local.save(&paths).unwrap();
    assert!(!paths.cache_path("导出文件").unwrap().exists());
    let before = fs::read(paths.library_path()).unwrap();
    let path = paths.route_path("导入").unwrap();
    let mut doc = RouteDocument::import_portable(&paths, path.clone(), &package, false).unwrap();
    assert!(doc.pending_import());
    assert!(!path.exists());
    assert_eq!(fs::read(paths.library_path()).unwrap(), before);
    let preview = doc.library_for_edit(&paths).unwrap();
    assert_eq!(preview.groups.len(), 5);
    assert_eq!(preview.variables.len(), 2);
    assert_eq!(preview.variables[0].value, 600);
    assert_ne!(
        doc.route().points[0].operations[0].params["groupId"],
        "open"
    );
    doc.save(&paths, false).unwrap();
    assert!(!doc.pending_import());
    assert!(!fs::read_to_string(path).unwrap().contains("dependencies"));
    let flat: Value =
        serde_json::from_slice(&fs::read(paths.cache_path("导入").unwrap()).unwrap()).unwrap();
    assert_eq!(flat["points"][0]["operations"][0]["ms"], 123);
    let again = RouteDocument::import_portable(
        &paths,
        paths.route_path("再导入").unwrap(),
        &package,
        false,
    )
    .unwrap();
    assert!(!again.pending_import());
    assert_eq!(again.route(), doc.route());
    let portable = doc.export_portable(&paths).unwrap();
    let (restored, deps) = SharedLibraryFile::default()
        .import_route(&portable)
        .unwrap();
    let restored: Value = serde_json::from_str(&restored.cache_json_with(&deps).unwrap()).unwrap();
    assert_eq!(restored, flat);
}

#[test]
fn library_import_does_not_publish_on_external_conflict() {
    let (_dir, paths) = sandbox();
    let target = paths.route_path("冲突").unwrap();
    let mut source = SharedLibraryFile::default();
    source.value = sample_library(12);
    let package = source.export_route(&linked_route()).unwrap();
    let mut doc = RouteDocument::import_portable(&paths, target.clone(), &package, false).unwrap();
    fs::write(&target, ROUTE).unwrap();
    assert!(doc.save(&paths, false).is_err());
    assert!(doc.pending_import());
    assert!(!paths.library_path().exists());
    assert_eq!(fs::read_to_string(target).unwrap(), ROUTE);
}

#[test]
fn independently_created_same_name_and_value_keep_their_own_ids() {
    let mut from = SharedLibraryFile::default();
    from.value = sample_library(200);
    let package = from.export_route(&linked_route()).unwrap();
    let mut to = SharedLibraryFile::default();
    to.value = sample_library(200);
    to.value.variables[0].id = "my-delay".into();
    to.value.groups[1].operations[0]
        .params
        .insert("ms".into(), json!({"global":"my-delay"}));
    to.value.groups[0].id = "my-open".into();
    let (imported, merged) = to.import_route(&package).unwrap();
    assert_eq!(merged.variables.len(), 2);
    assert_eq!(imported.points[0].operations[0].params["groupId"], "open");
    assert!(merged.groups.iter().any(|g| g.id == "my-open"));
    let mut changed = merged.clone();
    changed
        .variables
        .iter_mut()
        .find(|v| v.id == "my-delay")
        .unwrap()
        .value = json!(780);
    let exec = imported.compile(&changed).unwrap();
    assert_eq!(exec.points[0].operations[0].params["ms"], 200);
    to.value = merged;
    let (again, same) = to.import_route(&package).unwrap();
    assert_eq!(again, imported);
    assert_eq!(same, to.value);
}

#[test]
fn undeletable_cache_keeps_source_and_binding_intact() {
    let (_dir, paths) = sandbox();
    let path = paths.route_path("锁定").unwrap();
    fs::write(&path, ROUTE).unwrap();
    let mut config = ConfigFile::open(paths.config()).unwrap();
    config.value.set_binding("锁定", "F10", 1).unwrap();
    config.save().unwrap();
    let cache = paths.cache_path("锁定").unwrap();
    fs::create_dir_all(&cache).unwrap();
    let expected = DiskSnapshot::read(&path).unwrap();
    assert!(delete_route(&paths, &mut config, &path, &expected).is_err());
    assert!(expected.unchanged(&path).unwrap());
    assert!(
        ConfigFile::open(paths.config())
            .unwrap()
            .value
            .binding_for("锁定")
            .is_some()
    );
}
