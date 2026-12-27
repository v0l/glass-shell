use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use polkit_agent::Session;

use crate::flow::{Conversation, Report, Secret, Signal, Start};

struct Helper {
    answers: async_channel::Sender<Secret>,
}

impl Conversation for Helper {
    fn respond(&self, secret: Secret) {
        if self.answers.send_blocking(secret).is_err() {
            log::warn!("the helper session had already ended");
        }
    }
}

pub fn polkit() -> Start {
    Arc::new(|uid, cookie, report| {
        let (answers, incoming) = async_channel::unbounded();
        let cookie = Secret::new(cookie.to_string());
        let spawned = std::thread::Builder::new()
            .name("polkit-helper".into())
            .spawn(move || converse(uid, &cookie, report, incoming));
        if let Err(e) = spawned {
            log::error!("start the helper thread: {e}");
        }
        Box::new(Helper { answers })
    })
}

fn converse(uid: u32, cookie: &str, report: Report, incoming: async_channel::Receiver<Secret>) {
    let context = glib::MainContext::new();
    let ran = context.with_thread_default(|| {
        let main = glib::MainLoop::new(Some(&context), false);
        let done = Rc::new(Cell::new(false));
        let report = Rc::new(report);
        let identity = polkit::UnixUser::new(uid as i32);
        let session = Session::new(&identity, cookie);
        let say = report.clone();
        session.connect_request(move |_, text, echo| {
            say(Signal::Prompt {
                text: text.to_string(),
                echo,
            })
        });
        let say = report.clone();
        session.connect_show_info(move |_, text| say(Signal::Info(text.to_string())));
        let say = report.clone();
        session.connect_show_error(move |_, text| say(Signal::Error(text.to_string())));
        let (say, quit, ended) = (report.clone(), main.clone(), done.clone());
        session.connect_completed(move |_, gained| {
            ended.set(true);
            say(Signal::Done(gained));
            quit.quit();
        });
        session.initiate();
        let talking = session.clone();
        context.spawn_local(async move {
            while let Ok(secret) = incoming.recv().await {
                talking.response(&secret);
            }
            talking.cancel();
        });
        if !done.get() {
            main.run();
        }
    });
    if let Err(e) = ran {
        log::error!("run the helper session: {e}");
    }
}
