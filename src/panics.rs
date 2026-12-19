// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! What follows a panic in a task of the driver.
//!
//! The driver unwinds at a panic. The panic hook prints the message of each panic.
//!
//! - The library catches a panic of a command handler or of the setup and answers the Remote
//!   with an error.
//! - The device manager runs the actor and the link of a receiver with
//!   [`PanicReport::spawn_local`]. A panic while the task runs or while it is dropped at its end
//!   goes to the manager. A drop through the [`tokio::task::AbortHandle`], or at the end of the
//!   driver, is not reported. A panic in a `Drop` while another panic unwinds aborts the
//!   process, as Rust does.
//! - The manager stops what is left of the actor and the link, and restarts the receiver: a new
//!   actor with the configuration in memory, and a new link. The entities and their handlers
//!   stay; their address sends to the new actor. Messages that come during the restart wait for
//!   the new actor. After a panic of the actor, the requests in its queue and the requests until
//!   the restart get an error, and commands until the restart answer 503; the other messages in
//!   its queue are dropped. After a panic of the link, the old actor handles the messages that
//!   come before its stop. The receiver gets a new key instance, so found values and panics of
//!   the old actor and the old link are ignored.
//! - The new actor sends its empty state at its start: the entities show it, unavailable, until
//!   the actor connects. This does not depend on whether a Remote wants the receiver.
//! - At most [`RESTARTS`] restarts in [`RESTART_WINDOW`] ([`Restarts`]). The next panic leaves
//!   the receiver unreachable, without an actor: commands answer 503, and a probe of the setup
//!   opens its own connection. Any saved setup of the receiver starts it again with new
//!   restarts, also one with the same values; a driver restart does too. The setup asks for the
//!   start when its pairing, its configure action or its restore check ends, before the library
//!   stores the receiver. So the receiver also starts when nothing is stored after that: the
//!   setup is aborted, the write fails, or the library refuses a paired receiver as configured
//!   already. A restore that equals the configured receivers stores nothing and starts nothing.
//! - Each restart after a panic, and each receiver that stays unreachable, is logged as an
//!   error. A start by a setup is logged as info.
//! - A panic of the device manager stops the driver ([`abort_on_panic`]): all receivers need it.
//!   The Remote then starts the driver again. The manager makes the actor and the link
//!   (`DenonActor::new`, `DeviceLink::new`), so a panic there also stops the driver.
//! - A panic in another task ends only that task, for example a task of the `denon-marantz`
//!   library, or the end of a command send that keeps running after its time limit.
//!   Two library tasks are exceptions: a panic in the start task of `denon-marantz` reaches the
//!   actor, and the receiver restarts as after a panic of the actor. A panic in the server task
//!   or the engine task of `ucr-integration`, outside a command handler or a setup page, ends the
//!   driver.

use futures::FutureExt;
use log::error;
use std::fmt;
use std::panic::AssertUnwindSafe;
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use tokio::time::Instant;

/// The most restarts of a receiver in [`RESTART_WINDOW`]. A panic after them leaves the
/// receiver unreachable until a setup of it is saved or the driver restarts.
pub const RESTARTS: usize = 3;

/// The time in which at most [`RESTARTS`] restarts of a receiver are made.
pub const RESTART_WINDOW: Duration = Duration::from_mins(10);

/// The task of a receiver that panicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The device actor.
    Actor,
    /// The link of the device actor to the device in the library.
    Link,
}

impl fmt::Display for Part {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Actor => "device actor",
            Self::Link => "device link",
        })
    }
}

/// A task of the receiver with `key` panicked, see [`PanicReport`].
#[derive(Debug)]
pub struct Panicked {
    /// The key instance that the task got: the device manager tells a task of a removed or
    /// restarted receiver by it.
    pub key: Arc<str>,
    /// The task that panicked.
    pub part: Part,
}

/// Reports a panic of a task of one receiver to the device manager.
#[derive(Debug)]
pub struct PanicReport {
    key: Arc<str>,
    tx: mpsc::UnboundedSender<Panicked>,
}

