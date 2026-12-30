#![allow(dead_code)]

use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::mpsc;

use greetd_ipc::codec::SyncCodec;
use greetd_ipc::{AuthMessageType, ErrorType, Request, Response};

pub struct Fake {
    pub socket: PathBuf,
    pub seen: mpsc::Receiver<String>,
    _dir: tempfile::TempDir,
}

pub fn secret(prompt: &str) -> Response {
    Response::AuthMessage {
        auth_message_type: AuthMessageType::Secret,
        auth_message: prompt.into(),
    }
}

pub fn says(kind: AuthMessageType, text: &str) -> Response {
    Response::AuthMessage {
        auth_message_type: kind,
        auth_message: text.into(),
    }
}

pub fn refused() -> Response {
    Response::Error {
        error_type: ErrorType::AuthError,
        description: "pam_authenticate: AUTH_ERR".into(),
    }
}

pub fn broken(why: &str) -> Response {
    Response::Error {
        error_type: ErrorType::Error,
        description: why.into(),
    }
}

fn told(request: &Request) -> String {
    match request {
        Request::CreateSession { username } => format!("create {username}"),
        Request::PostAuthMessageResponse { response } => {
            format!("answer {}", response.as_deref().unwrap_or("-"))
        }
        Request::StartSession { cmd, env } => {
            format!("start {} | {}", cmd.join(" "), env.join(" "))
        }
        Request::CancelSession => "cancel".into(),
    }
}

impl Fake {
    pub fn new(mut reply: impl FnMut(&Request) -> Option<Response> + Send + 'static) -> Fake {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("greetd.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (tell, seen) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                while let Ok(request) = Request::read_from(&mut stream) {
                    let _ = tell.send(told(&request));
                    let answer = match request {
                        Request::CancelSession => Some(Response::Success),
                        ref other => reply(other),
                    };
                    let Some(answer) = answer else { break };
                    answer.write_to(&mut stream).unwrap();
                }
            }
        });
        Fake {
            socket,
            seen,
            _dir: dir,
        }
    }

    pub fn password(wanted: &'static str) -> Fake {
        Fake::new(move |request| {
            Some(match request {
                Request::CreateSession { .. } => secret("Password:"),
                Request::PostAuthMessageResponse { response } => {
                    match response.as_deref() == Some(wanted) {
                        true => Response::Success,
                        false => refused(),
                    }
                }
                _ => Response::Success,
            })
        })
    }

    pub fn requests(&self) -> Vec<String> {
        self.seen.try_iter().collect()
    }
}
