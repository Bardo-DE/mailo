//! Taking the lock, opening the door, and what is left when the agent goes.
//!
//! These run on the machine's real filesystem, in a temporary directory, because the properties
//! being checked are the ones the kernel provides. The one claim that needs a second process, a
//! killed agent locking nobody out, runs this test binary again as the agent.

use mail_core::agent::ipc::local::{Agent, Error, spawn};
use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

/// A name no other test, and no other run, will use: a Windows pipe's namespace is the
/// machine's, so a directory of its own is not isolation enough there.
fn unique_name() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(
        "t{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn agent_in(dir: &std::path::Path) -> Agent {
    Agent::within(&unique_name(), dir).unwrap()
}

/// Poll until `done`, for up to ten seconds.
fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "gave up waiting until {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

mod one_per_user {
    use super::*;

    #[test]
    fn a_second_agent_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let agent = agent_in(dir.path());
        let _first = agent.listen().expect("the first one becomes the agent");
        assert!(matches!(agent.listen(), Err(Error::AlreadyRunning)));
    }

    #[test]
    #[cfg(unix)]
    fn it_is_the_lock_that_refuses_and_not_the_socket() {
        // Taking the socket away from under a running agent leaves nothing for a check that
        // reads the filesystem to find, and the second agent must still be refused.
        let dir = tempfile::tempdir().unwrap();
        let agent = agent_in(dir.path());
        let _first = agent.listen().unwrap();
        let socket = agent.socket().expect("unix");
        std::fs::remove_file(socket).unwrap();
        assert!(matches!(agent.listen(), Err(Error::AlreadyRunning)));
    }

    #[test]
    fn the_lock_goes_with_the_agent_and_its_file_stays() {
        let dir = tempfile::tempdir().unwrap();
        let agent = agent_in(dir.path());
        drop(agent.listen().unwrap());
        // Unlinking the lock file would reintroduce the race it exists to close.
        assert!(agent.address().lock.exists());
        agent
            .listen()
            .expect("a leftover lock file locks nobody out");
    }

    #[test]
    fn asking_whether_one_is_running_does_not_start_one() {
        let dir = tempfile::tempdir().unwrap();
        let agent = agent_in(dir.path());
        assert!(!agent.is_running());
        assert!(
            !agent.address().lock.exists(),
            "asking creates nothing: it must not take the lock a starting agent is about to ask for"
        );
        let _live = agent.listen().unwrap();
        assert!(agent.is_running());
    }
}

#[cfg(unix)]
mod trusted_directories {
    use super::*;
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};

    fn home_of(agent: &Agent) -> std::path::PathBuf {
        agent.address().lock.parent().unwrap().to_path_buf()
    }

    #[test]
    fn the_agent_directory_is_made_for_this_user_alone() {
        let dir = tempfile::tempdir().unwrap();
        let agent = agent_in(dir.path());
        let _door = agent.listen().unwrap();
        let meta = std::fs::metadata(home_of(&agent)).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o700);
        let ours = std::fs::metadata(dir.path()).unwrap().uid();
        assert_eq!(meta.uid(), ours);
    }

    #[test]
    fn a_symlinked_agent_directory_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let name = unique_name();
        symlink(elsewhere.path(), dir.path().join(&name)).unwrap();
        let agent = Agent::within(&name, dir.path()).unwrap();
        assert!(matches!(agent.listen(), Err(Error::Unsafe(_))));
    }

    #[test]
    fn a_loose_directory_of_ours_is_tightened() {
        let dir = tempfile::tempdir().unwrap();
        let agent = agent_in(dir.path());
        let home = home_of(&agent);
        std::fs::create_dir(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _door = agent.listen().unwrap();
        let mode = std::fs::metadata(&home).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn a_symlinked_lock_file_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let agent = agent_in(dir.path());
        let home = home_of(&agent);
        std::fs::create_dir(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        let target = elsewhere.path().join("target");
        symlink(&target, &agent.address().lock).unwrap();
        assert!(matches!(agent.listen(), Err(Error::Io { .. })));
        assert!(!target.exists(), "nothing was created through the link");
    }

    #[test]
    fn a_connected_peer_of_ours_is_accepted() {
        // The peer's uid is checked against ours on connect (Linux); a client of this same user
        // is the case that must pass. Another user's socket cannot be made without privilege.
        let dir = tempfile::tempdir().unwrap();
        let agent = agent_in(dir.path());
        let door = agent.listen().unwrap();
        let _client = agent.connect().unwrap().expect("our own agent answers");
        door.accept().unwrap();
    }
}

mod the_door {
    use super::*;

    #[test]
    fn a_client_reaches_the_agent_and_is_answered() {
        let dir = tempfile::tempdir().unwrap();
        let agent = agent_in(dir.path());
        let door = agent.listen().unwrap();
        let served = std::thread::spawn(move || {
            let mut client = door.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&mut client).read_line(&mut line).unwrap();
            client.write_all(line.as_bytes()).unwrap();
            client.flush().unwrap();
        });

        let mut knocked = agent.connect().unwrap().expect("somebody is home");
        knocked.write_all(b"hello\n").unwrap();
        knocked.flush().unwrap();
        let mut back = String::new();
        BufReader::new(&mut knocked).read_line(&mut back).unwrap();
        assert_eq!(back, "hello\n");
        served.join().unwrap();
    }

    #[test]
    fn nobody_home_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(agent_in(dir.path()).connect().unwrap().is_none());
    }

    #[test]
    #[cfg(unix)]
    fn a_socket_left_by_a_killed_agent_is_not_mistaken_for_a_live_one_and_is_rebound() {
        let dir = tempfile::tempdir().unwrap();
        let agent = agent_in(dir.path());
        let socket = agent.socket().expect("unix").to_path_buf();
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        // A raw listener, because `Listening` unlinks on the way out and a killed process runs no
        // destructors: this is the residue of `kill -9`, not of an exit.
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        assert!(socket.exists());
        eventually("the dropped listener's socket went stale", || {
            std::os::unix::net::UnixStream::connect(&socket).is_err()
        });

        assert!(agent.connect().unwrap().is_none());
        assert!(!agent.is_running());
        let _door = agent
            .listen()
            .expect("a stale socket is cleared, not obeyed");
        assert!(agent.is_running());
    }

    #[test]
    #[cfg(unix)]
    fn leaving_by_the_front_door_takes_the_socket_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let agent = agent_in(dir.path());
        let door = agent.listen().unwrap();
        let socket = agent.socket().expect("unix").to_path_buf();
        assert!(socket.exists());
        drop(door);
        assert!(!socket.exists(), "the socket outlived the agent");
    }
}

