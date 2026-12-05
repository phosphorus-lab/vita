const BASE_SIZE: usize = 5000;
const PRIME_CAPACITY: usize = 1300;
const SEGMENT_SIZE: usize = 6144;

fn main() {
    let limit: usize = std::env::args().nth(1).unwrap().parse().unwrap();
    assert!((1..=100_000_000).contains(&limit));
    if limit == 1 {
        println!("0");
        return;
    }

    let mut root = 0;
    while (root + 1) * (root + 1) <= limit {
        root += 1;
    }
    let mut base = [0i32; BASE_SIZE];
    let mut primes = [0usize; PRIME_CAPACITY];
    let mut next = [0usize; PRIME_CAPACITY];
    let mut prime_count = 0;
    for prime in (3..=root).step_by(2) {
        if base[(prime - 3) / 2] != 0 {
            continue;
        }
        primes[prime_count] = prime;
        next[prime_count] = (prime * prime - 3) / 2;
        prime_count += 1;
        for multiple in (prime * prime..=root).step_by(2 * prime) {
            base[(multiple - 3) / 2] = 1;
        }
    }

    let odds = (limit - 1) / 2;
    let mut count = 1;
    let mut active = 0;
    let mut flags = [0i32; SEGMENT_SIZE];
    let mut low = 0;
    while low < odds {
        let length = (odds - low).min(SEGMENT_SIZE);
        let high = low + length;
        while active < prime_count && next[active] < high {
            active += 1;
        }

        let segment = &mut flags[..length];
        segment.fill(0);
        for p in 0..active {
            let mut index = next[p] - low;
            let step = primes[p];
            while index < segment.len() {
                segment[index] = 1;
                index += step;
            }
            next[p] = low + index;
        }
        for &flag in &*segment {
            if flag == 0 {
                count += 1;
            }
        }
        low = high;
    }
    println!("{count}");
}
