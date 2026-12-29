//! Per-user storage, native pickers and bounded shell helpers on Windows.
use platform::system::*;
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus},
    ptr::{null, null_mut},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, LocalFree},
    Security::{
        Authorization::*, DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
        SetKernelObjectSecurity,
    },
    Storage::FileSystem::*,
    System::{JobObjects::*, ProcessStatus::*, Threading::*},
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
};

pub struct System;

fn local() -> Option<PathBuf> {
    dirs::data_local_dir().map(|p| p.join(platform::APP_ID))
}

fn reject_link(file: &File) -> io::Result<()> {
    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

impl DirectoryBackend for System {
    fn home() -> Option<OsString> {
        dirs::home_dir().map(PathBuf::into_os_string)
    }
    fn pictures() -> Option<PathBuf> {
        dirs::picture_dir()
    }
    fn config() -> Option<PathBuf> {
        dirs::config_dir().map(|p| p.join(platform::APP_ID))
    }
    fn state() -> Option<PathBuf> {
        local()
    }
    fn data() -> Option<PathBuf> {
        local()
    }
    fn cache() -> Option<PathBuf> {
        local().map(|p| p.join("cache"))
    }
    fn runtime() -> PathBuf {
        std::env::temp_dir()
    }
    fn private_dir(path: &Path) -> io::Result<()> {
        if !path.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        std::fs::create_dir_all(path)?;
        let dir = OpenOptions::new()
            .read(true)
            .access_mode(FILE_READ_ATTRIBUTES | WRITE_DAC)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        reject_link(&dir)?;
        if !dir.metadata()?.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        // Protect this handle from inherited grants. Owner rights and SYSTEM
        // propagate to new files as well as child directories.
        unsafe {
            let mut descriptor = null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                windows_sys::w!("D:P(A;OICI;FA;;;OW)(A;OICI;FA;;;SY)"),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let ok = SetKernelObjectSecurity(
                dir.as_raw_handle(),
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                descriptor,
            );
            let error = io::Error::last_os_error();
            LocalFree(descriptor);
            if ok == 0 {
                return Err(error);
            }
        }
        Ok(())
    }
    fn open_input(path: &Path) -> io::Result<File> {
        File::open(path)
    }
    fn open_history(path: &Path) -> io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        reject_link(&file)?;
        Ok(file)
    }
}

// Child owns the process handle (and thus reserves the PID) through wait.
// Keep its job alive across the portable pipe setup between spawn and wait.
static JOBS: LazyLock<Mutex<HashMap<u32, OwnedHandle>>> = LazyLock::new(Mutex::default);
fn owned(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}
// CREATE_SUSPENDED adds exactly one suspension. A different count means
// we cannot guarantee the child is running under the intended job.
fn resume(thread: &impl AsRawHandle) -> io::Result<()> {
    match unsafe { ResumeThread(thread.as_raw_handle()) } {
        1 => Ok(()),
        u32::MAX => Err(io::Error::last_os_error()),
        _ => Err(io::Error::other(
            "unexpected initial thread suspension count",
        )),
    }
}

#[rustversion::since(1.100)]
#[clippy::msrv = "1.100"]
fn resume_child(child: &Child) -> io::Result<()> {
    use std::os::windows::process::ChildExt;
    resume(&child.main_thread_handle())
}

// Until ChildExt is stable at the workspace MSRV, ask Windows for just
// this suspended child's sole thread. Reject ambiguity instead of guessing
// which thread to resume or letting a shell run before job assignment.
#[rustversion::before(1.100)]
fn resume_child(child: &Child) -> io::Result<()> {
    use windows_sys::Win32::{
        Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS},
        System::Diagnostics::ProcessSnapshotting::*,
    };

    fn check(status: u32) -> io::Result<()> {
        match status {
            ERROR_SUCCESS => Ok(()),
            code => Err(io::Error::from_raw_os_error(code as i32)),
        }
    }

    fn initial_thread(snapshot: HPSS, marker: HPSSWALK) -> io::Result<u32> {
        let mut entry = PSS_THREAD_ENTRY::default();
        let next = |entry: &mut PSS_THREAD_ENTRY| unsafe {
            PssWalkSnapshot(
                snapshot,
                PSS_WALK_THREADS,
                marker,
                std::ptr::from_mut(entry).cast(),
                size_of::<PSS_THREAD_ENTRY>() as u32,
            )
        };
        check(next(&mut entry))?;
        let thread = entry.ThreadId;
        match next(&mut entry) {
            ERROR_NO_MORE_ITEMS => Ok(thread),
            ERROR_SUCCESS => Err(io::Error::other("multiple threads in suspended child")),
            code => Err(io::Error::from_raw_os_error(code as i32)),
        }
    }

    // PSS handles belong to the caller. Release both even on a failed walk.
    let mut snapshot = null_mut();
    check(unsafe {
        PssCaptureSnapshot(child.as_raw_handle(), PSS_CAPTURE_THREADS, 0, &mut snapshot)
    })?;
    let mut marker = null_mut();
    let id = check(unsafe { PssWalkMarkerCreate(null(), &mut marker) }).and_then(|()| {
        let result = initial_thread(snapshot, marker);
        check(unsafe { PssWalkMarkerFree(marker) })?;
        result
    });
    check(unsafe { PssFreeSnapshot(GetCurrentProcess(), snapshot) })?;
    let thread = owned(unsafe {
        OpenThread(
            THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION,
            0,
            id?,
        )
    })?;
    // A thread ID can be reused if the child exits between the walk and open.
    if unsafe { GetProcessIdOfThread(thread.as_raw_handle()) } != child.id() {
        return Err(io::Error::other(
            "initial thread no longer belongs to child",
        ));
    }
    resume(&thread)
}

