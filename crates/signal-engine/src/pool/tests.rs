use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::{MAX_SPIN, Pool, Shared};
use crate::engine::Schedule;
use crate::shared::Job;
use crate::wake::{RtPolicy, Waiter};

use crate::shared::{Access, PlanCells};

use std::sync::Condvar;
use std::sync::mpsc;

/// Waits (polling, up to a ceiling far above any bound, so a loaded
/// machine cannot fail a test by being slow) until `done`.
fn eventually(done: impl Fn() -> bool) -> bool {
    let ceiling = Instant::now() + Duration::from_secs(5);
    while !done() && Instant::now() < ceiling {
        thread::sleep(Duration::from_millis(1));
    }
    done()
}

fn all_parked(shared: &Shared) -> bool {
    shared
        .alive
        .iter()
        .enumerate()
        .all(|(w, a)| shared.parking.is_parked(w) || !a.load(Ordering::SeqCst))
}

/// Runs one (empty) job on the pool.
fn run_job(pool: &mut Pool, epoch: u64) {
    let mut cells = PlanCells::default();
    let body = |_: &mut Access<'_>, _: usize| {};
    let (mut dispatch, stats) = pool.split();
    let job = Job::new(&mut cells, epoch, &body, stats);
    dispatch.run(&job, usize::MAX);
}

/// A counting semaphore per worker (a `Mutex` and `Condvar`: tests only),
/// as the `semaphore` policy's [`Waiter`], counting every signal and
/// every return from a wait.
struct Counting {
    state: Mutex<(Vec<u64>, usize)>,
    changed: Condvar,
    signals: AtomicU64,
    returns: AtomicU64,
}

impl Counting {
    fn new(workers: usize) -> Arc<Counting> {
        Arc::new(Counting {
            state: Mutex::new((vec![0; workers], 0)),
            changed: Condvar::new(),
            signals: AtomicU64::new(0),
            returns: AtomicU64::new(0),
        })
    }

    /// Every worker waits and no signal is pending.
    fn quiet(&self, workers: usize) -> bool {
        let state = self.state.lock().unwrap();
        state.1 == workers && state.0.iter().all(|&n| n == 0)
    }
}

impl Waiter for Counting {
    fn wait(&self, w: usize) {
        let mut state = self.state.lock().unwrap();
        state.1 += 1;
        while state.0[w] == 0 {
            state = self.changed.wait(state).unwrap();
        }
        state.0[w] -= 1;
        state.1 -= 1;
        self.returns.fetch_add(1, Ordering::SeqCst);
    }

    fn signal(&self, w: usize) {
        let mut state = self.state.lock().unwrap();
        state.0[w] += 1;
        self.signals.fetch_add(1, Ordering::SeqCst);
        self.changed.notify_all();
    }
}

/// AC-idle (M2.6-5, M2.7-1 C12): a spin longer than [`MAX_SPIN`] is
/// clamped to it, and under every policy, after a job and a callback
/// start, every worker parks once its bound has passed.
#[test]
fn idle_workers_park_after_the_spin_bound() {
    for policy in RtPolicy::ALL {
        let schedule = Schedule {
            spin_ns: 1_000_000_000,
            budget_ns: 1_000_000_000,
            policy,
            ..Schedule::DEFAULT
        };
        let mut pool = Pool::new(3, &schedule, None);
        assert_eq!(pool.shared.spin, MAX_SPIN);
        let budget = (policy == RtPolicy::BudgetSpin).then_some(MAX_SPIN);
        assert_eq!(pool.shared.budget_spin, budget);
        run_job(&mut pool, 1);
        pool.begin_callback(true, usize::MAX);
        pool.end_callback();
        assert!(
            eventually(|| all_parked(&pool.shared)),
            "{policy}: a worker still spins 5 s after its last job"
        );
    }
    // budget-spin: 0.9 × the budget, when that is below the bound.
    let schedule = Schedule {
        policy: RtPolicy::BudgetSpin,
        budget_ns: 333_333,
        ..Schedule::DEFAULT
    };
    let pool = Pool::new(1, &schedule, None);
    assert_eq!(pool.shared.budget_spin, Some(Duration::from_nanos(299_997)));
}

/// M2.10-5: under every policy, workers beyond a job's `eligible` never
/// join it and are never woken for it, and every worker parks after its
/// bound. Eligibility is stored before the open, and a joiner reads it
/// after the open, so this holds whatever the timing.
#[test]
fn ineligible_workers_never_join_and_park() {
    for policy in RtPolicy::ALL {
        let schedule = Schedule {
            policy,
            trace: true,
            ..Schedule::DEFAULT
        };
        let mut pool = Pool::new(3, &schedule, None);
        for n in 0..500u64 {
            pool.begin_callback(true, 1);
            let mut cells = PlanCells::default();
            let body = |_: &mut Access<'_>, _: usize| {};
            let (mut dispatch, stats) = pool.split();
            let job = Job::new(&mut cells, n + 1, &body, stats);
            dispatch.run(&job, 1);
            pool.end_callback();
            if n % 50 == 0 {
                thread::sleep(Duration::from_micros(200));
            }
        }
        assert!(
            eventually(|| all_parked(&pool.shared)),
            "{policy}: a worker still spins 5 s after its last job"
        );
        let wake = pool.wake_stats().unwrap();
        assert_eq!(&wake.job_ns[1..], &[0, 0], "{policy}: {wake:?}");
        let woken: Vec<u64> = wake.per_worker.iter().map(|s| s.count).collect();
        assert_eq!(&woken[1..], &[0, 0], "{policy}: {wake:?}");
    }
}

