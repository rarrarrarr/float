//! Carries out what `Control` decides.

use std::error::Error;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command as Run;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use tray_icon::menu::MenuEvent;
use windows_sys::Win32::UI::WindowsAndMessaging::PostQuitMessage;

use crate::control::{Action, CAST_STOP_SECS, Control, Event};
use crate::log;
use crate::process::{Job, Program, SMALL_STACK};
use crate::settings::Settings;
use crate::status;
use crate::tray::{Command, Tray};
use crate::tv;
use crate::windows::{self, Message, Timer, Window};

const CAST: &str = "src/cast/cast.ts";
const STOP_FLAG: &str = "--stop-with-stdin";
/// Lets the first cast replace whatever is on the TV.
const TAKE_OVER_FLAG: &str = "--take-over";
/// Exists while casting is paused, so that restarting float doesn't resume it.
pub const PAUSED_FILE: &str = "paused";
/// Windows gives up on programs that take longer than about 5 seconds to sign out.
const SIGN_OUT_TIME: Duration = Duration::from_millis(4500);
/// The server usually answers within a second.
const SERVER_SLOW_MS: u32 = 30_000;
/// How often to ask a running server if it still answers.
const CHECK_SERVER_MS: u32 = 60_000;
/// How often to read what cast says about the TVs. It looks at them every 10 seconds.
const CHECK_CAST_MS: u32 = 2_000;

pub struct App {
    window: Window,
    settings: Settings,
    paused_file: PathBuf,
    /// Says which process is cast, in case float is killed and started again while that
    /// one is still taking the page off the TV.
    cast_file: PathBuf,
    control: Control,
    tray: Tray,
    /// Only for the server. Cast has to outlive a killed float, to clean up the TV.
    job: Job,
    server: Option<Program>,
    server_run: usize,
    server_started: Instant,
    /// Set once this run of the server is over, so nothing keeps asking if it's ready.
    server_gone: Arc<AtomicBool>,
    cast: Option<Program>,
    cast_run: usize,
    /// Set once the TV is wanted again, in case it's still about to be turned off.
    tv_wanted: Arc<AtomicBool>,
}

