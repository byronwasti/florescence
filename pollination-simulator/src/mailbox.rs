use petgraph::graph::NodeIndex;
use std::{
    cmp::{Ordering, Reverse},
    collections::BinaryHeap,
};

#[derive(Debug, Default)]
pub struct Mailbox<Message> {
    size: usize,
    inner: BinaryHeap<Mail<Message>>,
}

impl<Message> Mailbox<Message> {
    pub fn new(size: usize) -> Mailbox<Message> {
        Self {
            size,
            inner: BinaryHeap::new(),
        }
    }

    pub fn push(&mut self, from: NodeIndex, msg: Message, delivery_time: u64, tie_break: u64) {
        self.inner
            .push(Mail::new(from, msg, delivery_time, tie_break));
    }

    pub fn push_mail(&mut self, mail: Mail<Message>) {
        self.inner.push(mail);
    }

    /*
    /// Used for restoring a message on an unused delivery
    pub fn push_mail_front(&mut self, mail: Mail<Message>) {
        self.inner.push_front(mail);
    }
    */

    /// Returns a tuple of (Mail, Delivery) to fascillitate history.
    pub fn get_delivery(&mut self, wall_time: u64) -> Option<Delivery<Message>> {
        let front = self.inner.peek()?;
        if front.delivery_time > wall_time {
            return None;
        }

        let mail = self.inner.pop()?;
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

#[derive(Debug, Clone)]
pub struct Mail<Message> {
    pub from: NodeIndex,
    pub msg: Message,
    pub delivery_time: u64,
    pub tie_break: u64,
}

impl<M> Mail<M> {
    pub fn new(from: NodeIndex, msg: M, delivery_time: u64, tie_break: u64) -> Mail<M> {
        Self {
            from,
            msg,
            delivery_time,
            tie_break,
        }
    }
}

impl<M> Ord for Mail<M> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.delivery_time
            .cmp(&other.delivery_time)
            .then(self.tie_break.cmp(&other.tie_break))
            // Needed for min-heap
            .reverse()
    }
}

impl<M> PartialOrd for Mail<M> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<M> PartialEq for Mail<M> {
    fn eq(&self, other: &Self) -> bool {
        self.delivery_time == other.delivery_time && self.tie_break == other.tie_break
    }
}

impl<M> Eq for Mail<M> {}
