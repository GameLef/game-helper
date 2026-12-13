#Requires AutoHotkey v2.0
; ============================================================
; executor.ahk - 共享执行库（runner.ahk / daemon.ahk 共用）
; 职责：窗口定位、归一化坐标回放、急停、日志
; 坐标系：0~1 归一化、相对目标窗口客户区
; ============================================================

global EXE_StopFlag := false        ; 急停标志
global EXE_Running := false         ; 是否正在执行路线（防重入）
global EXE_LogFile := ""            ; 当前日志文件
global EXE_HotkeyTick := 0          ; 热键触发时刻（用于延迟统计）

; ---------- 基础设置 ----------
EXE_Setup(baseDir) {
    global EXE_LogFile
    ; Per-Monitor DPI Aware，避免高 DPI 缩放下坐标错位
    try DllCall("Shcore\SetProcessDpiAwareness", "uint", 2)
    try DllCall("User32\SetProcessDPIAware")
    CoordMode("Mouse", "Screen")
    SendMode("Input")
    SetStoreCapsLockMode(false)

    logDir := baseDir "\logs"
    DirCreate(logDir)
    EXE_LogFile := logDir "\run_" FormatTime(A_Now, "yyyyMMdd_HHmmss") ".log"
}

; ---------- 日志 ----------
EXE_Log(msg) {
    if (EXE_LogFile = "")
        return
    line := FormatTime(A_Now, "yyyy-MM-dd HH:mm:ss") " | " msg "`n"
    ; 查看日志时的短暂文件占用不应中断已经开始的输入或改变单步游标。
    try {
        FileAppend(line, EXE_LogFile, "UTF-8")
    } catch OSError as e {
        if e.Number = 32 {
            Sleep(5)
            try {
                FileAppend(line, EXE_LogFile, "UTF-8")
                return
            }
        }
        OutputDebug(line)
    }
}

; ---------- 可中断等待：急停时提前返回 ----------
EXE_Sleep(ms) {
    end := A_TickCount + ms
    while (A_TickCount < end) {
        if (EXE_StopFlag)
            return
        Sleep(Min(50, end - A_TickCount))
    }
}

; ---------- 按目标标识查找窗口 ----------
; target: Map/Obj，含 process / windowClass / title（至少一个非空）
; 返回 hwnd；找不到返回 0
EXE_FindTargetWindow(target) {
    list := 0
    proc := EXE_GetStr(target, "process")
    cls := EXE_GetStr(target, "windowClass")
    title := EXE_GetStr(target, "title")
    if (proc != "") {
        list := WinGetList("ahk_exe " proc)
    } else if (cls != "") {
        list := WinGetList("ahk_class " cls)
    } else if (title != "") {
        SetTitleMatchMode(2)
        list := WinGetList(title)
    } else {
        return 0
    }
    ; 取第一个可见窗口
    for hwnd in list {
        if (WinExist("ahk_id " hwnd) && DllCall("IsWindowVisible", "ptr", hwnd))
            return hwnd
    }
    return 0
}

; 安全读取字符串字段（Map 或 Obj 兼容）
EXE_GetStr(obj, key) {
    try {
        if (obj is Map)
            return obj.Has(key) && obj[key] != "" ? String(obj[key]) : ""
        return obj.HasOwnProp(key) && obj.%key% != "" ? String(obj.%key%) : ""
    }
    return ""
}

; ---------- 归一化坐标 → 屏幕物理坐标 ----------
; client: {x, y, w, h}（客户区屏幕坐标）
EXE_ToScreen(normPair, client, jitter := 0) {
    px := Round(normPair[1] * (client.w - 1))
    py := Round(normPair[2] * (client.h - 1))
    if (jitter > 0) {
        px += Random(-jitter, jitter)
        py += Random(-jitter, jitter)
    }
    return { x: client.x + px, y: client.y + py }
}

