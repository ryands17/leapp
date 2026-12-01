//! The throttle of the `ListAccountRoles` calls of one sync (F45-D2). It uses real time: the
//! limit is at the server, and the tests read the real arrival times of the calls.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Lets at most `max` calls start in any `window`. One throttle serves one sync.
pub(crate) struct Throttle {
    max: usize,
    window: Duration,
    /// The start times of the last calls, oldest first. At most `max` items.
    starts: tokio::sync::Mutex<VecDeque<Instant>>,
}

impl Throttle {
    /// `max` must be 1 or more, and `window` must be longer than zero.
    pub(crate) fn new(max: usize, window: Duration) -> Throttle {
        assert!(max > 0 && !window.is_zero(), "a throttle needs a limit");
        Throttle {
            max,
            window,
            starts: tokio::sync::Mutex::new(VecDeque::with_capacity(max)),
        }
    }

    /// Waits until one more call can start, and records its start. A call waits only while
    /// `max` calls started in the last `window`, and then only until the oldest of them is
    /// `window` old.
    pub(crate) async fn acquire(&self) {
        // The tokio mutex keeps the order of the callers while one of them waits.
        let mut starts = self.starts.lock().await;
        loop {
            let now = Instant::now();
            while starts
                .front()
                .is_some_and(|&first| now.duration_since(first) >= self.window)
            {
                starts.pop_front();
            }
            if starts.len() < self.max {
                starts.push_back(now);
                return;
            }
            let first = *starts.front().expect("the queue is full, so not empty");
            // `first` is younger than `window` (else it is gone), so the wait is longer than 0.
            tokio::time::sleep(self.window - now.duration_since(first)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use super::*;

    const WINDOW: Duration = Duration::from_millis(300);

    /// Counts the polls of a future.
    struct Polls<F> {
        inner: Pin<Box<F>>,
        count: usize,
    }

    impl<F: Future> Future for Polls<F> {
        type Output = F::Output;

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
            self.count += 1;
            self.inner.as_mut().poll(cx)
        }
    }

    /// The start times of `n` calls, one after another.
    async fn starts(throttle: &Throttle, n: usize) -> Vec<Instant> {
        let mut at = Vec::new();
        for _ in 0..n {
            throttle.acquire().await;
            at.push(Instant::now());
        }
        at
    }

    // T1: no `max + 1` calls start in one window. The test reads the time after `acquire`
    // returns, so a start can show some ms late: the bound has a margin of 20 ms. A throttle
    // with no limit still fails it: its starts are microseconds apart.
    #[tokio::test]
    async fn no_window_holds_more_than_max_starts() {
        let throttle = Throttle::new(5, WINDOW);

        let at = starts(&throttle, 11).await;

        for i in 0..at.len() - 5 {
            let gap = at[i + 5] - at[i];
            assert!(
                gap >= WINDOW - Duration::from_millis(20),
                "starts {i} and {} are {gap:?} apart",
                i + 5
            );
        }
    }

    // T3: calls under the limit do not wait, and a full window waits only until its oldest
    // start is a window old.
    #[tokio::test]
    async fn calls_wait_only_when_the_window_is_full() {
        let throttle = Throttle::new(5, WINDOW);
        let t0 = Instant::now();

        let at = starts(&throttle, 6).await;

        // The upper bounds are wide for a slow test machine. A throttle that makes each call
        // wait a window still fails them: its 5th start comes after 4 windows, its 6th after 5.
        assert!(at[4] - t0 < WINDOW, "{:?}", at[4] - t0);
        let sixth = at[5] - t0;
        assert!(sixth >= WINDOW, "{sixth:?}");
        assert!(sixth < WINDOW + Duration::from_millis(500), "{sixth:?}");
    }

    // T2: a full window makes one wait, not a busy loop of short waits.
    #[tokio::test]
    async fn a_full_window_waits_without_a_busy_loop() {
        let throttle = Throttle::new(2, WINDOW);
        starts(&throttle, 2).await;
        let mut third = Polls {
            inner: Box::pin(throttle.acquire()),
            count: 0,
        };

        let done = tokio::time::timeout(WINDOW * 3, &mut third).await;

        assert!(done.is_ok(), "the 3rd call did not start");
        assert!(third.count <= 3, "{} polls", third.count);
    }
}
