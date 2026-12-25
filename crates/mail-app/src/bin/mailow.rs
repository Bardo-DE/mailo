//! `mailow.exe`, what the Windows Start menu and `mailto:` links run: it starts the `mailo.exe`
//! beside it with the same arguments and no console window, and ends.
//!
//! `mailo.exe` is a console program, so that the command line prints; started from the Start menu
//! it would open a console beside its window. This one has none, and what it starts has a console
//! with no window, which anything `mailo.exe` starts in turn shares.
//!
//! Built only for the Windows installer (the `windows-launcher` feature).
#![windows_subsystem = "windows"]

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};

/// The program started, in this one's folder.
const PROGRAM: &str = "mailo.exe";

/// The variable that carries what went wrong to the console that says it.
const SAID: &str = "MAILO_NOT_STARTED";

fn main() -> ExitCode {
    let started = std::env::current_exe()
        .and_then(|own| mailo(&own, std::env::args_os().skip(1)).spawn())
        .map(drop);
    match started {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            say(&format!("mailo could not be started: {why}"));
            ExitCode::FAILURE
        }
    }
}

/// The `mailo.exe` beside `own`, to be run with `args`. It is given no streams: this program has
/// none to hand on.
fn mailo(own: &Path, args: impl IntoIterator<Item = OsString>) -> Command {
    let mut command = Command::new(own.with_file_name(PROGRAM));
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        /// A console program gets a console with no window.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Show `what` in a console window of its own until a key is pressed: the one way to be heard
/// that needs no more than `std`.
fn say(what: &str) {
    let mut console = Command::new("cmd");
    // Delayed expansion (`/v:on`, `!…!`) puts the words in after `cmd` has read the line, so
    // nothing in them is run; `con` is the new window, whatever this program's streams are.
    console
        .args(["/d", "/v:on", "/c"])
        .arg(format!("echo !{SAID}!>con& pause<con>con"))
        .env(SAID, what);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
        console.creation_flags(CREATE_NEW_CONSOLE);
    }
    if let Err(why) = console.spawn().map(drop) {
        // With no console to be had, only a parent that reads this program's errors hears it.
        eprintln!("{what} ({why})");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `mailto:` link, spaces, quotes and all, reaches the `mailo.exe` in the same folder as it
    /// came.
    #[test]
    fn mailo_beside_the_launcher_gets_the_same_arguments() {
        let folder = Path::new("Program Files").join("mailo");
        let args = [
            "--profile",
            "work mail",
            "mailto:a@example.test?subject=\"hi\"&body=%26",
        ]
        .map(OsString::from);
        let command = mailo(&folder.join("mailow.exe"), args.clone());
        assert_eq!(command.get_program(), folder.join("mailo.exe").as_os_str());
        assert_eq!(command.get_args().collect::<Vec<_>>(), args);
    }
}
