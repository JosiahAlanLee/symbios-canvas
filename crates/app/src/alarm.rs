//! An alarm that wakes the canvas at an instant (canvas #55): one thread for each purpose, which sleeps until the
//! earliest instant armed, wakes the canvas, and waits to be armed again ([`Alarm`]). The sounds that end and the
//! clocks' cues each have their own ([`crate::sound::wake_for_sounds`], [`crate::clocks::wake_for_cues`]): a thread
//! spawned for each wake piled up, one that slept to the close of a quiet minute for each beat placed, 119 of them at
//! 120 beats a minute in the joint test of 2026-12-13.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::Instant;

use crate::control::Waker;

/// What an alarm and its thread share: the instant armed, and whether the alarm is gone; and the condition by which the
/// thread waits for a change of them.
#[derive(Debug, Default)]
struct Shared {
    state: Mutex<Armed>,
    changed: Condvar,
}

/// The instant an alarm is armed for, none while nothing waits, and whether the alarm is gone, which ends its thread.
#[derive(Debug, Default)]
struct Armed {
    at: Option<Instant>,
    gone: bool,
}

/// An alarm that wakes the canvas at the earliest instant armed, from a thread of its own named for its purpose,
/// spawned at its first arming and ended as the alarm is dropped, with the app. Armed for a later instant while an
/// earlier waits, it keeps the earlier: the frame that wakes looks again, and arms it anew. Once it has woken the
/// canvas nothing waits until it is armed again.
#[derive(Debug)]
pub struct Alarm {
    /// The name of its thread, for its purpose.
    name: &'static str,
    shared: Arc<Shared>,
    /// How many threads it has spawned: one, once armed, or none.
    spawned: u32,
}

impl Alarm {
    /// The alarm whose thread is named `name`, with no thread yet.
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            shared: Arc::default(),
            spawned: 0,
        }
    }

    /// Arms the alarm to wake the canvas through `waker` at `at`, unless it waits for an instant no later; spawns its
    /// thread at the first arming. An error, when the thread does not start: nothing then wakes the canvas, and the
    /// next arming tries again.
    pub fn arm(&mut self, at: Instant, waker: &Waker) -> std::io::Result<()> {
        if self.spawned == 0 {
            let (shared, wake) = (Arc::clone(&self.shared), waker.clone());
            thread::Builder::new()
                .name(self.name.into())
                .spawn(move || ring(&shared, &wake))?;
            self.spawned += 1;
        }
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state.at.is_some_and(|armed| armed <= at) {
            return Ok(());
        }
        state.at = Some(at);
        drop(state);
        self.shared.changed.notify_one();
        Ok(())
    }

    /// The instant it waits for; none while nothing waits.
    #[cfg(test)]
    fn armed(&self) -> Option<Instant> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .at
    }
}

impl Drop for Alarm {
    fn drop(&mut self) {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .gone = true;
        self.shared.changed.notify_one();
    }
}

/// An alarm's thread: waits until the instant armed, or until it is armed anew or gone, and wakes the canvas through
/// `waker` when the instant has come, which then waits for nothing; ends as the alarm is gone.
fn ring(shared: &Shared, waker: &Waker) {
    let mut state = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        if state.gone {
            return;
        }
        state = match state.at {
            None => shared
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner),
            Some(at) => {
                let now = Instant::now();
                if at <= now {
                    state.at = None;
                    drop(state);
                    waker.wake();
                    shared.state.lock().unwrap_or_else(PoisonError::into_inner)
                } else {
                    shared
                        .changed
                        .wait_timeout(state, at - now)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    /// How many threads of this process are named `name`, from `/proc`.
    fn threads_named(name: &str) -> usize {
        std::fs::read_dir("/proc/self/task")
            .unwrap()
            .filter(|task| {
                task.as_ref().is_ok_and(|task| {
                    std::fs::read_to_string(task.path().join("comm"))
                        .is_ok_and(|comm| comm.trim_end() == name)
                })
            })
            .count()
    }

    /// Waits up to `span` for `name` to have `count` threads, and tells how many it has.
    fn settle(name: &str, count: usize, span: Duration) -> usize {
        let until = Instant::now() + span;
        while threads_named(name) != count && Instant::now() < until {
            thread::sleep(Duration::from_millis(5));
        }
        threads_named(name)
    }

    #[test]
    fn armed_often_earlier_and_later_it_wakes_once_at_the_earliest_from_one_thread() {
        let (wake, wakes) = mpsc::channel();
        let waker = Waker::Headless(wake);
        let mut alarm = Alarm::new("alarm-test-a");
        assert_eq!(threads_named("alarm-test-a"), 0, "none before it is armed");
        for _ in 0..3 {
            let start = Instant::now();
            let at = |millis: u64| start + Duration::from_millis(millis);
            alarm.arm(at(600), &waker).unwrap();
            alarm.arm(at(150), &waker).unwrap();
            alarm.arm(at(400), &waker).unwrap();
            assert_eq!(alarm.armed(), Some(at(150)), "the earliest");
            wakes.recv_timeout(Duration::from_secs(5)).unwrap();
            let woke = Instant::now();
            assert!(woke >= at(150), "not before it");
            assert!(woke < at(400), "at the earliest: {:?}", woke - start);
            assert_eq!(alarm.armed(), None);
            assert_eq!(
                wakes.recv_timeout(Duration::from_millis(700)),
                Err(mpsc::RecvTimeoutError::Timeout),
                "once"
            );
        }
        assert_eq!(alarm.spawned, 1);
        assert_eq!(threads_named("alarm-test-a"), 1);
        drop(alarm);
        assert_eq!(
            settle("alarm-test-a", 0, Duration::from_secs(5)),
            0,
            "it ends with its alarm"
        );
    }

    #[test]
    fn a_metronome_at_120_a_minute_keeps_one_thread_a_purpose_for_a_minute_of_beats() {
        // The pattern of the joint test, a hundred times faster, 120 beats: after each beat's wake the sounds' alarm
        // is armed for the close of the quiet minute, 600 ms ahead, and then for the next beat, 5 ms ahead, earlier;
        // the cues' alarm for the next beat.
        let (wake, wakes) = mpsc::channel();
        let waker = Waker::Headless(wake);
        let (mut sounds, mut cues) = (Alarm::new("alarm-test-snd"), Alarm::new("alarm-test-cue"));
        for _ in 0..120 {
            let now = Instant::now();
            sounds
                .arm(now + Duration::from_millis(600), &waker)
                .unwrap();
            sounds.arm(now + Duration::from_millis(5), &waker).unwrap();
            cues.arm(now + Duration::from_millis(5), &waker).unwrap();
            for _ in 0..2 {
                wakes.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            assert_eq!(threads_named("alarm-test-snd"), 1);
            assert_eq!(threads_named("alarm-test-cue"), 1);
        }
        assert_eq!((sounds.spawned, cues.spawned), (1, 1));
        assert_eq!(
            wakes.recv_timeout(Duration::from_millis(700)),
            Err(mpsc::RecvTimeoutError::Timeout),
            "no wake left behind"
        );
    }
}
