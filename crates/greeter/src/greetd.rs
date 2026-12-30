use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use glass_shell::pam::Secret;
use greetd_ipc::codec::SyncCodec;
use greetd_ipc::{AuthMessageType, ErrorType, Request, Response};
use zeroize::Zeroize;

use crate::sessions::Start;

pub const SOCKET_ENV: &str = "GREETD_SOCK";

pub trait Front {
    fn note(&mut self, text: &str, error: bool);
    fn ask(&mut self, prompt: &str, secret: bool) -> Option<Secret>;
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Started,
    Accepted,
    Cancelled,
    Refused,
    Failed(String),
}

pub struct Attempt {
    pub user: String,
    pub password: Secret,
    pub start: Option<Start>,
}

pub fn socket() -> Option<PathBuf> {
    std::env::var_os(SOCKET_ENV).map(PathBuf::from)
}

pub fn connect(socket: Option<&Path>) -> Result<UnixStream> {
    let socket =
        socket.with_context(|| format!("{SOCKET_ENV} is not set, greetd did not start this"))?;
    UnixStream::connect(socket).with_context(|| format!("reach greetd at {}", socket.display()))
}

pub fn login(socket: Option<&Path>, attempt: Attempt, front: &mut dyn Front) -> Outcome {
    let started = Instant::now();
    let user = attempt.user.clone();
    log::info!("signing in {user}");
    let outcome = connect(socket).and_then(|mut stream| {
        let done = converse(&mut stream, attempt, front);
        if !matches!(done, Ok(Outcome::Started))
            && let Err(e) = exchange(&mut stream, Request::CancelSession)
        {
            log::warn!("could not cancel the greetd session: {e:#}");
        }
        done
    });
    let outcome = outcome.unwrap_or_else(|e| Outcome::Failed(format!("{e:#}")));
    log::info!(
        "sign in of {user}: {outcome:?} after {} ms",
        started.elapsed().as_millis()
    );
    outcome
}

fn converse(stream: &mut UnixStream, attempt: Attempt, front: &mut dyn Front) -> Result<Outcome> {
    let mut password = Some(attempt.password).filter(|p| !p.is_empty());
    let mut response = exchange(
        stream,
        Request::CreateSession {
            username: attempt.user,
        },
    )?;
    loop {
        match response {
            Response::Success => break,
            Response::Error {
                error_type: ErrorType::AuthError,
                description,
            } => {
                log::info!("greetd refused: {description}");
                return Ok(Outcome::Refused);
            }
            Response::Error { description, .. } => bail!("greetd: {description}"),
            Response::AuthMessage {
                auth_message_type,
                auth_message,
            } => {
                let prompt = auth_message.trim();
                let answer = match auth_message_type {
                    AuthMessageType::Secret => {
                        match password.take().or_else(|| front.ask(prompt, true)) {
                            Some(answer) => Some(answer),
                            None => return Ok(Outcome::Cancelled),
                        }
                    }
                    AuthMessageType::Visible => match front.ask(prompt, false) {
                        Some(answer) => Some(answer),
                        None => return Ok(Outcome::Cancelled),
                    },
                    AuthMessageType::Info => {
                        front.note(prompt, false);
                        None
                    }
                    AuthMessageType::Error => {
                        log::warn!("greetd: {prompt}");
                        front.note(prompt, true);
                        None
                    }
                };
                response = exchange(
                    stream,
                    Request::PostAuthMessageResponse {
                        response: answer.map(|a| a.to_string()),
                    },
                )?;
            }
        }
    }
    let Some(Start { cmd, env }) = attempt.start else {
        return Ok(Outcome::Accepted);
    };
    log::info!("starting {cmd:?} with {env:?}");
    match exchange(stream, Request::StartSession { cmd, env })? {
        Response::Success => Ok(Outcome::Started),
        Response::Error { description, .. } => bail!("the session did not start: {description}"),
        Response::AuthMessage { .. } => bail!("greetd asked a question instead of starting"),
    }
}

fn exchange(stream: &mut UnixStream, mut request: Request) -> Result<Response> {
    let sent = request.write_to(stream);
    if let Request::PostAuthMessageResponse {
        response: Some(secret),
    } = &mut request
    {
        secret.zeroize();
    }
    sent.context("send to greetd")?;
    Response::read_from(stream).context("read from greetd")
}
