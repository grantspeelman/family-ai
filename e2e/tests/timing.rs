//! The timing API's pure parts and the recorder between the registry and the
//! Fly mock, with a scripted server standing in for the mock. These need no
//! built services, Flutter or Chrome, so they run in every `cargo test`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use e2e::{
    BOOT_CEILING, Call, Recorder, TIMING_PREFIX, Timing, Timings, fly_call_name, fly_call_timings,
};

const MS: Duration = Duration::from_millis(1);

#[test]
fn a_timing_line_has_the_prefix_the_name_and_whole_milliseconds() {
    let timing = Timing::new("cold_boot.total", Duration::from_micros(812_900));

    assert_eq!(timing.line(), "e2e-timing: cold_boot.total 812 ms");
    assert_eq!(timing.to_string(), timing.line());
    assert!(timing.line().starts_with(TIMING_PREFIX));
}

#[test]
fn timings_print_one_line_per_metric_in_order() {
    let mut timings = Timings::new();
    timings.record("b", 2 * MS);
    timings.extend([Timing::new("a", MS)]);

    assert_eq!(timings.lines(), "e2e-timing: b 2 ms\ne2e-timing: a 1 ms\n");
    assert_eq!(timings.get("a"), Some(&Timing::new("a", MS)));
    assert_eq!(timings.get("c"), None);
    assert_eq!(timings.iter().count(), 2);
    let names: Vec<String> = timings.into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["b", "a"]);
}

#[test]
fn the_ceiling_is_five_seconds() {
    assert_eq!(BOOT_CEILING, Duration::from_secs(5));
}

#[test]
fn a_timing_at_the_ceiling_passes() {
    assert_eq!(
        Timing::new("x", BOOT_CEILING).check_ceiling(BOOT_CEILING),
        Ok(())
    );
}

#[test]
fn a_timing_above_the_ceiling_fails_naming_the_metric_its_value_and_the_ceiling() {
    let err = Timing::new("cold_boot.total", Duration::from_millis(6123))
        .check_ceiling(BOOT_CEILING)
        .unwrap_err();

    assert_eq!(
        err,
        "cold_boot.total took 6123 ms, above the ceiling of 5000 ms"
    );
}

#[test]
fn checking_several_metrics_reports_every_failure_and_any_missing_one() {
    let timings: Timings = [
        Timing::new("fast", MS),
        Timing::new("slow", Duration::from_secs(7)),
    ]
    .into_iter()
    .collect();

    assert_eq!(timings.check_ceiling(&["fast"], BOOT_CEILING), Ok(()));
    let err = timings
        .check_ceiling(&["fast", "slow", "absent"], BOOT_CEILING)
        .unwrap_err();
    assert_eq!(
        err,
        "slow took 7000 ms, above the ceiling of 5000 ms\nabsent was not recorded"
    );
}

fn call(method: &str, path: &str) -> Call {
    Call {
        method: method.to_owned(),
        path: path.to_owned(),
        status: 200,
        duration: 3 * MS,
    }
}

#[test]
fn fly_calls_are_named_by_method_and_path() {
    let cases = [
        ("POST", "/v1/apps", Some("create_app")),
        ("POST", "/v1/apps/", Some("create_app")),
        ("POST", "/v1/apps/acct-1/volumes", Some("create_volume")),
        (
            "POST",
            "/v1/apps/acct-1/machines?x=1",
            Some("create_machine"),
        ),
        ("GET", "/v1/apps/acct-1/machines", None),
        ("POST", "/v1/apps/acct-1/machines/m1/start", None),
        ("POST", "/healthz", None),
    ];
    for (method, path, name) in cases {
        assert_eq!(fly_call_name(&call(method, path)), name, "{method} {path}");
    }
}

#[test]
fn fly_call_timings_are_prefixed_and_skip_other_calls() {
    let calls = [
        call("POST", "/v1/apps"),
        call("GET", "/elsewhere"),
        call("POST", "/v1/apps/a/machines"),
    ];

    assert_eq!(
        fly_call_timings("cold_boot.fly", &calls),
        [
            Timing::new("cold_boot.fly.create_app", 3 * MS),
            Timing::new("cold_boot.fly.create_machine", 3 * MS),
        ]
    );
}

/// A scripted server: for each request it reads on a connection, it sends
/// the next response from `responses`, after `delay`, and it records each
/// raw request it read. Closes the connection after the last response.
fn scripted_server(
    responses: Vec<&'static [u8]>,
    delay: Duration,
) -> (SocketAddr, JoinHandle<Vec<Vec<u8>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("binding");
    let addr = listener.local_addr().expect("address");
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accepting");
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let mut writer = stream;
        let mut requests = Vec::new();
        for response in responses {
            let mut request = Vec::new();
            let mut length = 0;
            loop {
                let start = request.len();
                reader.read_until(b'\n', &mut request).expect("reading");
                let line = String::from_utf8_lossy(&request[start..]).to_ascii_lowercase();
                if let Some(value) = line.strip_prefix("content-length:") {
                    length = value.trim().parse().expect("length");
                }
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).expect("reading the body");
            request.extend(body);
            requests.push(request);
            thread::sleep(delay);
            writer.write_all(response).expect("writing");
        }
        requests
    });
    (addr, handle)
}

