//! Child process isolation so stopping an agent terminates its entire process
//! tree, not just the direct child.
//!
//! * Windows — Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`:
//!   `TerminateJobObject` terminates the agent and all descendants, and closing
//!   the last job handle automatically cleans up any remaining processes.
//! * Unix — dedicated process group (`process_group(0)`): termination uses
//!   `killpg(pgid, SIGKILL)`, so descendants that inherited the group are
//!   terminated as well.

use tokio::process::{Child, Command};

/// Process tree of a single running agent.
pub(crate) struct ProcessTree {
    #[cfg(windows)]
    job: Option<JobHandle>,
    #[cfg(unix)]
    pgid: Option<u32>,
}

impl ProcessTree {
    /// Prepare isolation before spawning the command.
    pub(crate) fn prepare() -> Self {
        #[cfg(windows)]
        {
            Self {
                job: create_kill_on_close_job(),
            }
        }
        #[cfg(unix)]
        {
            Self { pgid: None }
        }
        #[cfg(not(any(windows, unix)))]
        {
            Self {}
        }
    }

    /// Configure the command before `spawn`: on Unix, a dedicated process group;
    /// on Windows, start suspended so the Job Object can be assigned before the
    /// agent spawns any child processes.
    pub(crate) fn configure(&self, command: &mut Command) {
        #[cfg(unix)]
        {
            command.process_group(0);
        }
        #[cfg(windows)]
        {
            if self.job.is_some() {
                command.creation_flags(windows_sys::Win32::System::Threading::CREATE_SUSPENDED);
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = command;
        }
    }

    /// Attach an already spawned process to the tree.
    pub(crate) fn attach(&mut self, child: &Child) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::HANDLE;
            use windows_sys::Win32::System::JobObjects::{
                AssignProcessToJobObject, TerminateJobObject,
            };

            let Some(job) = &self.job else {
                return;
            };
            // The process is started suspended (see `configure`), so job assignment
            // happens before any agent code runs.
            if let Some(handle) = child.raw_handle() {
                unsafe {
                    AssignProcessToJobObject(job.0, handle as HANDLE);
                }
            }
            let resumed = child.id().is_some_and(resume_process);
            if !resumed {
                // Failed to resume the process — do not leave it hanging.
                unsafe {
                    TerminateJobObject(job.0, 1);
                }
            }
        }
        #[cfg(unix)]
        {
            self.pgid = child.id();
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = child;
        }
    }

    /// Immediately terminate the agent and all of its descendants.
    pub(crate) fn kill(&self, child: &mut Child) {
        #[cfg(windows)]
        {
            if let Some(job) = &self.job {
                unsafe {
                    windows_sys::Win32::System::JobObjects::TerminateJobObject(job.0, 1);
                }
            }
        }
        #[cfg(unix)]
        {
            if let Some(pgid) = self.pgid {
                unsafe {
                    libc::killpg(pgid as libc::pid_t, libc::SIGKILL);
                }
            }
        }
        // Kill the direct child as a fallback if attaching to the job/group
        // failed or the process already exited.
        let _ = child.start_kill();
    }

    /// Terminate any remaining descendants after the direct child exits so they
    /// do not keep stdout/stderr open or continue running in the background.
    pub(crate) fn kill_remaining(&self) {
        #[cfg(windows)]
        {
            if let Some(job) = &self.job {
                unsafe {
                    windows_sys::Win32::System::JobObjects::TerminateJobObject(job.0, 1);
                }
            }
        }
        #[cfg(unix)]
        {
            if let Some(pgid) = self.pgid {
                unsafe {
                    libc::killpg(pgid as libc::pid_t, libc::SIGKILL);
                }
            }
        }
    }
}

#[cfg(windows)]
struct JobHandle(windows_sys::Win32::Foundation::HANDLE);

// A Job Object handle is a standard kernel handle: operations on it are thread-safe.
#[cfg(windows)]
unsafe impl Send for JobHandle {}
#[cfg(windows)]
unsafe impl Sync for JobHandle {}

#[cfg(windows)]
impl Drop for JobHandle {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// Resume all threads of a process started with `CREATE_SUSPENDED`.
/// Returns `true` if at least one thread was resumed.
#[cfg(windows)]
fn resume_process(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME};

    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot.is_null() || snapshot == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry = THREADENTRY32 {
            dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut resumed = false;
        if Thread32First(snapshot, &mut entry) != 0 {
            loop {
                if entry.th32OwnerProcessID == pid {
                    let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                    if !thread.is_null() {
                        if ResumeThread(thread) != u32::MAX {
                            resumed = true;
                        }
                        CloseHandle(thread);
                    }
                }
                if Thread32Next(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
        resumed
    }
}

#[cfg(windows)]
fn create_kill_on_close_job() -> Option<JobHandle> {
    use std::mem::size_of;

    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    unsafe {
        let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if handle.is_null() {
            return None;
        }

        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            &info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION as *const core::ffi::c_void,
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            CloseHandle(handle);
            return None;
        }
        Some(JobHandle(handle))
    }
}
