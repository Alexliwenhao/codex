//! codex-win7-gui: native Win32 window front end for codex-win7-lite.
//!
//! Built with Rust 1.70 + static CRT and only Windows 7-compatible Win32 APIs
//! (user32 / gdi32 / kernel32), so it runs on Windows 7 SP1 x64 without any
//! runtime or GUI framework. The agent logic is shared with the CLI through
//! the `codex_win7_lite` library crate (`src/lib.rs`).
//!
//! UI thread: creates the window and all controls, handles button clicks and
//! worker events. Worker thread: runs `run_turn_with` (WinHTTP request + shell
//! tool) and posts `GuiEvent`s back with `PostMessageW`.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod win32;

use codex_win7_lite::strip_ansi;
use codex_win7_lite::system_message;
use codex_win7_lite::truncate;
use codex_win7_lite::run_turn_with;
use codex_win7_lite::Config;
use codex_win7_lite::TurnEvent;
use codex_win7_lite::VERSION;
use serde_json::Value;
use std::cell::Cell;
use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr;
use std::thread;
use win32::*;

const CLASS_NAME: &str = "CodexWin7GuiWindowClass";

const ID_INPUT: usize = 101;
const ID_SEND: usize = 102;
const ID_NEW_CHAT: usize = 103;
const ID_API_KEY: usize = 104;
const ID_MODEL: usize = 105;
const ID_BASE_URL: usize = 106;
const ID_WORKSPACE: usize = 107;
const ID_CHAT: usize = 108;
const ID_STATUS: usize = 109;
const ID_LABEL_API: usize = 110;
const ID_LABEL_MODEL: usize = 111;
const ID_LABEL_URL: usize = 112;
const ID_LABEL_WORKSPACE: usize = 113;

/// Posted by the input box subclass when Ctrl+Enter is pressed.
const WM_APP_SEND: UINT = WM_APP + 2;
/// Carries a boxed `GuiEvent` (in lParam) from the worker to the UI thread.
const WM_APP_EVENT: UINT = WM_APP + 1;

const STATUS_READY: &str = "就绪 - 按 Ctrl+Enter 发送，Enter 换行";

struct UiState {
    hwnd_main: HWND,
    hwnd_chat: HWND,
    hwnd_input: HWND,
    hwnd_send: HWND,
    hwnd_new_chat: HWND,
    hwnd_api_key: HWND,
    hwnd_model: HWND,
    hwnd_base_url: HWND,
    hwnd_workspace: HWND,
    hwnd_status: HWND,
    hwnd_label_api: HWND,
    hwnd_label_model: HWND,
    hwnd_label_url: HWND,
    hwnd_label_workspace: HWND,
    font_ui: HFONT,
    font_mono: HFONT,
    busy: bool,
    messages: Vec<Value>,
}

/// Events sent from the worker thread to the UI thread.
enum GuiEvent {
    AssistantText(String),
    ToolCommand(String),
    ToolResult(String),
    Done {
        messages: Vec<Value>,
    },
    Failed {
        error: String,
        messages: Vec<Value>,
    },
}

thread_local! {
    static UI: RefCell<Option<UiState>> = RefCell::new(None);
    // Plain `Cell`s used by window procedures that can be called re-entrantly
    // while `UI` is mutably borrowed (e.g. from inside SetFocus/MoveWindow).
    // They must never touch the `RefCell` above.
    static INPUT_OLD_PROC: Cell<isize> = Cell::new(0);
    static MAIN_HWND: Cell<usize> = Cell::new(0);
    static CHAT_HWND: Cell<usize> = Cell::new(0);
}

fn main() {
    unsafe {
        SetProcessDPIAware();
        let hinstance = GetModuleHandleW(ptr::null());
        let class_name = to_wide(CLASS_NAME);
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: wnd_proc,
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: ptr::null_mut(),
            hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW as *const u16),
            hbrBackground: (COLOR_BTNFACE + 1) as HBRUSH,
            lpszMenuName: ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        if RegisterClassW(&wc) == 0 {
            show_message_box(
                ptr::null_mut(),
                "无法注册窗口类，程序无法启动。",
                MB_OK | MB_ICONERROR,
            );
            return;
        }

        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let width = (screen_w - 120).clamp(760, 1180);
        let height = (screen_h - 120).clamp(560, 800);
        let x = (screen_w - width) / 2;
        let y = ((screen_h - height) / 2 - 10).max(0);
        let title = to_wide(&format!(
            "Codex Win7 图形版 {VERSION} - Windows 7 轻量编程助手"
        ));
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            x,
            y,
            width,
            height,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null_mut(),
        );
        if hwnd.is_null() {
            show_message_box(
                ptr::null_mut(),
                "无法创建主窗口，程序无法启动。",
                MB_OK | MB_ICONERROR,
            );
            return;
        }

        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

