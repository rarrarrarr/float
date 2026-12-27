//! float's hidden window, which is how Windows tells it about locks, sign-outs and
//! timers, and other small dealings with Windows.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::error::Error;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, GetLastError, HWND, LPARAM, LRESULT,
    WAIT_OBJECT_0, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW,
};
use windows_sys::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK,
    WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW, WTSRegisterSessionNotification,
    WTSSessionInfoEx,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, OpenProcess, PROCESS_SYNCHRONIZE, SetProcessShutdownParameters,
    WaitForSingleObject,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, GetDpiForWindow,
    GetSystemMetricsForDpi, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW, GetMessageW,
    GetWindowThreadProcessId, KillTimer, MB_ICONINFORMATION, MB_SETFOREGROUND, MSG, MessageBoxW,
    PostMessageW, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SW_SHOWNORMAL, SetTimer,
    TranslateMessage, WM_APP, WM_CLOSE, WM_ENDSESSION, WM_QUERYENDSESSION, WM_TIMER,
    WM_WTSSESSION_CHANGE, WNDCLASSW, WS_EX_TOOLWINDOW, WS_OVERLAPPED, WTS_SESSION_LOCK,
    WTS_SESSION_UNLOCK,
};
use windows_sys::core::w;

use crate::app::App;
use crate::control::{CAST_STOP_SECS, Event};
use crate::tray::Command;

const NAME: *const u16 = w!("float");

/// What the window passes on to the app.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Event(Event),
    Command(Command),
    // These have the number of the run they're about, because another one may have
    // started by the time they arrive.
    ServerReady { run: usize },
    ServerChecked { run: usize, answered: bool },
    ServerExited { run: usize, code: i32 },
    CastExited { run: usize, code: i32 },
    TvChecked { cast_run: usize, on: bool },
    AddIcon,
    CheckCast,
    CheckTv,
    CheckServer,
    SessionEnding,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Timer {
    RetryServer = 1,
    StopTick,
    AddIcon,
    ServerSlow,
    CheckCast,
    CheckServer,
    CheckTv,
}

const ON_COMMAND: u32 = WM_APP;
const ON_SERVER_READY: u32 = WM_APP + 1;
const ON_SERVER_EXITED: u32 = WM_APP + 2;
const ON_CAST_EXITED: u32 = WM_APP + 3;
const ON_SERVER_CHECKED: u32 = WM_APP + 4;
const ON_TV_TURNED_OFF: u32 = WM_APP + 5;
const ON_TV_CHECKED: u32 = WM_APP + 6;

/// The hidden window. A number and not a pointer, so that other threads can post to it.
#[derive(Clone, Copy)]
pub struct Window(isize);

impl Window {
    pub fn post_command(self, command: Command) {
        self.post(ON_COMMAND, command as usize, 0);
    }

    pub fn post_server_ready(self, run: usize) {
        self.post(ON_SERVER_READY, run, 0);
    }

    pub fn post_server_checked(self, run: usize, answered: bool) {
        self.post(ON_SERVER_CHECKED, run, answered.into());
    }

    pub fn post_server_exited(self, run: usize, code: i32) {
        self.post(ON_SERVER_EXITED, run, code);
    }

    pub fn post_cast_exited(self, run: usize, code: i32) {
        self.post(ON_CAST_EXITED, run, code);
    }

    pub fn post_tv_turned_off(self) {
        self.post(ON_TV_TURNED_OFF, 0, 0);
    }

    pub fn post_tv_checked(self, cast_run: usize, on: bool) {
        self.post(ON_TV_CHECKED, cast_run, on.into());
    }

    fn post(self, id: u32, wparam: usize, lparam: i32) {
        unsafe { PostMessageW(self.0 as HWND, id, wparam, lparam as isize) };
    }

    pub fn set_timer(self, timer: Timer, millis: u32) {
        unsafe { SetTimer(self.0 as HWND, timer as usize, millis, None) };
    }

    pub fn stop_timer(self, timer: Timer) {
        unsafe { KillTimer(self.0 as HWND, timer as usize) };
    }
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static MESSAGES: RefCell<VecDeque<Message>> = const { RefCell::new(VecDeque::new()) };
}

