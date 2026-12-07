use std::process::{Command, Output};

#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;
use redesign_support::Scratch;

fn success(result: Output) -> Vec<u8> {
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

fn assert_modes(source: &str, expected: &str) {
    let scratch = Scratch::new();
    std::fs::write(scratch.0.join("test.vita"), source).unwrap();
    let vitac = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_vitac"))
            .args(args)
            .current_dir(&scratch.0)
            .output()
            .unwrap()
    };
    assert_eq!(success(vitac(&["run", "test.vita"])), expected.as_bytes());
    success(vitac(&["emit-llvm", "test.vita", "-o", "test.ll"]));
    success(
        Command::new("opt")
            .args(["-passes=verify", "-disable-output", "test.ll"])
            .current_dir(&scratch.0)
            .output()
            .unwrap(),
    );
    for mode in ["-O0", "-O2"] {
        success(vitac(&[
            mode,
            "--incremental",
            "cache",
            "test.vita",
            "-o",
            "test-program",
        ]));
        assert_eq!(
            success(
                Command::new(scratch.0.join("test-program"))
                    .output()
                    .unwrap()
            ),
            expected.as_bytes()
        );
    }
}

#[test]
fn worker_and_synchronization_abis_are_private_to_the_runtime() {
    for source in [
        "#runtime::sync_abi; sync_abi::dispatch(0, 0, 0, 0, 0, 0, 0, 0);",
        "#runtime::thread_abi; thread_abi::online_processors();",
    ] {
        let result = vita::redesign::check(source);
        assert!(result.unwrap_err().to_string().contains("private runtime"));
    }
}

#[test]
fn synchronized_values_and_channels_preserve_values_and_validate_handles() {
    assert_modes(
        r#"
        #stdlib::sync;
        fn report(result: Result<i64, str>) {
            result => {
                Result::Ok(value) => print(value),
                Result::Err(error) => print(error),
            };
        }
        fn handle(result: Result<i64, str>) -> i64 {
            result => {
                Result::Ok(value) => value,
                Result::Err(_) => 0i64,
            }
        }

        $atomic = handle(sync::atomic(9223372036854775807));
        report(sync::atomic_load(atomic));
        report(sync::atomic_add(atomic, 1));
        report(sync::atomic_load(atomic));
        sync::atomic_compare_exchange(atomic, 7, 10) => {
            Result::Ok(value) => print(value),
            Result::Err(error) => print(error),
        };
        sync::atomic_compare_exchange(atomic, 9223372036854775807, -5) => {
            Result::Ok(value) => print(value),
            Result::Err(error) => print(error),
        };
        report(sync::atomic_load(atomic));
        report(sync::atomic_store(atomic, 3));
        report(sync::atomic_add(atomic, 10));
        report(sync::mutex_get(atomic));

        $mutex = handle(sync::mutex(-5));
        report(sync::mutex_get(mutex));
        report(sync::mutex_set(mutex, 2));
        report(sync::mutex_add(mutex, 3));
        report(sync::mutex_swap(mutex, 9));
        report(sync::mutex_get(mutex));
        report(sync::mutex_set(mutex, -9223372036854775808));
        report(sync::mutex_add(mutex, -1));
        report(sync::mutex_get(mutex));
        report(sync::mutex_add(mutex, 9223372036854775807));
        report(sync::mutex_add(mutex, 1));
        report(sync::atomic_store(atomic, 0));
        report(sync::atomic_add(atomic, -9223372036854775808));

        report(sync::channel(0));
        report(sync::channel(2305843009213693952));
        $channel = handle(sync::channel(2));
        report(sync::try_receive(channel));
        report(sync::send(channel, 100));
        report(sync::send(channel, 101));
        report(sync::send(channel, 999));
        report(sync::try_receive(channel));
        report(sync::send(channel, 102));
        report(sync::try_receive(channel));
        report(sync::try_receive(channel));
        report(sync::try_receive(channel));

        report(sync::close(atomic));
        report(sync::close(atomic));
        report(sync::atomic_load(atomic));
        $new = handle(sync::atomic(0));
        print(atomic != new);
        report(sync::close(new));
        report(sync::close(channel));
        report(sync::close(mutex));
        "#,
        concat!(
            "9223372036854775807\nsynchronized integer overflow\n9223372036854775807\n",
            "false\ntrue\n-5\n3\n13\nwrong synchronization handle kind\n",
            "-5\n2\n5\n5\n9\n-9223372036854775808\nsynchronized integer overflow\n",
            "-9223372036854775808\n-1\n0\n0\n-9223372036854775808\n",
            "invalid channel capacity\ninvalid channel capacity\n",
            "channel empty\n0\n0\nchannel full\n100\n0\n101\n102\nchannel empty\n",
            "0\ninvalid synchronization handle\ninvalid synchronization handle\ntrue\n0\n0\n0\n",
        ),
    );
}