// ---------------------------------------------------------------------------
// Small Win32 helpers
// ---------------------------------------------------------------------------

fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn get_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as INT);
        if copied <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

fn set_text(hwnd: HWND, text: &str) {
    let wide = to_wide(text);
    unsafe {
        SetWindowTextW(hwnd, wide.as_ptr());
    }
}

fn show_message_box(hwnd: HWND, text: &str, flags: UINT) {
    let text_w = to_wide(text);
    let caption_w = to_wide(&format!("Codex Win7 图形版 {VERSION}"));
    unsafe {
        MessageBoxW(hwnd, text_w.as_ptr(), caption_w.as_ptr(), flags);
    }
}

fn apply_font(hwnd: HWND, font: HFONT) {
    unsafe {
        SendMessageW(hwnd, WM_SETFONT, font as usize, 1);
    }
}

fn enable_controls(state: &UiState) {
    unsafe {
        EnableWindow(state.hwnd_send, 1);
        EnableWindow(state.hwnd_new_chat, 1);
    }
}

fn set_status(state: &UiState, text: &str) {
    set_text(state.hwnd_status, text);
}

/// Append text to the read-only chat history (converting `\n` to `\r\n` for
/// EDIT controls, which expect CRLF line endings).
fn append_chat(state: &UiState, text: &str) {
    let normalized = text.replace('\r', "").replace('\n', "\r\n");
    let wide = to_wide(&normalized);
    unsafe {
        // SetWindowTextW would reset the control's default font; EM_SETSEL +
        // EM_REPLACESEL appends text while keeping the monospace chat font.
        SendMessageW(state.hwnd_chat, EM_SETSEL, usize::MAX, -1);
        SendMessageW(state.hwnd_chat, EM_REPLACESEL, 0, wide.as_ptr() as isize);
    }
}

fn welcome_text() -> String {
    format!(
        "欢迎使用 Codex Win7 图形版 {VERSION}\r\n\
         \r\n\
         1. 填写上方 API Key、模型、接口地址和工作目录，发送时会自动保存到\r\n\
         \x20  %USERPROFILE%\\.codex-lite\\config.ini\r\n\
         2. 在下方输入框输入任务，按 Ctrl+Enter 或点击“发送”。Enter 换行。\r\n\
         3. Codex 会在工作目录中通过 shell 工具执行 cmd.exe 命令来完成任务。\r\n\
         \r\n\
         提示：本程序没有沙箱，命令以当前用户权限执行，请只在可信环境中使用。\r\n\
         \r\n"
    )
}

fn create_control(
    class: &str,
    text: &str,
    style: DWORD,
    ex_style: DWORD,
    parent: HWND,
    id: usize,
    hinstance: HINSTANCE,
) -> HWND {
    let class_w = to_wide(class);
    let text_w = to_wide(text);
    unsafe {
        CreateWindowExW(
            ex_style,
            class_w.as_ptr(),
            text_w.as_ptr(),
            style,
            0,
            0,
            10,
            10,
            parent,
            id as HMENU,
            hinstance,
            ptr::null_mut(),
        )
    }
}

// ---------------------------------------------------------------------------
// Window creation and layout
// ---------------------------------------------------------------------------

