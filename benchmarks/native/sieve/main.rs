fn main() {
    let limit: usize = std::env::args().nth(1).unwrap().parse().unwrap();
    assert!((1..=100_000_000).contains(&limit));

    let mut base = [0i32; 10_001];
    let mut segment = [0i32; 4096];
    let mut root = 0;
    while (root + 1) * (root + 1) <= limit {
        root += 1;
    }
    let mut prime = 2;
    while prime * prime <= root {
        if base[prime] == 0 {
            let mut multiple = prime * prime;
            while multiple <= root {
                base[multiple] = 1;
                multiple += prime;
            }
        }
        prime += 1;
    }

    let mut count = 0;
    let mut low = 2;
    while low <= limit {
        let length = (limit - low + 1).min(4096);
        let high = low + length;
        segment[..length].fill(0);

        let mut prime = 2;
        while prime <= root && prime * prime < high {
            if base[prime] == 0 {
                let first = ((low + prime - 1) / prime) * prime;
                let mut multiple = first.max(prime * prime);
                while multiple < high {
                    segment[multiple - low] = 1;
                    multiple += prime;
                }
            }
            prime += 1;
        }

        for &entry in &segment[..length] {
            if entry == 0 {
                count += 1;
            }
        }
        low = high;
    }
    println!("{count}");
}
