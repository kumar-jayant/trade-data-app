//! Bounded subprocess I/O. A Windows job object owns the whole process tree.
use anyhow::{ensure, Context, Result};
use std::{
    io::{Read, Write},
    process::{Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

pub struct Output {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

fn drain(mut pipe: impl Read) -> Result<Vec<u8>> {
    const CAP: usize = 512 * 1024;
    let mut captured = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        let count = pipe.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        let retained = count.min(CAP.saturating_sub(captured.len()));
        captured.extend_from_slice(&buffer[..retained]);
    }
    Ok(captured)
}

pub fn run(
    command: &mut Command,
    input: Vec<u8>,
    time_limit: Duration,
    mut active: impl FnMut() -> Result<bool>,
) -> Result<Output> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    let tree = Tree::new()?;
    let mut child = command.spawn().context("PROCESS_START")?;
    if let Err(error) = tree.attach(&child) {
        if child.try_wait()?.is_none() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    }
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let input = std::thread::spawn(move || stdin.write_all(&input));
    let stdout = std::thread::spawn(move || drain(stdout));
    let stderr = std::thread::spawn(move || drain(stderr));
    let start = Instant::now();
    let status = (|| loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        ensure!(active()?, "CANCELLED");
        ensure!(start.elapsed() < time_limit, "TIMEOUT");
        std::thread::sleep(Duration::from_millis(150));
    })();
    drop(tree);
    if status.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let status = status?;
    let _ = input.join();
    let stdout = stdout
        .join()
        .map_err(|_| anyhow::anyhow!("PROCESS_OUTPUT"))??;
    let stderr = stderr
        .join()
        .map_err(|_| anyhow::anyhow!("PROCESS_OUTPUT"))??;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

#[cfg(windows)]
struct Tree(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Tree {
    fn new() -> Result<Self> {
        use windows_sys::Win32::System::JobObjects::*;
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        ensure!(!handle.is_null(), "PROCESS_ISOLATION");
        let job = Self(handle);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&limits) as u32,
            )
        };
        ensure!(ok != 0, "PROCESS_ISOLATION");
        Ok(job)
    }

    fn attach(&self, child: &std::process::Child) -> Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        let ok = unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle().cast()) };
        ensure!(ok != 0, "PROCESS_ISOLATION");
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for Tree {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(not(windows))]
struct Tree;

#[cfg(not(windows))]
impl Tree {
    fn new() -> Result<Self> {
        Ok(Self)
    }
    fn attach(&self, _child: &std::process::Child) -> Result<()> {
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn captures_output_from_a_windows_child() {
        let mut process = Command::new("cmd.exe");
        process.args(["/d", "/c", "echo READY"]);
        let output = run(&mut process, Vec::new(), Duration::from_secs(5), || {
            Ok(true)
        })
        .unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "READY");
    }

    #[test]
    fn cancels_a_windows_child() {
        let mut process = Command::new("cmd.exe");
        process.args(["/d", "/c", "ping -n 10 127.0.0.1 >nul"]);
        let result = run(&mut process, Vec::new(), Duration::from_secs(5), || {
            Ok(false)
        });
        assert_eq!(result.err().unwrap().to_string(), "CANCELLED");
    }
}
