//! One ordered, deduplicated stream of connection status values.
//!
//! Every status the plugin observes goes through a [`StatusPublisher`].
//! Listeners, including the one that emits the frontend event, receive each
//! change in order. The stream follows the platform's change notifications
//! only: `connection_status()` queries do not feed it.

use std::collections::VecDeque;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;

use serde::Serialize;
use tracing::{debug, warn};

use crate::ConnectionStatus;

/// A published status and its position in the stream.
///
/// `sequence` starts at 1 and increases by one for each distinct status, so a
/// receiver can tell which of two values is newer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StatusSnapshot {
   pub(crate) sequence: u64,
   pub(crate) status: ConnectionStatus,
}

/// Identifies a listener registered with
/// `Connectivity::on_connection_status_changed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConnectionStatusListenerId(u64);

/// Orders reads that run concurrently. Take one with
/// [`StatusPublisher::begin_read`] before reading the platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[must_use = "a ticket only orders a read when it is published"]
pub(crate) struct ReadTicket(u64);

pub(crate) type ListenerCallback = dyn Fn(&StatusSnapshot) + Send + Sync;

struct Listener {
   id: u64,
   active: AtomicBool,
   callback: Box<ListenerCallback>,
}

struct Delivery {
   snapshot: StatusSnapshot,
   listeners: Vec<Arc<Listener>>,
}

#[derive(Default)]
struct State {
   last_ticket: u64,
   current: Option<StatusSnapshot>,
   listeners: Vec<Arc<Listener>>,
   queue: VecDeque<Delivery>,
   delivering: bool,
   stopped: bool,
   next_listener_id: u64,
}

#[derive(Default)]
struct Shared {
   state: Mutex<State>,
   // Wakes the delivery thread when a delivery is queued or the publisher stops.
   queued: Condvar,
   // Signalled when the queue is empty and no delivery is running.
   idle: Condvar,
}

impl Shared {
   fn lock(&self) -> MutexGuard<'_, State> {
      // Listeners run outside the lock and the state is consistent whenever it
      // is released, so a poisoned lock is safe to reuse.
      self.state.lock().unwrap_or_else(PoisonError::into_inner)
   }

   fn enqueue(&self, state: &mut State, snapshot: StatusSnapshot, listeners: Vec<Arc<Listener>>) {
      if listeners.is_empty() {
         return;
      }

      state.queue.push_back(Delivery {
         snapshot,
         listeners,
      });
      self.queued.notify_one();
   }
}

/// Keeps the latest connection status and delivers each change to listeners.
///
/// Listeners run on the publisher's own delivery thread, one delivery at a
/// time, so a caller that publishes or registers never runs listener code and
/// can hold its own locks safely.
pub(crate) struct StatusPublisher {
   shared: Arc<Shared>,
   next_ticket: AtomicU64,
}

impl StatusPublisher {
   /// Creates a publisher and starts its delivery thread.
   pub(crate) fn new() -> io::Result<Self> {
      let shared = Arc::new(Shared::default());
      let delivery_shared = Arc::clone(&shared);

      thread::Builder::new()
         .name(String::from("connectivity-status"))
         .spawn(move || deliver_queued(&delivery_shared))?;

      Ok(Self {
         shared,
         next_ticket: AtomicU64::new(0),
      })
   }

   /// Returns a ticket for a read that is about to start.
   ///
   /// A read that started later can finish first. Publishing with the ticket
   /// taken before the read drops the older result in that case.
   pub(crate) fn begin_read(&self) -> ReadTicket {
      ReadTicket(self.next_ticket.fetch_add(1, Ordering::SeqCst) + 1)
   }

   /// Records the result of the read that took `ticket`.
   ///
   /// The result is dropped when a read that started later was already
   /// published. Otherwise, a status that differs from the current one becomes
   /// current at once and is queued for every listener.
   pub(crate) fn publish(&self, ticket: ReadTicket, status: ConnectionStatus) {
      let mut state = self.shared.lock();

      if ticket.0 <= state.last_ticket {
         debug!(
            ?status,
            "dropping a connection status read that a newer read replaced"
         );
         return;
      }
      state.last_ticket = ticket.0;

      if state
         .current
         .as_ref()
         .is_some_and(|current| current.status == status)
      {
         return;
      }

      let sequence = state
         .current
         .as_ref()
         .map_or(1, |current| current.sequence + 1);
      let snapshot = StatusSnapshot { sequence, status };

      debug!(?snapshot, "publishing a connection status change");
      state.current = Some(snapshot.clone());

      let listeners = state.listeners.clone();

      self.shared.enqueue(&mut state, snapshot, listeners);
   }

   /// Returns the current status, or [`None`] before the first one.
   pub(crate) fn snapshot(&self) -> Option<StatusSnapshot> {
      self.shared.lock().current.clone()
   }

   /// Registers `callback`, which first receives the current status, if there
   /// is one, and then every change.
   pub(crate) fn add_listener(
      &self,
      callback: Box<ListenerCallback>,
   ) -> ConnectionStatusListenerId {
      let mut state = self.shared.lock();

      state.next_listener_id += 1;

      let listener = Arc::new(Listener {
         id: state.next_listener_id,
         active: AtomicBool::new(true),
         callback,
      });
      let id = ConnectionStatusListenerId(listener.id);

      state.listeners.push(Arc::clone(&listener));

      if let Some(current) = state.current.clone() {
         self.shared.enqueue(&mut state, current, vec![listener]);
      }

      id
   }

