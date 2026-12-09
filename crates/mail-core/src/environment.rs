//! What a process was started with, read once by the program and handed to the library.
//!
//! A library that reads `std::env` itself answers differently depending on who started the
//! process, and a test can only change that by writing the environment while other threads read
//! it. So nothing in this crate reads a variable: the program (`mail-app`'s `main`) builds an
//! [`Environment`] from the one place it can ([`Environment::from_lookup`]), and [`crate::Mail`]
//! carries it to the operations that take a password, a token, a client id or a hostname from
//! it. A test builds the value it wants.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

/// Which program is running, for the one thing only the installed one does on its own: fetching
/// provider icons into the person's cache. A test binary, or any other program that links this
/// crate, must not open a socket or write `~/.cache/mailo`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Program {
    /// Anything but the `mailo` binary: the default, and what every test is.
    #[default]
    Other,
    /// The `mailo` binary a person runs.
    Installed,
}

impl Program {
    /// The program an executable at `path` is. The program asks the operating system for its
    /// own path (`std::env::current_exe`) and hands it here.
    ///
    /// `mailo`, but not one under a `deps` directory, where cargo builds the test binaries.
    pub fn of_executable(path: &Path) -> Self {
        if path
            .parent()
            .and_then(|parent| parent.file_name())
            .is_some_and(|name| name == "deps")
        {
            return Program::Other;
        }
        match path.file_name().and_then(|name| name.to_str()) {
            Some("mailo") => Program::Installed,
            _ => Program::Other,
        }
    }
}

/// The variables mailo reads, parsed. Every field is "not given" until the program gives it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Environment {
    /// `MAILO_PASSWORD`: the password `account add` and `contacts sync --user` keep in the
    /// keyring. As given: an empty one is no password, which the readers decide.
    pub password: Option<String>,
    /// `MAILO_JMAP_TOKEN`: a bearer token that signs in a JMAP account where a password would.
    /// Not given when empty.
    pub jmap_token: Option<String>,
    /// `MAILO_OAUTH_CLIENT_ID`: the OAuth client to sign in with. Not given when empty.
    pub oauth_client_id: Option<String>,
    /// `MAILO_OAUTH_CLIENT_SECRET`: the secret Google issues with a client. Not given when empty.
    pub oauth_client_secret: Option<String>,
    /// `MAILO_PGP_PASSPHRASE`: the passphrase of an OpenPGP key, for scripts.
    pub pgp_passphrase: Option<OsString>,
    /// `MAILO_SMIME_PASSWORD`: the password of a PKCS#12 file, for scripts.
    pub smime_password: Option<OsString>,
    /// This machine's name, from `HOSTNAME`, else Windows's `COMPUTERNAME`.
    pub hostname: Option<String>,
    /// `XDG_RUNTIME_DIR`, as given: where the per-user agent's socket goes on Linux. The agent
    /// uses it only when it is an absolute path.
    pub runtime_dir: Option<OsString>,
    /// `TMPDIR`, else Windows's `TEMP`: on macOS, the per-user private directory the agent's
    /// socket goes in.
    pub tmpdir: Option<OsString>,
    /// `HOME`, else Windows's `USERPROFILE`: where the agent falls back to when there is no
    /// runtime or temporary directory.
    pub home: Option<OsString>,
    /// `LOCALAPPDATA`: on Windows, where the agent's lock file goes.
    pub local_app_data: Option<OsString>,
    /// `USER`, else Windows's `USERNAME`: names the agent's pipe on Windows, whose namespace is
    /// shared by every session on the machine.
    pub user: Option<String>,
    /// The path of the running program, for starting a copy of it (the daemon a client launches
    /// must be the build the client came from). Not a variable: the program says it
    /// (`std::env::current_exe`), as it does [`Environment::program`].
    pub executable: Option<PathBuf>,
    /// Which program this is. Not a variable: the program says it ([`Program::of_executable`]).
    pub program: Program,
    /// How the person keeps the hours of the day, for the times the command line writes. Not a
    /// variable here: the program decides it (`mail-app`'s `edge::clock`), and until it does it
    /// is twenty-four hours, which is what a test wants.
    pub hours: mail_logic::when::HourCycle,
}

