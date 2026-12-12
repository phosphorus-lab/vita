use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::process::{Command, Output};

#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;
use redesign_support::Scratch;

fn assert_success(output: Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn hosted_services_agree_in_all_modes() {
    let work = Scratch::new();
    let program = work.0.join("check.vita");
    fs::write(
        &program,
        r#"
        #stdlib::{env, time, random, net, process, bytes};
        fn text(value: Result<str, str>) -> str {
            value => { Result::Ok(data) => data, Result::Err(message) => { process::error(message); process::exit(1); "" } }
        }
        fn number(value: Result<i64, str>) -> i64 {
            value => { Result::Ok(data) => data, Result::Err(message) => { process::error(message); process::exit(2); 0 } }
        }
        fn require(ok: bool) { ? !ok { process::exit(3); } }

        require(!env::has("VITA_SERVICE_TEST"));
        env::get("VITA_SERVICE_TEST") => { Result::Ok(_) => process::exit(4), Result::Err(_) => {} };
        require(env::set("VITA_SERVICE_TEST", ""));
        require(env::has("VITA_SERVICE_TEST"));
        require(text(env::get("VITA_SERVICE_TEST")) == "");
        require(env::set("VITA_SERVICE_TEST", "value"));
        require(text(env::get("VITA_SERVICE_TEST")) == "value");
        require(env::unset("VITA_SERVICE_TEST"));
        require(!env::has("VITA_SERVICE_TEST"));
        require(!env::set("INVALID=KEY", "value"));
        require(!env::has(""));
        require(!env::unset("a\0b"));
        require(!env::set("VITA_SERVICE_TEST", "value\0suffix"));
        require(env::set("VITA_SERVICE_TEST", "é世🦀"));
        require(text(env::get("VITA_SERVICE_TEST")) == "é世🦀");
        env::get("a=b") => {
            Result::Ok(_) => process::exit(9),
            Result::Err(reason) => require(reason == "invalid environment variable name"),
        };
        require(env::has("VITA_SERVICE_INVALID_UTF8"));
        env::get("VITA_SERVICE_INVALID_UTF8") => {
            Result::Ok(_) => process::exit(10),
            Result::Err(reason) => require(reason == "environment value is not valid UTF-8"),
        };

        require(time::now_ns() > 0);
        $duration: time::Duration = time::Duration::from_milliseconds(1);
        require(duration.as_nanoseconds() == 1000000);
        require(duration.sleep());
        require(text(time::utc(0)) == "1970-01-01T00:00:00Z");
        require(text(time::utc(-1)) == "1969-12-31T23:59:59Z");
        $start = time::monotonic_ns();
        require(time::sleep_ns(time::milliseconds(1)));
        require(time::monotonic_ns() - start >= time::milliseconds(1));
        require(!time::sleep_ns(-1));

        $generator: random::Generator = random::Generator::new(1);
        $copy = generator;
        require(generator.next() == 48271);
        require(generator.next() == 182605794);
        require(copy.next() == 48271);
        require(random::next(1) == 48271);
        require(random::next(random::next(1)) == 182605794);
        require(text(random::secure_hex(16)).byte_len() == 32);
        require(text(random::secure_hex(65536)).byte_len() == 131072);
        require(text(random::secure_hex(0)) == "");
        random::secure_hex(1048577) => {
            Result::Ok(_) => process::exit(11),
            Result::Err(reason) => require(reason == "random byte count is out of range"),
        };
        random::secure(65536) => {
            Result::Ok(data) => require(bytes::len(data) == 65536),
            Result::Err(_) => process::exit(5),
        };

        fn socket_port<T: net::Socket>(socket: T) -> i64 {
            number(socket.local_port())
        }

        fn receive_one(server: net::TcpStream) {
            require(number(server.poll(1, 1000)) % 2 == 1);
            server.try_recv(1) => {
                Result::Ok(attempt) => net::tcp_ready(attempt) => {
                    Result::Ok(data) => require(data.to_hex() == "78"),
                    Result::Err(_) => process::exit(42),
                },
                Result::Err(_) => process::exit(43),
            };
            require(server.close());
        }

        fn send_one(listener: net::TcpListener, client: net::TcpStream) {
            $data = bytes::Buffer::from_utf8("x");
            client.try_send(data) => {
                Result::Ok(attempt) => require(number(net::tcp_ready(attempt)) == 1),
                Result::Err(_) => process::exit(44),
            };
            require(number(listener.poll(1, 1000)) % 2 == 1);
            listener.try_accept() => {
                Result::Ok(attempt) => net::tcp_ready(attempt) => {
                    Result::Ok(server) => { receive_one(server); },
                    Result::Err(_) => process::exit(45),
                },
                Result::Err(_) => process::exit(46),
            };
            require(client.close());
        }

        net::TcpListener::bind("127.0.0.1", 0) => {
            Result::Ok(listener) => {
                require(socket_port(listener) > 0);
                require(number(listener.poll(1, 0)) == 0);
                listener.try_accept() => {
                    Result::Ok(attempt) => require(net::tcp_would_block(attempt)),
                    Result::Err(_) => process::exit(40),
                };
                net::TcpStream::connect("127.0.0.1", socket_port(listener)) => {
                    Result::Ok(client) => { send_one(listener, client); },
                    Result::Err(_) => process::exit(47),
                };
                require(listener.close());
            },
            Result::Err(_) => process::exit(41),
        };
        require(text(net::resolve("127.0.0.1")) == "127.0.0.1");
        $localhost = text(net::resolve("localhost"));
        require(localhost == "127.0.0.1" || localhost == "::1");
        $listener = number(net::tcp_listen("127.0.0.1", 0));
        require(number(net::poll(listener, 1, 0)) == 0);
        $poll_start = time::monotonic_ns();
        require(number(net::poll(listener, 1, 5)) == 0);
        require(time::monotonic_ns() - poll_start >= time::milliseconds(5));
        net::tcp_try_accept(listener) => {
            Result::Ok(attempt) => require(net::tcp_would_block(attempt)),
            Result::Err(_) => process::exit(25),
        };
        $client = number(net::tcp_connect("127.0.0.1", number(net::local_port(listener))));
        require(number(net::poll(listener, 1, 1000)) % 2 == 1);
        $server = number(net::tcp_accept(listener));
        require(number(net::poll(client, 5, 0)) == 4);
        require(number(net::poll(server, 1, 0)) == 0);
        net::tcp_try_recv_hex(server, 4) => {
            Result::Ok(attempt) => require(net::tcp_would_block(attempt)),
            Result::Err(_) => process::exit(26),
        };
        net::tcp_try_send_hex(client, "ab") => {
            Result::Ok(attempt) => require(number(net::tcp_ready(attempt)) == 1),
            Result::Err(_) => process::exit(27),
        };
        require(number(net::poll(server, 1, 1000)) % 2 == 1);
        net::tcp_try_recv_hex(server, 4) => {
            Result::Ok(attempt) => require(text(net::tcp_ready(attempt)) == "ab"),
            Result::Err(_) => process::exit(28),
        };
        net::tcp_try_send_hex(client, "") => {
            Result::Ok(attempt) => require(number(net::tcp_ready(attempt)) == 0),
            Result::Err(_) => process::exit(29),
        };
        net::tcp_try_recv_hex(server, 4) => {
            Result::Ok(attempt) => require(net::tcp_would_block(attempt)),
            Result::Err(_) => process::exit(30),
        };

        net::poll(client, 8, 0) => {
            Result::Ok(_) => process::exit(14),
            Result::Err(reason) => require(reason == "socket poll interest must be 1, 4, or 5"),
        };
        net::poll(client, 1, -1) => {
            Result::Ok(_) => process::exit(15),
            Result::Err(reason) => require(reason == "invalid socket poll timeout"),
        };
        net::poll(client, 1, 2147483648) => {
            Result::Ok(_) => process::exit(16),
            Result::Err(reason) => require(reason == "invalid socket poll timeout"),
        };
        net::poll(0, 1, 0) => {
            Result::Ok(_) => process::exit(17),
            Result::Err(reason) => require(reason == "invalid socket handle"),
        };
        net::tcp_send_hex(0, "zzz") => {
            Result::Ok(_) => process::exit(12),
            Result::Err(reason) => require(reason == "invalid TCP stream handle"),
        };
        net::tcp_send_hex(client, "zz") => {
            Result::Ok(_) => process::exit(13),
            Result::Err(reason) => require(reason == "invalid or oversized hex payload"),
        };
        require(number(net::tcp_send_hex(client, "00FFaBcD")) == 4);
        net::poll_many([listener, server], [1i64, 1i64], 1000) => {
            Result::Ok(ready) => require(ready[0] == 1 && ready[1] % 2 == 1),
            Result::Err(_) => process::exit(19),
        };
        net::poll_many([client, server], [4i64, 1i64], 0) => {
            Result::Ok(ready) => require(ready[0] == 0 && ready[1] / 4 % 2 == 1),
            Result::Err(_) => process::exit(20),
        };
        net::poll_many([listener, -1i64], [1i64, 1i64], 1000) => {
            Result::Ok(ready) => require(ready[0] == 1 && ready[1] == 32),
            Result::Err(_) => process::exit(21),
        };
        net::poll_many([listener], [1i64], 0) => {
            Result::Ok(ready) => require(ready[0] == -1 && ready[1] == 0),
            Result::Err(_) => process::exit(22),
        };
        net::poll_ready([client, listener, server, -1i64], [4i64, 1i64, 1i64, 1i64], 0) => {
            Result::Ok(ready) => {
                require(ready.len() == 6);
                require(ready[0] == 0 && ready[1] / 4 % 2 == 1);
                require(ready[2] == 2 && ready[3] % 2 == 1);
                require(ready[4] == 3 && ready[5] == 32);
            },
            Result::Err(_) => process::exit(33),
        };
        $one_writable = str::format("{client}\04\0");
        net::poll_ready_set(one_writable, 1, 0) => {
            Result::Ok(ready) => require(ready.len() == 2 && ready[0] == 0 && ready[1] / 4 % 2 == 1),
            Result::Err(_) => process::exit(36),
        };
        net::poll_ready([listener], [1i64], 0) => {
            Result::Ok(ready) => require(ready.len() == 0),
            Result::Err(_) => process::exit(34),
        };
        net::poll_ready([client], [4i64, 1i64], 0) => {
            Result::Ok(_) => process::exit(35),
            Result::Err(reason) => require(reason == "invalid socket poll count"),
        };
        net::poll_set(str::format("{client}\04\0"), 1, 0) => {
            Result::Ok(ready) => require(ready[0] == 0 && ready[1] / 4 % 2 == 1),
            Result::Err(_) => process::exit(23),
        };
        net::poll_set(str::format("{client}\04\0extra"), 1, 0) => {
            Result::Ok(_) => process::exit(24),
            Result::Err(reason) => require(reason == "invalid socket poll arguments"),
        };
        require(number(net::poll(server, 1, 1000)) % 2 == 1);
        $received = text(net::tcp_recv_hex(server, 4));
        * received.byte_len() < 8 {
            $remaining = 8usize - received.byte_len();
            $part = text(net::tcp_recv_hex(server, remaining / 2));
            require(part.byte_len() > 0);
            received = str::format("{received}{part}");
        }
        require(received == "00ffabcd");
        require(net::close(client));
        net::poll(client, 1, 0) => {
            Result::Ok(_) => process::exit(18),
            Result::Err(reason) => require(reason == "invalid socket handle"),
        };
        $eof_events = number(net::poll(server, 1, 1000));
        require(eof_events % 2 == 1 || eof_events / 16 % 2 == 1);
        require(!net::close(client));
        require(!net::close(1));
        net::tcp_accept(server) => { Result::Ok(_) => process::exit(6), Result::Err(_) => {} };
        net::tcp_try_recv_hex(server, 4) => {
            Result::Ok(attempt) => require(text(net::tcp_ready(attempt)) == ""),
            Result::Err(_) => process::exit(31),
        };
        net::tcp_try_send_hex(client, "00") => {
            Result::Ok(_) => process::exit(32),
            Result::Err(reason) => require(reason == "invalid TCP stream handle"),
        };
        require(text(net::tcp_recv_hex(server, 4)) == "");
        require(net::close(server));
        $second_client = number(net::tcp_connect("127.0.0.1", number(net::local_port(listener))));
        require(number(net::poll(listener, 1, 1000)) % 2 == 1);
        net::tcp_try_accept(listener) => {
            Result::Ok(attempt) => require(net::close(number(net::tcp_ready(attempt)))),
            Result::Err(_) => process::exit(33),
        };
        require(net::close(second_client));
        require(net::close(listener));

        $udp = number(net::udp_bind("127.0.0.1", 0));
        $sender = number(net::udp_bind("127.0.0.1", 0));
        $port = number(net::local_port(udp));
        require(number(net::poll(udp, 1, 0)) == 0);
        require(number(net::udp_send_hex(sender, "127.0.0.1", port, "0011ff")) == 3);
        require(number(net::poll(udp, 1, 1000)) % 2 == 1);
        net::udp_recv(udp, 10) => {
            Result::Ok(data) => require(bytes::to_hex(data) == "0011ff"),
            Result::Err(_) => process::exit(7),
        };
        require(number(net::udp_send(sender, "127.0.0.1", port, bytes::from_utf8("hello"))) == 5);
        net::udp_recv_hex(udp, 2) => { Result::Ok(_) => process::exit(8), Result::Err(_) => {} };
        require(number(net::udp_send_hex(sender, "127.0.0.1", port, "")) == 0);
        require(text(net::udp_recv_hex(udp, 1)) == "");

        // A 48 KiB datagram exercises both hex directions under the default fuel.
        $large_payload = "00ff80";
        $doublings: i32 = 0;
        * doublings < 14 {
            large_payload = str::format("{large_payload}{large_payload}");
            doublings += 1;
        }
        require(number(net::udp_send_hex(sender, "127.0.0.1", port, large_payload)) == 49152);
        require(text(net::udp_recv_hex(udp, 49152)) == large_payload);
        require(net::close(sender));
        require(net::close(udp));
        "#,
    )
    .unwrap();
    let vitac = env!("CARGO_BIN_EXE_vitac");
    let invalid_utf8 = OsString::from_vec(vec![0xff]);
    for optimization in ["-O0", "-O2"] {
        let binary = work.0.join("program");
        assert_success(
            Command::new(vitac)
                .arg(optimization)
                .arg(&program)
                .arg("-o")
                .arg(&binary)
                .output()
                .unwrap(),
        );
        assert_success(
            Command::new(binary)
                .env_remove("VITA_SERVICE_TEST")
                .env("VITA_SERVICE_INVALID_UTF8", &invalid_utf8)
                .output()
                .unwrap(),
        );
    }
    let split_binary = work.0.join("split-program");
    assert_success(
        Command::new(vitac)
            .arg("-O2")
            .arg(&program)
            .arg("--incremental")
            .arg(work.0.join("cache"))
            .arg("-o")
            .arg(&split_binary)
            .output()
            .unwrap(),
    );
    assert_success(
        Command::new(split_binary)
            .env_remove("VITA_SERVICE_TEST")
            .env("VITA_SERVICE_INVALID_UTF8", &invalid_utf8)
            .output()
            .unwrap(),
    );
    assert_success(
        Command::new(vitac)
            .arg("run")
            .arg(&program)
            .env_remove("VITA_SERVICE_TEST")
            .env("VITA_SERVICE_INVALID_UTF8", &invalid_utf8)
            .output()
            .unwrap(),
    );
}
