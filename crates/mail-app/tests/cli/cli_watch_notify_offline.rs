//! The words typed after `watch`, `notify` and `offline`, as the commands they run. What the
//! commands do is `mail-core`'s (`notifications.rs`, `offline_sync.rs`, `sync_path.rs`).

use crate::cli_mail::parse;

#[test]
fn the_command_line_can_silence_a_watch_and_change_the_setting() {
    use mail_app::cli::{Command, Switch, WatchNotify};
    let args = |s: &str| s.split(' ').map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(
        parse(&args("watch")),
        Ok(Command::Watch {
            notify: WatchNotify::AsSet,
            wait: false
        })
    );
    assert_eq!(
        parse(&args("watch --no-notify")),
        Ok(Command::Watch {
            notify: WatchNotify::Never,
            wait: false
        })
    );
    // The login item's watch waits for mailo.app's to end rather than ending itself.
    assert_eq!(
        parse(&args("watch --wait")),
        Ok(Command::Watch {
            notify: WatchNotify::AsSet,
            wait: true
        })
    );
    assert_eq!(
        parse(&args("watch --wait --no-notify")),
        Ok(Command::Watch {
            notify: WatchNotify::Never,
            wait: true
        })
    );
    assert!(parse(&args("watch --wait --wait")).is_err());
    assert_eq!(
        parse(&args("notify off")),
        Ok(Command::Notify {
            set: Some(Switch::Off)
        })
    );
    assert_eq!(
        parse(&args("notify on")),
        Ok(Command::Notify {
            set: Some(Switch::On)
        })
    );
    assert_eq!(parse(&args("notify")), Ok(Command::Notify { set: None }));
    assert!(parse(&args("notify loudly")).is_err());
}

#[test]
fn the_command_line_sets_one_account_and_says_where_each_stands() {
    use mail_app::cli::{Command, Switch};
    let args = |s: &str| s.split(' ').map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(
        parse(&args("offline me@example.test on")),
        Ok(Command::Offline {
            account: Some("me@example.test".to_owned()),
            set: Some(Switch::On),
        })
    );
    assert_eq!(
        parse(&args("offline me@example.test off")),
        Ok(Command::Offline {
            account: Some("me@example.test".to_owned()),
            set: Some(Switch::Off),
        })
    );
    assert_eq!(
        parse(&args("offline")),
        Ok(Command::Offline {
            account: None,
            set: None
        })
    );
    assert!(parse(&args("offline me@example.test always")).is_err());
}
