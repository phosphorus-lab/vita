use std::process::ExitCode;
use vita::driver::{self, Frontend};

fn main() -> ExitCode {
    match driver::execute(
        &std::env::args().skip(1).collect::<Vec<_>>(),
        Frontend::Foundation,
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err((status, message)) => {
            eprintln!("{message}");
            ExitCode::from(status)
        }
    }
}
