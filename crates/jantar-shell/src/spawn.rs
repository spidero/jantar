//! Starting programs from the shell (menu actions, later launchers).
//!
//! Children are reaped through a pidfd watched by the event loop: no SIGCHLD handler and
//! no thread per child. Each child gets its own process group, so a Ctrl+C in the terminal
//! that started the shell does not reach it, and its stdin is /dev/null.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use smithay_client_toolkit::reexports::calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic};

use crate::shell::Shell;

/// Start `program` with `args`; its exit is logged when it ends.
pub fn spawn<S: AsRef<std::ffi::OsStr>>(
    handle: &LoopHandle<'static, Shell>,
    program: &Path,
    args: &[S],
) -> io::Result<()> {
    spawn_in(handle, program, args, None)
}

/// [`spawn`] in working directory `dir` (a desktop entry's `Path=`), else the shell's.
pub fn spawn_in<S: AsRef<std::ffi::OsStr>>(
    handle: &LoopHandle<'static, Shell>,
    program: &Path,
    args: &[S],
    dir: Option<&Path>,
) -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(Stdio::null()).process_group(0);
    if let Some(dir) = dir.filter(|d| d.is_dir()) {
        cmd.current_dir(dir);
    }
    let mut child = cmd.spawn()?;
    let pid = child.id();
    log::info!("started {} (pid {pid})", program.display());
    // The pidfd becomes readable when the process exits.
    let pidfd = rustix::process::Pid::from_raw(pid as i32)
        .ok_or_else(|| io::Error::other("invalid pid"))
        .and_then(|p| {
            Ok(rustix::process::pidfd_open(
                p,
                rustix::process::PidfdFlags::empty(),
            )?)
        });
    let fd = match pidfd {
        Ok(fd) => fd,
        Err(e) => {
            // Cannot watch it: reap it on a small thread instead of leaving a zombie.
            log::debug!("pidfd for pid {pid} unavailable ({e}), waiting on a thread");
            std::thread::spawn(move || log_exit(pid, child.wait()));
            return Ok(());
        }
    };
    let mut child = Some(child);
    let source = Generic::new(fd, Interest::READ, Mode::Level);
    if let Err(e) = handle.insert_source(source, move |_, _, _| {
        if let Some(mut c) = child.take() {
            log_exit(pid, c.wait());
        }
        Ok(PostAction::Remove)
    }) {
        log::warn!("cannot watch pid {pid}: {e}; it stays a zombie after exiting");
    }
    Ok(())
}

fn log_exit(pid: u32, status: io::Result<std::process::ExitStatus>) {
    match status {
        Ok(s) if s.success() => log::debug!("pid {pid} exited"),
        Ok(s) => log::info!("pid {pid} exited: {s}"),
        Err(e) => log::warn!("pid {pid}: {e}"),
    }
}

/// Find a program of ours: next to the running binary first (a development build in
/// target/), then in PATH.
pub fn find_own(name: &str) -> Option<PathBuf> {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join(name)));
    let path = std::env::var_os("PATH").unwrap_or_default();
    beside
        .into_iter()
        .chain(std::env::split_paths(&path).map(|d| d.join(name)))
        .find(|p| is_executable(p))
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}
