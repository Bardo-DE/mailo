//! Server-side rules: a ManageSieve session driven on a socket, and the push that compiles an
//! account's rules and vacation reply and installs them.
//!
//! The protocol is `mail_proto::sieve`; this module only connects, drives, and joins the two
//! connections a push needs — one to learn what the server's Sieve can do, one to install a
//! script written for exactly that.

use crate::runtime::RuntimeError;
use jiff::Timestamp;
use mail_backends::socket::drive::drive;
use mail_domain::{Endpoint, Rule, SenderPattern, Vacation};
use mail_net::{NetError, Transport, within};
use mail_proto::Credential;
pub use mail_proto::sieve::Pushed;
use mail_proto::sieve::{
    Places, SieveJob, SieveLogin, SieveOutcome, SieveSession, Takeover, compile,
};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// The longest a connection to a ManageSieve server is waited for. Shorter than the transport's
/// own wait: where the server is has been guessed ([`mail_proto::sieve::endpoint`]), a host with
/// none may answer nothing at all, and a pass waits on this.
const OPENING: Duration = Duration::from_secs(5);

/// Who to sign in as.
///
/// `Debug` is derived: [`Credential`]'s own redacts the secret.
#[derive(Debug, Clone)]
pub struct SieveAuth {
    pub username: String,
    pub credential: Credential,
    /// The name this client's script goes by on the server, and who the script says wrote it.
    pub script_name: String,
}

/// Do one job on the account's ManageSieve server.
pub async fn manage(
    endpoint: &Endpoint,
    auth: &SieveAuth,
    job: SieveJob,
    cancel: &CancellationToken,
) -> Result<SieveOutcome, RuntimeError> {
    let connect = Transport::connect(&endpoint.host, endpoint.port, endpoint.tls);
    let mut transport = within(OPENING, "connecting", connect).await?;
    let mut session = SieveSession::new(
        SieveLogin {
            host: endpoint.host.clone(),
            port: endpoint.port,
            tls: endpoint.tls,
            username: auth.username.clone(),
            credential: auth.credential.clone(),
            script_name: auth.script_name.clone(),
        },
        job,
    );
    Ok(drive(&mut session, &mut transport, cancel).await?)
}

/// What an account is to run: the blocked senders, its rules, its vacation reply, and where its
/// folders are.
#[derive(Debug, Clone, Copy)]
pub struct Wanted<'a> {
    pub rules: &'a [Rule],
    pub blocked: &'a [SenderPattern],
    pub vacation: Option<&'a Vacation>,
    pub places: &'a Places,
}

/// Compile `blocked`, `rules` and `vacation` for this server and make the result its active script — or,
/// when nothing in them can run there, take this client's script down.
///
/// Two connections: the first reads the server's Sieve extensions, so the script is written for
/// what it runs rather than for what a server usually runs. `now` places a dated vacation reply
/// on a server that cannot test dates itself.
pub async fn push(
    endpoint: &Endpoint,
    auth: &SieveAuth,
    wanted: Wanted<'_>,
    takeover: Takeover,
    now: Timestamp,
    cancel: &CancellationToken,
) -> Result<Pushed, RuntimeError> {
    let Wanted {
        rules,
        blocked,
        vacation,
        places,
    } = wanted;
    let caps = match manage(endpoint, auth, SieveJob::Status, cancel).await? {
        SieveOutcome::Status { caps, .. } => caps,
        other => {
            return Err(RuntimeError::Net(NetError::Unsupported(format!(
                "a status request answered as {other:?}"
            ))));
        }
    };
    let compiled = compile(
        rules,
        blocked,
        vacation,
        &caps.sieve,
        places,
        &auth.script_name,
        now,
    );
    let job = if compiled.is_empty() {
        SieveJob::Remove
    } else {
        SieveJob::Install {
            script: compiled.script.clone(),
            takeover,
        }
    };
    let outcome = manage(endpoint, auth, job, cancel).await?;
    Ok(Pushed { compiled, outcome })
}
