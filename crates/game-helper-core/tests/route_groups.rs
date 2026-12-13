use game_helper_core::route::{
    ActionGroup, OpKind, Operation, Route, RouteReference, SharedLibrary, VariableKind, field_kind,
};
use serde_json::{Value, json};

fn route(ops: Value) -> Route {
    Route::from_value(&json!({
        "format":"route/v2","name":"地图测试","target":{"process":"本地窗口"},
        "variables":[{"id":"delay","name":"等待","kind":"duration","value":321}],
        "points":[{"id":8,"name":"第一步","operations":ops},{"id":4,"name":"下一步","operations":[]}]
    })).unwrap()
}
fn library() -> SharedLibrary {
    serde_json::from_value(json!({
        "variables":[{"id":"map","name":"地图位置","kind":"position","value":[0.2,0.8]}],
        "groups":[
            {"id":"center","name":"中心操作","parameters":[{"id":"p","name":"延迟","kind":"duration","value":50}],
             "operations":[{"type":"click","pos":{"global":"map"}},{"type":"wait","ms":{"param":"p"}}]},
            {"id":"open","name":"打开地图","parameters":[{"id":"d","name":"等待","kind":"duration","value":100}],
             "operations":[{"type":"tap","key":"m"},{"type":"group_ref","groupId":"center","arguments":{"p":{"param":"d"}}}]}
        ]
    })).unwrap()
}
fn ops_json(route: &Route) -> Value {
    json!(route.points[0].operations)
}
fn open() -> Value {
    json!({"type":"group_ref","groupId":"open","arguments":{"d":{"var":"delay"}}})
}

#[test]
fn finds_references_in_disabled_nested_steps_of_an_unsaved_draft() {
    use RouteReference::*;
    let mut draft = Route::draft("尚未填写目标窗口");
    draft.points = route(json!([
        {"type":"group","enabled":false,"parameters":[
            {"id":"delay","name":"同 ID 参数","kind":"duration","value":{"global":"default-delay"}}
        ],"operations":[
            {"type":"wait","ms":{"param":"delay"}},
            {"type":"wait","ms":{"global":"delay"}},
            {"type":"group_ref","groupId":"open","arguments":{"d":{"var":"local-delay"},"global":123}}
        ]},
        {"type":"group_ref","groupId":"center"}
    ])).points;

    for reference in [
        GlobalVariable("default-delay"),
        GlobalVariable("delay"),
        RouteVariable("local-delay"),
        SharedGroup("open"),
        SharedGroupArgument {
            group: "open",
            parameter: "d",
        },
    ] {
        assert_eq!(draft.first_reference(reference).unwrap().id, 8);
    }
    for reference in [
        RouteVariable("delay"),
        GlobalVariable("local-delay"),
        GlobalVariable("global"),
        SharedGroup("delay"),
        SharedGroupArgument {
            group: "center",
            parameter: "d",
        },
        SharedGroupArgument {
            group: "open",
            parameter: "delay",
        },
    ] {
        assert!(draft.first_reference(reference).is_none());
    }
}

#[test]
fn variables_and_nested_arguments_compile_in_order_and_round_trip() {
    let lib = library();
    let src = route(json!([open(),{"type":"group_ref","groupId":"open"}]));
    let saved = src.yaml().unwrap();
    assert_eq!(src, Route::parse(&saved).unwrap());
    let compiled = src.compile(&lib).unwrap();
    assert!(compiled.variables.is_empty());
    let out = ops_json(&compiled);
    assert_eq!(out[0]["type"], "tap");
    assert_eq!(out[0]["key"], "m");
    assert_eq!(out[1]["pos"], json!([0.2, 0.8]));
    assert_eq!(out[2]["ms"], 321);
    assert_eq!(out[5]["ms"], 100);
    assert!(
        compiled.points[0]
            .operations
            .iter()
            .all(|op| OpKind::ALL.contains(&op.kind))
    );
}