   /// Unregisters a listener. Returns `false` when `id` is not registered.
   ///
   /// A delivery that is already running can still reach the listener once.
   pub(crate) fn remove_listener(&self, id: ConnectionStatusListenerId) -> bool {
      let mut state = self.shared.lock();
      let Some(index) = state
         .listeners
         .iter()
         .position(|listener| listener.id == id.0)
      else {
         return false;
      };
      let listener = state.listeners.remove(index);

      listener.active.store(false, Ordering::SeqCst);
      // Dropping the last reference runs the callback's own drop code, which
      // must not run under the lock.
      drop(state);
      drop(listener);
      true
   }

   /// Waits until every queued delivery has run.
   #[cfg(test)]
   pub(crate) fn wait_until_delivered(&self) {
      let mut state = self.shared.lock();

      while !state.queue.is_empty() || state.delivering {
         state = self
            .shared
            .idle
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner);
      }
   }
}

impl Drop for StatusPublisher {
   fn drop(&mut self) {
      // The delivery thread finishes what is queued, then ends. It is not
      // joined, so dropping never waits on a listener.
      self.shared.lock().stopped = true;
      self.shared.queued.notify_one();
   }
}

/// The delivery thread: runs queued deliveries in order, outside the lock.
fn deliver_queued(shared: &Shared) {
   let mut state = shared.lock();

   loop {
      if let Some(delivery) = state.queue.pop_front() {
         state.delivering = true;
         drop(state);

         for listener in &delivery.listeners {
            deliver(listener, &delivery.snapshot);
         }
         // It can hold the last reference to a removed listener, whose
         // captured values run their own drop code.
         if catch_unwind(AssertUnwindSafe(|| drop(delivery))).is_err() {
            warn!("a removed connection status listener panicked when dropped");
         }

         state = shared.lock();
         state.delivering = false;
         continue;
      }

      shared.idle.notify_all();

      if state.stopped {
         return;
      }

      state = shared
         .queued
         .wait(state)
         .unwrap_or_else(PoisonError::into_inner);
   }
}

fn deliver(listener: &Listener, snapshot: &StatusSnapshot) {
   if !listener.active.load(Ordering::SeqCst) {
      return;
   }

   let result = catch_unwind(AssertUnwindSafe(|| (listener.callback)(snapshot)));

   if result.is_err() {
      warn!(
         sequence = snapshot.sequence,
         "a connection status listener panicked"
      );
   }
}

#[cfg(desktop)]
pub(crate) use desktop::DesktopObserver;

#[cfg(desktop)]
mod desktop {
   use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
   use std::thread::{self, JoinHandle};
   use std::time::{Duration, Instant};

   use tracing::{debug, warn};

   use super::{ConnectionStatusListenerId, ListenerCallback, StatusPublisher};
   use crate::{ConnectionStatus, Error, Result};

   /// How long after a read that failed the refresh worker reads again.
   const RETRY_DELAY: Duration = Duration::from_secs(5);

   /// Reads the platform status. Tests substitute it.
   pub(crate) type StatusReader = Arc<dyn Fn() -> Result<ConnectionStatus> + Send + Sync>;

   /// Called by the platform change watcher after each change.
   pub(crate) type ChangeCallback = Box<dyn Fn() + Send + Sync>;

   /// Keeps a platform change watcher registered until it is dropped.
   pub(crate) type WatcherGuard = Box<dyn Send + Sync>;

   /// Starts the platform change watcher. Tests substitute it.
   pub(crate) type WatcherFactory =
      Box<dyn Fn(ChangeCallback) -> Result<WatcherGuard> + Send + Sync>;

   fn watch_platform(on_change: ChangeCallback) -> Result<WatcherGuard> {
      let watcher = connectivity::watch_connection_changes(on_change)?;

      Ok(Box::new(watcher))
   }

   /// Runs the platform change watcher and publishes the reads it leads to.
   pub(crate) struct DesktopObserver {
      publisher: Arc<StatusPublisher>,
      read: StatusReader,
      watch: WatcherFactory,
      retry_delay: Duration,
      observation: Mutex<Option<Observation>>,
   }

   struct Observation {
      // Dropped before the worker stops, so no notification arrives after it.
      _watcher: WatcherGuard,
      _worker: RefreshWorker,
   }

   impl DesktopObserver {
      pub(crate) fn new(publisher: Arc<StatusPublisher>) -> Self {
         Self::with_platform(
            publisher,
            Arc::new(connectivity::connection_status),
            Box::new(watch_platform),
            RETRY_DELAY,
         )
      }

      pub(crate) fn with_platform(
         publisher: Arc<StatusPublisher>,
         read: StatusReader,
         watch: WatcherFactory,
         retry_delay: Duration,
      ) -> Self {
         Self {
            publisher,
            read,
            watch,
            retry_delay,
            observation: Mutex::new(None),
         }
      }

