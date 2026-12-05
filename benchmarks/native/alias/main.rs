use std::rc::Rc;

const ARRAY_SIZE: usize = 64;

fn main() {
    let limit: i32 = std::env::args()
        .nth(1)
        .expect("expected iterations")
        .parse()
        .expect("invalid iterations");
    let original: Rc<[i32; ARRAY_SIZE]> = Rc::new(std::array::from_fn(|index| index as i32 + 1));

    let mut checksum = 0;
    let mut position = 0;
    for iteration in 0..limit {
        let mut copy = Rc::clone(&original);
        Rc::make_mut(&mut copy)[position] += 1 + iteration % 127;
        for index in 0..ARRAY_SIZE {
            checksum = (checksum * 33 + original[index] + copy[index]) % 1_000_003;
        }
        position = (position + 17) % ARRAY_SIZE;
    }
    println!("{checksum}");
}