#[test]
fn worker_pairs_share_atomic_mutex_and_channel_handles() {
    assert_modes(
        r#"
        #stdlib::{sync, thread};

        fn handle(result: Result<i64, str>) -> i64 {
            result => {
                Result::Ok(value) => value,
                Result::Err(_) => -1i64,
            }
        }

        fn atomic_worker(resource: i64) -> i64 {
            $index: i64 = 0;
            * index < 400 {
                ? handle(sync::atomic_add(resource, 1)) < 0 { return -1; }
                index += 1;
            }
            index
        }

        fn mutex_worker(resource: i64) -> i64 {
            $index: i64 = 0;
            * index < 400 {
                ? handle(sync::mutex_add(resource, 1)) < 0 { return -1; }
                index += 1;
            }
            index
        }

        fn producer(argument: i64) -> i64 {
            $resource = argument / 2;
            $producer = argument % 2;
            $index: i64 = 0;
            * index < 100 {
                ? handle(sync::send(resource, index * 2 + producer)) < 0 { return -1; }
                index += 1;
            }
            index
        }

        $atomic = handle(sync::atomic(0));
        $atomic_workers = thread::parallel(atomic_worker, atomic, atomic);
        print(atomic_workers[0]);
        print(atomic_workers[1]);
        print(handle(sync::atomic_load(atomic)));
        print(handle(sync::close(atomic)));

        $mutex = handle(sync::mutex(0));
        $mutex_workers = thread::parallel(mutex_worker, mutex, mutex);
        print(mutex_workers[0]);
        print(mutex_workers[1]);
        print(handle(sync::mutex_get(mutex)));
        print(handle(sync::close(mutex)));

        $channel = handle(sync::channel(200));
        $first = channel * 2;
        $second = first + 1;
        $producers = thread::parallel(producer, first, second);
        print(producers[0]);
        print(producers[1]);
        $even: i64 = 0;
        $odd: i64 = 1;
        $in_order = true;
        $count: i64 = 0;
        * count < 200 {
            $value = handle(sync::try_receive(channel));
            ? value < 0 {
                in_order = false;
                break;
            }
            ? value % 2 == 0 {
                in_order = in_order && value == even;
                even += 2;
            } ! {
                in_order = in_order && value == odd;
                odd += 2;
            }
            count += 1;
        }
        print(in_order && even == 200 && odd == 201);
        print(handle(sync::try_receive(channel)) == -1);
        print(handle(sync::close(channel)));
        "#,
        "400\n400\n800\n0\n400\n400\n800\n0\n100\n100\ntrue\ntrue\n0\n",
    );
}

#[test]
fn closing_a_channel_can_race_with_a_receive() {
    assert_modes(
        r#"
        #stdlib::{sync, thread};

        fn value(result: Result<i64, str>) -> i64 {
            result => {
                Result::Ok(n) => n,
                Result::Err(_) => -1i64,
            }
        }

        fn worker(argument: i64) -> i64 {
            $handle = argument / 2;
            ? argument % 2 == 0 { return value(sync::close(handle)); }
            $received = sync::try_receive(handle);
            received => {
                Result::Ok(n) => n,
                Result::Err(error) => error == "invalid synchronization handle" ? { -1 } ! { -2 },
            }
        }

        $count: i64 = 0;
        * count < 32 {
            $queue = value(sync::channel(1));
            ? value(sync::send(queue, 7)) != 0 { break; }
            $input = queue * 2;
            $output = thread::parallel(worker, input, input + 1);
            ? output[0] != 0 || (output[1] != -1 && output[1] != 7) { break; }
            ? value(sync::send(queue, 9)) != -1 { break; }
            count += 1;
        }
        print(count);
        "#,
        "32\n",
    );
}

