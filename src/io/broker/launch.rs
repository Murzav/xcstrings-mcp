use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::{self, JoinHandle};

pub(super) fn spawn(catalog: &Path) -> io::Result<JoinHandle<()>> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("__translation-worker")
        .arg(catalog)
        .env_clear()
        .current_dir("/")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    // Rust opens its own descriptors close-on-exec. The client that started
    // stdio may have passed extra descriptors (for example a progress pipe).
    let mut inherited = Vec::new();
    for entry in fs::read_dir("/dev/fd")? {
        if let Ok(fd @ 3..) = entry?.file_name().to_string_lossy().parse::<i32>() {
            inherited.push(fd);
        }
    }
    // SAFETY: after fork only call async-signal-safe fcntl. No allocation,
    // logging or locking. A descriptor closed since the snapshot is harmless.
    unsafe {
        command.pre_exec(move || {
            for &fd in &inherited {
                if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) < 0 {
                    let error = io::Error::last_os_error();
                    if error.raw_os_error() != Some(libc::EBADF) {
                        return Err(error);
                    }
                }
            }
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    // Reap while the MCP parent is alive without delaying a short-lived CLI.
    thread::Builder::new().spawn(move || {
        let _ = child.wait();
    })
}
