const BASE_SIZE: usize = 5000;
const PRIME_CAPACITY: usize = 1300;
const PERIOD: usize = 1155;
const SEGMENT_SIZE: usize = 5775;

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
    // The gaps are measured in odd positions, so a gap of 3 advances by 6.
    let residues = [1, 7, 11, 13, 17, 19, 23, 29];
    let gaps = [3, 2, 1, 2, 1, 2, 3, 1];
    for prime in (3..=root).step_by(2) {
        if base[(prime - 3) / 2] != 0 {
            continue;
        }
        if prime > 11 {
            let mut phase = 0;
            while residues[phase] != prime % 30 {
                phase += 1;
            }
            primes[prime_count] = prime;
            // Store the next odd index and cofactor phase in the same word.
            next[prime_count] = ((prime * prime - 3) / 2) * 8 + phase;
            prime_count += 1;
        }
        for multiple in (prime * prime..=root).step_by(2 * prime) {
            base[(multiple - 3) / 2] = 1;
        }
    }

    // Reuse the base sieve as a mask for multiples of 3, 5, 7 and 11.
    for (i, flag) in base[..PERIOD].iter_mut().enumerate() {
        let odd = 2 * i + 3;
        *flag = i32::from(odd % 3 == 0 || odd % 5 == 0 || odd % 7 == 0 || odd % 11 == 0);
    }

    let odds = (limit - 1) / 2;
    let mut count = 1;
    let mut active = 0;
    // The mask also excludes the small primes themselves.
    for small in (3..=limit.min(11)).step_by(2) {
        if small != 9 {
            count += 1;
        }
    }
    let mut flags = [0i32; SEGMENT_SIZE];
    let mut low = 0;
    while low < odds {
        let length = (odds - low).min(SEGMENT_SIZE);
        let high = low + length;
        while active < prime_count && next[active] / 8 < high {
            active += 1;
        }

        let segment = &mut flags[..length];
        for chunk in segment.chunks_mut(PERIOD) {
            chunk.copy_from_slice(&base[..chunk.len()]);
        }
        for p in 0..active {
            let mut index = next[p] / 8 - low;
            let mut phase = next[p] % 8;
            let prime = primes[p];
            while index < segment.len() {
                segment[index] = 1;
                index += prime * gaps[phase];
                phase = (phase + 1) % 8;
            }
            next[p] = (low + index) * 8 + phase;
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
