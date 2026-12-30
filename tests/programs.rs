//! Runs the real float.exe, with toy programs in place of screed's.
//!
//! This program plays the toys too: float's settings say that it's Bun, so float runs it
//! with `src/server/server.ts` or `src/cast/cast.ts`. Each test has its own folder, port and
//! float, so they run side by side, and next to the float you use. They put icons in the
//! taskbar while they run.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::{self, Child, Command, ExitCode};
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use std::{env, thread};

use windows_sys::Win32::Foundation::{HWND, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::ExtractIconExW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, PostMessageW, WM_APP, WM_ENDSESSION, WM_TIMER,
    WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};
use windows_sys::core::w;

type Test = (&'static str, fn(&mut Float));

const TESTS: [Test; 16] = [
    ("icon and version details", icon_and_version_details),
    ("install and update", install_and_update),
    ("lock, unlock and quit", lock_unlock_and_quit),
    ("pause and cast now", pause_and_cast_now),
    ("float is killed", float_is_killed),
    ("the server crashes", the_server_crashes),
    ("the server doesn't answer", the_server_does_not_answer),
    ("the server freezes", the_server_freezes),
    ("the port is in use", the_port_is_in_use),
    ("cast exits by itself", cast_exits_by_itself),
    ("cast never stops", cast_never_stops),
    ("cast says how the TV is", cast_says_how_the_tv_is),
    ("locking turns the TV off", locking_turns_the_tv_off),
    ("the TV asks for too long", the_tv_asks_for_too_long),
    ("the TV stays off", the_tv_stays_off),
    ("signing out", signing_out),
];

/// `build.rs` writes these by hand, so this has Windows read them back.
fn icon_and_version_details(float: &mut Float) {
    let program = float.folder.join("float.exe");
    let path: Vec<u16> = program.as_os_str().encode_wide().chain([0]).collect();
    let (mut large, mut small) = (null_mut(), null_mut());
    let icons = unsafe { ExtractIconExW(path.as_ptr(), 0, &mut large, &mut small, 1) };
    assert!(icons == 2 && !large.is_null() && !small.is_null());

    let script = "$it = (Get-Item $env:PROGRAM).VersionInfo
        $it.FileDescription, $it.FileVersion, $it.ProductVersion, $it.FileVersionRaw -join ' '";
    let mut powershell = Command::new("powershell");
    powershell.args(["-NoProfile", "-Command", script]);
    let output = powershell.env("PROGRAM", program).output().unwrap().stdout;
    let version = env!("CARGO_PKG_VERSION");
    let expected = format!("float {version} {version} {version}.0");
    assert_eq!(String::from_utf8_lossy(&output).trim(), expected);
}

fn lock_unlock_and_quit(float: &mut Float) {
    float.start();
    float.wait_for_page(true);
    let server = float.last_id("server");

    float.lock();
    float.wait_for_page(false);
    float.unlock();
    float.wait_for_page(true);

    // Too quick for the old cast to have stopped.
    let casts = float.toy_lines("page on").len();
    float.lock();
    float.unlock();
    wait_until("there's a new cast", || {
        float.toy_lines("page on").len() == casts + 1
    });
    float.check_one_cast_at_a_time();
    assert_eq!(float.last_id("server"), server, "the server was restarted");

    float.choose(QUIT);
    float.wait_for_exit();
    float.wait_until_nothing_is_left();
    assert!(!float.page_is_on());
}

fn pause_and_cast_now(float: &mut Float) {
    float.start();
    float.wait_for_page(true);
    float.choose(PAUSE);
    float.wait_for_page(false);
    float.lock();
    float.unlock();
    float.wait_for_log("Unlocked", 2);

    // A restart doesn't resume it either.
    float.choose(QUIT);
    float.wait_for_exit();
    float.start();
    float.wait_for_log("ServerReady", 2);
    assert!(!float.page_is_on());

    float.choose(CAST_NOW);
    float.wait_for_page(true);
    let casts = float.toy_lines("page on").len();
    float.choose(CAST_NOW);
    wait_until("cast was restarted", || {
        float.toy_lines("page on").len() == casts + 1
    });
    assert_eq!(float.toy_lines("takes over").len(), 2);

    // Unlocking is polite.
    float.lock();
    float.wait_for_page(false);
    float.unlock();
    float.wait_for_page(true);
    assert_eq!(float.toy_lines("takes over").len(), 2);
    float.check_one_cast_at_a_time();
}

fn float_is_killed(float: &mut Float) {
    float.start();
    float.wait_for_page(true);
    let server = float.last_id("server");
    float.set("cast-cannot-stop", true);
    float.kill();
    // The new float has to wait for the old cast.
    float.start();
    float.wait_for_log("The last cast is still stopping", 1);
    float.wait_for_log("ServerReady", 2);
    assert_eq!(float.toy_lines("page on").len(), 1, "it didn't wait");
    float.set("cast-cannot-stop", false);
    assert!(!is_running(server), "the server outlived float");
    wait_until("there's a new cast", || {
        float.toy_lines("page on").len() == 2
    });
    float.check_one_cast_at_a_time();

    float.kill();
    float.wait_for_page(false);
    float.wait_until_nothing_is_left();
}

fn the_server_crashes(float: &mut Float) {
    float.start();
    float.wait_for_page(true);
    for crash in 1..=3 {
        float.wait_for_log("ServerReady", crash);
        float.ask_server("/crash");
        float.wait_for_log("ServerExited", crash);
        if crash < 3 {
            float.unlock(); // Doesn't wait for the timer.
        }
    }
    float.choose(CAST_NOW);
    float.wait_for_log("ServerReady", 4);
    assert!(!float.log().contains("ServerRetryDue"), "it waited");
    float.wait_for_page(true);
}

fn the_server_does_not_answer(float: &mut Float) {
    float.set("server-silent", true);
    float.start();
    float.wait_for_log("StartServer", 1);
    float.post(WM_TIMER, SERVER_SLOW, 0); // Instead of waiting 30 seconds.
    float.wait_for_log("ServerSlow", 1);
    assert!(!float.page_is_on());
    float.set("server-silent", false);
    float.wait_for_page(true);
}

fn the_server_freezes(float: &mut Float) {
    float.start();
    float.wait_for_page(true);
    float.wait_for_log("ServerReady", 1);
    let server = float.last_id("server");
    float.set("server-frozen", true);
    for _ in 0..3 {
        float.post(WM_TIMER, CHECK_SERVER, 0); // Instead of waiting a minute.
    }
    float.wait_for_log("ServerChecked { answered: false }", 3);
    float.wait_for_log("ServerExited", 1);
    assert!(!is_running(server));

    float.set("server-frozen", false);
    float.post(WM_TIMER, RETRY_SERVER, 0);
    float.wait_for_log("ServerReady", 2);
    assert_ne!(float.last_id("server"), server);
    assert_eq!(float.toy_lines("page").len(), 1, "cast was disturbed");
}

fn the_port_is_in_use(float: &mut Float) {
    let other = TcpListener::bind((Ipv4Addr::LOCALHOST, float.port)).unwrap();
    float.start_without_unlocking();
    float.wait_for_log("PortInUse", 1);
    assert_eq!(float.toy_lines("").len(), 0, "something was started");
    drop(other);
    float.unlock();
    float.wait_for_page(true);
}

fn cast_exits_by_itself(float: &mut Float) {
    float.set("cast-fails", true);
    float.start();
    float.wait_for_log("CastExited { code: 7 }", 1);
    float.set("cast-fails", false);
    thread::sleep(Duration::from_millis(500));
    assert!(!float.page_is_on(), "cast was restarted with nobody here");
    float.unlock();
    float.wait_for_page(true);
    float.lock();
    float.wait_for_page(false);

    // An older screed, which could only be killed.
    fs::write(float.screed().join("src/cast/cast.ts"), "").unwrap();
    float.unlock();
    float.wait_for_log("CastCantStart", 1);
    assert!(!float.page_is_on());
}

fn cast_never_stops(float: &mut Float) {
    float.set("cast-cannot-stop", true);
    float.start();
    float.wait_for_page(true);
    let cast = float.last_id("cast");
    float.lock();
    float.wait_for_log("CloseCastInput", 1);
    for _ in 0..80 {
        float.post(WM_TIMER, STOP_TICK, 0); // Instead of waiting 80 seconds.
    }
    // Real ticks come too, so this can't go right up to 90.
    thread::sleep(Duration::from_millis(500));
    assert!(is_running(cast), "it was killed too early");
    for _ in 0..10 {
        float.post(WM_TIMER, STOP_TICK, 0);
    }
    float.wait_for_log("KillCast", 1);
    wait_until("it's killed", || !is_running(cast));
}

fn cast_says_how_the_tv_is(float: &mut Float) {
    float.start();
    float.wait_for_log("state: Casting", 1);
    float.write_status("failed", "Couldn't cast: no");
    float.wait_for_log("state: Failed, text: \"Couldn't cast: no\"", 1);
    float.write_status("waiting", "Showing YouTube.");
    float.wait_for_log("state: Waiting, text: \"Showing YouTube.\"", 1);

    // The toy leaves its status behind, like a cast that was killed. It checks that float
    // deletes that before it starts another.
    float.lock();
    float.wait_for_page(false);
    float.unlock();
    float.wait_for_log("state: Casting", 2);
}

fn locking_turns_the_tv_off(float: &mut Float) {
    let tv = float.add_tv();
    float.start();
    // Someone is watching something else, so it's left alone.
    float.wait_for_log("state: Casting", 1);
    float.write_status("waiting", "Showing YouTube.");
    float.wait_for_log("state: Waiting", 1);
    float.lock();
    float.wait_for_page(false);
    float.unlock();
    float.wait_for_log("state: Casting", 2);

    float.lock();
    let_float_turn_off(&tv, || {
        assert!(!float.page_is_on(), "the page should go first");
        assert_eq!(float.log().matches("TurnOffTv").count(), 1);
    });
    float.wait_for_log("Turned the TV off.", 1);
}

fn the_tv_stays_off(float: &mut Float) {
    let tv = float.add_tv();
    float.start();
    float.wait_for_log("state: Casting", 1);

    // This time it comes back on.
    float.lock();
    let_float_turn_off(&tv, || {});
    float.wait_for_log("TvTurnedOff", 1);
    float.unlock();
    float.wait_for_log("CheckTvIn", 1);
    float.post(WM_TIMER, CHECK_TV, 0); // Instead of waiting 20 seconds.
    float.wait_for_log("TvChecked { on: true }", 1);
    tv.accept().unwrap(); // Or the TV would take this call for the next one.
    assert_eq!(float.toy_lines("page").len(), 3, "cast was disturbed");

    // This time it doesn't, so nothing answers.
    float.lock();
    let_float_turn_off(&tv, || {});
    float.wait_for_log("TvTurnedOff", 2);
    drop(tv);
    float.unlock();
    float.wait_for_log("CheckTvIn", 2);
    float.post(WM_TIMER, CHECK_TV, 0);
    float.wait_for_log("TvChecked { on: false }", 1);
    float.wait_for_log("state: Casting", 4);
    assert_eq!(float.toy_lines("page on").len(), 4);
    assert_eq!(float.log().matches("CheckTvIn").count(), 2, "one more try");
    float.check_one_cast_at_a_time();
}

/// Plays a TV that's told to turn off. `check` runs once float has called.
fn let_float_turn_off(tv: &TcpListener, check: impl FnOnce()) {
    let mut stream = answer_float(tv);
    check();
    say_as_tv(&mut stream, &[10, 0, 2, 0, 0, 0]); // It's asking someone.
    say_as_tv(&mut stream, &[0x64, 0, 1, 0]);
    // KEY_POWEROFF.
    let press = b"\0\0\0\x15\0\0\0\0\x10\0S0VZX1BPV0VST0ZG";
    let mut request = [0; 26];
    stream.read_exact(&mut request).unwrap();
    assert_eq!(&request, press);
    say_as_tv(&mut stream, &[0, 0, 0, 0]);
}

fn the_tv_asks_for_too_long(float: &mut Float) {
    let tv = float.add_tv();
    float.start();
    float.wait_for_log("state: Casting", 1);
    float.lock();
    let mut stream = answer_float(&tv);
    float.unlock();
    float.wait_for_log("StartCast", 2);
    say_as_tv(&mut stream, &[0x64, 0, 1, 0]);
    float.wait_for_log("Didn't turn the TV off: it's wanted again", 1);
    // It hung up without pressing anything.
    assert_eq!(stream.read(&mut [0]).unwrap(), 0);
}

/// Plays the TV up to where it has to say whether float is allowed.
fn answer_float(tv: &TcpListener) -> TcpStream {
    let mut stream = None;
    wait_until("float calls the TV", || {
        stream = tv.accept().ok();
        stream.is_some()
    });
    let mut stream = stream.unwrap().0;
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    // Three texts: the address 127.0.0.1, and float's name twice.
    let hello = b"\0\0\0\x24\0\x64\0\x0c\0MTI3LjAuMC4x\x08\0ZmxvYXQ=\x08\0ZmxvYXQ=";
    let mut request = [0; 41];
    stream.read_exact(&mut request).unwrap();
    assert_eq!(&request, hello);
    stream
}

fn say_as_tv(stream: &mut TcpStream, answer: &[u8]) {
    let start = [0, 0, 0, answer.len() as u8, 0];
    stream.write_all(&[&start, answer].concat()).unwrap();
}

fn signing_out(float: &mut Float) {
    float.start();
    float.wait_for_page(true);
    float.post(WM_ENDSESSION, 1, 0);
    float.wait_for_exit();
    float.wait_for_log("Cast stopped in time: true", 1);
    assert!(!float.page_is_on());
    float.wait_until_nothing_is_left();
}

fn install_and_update(float: &mut Float) {
    const INSTALLED: &str = r"Programs\float\float.exe";
    let settings = float.folder.join(r"Programs\float\float.conf");
    // No pipes for its output: the float that it starts would keep them open.
    let install = |float: &Float, path: &str| float.program(path).arg("--install").status();

    // With nothing to install from, the float that's running is left alone.
    float.start();
    float.wait_for_page(true);
    let conf = float.folder.join("float.conf");
    let original = fs::read_to_string(&conf).unwrap();
    fs::write(&conf, "bun = nowhere\nscreed = nowhere").unwrap();
    assert!(!install(float, "float.exe").unwrap().success());
    assert!(float.page_is_on() && float.login_entry().is_empty());
    fs::write(&conf, original).unwrap();

    // The first time, it takes over from the one in the build folder.
    assert!(install(float, "float.exe").unwrap().success());
    float.wait_for_exit();
    wait_until("the installed float runs", || float.window().is_some());
    float.unlock();
    wait_until("there's a new cast", || {
        float.toy_lines("page on").len() == 2
    });
    assert!(float.login_entry().contains(INSTALLED));

    // An update keeps the settings, and doesn't turn starting at login on again.
    let kept = fs::read_to_string(&settings).unwrap() + "# mine\n";
    fs::write(&settings, &kept).unwrap();
    let off = float.program(INSTALLED).arg("--no-start-at-login").status();
    assert!(off.unwrap().success());
    let old = float.id().unwrap();
    assert!(install(float, "float.exe").unwrap().success());
    assert!(!is_running(old));
    wait_until("the new float runs", || float.window().is_some());
    float.unlock();
    wait_until("there's a new cast", || {
        float.toy_lines("page on").len() == 3
    });
    assert_eq!(fs::read_to_string(&settings).unwrap(), kept);
    assert!(float.login_entry().is_empty());
    float.check_one_cast_at_a_time();

    // It can't replace itself.
    assert!(!install(float, INSTALLED).unwrap().success());
    float.choose(QUIT);
    wait_until("float has quit", || float.window().is_none());
    float.wait_until_nothing_is_left();
}

// These have to match `Command` in tray.rs, and `Timer` and `ON_COMMAND` in windows.rs.
const CAST_NOW: usize = 1;
const PAUSE: usize = 2;
const QUIT: usize = 4;
const RETRY_SERVER: usize = 1;
const STOP_TICK: usize = 2;
const SERVER_SLOW: usize = 4;
const CHECK_SERVER: usize = 6;
const CHECK_TV: usize = 7;
const ON_COMMAND: u32 = WM_APP;

/// One float, in a folder of its own.
struct Float {
    folder: PathBuf,
    port: u16,
    running: Option<Child>,
}

impl Float {
    fn new(number: usize) -> Self {
        // Not in `target`, because float looks for its settings in the folders above it too,
        // and would find the real ones if these were missing.
        let name = format!("float-test-{}-{number}", process::id());
        let folder = env::temp_dir().join(name);
        let cast = folder.join("screed/src/cast");
        fs::create_dir_all(&cast).unwrap();
        // float checks that cast knows the flag.
        fs::write(cast.join("cast.ts"), "--stop-with-stdin").unwrap();
        // Windows picks a free port.
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = free.local_addr().unwrap().port();
        let settings = format!(
            "bun = {}\nscreed = {}\nport = {port}\n",
            env::current_exe().unwrap().display(),
            folder.join("screed").display()
        );
        fs::write(folder.join("float.conf"), settings).unwrap();
        fs::copy(env!("CARGO_BIN_EXE_float"), folder.join("float.exe")).unwrap();
        Self {
            folder,
            port,
            running: None,
        }
    }

    /// Tells float about a made-up TV. Whoever calls this plays it.
    fn add_tv(&self) -> TcpListener {
        let tv = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        tv.set_nonblocking(true).unwrap();
        let conf = self.folder.join("float.conf");
        let settings = fs::read_to_string(&conf).unwrap();
        let address = tv.local_addr().unwrap();
        fs::write(conf, format!("{settings}samsung-tv = {address}\n")).unwrap();
        tv
    }

    fn screed(&self) -> PathBuf {
        self.folder.join("screed")
    }

    fn start(&mut self) {
        self.start_without_unlocking();
        // This PC may be locked, and Windows can say that GitHub's always are.
        self.unlock();
    }

    fn start_without_unlocking(&mut self) {
        self.running = Some(self.program("float.exe").spawn().unwrap());
        wait_until("float has a window", || self.window().is_some());
    }

    /// A float that keeps away from the real one's window, login entry and folder.
    fn program(&self, path: &str) -> Command {
        let mut command = Command::new(self.folder.join(path));
        command
            .env("FLOAT_TEST", self.name())
            .env("LOCALAPPDATA", &self.folder);
        command
    }

    fn name(&self) -> &str {
        self.folder.file_name().unwrap().to_str().unwrap()
    }

    /// What Windows would start at login, if this were the real float.
    fn login_entry(&self) -> String {
        let key = format!(r"HKCU\Software\{}", self.name());
        let mut query = Command::new("reg");
        query.args(["query", &key, "/v", "float"]);
        let output = query.output().unwrap().stdout;
        String::from_utf8_lossy(&output).trim().to_owned()
    }

    fn kill(&mut self) {
        let mut float = self.running.take().unwrap();
        float.kill().unwrap();
        float.wait().unwrap();
    }

    fn wait_for_exit(&mut self) {
        let mut float = self.running.take().unwrap();
        wait_until("float has quit", || float.try_wait().unwrap().is_some());
    }

    /// Only a window of this float, and never one of the float you use: a test's window has
    /// the test's name.
    fn window(&self) -> Option<HWND> {
        let name: Vec<u16> = self.name().encode_utf16().chain([0]).collect();
        let window = unsafe { FindWindowW(w!("float"), name.as_ptr()) };
        (!window.is_null()).then_some(window)
    }

    /// The process that has the window.
    fn id(&self) -> Option<u32> {
        let mut id = 0;
        unsafe { GetWindowThreadProcessId(self.window()?, &mut id) };
        (id != 0).then_some(id)
    }

    fn post(&self, message: u32, wparam: usize, lparam: isize) {
        let window = self.window().expect("float has no window");
        assert_ne!(
            unsafe { PostMessageW(window, message, wparam, lparam) },
            0,
            "{}",
            io::Error::last_os_error()
        );
    }

    fn lock(&self) {
        self.post(WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK as usize, 0);
    }

    fn unlock(&self) {
        self.post(WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK as usize, 0);
    }

    fn choose(&self, command: usize) {
        self.post(ON_COMMAND, command, 0);
    }

    fn ask_server(&self, path: &str) {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).unwrap();
        // In one go, because the toy reads only once.
        let request = format!("GET {path} HTTP/1.1\r\n\r\n");
        stream.write_all(request.as_bytes()).unwrap();
    }

    /// Turns something about the toys on or off.
    fn set(&self, name: &str, on: bool) {
        let file = self.screed().join(name);
        if on {
            fs::write(file, "").unwrap();
        } else {
            fs::remove_file(file).unwrap();
        }
    }

    /// What a real cast would write.
    fn write_status(&self, state: &str, text: &str) {
        write_status(&self.screed().join(".cast"), state, text);
    }

    fn log(&self) -> String {
        fs::read_to_string(self.folder.join("float.log")).unwrap_or_default()
    }

    fn wait_for_log(&self, text: &str, times: usize) {
        wait_until(&format!("float.log says {text} {times} times"), || {
            self.log().matches(text).count() >= times
        });
    }

    /// Lines that the toys wrote, such as "cast 1234 page on".
    fn toy_lines(&self, containing: &str) -> Vec<String> {
        let text = fs::read_to_string(self.screed().join("toy.log")).unwrap_or_default();
        let lines = text.lines().filter(|line| line.contains(containing));
        lines.map(str::to_owned).collect()
    }

    fn page_is_on(&self) -> bool {
        let last = self.toy_lines("page").pop();
        last.is_some_and(|line| line.ends_with("on"))
    }

    fn wait_for_page(&self, on: bool) {
        let what = if on {
            "the page is on"
        } else {
            "the page is off"
        };
        wait_until(what, || self.page_is_on() == on);
    }

    fn last_id(&self, toy: &str) -> u32 {
        id_in(self.toy_lines(toy).last().unwrap())
    }

    fn check_one_cast_at_a_time(&self) {
        for (i, line) in self.toy_lines("page").iter().enumerate() {
            let expected = if i % 2 == 0 { "on" } else { "off" };
            assert!(line.ends_with(expected), "two casts at once");
        }
    }

    fn wait_until_nothing_is_left(&self) {
        wait_until("the toys are gone", || {
            let lines = self.toy_lines("");
            !lines.iter().any(|line| is_running(id_in(line)))
        });
    }
}