impl Environment {
    /// The value of each variable `get` finds. The program passes
    /// `|name| std::env::var_os(name)`; a test passes a table.
    pub fn from_lookup(get: impl Fn(&str) -> Option<OsString>) -> Self {
        // a variable that is not text is not set
        let text = |name: &str| get(name).and_then(|value| value.into_string().ok());
        let given = |name: &str| text(name).filter(|value| !value.is_empty());
        Self {
            password: text("MAILO_PASSWORD"),
            jmap_token: given("MAILO_JMAP_TOKEN"),
            oauth_client_id: given("MAILO_OAUTH_CLIENT_ID"),
            oauth_client_secret: given("MAILO_OAUTH_CLIENT_SECRET"),
            pgp_passphrase: get("MAILO_PGP_PASSPHRASE"),
            smime_password: get("MAILO_SMIME_PASSWORD"),
            hostname: text("HOSTNAME").or_else(|| text("COMPUTERNAME")),
            runtime_dir: get("XDG_RUNTIME_DIR"),
            tmpdir: get("TMPDIR").or_else(|| get("TEMP")),
            home: get("HOME").or_else(|| get("USERPROFILE")),
            local_app_data: get("LOCALAPPDATA"),
            user: text("USER").or_else(|| text("USERNAME")),
            executable: None,
            program: Program::Other,
            hours: mail_logic::when::HourCycle::default(),
        }
    }
}

