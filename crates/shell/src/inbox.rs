use std::sync::{Arc, Mutex, PoisonError};

pub type Wake = Arc<dyn Fn() + Send + Sync>;

pub struct Inbox<M> {
    sender: async_channel::Sender<M>,
    receiver: async_channel::Receiver<M>,
    wake: Arc<Mutex<Option<Wake>>>,
}

impl<M> Clone for Inbox<M> {
    fn clone(&self) -> Inbox<M> {
        Inbox {
            sender: self.sender.clone(),
            receiver: self.receiver.clone(),
            wake: self.wake.clone(),
        }
    }
}

impl<M> Default for Inbox<M> {
    fn default() -> Inbox<M> {
        let (sender, receiver) = async_channel::unbounded();
        Inbox {
            sender,
            receiver,
            wake: Arc::default(),
        }
    }
}

impl<M> Inbox<M> {
    pub fn post(&self, message: M) {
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

    pub fn try_take(&self) -> Option<M> {
        self.receiver.try_recv().ok()
    }

    pub fn wait(&self) -> Option<M> {
        self.receiver.recv_blocking().ok()
    }
}