mod finding_or_starting {
    use super::*;

    #[test]
    fn a_running_agent_is_reused_rather_than_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let agent = agent_in(dir.path());
        let _door = agent.listen().unwrap();
        agent
            .connect_or_start(
                || panic!("it started one when another was already listening"),
                Duration::from_secs(1),
            )
            .expect("the running agent answers");
    }

    #[test]
    fn with_none_running_it_starts_one_and_waits() {
        let dir = tempfile::tempdir().unwrap();
        let agent = agent_in(dir.path());
        let starting = agent.clone();
        let mut held = None;
        agent
            .connect_or_start(
                || {
                    held = Some(starting.listen()?);
                    Ok(())
                },
                Duration::from_secs(5),
            )
            .expect("it started one and then reached it");
        assert!(held.is_some());
    }

    #[test]
    fn an_agent_that_never_answers_times_out_rather_than_hanging() {
        let dir = tempfile::tempdir().unwrap();
        let refused = agent_in(dir.path())
            .connect_or_start(|| Ok(()), Duration::from_millis(50))
            .expect_err("nothing ever listened");
        assert!(matches!(refused, Error::NeverAnswered(_)), "{refused}");
    }

    #[test]
    #[cfg(unix)]
    fn a_client_never_clears_a_socket_it_did_not_bind() {
        // A client that connects, fails and tidies can delete a socket another agent bound in
        // between. The window cannot be hit on demand, so what is asserted is the rule that
        // removes it: a client leaves the filesystem as it found it.
        let dir = tempfile::tempdir().unwrap();
        let agent = agent_in(dir.path());
        let socket = agent.socket().expect("unix").to_path_buf();
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        eventually("the dropped listener's socket went stale", || {
            std::os::unix::net::UnixStream::connect(&socket).is_err()
        });
        agent
            .connect_or_start(|| Ok(()), Duration::from_millis(200))
            .expect_err("nothing ever listened");
        assert!(socket.exists(), "the client deleted a socket not its own");
    }

    #[test]
    fn spawn_starts_this_executable_and_does_not_wait_for_it() {
        // `--list` makes the test harness print and exit; what is checked is that the child is
        // started detached and that the caller is not held up by it.
        spawn(&std::env::current_exe().unwrap(), &["--list"]).expect("this executable starts");
    }
}

/// The agent of the killed-agent test: run only when the parent test starts this binary again
/// with the directory and name in its environment, and otherwise a test that passes at once.
#[test]
fn the_agent_a_second_process_runs() {
    let (Some(dir), Some(name)) = (
        std::env::var_os("MAILO_TEST_AGENT_DIR"),
        std::env::var_os("MAILO_TEST_AGENT_NAME"),
    ) else {
        return;
    };
    let agent = Agent::within(name.to_str().unwrap(), std::path::Path::new(&dir)).unwrap();
    let _door = agent.listen().unwrap();
    // Until killed.
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// Kills and reaps its child when it goes out of scope, however the test ends.
struct KillOnDrop(std::process::Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the process may have exited already"
        )]
        let _ = self.0.kill();
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the process may have exited already"
        )]
        let _ = self.0.wait();
    }
}

fn run_agent(dir: &std::path::Path, name: &str) -> std::process::Child {
    std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "the_agent_a_second_process_runs", "--nocapture"])
        .env("MAILO_TEST_AGENT_DIR", dir)
        .env("MAILO_TEST_AGENT_NAME", name)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn a_killed_agent_locks_nobody_out_and_a_second_process_is_refused_while_it_lives() {
    // The claim the design rests on: the kernel releases an advisory lock with the process, under
    // `SIGKILL`, where no destructor runs and no timeout is needed.
    let dir = tempfile::tempdir().unwrap();
    let name = unique_name();
    let agent = Agent::within(&name, dir.path()).unwrap();

    let mut first = KillOnDrop(run_agent(dir.path(), &name));
    eventually("the first agent answers", || {
        matches!(agent.connect(), Ok(Some(_)))
    });
    assert!(
        matches!(agent.listen(), Err(Error::AlreadyRunning)),
        "a second process was let in beside a live one"
    );

    first.0.kill().unwrap();
    first.0.wait().unwrap();
    #[cfg(unix)]
    assert!(
        agent.socket().unwrap().exists(),
        "the residue of a kill is the point"
    );
    assert!(
        !matches!(agent.connect(), Ok(Some(_))),
        "nobody is behind it"
    );

    let _door = agent
        .listen()
        .expect("the dead agent's lock went with its process");
}
