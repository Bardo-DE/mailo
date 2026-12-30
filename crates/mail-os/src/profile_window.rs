//! A Profile's window, opened from another process: a mailo of its own, started as the command line
//! starts it (`mailo --profile <id>`). One whose window is already running hands the ask to it, which
//! raises it, and ends ([`crate::handoff`]; on Windows there is no hand-off, and another window
//! opens).

use mail_core::client::profile::ProfileId;
use std::process::{Command, Stdio};

/// Open `profile`'s window, or bring it forward.
pub fn open(profile: &ProfileId) -> std::io::Result<()> {
    open_on(profile, &[])
}

/// Open `profile`'s window on `ask`, the words after `mailo` on the command line. It outlives this
/// process, and writes to none of this one's streams.
pub fn open_on(profile: &ProfileId, ask: &[String]) -> std::io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(["--profile", profile.as_str()])
        .args(ask)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // The token that started this window is spent, and is not the new one's.
        .env_remove("XDG_ACTIVATION_TOKEN");
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        /// A console program gets a console with no window.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn()?;
    // Waited for, so that one that ends while this window runs is not left a zombie.
    std::thread::Builder::new()
        .name("mailo-profile".to_owned())
        .spawn(move || match child.wait() {
            Ok(status) if status.success() => {}
            Ok(status) => log::warn!("another profile's mailo ended with {status}"),
            Err(why) => log::warn!("another profile's mailo could not be waited for: {why}"),
        })?;
    Ok(())
}
