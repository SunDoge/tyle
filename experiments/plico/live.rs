//! Exercise the updates example's real async import during continuous animation.
use super::*;
use std::{
    pin::Pin,
    task::{Context, Poll, Waker},
};
#[path = "feed.rs"]
mod feed;

#[derive(Tyle, Clone, PartialEq, Default)]
pub(super) struct State {
    message: String,
}
type Job = Pin<Box<dyn Future<Output = Result<feed::Reply, Error>>>>;
pub(super) struct Network {
    source: feed::Source,
    pending: Option<Job>,
    received: usize,
}
impl Network {
    pub(super) fn new() -> Result<Self, Error> {
        Ok(Self {
            source: feed::Source::new(&std::env::var("PLICO_FEED")?)?,
            pending: None,
            received: 0,
        })
    }
    pub(super) fn tick(&mut self, frame: usize, panel: &mut Panel<State>) {
        if frame.is_multiple_of(120) {
            assert!(self.pending.is_none(), "previous request still in flight");
            self.pending = Some(Box::pin(self.source.clone().load()));
        }
        let Some(job) = &mut self.pending else { return };
        // This probe unconditionally requests the next frame. The interactive
        // updates example uses a real waker so it can sleep between events.
        if let Poll::Ready(reply) = job.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            let message = reply.unwrap().unwrap();
            self.received += 1;
            assert_eq!(message, format!("Version {} · ok", self.received));
            panel
                .set_state(State {
                    message: message.clone(),
                })
                .unwrap();
            assert_eq!(panel.last_updates(), 1);
            assert_eq!(panel.values[0].text(), message);
            self.pending = None;
        }
    }
    pub(super) fn finish(&self, frames: usize) {
        assert_eq!(self.received, frames.div_ceil(120));
        eprintln!("responses={}", self.received);
    }
}
