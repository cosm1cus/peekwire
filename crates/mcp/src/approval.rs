use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use serde::Serialize;
use tokio::{runtime::Handle, sync::watch, time::timeout};

/// How long the user has to decide, and a client to ask for the result.
const PATIENCE: Duration = Duration::from_secs(10 * 60);
/// More would only tire the user out.
const MAX_WAITING: usize = 10;

pub(crate) type Outcome = Result<String, String>;
type Work = Pin<Box<dyn Future<Output = Outcome> + Send>>;

/// Something an AI client wants to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Approval {
    pub id: u64,
    /// As the client calls itself.
    pub client: String,
    /// In a few words.
    pub title: String,
    /// All that it will do, as plain text.
    pub details: String,
    /// A risk that the user might not think of.
    pub warning: Option<String>,
}

/// What AI clients want to do and may only do once the user agrees.
#[derive(Default)]
pub struct Approvals(Mutex<State>);

#[derive(Default)]
struct State {
    last_id: u64,
    waiting: BTreeMap<u64, Waiting>,
    /// Decided, and not necessarily done yet.
    decided: BTreeMap<u64, (Instant, watch::Receiver<Option<Outcome>>)>,
}

struct Waiting {
    approval: Approval,
    since: Instant,
    work: Work,
    runtime: Handle,
    done: watch::Sender<Option<Outcome>>,
}

impl State {
    fn forget_old(&mut self) {
        self.waiting.retain(|_, w| w.since.elapsed() < PATIENCE);
        self.decided.retain(|id, (since, _)| {
            self.waiting.contains_key(id) || since.elapsed() < 2 * PATIENCE
        });
    }
}

impl Approvals {
    fn lock(&self) -> MutexGuard<'_, State> {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.forget_old();
        state
    }

    /// What waits for the user, oldest first.
    pub fn waiting(&self) -> Vec<Approval> {
        let state = self.lock();
        state.waiting.values().map(|w| w.approval.clone()).collect()
    }

    /// Carry something out, or not. Returns what it was about.
    pub fn decide(&self, id: u64, allow: bool) -> Result<Approval, String> {
        let waiting = self.lock().waiting.remove(&id);
        let waiting = waiting.ok_or("the AI client is no longer waiting for this")?;
        let Waiting {
            approval,
            work,
            runtime,
            done,
            ..
        } = waiting;
        if allow {
            runtime.spawn(async move { done.send_replace(Some(work.await)) });
        } else {
            let refusal = "The user did not allow this. Do not try it again in another way; ask what they want instead.";
            done.send_replace(Some(Err(refusal.to_owned())));
        }
        Ok(approval)
    }

    /// Forget everything that was not allowed yet.
    pub fn clear(&self) {
        self.lock().waiting.clear();
    }

    /// Ask the user. The id of `approval` is filled in and returned.
    pub(crate) fn ask(
        &self,
        mut approval: Approval,
        work: impl Future<Output = Outcome> + Send + 'static,
    ) -> Result<u64, String> {
        let mut state = self.lock();
        if state.waiting.len() >= MAX_WAITING {
            return Err(format!(
                "{MAX_WAITING} actions already wait for the user. Wait until they decide."
            ));
        }
        state.last_id += 1;
        let id = state.last_id;
        approval.id = id;
        let (done, result) = watch::channel(None);
        state.decided.insert(id, (Instant::now(), result));
        state.waiting.insert(
            id,
            Waiting {
                approval,
                since: Instant::now(),
                work: Box::pin(work),
                runtime: Handle::current(),
                done,
            },
        );
        Ok(id)
    }

    /// Wait for the end of an action. `None` if it is not there yet.
    pub(crate) async fn outcome(&self, id: u64, limit: Duration) -> Option<Outcome> {
        let result = self.lock().decided.get(&id).map(|(_, r)| r.clone());
        let Some(mut result) = result else {
            return Some(Err(format!("there is no action {id}, or it is too old")));
        };
        match timeout(limit, result.wait_for(Option::is_some)).await {
            Ok(Ok(outcome)) => outcome.clone(),
            // Dropped without a decision.
            Ok(Err(_)) => Some(Err("The user did not decide in time.".to_owned())),
            Err(_) => None,
        }
    }
}