/// C12 (auditor-2): every wake path reaches workers blocked on the
/// `semaphore` policy's waiter: the callback-start wake, a segment's,
/// posted requests and the shutdown. No wake is lost: once every worker
/// waits again, the waits that returned equal the signals sent (requests
/// and the shutdown included, whose surplus counts are spurious wakes);
/// the trace saw every wake it stamped; a callback that cannot go
/// parallel wakes nobody; and the pool drops while every worker waits.
#[test]
fn every_wake_path_reaches_workers_blocked_on_the_waiter() {
    const WORKERS: usize = 3;
    let waiter = Counting::new(WORKERS);
    let schedule = Schedule {
        policy: RtPolicy::Semaphore,
        trace: true,
        ..Schedule::DEFAULT
    };
    let mut pool = Pool::new(WORKERS, &schedule, Some(waiter.clone()));
    assert!(pool.waits_on_waiter());
    assert!(eventually(|| waiter.quiet(WORKERS)), "the workers wait");

    // Posted requests, while every worker waits.
    let workers = pool.handle(WORKERS + 1);
    let ran = Arc::new(AtomicU64::new(0));
    for _ in 0..3 {
        let ran = Arc::clone(&ran);
        let generation = workers.post(move |_| {
            ran.fetch_add(1, Ordering::SeqCst);
        });
        assert!(workers.wait(generation, Duration::from_secs(5)).complete());
        assert!(eventually(|| waiter.quiet(WORKERS)));
    }
    assert_eq!(ran.load(Ordering::SeqCst), 3 * WORKERS as u64);

    // A callback that cannot go parallel wakes nobody.
    let before = waiter.signals.load(Ordering::SeqCst);
    pool.begin_callback(false, usize::MAX);
    pool.end_callback();
    assert_eq!(waiter.signals.load(Ordering::SeqCst), before);

    // Callback starts, with jobs in some, at varying gaps.
    let mut rng = 1u64;
    for n in 0..2_000u64 {
        pool.begin_callback(true, usize::MAX);
        if n % 3 == 0 {
            run_job(&mut pool, n + 1);
        }
        pool.end_callback();
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
        if rng >> 62 == 0 {
            thread::sleep(Duration::from_micros(rng >> 54 & 127));
        }
    }
    assert!(
        eventually(|| waiter.quiet(WORKERS)),
        "the workers wait again"
    );
    assert_eq!(
        waiter.returns.load(Ordering::SeqCst),
        waiter.signals.load(Ordering::SeqCst),
        "every signal was consumed"
    );
    let wake = pool.wake_stats().unwrap();
    assert!(wake.wakes_signalled > 0);
    assert_eq!(wake.wakes_observed, wake.wakes_signalled, "{wake:?}");
    assert_eq!(wake.callbacks, 2_001);
    assert_eq!(wake.wake.count, wake.wakes_observed);
    assert_eq!(wake.per_worker.len(), WORKERS);

    // The shutdown, while every worker waits.
    let (done, dropped) = mpsc::channel();
    thread::spawn(move || {
        drop(pool);
        let _ = done.send(());
    });
    assert!(
        dropped.recv_timeout(Duration::from_secs(5)).is_ok(),
        "the pool did not stop"
    );
}

/// C12 (auditor-1-02): under `fanout` a callback start reaches the
/// parked workers through a tree that ends: each worker passes the wake
/// on at most once per callback, so a callback sends at most 2 + 2W
/// wakes, and the workers all park again.
#[test]
fn fanout_propagation_ends() {
    const WORKERS: usize = 6;
    let schedule = Schedule {
        policy: RtPolicy::Fanout,
        trace: true,
        ..Schedule::DEFAULT
    };
    let pool = Pool::new(WORKERS, &schedule, None);
    for _ in 0..200 {
        assert!(eventually(|| all_parked(&pool.shared)));
        let before = pool.wake_stats().unwrap().wakes_signalled;
        pool.begin_callback(true, usize::MAX);
        pool.end_callback();
        assert!(eventually(|| all_parked(&pool.shared)), "the tree ended");
        let sent = pool.wake_stats().unwrap().wakes_signalled - before;
        assert!((2..=2 + 2 * WORKERS as u64).contains(&sent), "{sent}");
    }
    let wake = pool.wake_stats().unwrap();
    assert!(eventually(
        || pool.wake_stats().unwrap().wakes_observed == wake.wakes_signalled
    ));
}
