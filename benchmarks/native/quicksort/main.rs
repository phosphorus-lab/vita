fn sort(data: &mut [[[usize; 256]; 64]], mut lo: usize, mut hi: usize) {
    while hi - lo > 1 {
        let pivot_index = lo + (hi - lo) / 2;
        let last = hi - 1;
        let pivot = data[pivot_index / 16384][(pivot_index / 256) % 64][pivot_index % 256];
        data[pivot_index / 16384][(pivot_index / 256) % 64][pivot_index % 256] = data[last / 16384][(last / 256) % 64][last % 256];
        let mut at = lo;
        for i in lo..last {
            let value = data[i / 16384][(i / 256) % 64][i % 256];
            if value < pivot {
                data[i / 16384][(i / 256) % 64][i % 256] = data[at / 16384][(at / 256) % 64][at % 256];
                data[at / 16384][(at / 256) % 64][at % 256] = value;
                at += 1;
            }
        }
        data[last / 16384][(last / 256) % 64][last % 256] = data[at / 16384][(at / 256) % 64][at % 256];
        data[at / 16384][(at / 256) % 64][at % 256] = pivot;

        // Recurse on the smaller partition to bound stack depth.
        if at - lo < hi - at - 1 {
            sort(data, lo, at);
            lo = at + 1;
        } else {
            sort(data, at + 1, hi);
            hi = at;
        }
    }
}

fn main() {
    let size: usize = std::env::args().nth(1).unwrap().parse().unwrap();
    assert!((1..=10_000_000).contains(&size));
    let mut data = vec![[[0; 256]; 64]; size.div_ceil(16384)];

    let mut state = 1;
    for i in 0..size {
        state = (state * 48271) % 2147483647;
        data[i / 16384][(i / 256) % 64][i % 256] = state;
    }

    sort(&mut data, 0, size);
    let mut checksum = 0;
    for i in 0..size {
        checksum = (checksum + (i + 1) * data[i / 16384][(i / 256) % 64][i % 256]) % 1000000007;
    }
    println!("{checksum}");
}