impl ProcessBackend for System {
    fn spawn_group(cmd: &mut Command) -> io::Result<Child> {
        let job = owned(unsafe { CreateJobObjectW(null(), null()) })?;
        // Suspend before assignment so even a fast shell cannot escape the job.
        let mut child = cmd
            .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW)
            .spawn()?;
        let started =
            if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0
            {
                Err(io::Error::last_os_error())
            } else {
                resume_child(&child)
            };
        if let Err(err) = started {
            child.kill()?;
            child.wait()?;
            return Err(err);
        }
        JOBS.lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(child.id(), job);
        Ok(child)
    }
    fn wait_group_with_io(
        mut child: Child,
        timeout: Duration,
        io_finished: impl Fn() -> bool,
    ) -> io::Result<ExitStatus> {
        let job = JOBS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&child.id())
            .ok_or(io::ErrorKind::InvalidInput)?;
        let start = Instant::now();
        let error = loop {
            match child.try_wait() {
                Ok(Some(status)) if io_finished() => return Ok(status),
                Err(e) => break e,
                _ if start.elapsed() >= timeout => break io::ErrorKind::TimedOut.into(),
                _ => std::thread::sleep(Duration::from_millis(5)),
            }
        };
        if unsafe { TerminateJobObject(job.as_raw_handle(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        child.wait()?;
        Err(error)
    }
    fn shell(script: &str) -> Command {
        let mut cmd = Command::new("cmd.exe");
        cmd.args(["/D", "/S", "/C"])
            .raw_arg(format!("\"{script}\""));
        cmd
    }
    fn open_target(target: impl AsRef<OsStr>) -> anyhow::Result<()> {
        let wide: Vec<_> = target.as_ref().encode_wide().chain([0]).collect();
        let result = unsafe {
            ShellExecuteW(
                null_mut(),
                windows_sys::w!("open"),
                wide.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        } as isize;
        anyhow::ensure!(result > 32, "ShellExecuteW failed ({result})");
        Ok(())
    }
    fn memory(pid: u32) -> io::Result<Memory> {
        let process =
            owned(unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid) })?;
        let mut counters = PROCESS_MEMORY_COUNTERS::default();
        if unsafe {
            GetProcessMemoryInfo(
                process.as_raw_handle(),
                &mut counters,
                size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Memory {
            resident_kb: Some(counters.WorkingSetSize as f64 / 1024.),
            peak_kb: Some(counters.PeakWorkingSetSize as f64 / 1024.),
        })
    }
}

#[cfg(feature = "dialogs")]
impl DialogBackend for System {
    fn pick(request: DialogRequest<'_>, timeout: Duration) -> anyhow::Result<Option<PathBuf>> {
        let mut dialog = rfd::FileDialog::new().set_title(request.title);
        if let Some(dir) = request.directory {
            dialog = dialog.set_directory(dir)
        }
        if !request.name.is_empty() {
            dialog = dialog.set_file_name(request.name)
        }
        for (label, extensions) in request.filters {
            dialog = dialog.add_filter(label, extensions)
        }
        let kind = request.kind;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new().spawn(move || {
            let path = match kind {
                DialogKind::Open => dialog.pick_file(),
                DialogKind::Save => dialog.save_file(),
                DialogKind::Folder => dialog.pick_folder(),
            };
            // A late picker response cannot trigger a save.
            drop(tx.send(path));
        })?;
        Ok(rx.recv_timeout(timeout)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_output_and_timeout() {
        let output = crate::process::run(
            &mut System::shell("echo shotori"),
            crate::process::Input::None,
            32,
            32,
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"shotori\r\n");
        let child = System::spawn_group(&mut System::shell("ping -n 10 127.0.0.1 >nul")).unwrap();
        assert_eq!(
            System::wait_group(child, Duration::from_millis(30))
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn failed_spawn_leaves_the_next_job_usable() {
        let dir = tempfile::tempdir().unwrap();
        let mut missing = Command::new(dir.path().join("missing.exe"));
        assert!(System::spawn_group(&mut missing).is_err());
        let child = System::spawn_group(&mut System::shell("exit /b 7")).unwrap();
        let pid = child.id();
        let status = System::wait_group(child, Duration::from_secs(5)).unwrap();
        assert_eq!(status.code(), Some(7));
        assert!(!JOBS.lock().unwrap().contains_key(&pid));
    }

    #[test]
    fn private_cache_reopens_and_rejects_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache");
        System::private_dir(&path).unwrap();
        System::private_dir(&path).unwrap();
        let file = path.join("image");
        std::fs::write(&file, b"test").unwrap();
        assert!(System::open_history(&file).is_ok());
        assert!(System::private_dir(&file).is_err());
        assert!(System::private_dir(Path::new("relative")).is_err());
    }
}
