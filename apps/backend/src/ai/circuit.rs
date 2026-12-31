use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

const MAX_FAILURES: u8 = 3;
const COOLDOWN: Duration = Duration::from_secs(60);

#[derive(Default)]
struct State {
    failures: u8,
    open_until: Option<Instant>,
    probing: bool,
    generation: u64,
}

/// Per-process circuit breaker. A generation prevents older in-flight calls
/// from closing a circuit opened by newer failures.
#[derive(Default)]
pub(super) struct CircuitBreaker(Mutex<State>);

pub(super) struct Admission<'a> {
    circuit: &'a CircuitBreaker,
    generation: u64,
    probe: bool,
    finished: bool,
}

impl CircuitBreaker {
    pub(super) fn admit(&self) -> Option<Admission<'_>> {
        self.admit_at(Instant::now())
    }

    fn admit_at(&self, now: Instant) -> Option<Admission<'_>> {
        let mut state = self.0.lock().expect("circuit state");
        let probe = state.open_until.is_some();
        if state.open_until.is_some_and(|until| now < until) || state.probing {
            return None;
        }
        state.probing = probe;
        Some(Admission {
            circuit: self,
            generation: state.generation,
            probe,
            finished: false,
        })
    }
}

impl Admission<'_> {
    pub(super) fn finish(self, success: bool) {
        self.finish_at(success, Instant::now());
    }

    fn finish_at(mut self, success: bool, now: Instant) {
        let mut state = self.circuit.0.lock().expect("circuit state");
        self.finished = true;
        if state.generation != self.generation {
            return;
        }
        state.probing = false;
        if success {
            state.failures = 0;
            if self.probe {
                state.open_until = None;
                state.generation = state.generation.wrapping_add(1);
            }
        } else {
            state.failures += 1;
            if self.probe || state.failures >= MAX_FAILURES {
                state.open_until = Some(now + COOLDOWN);
                state.failures = 0;
                state.generation = state.generation.wrapping_add(1);
            }
        }
    }
}

impl Drop for Admission<'_> {
    fn drop(&mut self) {
        // A cancelled or quota-rejected probe must not hold the circuit open forever.
        if self.probe && !self.finished {
            let mut state = self.circuit.0.lock().expect("circuit state");
            if state.generation == self.generation {
                state.probing = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_after_failures_ignores_stale_success_and_allows_one_recovery_probe() {
        let breaker = CircuitBreaker::default();
        let now = Instant::now();
        let stale = breaker.admit_at(now).unwrap();
        for _ in 0..MAX_FAILURES {
            breaker.admit_at(now).unwrap().finish_at(false, now);
        }
        stale.finish_at(true, now);
        assert!(breaker.admit_at(now).is_none());
        let retry = now + COOLDOWN;
        let probe = breaker.admit_at(retry).unwrap();
        assert!(breaker.admit_at(retry).is_none());
        drop(probe);
        breaker.admit_at(retry).unwrap().finish_at(false, retry);
        assert!(breaker.admit_at(retry).is_none());
        let recovered = retry + COOLDOWN;
        breaker
            .admit_at(recovered)
            .unwrap()
            .finish_at(true, recovered);
        assert!(breaker.admit_at(recovered).is_some());
    }
}