      /// Starts the platform change watcher once.
      ///
      /// The watcher lives for the rest of the process. A failed start is not
      /// remembered, so the next call tries again.
      pub(super) fn ensure_observing(&self) -> Result<()> {
         let mut observation = self.lock_observation();

         if observation.is_some() {
            return Ok(());
         }

         let worker = RefreshWorker::spawn(
            Arc::clone(&self.publisher),
            Arc::clone(&self.read),
            self.retry_delay,
         )?;
         let signal = worker.signal();
         let watcher = (self.watch)(Box::new(move || signal.notify()))?;

         // Read once now, so listeners get a value without waiting for the
         // first platform notification.
         worker.signal().notify();
         debug!("started watching for connection changes");

         *observation = Some(Observation {
            _watcher: watcher,
            _worker: worker,
         });
         Ok(())
      }

      /// Starts the watcher if needed, and reads the status unless one is
      /// published already, so a new subscriber can be given it.
      ///
      /// # Errors
      ///
      /// Returns the error of a failed start.
      pub(crate) fn prepare_subscriber(&self) -> Result<()> {
         self.ensure_observing()?;

         if self.publisher.snapshot().is_none() {
            // The refresh worker retries a read that fails.
            let _ = read_and_publish(&self.publisher, &self.read);
         }
         Ok(())
      }

      /// Starts the watcher if needed and registers `callback`, which first
      /// receives the current status, once it is known, and then every change.
      pub(crate) fn add_listener(
         &self,
         callback: Box<ListenerCallback>,
      ) -> Result<ConnectionStatusListenerId> {
         self.ensure_observing()?;
         Ok(self.publisher.add_listener(callback))
      }

