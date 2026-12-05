fn count(start: u64, end: u64, modulus: u64) -> u64 {
    (start..end)
        .filter(|i| (i * i + i) % modulus < 1234)
        .count() as u64
}

fn main() {
    let mut args = std::env::args().skip(1);
    let end: u64 = args.next().unwrap().parse().unwrap();
    let modulus: u64 = args.next().unwrap().parse().unwrap();
    assert!(end <= u32::MAX.into() && modulus > 0);
    #[cfg(manual_threads)]
    let matches = std::thread::scope(|scope| {
        let n: u64 = args.next().unwrap().parse().unwrap();
        assert!((1..=8).contains(&n));
        let boundary = |k: u64| k * (end / n) + k.min(end % n);
        let workers: Vec<_> = (0..n - 1)
            .map(|k| {
                let (lo, hi) = (boundary(k), boundary(k + 1));
                scope.spawn(move || count(lo, hi, modulus))
            })
            .collect();
        let last = count(boundary(n - 1), end, modulus);
        last + workers.into_iter().map(|w| w.join().unwrap()).sum::<u64>()
    });
    #[cfg(not(manual_threads))]
    let matches = count(0, end, modulus);
    println!("{matches}");
}
