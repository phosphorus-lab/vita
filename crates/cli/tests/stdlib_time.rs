use std::fs;
use std::process::{Command, Output};

#[path = "../../../tests/redesign_support/mod.rs"]
mod support;
use support::Scratch;

fn require_success(output: Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn time_retries_an_interrupted_sleep_with_the_remaining_timespec() {
    let scratch = Scratch::new();
    let source = scratch.0.join("time.vita");
    fs::write(
        &source,
        r#"
        #stdlib::time;
        print(time::now_ns() > 0);
        $start = time::monotonic_ns();
        print(time::sleep_ns(-1));
        print(time::sleep_ns(5777777777));
        print(time::sleep_ns(3000001234));
        print(time::monotonic_ns() >= start);
        "#,
    )
    .unwrap();

    let fake = scratch.0.join("clock.c");
    let library = scratch.0.join("clock.so");
    fs::write(
        &fake,
        r#"
        #include <errno.h>
        #include <stdlib.h>
        #include <time.h>

        static int step;

        int clock_nanosleep(clockid_t clock, int flags,
                const struct timespec *request, struct timespec *remaining) {
            if (clock != CLOCK_MONOTONIC || flags != 0) abort();
            switch (step++) {
            case 0:
                if (request->tv_sec != 5 || request->tv_nsec != 777777777) abort();
                *remaining = (struct timespec){2, 123456789};
                return EINTR;
            case 1:
                if (request->tv_sec != 2 || request->tv_nsec != 123456789) abort();
                return 0;
            case 2:
                if (request->tv_sec != 3 || request->tv_nsec != 1234) abort();
                return EINVAL;
            default:
                abort();
            }
        }
        "#,
    )
    .unwrap();
    require_success(
        Command::new("clang")
            .args(["-shared", "-fPIC"])
            .arg(&fake)
            .arg("-o")
            .arg(&library)
            .output()
            .unwrap(),
    );

    let vitac = env!("CARGO_BIN_EXE_vitac");
    let verify = |output: Output| {
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "true\nfalse\ntrue\nfalse\ntrue\n"
        );
        require_success(output);
    };
    verify(
        Command::new(vitac)
            .arg("run")
            .arg(&source)
            .env("LD_PRELOAD", &library)
            .output()
            .unwrap(),
    );
    for level in ["-O0", "-O2"] {
        let native = scratch.0.join(format!("time{level}"));
        require_success(
            Command::new(vitac)
                .arg(level)
                .arg(&source)
                .arg("-o")
                .arg(&native)
                .output()
                .unwrap(),
        );
        verify(
            Command::new(native)
                .env("LD_PRELOAD", &library)
                .output()
                .unwrap(),
        );
    }
}