#[test]
fn worker_inputs_are_snapshots_and_unsafe_effects_are_rejected() {
    assert_modes(
        r#"#stdlib::thread;
        fn change(n: i64) -> i64 { &n += 1; n }
        print(thread::available() > 0);
        $n: i64 = 7;
        $v = thread::parallel(change, n, 10);
        print(n); print(v[0]); print(v[1]);"#,
        "true\n7\n8\n11\n",
    );
    for (program, message) in [
        (
            "fn worker(n:i64) { n } $n:i64 = 1; thread::parallel(worker, &n, 3);",
            "shared references cannot cross threads",
        ),
        (
            "fn output(n:i64) { print(n); n } fn worker(n:i64) { output(n) } thread::parallel(worker, 1, 2);",
            "console output",
        ),
        (
            "fn emit(xs: i64... => { i64(n) => { print(n); n } }) { xs[0] } fn worker(n:i64) { emit(n) } emit(3i64); thread::parallel(worker, 1, 2);",
            "console output",
        ),
        (
            "$x:i64 = 5; $closure = |n:i64| n + x; thread::parallel(closure, 1, 2);",
            "without captures",
        ),
        (
            "fn worker(n:i64) { n } fn nested(n:i64) { thread::parallel(worker, n, n)[0] } thread::parallel(nested, 1, 2);",
            "nested thread::parallel",
        ),
        (
            "fn worker(n:i32) { n } thread::parallel(worker, 1, 2);",
            "i32",
        ),
    ] {
        let result = vita::redesign::check(&format!("#stdlib::thread; {program}"));
        assert!(
            result.unwrap_err().to_string().contains(message),
            "{program}"
        );
    }
}

#[test]
fn workers_isolate_scalar_cells_and_temporary_formatted_text() {
    assert_modes(
        r#"
        #stdlib::{string, thread};

        fn worker(input: i64) -> i64 {
            $alias = input;
            &input += 2;
            $position: usize = input < 0 ? { 65 } ! { 66 };
            $expected = input < 0 ? { "A" } ! { "B" };
            $iteration: i64 = 0;
            * iteration < 600 {
                $letter = string::ascii_byte(position);
                $text = str::format("{letter}é\0:{alias}:{iteration}");
                $prefix = string::before(text, ":");
                $suffix = string::after(text, ":");
                $value = string::before(suffix, ":");
                $index = string::after(suffix, ":");
                $again = string::ascii_byte(position);
                ? letter != expected || again != expected ||
                    string::slice(prefix, 0, 1) != expected ||
                    string::slice(prefix, 1, 4) != "é\0" {
                    return -999;
                }
                i64::parse(value) => {
                    Result::Ok(parsed) => { ? parsed != alias { return -998; } },
                    Result::Err(_) => { return -997; },
                };
                i64::parse(index) => {
                    Result::Ok(parsed) => { ? parsed != iteration { return -996; } },
                    Result::Err(_) => { return -995; },
                };
                iteration += 1;
            }
            alias
        }

        $left: i64 = -13;
        $right: i64 = 14;
        $values = thread::parallel(worker, left, right);
        print(values[0]);
        print(values[1]);
        print(left);
        print(right);
        "#,
        "-11\n16\n-13\n14\n",
    );
}

#[test]
fn worker_faults_keep_source_locations_and_obey_interpreter_fuel() {
    let source =
        "#stdlib::thread;\nfn worker(n: i64) -> i64 { 20i64 / n }\nthread::parallel(worker, 0, 1);";
    let scratch = Scratch::new();
    std::fs::write(scratch.0.join("fault.vita"), source).unwrap();
    let run = |command: &str, args: &[&str]| {
        Command::new(command)
            .current_dir(&scratch.0)
            .args(args)
            .output()
            .unwrap()
    };
    let compiler = env!("CARGO_BIN_EXE_vitac");
    let interpreted = run(compiler, &["run", "fault.vita"]);
    assert!(!interpreted.status.success());
    assert!(
        String::from_utf8_lossy(&interpreted.stderr).contains("division by zero at fault.vita:2:")
    );
    for mode in ["-O0", "-O2"] {
        success(run(compiler, &["fault.vita", mode, "-o", "fault"]));
        let native = run("./fault", &[]);
        assert_eq!(native.status.code(), Some(70));
        assert_eq!(native.stderr, interpreted.stderr);
    }
    let endless = vita::redesign::check("#stdlib::thread; fn loop_worker(n:i64) -> i64 { * n > 0 { n += 1; } n } thread::parallel(loop_worker, 1, 2);").unwrap();
    assert!(matches!(
        vita::interpreter::run(&endless, 500),
        Err(vita::interpreter::RuntimeError::FuelExhausted(_))
    ));
}

#[test]
fn worker_groups_snapshot_slices_and_return_results_in_input_order() {
    assert_modes(
        r#"
        #stdlib::thread;
        fn change(n: i64) -> i64 { &n += 1; n }
        $jobs: i64[] = [0, 8, -2, 5, 3, 11, 4, 6, 9, 0];
        $out = thread::parallel(change, jobs[1..9]);
        $i: usize = 0;
        * i < out.len() { print(out[i]); i += 1; }
        print(jobs[1]);
        print(thread::parallel(change, jobs[3..3]).len());
        print(thread::parallel(change, [41])[0]);
        print(thread::parallel(change, 1, 2, 3)[2]);
    "#,
        "9\n-1\n6\n4\n12\n5\n7\n10\n8\n0\n42\n4\n",
    );
}

