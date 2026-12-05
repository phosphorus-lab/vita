fn escape(cr: f64, ci: f64) -> i32 {
    let mut zr = 0.0;
    let mut zi = 0.0;
    let mut iteration = 0;
    while iteration < 100 {
        let zr_squared = zr * zr;
        let zi_squared = zi * zi;
        if zr_squared + zi_squared > 4.0 {
            break;
        }
        zi = 2.0 * zr * zi + ci;
        zr = zr_squared - zi_squared + cr;
        iteration += 1;
    }
    iteration
}

fn checksum(width: f64) -> i32 {
    let scale = 3.0 / width;
    let mut total = 0;
    let mut y = 0.0;
    while y < width {
        let ci = y * scale - 1.5;
        let mut x = 0.0;
        while x < width {
            let cr = x * scale - 2.0;
            total += escape(cr, ci);
            x += 1.0;
        }
        y += 1.0;
    }
    total
}

fn main() {
    let mut args = std::env::args().skip(1);
    let size = args.next().and_then(|arg| arg.parse::<i32>().ok());
    let Some(size) = size.filter(|size| (1..=4096).contains(size)) else {
        std::process::exit(2);
    };
    if args.next().is_some() {
        std::process::exit(2);
    }
    println!("{}", checksum(f64::from(size)));
}