fn read_all(stream: &mut TcpStream) -> Vec<u8> {
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).expect("reading");
    buf
}

const CREATE_APP: &[u8] =
    b"POST /v1/apps HTTP/1.1\r\nhost: x\r\ncontent-length: 13\r\n\r\n{\"name\":\"a\"}\n";
const CREATED: &[u8] = b"HTTP/1.1 201 Created\r\ncontent-length: 2\r\n\r\n{}";
const CREATE_MACHINE: &[u8] = b"POST /v1/apps/a/machines HTTP/1.1\r\nhost: x\r\n\r\n";
const CHUNKED: &[u8] = b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n\
    4;ext=1\r\n{\"id\r\n5\r\n\":\"m\"\r\n1\r\n}\r\n0\r\nx-trailer: t\r\n\r\n";
const UNTIL_CLOSE: &[u8] = b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\nthe rest";

#[test]
fn the_recorder_relays_calls_unchanged_and_times_each() {
    let delay = Duration::from_millis(60);
    let (upstream, server) = scripted_server(vec![CREATED, CHUNKED, UNTIL_CLOSE], delay);
    let recorder = Recorder::start(upstream).expect("starting the recorder");
    let addr = recorder
        .url()
        .strip_prefix("http://")
        .expect("an http URL")
        .parse::<SocketAddr>()
        .expect("an address");

    let mut client = TcpStream::connect(addr).expect("connecting");
    // Three calls on one connection, one at a time; the last response ends
    // at the close.
    for (request, response) in [
        (CREATE_APP, CREATED),
        (CREATE_MACHINE, CHUNKED),
        (
            b"GET /other HTTP/1.1\r\nhost: x\r\n\r\n".as_slice(),
            UNTIL_CLOSE,
        ),
    ] {
        client.write_all(request).expect("writing");
        if response != UNTIL_CLOSE {
            let mut got = vec![0; response.len()];
            client.read_exact(&mut got).expect("reading the response");
            assert_eq!(got, response);
        }
    }
    assert_eq!(read_all(&mut client), UNTIL_CLOSE);

    let requests = server.join().expect("the server");
    assert_eq!(requests[0], CREATE_APP);
    assert_eq!(requests[1], CREATE_MACHINE);

    let calls = recorder.calls();
    let seen: Vec<(&str, &str, u16)> = calls
        .iter()
        .map(|c| (c.method.as_str(), c.path.as_str(), c.status))
        .collect();
    assert_eq!(
        seen,
        [
            ("POST", "/v1/apps", 201),
            ("POST", "/v1/apps/a/machines", 200),
            ("GET", "/other", 200),
        ]
    );
    for call in &calls {
        assert!(call.duration >= delay, "{call:?}");
        assert!(call.duration < Duration::from_secs(5), "{call:?}");
    }
}

#[test]
fn the_recorder_passes_on_an_interim_response_and_a_no_content_one() {
    const INTERIM: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 204 No Content\r\n\r\n";
    const HEAD: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-length: 99\r\n\r\n";
    let (upstream, server) = scripted_server(vec![INTERIM, HEAD], Duration::ZERO);
    let recorder = Recorder::start(upstream).expect("starting the recorder");
    let addr: SocketAddr = recorder.url()["http://".len()..].parse().expect("address");

    let mut client = TcpStream::connect(addr).expect("connecting");
    client
        .write_all(b"DELETE /x HTTP/1.1\r\nhost: x\r\n\r\n")
        .expect("writing");
    let mut got = vec![0; INTERIM.len()];
    client.read_exact(&mut got).expect("reading");
    assert_eq!(got, INTERIM);
    client
        .write_all(b"HEAD /y HTTP/1.1\r\nhost: x\r\n\r\n")
        .expect("writing");
    let mut got = vec![0; HEAD.len()];
    client.read_exact(&mut got).expect("reading");
    assert_eq!(got, HEAD);
    drop(client);
    server.join().expect("the server");

    // The relay records a call once its response is through; give the
    // relay thread a moment after the last byte.
    let mut calls = recorder.calls();
    for _ in 0..100 {
        if calls.len() == 2 {
            break;
        }
        thread::sleep(10 * MS);
        calls = recorder.calls();
    }
    let seen: Vec<(&str, u16)> = calls.iter().map(|c| (c.path.as_str(), c.status)).collect();
    assert_eq!(seen, [("/x", 204), ("/y", 200)]);
}

#[test]
fn the_recorder_records_nothing_when_the_server_is_gone() {
    let gone = {
        let listener = TcpListener::bind("127.0.0.1:0").expect("binding");
        listener.local_addr().expect("address")
    };
    let recorder = Recorder::start(gone).expect("starting the recorder");
    let addr: SocketAddr = recorder.url()["http://".len()..].parse().expect("address");

    let mut client = TcpStream::connect(addr).expect("connecting");
    client
        .write_all(b"POST /v1/apps HTTP/1.1\r\nhost: x\r\n\r\n")
        .expect("writing");

    assert_eq!(read_all(&mut client), b"");
    assert_eq!(recorder.calls(), []);
}

#[test]
fn a_dropped_recorder_stops_accepting() {
    let gone = {
        let listener = TcpListener::bind("127.0.0.1:0").expect("binding");
        listener.local_addr().expect("address")
    };
    let recorder = Recorder::start(gone).expect("starting the recorder");
    let addr: SocketAddr = recorder.url()["http://".len()..].parse().expect("address");
    drop(recorder);

    assert!(TcpStream::connect(addr).is_err());
}

/// Sends `request` through a recorder to a server that answers it with
/// `response` and then closes. Returns what the client got, up to the close,
/// and the calls the recorder recorded once the relay ended.
fn relay_one(request: &[u8], response: &'static [u8]) -> (Vec<u8>, Vec<Call>) {
    let (upstream, server) = scripted_server(vec![response], Duration::ZERO);
    let recorder = Recorder::start(upstream).expect("starting the recorder");
    let addr: SocketAddr = recorder.url()["http://".len()..].parse().expect("address");
    let mut client = TcpStream::connect(addr).expect("connecting");
    client.write_all(request).expect("writing");
    // No more calls: the relay ends once this one is through, or fails.
    client
        .shutdown(Shutdown::Write)
        .expect("closing the request side");
    let got = read_all(&mut client);
    server.join().expect("the server");
    (got, recorder.calls())
}

const GET_X: &[u8] = b"GET /x HTTP/1.1\r\nhost: x\r\n\r\n";

#[test]
fn the_recorder_records_nothing_when_the_server_closes_without_a_response() {
    let (got, calls) = relay_one(GET_X, b"");
    assert_eq!(got, b"");
    assert_eq!(calls, []);
}

#[test]
fn the_recorder_records_nothing_when_the_server_closes_inside_a_head() {
    let (got, calls) = relay_one(GET_X, b"HTTP/1.1 200 OK\r\ncontent-");
    assert_eq!(got, b"");
    assert_eq!(calls, []);
}

#[test]
fn the_recorder_records_nothing_when_a_body_is_cut_short() {
    const SHORT: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\nabc";
    let (got, calls) = relay_one(GET_X, SHORT);
    assert_eq!(got, SHORT, "the bytes that came are passed on");
    assert_eq!(calls, []);
}

#[test]
fn the_recorder_records_nothing_when_a_chunked_body_has_no_end() {
    const UNENDED: &[u8] = b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n0\r\n";
    let (got, calls) = relay_one(GET_X, UNENDED);
    assert_eq!(got, UNENDED);
    assert_eq!(calls, []);
}

#[test]
fn the_recorder_records_nothing_after_a_bad_chunk_size() {
    const BAD: &[u8] = b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\nzz\r\n";
    let (got, calls) = relay_one(GET_X, BAD);
    assert_eq!(got, BAD);
    assert_eq!(calls, []);
}

#[test]
fn the_recorder_relays_a_chunked_request_body() {
    const CHUNKED_REQUEST: &[u8] = b"POST /v1/apps HTTP/1.1\r\nhost: x\r\n\
        transfer-encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n";
    // Reads the whole request, up to the chunked body's end, before it
    // answers, so it never closes with request bytes unread.
    let listener = TcpListener::bind("127.0.0.1:0").expect("binding");
    let upstream = listener.local_addr().expect("address");
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accepting");
        let mut request = Vec::new();
        let mut chunk = [0; 256];
        while !request.ends_with(b"0\r\n\r\n") {
            let n = stream.read(&mut chunk).expect("reading");
            assert!(n > 0, "the request ended early");
            request.extend_from_slice(&chunk[..n]);
        }
        stream.write_all(CREATED).expect("writing");
        request
    });
    let recorder = Recorder::start(upstream).expect("starting the recorder");
    let addr: SocketAddr = recorder.url()["http://".len()..].parse().expect("address");

    let mut client = TcpStream::connect(addr).expect("connecting");
    client.write_all(CHUNKED_REQUEST).expect("writing");
    client
        .shutdown(Shutdown::Write)
        .expect("closing the request side");

    assert_eq!(read_all(&mut client), CREATED);
    assert_eq!(server.join().expect("the server"), CHUNKED_REQUEST);
    let seen: Vec<(String, String, u16)> = recorder
        .calls()
        .into_iter()
        .map(|c| (c.method, c.path, c.status))
        .collect();
    assert_eq!(seen, [("POST".to_owned(), "/v1/apps".to_owned(), 201)]);
}