; ---------- 主入口：执行路线 ----------
; route: 解析自 _cache JSON 的对象
; startAt: 从第几个点位开始（1-based，0=全部）
; only: 仅执行第几个点位（1-based，0=不启用）
; 返回 true/false
EXE_RunRoute(route, startAt := 1, only := 0) {
    global EXE_Running, EXE_StopFlag
    if (EXE_Running) {
        EXE_Log("IGNORE: 已有路线在执行中，忽略本次触发")
        return false
    }
    EXE_Running := true
    EXE_StopFlag := false
    firstAction := true
    heldKeys := Map()
    ok := false
    try {
        target := route["target"]
        name := EXE_GetStr(route, "name")
        ; 全禁用的点位作为空步骤完成，保留前台窗口与单步游标语义。
        if only > 0 && route["points"][only]["operations"].Length = 0 {
            EXE_Log("POINT #" only " 无启用动作")
            return true
        }
        hwnd := EXE_FindTargetWindow(target)
        if (!hwnd) {
            EXE_Log("ERROR: 找不到目标窗口 route=" name)
            ToolTip("game_helper: 找不到目标窗口（" name "）")
            SetTimer(() => ToolTip(), -3000)
            return false
        }
        ; 激活目标窗口并等待就绪
        WinActivate("ahk_id " hwnd)
        if !WinWaitActive("ahk_id " hwnd, , 3) {
            EXE_Log("ERROR: 目标窗口无法前置 hwnd=" hwnd)
            return false
        }
        WinGetClientPos(&cx, &cy, &cw, &ch, "ahk_id " hwnd)
        client := { x: cx, y: cy, w: cw, h: ch }
        EXE_Log("START route=" name " hwnd=" hwnd " client=" client.w "x" client.h " startAt=" startAt " only=" only)

        points := route["points"]
        total := points.Length
        idx := 0
        for pt in points {
            idx++
            if (only > 0 && only != idx)
                continue
            if (only = 0 && startAt > 1 && idx < startAt)
                continue
            if (EXE_StopFlag) {
                EXE_Log("STOP at point#" idx "（急停触发）")
                break
            }
            ptName := EXE_GetStr(pt, "name")
            EXE_Log("POINT #" idx " id=" pt["id"] " name=" ptName)
            ; 点位仅组织操作序列；位置由 click.pos / drag.from / drag.to 决定
            ops := pt.Has("operations") ? pt["operations"] : []
            j := 0
            for op in ops {
                j++
                if (EXE_StopFlag) {
                    EXE_Log("STOP at point#" idx " op#" j "（急停触发）")
                    break 2
                }
                t0 := A_TickCount
                EXE_ExecuteOp(op, client, heldKeys)
                if (firstAction && EXE_HotkeyTick > 0) {
                    EXE_Log("LATENCY hotkey->first action = " (t0 - EXE_HotkeyTick) " ms")
                    firstAction := false
                }
            }
        }
        ok := !EXE_StopFlag
    } catch as e {
        EXE_Log("EXCEPTION: " e.Message " @ " e.What " line " e.Line)
        ok := false
    } finally {
        for _, key in heldKeys {
            try {
                Send("{Blind}{" key " up}")
                EXE_Log("  op key {" key " up}（结束清理）")
            } catch as e {
                ok := false
                EXE_Log("ERROR: 清理按键 " key " 失败 " e.Message)
            }
        }
        EXE_Running := false
        EXE_StopFlag := false
    }
    EXE_Log("DONE " (ok ? "(ok)" : "(aborted)"))
    return ok
}

; 同一个键的别名使用相同的标识，区分左右修饰键和扩展键。
EXE_KeyIdentity(key) {
    scanCode := GetKeySC(key)
    if scanCode
        return "sc" scanCode
    virtualKey := GetKeyVK(key)
    return virtualKey ? "vk" virtualKey : StrLower(key)
}

EXE_ReleaseKey(key, identity, heldKeys) {
    Send("{Blind}{" heldKeys.Get(identity, key) " up}")
    if heldKeys.Has(identity)
        heldKeys.Delete(identity)
}