#[test]
fn parent_child_instance_and_definition_switches_preserve_source_state_and_point_numbers() {
    let mut lib = library();
    let mut instance = open();
    instance["enabled"] = json!(false);
    let mut src = route(json!([instance, open()]));
    lib.groups[0].operations[1].set_enabled(false);
    assert_eq!(src.compile(&lib).unwrap().points[0].operations.len(), 2);
    lib.groups[1].enabled = false;
    let compiled = src.compile(&lib).unwrap();
    assert_eq!(
        compiled.points.iter().map(|p| p.id).collect::<Vec<_>>(),
        [8, 4]
    );
    assert!(compiled.points.iter().all(|p| p.operations.is_empty()));
    lib.groups[1].enabled = true;
    src.points[0].operations[0].set_enabled(true);
    assert_eq!(src.compile(&lib).unwrap().points[0].operations.len(), 4);
    assert!(!lib.groups[0].operations[1].enabled());
}

#[test]
fn independent_group_copy_recursively_severs_shared_group_links() {
    let mut lib = library();
    let mut src = route(json!([open()]));
    src.points[0].operations[0] = lib.detached_copy(&src.points[0].operations[0]).unwrap();
    let yaml = src.yaml().unwrap();
    assert!(!yaml.contains("group_ref"));
    lib.groups.clear();
    let compiled = src.compile(&lib).unwrap();
    assert_eq!(ops_json(&compiled)[2]["ms"], 321);
}

#[test]
fn group_packing_preserves_local_scope_through_multiple_inline_levels() {
    let mut lib = library();
    let mut src = route(json!([
        {"type":"key","key":"a"},
        {"type":"group","parameters":[{"id":"inside","name":"内层值","kind":"duration","value":77}],
            "operations":[{"type":"group","operations":[{"type":"wait","ms":{"var":"delay"}}]},
                          {"type":"wait","ms":{"param":"inside"}}]},
        open(),{"type":"wait","ms":{"var":"delay"}}
    ]));
    let expected = src.compile(&lib).unwrap();
    let id = lib
        .pack_operations(
            &mut src.points[0].operations,
            1..=3,
            "打包",
            &src.variables,
            &[],
        )
        .unwrap();
    let group = lib.groups.iter().find(|g| g.id == id).unwrap();
    assert_eq!(group.parameters.len(), 1);
    assert_eq!(src.points[0].operations.len(), 2);
    assert!(!serde_json::to_string(group).unwrap().contains("\"var\""));
    assert_eq!(src.compile(&lib).unwrap(), expected);
    src.variables[0].value = json!(640);
    assert_eq!(ops_json(&src.compile(&lib).unwrap())[1]["ms"], 640);
}

#[test]
fn scope_type_cycle_and_binding_errors_report_the_relevant_path() {
    let mut lib = library();
    let src = route(json!([{"type":"wait","ms":{"global":"map"}}]));
    let err = src.compile(&lib).unwrap_err().to_string();
    assert!(
        err.contains("map") && err.contains("points[0]") && err.contains("ms"),
        "{err}"
    );
    lib.groups[0].operations.push(Operation::group_ref("open"));
    lib.groups[1].enabled = false;
    let err = lib.validate().unwrap_err().to_string();
    assert!(
        err.contains("循环") && err.contains("center") && err.contains("open"),
        "{err}"
    );
    let mut lib = library();
    lib.groups[0].operations[1]
        .params
        .insert("ms".into(), json!({"var":"delay"}));
    assert!(
        route(json!([open()]))
            .compile(&lib)
            .unwrap_err()
            .to_string()
            .contains("delay")
    );
    let lib = library();
    let src = route(json!([{"type":"group_ref","groupId":"missing","enabled":false}]));
    assert!(
        src.compile(&lib)
            .unwrap_err()
            .to_string()
            .contains("missing")
    );
}

#[test]
fn field_types_and_existing_value_limits_apply_after_substitution() {
    let mut lib = library();
    let mut src = route(json!([{"type":"wait","ms":{"var":"delay"}}]));
    src.variables[0].value = json!(0);
    assert!(src.compile(&lib).unwrap_err().to_string().contains(".ms"));
    assert_eq!(
        field_kind(OpKind::Click, "button"),
        Some(VariableKind::Button)
    );
    assert_eq!(
        field_kind(OpKind::DragNative, "pre_drag_delay"),
        Some(VariableKind::Duration)
    );
    lib.variables[0].value = json!([1.2, 0.1]);
    assert!(lib.validate().is_err());
    let mut lib = library();
    lib.groups[1].parameters[0].value = Value::Null;
    assert!(lib.validate().is_err());
}

