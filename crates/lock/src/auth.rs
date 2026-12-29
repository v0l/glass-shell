use std::ffi::{OsStr, OsString};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use glass_shell::pam::{self, Secret, Stack};
use nonstick::{AuthnFlags, ConversationAdapter, ErrorCode, Transaction, TransactionBuilder};

const SERVICES: [&str; 4] = ["glass-shell-lock", "swaylock", "hyprlock", "login"];

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Accepted,
    Refused,
    Broken(String),
}

pub type Check = Arc<dyn Fn(Secret) -> Verdict + Send + Sync>;

pub fn service(configured: &str) -> Result<(String, Stack)> {
    if !configured.is_empty() {
        let stack = pam::stack(configured)
            .with_context(|| format!("no PAM service file for {configured}"))?;
        return Ok((configured.to_string(), stack));
    }
    let found: Vec<(String, Stack)> = SERVICES
        .into_iter()
        .filter_map(|name| Some((name.to_string(), pam::stack(name)?)))
        .collect();
    let plain = found.iter().position(|(_, stack)| !stack.fingerprint());
    match found.into_iter().nth(plain.unwrap_or(0)) {
        Some(picked) => Ok(picked),
        None => bail!("no PAM service file for any of {SERVICES:?}"),
    }
}

pub fn user() -> Result<String> {
    let uid = nix::unistd::getuid();
    let user = nix::unistd::User::from_uid(uid)
        .context("read the user database")?
        .with_context(|| format!("no user with id {uid}"))?;
    Ok(user.name)
}

struct Answer {
    user: String,
    secret: Secret,
}

impl ConversationAdapter for Answer {
    fn prompt(&self, _: impl AsRef<OsStr>) -> nonstick::Result<OsString> {
        Ok(self.user.clone().into())
    }

    fn masked_prompt(&self, _: impl AsRef<OsStr>) -> nonstick::Result<OsString> {
        Ok(self.secret.as_str().into())
    }

    fn error_msg(&self, message: impl AsRef<OsStr>) {
        log::warn!("PAM: {}", message.as_ref().to_string_lossy());
    }

    fn info_msg(&self, message: impl AsRef<OsStr>) {
        log::info!("PAM: {}", message.as_ref().to_string_lossy());
    }
}

pub fn authenticate(service: &str, user: &str, secret: Secret) -> Verdict {
    let started = Instant::now();
    log::info!("PAM {service}: authenticating {user}");
    let verdict = if secret.contains('\0') {
        Verdict::Refused
    } else {
        converse(service, user, secret)
    };
    log::info!("PAM {service}: {verdict:?} after {:?}", started.elapsed());
    verdict
}

fn converse(service: &str, user: &str, secret: Secret) -> Verdict {
    let answer = Answer {
        user: user.to_string(),
        secret,
    };
    let done = TransactionBuilder::new_with_service(service)
        .username(user)
        .build(answer.into_conversation())
        .and_then(|mut pam| pam.authenticate(AuthnFlags::empty()));
    match done {
        Ok(()) => Verdict::Accepted,
        Err(ErrorCode::AuthenticationError | ErrorCode::MaxTries | ErrorCode::UserUnknown) => {
            Verdict::Refused
        }
        Err(code) => Verdict::Broken(code.to_string()),
    }
}

pub fn pam(service: String, user: String) -> Check {
    Arc::new(move |secret| authenticate(&service, &user, secret))
}
