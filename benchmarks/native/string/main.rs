fn main() {
    let limit: i32 = std::env::args()
        .nth(1)
        .expect("expected iterations")
        .parse()
        .expect("invalid iterations");
    let mut checksum = 0usize;
    for iteration in 0..limit {
        let value = iteration % 100_000;
        let record = format!("reading={value};status=ok");
        let payload = record[8..].to_owned();
        for byte in payload.bytes() {
            checksum = (checksum * 33 + usize::from(byte)) % 1_000_003;
        }
    }
    println!("{checksum}");
}