// By hand: most of the credentials are secrets, and a stray `{:?}` must not print them. The
// directories, user name and path are not, and are printed.
impl fmt::Debug for Environment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let said = |given: bool| if given { "<given>" } else { "<not given>" };
        f.debug_struct("Environment")
            .field("password", &said(self.password.is_some()))
            .field("jmap_token", &said(self.jmap_token.is_some()))
            .field("oauth_client_id", &self.oauth_client_id)
            .field(
                "oauth_client_secret",
                &said(self.oauth_client_secret.is_some()),
            )
            .field("pgp_passphrase", &said(self.pgp_passphrase.is_some()))
            .field("smime_password", &said(self.smime_password.is_some()))
            .field("hostname", &self.hostname)
            .field("runtime_dir", &self.runtime_dir)
            .field("tmpdir", &self.tmpdir)
            .field("home", &self.home)
            .field("local_app_data", &self.local_app_data)
            .field("user", &self.user)
            .field("executable", &self.executable)
            .field("program", &self.program)
            .field("hours", &self.hours)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[test]
    fn nothing_given_is_nothing() {
        assert_eq!(Environment::from_lookup(|_| None), Environment::default());
    }

    #[test]
    fn each_variable_lands_in_its_field() {
        let env = Environment::from_lookup(table(&[
            ("MAILO_PASSWORD", "hunter2"),
            ("MAILO_JMAP_TOKEN", "tok"),
            ("MAILO_OAUTH_CLIENT_ID", "client"),
            ("MAILO_OAUTH_CLIENT_SECRET", "shh"),
            ("MAILO_PGP_PASSPHRASE", "pgp"),
            ("MAILO_SMIME_PASSWORD", "smime"),
            ("HOSTNAME", "box"),
        ]));
        assert_eq!(env.password.as_deref(), Some("hunter2"));
        assert_eq!(env.jmap_token.as_deref(), Some("tok"));
        assert_eq!(env.oauth_client_id.as_deref(), Some("client"));
        assert_eq!(env.oauth_client_secret.as_deref(), Some("shh"));
        assert_eq!(env.pgp_passphrase, Some(OsString::from("pgp")));
        assert_eq!(env.smime_password, Some(OsString::from("smime")));
        assert_eq!(env.hostname.as_deref(), Some("box"));
    }

    #[test]
    fn an_empty_token_or_client_is_not_given_but_an_empty_password_is_kept_as_typed() {
        let env = Environment::from_lookup(table(&[
            ("MAILO_PASSWORD", ""),
            ("MAILO_JMAP_TOKEN", ""),
            ("MAILO_OAUTH_CLIENT_ID", ""),
            ("MAILO_OAUTH_CLIENT_SECRET", ""),
        ]));
        assert_eq!(env.password.as_deref(), Some(""));
        assert_eq!(env.jmap_token, None);
        assert_eq!(env.oauth_client_id, None);
        assert_eq!(env.oauth_client_secret, None);
    }

    #[test]
    fn the_agent_s_directories_and_user_are_taken_with_each_platform_s_fallback() {
        let env = Environment::from_lookup(table(&[
            ("XDG_RUNTIME_DIR", "/run/user/1"),
            ("TEMP", "C:/Temp"),
            ("USERPROFILE", "C:/Users/me"),
            ("LOCALAPPDATA", "C:/Users/me/Local"),
            ("USERNAME", "me"),
        ]));
        assert_eq!(env.runtime_dir, Some(OsString::from("/run/user/1")));
        assert_eq!(env.tmpdir, Some(OsString::from("C:/Temp")));
        assert_eq!(env.home, Some(OsString::from("C:/Users/me")));
        assert_eq!(
            env.local_app_data,
            Some(OsString::from("C:/Users/me/Local"))
        );
        assert_eq!(env.user.as_deref(), Some("me"));
        let unix = Environment::from_lookup(table(&[
            ("TMPDIR", "/tmp"),
            ("TEMP", "C:/Temp"),
            ("HOME", "/home/me"),
            ("USER", "me"),
        ]));
        assert_eq!(unix.tmpdir, Some(OsString::from("/tmp")));
        assert_eq!(unix.home, Some(OsString::from("/home/me")));
    }

    #[test]
    fn the_hostname_falls_back_to_the_name_windows_gives_it() {
        let env = Environment::from_lookup(table(&[("COMPUTERNAME", "desk")]));
        assert_eq!(env.hostname.as_deref(), Some("desk"));
        let both =
            Environment::from_lookup(table(&[("HOSTNAME", "box"), ("COMPUTERNAME", "desk")]));
        assert_eq!(both.hostname.as_deref(), Some("box"));
    }

    #[test]
    fn only_the_mailo_binary_outside_a_deps_directory_is_the_installed_program() {
        let of = |path: &str| Program::of_executable(Path::new(path));
        assert_eq!(of("/usr/bin/mailo"), Program::Installed);
        assert_eq!(of("/work/target/debug/mailo"), Program::Installed);
        assert_eq!(of("/work/target/debug/deps/mailo"), Program::Other);
        assert_eq!(
            of("/work/target/debug/deps/mail_core-0123abcd"),
            Program::Other
        );
        assert_eq!(of("/usr/bin/other"), Program::Other);
        assert_eq!(of(""), Program::Other);
    }

    #[test]
    fn this_test_binary_is_not_the_installed_program() {
        let exe = std::env::current_exe().unwrap();
        assert_eq!(Program::of_executable(&exe), Program::Other, "{exe:?}");
        assert_eq!(Environment::default().program, Program::Other);
    }

    #[test]
    fn debug_does_not_print_a_secret() {
        let env = Environment::from_lookup(table(&[
            ("MAILO_PASSWORD", "hunter2"),
            ("MAILO_JMAP_TOKEN", "tok-secret"),
            ("MAILO_PGP_PASSPHRASE", "pgp-secret"),
        ]));
        let shown = format!("{env:?}");
        for secret in ["hunter2", "tok-secret", "pgp-secret"] {
            assert!(!shown.contains(secret), "{shown}");
        }
    }
}
