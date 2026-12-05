fn fib(n: i32) -> i32 {
    if n < 2 {
        return n;
    }
    fib(n - 1) + fib(n - 2)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let size = args.next().and_then(|arg| arg.parse::<i32>().ok());
    let Some(size) = size.filter(|size| (0..=46).contains(size)) else {
        std::process::exit(2);
    };
    if args.next().is_some() {
        std::process::exit(2);
    }
    println!("{}", fib(size));
}