/// Windows can call the window again while the app is busy, such as while it changes the
/// icon. Those messages wait here until it's done.
fn deliver(message: Message) {
    MESSAGES.with_borrow_mut(|messages| messages.push_back(message));
    APP.with(|app| {
        let Ok(mut app) = app.try_borrow_mut() else {
            return;
        };
        let Some(app) = app.as_mut() else { return };
        while let Some(message) = MESSAGES.with_borrow_mut(VecDeque::pop_front) {
            app.handle(message);
        }
    });
}

/// Explorer sends this when it has a new taskbar, which has none of the old icons, and when
/// the scale of the main screen changes.
pub fn taskbar_created() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    *ID.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

/// How wide the taskbar's icons are now. `GetSystemMetrics` would go by the scale that the
/// screen had when float started.
pub fn tray_icon_size() -> u32 {
    let size = unsafe {
        let dpi = match GetDpiForWindow(FindWindowW(w!("Shell_TrayWnd"), null())) {
            0 => GetDpiForSystem(), // There's no taskbar yet.
            dpi => dpi,
        };
        GetSystemMetricsForDpi(SM_CXSMICON, dpi)
    };
    size.clamp(16, 64) as u32
}

fn to_message(id: u32, wparam: WPARAM, lparam: LPARAM) -> Option<Message> {
    let (run, code) = (wparam, lparam as i32);
    Some(match id {
        ON_COMMAND => Message::Command(Command::from_number(wparam)?),
        ON_SERVER_READY => Message::ServerReady { run },
        ON_SERVER_CHECKED => Message::ServerChecked {
            run,
            answered: code != 0,
        },
        ON_SERVER_EXITED => Message::ServerExited { run, code },
        ON_CAST_EXITED => Message::CastExited { run, code },
        ON_TV_TURNED_OFF => Message::Event(Event::TvTurnedOff),
        ON_TV_CHECKED => Message::TvChecked {
            cast_run: run,
            on: code != 0,
        },
        WM_WTSSESSION_CHANGE => match wparam as u32 {
            WTS_SESSION_LOCK => Message::Event(Event::Locked),
            WTS_SESSION_UNLOCK => Message::Event(Event::Unlocked),
            _ => return None,
        },
        WM_TIMER if wparam == Timer::RetryServer as usize => Message::Event(Event::ServerRetryDue),
        WM_TIMER if wparam == Timer::StopTick as usize => Message::Event(Event::StopTick),
        WM_TIMER if wparam == Timer::AddIcon as usize => Message::AddIcon,
        WM_TIMER if wparam == Timer::ServerSlow as usize => Message::Event(Event::ServerSlow),
        WM_TIMER if wparam == Timer::CheckCast as usize => Message::CheckCast,
        WM_TIMER if wparam == Timer::CheckServer as usize => Message::CheckServer,
        WM_TIMER if wparam == Timer::CheckTv as usize => Message::CheckTv,
        // This is how `taskkill` without /F asks.
        WM_CLOSE => Message::Command(Command::Quit),
        // With 0, something stopped the sign-out.
        WM_ENDSESSION if wparam != 0 => Message::SessionEnding,
        _ => return None,
    })
}

unsafe extern "system" fn on_message(
    window: HWND,
    id: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if id == WM_QUERYENDSESSION {
        return 1; // Go ahead. WM_ENDSESSION follows, once it's certain.
    }
    if id == taskbar_created() {
        // tray-icon adds the icon again by itself, but maybe with an old look.
        Window(window as isize).set_timer(Timer::AddIcon, 1000);
        return 0;
    }
    if let Some(message) = to_message(id, wparam, lparam) {
        deliver(message);
        return 0;
    }
    unsafe { DefWindowProcW(window, id, wparam, lparam) }
}

/// Call this before anything makes a window.
pub fn prepare() {
    unsafe {
        // Or Windows would blur the icon and menu on a scaled screen.
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // On sign-out, Windows ends the programs with the highest number first. The usual is
        // 0x280, so this gives float its turn while cast is still running.
        SetProcessShutdownParameters(0x3ff, 0);
    }
}

/// Makes a normal window that's never shown. A message-only one isn't told about
/// sign-outs or new taskbars.
pub fn create_window() -> Result<Window, Box<dyn Error>> {
    let window = unsafe {
        let module = GetModuleHandleW(null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: module,
            lpszClassName: NAME,
            ..Default::default()
        };
        RegisterClassW(&class);
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            NAME,
            title().as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            module,
            null(),
        )
    };
    if window.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    // Right after signing in, the service behind this may still be starting.
    let mut tries = 0;
    while unsafe { WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) } == 0 {
        let error = io::Error::last_os_error();
        tries += 1;
        if tries == 30 {
            return Err(format!("Windows won't say when this PC is locked: {error}").into());
        }
        thread::sleep(Duration::from_secs(1));
    }
    Ok(Window(window as isize))
}