#[test]
fn direct_mapped_workers_apply_mapping_to_each_runtime_input() {
    assert_modes(
        r#"
        #stdlib::thread;
        fn work(items: i64... => {
            i64(n) => { ? n < 0 { return -99i64; } &n += 1; n },
        }) -> i64 {
            items[0] * 2
        }
        $source: i64[] = [0, 20, -1, 3];
        $results = thread::parallel(work, source[1..4]);
        print(results[0]);
        print(results[1]);
        print(results[2]);
        print(source[1]);
        print(thread::parallel(work, 10, 5)[1]);
        print(thread::parallel(work, source[1..1]).len());
        "#,
        "42\n-99\n8\n20\n12\n0\n",
    );
}

#[test]
fn direct_mapped_worker_effect_checks_follow_the_mapper_and_body() {
    for declaration in [
        "fn work(items:i64... => { i64(n) => { print(n); n } }) -> i64 { items[0] }",
        "fn work(items:i64... => { i64(n) => n }) -> i64 { print(items[0]); items[0] }",
    ] {
        let source = format!("#stdlib::thread; {declaration} thread::parallel(work, 1, 2);");
        let error = vita::redesign::check(&source).unwrap_err();
        assert!(error.message.contains("console output"), "{error}");
    }
}

#[test]
fn partial_group_launch_joins_without_invoking_callbacks() {
    let dir = Scratch::new();
    std::fs::write(dir.0.join("fail.vita"),
        "#stdlib::thread; fn fail(n:i64) -> i64 { 1i64 / (n - n) } thread::parallel(fail, [1, 2, 3]);").unwrap();
    success(
        Command::new(env!("CARGO_BIN_EXE_vitac"))
            .current_dir(&dir.0)
            .args(["emit-llvm", "fail.vita", "-o", "main.ll"])
            .output()
            .unwrap(),
    );
    std::fs::write(
        dir.0.join("fail-launch.ll"),
        r#"
@started = internal global i1 false
@msg = private constant [7 x i8] c"joined\0A"
declare i32 @__real_pthread_create(ptr, ptr, ptr, ptr)
declare i32 @__real_pthread_join(i64, ptr)
declare i64 @write(i32, ptr, i64)
define i32 @__wrap_pthread_create(ptr %tid, ptr %attr, ptr %fn, ptr %arg) {
  %second = load i1, ptr @started
  br i1 %second, label %deny, label %spawn
deny:
  ret i32 11
spawn:
  store i1 true, ptr @started
  %status = call i32 @__real_pthread_create(ptr %tid, ptr %attr, ptr %fn, ptr %arg)
  ret i32 %status
}
define i32 @__wrap_pthread_join(i64 %tid, ptr %value) {
  %status = call i32 @__real_pthread_join(i64 %tid, ptr %value)
  call i64 @write(i32 2, ptr @msg, i64 7)
  ret i32 %status
}
"#,
    )
    .unwrap();
    success(
        Command::new("clang")
            .current_dir(&dir.0)
            .args([
                "-O2",
                "main.ll",
                "fail-launch.ll",
                "-Wl,--wrap=pthread_create,--wrap=pthread_join",
                "-pthread",
                "-lm",
                "-o",
                "app",
            ])
            .output()
            .unwrap(),
    );
    let result = Command::new(dir.0.join("app")).output().unwrap();
    assert!(!result.status.success());
    assert_eq!(
        result.stderr,
        b"joined\nvita: could not start Vita worker\n"
    );
}

#[test]
fn typed_resources_share_the_runtime_handle_and_report_stale_aliases() {
    assert_modes(
        r#"
        #stdlib::sync;
        fn increment<T: sync::IntegerCell>(cell: T) { cell.add(1).unwrap(); }
        fn release<T: sync::Closeable>(resource: T) { resource.close().unwrap(); }
        $atomic: sync::Atomic = sync::Atomic::new(2).unwrap();
        $alias = atomic;
        increment(atomic);
        print(alias.load().unwrap());
        print(atomic.compare_exchange(3, 7).unwrap());
        $mutex = sync::Mutex::new(10).unwrap();
        increment(mutex);
        print(mutex.load().unwrap());
        $channel = sync::Channel::new(1).unwrap();
        channel.send(37).unwrap();
        print(channel.try_receive().unwrap());
        release(atomic); release(mutex); release(channel);
        alias.load() => { Result::Ok(_) => print("open"), Result::Err(reason) => print(reason) };
        "#,
        "3\ntrue\n11\n37\ninvalid synchronization handle\n",
    );
}