unsafe fn create_ui(hwnd: HWND) -> bool {
    let hinstance = GetModuleHandleW(ptr::null());
    let config = Config::from_env();

    let face_ui = to_wide("Microsoft YaHei");
    let font_ui = CreateFontW(
        -16,
        0,
        0,
        0,
        FW_NORMAL,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        DEFAULT_QUALITY,
        DEFAULT_PITCH,
        face_ui.as_ptr(),
    );
    let face_mono = to_wide("Consolas");
    let font_mono = CreateFontW(
        -15,
        0,
        0,
        0,
        FW_NORMAL,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        DEFAULT_QUALITY,
        DEFAULT_PITCH,
        face_mono.as_ptr(),
    );

    let child = WS_CHILD | WS_VISIBLE;
    let edit_single = child | WS_BORDER | ES_AUTOHSCROLL | WS_TABSTOP;
    let edit_multi = child | WS_VSCROLL | ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN | WS_TABSTOP;

    let hwnd_label_api = create_control(
        "STATIC",
        "API Key:",
        child | SS_LEFT,
        0,
        hwnd,
        ID_LABEL_API,
        hinstance,
    );
    let hwnd_api_key = create_control(
        "EDIT",
        &config.api_key,
        edit_single | ES_PASSWORD,
        WS_EX_CLIENTEDGE,
        hwnd,
        ID_API_KEY,
        hinstance,
    );
    let hwnd_label_model = create_control(
        "STATIC",
        "模型:",
        child | SS_LEFT,
        0,
        hwnd,
        ID_LABEL_MODEL,
        hinstance,
    );
    let hwnd_model = create_control(
        "EDIT",
        &config.model,
        edit_single,
        WS_EX_CLIENTEDGE,
        hwnd,
        ID_MODEL,
        hinstance,
    );
    let hwnd_label_url = create_control(
        "STATIC",
        "接口地址:",
        child | SS_LEFT,
        0,
        hwnd,
        ID_LABEL_URL,
        hinstance,
    );
    let hwnd_base_url = create_control(
        "EDIT",
        &config.base_url,
        edit_single,
        WS_EX_CLIENTEDGE,
        hwnd,
        ID_BASE_URL,
        hinstance,
    );
    let hwnd_label_workspace = create_control(
        "STATIC",
        "工作目录:",
        child | SS_LEFT,
        0,
        hwnd,
        ID_LABEL_WORKSPACE,
        hinstance,
    );
    let workspace_text = config.cwd.display().to_string();
    let hwnd_workspace = create_control(
        "EDIT",
        &workspace_text,
        edit_single,
        WS_EX_CLIENTEDGE,
        hwnd,
        ID_WORKSPACE,
        hinstance,
    );

    let hwnd_chat = create_control(
        "EDIT",
        "",
        child | WS_VSCROLL | ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY | ES_NOHIDESEL,
        WS_EX_CLIENTEDGE,
        hwnd,
        ID_CHAT,
        hinstance,
    );
    let hwnd_status = create_control(
        "STATIC",
        STATUS_READY,
        child | SS_LEFT,
        0,
        hwnd,
        ID_STATUS,
        hinstance,
    );
    let hwnd_input = create_control(
        "EDIT",
        "",
        edit_multi,
        WS_EX_CLIENTEDGE,
        hwnd,
        ID_INPUT,
        hinstance,
    );
    let hwnd_new_chat = create_control(
        "BUTTON",
        "新对话",
        child | WS_TABSTOP | 0x0000_0000,
        0,
        hwnd,
        ID_NEW_CHAT,
        hinstance,
    );
    let hwnd_send = create_control(
        "BUTTON",
        "发送 (Ctrl+Enter)",
        child | WS_TABSTOP,
        0,
        hwnd,
        ID_SEND,
        hinstance,
    );

    if hwnd_chat.is_null()
        || hwnd_input.is_null()
        || hwnd_send.is_null()
        || hwnd_new_chat.is_null()
        || hwnd_api_key.is_null()
        || hwnd_model.is_null()
        || hwnd_base_url.is_null()
        || hwnd_workspace.is_null()
        || hwnd_status.is_null()
    {
        return false;
    }

    apply_font(hwnd_label_api, font_ui);
    apply_font(hwnd_label_model, font_ui);
    apply_font(hwnd_label_url, font_ui);
    apply_font(hwnd_label_workspace, font_ui);
    apply_font(hwnd_api_key, font_ui);
    apply_font(hwnd_model, font_ui);
    apply_font(hwnd_base_url, font_ui);
    apply_font(hwnd_workspace, font_ui);
    apply_font(hwnd_status, font_ui);
    apply_font(hwnd_new_chat, font_ui);
    apply_font(hwnd_send, font_ui);
    apply_font(hwnd_chat, font_mono);
    apply_font(hwnd_input, font_mono);

    // Subclass the input box so Ctrl+Enter triggers Send. Plain Enter keeps
    // inserting a newline because the edit has ES_MULTILINE | ES_WANTRETURN.
    let old_proc = SetWindowLongPtrW(hwnd_input, GWLP_WNDPROC, input_subclass_proc as usize as isize);
    INPUT_OLD_PROC.with(|cell| cell.set(old_proc));
    MAIN_HWND.with(|cell| cell.set(hwnd as usize));
    CHAT_HWND.with(|cell| cell.set(hwnd_chat as usize));

    let mut state = UiState {
        hwnd_main: hwnd,
        hwnd_chat,
        hwnd_input,
        hwnd_send,
        hwnd_new_chat,
        hwnd_api_key,
        hwnd_model,
        hwnd_base_url,
        hwnd_workspace,
        hwnd_status,
        hwnd_label_api,
        hwnd_label_model,
        hwnd_label_url,
        hwnd_label_workspace,
        font_ui,
        font_mono,
        busy: false,
        messages: vec![system_message(&config.cwd)],
    };
    append_chat(&state, &welcome_text());
    layout(&mut state);

    UI.with(|cell| {
        *cell.borrow_mut() = Some(state);
    });
    SetFocus(hwnd_input);
    true
}