impl App {
    pub fn new(window: Window, settings: Settings, folder: &Path) -> Result<Self, Box<dyn Error>> {
        let paused_file = folder.join(PAUSED_FILE);
        let cast_file = folder.join("cast.pid");
        let cast = Program::recall(&cast_file);
        let control = Control::new(windows::is_locked(), paused_file.exists(), cast.is_some())
            .turning_off_tv(settings.samsung_tv.is_some());
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if let Some(command) = Command::from_id(event.id().as_ref()) {
                window.post_command(command);
            }
        })));
        Ok(Self {
            window,
            settings,
            paused_file,
            cast_file,
            control,
            tray: Tray::new()?,
            job: Job::new()?,
            server: None,
            server_run: 0,
            server_started: Instant::now(),
            server_gone: Arc::default(),
            cast,
            cast_run: 0,
            tv_wanted: Arc::default(),
        })
    }

    pub fn start(&mut self) {
        log::write("Started.");
        if let Some(cast) = &self.cast {
            log::write("The last cast is still stopping. Waiting for it.");
            if let Err(error) = self.watch_cast(cast) {
                log::write(&format!("Can't tell when it stops: {error}"));
            }
        }
        self.carry_out(Action::StartServer);
        self.update();
    }

    pub fn handle(&mut self, message: Message) {
        match message {
            Message::Event(event) => {
                if event == Event::ServerSlow {
                    self.window.stop_timer(Timer::ServerSlow); // Once is enough.
                }
                self.decide(event);
            }
            Message::Command(command) => self.obey(command),
            Message::ServerReady { run } if run == self.server_run => {
                self.window.stop_timer(Timer::ServerSlow);
                self.window.set_timer(Timer::CheckServer, CHECK_SERVER_MS);
                self.decide(Event::ServerReady);
            }
            Message::CheckServer => self.check_server(),
            Message::ServerChecked { run, answered } if run == self.server_run => {
                self.decide(Event::ServerChecked { answered });
            }
            Message::ServerExited { run, code } if run == self.server_run => {
                log::write(&format!("The server stopped (exit code {code})."));
                self.server_is_gone();
            }
            Message::CastExited { run, code } if run == self.cast_run => {
                self.cast = None;
                let _ = fs::remove_file(&self.cast_file);
                self.decide(Event::CastExited { code });
            }
            Message::CheckTv => {
                self.window.stop_timer(Timer::CheckTv);
                self.check_tv();
            }
            Message::TvChecked { cast_run, on } if cast_run == self.cast_run => {
                self.decide(Event::TvChecked { on });
            }
            // About an earlier run.
            Message::ServerReady { .. }
            | Message::ServerChecked { .. }
            | Message::ServerExited { .. }
            | Message::CastExited { .. }
            | Message::TvChecked { .. } => {}
            Message::AddIcon => {
                self.window.stop_timer(Timer::AddIcon);
                self.tray.add_again();
                self.update();
            }
            Message::CheckCast => {
                // It may be from just before cast was told to stop.
                if self.control.is_casting()
                    && let Some(tvs) = self.read_status()
                    && tvs != self.control.tvs()
                {
                    self.decide(Event::CastStatus(tvs));
                }
            }
            Message::SessionEnding => {
                self.decide(Event::Quit);
                if let Some(cast) = &self.cast {
                    let stopped = cast.wait(SIGN_OUT_TIME);
                    log::write(&format!("Signing out. Cast stopped in time: {stopped}."));
                }
                unsafe { PostQuitMessage(0) };
            }
        }
    }

    fn obey(&mut self, command: Command) {
        match command {
            Command::OpenGlance => {
                windows::open(&format!("http://127.0.0.1:{}/", self.settings.port));
            }
            Command::OpenLogs => {
                windows::open(&self.settings.screed.join("logs").to_string_lossy());
            }
            Command::CastNow => self.decide(Event::CastNow),
            Command::TogglePause => self.decide(Event::TogglePause),
            Command::Quit => self.decide(Event::Quit),
        }
    }

    fn decide(&mut self, event: Event) {
        // These two would fill the log.
        if !matches!(
            event,
            Event::StopTick | Event::ServerChecked { answered: true }
        ) {
            log::write(&format!("{event:?}"));
        }
        for action in self.control.handle(event) {
            self.carry_out(action);
        }
        self.update();
    }

    /// Brings the icon and the timer in line with what's going on.
    fn update(&mut self) {
        // Counting seconds, instead of looking at a clock, leaves out any time that this PC
        // was asleep. Cast can't do anything then either.
        if self.control.is_stopping_cast() {
            self.window.set_timer(Timer::StopTick, 1000);
        } else {
            self.window.stop_timer(Timer::StopTick);
        }
        if self.control.is_casting() {
            self.window.set_timer(Timer::CheckCast, CHECK_CAST_MS);
        } else {
            self.window.stop_timer(Timer::CheckCast);
            self.window.stop_timer(Timer::CheckTv);
        }
        if !self.tray.show(&self.control) {
            // Right after signing in, there may be no taskbar yet, or a busy one.
            self.window.set_timer(Timer::AddIcon, 2000);
        }
    }

    fn carry_out(&mut self, action: Action) {
        log::write(&format!("  {action:?}"));
        match action {
            Action::StartServer => self.start_server(),
            Action::RetryServerIn(secs) => self.window.set_timer(Timer::RetryServer, secs * 1000),
            Action::KillServer => {
                log::write("The server is running, but has stopped answering.");
                if let Some(server) = &self.server {
                    server.kill();
                }
            }
            Action::StartCast | Action::TakeOver => {
                self.tv_wanted.store(true, Ordering::Relaxed);
                if let Err(error) = self.start_cast(action == Action::TakeOver) {
                    self.decide(Event::CastCantStart(error.to_string()));
                }
            }
            Action::CloseCastInput => {
                if let Some(cast) = &mut self.cast {
                    cast.close_input();
                }
            }
            Action::KillCast => {
                log::write(&format!("Cast didn't stop in {CAST_STOP_SECS} seconds."));
                if let Some(cast) = &self.cast {
                    cast.kill();
                }
            }
            Action::TurnOffTv => self.turn_off_tv(),
            Action::CheckTvIn(secs) => self.window.set_timer(Timer::CheckTv, secs * 1000),
            Action::SavePaused(paused) => {
                let saved = if paused {
                    fs::write(&self.paused_file, "")
                } else {
                    fs::remove_file(&self.paused_file)
                };
                if let Err(error) = saved {
                    log::write(&format!("Can't save whether it's paused: {error}"));
                }
            }
            Action::Exit => unsafe { PostQuitMessage(0) },
        }
    }

    /// Bun, ready to run one of screed's programs. It starts in screed's folder, because
    /// Bun reads screed's settings from there. Those can't change the port, because the
    /// variables set here win.
    fn bun(&self) -> Run {
        let mut bun = Run::new(&self.settings.bun);
        bun.current_dir(&self.settings.screed)
            .env("PORT", self.settings.port.to_string());
        bun
    }

    fn start_server(&mut self) {
        self.window.stop_timer(Timer::RetryServer);
        self.server_started = Instant::now();
        let address = self.server_address();
        if let Err(error) = TcpListener::bind(address)
            && error.kind() == io::ErrorKind::AddrInUse
        {
            return self.decide(Event::PortInUse);
        }
        self.server_run += 1;
        self.server_gone = Arc::default();
        if let Err(error) = self.try_start_server(address) {
            log::write(&format!("Can't start the server: {error}"));
            self.server_is_gone();
        }
    }

    fn try_start_server(&mut self, address: SocketAddr) -> io::Result<()> {
        let mut command = self.bun();
        command
            .arg("src/server/server.ts")
            .env("NODE_ENV", "production");
        // Kept straight away, so that `server_is_gone` can kill it if the rest fails.
        let server = self.server.insert(Program::start(&mut command, false)?);
        let (window, run) = (self.window, self.server_run);
        self.job.add(server)?;
        server.on_exit(move |code| window.post_server_exited(run, code))?;

        let gone = self.server_gone.clone();
        thread::Builder::new()
            .stack_size(SMALL_STACK)
            .spawn(move || {
                while !gone.load(Ordering::Relaxed) {
                    if answers(address) {
                        return window.post_server_ready(run);
                    }
                    thread::sleep(Duration::from_millis(250));
                }
            })?;
        self.window.set_timer(Timer::ServerSlow, SERVER_SLOW_MS);
        Ok(())
    }

    fn server_address(&self) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, self.settings.port))
    }

    /// Asks on another thread, because a frozen server takes a while to give up on.
    fn check_server(&self) {
        let (window, run, address) = (self.window, self.server_run, self.server_address());
        let asking = thread::Builder::new()
            .stack_size(SMALL_STACK)
            .spawn(move || window.post_server_checked(run, answers(address)));
        if let Err(error) = asking {
            log::write(&format!("Can't check the server: {error}"));
        }
    }

    fn server_is_gone(&mut self) {
        self.window.stop_timer(Timer::CheckServer);
        self.server_gone.store(true, Ordering::Relaxed);
        self.window.stop_timer(Timer::ServerSlow);
        self.server_run += 1; // So that nothing more is heard from this one.
        if let Some(server) = self.server.take() {
            server.kill();
        }
        self.decide(Event::ServerExited {
            ran_secs: self.server_started.elapsed().as_secs(),
        });
    }

    fn start_cast(&mut self, take_over: bool) -> Result<(), Box<dyn Error>> {
        // Older copies of screed ignore the flag. Those could only be killed, which would
        // leave the page on the TV.
        let source = fs::read_to_string(self.settings.screed.join(CAST))?;
        if !source.contains(STOP_FLAG) {
            return Err(format!("this copy of screed has no {STOP_FLAG}").into());
        }
        let mut command = self.bun();
        command
            .args([CAST, STOP_FLAG])
            // Where it is anyway, unless screed's own settings move it.
            .env(
                "CAST_FOLDER",
                self.settings.screed.join(status::CAST_FOLDER),
            );
        if take_over {
            command.arg(TAKE_OVER_FLAG); // Older copies of screed ignore this one too.
        }
        // A cast that was killed leaves its last status behind.
        let _ = fs::remove_file(self.status_file());
        let cast = Program::start(&mut command, true)?;
        if let Err(error) = cast.remember(&self.cast_file) {
            log::write(&format!("Can't save which process is cast: {error}"));
        }
        self.cast_run += 1;
        // If this fails, `cast` is dropped, which closes its input. So it stops by itself.
        self.watch_cast(&cast)?;
        self.cast = Some(cast);
        Ok(())
    }

    /// On another thread, because the TV may have to ask someone first.
    fn turn_off_tv(&mut self) {
        let Some(address) = self.settings.samsung_tv else {
            return;
        };
        self.tv_wanted = Arc::default();
        let (window, wanted) = (self.window, self.tv_wanted.clone());
        let turning_off = thread::Builder::new()
            .stack_size(SMALL_STACK)
            .spawn(move || match tv::turn_off(address, &wanted) {
                Ok(()) => {
                    log::write("Turned the TV off.");
                    window.post_tv_turned_off();
                }
                Err(error) => log::write(&format!("Didn't turn the TV off: {error}")),
            });
        if let Err(error) = turning_off {
            log::write(&format!("Can't turn the TV off: {error}"));
        }
    }

    /// On another thread, because a TV that's off takes a while to give up on.
    fn check_tv(&self) {
        let Some(address) = self.settings.samsung_tv else {
            return;
        };
        let (window, cast_run) = (self.window, self.cast_run);
        let asking = thread::Builder::new()
            .stack_size(SMALL_STACK)
            .spawn(move || window.post_tv_checked(cast_run, tv::is_on(address)));
        if let Err(error) = asking {
            log::write(&format!("Can't check the TV: {error}"));
        }
    }

    fn status_file(&self) -> PathBuf {
        let folder = self.settings.screed.join(status::CAST_FOLDER);
        folder.join(status::FILE_NAME)
    }

    /// Empty if cast hasn't said anything, and None if it can't be read right now.
    fn read_status(&self) -> Option<Vec<status::Tv>> {
        match fs::read_to_string(self.status_file()) {
            Ok(json) => Some(status::parse(&json)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Some(Vec::new()),
            Err(_) => None,
        }
    }

    fn watch_cast(&self, cast: &Program) -> io::Result<()> {
        let (window, run) = (self.window, self.cast_run);
        cast.on_exit(move |code| window.post_cast_exited(run, code))
    }
}

/// Whether the server answers with a page, and not just that something is listening.
fn answers(address: SocketAddr) -> bool {
    let ask = || -> io::Result<bool> {
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(1))?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        write!(
            stream,
            "GET / HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
        )?;
        let mut start = [0; 12];
        stream.read_exact(&mut start)?;
        Ok(&start == b"HTTP/1.1 200")
    };
    ask().unwrap_or(false)
}
