//! Takes the lock file named and says whether it could; with a second argument holds it that many seconds.

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("a lock file");
    let held = pengvin_win32::psm::reserve_instance(path.as_ref());
    println!("{}", held.as_ref().map_or_else(|why| format!("refused: {why}"), |_| "taken".into()));
    std::thread::sleep(std::time::Duration::from_secs(args.next().and_then(|s| s.parse().ok()).unwrap_or(0)));
}