fn layout(state: &mut UiState) {
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    unsafe {
        GetClientRect(state.hwnd_main, &mut rc);
    }
    let width = rc.right - rc.left;
    let height = rc.bottom - rc.top;
    if width <= 0 || height <= 0 {
        return;
    }

    let margin = 12;
    let label_w = 68;
    let edit_h = 24;
    let row1_y = 12;
    let row2_y = row1_y + edit_h + 8;
    let label_dy = 3;

    unsafe {
        // Row 1: API Key | Model | Base URL
        let api_x = margin;
        let api_edit_x = api_x + label_w;
        let api_edit_w = 230;
        let model_lbl_x = api_edit_x + api_edit_w + 12;
        let model_lbl_w = 52;
        let model_edit_x = model_lbl_x + model_lbl_w;
        let model_edit_w = 150;
        let url_lbl_x = model_edit_x + model_edit_w + 12;
        let url_lbl_w = 68;
        let url_edit_x = url_lbl_x + url_lbl_w;
        let url_edit_w = (width - margin - url_edit_x).max(100);

        MoveWindow(state.hwnd_label_api, api_x, row1_y + label_dy, label_w, 18, 1);
        MoveWindow(state.hwnd_api_key, api_edit_x, row1_y, api_edit_w, edit_h, 1);
        MoveWindow(state.hwnd_label_model, model_lbl_x, row1_y + label_dy, model_lbl_w, 18, 1);
        MoveWindow(state.hwnd_model, model_edit_x, row1_y, model_edit_w, edit_h, 1);
        MoveWindow(state.hwnd_label_url, url_lbl_x, row1_y + label_dy, url_lbl_w, 18, 1);
        MoveWindow(state.hwnd_base_url, url_edit_x, row1_y, url_edit_w, edit_h, 1);

        // Row 2: Workspace
        MoveWindow(state.hwnd_label_workspace, margin, row2_y + label_dy, label_w, 18, 1);
        MoveWindow(
            state.hwnd_workspace,
            margin + label_w,
            row2_y,
            width - 2 * margin - label_w,
            edit_h,
            1,
        );

        // Chat history + status line.
        let chat_top = 98;
        let status_y = chat_top - 24;
        let button_h = 30;
        let input_h = 84;
        let gap = 8;
        let input_top = height - margin - button_h - gap - input_h;
        let chat_h = (input_top - gap - chat_top).max(60);

        MoveWindow(state.hwnd_status, margin, status_y, width - 2 * margin, 18, 1);
        MoveWindow(
            state.hwnd_chat,
            margin,
            chat_top,
            width - 2 * margin,
            chat_h,
            1,
        );
        MoveWindow(
            state.hwnd_input,
            margin,
            input_top,
            width - 2 * margin,
            input_h,
            1,
        );

        // Buttons below the input box, right aligned.
        let send_w = 150;
        let new_w = 96;
        let send_x = width - margin - send_w;
        let new_x = send_x - 8 - new_w;
        let button_y = input_top + input_h + gap;
        MoveWindow(state.hwnd_new_chat, new_x, button_y, new_w, button_h, 1);
        MoveWindow(state.hwnd_send, send_x, button_y, send_w, button_h, 1);
    }
}

