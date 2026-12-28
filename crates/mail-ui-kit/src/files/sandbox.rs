//! What a Flatpak sandbox shares with the computer around it. A file written to a path the
//! sandbox does not share is written to the sandbox's own memory, without an error, and is gone
//! when mailo quits.

use std::path::{Component, Path, PathBuf};

/// The folders a write is kept in. A window is in a sandbox when there is one of these: from
/// `/.flatpak-info`, or a root context a test hands it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sandbox {
    shared: Vec<PathBuf>,
}

/// The places `/.flatpak-info` names a share by.
#[derive(Debug, Clone, Copy)]
struct Places<'a> {
    home: &'a Path,
    downloads: &'a Path,
    /// `$XDG_RUNTIME_DIR`, where the file chooser's portal hands over what was picked.
    runtime: Option<&'a Path>,
}

impl Sandbox {
    /// A sandbox that shares `shared` and nothing else.
    pub fn new(shared: Vec<PathBuf>) -> Self {
        Self { shared }
    }

    /// The sandbox this process is in, if it is in a Flatpak's.
    pub fn here() -> Option<Self> {
        // No such file: not in a Flatpak.
        let info = std::fs::read_to_string("/.flatpak-info").ok()?;
        // No home folder: nothing is shared by a name under it.
        let home = mail_core::client::config::home_dir().unwrap_or_default();
        let downloads = mail_core::client::attach::downloads_dir();
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let places = Places {
            home: &home,
            downloads: &downloads,
            runtime: runtime.as_deref(),
        };
        Some(Self::read(&info, places))
    }

    /// The writable shares `info` lists, the app's own folder, and the portal's. A share named by
    /// another of the desktop's folders than Downloads is not followed, and is refused.
    fn read(info: &str, places: Places<'_>) -> Self {
        let value = |key: &str| {
            info.lines()
                .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
        };
        let mut shared = Vec::new();
        if let Some(id) = value("name") {
            shared.push(places.home.join(".var/app").join(id));
        }
        if let Some(runtime) = places.runtime {
            shared.push(runtime.join("doc"));
        }
        // No `filesystems`: nothing of the computer's is shared.
        let listed = value("filesystems").unwrap_or_default();
        for entry in listed.split(';') {
            let (name, mode) = entry.split_once(':').unwrap_or((entry, "rw"));
            if mode == "ro" {
                continue;
            }
            let under = |root: &Path, rest: &str| root.join(rest.trim_start_matches('/'));
            match name {
                "home" => shared.push(places.home.to_owned()),
                "host" => {
                    shared.push(places.home.to_owned());
                    shared.extend(
                        ["/media", "/run/media", "/mnt", "/srv", "/opt"].map(PathBuf::from),
                    );
                }
                _ => {
                    if let Some(rest) = name.strip_prefix("xdg-download") {
                        shared.push(under(places.downloads, rest));
                    } else if let Some(rest) = name.strip_prefix("~/") {
                        shared.push(under(places.home, rest));
                    } else if name.starts_with('/') {
                        shared.push(PathBuf::from(name));
                    }
                }
            }
        }
        Self { shared }
    }

    /// Whether what is written at `path` is still there once mailo has quit.
    pub fn keeps(&self, path: &Path) -> bool {
        // `..` can climb out of a share, and a relative path is in none.
        !path.components().any(|part| part == Component::ParentDir)
            && self.shared.iter().any(|root| path.starts_with(root))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_the_sandbox_shares_is_kept() {
        let places = Places {
            home: Path::new("/home/ann"),
            downloads: Path::new("/home/ann/Downloads"),
            runtime: Some(Path::new("/run/user/1000")),
        };
        let info = "[Application]\nname=io.example.mail\n\n[Context]\nshared=network;\n\
                    filesystems=xdg-download;~/Mail;/mnt/disk;/srv/read:ro;\n";
        let sandbox = Sandbox::read(info, places);
        let cases = [
            ("/home/ann/Downloads/all.mbox", true),
            ("/home/ann/Mail/all.mbox", true),
            ("/mnt/disk/all.mbox", true),
            ("/run/user/1000/doc/ab12/Archive/all.mbox", true),
            ("/home/ann/.var/app/io.example.mail/data/all.mbox", true),
            ("/home/ann/Documents/all.mbox", false),
            ("/home/ann/Downloads/../all.mbox", false),
            ("/home/ann/Downloads2/all.mbox", false),
            ("/srv/read/all.mbox", false),
            ("/tmp/all.mbox", false),
            ("all.mbox", false),
        ];
        for (path, kept) in cases {
            assert_eq!(sandbox.keeps(Path::new(path)), kept, "{path}");
        }
    }
}
