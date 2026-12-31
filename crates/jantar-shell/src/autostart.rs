//! `jantar-shell autostart`: start the session's XDG autostart programs once, at login
//! (labwc's autostart script runs it, so a restart of the shell does not start them
//! again), and a polkit agent when none of them is one.
//!
//! `jantar-shell autostart --list` shows every entry and why it is or is not started.

use std::process::{Command, ExitCode, Stdio};

use jantar_xdg::apps::{current_desktops, program_exists};
use jantar_xdg::autostart::{self, Autostart};

pub fn main(args: &[String]) -> ExitCode {
    let list = match args {
        [] => false,
        [a] if a == "--list" => true,
        _ => {
            eprintln!("usage: jantar-shell autostart [--list]");
            return ExitCode::from(2);
        }
    };
    let desktops = current_desktops();
    let desktops: Vec<&str> = desktops.iter().map(String::as_str).collect();
    let entries = autostart::scan(&autostart::dirs(), &desktops, &program_exists);
    if list {
        for a in &entries {
            match a.skip {
                Some(why) => println!("skip  {}  ({})", a.id, why.as_str()),
                None => println!("start {}  {}", a.id, a.command.join(" ")),
            }
        }
        return ExitCode::SUCCESS;
    }
    wait_for_shell();
    let mut agent = false;
    for a in entries.iter().filter(|a| a.skip.is_none()) {
        agent |= autostart::is_polkit_agent(&a.command);
        start(a);
    }
    if !agent {
        match autostart::find_polkit_agent(&program_exists) {
            Some(program) => {
                println!("autostart: polkit agent {program}");
                run(&[program], None, false);
            }
            None => println!("autostart: no polkit agent installed"),
        }
    }
    ExitCode::SUCCESS
}

/// Wait (at most 5 s) until jantar-shell answers, so it owns the tray watcher and the
/// notification service before applets and daemons look for them.
fn wait_for_shell() {
    for _ in 0..50 {
        if crate::ipc::send("version").is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    println!("autostart: jantar-shell does not answer, starting the programs anyway");
}

fn start(a: &Autostart) {
    let Some(cmd) = jantar_xdg::terminal::command_for(a.command.clone(), a.terminal) else {
        println!("autostart: {}: needs a terminal, none installed", a.id);
        return;
    };
    println!("autostart: {}: {}", a.id, cmd.join(" "));
    run(&cmd, a.dir.as_deref(), a.background);
}

/// Start `cmd` in its own process group, not waited for: this process ends right away
/// and the programs live on with the session. One in the `background` shows no colours, so it
/// goes without Qt's: with Plasma installed they load all of Plasma's look (KDE Connect's
/// service took 75 MB with them, 23 MB without).
fn run(cmd: &[String], dir: Option<&std::path::Path>, background: bool) {
    use std::os::unix::process::CommandExt;
    let Some((program, args)) = cmd.split_first() else {
        return;
    };
    let mut c = Command::new(program);
    c.args(args).stdin(Stdio::null()).process_group(0);
    if let Some(dir) = dir.filter(|d| d.is_dir()) {
        c.current_dir(dir);
    }
    if background && crate::qt::in_session() {
        for name in crate::qt::SESSION_VARS {
            c.env_remove(name);
        }
    }
    if let Err(e) = c.spawn() {
        println!("autostart: {program}: {e}");
    }
}