impl PanicReport {
    /// A report of the receiver with the key instance `key` to `tx`.
    pub const fn new(key: Arc<str>, tx: mpsc::UnboundedSender<Panicked>) -> Self {
        Self { key, tx }
    }

    /// Run `task`, the task `part` of the receiver, as a local task. A panic while it runs or
    /// while it is dropped ends the task and is reported. An abort through the returned handle
    /// is not reported.
    pub fn spawn_local(self, part: Part, task: impl Future<Output = ()> + 'static) -> AbortHandle {
        tokio::task::spawn_local(self.run(part, task)).abort_handle()
    }

    /// See [`Self::spawn_local`]. The task is dropped before the report: what it held is
    /// released.
    async fn run(self, part: Part, task: impl Future<Output = ()>) {
        if caught(task).await.is_err() {
            // An error: the manager has stopped.
            let _ = self.tx.send(Panicked {
                key: self.key,
                part,
            });
        }
    }
}

/// Run `task` to its end and drop it. `Err` if it panicked while it ran or while it was dropped.
/// After a panic it is not polled again, so no broken state of it is used.
async fn caught<F: Future>(task: F) -> Result<F::Output, ()> {
    // In place, so that it is dropped inside `catch_unwind`, not after it.
    let mut slot = pin!(Some(task));
    // The slot is emptied only after the end, so `None` is not polled.
    let run = std::future::poll_fn(|cx| {
        let task = slot.as_mut().as_pin_mut();
        task.map_or(Poll::Pending, |task| task.poll(cx))
    });
    let output = AssertUnwindSafe(run).catch_unwind().await;
    let dropped = std::panic::catch_unwind(AssertUnwindSafe(|| slot.set(None)));
    match (output, dropped) {
        (Ok(output), Ok(())) => Ok(output),
        _ => Err(()),
    }
}

/// The times of the last restarts of one receiver, see [`Self::add`].
#[derive(Debug, Default)]
pub struct Restarts([Option<Instant>; RESTARTS]);

impl Restarts {
    /// Count a restart at `now`. Returns the number of restarts in [`RESTART_WINDOW`] with this
    /// one, or `None` when there were [`RESTARTS`] already: then the receiver is not restarted.
    pub fn add(&mut self, now: Instant) -> Option<usize> {
        let recent = |time: Option<Instant>| {
            time.is_some_and(|t| now.saturating_duration_since(t) < RESTART_WINDOW)
        };
        let slot = self.0.iter_mut().find(|t| !recent(**t))?;
        *slot = Some(now);
        Some(self.0.iter().filter(|t| recent(**t)).count())
    }
}

