use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use zeroize::Zeroizing;

pub type Secret = Zeroizing<String>;

#[derive(Clone, Debug, PartialEq)]
pub enum Signal {
    Prompt { text: String, echo: bool },
    Info(String),
    Error(String),
    Done(bool),
}

#[derive(Debug)]
pub enum Message {
    Helper(u64, Signal),
    Withdrawn,
}

pub trait Conversation {
    fn respond(&self, secret: Secret);
}

pub type Report = Box<dyn Fn(Signal) + Send>;
pub type Start = Arc<dyn Fn(u32, &str, Report) -> Box<dyn Conversation> + Send + Sync>;
type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub struct Inbox {
    sender: async_channel::Sender<Message>,
    receiver: async_channel::Receiver<Message>,
    wake: Arc<Mutex<Option<Wake>>>,
}

impl Default for Inbox {
    fn default() -> Inbox {
        let (sender, receiver) = async_channel::unbounded();
        Inbox {
            sender,
            receiver,
            wake: Arc::default(),
        }
    }
}

impl Inbox {
    pub fn post(&self, message: Message) {
        if self.sender.send_blocking(message).is_ok() {
            self.ring();
        }
    }

    pub fn set_wake(&self, wake: Wake) {
        *self.wake.lock().unwrap_or_else(PoisonError::into_inner) = Some(wake);
        if !self.is_empty() {
            self.ring();
        }
    }

    fn ring(&self) {
        if let Some(wake) = &*self.wake.lock().unwrap_or_else(PoisonError::into_inner) {
            wake();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.receiver.is_empty()
    }

    pub fn try_take(&self) -> Option<Message> {
        self.receiver.try_recv().ok()
    }

    pub fn wait(&self) -> Option<Message> {
        self.receiver.recv_blocking().ok()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub uid: u32,
    pub name: String,
}

#[derive(Clone)]
pub struct Request {
    pub action: String,
    pub message: String,
    pub command: Option<String>,
    pub details: Vec<(String, String)>,
    pub cookie: Secret,
    pub users: Vec<User>,
    pub preferred: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    Authenticated,
    Dismissed,
    Withdrawn,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Asked {
    pub text: String,
    pub echo: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    Info(String),
    Error(String),
}

pub const WRONG: &str = "That did not work. Try again.";
pub const STOPPED: &str =
    "The system refused before asking for anything. Press Enter to try again.";

pub struct Flow {
    request: Request,
    start: Start,
    inbox: Inbox,
    selected: usize,
    attempt: u64,
    conversation: Option<Box<dyn Conversation>>,
    asked: Option<Asked>,
    note: Option<Note>,
    answered: bool,
    wrong: bool,
    checking: bool,
    began: Instant,
    outcome: Option<Outcome>,
}

impl Flow {
    pub fn new(request: Request, start: Start, inbox: Inbox) -> Flow {
        let selected = request.preferred.min(request.users.len().saturating_sub(1));
        let mut flow = Flow {
            request,
            start,
            inbox,
            selected,
            attempt: 0,
            conversation: None,
            asked: None,
            note: None,
            answered: false,
            wrong: false,
            checking: false,
            began: Instant::now(),
            outcome: None,
        };
        flow.begin();
        flow
    }

    fn begin(&mut self) {
        self.conversation = None;
        self.asked = None;
        self.answered = false;
        self.checking = false;
        self.attempt += 1;
        let user = &self.request.users[self.selected];
        log::info!(
            "attempt {} for {} as {}",
            self.attempt,
            self.request.action,
            user.name
        );
        let (inbox, attempt) = (self.inbox.clone(), self.attempt);
        let report: Report = Box::new(move |s| inbox.post(Message::Helper(attempt, s)));
        self.conversation = Some((self.start)(user.uid, &self.request.cookie, report));
    }

    pub fn handle(&mut self, message: Message) -> bool {
        if self.outcome.is_some() {
            return false;
        }
        match message {
            Message::Withdrawn => {
                log::info!("{} withdrawn by polkit", self.request.action);
                self.finish(Outcome::Withdrawn);
            }
            Message::Helper(attempt, _) if attempt != self.attempt => return false,
            Message::Helper(_, signal) => match signal {
                Signal::Prompt { text, echo } => {
                    log::info!("the helper asks for input, echo {echo}");
                    self.checking = false;
                    if matches!(self.note, Some(Note::Info(_))) {
                        self.note = self.wrong.then(|| Note::Error(WRONG.into()));
                    }
                    self.asked = Some(Asked {
                        text: text.trim().trim_end_matches(':').to_string(),
                        echo,
                    });
                }
                Signal::Info(text) => {
                    log::info!("the helper sent information");
                    self.note = Some(Note::Info(text));
                }
                Signal::Error(text) => {
                    log::warn!("the helper sent an error message");
                    self.note = Some(Note::Error(text));
                }
                Signal::Done(true) => self.finish(Outcome::Authenticated),
                Signal::Done(false) => {
                    log::warn!(
                        "attempt {} for {} failed",
                        self.attempt,
                        self.request.action
                    );
                    if self.answered {
                        self.begin();
                        self.wrong = true;
                        self.note = Some(Note::Error(WRONG.into()));
                    } else {
                        self.conversation = None;
                        self.asked = None;
                        self.checking = false;
                        self.note = Some(Note::Error(STOPPED.into()));
                    }
                }
            },
        }
        true
    }

    fn finish(&mut self, outcome: Outcome) {
        self.conversation = None;
        self.asked = None;
        self.checking = false;
        self.outcome = Some(outcome);
        log::info!(
            "{} ended {outcome:?} after {:?}",
            self.request.action,
            self.began.elapsed()
        );
    }

    pub fn submit(&mut self, secret: Secret) -> bool {
        let Some(conversation) = &self.conversation else {
            return false;
        };
        if self.asked.take().is_none() {
            return false;
        }
        self.answered = true;
        self.wrong = false;
        self.checking = true;
        self.note = None;
        conversation.respond(secret);
        true
    }

    pub fn retry(&mut self) {
        if self.outcome.is_none() && self.conversation.is_none() {
            self.note = None;
            self.begin();
        }
    }

    pub fn dismiss(&mut self) {
        if self.outcome.is_none() {
            self.finish(Outcome::Dismissed);
        }
    }

    pub fn select(&mut self, user: usize) {
        if self.outcome.is_none() && user < self.request.users.len() && user != self.selected {
            self.selected = user;
            self.wrong = false;
            self.note = None;
            self.begin();
        }
    }

    pub fn request(&self) -> &Request {
        &self.request
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn asked(&self) -> Option<&Asked> {
        self.asked.as_ref()
    }

    pub fn note(&self) -> Option<&Note> {
        self.note.as_ref()
    }

    pub fn checking(&self) -> bool {
        self.checking
    }

    pub fn stopped(&self) -> bool {
        self.conversation.is_none() && self.outcome.is_none()
    }

    pub fn outcome(&self) -> Option<Outcome> {
        self.outcome
    }

    pub fn inbox(&self) -> &Inbox {
        &self.inbox
    }
}