; ---------- 单个操作执行 ----------
EXE_ExecuteOp(op, client, heldKeys) {
    t := op["type"]
    jitter := op.Has("jitter") ? Integer(op["jitter"]) : 0

    switch t {
        case "click":
            pos := EXE_ToScreen(op["pos"], client, jitter)
            btn := op.Has("button") ? op["button"] : "left"
            clicks := op.Has("clicks") ? Integer(op["clicks"]) : 1
            MouseClick(btn, pos.x, pos.y, clicks)
            EXE_Log("  op click " btn " @ " pos.x "," pos.y " x" clicks)
        case "key":
            key := op["key"]
            identity := EXE_KeyIdentity(key)
            if op.Has("up") && op["up"] = true {
                EXE_ReleaseKey(key, identity, heldKeys)
                EXE_Log("  op key {" key " up}")
            } else if !heldKeys.Has(identity) {
                heldKeys[identity] := key
                Send("{Blind}{" key " down}")
                EXE_Log("  op key {" key " down}")
            }
        case "tap":
            key := op["key"]
            if heldKeys.Has(EXE_KeyIdentity(key)) {
                EXE_Log("  op tap {" key "}（已按住）")
            } else {
                Send((heldKeys.Count ? "{Blind}" : "") "{" key "}")
                EXE_Log("  op tap {" key "}")
            }
        case "press":
            key := op["key"]
            identity := EXE_KeyIdentity(key)
            ms := Integer(op["ms"])
            if heldKeys.Has(identity) {
                EXE_Sleep(ms)
            } else {
                heldKeys[identity] := key
                Send("{Blind}{" key " down}")
                EXE_Sleep(ms)
                EXE_ReleaseKey(key, identity, heldKeys)
            }
            EXE_Log("  op press {" key "} " ms "ms")
        case "wheel":
            d := Integer(op["delta"])
            n := Abs(d)
            which := d > 0 ? "WheelUp" : "WheelDown"
            MouseClick(which,,, n)
            EXE_Log("  op wheel " d)
        case "drag":
            from := EXE_ToScreen(op["from"], client, jitter)
            to := EXE_ToScreen(op["to"], client, jitter)
            dur := op.Has("duration") ? Integer(op["duration"]) : 200
            MouseMove(from.x, from.y)
            Click("Down")
            ; 插值移动，模拟拖拽轨迹
            steps := Max(10, Round(dur / 15))
            dx := (to.x - from.x) / steps, dy := (to.y - from.y) / steps
            Loop steps {
                if (EXE_StopFlag)
                    break
                MouseMove(from.x + dx * A_Index, from.y + dy * A_Index, 0)
                EXE_Sleep(Round(dur / steps))
            }
            Click("Up")
            EXE_Log("  op drag " from.x "," from.y " -> " to.x "," to.y)
        case "drag_native":
            EXE_DragNative(op, client, jitter)
        case "wait":
            ms := Integer(op["ms"])
            EXE_Log("  op wait " ms "ms")
            EXE_Sleep(ms)
        default:
            EXE_Log("  op UNKNOWN type: " t)
    }
}

; ---------- 原生拖动：预拖动与主移动共用一次按下/松开 ----------
EXE_DragNative(op, client, jitter := 0) {
    from := EXE_ToScreen(op["from"], client, jitter)
    to := EXE_ToScreen(op["to"], client, jitter)
    speed := op.Has("speed") ? Integer(op["speed"]) : 2
    distance := op.Has("pre_drag_distance") ? Integer(op["pre_drag_distance"]) : 16
    preSpeed := op.Has("pre_drag_speed") ? Integer(op["pre_drag_speed"]) : 10
    delay := op.Has("pre_drag_delay") ? Integer(op["pre_drag_delay"]) : 80
    dx := to.x - from.x, dy := to.y - from.y
    length := Sqrt(dx * dx + dy * dy)
    pre := from
    if (distance > 0 && length > 0) {
        ratio := Min(distance / length, 1)
        pre := {x: Round(from.x + dx * ratio), y: Round(from.y + dy * ratio)}
    }
    previousMode := A_SendMode
    held := false
    stage := "start"
    EXE_Log("  op drag_native " from.x "," from.y " -> " to.x "," to.y " speed=" speed
        " pre_drag_distance=" distance " pre_drag_speed=" preSpeed " pre_drag_delay=" delay
        " pre=" pre.x "," pre.y)
    try {
        ; Input ignores MouseMove speed; predrag must also use Event at speed 0.
        SendMode("Event")
        if (EXE_StopFlag)
            return
        MouseMove(from.x, from.y, 0)
        if (EXE_StopFlag)
            return
        held := true
        Click("Down")
        if (EXE_StopFlag)
            return
        if (distance > 0 && length > 0) {
            stage := "press_wait"
            EXE_Log("    drag_native stage=" stage)
            EXE_Sleep(50)
            if (EXE_StopFlag)
                return
            stage := "pre_move"
            EXE_Log("    drag_native stage=" stage)
            MouseMove(pre.x, pre.y, preSpeed)
            if (EXE_StopFlag)
                return
            stage := "pre_wait"
            EXE_Log("    drag_native stage=" stage)
            EXE_Sleep(delay)
            if (EXE_StopFlag)
                return
        }
        if (pre.x != to.x || pre.y != to.y) {
            stage := "main_move"
            EXE_Log("    drag_native stage=" stage)
            ; Each native move returns before stop can skip the next stage.
            MouseMove(to.x, to.y, speed)
            if (EXE_StopFlag)
                return
        }
        stage := "complete"
    } finally {
        try {
            if (held)
                Click("Up")
        } finally {
            SendMode(previousMode)
            EXE_Log("    drag_native " (EXE_StopFlag ? "stopped" : stage = "complete" ? "completed" : "incomplete") " stage=" stage)
        }
    }
}

; ---------- 急停热键回调 ----------
EXE_StopAllHandler(*) {
    global EXE_StopFlag
    EXE_StopFlag := true
    EXE_Log("HOTKEY stop-all triggered")
    ToolTip("game_helper: 已触发急停")
    SetTimer(() => ToolTip(), -1500)
}
