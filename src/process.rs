//! Starts programs with no window, and finds out when they exit.

use std::fs;
use std::io;
use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{ChildStdin, Command, Stdio};
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{FILETIME, WAIT_OBJECT_0};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, GetExitCodeProcess, GetProcessTimes, INFINITE, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess,
    WaitForSingleObject,
};

/// Threads here only wait, so they don't need the usual 2 MB.
pub const SMALL_STACK: usize = 64 * 1024;

pub struct Program {
    process: OwnedHandle,
    /// Our end of the pipe to its standard input, if it has one.
    input: Option<ChildStdin>,
    id: u32,
}

impl Program {
    /// Starts it with a hidden console, which the programs that it runs then share. With no
    /// console at all, each of those would open a window of its own.
    pub fn start(command: &mut Command, with_input: bool) -> io::Result<Self> {
        let mut child = command
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(if with_input {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self {
            input: child.stdin.take(),
            id: child.id(),
            process: child.into(),
        })
    }

    /// Finds the program that `remember` saved, if it's still running.
    pub fn recall(file: &Path) -> Option<Self> {
        let text = fs::read_to_string(file).ok()?;
        let (id, started) = text.trim().split_once(' ')?;
        let id = id.parse().ok()?;
        let access = PROCESS_SYNCHRONIZE | PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION;
        let process = unsafe { OpenProcess(access, 0, id) };
        if process.is_null() {
            return None;
        }
        let program = Self {
            process: unsafe { OwnedHandle::from_raw_handle(process) },
            input: None,
            id,
        };
        // Windows reuses process IDs, but not together with the time it started.
        let is_it = program.started() == started.parse().ok()?;
        (is_it && !program.wait(Duration::ZERO)).then_some(program)
    }

    pub fn remember(&self, file: &Path) -> io::Result<()> {
        fs::write(file, format!("{} {}", self.id, self.started()))
    }

    fn started(&self) -> u64 {
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        unsafe { GetProcessTimes(self.process.as_raw_handle(), created, exited, kernel, user) };
        u64::from(times[0].dwHighDateTime) << 32 | u64::from(times[0].dwLowDateTime)
    }

    pub fn close_input(&mut self) {
        self.input = None;
    }

    pub fn kill(&self) {
        unsafe { TerminateProcess(self.process.as_raw_handle(), 1) };
    }

    /// Whether it exited within this time.
    pub fn wait(&self, time: Duration) -> bool {
        let millis = time.as_millis() as u32;
        unsafe { WaitForSingleObject(self.process.as_raw_handle(), millis) == WAIT_OBJECT_0 }
    }

    /// Calls `then` with its exit code once it exits, on another thread.
    pub fn on_exit(&self, then: impl FnOnce(i32) + Send + 'static) -> io::Result<()> {
        let process = self.process.as_handle().try_clone_to_owned()?;
        thread::Builder::new()
            .stack_size(SMALL_STACK)
            .spawn(move || {
                let mut code = 0;
                unsafe {
                    WaitForSingleObject(process.as_raw_handle(), INFINITE);
                    GetExitCodeProcess(process.as_raw_handle(), &mut code);
                }
                then(code as i32);
            })?;
        Ok(())
    }
}

/// Windows kills everything in this when float exits, even if float crashes.
pub struct Job(OwnedHandle);

impl Job {
    pub fn new() -> io::Result<Self> {
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = unsafe { OwnedHandle::from_raw_handle(job) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(job))
    }

    pub fn add(&self, program: &Program) -> io::Result<()> {
        let (job, process) = (self.0.as_raw_handle(), program.process.as_raw_handle());
        if unsafe { AssignProcessToJobObject(job, process) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}
