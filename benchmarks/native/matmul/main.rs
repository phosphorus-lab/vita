fn main() {
    let size: usize = std::env::args().nth(1).unwrap().parse().unwrap();
    assert!((1..=1024).contains(&size));

    let mut a = vec![vec![0.0f64; size]; size];
    let mut bt = vec![vec![0.0f64; size]; size];
    let mut left = 1.0;
    let mut right = 1.0;
    for i in 0..size {
        for j in 0..size {
            a[i][j] = left;
            bt[i][j] = right;
            left += 1.0;
            right += 1.0;
            if left == 14.0 {
                left = 1.0;
            }
            if right == 18.0 {
                right = 1.0;
            }
        }
    }

    let mut checksum = 0.0;
    let mut weight = 1.0;
    for arow in &a {
        for brow in &bt {
            let mut sum = 0.0;
            for k in 0..size {
                sum += arow[k] * brow[k];
            }
            checksum += weight * sum;
            weight += 1.0;
            if weight == 8.0 {
                weight = 1.0;
            }
        }
    }
    println!("{}", checksum as u64);
}
