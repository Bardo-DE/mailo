//! What mailo is called to the systems around it: the ids its packages, its bus names and its
//! updates carry. Plain data, here so that the program, the window, the agent and
//! the operating-system pieces name the same ones, and `packaging/` (which a test reads against
//! these) is the only other place they are written.

/// The reverse-DNS id of the application: the Linux desktop entry's name
/// (`packaging/io.github.PoHsuanLai.mailo.desktop`) and the window's app id (the Wayland `app_id`
/// and X11 `WM_CLASS`, so the desktop matches the window to its entry), the Flatpak's app id, the macOS bundle
/// identifier (`CFBundleIdentifier`), the Windows AppUserModelID, and the name the running
/// window owns on the session bus for [`HANDOFF_PATH`].
pub const BUNDLE_ID: &str = "io.github.PoHsuanLai.mailo";

/// Where the running window answers `org.freedesktop.Application` on the bus (the default
/// Profile's; another's is below it).
pub const HANDOFF_PATH: &str = "/io/github/PoHsuanLai/mailo";

/// The launch agent's label on macOS, and its property list's name (with `.plist`): the login
/// item that starts `mailo watch`.
pub const WATCH_LABEL: &str = "io.github.PoHsuanLai.mailo.watch";

/// The guide to signing Google and Microsoft accounts in with a client id of one's own.
pub const SIGN_IN_GUIDE: &str =
    "https://github.com/Bardo-DE/mailo/blob/master/docs/using.md#google-and-microsoft-accounts";

/// The root of the repository's releases API: `<this>/releases` lists them, newest first.
pub const RELEASES_API: &str = "https://api.github.com/repos/Bardo-DE/mailo";

/// The root of release files: `<this>/<tag>/<name>`.
pub const RELEASES_DOWNLOAD: &str = "https://github.com/Bardo-DE/mailo/releases/download";
