#![cfg(windows)]
//! Real bundled AHK with private titles, copied scripts and temporary config.
//! Never contacts the production daemon; the foreground lease test is opt-in.
use game_helper_core::{config::Config, storage::AppPaths};
use game_helper_windows::daemon::{DaemonClient, find_ahk};
use serde_json::{Value, json};
use std::{
    fs,
    os::windows::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GetForegroundWindow, RegisterWindowMessageW,
            SMTO_ABORTIFHUNG, SendMessageTimeoutW, SetForegroundWindow, WINDOW_EX_STYLE,
            WS_OVERLAPPEDWINDOW, WS_VISIBLE,
        },
    },
    core::w,
};

const CONFIG: &str = r#"{"hotkeys":{"stopAll":"^!+F24","bindings":[
{"hotkey":"Ctrl+Alt+Shift+F23","route":"Earlier","action":"run_route"},
{"hotkey":"F22","route":"Disabled","enabled":false},
{"hotkey":"+!^f23","route":"Winner","enabled":true},
{"hotkey":"*F24","route":"StopConflict","enabled":true}
]}}"#;
const PROBE: &str = r#"
OnMessage(DllCall("RegisterWindowMessage", "str", "GameHelperDaemon_PrivateTestProbe", "uint"), DAEMON_PrivateTestProbe)
DAEMON_PrivateTestProbe(operation, parameter, *) {
    static target := 0
    switch operation {
        case 1: return DAEMON_CaptureOwner
        case 2: return DAEMON_Paused ? 1 : 0
        case 3:
            DAEMON_TogglePause()
            return DAEMON_Paused ? 1 : 0
        case 4: return DAEMON_Cursors.Has("Winner") ? DAEMON_Cursors["Winner"] : 0
        case 5:
            DAEMON_Cursors["Winner"] := 2
            DAEMON_WriteCursorState()
            return 2
        case 6: return DAEMON_Hotkeys.Has("^!+f23") && DAEMON_Hotkeys["^!+f23"].route = "Winner" ? 1 : 0
        case 7: return DAEMON_Canonical("Alt+Ctrl+Esc") = "^!escape"
            && DAEMON_Canonical("~$!^Return Up") = "^!enter up"
            && DAEMON_Canonical(">!<^F9") = "<^>!f9"
            && DAEMON_Canonical("LCtrl+RAlt+F9") = "<^>!f9"
            && DAEMON_Canonical(" LCtrl + RAlt + F9   Up ") = "<^>!f9 up"
            && DAEMON_Canonical("*^F9") != DAEMON_Canonical("^F9")
        case 8: return DAEMON_StopConflicts("*f12", "^f12")
            && DAEMON_StopConflicts("^f12", "<^f12")
            && DAEMON_StopConflicts("f12 up", "f12")
            && !DAEMON_StopConflicts("^f12", "!f12")
        case 9:
            target := Gui(, "ReplayProbe / " DAEMON_WinTitle)
            target.AddText(, "路线回放测试窗口")
            target.Show("w340 h120")
            return target.Hwnd
        case 10: return DAEMON_StopKey = "" ? 0 : 1
        default: return 0
    }
}

"#;

const KEYBOARD_PROBE: &str = r#"
#Requires AutoHotkey v2.0
#SingleInstance Off
target := Gui(, A_Args[1])
target.AddEdit("w300 h40")
for message in [0x100, 0x101, 0x201]
    OnMessage(message, RecordInput)
target.Show("w340 h120")
FileAppend("ready", A_ScriptDir "\ready", "UTF-8-RAW")

RecordInput(wParam, lParam, message, hwnd) {
    if message = 0x201
        entry := wParam & 4 ? "click shift" : "click"
    else if wParam = 0x57 || wParam = 0x83 || wParam = 0x84 || wParam = 0x10
        entry := (message = 0x100 ? "down " : "up ") wParam
    else
        return
    FileAppend(entry "`n", A_ScriptDir "\input.log", "UTF-8-RAW")
}
"#;

/// 只发送私有测试配置注册的组合键，测试使用的路线只包含等待动作。
fn test_hotkey(last: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    send_test_keys(&[VK_CONTROL, VK_MENU, VK_SHIFT, last]);
}

