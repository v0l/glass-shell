use std::collections::HashMap;

use anyhow::{Context, Result, anyhow};
use futures_lite::{StreamExt, future::block_on};
use glib::prelude::Cast;
use zbus::Connection;
use zbus_polkit::policykit1::agent::{self, Agent, Handler};
use zbus_polkit::policykit1::{AuthorityProxy, Error, Subject};

use crate::flow::{Inbox, Message, Outcome, Request, Secret, User};

const AUTHORITY: &str = "org.freedesktop.PolicyKit1";

pub struct Job {
    pub request: Request,
    pub inbox: Inbox,
    pub reply: async_channel::Sender<Outcome>,
}

struct Desk {
    jobs: async_channel::Sender<Job>,
}

struct Withdraw(Option<Inbox>);

impl Drop for Withdraw {
    fn drop(&mut self) {
        if let Some(inbox) = self.0.take() {
            inbox.post(Message::Withdrawn);
        }
    }
}

pub fn users(uids: &[u32], me: u32) -> (Vec<User>, usize) {
    let users: Vec<User> = uids
        .iter()
        .filter_map(|&uid| {
            let found = nix::unistd::User::from_uid(uid.into()).ok().flatten();
            if found.is_none() {
                log::warn!("skipped identity with uid {uid}, no such user");
            }
            found.map(|u| User { uid, name: u.name })
        })
        .collect();
    let preferred = users.iter().position(|u| u.uid == me).unwrap_or(0);
    (users, preferred)
}

fn sorted(details: &HashMap<zbus::Str<'_>, zbus::Str<'_>>) -> Vec<(String, String)> {
    let mut pairs: Vec<_> = details
        .iter()
        .map(|(k, v)| (k.as_str().to_string(), v.as_str().to_string()))
        .collect();
    pairs.sort();
    pairs
}

fn command(details: &HashMap<zbus::Str<'_>, zbus::Str<'_>>) -> Option<String> {
    ["command_line", "program"]
        .into_iter()
        .find_map(|key| details.get(&zbus::Str::from(key)))
        .map(|v| v.as_str().to_string())
}

impl Handler for Desk {
    async fn begin_authentication(&self, request: agent::Request<'_>) -> Result<(), Error> {
        let uids: Vec<u32> = request.identities.iter().filter_map(|i| i.uid()).collect();
        let (users, preferred) = users(&uids, nix::unistd::getuid().as_raw());
        log::info!(
            "asked to authenticate {} with {} usable identities of {}",
            request.action_id,
            users.len(),
            request.identities.len()
        );
        if users.is_empty() {
            log::error!("no user can authenticate {}", request.action_id);
            return Err(Error::Failed("no usable identity".into()));
        }
        let inbox = Inbox::default();
        let (reply, answer) = async_channel::bounded(1);
        let job = Job {
            request: Request {
                action: request.action_id.as_str().to_string(),
                message: request.message.as_str().to_string(),
                command: command(&request.details),
                details: sorted(&request.details),
                cookie: Secret::new(request.cookie.as_str().to_string()),
                users,
                preferred,
            },
            inbox: inbox.clone(),
            reply,
        };
        let mut withdraw = Withdraw(Some(inbox));
        if self.jobs.send(job).await.is_err() {
            return Err(Error::Failed("the agent is shutting down".into()));
        }
        let outcome = answer.recv().await;
        withdraw.0 = None;
        match outcome {
            Ok(Outcome::Authenticated) => Ok(()),
            Ok(Outcome::Dismissed | Outcome::Withdrawn) => {
                Err(Error::Cancelled("dismissed".into()))
            }
            Err(_) => Err(Error::Failed("the prompt could not be shown".into())),
        }
    }
}

pub fn locale() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
        .unwrap_or_else(|| "C".into())
}

pub fn session_id() -> Result<(String, &'static str)> {
    if let Ok(id) = std::env::var("XDG_SESSION_ID")
        && !id.is_empty()
    {
        return Ok((id, "XDG_SESSION_ID"));
    }
    let pid = std::process::id() as i32;
    let subject = polkit::UnixSession::new_for_process_sync(pid, None::<&gio::Cancellable>)
        .context("ask logind for the session")?
        .and_then(|s| s.downcast::<polkit::UnixSession>().ok())
        .ok_or_else(|| anyhow!("no login session, set XDG_SESSION_ID"))?;
    let id = subject.session_id();
    Ok((id.to_string(), "logind"))
}

async fn register(connection: &Connection, session: &str) -> Result<()> {
    let authority = AuthorityProxy::new(connection).await?;
    let subject = Subject::new_for_unix_session(session.to_string());
    authority
        .register_authentication_agent(&subject, &locale(), agent::OBJECT_PATH)
        .await
        .context("register as the authentication agent")?;
    log::info!("registered for session {session}");
    Ok(())
}

pub fn serve(session: String) -> Result<async_channel::Receiver<Job>> {
    let (jobs, incoming) = async_channel::unbounded();
    let connection = block_on(async {
        let connection = zbus::connection::Builder::system()
            .serve_at(agent::OBJECT_PATH, Agent::new(Desk { jobs }))
            .build()
            .await
            .context("connect to the system bus")?;
        anyhow::Ok(connection)
    })?;
    let mut owners = block_on(async {
        let bus = zbus::fdo::DBusProxy::new(&connection).await?;
        let owners = bus
            .receive_name_owner_changed_with_args(&[(0, AUTHORITY)])
            .await?;
        register(&connection, &session).await?;
        anyhow::Ok(owners)
    })?;
    std::thread::Builder::new()
        .name("polkit-watch".into())
        .spawn(move || {
            block_on(async {
                while let Some(change) = owners.next().await {
                    let restarted = change
                        .args()
                        .is_ok_and(|a| a.new_owner().as_ref().is_some());
                    if restarted && let Err(e) = register(&connection, &session).await {
                        log::error!("after polkit restarted: {e:#}");
                    }
                }
                log::error!("lost the system bus");
                log::logger().flush();
                std::process::exit(i32::from(glass_shell::app::FAILED));
            })
        })
        .context("start the polkit watcher")?;
    Ok(incoming)
}
