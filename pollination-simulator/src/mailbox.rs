use petgraph::graph::NodeIndex;
use std::collections::VecDeque;

#[derive(Debug, Default)]
pub struct Mailbox<Message> {
    size: usize,
    inner: VecDeque<Mail<Message>>,
}

impl<Message> Mailbox<Message> {
    pub fn new(size: usize) -> Mailbox<Message> {
        Self {
            size,
            inner: VecDeque::new(),
        }
    }

    pub fn push(&mut self, from: NodeIndex, msg: Message, delivery_time: u64) {
        self.inner.push_back(Mail::new(from, msg, delivery_time));
    }

    pub fn push_mail(&mut self, mail: Mail<Message>) {
        self.inner.push_back(mail);
        if self.size > 0 && self.inner.len() > self.size {
            let _ = self.inner.pop_front();
        }
    }

    /// Used for restoring a message on an unused delivery
    pub fn push_mail_front(&mut self, mail: Mail<Message>) {
        self.inner.push_front(mail);
    }

    /// Returns a tuple of (Mail, Delivery) to fascillitate history.
    pub fn get_delivery(&mut self, wall_time: u64) -> Option<Delivery<Message>> {
        todo!("Delivery needs to factor in walltime");
        let mail = self.inner.pop_front()?;
        Some(Delivery {
            delivered: false,
            mail,
        })
    }

    pub fn iter(&self) -> impl Iterator<Item = &Mail<Message>> {
        self.inner.iter()
    }
}

#[derive(Debug)]
pub struct Delivery<Message> {
    delivered: bool,
    mail: Mail<Message>,
}

impl<Message: Clone> Delivery<Message> {
    // TODO: better name
    pub fn take(&mut self) -> Mail<Message> {
        self.delivered = true;
        self.mail.clone()
    }

    pub(crate) fn take_final(self) -> Mail<Message> {
        self.mail
    }

    pub fn delivered(&self) -> bool {
        self.delivered
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail<Message> {
    pub from: NodeIndex,
    pub msg: Message,
    pub delivery_time: u64,
}

impl<M> Mail<M> {
    pub fn new(from: NodeIndex, msg: M, delivery_time: u64) -> Mail<M> {
        Self {
            from,
            msg,
            delivery_time,
        }
    }
}
