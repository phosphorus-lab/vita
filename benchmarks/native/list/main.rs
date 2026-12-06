struct Node {
    value: i64,
    next: Option<Box<Node>>,
}

fn build(size: i64) -> Option<Box<Node>> {
    let mut list = None;
    for index in (1..=size).rev() {
        list = Some(Box::new(Node {
            value: index,
            next: list,
        }));
    }
    list
}

fn checksum(mut remaining: Option<Box<Node>>, size: i64) -> i64 {
    let mut total = 0;
    for position in 1..=size {
        let Some(node) = remaining else {
            std::process::exit(1);
        };
        total += position * node.value;
        remaining = node.next;
    }
    total
}

fn main() {
    let mut args = std::env::args().skip(1);
    let size = args.next().and_then(|arg| arg.parse::<i64>().ok());
    let Some(size) = size.filter(|size| (1..=1_000_000).contains(size)) else {
        std::process::exit(2);
    };
    if args.next().is_some() {
        std::process::exit(2);
    }
    println!("{}", checksum(build(size), size));
}
