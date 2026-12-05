fn count(start: u64, end: u64, modulus: u64) -> u64 {
    (start..end).filter(|i| (i * i + i) % modulus < 1234).count() as u64
}

fn main() {
    let mut args = std::env::args().skip(1);
    let end: u64 = args.next().unwrap().parse().unwrap();
    let modulus: u64 = args.next().unwrap().parse().unwrap();
    assert!(end <= u32::MAX.into() && modulus > 0);
    #[cfg(two_threads)]
    let matches = std::thread::scope(|scope| {
        let first = scope.spawn(|| count(0, end / 2, modulus));
        count(end / 2, end, modulus) + first.join().unwrap()
    });
    #[cfg(not(two_threads))]
    let matches = count(0, end, modulus);
    println!("{matches}");
}