      fn lock_observation(&self) -> MutexGuard<'_, Option<Observation>> {
         self
            .observation
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
      }
   }

   /// Reads the platform status and publishes it.
   fn read_and_publish(publisher: &StatusPublisher, read: &StatusReader) -> Result<()> {
      let ticket = publisher.begin_read();

      publisher.publish(ticket, read()?);
      Ok(())
   }

   /// Wakes the refresh worker. Notifications that arrive while it reads
   /// collapse into one more read.
   pub(super) struct RefreshSignal {
      state: Mutex<SignalState>,
      wake: Condvar,
      retry_delay: Duration,
   }

   #[derive(Default)]
   struct SignalState {
      pending: bool,
      // When to read again after a read that failed.
      retry_at: Option<Instant>,
      stopped: bool,
   }

   impl RefreshSignal {
      pub(super) fn new(retry_delay: Duration) -> Self {
         Self {
            state: Mutex::default(),
            wake: Condvar::new(),
            retry_delay,
         }
      }

      pub(super) fn notify(&self) {
         self.lock().pending = true;
         self.wake.notify_one();
      }

      /// Asks for one more read after the retry delay.
      pub(super) fn retry_later(&self) {
         self.lock().retry_at = Some(Instant::now() + self.retry_delay);
         self.wake.notify_one();
      }

      pub(super) fn stop(&self) {
         self.lock().stopped = true;
         self.wake.notify_one();
      }

      /// Waits for a notification or a retry that is due. Returns `false` once
      /// the worker must stop.
      fn wait(&self) -> bool {
         let mut state = self.lock();

         loop {
            if state.stopped {
               return false;
            }

            let now = Instant::now();

            if state.pending || state.retry_at.is_some_and(|due| due <= now) {
               state.pending = false;
               state.retry_at = None;
               return true;
            }

            state = match state.retry_at {
               Some(due) => {
                  self
                     .wake
                     .wait_timeout(state, due - now)
                     .unwrap_or_else(PoisonError::into_inner)
                     .0
               }
               None => self
                  .wake
                  .wait(state)
                  .unwrap_or_else(PoisonError::into_inner),
            };
         }
      }

      fn lock(&self) -> MutexGuard<'_, SignalState> {
         self.state.lock().unwrap_or_else(PoisonError::into_inner)
      }
   }

   /// A thread that reads and publishes the status after each notification,
   /// and again after each read that failed.
   ///
   /// Reading here rather than in the platform callback keeps slow reads (a
   /// D-Bus round trip on Linux) off the platform's notification thread.
   pub(super) struct RefreshWorker {
      signal: Arc<RefreshSignal>,
      thread: Option<JoinHandle<()>>,
   }

   impl RefreshWorker {
      pub(super) fn spawn(
         publisher: Arc<StatusPublisher>,
         read: StatusReader,
         retry_delay: Duration,
      ) -> Result<Self> {
         let signal = Arc::new(RefreshSignal::new(retry_delay));
         let worker_signal = Arc::clone(&signal);
         let thread = thread::Builder::new()
            .name(String::from("connectivity-refresh"))
            .spawn(move || {
               while worker_signal.wait() {
                  match read_and_publish(&publisher, &read) {
                     Ok(()) => {}
                     // The platform notifies again once it reports a status.
                     Err(Error::NotYetKnown) => {
                        debug!("the connection status is not known yet");
                     }
                     // The published status can be out of date, and the
                     // platform need not notify again.
                     Err(error) => {
                        warn!(%error, "failed to read the connection status after a change");
                        worker_signal.retry_later();
                     }
                  }
               }
            })
            .map_err(|error| Error::DetectionFailed {
               message: format!("failed to start the connection status worker: {error}"),
               code: None,
            })?;

         Ok(Self {
            signal,
            thread: Some(thread),
         })
      }

      pub(super) fn signal(&self) -> Arc<RefreshSignal> {
         Arc::clone(&self.signal)
      }
   }

   impl Drop for RefreshWorker {
      fn drop(&mut self) {
         self.signal.stop();

         if let Some(thread) = self.thread.take() {
            let _ = thread.join();
         }
      }
   }
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::ConnectionType;
   use rstest::rstest;
   use std::sync::Barrier;
   use std::sync::mpsc;
   use std::time::Duration;

   fn status(connected: bool) -> ConnectionStatus {
      if connected {
         ConnectionStatus {
            connected: true,
            metered: Some(false),
            constrained: Some(false),
            captive_portal: Some(false),
            connection_type: ConnectionType::Wifi,
         }
      } else {
         ConnectionStatus::disconnected()
      }
   }

   fn metered() -> ConnectionStatus {
      ConnectionStatus {
         metered: Some(true),
         ..status(true)
      }
   }

   fn publisher() -> StatusPublisher {
      StatusPublisher::new().unwrap()
   }

   fn publish(publisher: &StatusPublisher, status: ConnectionStatus) {
      publisher.publish(publisher.begin_read(), status);
   }

   type Received = Arc<Mutex<Vec<StatusSnapshot>>>;

   /// A listener that records what it receives in `received`.
   fn record_into(received: &Received) -> Box<ListenerCallback> {
      let sink = Arc::clone(received);

      Box::new(move |snapshot| sink.lock().unwrap().push(snapshot.clone()))
   }

   /// Registers a listener that records what it receives.
   fn recorder(publisher: &StatusPublisher) -> (ConnectionStatusListenerId, Received) {
      let received = Arc::new(Mutex::new(Vec::new()));
      let id = publisher.add_listener(record_into(&received));

      (id, received)
   }

   fn statuses(
      publisher: &StatusPublisher,
      received: &Mutex<Vec<StatusSnapshot>>,
   ) -> Vec<(u64, ConnectionStatus)> {
      publisher.wait_until_delivered();
      received
         .lock()
         .unwrap()
         .iter()
         .map(|snapshot| (snapshot.sequence, snapshot.status.clone()))
         .collect()
   }

   #[rstest]
   #[case::first_value(vec![status(true)], vec![(1, status(true))])]
   #[case::repeated_value(vec![status(true), status(true)], vec![(1, status(true))])]
   #[case::change(
      vec![status(true), status(false)],
      vec![(1, status(true)), (2, status(false))]
   )]
   #[case::flag_change(
      vec![status(true), metered()],
      vec![(1, status(true)), (2, metered())]
   )]
   #[case::change_and_back(
      vec![status(true), status(false), status(false), status(true)],
      vec![(1, status(true)), (2, status(false)), (3, status(true))]
   )]
   fn delivers_each_distinct_status_once_in_order(
      #[case] reads: Vec<ConnectionStatus>,
      #[case] expected: Vec<(u64, ConnectionStatus)>,
   ) {
      let publisher = publisher();
      let (_, received) = recorder(&publisher);

      for read in reads {
         publish(&publisher, read);
      }

      assert_eq!(statuses(&publisher, &received), expected);
   }

   #[rstest]
   // The newer read reports a change; the older one must not undo it.
   #[case::newer_read_changes(None, vec![(1, status(false))])]
   // The newer read repeats the current status; the older one still loses.
   #[case::newer_read_repeats_current(Some(status(false)), vec![(1, status(false))])]
   fn drops_a_read_that_a_later_read_replaced(
      #[case] seed: Option<ConnectionStatus>,
      #[case] expected: Vec<(u64, ConnectionStatus)>,
   ) {
      let publisher = publisher();
      let (_, received) = recorder(&publisher);

      if let Some(seed) = seed {
         publish(&publisher, seed);
      }

      let older = publisher.begin_read();
      let newer = publisher.begin_read();

      publisher.publish(newer, status(false));
      publisher.publish(older, status(true));

      assert_eq!(statuses(&publisher, &received), expected);
   }

   #[rstest]
   #[case::before_any_value(false)]
   #[case::after_a_value(true)]
   fn a_new_listener_gets_the_current_status_then_changes(#[case] publish_before: bool) {
      let publisher = publisher();

      if publish_before {
         publish(&publisher, status(true));
      }

      let (_, received) = recorder(&publisher);

      if !publish_before {
         publish(&publisher, status(true));
      }
      publish(&publisher, status(false));

      assert_eq!(
         statuses(&publisher, &received),
         vec![(1, status(true)), (2, status(false))]
      );
   }

   #[test]
   fn registering_a_listener_replays_the_current_status_only_to_it() {
      let publisher = publisher();
      let (_, existing) = recorder(&publisher);

      publish(&publisher, status(true));
      publisher.wait_until_delivered();

      let (_, added) = recorder(&publisher);

      assert_eq!(statuses(&publisher, &existing), vec![(1, status(true))]);
      assert_eq!(statuses(&publisher, &added), vec![(1, status(true))]);
   }

   #[test]
   fn a_removed_listener_gets_nothing_more() {
      let publisher = publisher();
      let (id, received) = recorder(&publisher);

      publish(&publisher, status(true));
      publisher.wait_until_delivered();
      assert!(publisher.remove_listener(id));
      assert!(!publisher.remove_listener(id));
      publish(&publisher, status(false));

      assert_eq!(statuses(&publisher, &received), vec![(1, status(true))]);
   }

   #[test]
   fn a_removed_listener_skips_a_delivery_already_queued_for_it() {
      let publisher = publisher();
      let (entered_sender, entered) = mpsc::channel();
      let (release, gate) = mpsc::channel::<()>();
      let gate = Mutex::new(gate);
      let (id, received) = recorder(&publisher);

      // Holds up the delivery thread, so the next delivery stays queued.
      publisher.add_listener(Box::new(move |_| {
         let _ = entered_sender.send(());
         let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(5));
      }));

      publish(&publisher, status(true));
      entered.recv_timeout(Duration::from_secs(5)).unwrap();
      publish(&publisher, status(false));
      assert!(publisher.remove_listener(id));
      release.send(()).unwrap();
      release.send(()).unwrap();

      assert_eq!(statuses(&publisher, &received), vec![(1, status(true))]);
   }

   /// Reports whether the publisher's lock was free when it was dropped.
   struct LockProbe {
      shared: Arc<Shared>,
      unlocked: mpsc::Sender<bool>,
   }

   impl Drop for LockProbe {
      fn drop(&mut self) {
         let _ = self.unlocked.send(self.shared.state.try_lock().is_ok());
      }
   }

   #[rstest]
   #[case::idle(false)]
   // The running delivery then holds the last reference.
   #[case::while_delivering_to_it(true)]
   fn a_removed_listener_is_dropped_outside_the_lock(#[case] delivering: bool) {
      let publisher = publisher();
      let (unlocked_sender, unlocked) = mpsc::channel();
      let (entered_sender, entered) = mpsc::channel();
      let (release, gate) = mpsc::channel::<()>();
      let gate = Mutex::new(gate);
      let probe = LockProbe {
         shared: Arc::clone(&publisher.shared),
         unlocked: unlocked_sender,
      };

      // Holds up the delivery thread while a delivery to the probe is running.
      publisher.add_listener(Box::new(move |_| {
         let _ = entered_sender.send(());
         let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(5));
      }));
      let id = publisher.add_listener(Box::new(move |_| {
         let _probe = &probe;
      }));

      if delivering {
         publish(&publisher, status(true));
         entered.recv_timeout(Duration::from_secs(5)).unwrap();
      }
      assert!(publisher.remove_listener(id));
      release.send(()).unwrap();

      assert_eq!(unlocked.recv_timeout(Duration::from_secs(5)), Ok(true));
   }

   #[test]
   fn snapshot_reports_the_latest_status() {
      let publisher = publisher();

      assert_eq!(publisher.snapshot(), None);
      publish(&publisher, status(true));
      publish(&publisher, status(false));

      assert_eq!(
         publisher.snapshot(),
         Some(StatusSnapshot {
            sequence: 2,
            status: status(false),
         })
      );
   }

   #[test]
   fn listeners_never_run_on_the_publishing_or_registering_thread() {
      let publisher = publisher();
      let caller = thread::current().id();
      let threads = Arc::new(Mutex::new(Vec::new()));
      let listener_threads = Arc::clone(&threads);

      publish(&publisher, status(true));
      publisher.add_listener(Box::new(move |_| {
         listener_threads
            .lock()
            .unwrap()
            .push(thread::current().id());
      }));
      publish(&publisher, status(false));
      publisher.wait_until_delivered();

      let threads = threads.lock().unwrap();

      assert_eq!(threads.len(), 2);
      assert!(threads.iter().all(|id| *id != caller));
   }

   #[test]
   fn a_listener_can_publish_and_order_is_kept() {
      let publisher = Arc::new(publisher());
      let (_, received) = recorder(&publisher);
      let inner = Arc::clone(&publisher);

      // Publishes a change from inside a delivery, as a listener that reads
      // the status again would.
      publisher.add_listener(Box::new(move |snapshot| {
         if snapshot.status.connected {
            publish(&inner, status(false));
         }
      }));
      publish(&publisher, status(true));

      assert_eq!(
         statuses(&publisher, &received),
         vec![(1, status(true)), (2, status(false))]
      );
   }

   #[test]
   fn a_panicking_listener_does_not_stop_deliveries() {
      let publisher = publisher();

      publisher.add_listener(Box::new(|_| panic!("listener failure")));
      let (_, received) = recorder(&publisher);

      publish(&publisher, status(true));
      publish(&publisher, status(false));

      assert_eq!(
         statuses(&publisher, &received),
         vec![(1, status(true)), (2, status(false))]
      );
   }

   struct PanicOnDrop;

   impl Drop for PanicOnDrop {
      fn drop(&mut self) {
         panic!("drop failure");
      }
   }

   #[test]
   fn a_removed_listener_that_panics_when_dropped_does_not_stop_deliveries() {
      let publisher = publisher();
      let (sender, deliveries) = mpsc::channel();
      let (entered_sender, entered) = mpsc::channel();
      let (release, gate) = mpsc::channel::<()>();
      let gate = Mutex::new(gate);
      let panic_on_drop = PanicOnDrop;

      publisher.add_listener(Box::new(move |snapshot| {
         let _ = sender.send(snapshot.sequence);
      }));
      // Holds up the delivery thread, which then drops the last reference.
      let id = publisher.add_listener(Box::new(move |_| {
         let _panic_on_drop = &panic_on_drop;
         let _ = entered_sender.send(());
         let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(5));
      }));

      publish(&publisher, status(true));
      entered.recv_timeout(Duration::from_secs(5)).unwrap();
      assert!(publisher.remove_listener(id));
      release.send(()).unwrap();
      publish(&publisher, status(false));

      assert_eq!(deliveries.recv_timeout(Duration::from_secs(5)), Ok(1));
      assert_eq!(deliveries.recv_timeout(Duration::from_secs(5)), Ok(2));
   }

   #[test]
   fn concurrent_publishers_deliver_increasing_sequences() {
      const THREADS: usize = 8;
      const READS: usize = 200;

      let publisher = Arc::new(publisher());
      let (_, received) = recorder(&publisher);
      let barrier = Arc::new(Barrier::new(THREADS));
      let threads: Vec<_> = (0..THREADS)
         .map(|thread_index| {
            let publisher = Arc::clone(&publisher);
            let barrier = Arc::clone(&barrier);

            thread::spawn(move || {
               barrier.wait();
               for read_index in 0..READS {
                  publish(&publisher, status((thread_index + read_index) % 2 == 0));
               }
            })
         })
         .collect();

      for thread in threads {
         thread.join().unwrap();
      }

      let sequences: Vec<u64> = statuses(&publisher, &received)
         .into_iter()
         .map(|(sequence, _)| sequence)
         .collect();

      assert!(!sequences.is_empty());
      assert!(sequences.windows(2).all(|pair| pair[1] == pair[0] + 1));
      assert_eq!(
         publisher.snapshot().map(|snapshot| snapshot.sequence),
         sequences.last().copied()
      );
   }

   #[test]
   fn dropping_the_publisher_delivers_what_was_queued_then_stops() {
      let (sender, deliveries) = mpsc::channel();
      let publisher = publisher();

      publisher.add_listener(Box::new(move |snapshot| {
         let _ = sender.send(snapshot.sequence);
      }));
      publish(&publisher, status(true));
      drop(publisher);

      assert_eq!(deliveries.recv_timeout(Duration::from_secs(5)), Ok(1));
      // The listener, and so the sender, is dropped when the thread ends.
      assert_eq!(
         deliveries.recv_timeout(Duration::from_secs(5)),
         Err(mpsc::RecvTimeoutError::Disconnected)
      );
   }

   #[test]
   fn snapshot_serializes_for_the_frontend() {
      let snapshot = StatusSnapshot {
         sequence: 3,
         status: status(false),
      };

      assert_eq!(
         serde_json::to_value(&snapshot).unwrap(),
         serde_json::json!({
            "sequence": 3,
            "status": {
               "connected": false,
               "metered": false,
               "constrained": false,
               "captivePortal": false,
               "connectionType": "unknown",
            },
         })
      );
   }

   #[cfg(desktop)]
   mod desktop_tests {
      use super::super::desktop::{
         ChangeCallback, DesktopObserver, RefreshWorker, StatusReader, WatcherFactory,
      };
      use super::*;
      use std::collections::VecDeque;
      use std::sync::atomic::AtomicUsize;

      /// Longer than any test, so no retry runs.
      const NO_RETRY: Duration = Duration::from_secs(3600);

      /// What a read of the fake platform returns.
      #[derive(Debug, Clone)]
      enum Answer {
         Status(ConnectionStatus),
         NotYetKnown,
         Failure,
      }

      /// A platform whose reads return the answers the test sets and whose
      /// watcher notifies only when the test calls [`FakePlatform::notify`].
      /// Counts reads and watcher starts.
      struct FakePlatform {
         // The last answer repeats.
         answers: Mutex<VecDeque<Answer>>,
         reads: AtomicUsize,
         watchers: AtomicUsize,
         // The callback of the last watcher started.
         on_change: Mutex<Option<ChangeCallback>>,
      }

      impl FakePlatform {
         fn new(answer: Answer) -> Arc<Self> {
            Self::answering([answer])
         }

         fn answering(answers: impl IntoIterator<Item = Answer>) -> Arc<Self> {
            Arc::new(Self {
               answers: Mutex::new(answers.into_iter().collect()),
               reads: AtomicUsize::new(0),
               watchers: AtomicUsize::new(0),
               on_change: Mutex::new(None),
            })
         }

         /// Reports a change, as the platform does, to the watcher.
         fn notify(&self) {
            let on_change = self.on_change.lock().unwrap();

            (on_change.as_ref().expect("a watcher was started"))();
         }

         fn set(&self, answer: Answer) {
            self.set_answers([answer]);
         }

         fn set_answers(&self, answers: impl IntoIterator<Item = Answer>) {
            *self.answers.lock().unwrap() = answers.into_iter().collect();
         }

         fn reads(&self) -> usize {
            self.reads.load(Ordering::SeqCst)
         }

         fn watchers(&self) -> usize {
            self.watchers.load(Ordering::SeqCst)
         }

         fn read(&self) -> crate::Result<ConnectionStatus> {
            let answer = {
               let mut answers = self.answers.lock().unwrap();

               // Counted under the lock, so the count includes every answer
               // already taken.
               self.reads.fetch_add(1, Ordering::SeqCst);
               if answers.len() > 1 {
                  answers.pop_front().unwrap()
               } else {
                  answers.front().cloned().unwrap()
               }
            };

            match answer {
               Answer::Status(status) => Ok(status),
               Answer::NotYetKnown => Err(crate::Error::NotYetKnown),
               Answer::Failure => Err(crate::Error::DetectionFailed {
                  message: String::from("backend unavailable"),
                  code: None,
               }),
            }
         }

         fn reader(self: &Arc<Self>) -> StatusReader {
            let platform = Arc::clone(self);

            Arc::new(move || platform.read())
         }

         fn observer(
            self: &Arc<Self>,
            publisher: &Arc<StatusPublisher>,
            retry_delay: Duration,
         ) -> DesktopObserver {
            let platform = Arc::clone(self);
            let watch: WatcherFactory = Box::new(move |on_change| {
               platform.watchers.fetch_add(1, Ordering::SeqCst);
               *platform.on_change.lock().unwrap() = Some(on_change);
               Ok(Box::new(()))
            });

            DesktopObserver::with_platform(Arc::clone(publisher), self.reader(), watch, retry_delay)
         }
      }

      fn wait_for(condition: impl Fn() -> bool) {
         for _ in 0..500 {
            if condition() {
               return;
            }
            thread::sleep(Duration::from_millis(10));
         }
         panic!("condition not reached");
      }

      fn snapshot(sequence: u64, status: ConnectionStatus) -> Option<StatusSnapshot> {
         Some(StatusSnapshot { sequence, status })
      }

      #[test]
      fn notifications_during_a_read_cause_one_more_read() {
         let (release, gate) = mpsc::channel::<()>();
         let gate = Mutex::new(gate);
         let reads = Arc::new(AtomicUsize::new(0));
         let counted = Arc::clone(&reads);
         // Blocks until the test lets it finish, so notifications can pile up
         // while a read is in progress.
         let gated_read: StatusReader = Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(5));
            Ok(status(true))
         });
         let publisher = Arc::new(publisher());
         let worker = RefreshWorker::spawn(Arc::clone(&publisher), gated_read, NO_RETRY).unwrap();
         let signal = worker.signal();

         signal.notify();
         wait_for(|| reads.load(Ordering::SeqCst) == 1);

         for _ in 0..5 {
            signal.notify();
         }
         release.send(()).unwrap();
         wait_for(|| reads.load(Ordering::SeqCst) == 2);
         release.send(()).unwrap();
         thread::sleep(Duration::from_millis(100));

         assert_eq!(reads.load(Ordering::SeqCst), 2);
         assert_eq!(publisher.snapshot().map(|s| s.status), Some(status(true)));
      }

      #[test]
      fn a_listener_registered_before_the_status_is_known_gets_the_first_status() {
         let publisher = Arc::new(publisher());
         let (_, received) = recorder(&publisher);
         let platform = FakePlatform::new(Answer::NotYetKnown);
         let worker =
            RefreshWorker::spawn(Arc::clone(&publisher), platform.reader(), NO_RETRY).unwrap();
         let signal = worker.signal();

         signal.notify();
         wait_for(|| platform.reads() == 1);
         assert_eq!(publisher.snapshot(), None);

         // The platform reports its first status and notifies.
         platform.set(Answer::Status(metered()));
         signal.notify();
         wait_for(|| publisher.snapshot().is_some());

         assert_eq!(statuses(&publisher, &received), vec![(1, metered())]);
      }

      #[test]
      fn a_read_that_fails_after_a_notification_is_retried() {
         const DELAY: Duration = Duration::from_millis(50);

         let publisher = Arc::new(publisher());
         let (_, received) = recorder(&publisher);
         let platform = FakePlatform::new(Answer::Status(metered()));
         let worker =
            RefreshWorker::spawn(Arc::clone(&publisher), platform.reader(), DELAY).unwrap();
         let signal = worker.signal();

         signal.notify();
         wait_for(|| platform.reads() == 1);

         // The status changes, but the read after the notification fails.
         platform.set_answers([Answer::Failure, Answer::Status(status(false))]);
         signal.notify();
         wait_for(|| publisher.snapshot() == snapshot(2, status(false)));
         // A retry that works is the last one.
         thread::sleep(DELAY * 2);

         assert_eq!(platform.reads(), 3);
         assert_eq!(
            statuses(&publisher, &received),
            vec![(1, metered()), (2, status(false))]
         );
      }

      #[test]
      fn a_listener_gets_the_first_status_from_the_worker_when_the_watcher_never_notifies() {
         let publisher = Arc::new(publisher());
         let platform = FakePlatform::new(Answer::Status(metered()));
         let observer = platform.observer(&publisher, NO_RETRY);
         let received = Arc::new(Mutex::new(Vec::new()));

         observer.add_listener(record_into(&received)).unwrap();
         wait_for(|| !received.lock().unwrap().is_empty());

         assert_eq!(statuses(&publisher, &received), vec![(1, metered())]);
         assert_eq!(platform.reads(), 1);
      }

      #[test]
      fn a_subscriber_gets_the_published_status_without_a_read_while_observing() {
         let publisher = Arc::new(publisher());
         let platform = FakePlatform::new(Answer::Status(metered()));
         let observer = platform.observer(&publisher, NO_RETRY);

         observer.ensure_observing().unwrap();
         // The worker's first read.
         wait_for(|| publisher.snapshot().is_some());
         platform.set(Answer::Failure);

         assert!(observer.prepare_subscriber().is_ok());
         assert_eq!(platform.reads(), 1);
         assert_eq!(publisher.snapshot(), snapshot(1, metered()));
      }

      #[test]
      fn a_subscriber_reads_again_after_an_earlier_read_failed() {
         let publisher = Arc::new(publisher());
         let platform = FakePlatform::new(Answer::Failure);
         let observer = platform.observer(&publisher, NO_RETRY);

         observer.prepare_subscriber().unwrap();
         // The subscriber's read and the worker's first read both failed.
         wait_for(|| platform.reads() == 2);
         platform.set(Answer::Status(metered()));

         observer.prepare_subscriber().unwrap();
         assert_eq!(publisher.snapshot(), snapshot(1, metered()));
      }

      #[test]
      fn a_subscriber_gets_nothing_while_the_status_is_not_known_yet() {
         let publisher = Arc::new(publisher());
         let platform = FakePlatform::new(Answer::NotYetKnown);
         let observer = platform.observer(&publisher, NO_RETRY);

         assert!(observer.prepare_subscriber().is_ok());
         assert_eq!(publisher.snapshot(), None);
      }

      #[test]
      fn observing_again_starts_neither_the_watcher_nor_the_worker_again() {
         let publisher = Arc::new(publisher());
         let platform = FakePlatform::new(Answer::Status(metered()));
         let observer = platform.observer(&publisher, NO_RETRY);
         let received = Arc::new(Mutex::new(Vec::new()));

         observer.ensure_observing().unwrap();
         wait_for(|| publisher.snapshot().is_some());
         observer.ensure_observing().unwrap();
         observer.prepare_subscriber().unwrap();
         observer.add_listener(record_into(&received)).unwrap();
         thread::sleep(Duration::from_millis(100));

         assert_eq!(platform.watchers(), 1);
         // Only the first worker's first read.
         assert_eq!(platform.reads(), 1);
         assert_eq!(statuses(&publisher, &received), vec![(1, metered())]);
      }

      #[test]
      fn a_failed_watcher_start_registers_nothing_and_the_next_call_starts_it() {
         let publisher = Arc::new(publisher());
         let platform = FakePlatform::new(Answer::Status(metered()));
         let watching = Arc::clone(&platform);
         let failed = AtomicBool::new(false);
         // Fails on its first call only.
         let watch: WatcherFactory = Box::new(move |on_change| {
            if !failed.swap(true, Ordering::SeqCst) {
               return Err(crate::Error::DetectionFailed {
                  message: String::from("watcher unavailable"),
                  code: None,
               });
            }
            *watching.on_change.lock().unwrap() = Some(on_change);
            Ok(Box::new(()))
         });
         let observer = DesktopObserver::with_platform(
            Arc::clone(&publisher),
            platform.reader(),
            watch,
            NO_RETRY,
         );
         let rejected = Arc::new(Mutex::new(Vec::new()));
         let received = Arc::new(Mutex::new(Vec::new()));

         assert!(observer.add_listener(record_into(&rejected)).is_err());
         observer.add_listener(record_into(&received)).unwrap();
         // The worker's first read.
         wait_for(|| publisher.snapshot().is_some());

         platform.set(Answer::Status(status(false)));
         platform.notify();
         wait_for(|| publisher.snapshot() == snapshot(2, status(false)));

         assert_eq!(
            statuses(&publisher, &received),
            vec![(1, metered()), (2, status(false))]
         );
         assert_eq!(statuses(&publisher, &rejected), vec![]);
      }

      #[test]
      fn a_platform_change_notification_reaches_listeners() {
         let publisher = Arc::new(publisher());
         let (_, received) = recorder(&publisher);
         let platform = FakePlatform::new(Answer::Status(metered()));
         let observer = platform.observer(&publisher, NO_RETRY);

         observer.ensure_observing().unwrap();
         // The worker's first read.
         wait_for(|| publisher.snapshot().is_some());

         platform.set(Answer::Status(status(false)));
         platform.notify();
         wait_for(|| publisher.snapshot() == snapshot(2, status(false)));

         assert_eq!(
            statuses(&publisher, &received),
            vec![(1, metered()), (2, status(false))]
         );
      }

      #[test]
      fn a_read_that_started_first_and_finishes_last_does_not_replace_a_newer_status() {
         let (started_sender, started) = mpsc::channel();
         let (release, gate) = mpsc::channel::<()>();
         let started_sender = Mutex::new(started_sender);
         let gate = Mutex::new(gate);
         let first = AtomicBool::new(true);
         // The first read sees the old status and finishes only when released.
         let read: StatusReader = Arc::new(move || {
            if first.swap(false, Ordering::SeqCst) {
               started_sender.lock().unwrap().send(()).unwrap();
               let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(5));
               return Ok(status(true));
            }
            Ok(status(false))
         });
         let publisher = Arc::new(publisher());
         let observer = DesktopObserver::with_platform(
            Arc::clone(&publisher),
            read,
            Box::new(|_| Ok(Box::new(()))),
            NO_RETRY,
         );

         // The worker's first read.
         observer.ensure_observing().unwrap();
         started.recv_timeout(Duration::from_secs(5)).unwrap();
         observer.prepare_subscriber().unwrap();
         assert_eq!(publisher.snapshot(), snapshot(1, status(false)));
         release.send(()).unwrap();
         // Joins the worker, so its read has finished.
         drop(observer);

         assert_eq!(publisher.snapshot(), snapshot(1, status(false)));
      }
   }
}
