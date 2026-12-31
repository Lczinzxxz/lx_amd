//! Sleeps and wakes of `futex` mixed with the system's own locks, 24 pairs of threads: a lost wake stops a pair and
//! ends the program with 1. `futex_stress [seconds]`; prints the hand-overs a second.
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use pengvin_linux::clock::Deadline;
use pengvin_linux::futex;

const PAIRS: usize = 24;

fn main() {
    let seconds: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(10);
    let locks: Arc<[(Mutex<u64>, Condvar); 4]> = Arc::new(std::array::from_fn(|_| Default::default()));
    let counts: Arc<[AtomicU64; PAIRS]> = Arc::new(std::array::from_fn(|_| AtomicU64::new(0)));
    for pair in 0..PAIRS {
        let word = Arc::new(AtomicU32::new(0));
        for side in 0..2u32 {
            let (word, locks, counts) = (word.clone(), locks.clone(), counts.clone());
            std::thread::spawn(move || {
                let mut n = 0usize;
                loop {
                    loop {
                        let now = word.load(SeqCst);
                        if now & 1 == side {
                            break;
                        }
                        // Pairs in threes: never a time limit, a short one, one that is often just missed.
                        let deadline = match pair % 3 {
                            0 => Deadline::Never,
                            1 => Deadline::Monotonic(pengvin_linux::clock::monotonic() + Duration::from_millis(1)),
                            _ => Deadline::Monotonic(pengvin_linux::clock::monotonic() + Duration::from_micros(300)),
                        };
                        futex::wait(&word, now, deadline);
                    }
                    n += 1;
                    let (lock, bell) = &locks[(n + pair) % locks.len()];
                    let mut held = lock.lock().unwrap();
                    *held += 1;
                    if n % 7 == 0 {
                        let _ = bell.wait_timeout(held, Duration::from_micros(200)).unwrap();
                    } else {
                        drop(held);
                        bell.notify_one();
                    }
                    counts[pair].fetch_add(1, SeqCst);
                    word.fetch_add(1, SeqCst);
                    futex::wake(&word, 1);
                }
            });
        }
    }
    let start = Instant::now();
    let mut before = [0; PAIRS];
    while start.elapsed().as_secs() < seconds {
        std::thread::sleep(Duration::from_secs(1));
        for (pair, was) in before.iter_mut().enumerate() {
            let now = counts[pair].load(SeqCst);
            if now == *was {
                println!("pair {pair} stands still after {now} hand-overs");
                std::process::exit(1);
            }
            *was = now;
        }
    }
    println!("{} hand-overs a second", before.iter().sum::<u64>() / seconds);
}