// ---------------------------------------------------------------------------
// Actions on the UI thread
// ---------------------------------------------------------------------------

fn new_chat(state: &mut UiState) {
    if state.busy {
        return;
    }
    let workspace = get_text(state.hwnd_workspace).trim().to_string();
    let cwd = PathBuf::from(&workspace);
    let cwd = if cwd.is_dir() {
        cwd
    } else {
        Config::from_env().cwd
    };
    state.messages = vec![system_message(&cwd)];
    // Select all + EM_REPLACESEL clears the text without resetting the font.
    unsafe {
        SendMessageW(state.hwnd_chat, EM_SETSEL, 0, -1);
        let empty = to_wide("");
        SendMessageW(state.hwnd_chat, EM_REPLACESEL, 0, empty.as_ptr() as isize);
    }
    append_chat(state, &welcome_text());
    set_status(state, STATUS_READY);
    unsafe {
        SetFocus(state.hwnd_input);
    }
}

fn send_current_input(state: &mut UiState) {
    if state.busy {
        return;
    }

    let api_key = get_text(state.hwnd_api_key).trim().to_string();
    let base_url = get_text(state.hwnd_base_url).trim().to_string();
    let model = get_text(state.hwnd_model).trim().to_string();
    let workspace = get_text(state.hwnd_workspace).trim().to_string();
    let prompt = get_text(state.hwnd_input).trim().to_string();

    if prompt.is_empty() {
        set_status(state, "请输入任务内容");
        unsafe {
            SetFocus(state.hwnd_input);
        }
        return;
    }
    if base_url.is_empty() {
        show_message_box(
            state.hwnd_main,
            "接口地址不能为空。\n例如：https://api.openai.com/v1 或 http://127.0.0.1:1234/v1",
            MB_OK | MB_ICONWARNING,
        );
        return;
    }
    if model.is_empty() {
        show_message_box(state.hwnd_main, "模型名称不能为空。", MB_OK | MB_ICONWARNING);
        return;
    }
    let cwd = PathBuf::from(&workspace);
    if !cwd.is_dir() {
        show_message_box(
            state.hwnd_main,
            &format!("工作目录不存在：\n{workspace}\n\n请填写一个已存在的文件夹路径。"),
            MB_OK | MB_ICONWARNING,
        );
        return;
    }

    let config = Config {
        api_key,
        base_url,
        model,
        max_turns: Config::from_env().max_turns,
        cwd,
    };
    let save_error = config.save().err();

    set_text(state.hwnd_input, "");
    append_chat(state, &format!("你: {prompt}\n\n"));

    state.busy = true;
    unsafe {
        EnableWindow(state.hwnd_send, 0);
        EnableWindow(state.hwnd_new_chat, 0);
        SetFocus(state.hwnd_chat);
    }
    match save_error {
        Some(error) => set_status(state, &format!("正在请求模型... (配置保存失败: {error})")),
        None => set_status(state, "正在请求模型... (请稍候)"),
    }

    let messages = state.messages.clone();
    let hwnd_main = state.hwnd_main as usize;
    thread::spawn(move || {
        run_worker(hwnd_main, config, messages, prompt);
    });
}

fn handle_worker_event(lparam: LPARAM) {
    let event = unsafe { Box::from_raw(lparam as *mut GuiEvent) };
    UI.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(state) = guard.as_mut() else {
            return;
        };
        match *event {
            GuiEvent::AssistantText(text) => {
                append_chat(state, &format!("Codex:\n{text}\n\n"));
                if state.busy {
                    set_status(state, "正在继续...");
                }
            }
            GuiEvent::ToolCommand(command) => {
                append_chat(state, &format!("[命令] {command}\n"));
                set_status(state, "正在执行命令...");
            }
            GuiEvent::ToolResult(result) => {
                let shown = truncate(&strip_ansi(&result), 4000);
                append_chat(state, &format!("[输出]\n{shown}\n\n"));
            }
            GuiEvent::Done { messages } => {
                state.messages = messages;
                state.busy = false;
                enable_controls(state);
                set_status(state, STATUS_READY);
            }
            GuiEvent::Failed { error, messages } => {
                if !messages.is_empty() {
                    state.messages = messages;
                }
                append_chat(state, &format!("[错误] {error}\n\n"));
                state.busy = false;
                enable_controls(state);
                set_status(state, "请求失败，详情见聊天记录");
            }
        }
    });
}

