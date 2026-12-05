struct Node {
    value: i64,
    left: Option<Box<Node>>,
    right: Option<Box<Node>>,
}

fn build(depth: i32, value: i64) -> Option<Box<Node>> {
    if depth < 0 {
        return None;
    }
    Some(Box::new(Node {
        value,
        left: build(depth - 1, value * 2),
        right: build(depth - 1, value * 2 + 1),
    }))
}

fn sum(tree: &Option<Box<Node>>) -> i64 {
    match tree {
        None => 0,
        Some(node) => node.value + sum(&node.left) + sum(&node.right),
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let size = args.next().and_then(|arg| arg.parse::<i32>().ok());
    let Some(size) = size.filter(|size| (0..=19).contains(size)) else {
        std::process::exit(2);
    };
    if args.next().is_some() {
        std::process::exit(2);
    }
    let tree = build(size, 1);
    let checksum = sum(&tree);
    drop(tree);
    println!("{checksum}");
}