/// The name of the test that this float is for, so that the tests can run next to the real
/// one. Not in release builds, because two floats would fight over the TV.
fn test_name() -> Option<String> {
    if cfg!(debug_assertions) {
        std::env::var("FLOAT_TEST").ok()
    } else {
        None
    }
}

/// The title of the hidden window, which is how another float finds it.
fn title() -> Vec<u16> {
    wide(&test_name().unwrap_or("float".to_owned()))
}

/// Handles messages until the app quits.
pub fn run(mut app: App) {
    app.start();
    APP.set(Some(app));
    let mut message = MSG::default();
    unsafe {
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    // Taken out first, because removing its icon can bring more messages.
    let app = APP.take();
    drop(app);
}

/// Windows can sign in and lock by itself after an update, so float may start locked.
pub fn is_locked() -> bool {
    unsafe {
        let (mut data, mut size) = (null_mut(), 0);
        let ok = WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut data,
            &mut size,
        );
        if ok == 0 {
            return false;
        }
        let locked = data.cast::<WTSINFOEXW>().as_ref().is_some_and(|info| {
            info.Level == 1
                && info.Data.WTSInfoExLevel1.SessionFlags as u32 == WTS_SESSIONSTATE_LOCK
        });
        WTSFreeMemory(data.cast());
        locked
    }
}

/// None if another float is running. Keep the result for as long as this one runs.
pub fn only_one() -> Option<OwnedHandle> {
    let mut name = r"Local\float-tray-app".to_owned();
    if let Some(test) = test_name() {
        name = format!("{name}-{test}");
    }
    unsafe {
        let mutex = CreateMutexW(null(), 0, wide(&name).as_ptr());
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        if mutex.is_null() {
            return None;
        }
        let mutex = OwnedHandle::from_raw_handle(mutex);
        (!exists).then_some(mutex)
    }
}

/// Has the float that's running quit, if there is one, and waits until it has. It takes the
/// page off the TV first.
pub fn quit_running() -> Result<(), Box<dyn Error>> {
    let process = unsafe {
        let window = FindWindowW(NAME, title().as_ptr());
        if window.is_null() {
            return Ok(());
        }
        let mut id = 0;
        GetWindowThreadProcessId(window, &mut id);
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, id);
        if process.is_null() || PostMessageW(window, WM_CLOSE, 0, 0) == 0 {
            let error = io::Error::last_os_error();
            return Err(format!("Can't have the running float quit: {error}").into());
        }
        OwnedHandle::from_raw_handle(process)
    };
    let millis = (CAST_STOP_SECS + 10) * 1000;
    if unsafe { WaitForSingleObject(process.as_raw_handle(), millis) } != WAIT_OBJECT_0 {
        return Err("The running float didn't quit.".into());
    }
    Ok(())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Opens a folder or an address with whatever usually opens it.
pub fn open(target: &str) {
    let target = wide(target);
    unsafe {
        ShellExecuteW(
            null_mut(),
            w!("open"),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
}

pub fn tell(text: &str) {
    if test_name().is_some() {
        return eprintln!("{text}"); // Nobody is there to close a message.
    }
    let style = MB_ICONINFORMATION | MB_SETFOREGROUND;
    unsafe { MessageBoxW(null_mut(), wide(text).as_ptr(), NAME, style) };
}

/// Has Windows start this program at login, or none.
pub fn start_at_login(program: Option<&Path>) -> Result<(), Box<dyn Error>> {
    let key = match test_name() {
        None => wide(r"Software\Microsoft\Windows\CurrentVersion\Run"),
        Some(test) => wide(&format!(r"Software\{test}")), // Windows ignores this one.
    };
    let key = key.as_ptr();
    let error = if let Some(program) = program {
        let command = wide(&format!("\"{}\"", program.display()));
        let bytes = size_of_val(&command[..]) as u32;
        let data = command.as_ptr().cast();
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key, NAME, REG_SZ, data, bytes) }
    } else {
        match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key, NAME) } {
            ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
            error => error,
        }
    };
    if error != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(error as i32).into());
    }
    Ok(())
}