impl Drop for Float {
    /// Also after a failed test. The toys stop with it.
    fn drop(&mut self) {
        if thread::panicking() {
            eprintln!("--- float.log\n{}", self.log());
            eprintln!("--- toy.log\n{}", self.toy_lines("").join("\n"));
        }
        if let Some(mut float) = self.running.take() {
            let _ = float.kill();
            let _ = float.wait();
        }
        // One that the installer started.
        if let Some(id) = self.id() {
            unsafe {
                let process = OpenProcess(PROCESS_TERMINATE, 0, id);
                if !process.is_null() {
                    let process = OwnedHandle::from_raw_handle(process);
                    TerminateProcess(process.as_raw_handle(), 1);
                }
            }
        }
        let key = format!(r"HKCU\Software\{}", self.name());
        let _ = Command::new("reg").args(["delete", &key, "/f"]).output();
        let _ = fs::remove_file(self.screed().join("cast-cannot-stop"));
        // Cast may need a moment to leave the folder.
        for _ in 0..100 {
            if fs::remove_dir_all(&self.folder).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

fn id_in(line: &str) -> u32 {
    line.split(' ').nth(1).unwrap().parse().unwrap()
}

fn is_running(id: u32) -> bool {
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, id);
        if process.is_null() {
            return false;
        }
        let process = OwnedHandle::from_raw_handle(process);
        WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_TIMEOUT
    }
}

#[track_caller]
fn wait_until(what: &str, mut is_so: impl FnMut() -> bool) {
    let give_up = Instant::now() + Duration::from_secs(20);
    while !is_so() {
        assert!(Instant::now() < give_up, "waited too long until {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

/// Plays screed's server or cast, in the current folder.
fn play(program: &str) {
    // So that nothing stays behind, whatever goes wrong.
    thread::spawn(|| {
        thread::sleep(Duration::from_secs(120));
        process::exit(9);
    });
    if program.contains("server") {
        play_server();
    } else {
        play_cast();
    }
}

fn say(text: &str) {
    let mut log = OpenOptions::new()
        .create(true)
        .append(true)
        .open("toy.log")
        .unwrap();
    // In one go, so that two programs can't mix their lines.
    log.write_all(format!("{text}\n").as_bytes()).unwrap();
}

fn write_status(folder: &Path, state: &str, text: &str) {
    let json = format!(r#"{{"tvs":[{{"name":"Toy","state":"{state}","text":"{text}"}}]}}"#);
    fs::write(folder.join("new.json"), json).unwrap();
    let mut tries = 0;
    // This can fail while float is reading the old one.
    while let Err(error) = fs::rename(folder.join("new.json"), folder.join("status.json")) {
        tries += 1;
        assert!(tries < 100, "{error}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn play_server() {
    let port: u16 = env::var("PORT").unwrap().parse().unwrap();
    assert_eq!(env::var("NODE_ENV").unwrap(), "production");
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
    say(&format!("server {} started", process::id()));
    for stream in listener.incoming() {
        let mut request = [0; 1024];
        let Ok(mut stream) = stream else { continue };
        while Path::new("server-frozen").exists() {
            thread::sleep(Duration::from_millis(20));
        }
        let length = stream.read(&mut request).unwrap_or(0);
        if request[..length].starts_with(b"GET /crash") {
            process::exit(3);
        }
        if !Path::new("server-silent").exists() {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        }
    }
}

fn play_cast() {
    if Path::new("cast-fails").exists() {
        process::exit(7);
    }
    let folder = PathBuf::from(env::var_os("CAST_FOLDER").unwrap());
    assert!(!folder.join("status.json").exists(), "an old status");
    fs::create_dir_all(&folder).unwrap();
    write_status(&folder, "casting", "Casting.");
    let id = process::id();
    if env::args().any(|arg| arg == "--take-over") {
        say(&format!("cast {id} takes over"));
    }
    say(&format!("cast {id} page on"));
    assert_eq!(env::args().nth(2).as_deref(), Some("--stop-with-stdin"));
    let _ = io::stdin().read_to_end(&mut Vec::new());
    while Path::new("cast-cannot-stop").exists() {
        thread::sleep(Duration::from_millis(20));
    }
    thread::sleep(Duration::from_millis(100));
    say(&format!("cast {id} page off"));
}

fn main() -> ExitCode {
    if let Some(program) = env::args().nth(1).filter(|arg| arg.starts_with("src/")) {
        play(&program);
        return ExitCode::SUCCESS;
    }
    if !cfg!(debug_assertions) {
        println!("Skipped: a release build of float can't run next to the one you use.");
        return ExitCode::SUCCESS;
    }

    let running = TESTS.iter().enumerate().map(|(number, (name, test))| {
        let test = thread::spawn(move || {
            test(&mut Float::new(number));
        });
        (name, test)
    });
    let mut failed = 0;
    for (name, test) in running.collect::<Vec<_>>() {
        let ok = test.join().is_ok();
        println!("test {name} ... {}", if ok { "ok" } else { "FAILED" });
        failed += usize::from(!ok);
    }
    if failed > 0 {
        println!("{failed} failed");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
