//! Background queues only hold revocable tickets. Revoking a generation drops
//! its buffers even if a keychain prompt, OS writer or the Brain is blocked.
use super::*;
use std::{any::Any, collections::VecDeque, marker::PhantomData, sync::Condvar};

pub(super) const QUEUE_BYTES: usize = 32 * 1024 * 1024;

#[derive(Default)]
struct Pool {
    generation: Option<(u64, u64)>,
    bytes: usize,
    next: u64,
    values: HashMap<u64, (usize, Box<dyn Any + Send>)>,
}

#[derive(Clone, Default)]
pub(in crate::workers) struct Sensitive(Arc<Mutex<Pool>>);

pub(super) struct Held<T> {
    pool: Sensitive,
    id: u64,
    kind: PhantomData<T>,
}

impl Sensitive {
    pub(in crate::workers) fn reset(&self, generation: Option<(u64, u64)>) {
        let mut p = self.0.lock().unwrap();
        p.generation = generation;
        p.bytes = 0;
        let old = std::mem::take(&mut p.values);
        drop(p);
        drop(old);
    }
    pub(super) fn keep<T: Send + 'static>(
        &self,
        epoch: u64,
        revision: u64,
        value: T,
        bytes: usize,
    ) -> Option<Held<T>> {
        let mut p = self.0.lock().unwrap();
        if p.generation != Some((epoch, revision)) || bytes > QUEUE_BYTES - p.bytes {
            return None;
        }
        p.bytes += bytes;
        let id = p.next;
        p.next += 1;
        p.values.insert(id, (bytes, Box::new(value)));
        Some(Held {
            pool: self.clone(),
            id,
            kind: PhantomData,
        })
    }
}
impl<T> Held<T> {
    fn remove(&self) -> Option<Box<dyn Any + Send>> {
        let mut p = self.pool.0.lock().unwrap();
        let (bytes, value) = p.values.remove(&self.id)?;
        p.bytes -= bytes;
        Some(value)
    }
}
impl<T: 'static> Held<T> {
    pub(super) fn take(self) -> Option<T> {
        self.remove()?.downcast::<T>().ok().map(|v| *v)
    }
}
impl<T> Drop for Held<T> {
    fn drop(&mut self) {
        self.remove();
    }
}

#[derive(Default)]
struct Slots {
    control: Option<Task>,
    preview: Option<Task>,
    work: VecDeque<Task>,
}
#[derive(Default)]
pub(super) struct Queue {
    slots: Mutex<Slots>,
    wake: Condvar,
}
impl Queue {
    pub(super) fn replace(&self, control: Task) {
        let mut slots = self.slots.lock().unwrap();
        slots.work.clear();
        slots.preview = None;
        slots.control = Some(control);
        self.wake.notify_one();
    }
    // Scrolling must not fill the limited slots needed by paste and capture.
    pub(super) fn preview(&self, task: Task) {
        self.slots.lock().unwrap().preview = Some(task);
        self.wake.notify_one();
    }
    pub(super) fn push(&self, task: Task) -> bool {
        let mut slots = self.slots.lock().unwrap();
        if slots.work.len() >= 4 {
            return false;
        }
        slots.work.push_back(task);
        self.wake.notify_one();
        true
    }
    pub(super) fn next(&self) -> Option<Task> {
        let slots = self.slots.lock().unwrap();
        let (mut slots, _) = self
            .wake
            .wait_timeout_while(slots, Duration::from_millis(50), |s| {
                s.control.is_none() && s.work.is_empty() && s.preview.is_none()
            })
            .unwrap();
        slots
            .control
            .take()
            .or_else(|| slots.work.pop_front())
            .or_else(|| slots.preview.take())
    }
}