/// Run `task`, which all receivers need. A panic in it stops the driver with
/// [`std::process::abort`]. `name` names the task in the log. The panic message is already in
/// the log, from the panic hook.
pub async fn abort_on_panic<F: Future>(name: &'static str, task: F) -> F::Output {
    if let Ok(output) = caught(task).await {
        return output;
    }
    error!("the {name} panicked: the driver stops");
    std::process::abort()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The env variable that makes [`panic_in_abort_on_panic`] run in the child process.
    #[cfg(target_os = "linux")]
    const CHILD: &str = "UC_INTG_DENONMARANTZ_ABORT_CHILD";

    #[test]
    fn three_restarts_in_the_window_then_none() {
        let start = Instant::now();
        let mut restarts = Restarts::default();
        assert_eq!(Some(1), restarts.add(start));
        assert_eq!(Some(2), restarts.add(start + Duration::from_secs(1)));
        assert_eq!(Some(3), restarts.add(start + Duration::from_secs(2)));
        // The fourth panic in the window: no restart, also not later in the window.
        assert_eq!(None, restarts.add(start + Duration::from_secs(3)));
        assert_eq!(
            None,
            restarts.add(start + RESTART_WINDOW - Duration::from_millis(1))
        );
    }

    #[test]
    fn restarts_outside_the_window_are_forgotten() {
        let start = Instant::now();
        let mut restarts = Restarts::default();
        let second = start + Duration::from_secs(60);
        assert_eq!(Some(1), restarts.add(start));
        assert_eq!(Some(2), restarts.add(second));
        assert_eq!(Some(3), restarts.add(second));
        // The first restart left the window: one new restart.
        assert_eq!(Some(3), restarts.add(start + RESTART_WINDOW));
        assert_eq!(None, restarts.add(start + RESTART_WINDOW));
        // All left the window.
        let later = start + RESTART_WINDOW * 2;
        assert_eq!(Some(1), restarts.add(later));
    }

    #[tokio::test]
    async fn a_panic_is_reported_with_its_part() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let key: Arc<str> = "avr".into();
        PanicReport::new(key.clone(), tx.clone())
            .run(Part::Link, async {})
            .await;
        assert!(rx.try_recv().is_err(), "no report without a panic");
        PanicReport::new(key.clone(), tx)
            .run(Part::Actor, async { panic!("test panic of the actor") })
            .await;
        let panicked = rx.try_recv().expect("a report");
        assert!(Arc::ptr_eq(&key, &panicked.key));
        assert_eq!(Part::Actor, panicked.part);
    }

    /// A future that ends at once and panics when it is dropped.
    struct PanicOnDrop;

    impl Future for PanicOnDrop {
        type Output = ();

        fn poll(self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>) -> Poll<()> {
            Poll::Ready(())
        }
    }

    impl Drop for PanicOnDrop {
        fn drop(&mut self) {
            panic!("test panic in a drop");
        }
    }

    /// A panic while the task is dropped is reported once.
    #[tokio::test]
    async fn a_panic_in_a_drop_is_reported() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        PanicReport::new("avr".into(), tx)
            .run(Part::Link, PanicOnDrop)
            .await;
        assert_eq!(Part::Link, rx.try_recv().expect("a report").part);
        assert!(rx.try_recv().is_err(), "one report");
    }

    /// A task that is dropped through its `AbortHandle` reports nothing, also when it panics at
    /// its drop.
    #[tokio::test]
    async fn an_aborted_task_reports_no_panic() {
        crate::test_support::local(async {
            let (tx, mut rx) = mpsc::unbounded_channel();
            let guard = PanicOnDrop;
            let task = async move {
                let _guard = guard;
                std::future::pending::<()>().await;
            };
            let abort = PanicReport::new("avr".into(), tx).spawn_local(Part::Actor, task);
            tokio::task::yield_now().await;
            abort.abort();
            // The channel closes when the task and its report are dropped.
            let report = tokio::time::timeout(crate::test_support::WAIT_LIMIT, rx.recv()).await;
            assert!(matches!(report, Ok(None)), "{report:?}");
        })
        .await;
    }

    #[tokio::test]
    async fn abort_on_panic_gives_the_output() {
        assert_eq!(7, abort_on_panic("test task", async { 7 }).await);
    }

    /// Runs only in the child process of [`a_panic_in_abort_on_panic_aborts`].
    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "runs in the child process of a_panic_in_abort_on_panic_aborts"]
    async fn panic_in_abort_on_panic() {
        if std::env::var_os(CHILD).is_some() {
            abort_on_panic("test task", async { panic!("test panic") }).await;
        }
    }

    /// A panic in [`abort_on_panic`] ends the process with `SIGABRT`. The process abort is
    /// tested in a child process: this test binary runs [`panic_in_abort_on_panic`] alone. Only
    /// on Linux: macOS writes a crash report for each abort.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_panic_in_abort_on_panic_aborts() {
        use std::os::unix::process::ExitStatusExt;
        let exe = std::env::current_exe().expect("the test binary");
        let output = std::process::Command::new(exe)
            .args([
                "--exact",
                "panics::tests::panic_in_abort_on_panic",
                "--ignored",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .expect("the child runs");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{stderr}");
        assert_eq!(Some(6), output.status.signal(), "SIGABRT: {stderr}");
        assert!(stderr.contains("test panic"), "{stderr}");
    }
}