/// Runs on a worker thread: never touches HWNDs directly, only posts events.
fn run_worker(hwnd_main: usize, config: Config, messages: Vec<Value>, prompt: String) {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let mut msgs = messages;
        let result = run_turn_with(&config, &mut msgs, &prompt, |event| match event {
            TurnEvent::AssistantText(text) => {
                post_event(hwnd_main, GuiEvent::AssistantText(strip_ansi(&text)));
            }
            TurnEvent::ToolCommand(command) => {
                post_event(hwnd_main, GuiEvent::ToolCommand(command));
            }
            TurnEvent::ToolResult(result) => {
                post_event(hwnd_main, GuiEvent::ToolResult(result));
            }
        });
        (result, msgs)
    }));

    match outcome {
        Ok((Ok(()), msgs)) => post_event(hwnd_main, GuiEvent::Done { messages: msgs }),
        Ok((Err(error), msgs)) => post_event(hwnd_main, GuiEvent::Failed { error, messages: msgs }),
        Err(_) => post_event(
            hwnd_main,
            GuiEvent::Failed {
                error: "内部错误（工作线程崩溃）".to_string(),
                messages: Vec::new(),
            },
        ),
    }
}

fn post_event(hwnd_main: usize, event: GuiEvent) {
    let ptr = Box::into_raw(Box::new(event));
    let posted = unsafe { PostMessageW(hwnd_main as HWND, WM_APP_EVENT, 0, ptr as LPARAM) };
    if posted == 0 {
        // The window is already gone; reclaim the boxed event.
        unsafe {
            drop(Box::from_raw(ptr));
        }
    }
}

// ---------------------------------------------------------------------------
// Window procedures
// ---------------------------------------------------------------------------

unsafe extern "system" fn input_subclass_proc(
    hwnd: HWND,
    msg: UINT,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_KEYDOWN && wparam == VK_RETURN as WPARAM {
        let ctrl_down = GetKeyState(VK_CONTROL) < 0;
        if ctrl_down {
            let main = MAIN_HWND.with(|cell| cell.get());
            if main != 0 {
                PostMessageW(main as HWND, WM_APP_SEND, 0, 0);
            }
            return 0;
        }
    }
    let old_proc = INPUT_OLD_PROC.with(|cell| cell.get());
    if old_proc != 0 {
        CallWindowProcW(old_proc, hwnd, msg, wparam, lparam)
    } else {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: UINT,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            if create_ui(hwnd) {
                0
            } else {
                show_message_box(hwnd, "无法创建界面控件。", MB_OK | MB_ICONERROR);
                -1
            }
        }
        WM_SIZE => {
            UI.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    layout(state);
                }
            });
            0
        }
        WM_SETFOCUS => {
            UI.with(|cell| {
                if let Some(state) = cell.borrow().as_ref() {
                    SetFocus(state.hwnd_input);
                }
            });
            0
        }
        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as usize;
            let code = ((wparam >> 16) & 0xFFFF) as u32;
            if code == BN_CLICKED {
                UI.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        match id {
                            ID_SEND => send_current_input(state),
                            ID_NEW_CHAT => new_chat(state),
                            _ => {}
                        }
                    }
                });
            }
            0
        }
        WM_APP_SEND => {
            UI.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    send_current_input(state);
                }
            });
            0
        }
        WM_APP_EVENT => {
            handle_worker_event(lparam);
            0
        }
        WM_CTLCOLORSTATIC => {
            let hdc = wparam as HDC;
            let is_chat = (lparam as usize) == CHAT_HWND.with(|cell| cell.get());
            if is_chat {
                SetBkColor(hdc, GetSysColor(COLOR_WINDOW));
                GetSysColorBrush(COLOR_WINDOW) as LRESULT
            } else {
                SetBkMode(hdc, 1); // TRANSPARENT
                GetSysColorBrush(COLOR_BTNFACE) as LRESULT
            }
        }
        WM_DESTROY => {
            UI.with(|cell| {
                if let Some(state) = cell.borrow_mut().take() {
                    DeleteObject(state.font_ui as HGDIOBJ);
                    DeleteObject(state.font_mono as HGDIOBJ);
                }
            });
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