fn send_test_keys(keys: &[windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY]) {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let inputs: Vec<_> = keys
        .iter()
        .map(|key| (key, KEYBD_EVENT_FLAGS(0)))
        .chain(keys.iter().rev().map(|key| (key, KEYEVENTF_KEYUP)))
        .map(|(key, flags)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: *key,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        })
        .collect();
    assert_eq!(
        unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) },
        inputs.len() as u32
    );
}

#[test]
#[ignore = "使用隔离窗口和私有快捷键，须独占前台"]
fn keyboard_events_preserve_holds_until_release_or_cleanup() {
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_F24;

    let mut service = Service::start();
    let target_title = format!("KeyboardProbe / {}", service.client_title());
    service.start_keyboard_probe(&target_title);
    let paths = &service.client.paths;
    let event_file = paths.root.join("input.log");
    let log_file = fs::read_dir(paths.root.join("logs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let events = || fs::read_to_string(&event_file).unwrap_or_default();
    let log = || fs::read_to_string(&log_file).unwrap_or_default();
    let wait_for = |condition: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(6);
        while !condition() {
            assert!(
                Instant::now() < deadline,
                "隔离窗口回放超时\n输入事件\n{}\n执行日志\n{}",
                events(),
                log()
            );
            std::thread::sleep(Duration::from_millis(15));
        }
    };
    let key_down = json!({"type":"key","key":"w"});
    let write_case = |name: &str, points: Vec<Value>| {
        let fixture = json!({
            "format":"route/v2",
            "name":name,
            "target":{"title":format!("KeyboardProbe / {}", service.client_title())},
            "points":points,
        });
        fs::write(paths.cache_path(name).unwrap(), fixture.to_string()).unwrap();
    };
    let assert_events = |before: usize, expected: &[&str]| {
        wait_for(&|| {
            !service.client.status().unwrap().busy
                && events().lines().count() >= before + expected.len()
        });
        assert_eq!(events().lines().skip(before).collect::<Vec<_>>(), expected);
    };
    wait_for(&|| paths.root.join("ready").exists());

    write_case(
        "Keyboard",
        vec![
            json!({"id":1,"operations":[
                key_down,
                {"type":"wait","ms":60}
            ]}),
            json!({"id":2,"operations":[
                {"type":"key","key":"F20","up":false},
                {"type":"key","key":"W"},
                {"type":"press","key":"w","ms":60},
                {"type":"tap","key":"w"},
                {"type":"key","key":"W","up":true},
                {"type":"key","key":"F20","up":true},
                {"type":"key","key":"LShift"},
                {"type":"click","pos":[0.5,0.7]},
                {"type":"key","key":"LShift","up":true},
                {"type":"tap","key":"F21"}
            ]}),
        ],
    );
    service.client.run_route("Keyboard", 1, 0).unwrap();
    assert_events(
        0,
        &[
            "down 87",
            "down 131",
            "up 87",
            "up 131",
            "down 16",
            "click shift",
            "up 16",
            "down 132",
            "up 132",
        ],
    );

    // 单点试跑和快捷键逐点执行各自在结束时松开 W。
    let before = events().lines().count();
    service.client.run_route("Keyboard", 1, 1).unwrap();
    assert_events(before, &["down 87", "up 87"]);
    write_case("Winner", vec![json!({"id":1,"operations":[key_down]})]);
    let before = events().lines().count();
    test_hotkey(windows::Win32::UI::Input::KeyboardAndMouse::VK_F23);
    wait_for(&|| service.probe(4) == 1 && !service.client.status().unwrap().busy);
    assert_eq!(
        events()
            .lines()
            .skip(before)
            .filter(|line| line.ends_with(" 87"))
            .collect::<Vec<_>>(),
        ["down 87", "up 87"],
    );

    // 手工构造无效缓存，使第二个动作在 W 按下后抛出异常。
    write_case(
        "InvalidKeyCase",
        vec![json!({"id":1,"operations":[key_down, {"type":"wait","ms":"invalid"}]})],
    );
    let before = events().lines().count();
    service.client.run_route("InvalidKeyCase", 1, 0).unwrap();
    assert_events(before, &["down 87", "up 87"]);
    assert!(log().contains("EXCEPTION"));

    // 急停使用无修饰键的绑定，回放中同时按住 Shift 和 W。
    fs::write(paths.config(), r#"{"hotkeys":{"stopAll":"F24"}}"#).unwrap();
    service.client.reload().unwrap();
    write_case(
        "StopKeyCase",
        vec![json!({"id":1,"operations":[
            key_down, {"type":"key","key":"LShift"}, {"type":"wait","ms":5000}
        ]})],
    );
    let before = events().lines().count();
    service.client.run_route("StopKeyCase", 1, 0).unwrap();
    wait_for(&|| log().contains("op wait 5000ms"));
    assert_eq!(events().lines().skip(before).next(), Some("down 87"));
    send_test_keys(&[VK_F24]);
    assert_events(before, &["down 87", "down 16", "up 87", "up 16"]);
    assert!(log().contains("HOTKEY stop-all triggered"));
}

#[test]
#[ignore = "使用隔离窗口和私有快捷键，须独占前台"]
fn published_steps_replay_with_hotkeys_snapshot_and_stop() {
    use game_helper_core::{library_store::SharedLibraryFile, route::Route, storage::cache_route};
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_F23, VK_F24};
    let service = Service::start();
    let paths = &service.client.paths;
    let hwnd = service.probe(9);
    assert_ne!(hwnd, 0);
    focus_test_window(HWND(hwnd as *mut _));
    let log = || {
        let path = fs::read_dir(paths.root.join("logs"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        fs::read_to_string(path).unwrap_or_default()
    };
    let wait_for = |stage: &str, condition: &dyn Fn() -> bool| {
        let until = Instant::now() + Duration::from_secs(7);
        while !condition() {
            assert!(
                Instant::now() < until,
                "私有窗口回放超时（{stage}）\n{}",
                log()
            );
            std::thread::sleep(Duration::from_millis(15));
        }
    };
    let source = format!(
        r#"format: route/v2
name: Winner
target: {{title: 'ReplayProbe / {}'}}
points:
  - id: 1
    operations:
      - {{type: group_ref, groupId: outer}}
  - id: 2
    operations:
      - {{type: wait, ms: 100, enabled: false}}
"#,
        service.client_title()
    );
    let mut library = SharedLibraryFile::open(paths).unwrap();
    library.value = serde_json::from_value(serde_json::json!({ "variables":[
        {"id":"delay","name":"等待","kind":"duration","value":17}],
        "groups":[{"id":"inner","name":"内层","operations":[{"type":"wait","ms":{"global":"delay"}}]},
                  {"id":"outer","name":"外层","operations":[{"type":"group_ref","groupId":"inner"},{"type":"wait","ms":19}]}]
    })).unwrap();
    fs::write(paths.route_path("Winner").unwrap(), &source).unwrap();
    library.save(paths).unwrap();
    let route = Route::parse(&source).unwrap();
    cache_route(paths, "Winner", &route).unwrap();
    service.client.run_route("Winner", 1, 1).unwrap();
    wait_for("试跑嵌套组", &|| {
        log().contains("op wait 19ms") && !service.client.status().unwrap().busy
    });
    let first = log();
    assert!(first.find("op wait 17ms").unwrap() < first.find("op wait 19ms").unwrap());

    // 固定同一修改时间，覆盖仅用秒级 mtime 判断缓存是否过期的回归。
    let path = paths.cache_path("Winner").unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let updated = source.replace("groupId: outer", "groupId: inner");
    let mut fast = Route::parse(&updated).unwrap();
    fast.points[0].operations.insert(
        0,
        serde_json::from_value(serde_json::json!({"type":"wait","ms":23})).unwrap(),
    );
    cache_route(paths, "Winner", &fast).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    test_hotkey(VK_F23);
    wait_for("读取同秒的新缓存", &|| service.probe(4) == 2);
    assert!(log().contains("op wait 23ms"));
    test_hotkey(VK_F23);
    wait_for("跳过全禁用点位", &|| service.probe(4) == 1);
    assert!(log().contains("无启用动作"));

    library.value.variables[0].value = 450.into();
    library.save(paths).unwrap();
    service.client.run_route("Winner", 1, 1).unwrap();
    wait_for("运行中的旧版本", &|| log().contains("op wait 450ms"));
    library.value.groups[1].enabled = false;
    library.save(paths).unwrap();
    wait_for("旧版本完成最后一步", &|| {
        log().matches("op wait 19ms").count() == 2 && !service.client.status().unwrap().busy
    });
    library.value.groups[1].enabled = true;
    library.value.variables[0].value = 2000.into();
    library.save(paths).unwrap();
    test_hotkey(VK_F23);
    wait_for("开始长等待", &|| log().contains("op wait 2000ms"));
    // 点位运行期间发布新组开关，执行中的旧快照仍可通过急停打断。
    library.value.groups[1].enabled = false;
    library.save(paths).unwrap();
    test_hotkey(VK_F24);
    wait_for("急停", &|| log().contains("执行未成功，不推进"));
    assert_eq!(service.probe(4), 1);
    test_hotkey(VK_F23);
    wait_for("使用禁用组快照", &|| service.probe(4) == 2);
    assert!(!log().contains("EXCEPTION"));
}

#[test]
#[ignore = "使用隔离前台窗口和私有快捷键，须独占前台"]
fn global_shortcuts_move_the_next_point_rebind_and_clear_stop() {
    use game_helper_core::{
        config::GlobalHotkey::{NextPoint, PreviousPoint, StopAll},
        storage::{ConfigFile, StepPhase, read_cursor},
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        VK_F19, VK_F20, VK_F21, VK_F22, VK_F23, VK_F24,
    };

    let service = Service::start();
    let paths = &service.client.paths;
    let hwnd = HWND(service.probe(9) as *mut _);
    let mut config = ConfigFile::open(paths.config()).unwrap();
    config.value.set_binding("Winner", "^!+F23", 2).unwrap();
    config.value.set_binding("Other", "^!+F22", 1).unwrap();
    config.value.set_binding_enabled("Other", true).unwrap();
    config
        .value
        .set_global_hotkey(PreviousPoint, "^!+F20")
        .unwrap();
    config.value.set_global_hotkey(NextPoint, "^!+F21").unwrap();
    config.value.set_global_hotkey(StopAll, "^!+F19").unwrap();
    config.save().unwrap();
    let target = format!("ReplayProbe / {}", service.client_title());
    let winner = json!({
        "format":"route/v2", "name":"第一条", "target":{"title":target},
        "points":[
            {"id":1,"name":"第一点","operations":[]},
            {"id":2,"name":"等待","operations":[{"type":"wait","ms":1600}]},
            {"id":3,"name":"末点","operations":[]}
        ]
    });
    let other = json!({
        "format":"route/v2", "name":"第二条", "target":{"title":target},
        "points":[{"id":1,"name":"开始","operations":[]},{"id":2,"name":"","operations":[]}]
    });
    for (stem, data) in [("Winner", winner), ("Other", other)] {
        fs::write(
            paths
                .root
                .join(format!("routes/_cache/initial/{stem}.json")),
            serde_json::to_vec(&data).unwrap(),
        )
        .unwrap();
    }
    service.client.reload().unwrap_or_else(|error| {
        let logs: String = fs::read_dir(paths.root.join("logs"))
            .unwrap()
            .filter_map(|entry| fs::read_to_string(entry.ok()?.path()).ok())
            .collect();
        panic!("{error:#}\n{logs}\n{}", service.output("stdout.log"));
    });
    focus_test_window(hwnd);
    assert_eq!(service.client.status().unwrap().hotkeys, 4);
    let snapshot = |stem: &str| {
        let state = read_cursor(paths).unwrap();
        let cursor = &state.routes[stem];
        let attempt = cursor.attempt.as_ref().map(|a| (a.phase, a.point.index));
        (attempt, cursor.next.as_ref().unwrap().index)
    };
    let wait = |stem: &str, attempt: Option<(StepPhase, usize)>, point: usize| {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let result = snapshot(stem);
            if result == (attempt, point) {
                return;
            }
            assert!(
                Instant::now() < until,
                "{stem}：期望 {attempt:?}/{point}，实际 {result:?}，{}",
                service.output("stdout.log")
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    };
    use StepPhase::{Completed, Incomplete, Running};
    wait("Winner", None, 2);
    test_hotkey(VK_F20);
    wait("Winner", None, 2);
    test_hotkey(VK_F23);
    wait("Winner", Some((Running, 2)), 3);
    std::thread::sleep(Duration::from_millis(150));
    test_hotkey(VK_F24);
    std::thread::sleep(Duration::from_millis(100));
    wait("Winner", Some((Running, 2)), 3);
    test_hotkey(VK_F19);
    wait("Winner", Some((Incomplete, 2)), 2);

    test_hotkey(VK_F20);
    wait("Winner", Some((Incomplete, 2)), 1);
    test_hotkey(VK_F20);
    wait("Winner", Some((Incomplete, 2)), 1);
    test_hotkey(VK_F23);
    wait("Winner", Some((Completed, 1)), 2);
    test_hotkey(VK_F21);
    wait("Winner", Some((Completed, 1)), 3);
    test_hotkey(VK_F21);
    wait("Winner", Some((Completed, 1)), 3);
    test_hotkey(VK_F23);
    wait("Winner", Some((Completed, 3)), 2);

    test_hotkey(VK_F22);
    wait("Other", Some((Completed, 1)), 2);
    test_hotkey(VK_F20);
    wait("Other", Some((Completed, 1)), 1);
    wait("Winner", Some((Completed, 3)), 2);

    config.value.set_global_hotkey(StopAll, "").unwrap();
    config.save().unwrap();
    service.client.reload_hotkeys().unwrap();
    assert_eq!(service.probe(10), 0);
    wait("Other", Some((Completed, 1)), 1);
    test_hotkey(VK_F21);
    wait("Other", Some((Completed, 1)), 2);
    test_hotkey(VK_F23);
    wait("Winner", Some((Running, 2)), 3);
    std::thread::sleep(Duration::from_millis(150));
    test_hotkey(VK_F19);
    wait("Winner", Some((Completed, 2)), 3);
    let saved = fs::read_to_string(paths.config()).unwrap();
    drop(service);
    let restarted = Service::start_with_config(&saved);
    assert_eq!(restarted.probe(10), 0);
    assert_eq!(restarted.client.status().unwrap().hotkeys, 4);
}

struct Service {
    child: Child,
    keyboard_probe: Option<Child>,
    client: DaemonClient,
    dir: tempfile::TempDir,
}
impl Service {
    fn start() -> Self {
        Self::start_with_config(CONFIG)
    }

    fn start_with_config(config: &str) -> Self {
        let dir = tempfile::Builder::new()
            .prefix("AHK 服务 ")
            .tempdir()
            .unwrap();
        let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        fs::create_dir_all(dir.path().join("ahk/lib")).unwrap();
        fs::create_dir_all(dir.path().join("ahk/runtime")).unwrap();
        fs::create_dir_all(dir.path().join("routes/_cache/initial")).unwrap();
        for name in ["JSON.ahk", "executor.ahk"] {
            fs::copy(
                project.join("ahk/lib").join(name),
                dir.path().join("ahk/lib").join(name),
            )
            .unwrap();
        }
        fs::copy(
            project.join("ahk/runtime/AutoHotkey64.exe"),
            dir.path().join("ahk/runtime/AutoHotkey64.exe"),
        )
        .unwrap();
        let title = format!(
            "GameHelper.AhkTest.{}.{}",
            std::process::id(),
            dir.path().file_name().unwrap().to_string_lossy()
        );
        let script = fs::read_to_string(project.join("ahk/daemon.ahk"))
            .unwrap()
            .replace("#SingleInstance Force", "#SingleInstance Off")
            .replace("\"game_helper_daemon_v2\"", &format!("\"{title}\""));
        fs::write(
            dir.path().join("ahk/daemon.ahk"),
            format!("{script}\n{PROBE}"),
        )
        .unwrap();
        fs::write(dir.path().join("config.json"), config).unwrap();
        fs::write(
            dir.path().join("routes/_cache/initial/Winner.json"),
            r#"{"format":"route/v2","name":"Winner","target":{"process":"never-existing-ahk-test.exe"},"points":[{"id":1,"operations":[]},{"id":2,"operations":[]}]}"#,
        )
        .unwrap();
        let paths = AppPaths::new(dir.path()).unwrap();
        let executable = find_ahk(
            &paths,
            &Config {
                ahk_path: Some("missing-legacy-path.exe".into()),
                ..Config::default()
            },
        )
        .unwrap();
        assert!(executable.starts_with(&paths.root));
        let child = Command::new(&executable)
            .arg("/ErrorStdOut")
            .arg(dir.path().join("ahk/daemon.ahk"))
            .current_dir(std::env::temp_dir())
            .stdout(Stdio::from(
                fs::File::create(dir.path().join("stdout.log")).unwrap(),
            ))
            .stderr(Stdio::from(
                fs::File::create(dir.path().join("stderr.log")).unwrap(),
            ))
            .creation_flags(0x0000_0200 | 0x0000_0008)
            .spawn()
            .unwrap();
        let mut service = Self {
            child,
            keyboard_probe: None,
            client: DaemonClient::with_window_title(paths, title),
            dir,
        };
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(exit) = service.child.try_wait().unwrap() {
                panic!(
                    "AHK exited {exit}: {} {}",
                    service.output("stdout.log"),
                    service.output("stderr.log")
                );
            }
            if service.client.status().is_ok_and(|state| state.running) {
                // Probe is registered after the daemon's startup load has finished.
                if service.probe(7) == 1 {
                    break;
                }
            }
            assert!(
                Instant::now() < until,
                "AHK startup timeout: {} {}",
                service.output("stdout.log"),
                service.output("stderr.log")
            );
            std::thread::sleep(Duration::from_millis(30));
        }
        service
    }
    fn start_keyboard_probe(&mut self, title: &str) {
        let paths = &self.client.paths;
        let script = paths.root.join("keyboard_probe.ahk");
        fs::write(&script, KEYBOARD_PROBE).unwrap();
        self.keyboard_probe = Some(
            Command::new(find_ahk(paths, &Config::default()).unwrap())
                .arg("/ErrorStdOut")
                .arg(script)
                .arg(title)
                .creation_flags(0x0000_0200 | 0x0000_0008)
                .spawn()
                .unwrap(),
        );
    }
    fn output(&self, name: &str) -> String {
        fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
    }
    fn probe(&self, operation: usize) -> usize {
        let status = self.client.status().unwrap();
        if !status.running {
            return 0;
        }
        let title: Vec<u16> = self.client_title().encode_utf16().chain(Some(0)).collect();
        unsafe {
            let hwnd = windows::Win32::UI::WindowsAndMessaging::FindWindowW(
                None,
                windows::core::PCWSTR(title.as_ptr()),
            )
            .unwrap();
            let message = RegisterWindowMessageW(w!("GameHelperDaemon_PrivateTestProbe"));
            let mut reply = 0;
            let sent = SendMessageTimeoutW(
                hwnd,
                message,
                WPARAM(operation),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                700,
                Some(&mut reply),
            );
            assert_ne!(sent.0, 0);
            reply
        }
    }
    fn client_title(&self) -> String {
        format!(
            "GameHelper.AhkTest.{}.{}",
            std::process::id(),
            self.dir.path().file_name().unwrap().to_string_lossy()
        )
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.client.stop();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(probe) = &mut self.keyboard_probe {
            let _ = probe.kill();
            let _ = probe.wait();
        }
    }
}

#[test]
fn bundled_service_filters_enabled_winners_and_preserves_pause_on_reload() {
    let service = Service::start();
    assert_eq!(service.client.status().unwrap().hotkeys, 1);
    assert_eq!(service.probe(6), 1, "last array binding must win");
    assert_eq!(
        service.probe(8),
        1,
        "stop overlap must include side/wildcard/up"
    );
    assert_eq!(service.probe(3), 1);
    service.client.reload().unwrap();
    assert_eq!(service.probe(2), 1, "reload must preserve manual pause");
    fs::write(service.client.paths.config(), r#"{"hotkeys":{"stopAll":"^!+F24","bindings":[{"hotkey":"+!^f23","route":"Winner","enabled":false}]}}"#).unwrap();
    service.client.reload().unwrap();
    assert_eq!(service.client.status().unwrap().hotkeys, 0);
    assert_eq!(service.probe(2), 1);
}

#[test]
fn rejected_global_hotkey_registration_restores_previous_bindings() {
    let service = Service::start();
    let mut config: Value = serde_json::from_str(CONFIG).unwrap();
    config["hotkeys"]["previousPoint"] = json!("^!+F20");
    fs::write(service.client.paths.config(), config.to_string()).unwrap();
    service.client.reload_hotkeys().unwrap();
    assert_eq!(service.client.status().unwrap().hotkeys, 2);
    config["hotkeys"]["stopAll"] = json!("");
    config["hotkeys"]["nextPoint"] = json!("NoSuchGameHelperKey");
    fs::write(service.client.paths.config(), config.to_string()).unwrap();
    assert!(service.client.reload_hotkeys().is_err());
    assert_eq!(service.client.status().unwrap().hotkeys, 2);
    assert_eq!(service.probe(6), 1);
    assert_eq!(service.probe(10), 1);
}

struct Owner(HWND);

fn focus_test_window(target: HWND) {
    // 测试进程由后台终端启动，先把焦点交给私有窗口。
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    unsafe {
        let current = GetCurrentThreadId();
        let foreground = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let attached = foreground != 0
            && foreground != current
            && AttachThreadInput(current, foreground, true).as_bool();
        let _ = SetForegroundWindow(target);
        if attached {
            let _ = AttachThreadInput(current, foreground, false);
        }
    }
}

impl Owner {
    fn new() -> Self {
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("GameHelper private capture owner"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                80,
                80,
                420,
                180,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        Self(hwnd)
    }
    fn foreground(&self) {
        unsafe {
            let _ = SetForegroundWindow(self.0);
        }
        let until = Instant::now() + Duration::from_secs(2);
        while unsafe { GetForegroundWindow() } != self.0 {
            assert!(
                Instant::now() < until,
                "foreground permission unavailable for private capture owner"
            );
            std::thread::sleep(Duration::from_millis(20));
            unsafe {
                let _ = SetForegroundWindow(self.0);
            }
        }
    }
    fn id(&self) -> isize {
        self.0.0 as isize
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

#[test]
#[ignore = "uses an owned foreground window; run explicitly with --ignored --test-threads=1"]
fn capture_lease_renews_expires_and_restores_pause_without_config_or_cursor_changes() {
    let service = Service::start();
    let owner = Owner::new();
    owner.foreground();
    assert_eq!(service.probe(5), 2);
    let before_config = fs::read(service.client.paths.config()).unwrap();
    let before_cursor = fs::read(service.client.paths.cursor()).unwrap();
    service.client.capture_begin(owner.id()).unwrap();
    assert_eq!(service.probe(1), owner.id() as usize);
    assert!(service.client.run_route("Winner", 1, 1).is_err());
    service.client.reload().unwrap();
    assert_eq!(service.probe(1), owner.id() as usize);
    assert_eq!(service.probe(4), 2);
    assert_eq!(
        fs::read(service.client.paths.cursor()).unwrap(),
        before_cursor
    );
    std::thread::sleep(Duration::from_millis(1100));
    service.client.capture_renew(owner.id()).unwrap();
    service.client.capture_end(owner.id()).unwrap();
    assert_eq!(service.probe(1), 0);
    assert_eq!(service.probe(2), 0);
    assert_eq!(service.probe(3), 1, "set manual pause before another lease");
    service.client.capture_begin(owner.id()).unwrap();
    std::thread::sleep(Duration::from_millis(3300));
    assert_eq!(service.probe(1), 0, "heartbeat loss must expire the lease");
    assert_eq!(service.probe(2), 1, "expiry restores the previous pause");
    assert!(service.client.capture_renew(owner.id()).is_err());
    service.client.capture_begin(owner.id()).unwrap();
    let other = Owner::new();
    other.foreground();
    assert!(service.client.capture_renew(owner.id()).is_err());
    assert_eq!(
        service.probe(1),
        0,
        "foreground loss must release the lease"
    );
    owner.foreground();
    service.client.capture_begin(owner.id()).unwrap();
    drop(owner);
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(
        service.probe(1),
        0,
        "destroying the owner must release the lease"
    );
    assert_eq!(service.probe(2), 1);
    assert_eq!(
        fs::read(service.client.paths.config()).unwrap(),
        before_config
    );
    assert_eq!(
        game_helper_core::storage::read_cursor(&service.client.paths)
            .unwrap()
            .routes["Winner"]
            .next
            .as_ref()
            .unwrap()
            .index,
        2
    );
}