#[test]
fn parent_parameter_is_forwarded_when_packing_a_shared_group_body() {
    let mut lib = library();
    let mut parent: ActionGroup = lib.groups.pop().unwrap();
    let expected = parent.operations[1].clone();
    let id = lib
        .pack_operations(
            &mut parent.operations,
            1..=1,
            "中间层",
            &[],
            &parent.parameters,
        )
        .unwrap();
    assert_eq!(parent.operations[1].params["groupId"], id);
    assert_ne!(parent.operations[1], expected);
    lib.groups.push(parent);
    assert_eq!(
        ops_json(&route(json!([open()])).compile(&lib).unwrap())[2]["ms"],
        321
    );
}

#[test]
fn every_primitive_field_accepts_typed_references_and_keeps_concrete_defaults() {
    use game_helper_core::route::{Variable, fields_for};
    let mut lib = SharedLibrary::default();
    let mut source = route(json!([]));
    let mut expected = route(json!([]));
    for op_kind in OpKind::ALL {
        let mut literal = Operation::new(op_kind, [0.4, 0.7]);
        literal.params.insert("jitter".into(), json!(2));
        let mut linked = literal.clone();
        for &field in fields_for(op_kind) {
            let id = format!("{}-{field}", op_kind.label());
            let kind = field_kind(op_kind, field).unwrap();
            lib.variables.push(Variable {
                id: id.clone(),
                name: field.to_owned(),
                kind,
                value: literal.params[field].clone(),
            });
            linked.params.insert(field.into(), json!({"global":id}));
        }
        source.points[0].operations.push(linked);
        expected.points[0].operations.push(literal);
    }
    let restored = Route::parse(&source.yaml().unwrap()).unwrap();
    assert_eq!(
        restored.compile(&lib).unwrap(),
        expected.compile(&lib).unwrap()
    );
}

#[test]
fn detach_preserves_inactive_ancestors_and_catches_cyclic_definitions() {
    let mut lib = library();
    lib.groups[0].enabled = false;
    let mut src = route(json!([open()]));
    let expected = src.compile(&lib).unwrap();
    let detached = lib.detached_copy(&src.points[0].operations[0]).unwrap();
    src.points[0].operations[0] = detached;
    lib.groups[0].enabled = true;
    assert_eq!(src.compile(&lib).unwrap(), expected);
    lib.groups[0].operations.push(Operation::group_ref("open"));
    assert!(
        lib.detached_copy(&Operation::group_ref("open"))
            .unwrap_err()
            .to_string()
            .contains("循环")
    );
}

#[test]
fn inline_group_default_still_needs_the_correct_type_when_overridden() {
    let mut lib = library();
    let src = route(json!([{"type":"group","parameters":[
        {"id":"p","name":"等待时长","kind":"duration","value":{"global":"map"}}],
        "arguments":{"p":42},"operations":[{"type":"wait","ms":{"param":"p"}}]}]));
    assert!(
        src.compile(&lib)
            .unwrap_err()
            .to_string()
            .contains("等待时长")
    );
    lib.variables[0].kind = VariableKind::Duration;
    lib.variables[0].value = json!(50);
    lib.groups.clear();
    assert_eq!(ops_json(&src.compile(&lib).unwrap())[0]["ms"], 42);
}

#[test]
fn deep_shared_chains_stop_at_the_depth_limit_without_losing_the_call_path() {
    let mut lib = SharedLibrary::default();
    for level in 0..70 {
        let op = if level == 69 {
            Operation::new(OpKind::Wait, [0.0, 0.0])
        } else {
            Operation::group_ref(&format!("第{}层", level + 1))
        };
        lib.groups.push(ActionGroup {
            id: format!("第{level}层"),
            name: format!("第{level}层"),
            enabled: true,
            parameters: vec![],
            operations: vec![op],
        });
    }
    let error = lib.validate().unwrap_err().to_string();
    assert!(error.contains("第0层") && error.contains("嵌套"), "{error}");
}
