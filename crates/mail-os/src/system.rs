//! The system mailo runs on, as a problem report names it: its name and version, and nothing of
//! the computer or the person.

/// The system's name and version, as near as it says them: `Fedora Linux 44`, `macOS 15.2`.
/// The name alone when the version cannot be read.
pub fn described() -> String {
    #[cfg(target_os = "linux")]
    {
        ["/etc/os-release", "/usr/lib/os-release"]
            .iter()
            // A system without the first file has the second; without either it is "Linux".
            .find_map(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| release(&text))
            .unwrap_or_else(|| "Linux".to_owned()) // a file that names no system says no more
    }
    #[cfg(target_os = "macos")]
    {
        const PLIST: &str = "/System/Library/CoreServices/SystemVersion.plist";
        std::fs::read_to_string(PLIST)
            // an unreadable version leaves the name
            .ok()
            .and_then(|text| product_version(&text))
            .map_or_else(|| "macOS".to_owned(), |version| format!("macOS {version}"))
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// No console window flashes up for the command.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("cmd")
            .args(["/C", "ver"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            // a command that does not run leaves the name
            .ok()
            .and_then(|out| windows_version(&String::from_utf8_lossy(&out.stdout)))
            .map_or_else(
                || "Windows".to_owned(),
                |version| format!("Windows {version}"),
            )
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        std::env::consts::OS.to_owned()
    }
}

/// `NAME` and `VERSION_ID` of an `os-release` file.
#[cfg(any(target_os = "linux", test))]
fn release(text: &str) -> Option<String> {
    let field = |key: &str| {
        text.lines().find_map(|line| {
            let value = line.strip_prefix(key)?.strip_prefix('=')?;
            let value = value.trim().trim_matches(['"', '\'']);
            (!value.is_empty()).then(|| value.to_owned())
        })
    };
    let name = field("NAME")?;
    Some(match field("VERSION_ID") {
        Some(version) => format!("{name} {version}"),
        None => name,
    })
}

/// The `ProductVersion` string of macOS's `SystemVersion.plist`.
#[cfg(any(target_os = "macos", test))]
fn product_version(plist: &str) -> Option<String> {
    let after = plist.split_once("<key>ProductVersion</key>")?.1;
    let value = after.split_once("<string>")?.1.split_once("</string>")?.0;
    Some(value.trim().to_owned())
}

/// The number in what `ver` prints: `Microsoft Windows [Version 10.0.26100.2]`. The word before
/// it is translated, so the last word inside the brackets is taken.
#[cfg(any(windows, test))]
fn windows_version(said: &str) -> Option<String> {
    let inside = said.split_once('[')?.1.split_once(']')?.0;
    inside.split_whitespace().last().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_system_says_its_version() {
        assert_eq!(
            release("NAME=\"Fedora Linux\"\nVERSION_ID=44\nPRETTY_NAME=\"x\"\n").as_deref(),
            Some("Fedora Linux 44")
        );
        assert_eq!(release("NAME=Arch\n").as_deref(), Some("Arch"));
        assert_eq!(
            product_version("<key>ProductVersion</key>\n\t<string>15.2</string>").as_deref(),
            Some("15.2")
        );
        assert_eq!(
            windows_version("\r\nMicrosoft Windows [Version 10.0.26100.2]\r\n").as_deref(),
            Some("10.0.26100.2")
        );
    }
}
