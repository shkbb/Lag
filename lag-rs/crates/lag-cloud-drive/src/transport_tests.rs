//! The real transport against a scripted server on this PC (127.0.0.1): WinHTTP and libcurl must answer the
//! providers in exactly the same way.
use crate::http::{Body, HttpClient, Method, Request, Response};
use crate::NativeHttp;
use std::io::{self, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Duration;

struct Server {
    url: String,
    seen: mpsc::Receiver<(String, Vec<u8>)>,
}

/// Answers one connection after another with `answers`; each request is handed over as (head, body).
fn serve(answers: Vec<Vec<u8>>) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, seen) = mpsc::channel();
    std::thread::spawn(move || {
        for answer in answers {
            let Ok((mut stream, _)) = listener.accept() else { return };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
            let mut data = Vec::new();
            let mut byte = [0u8; 1];
            while !data.ends_with(b"\r\n\r\n") {
                if stream.read_exact(&mut byte).is_err() {
                    break;
                }
                data.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&data).into_owned();
            let len = head
                .lines()
                .filter_map(|l| l.split_once(':'))
                .find(|(n, _)| n.eq_ignore_ascii_case("content-length"))
                .map_or(0, |(_, v)| v.trim().parse().unwrap());
            let mut body = vec![0u8; len];
            let whole = stream.read_exact(&mut body).is_ok();
            let _ = tx.send((head, if whole { body } else { b"cut off".to_vec() }));
            let _ = stream.write_all(&answer);
        }
    });
    Server { url, seen }
}

fn answer(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let mut a = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n", body.len())
        .into_bytes();
    a.extend_from_slice(body);
    a
}

fn send(request: Request) -> io::Result<(Response, Vec<u8>)> {
    let mut sink = Vec::new();
    let response = NativeHttp::new().unwrap().send(request, &mut sink)?;
    Ok((response, sink))
}

impl Server {
    fn next(&self) -> (String, Vec<u8>) {
        self.seen.recv_timeout(Duration::from_secs(10)).unwrap()
    }
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().filter_map(|l| l.split_once(':')).find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())
}

#[test]
fn a_good_answer_goes_to_the_sink_and_an_error_does_not() {
    let big = vec![7u8; 700_000];
    let s = serve(vec![answer("200 OK", "X-Thing: A b\r\n", &big), answer("404 Not Found", "", b"{\"error\":1}")]);
    let (r, body) = send(Request::new(Method::Get, format!("{}/a%20b?q=1&r=%D1%97", s.url)).bearer("t0k")).unwrap();
    assert_eq!((r.status, r.header("x-thing"), r.error_body.len()), (200, Some("A b"), 0));
    assert!(body == big);
    let (head, sent) = s.next();
    assert!(head.starts_with("GET /a%20b?q=1&r=%D1%97 HTTP/1.1\r\n"), "{head}");
    assert_eq!((header(&head, "authorization"), sent.len()), (Some("Bearer t0k"), 0));
    let (r, body) = send(Request::new(Method::Get, &s.url)).unwrap();
    assert_eq!((r.status, r.error_body.as_slice(), body.len()), (404, b"{\"error\":1}".as_slice(), 0));
}

#[test]
fn bodies_and_methods_arrive_as_they_are() {
    let s = serve(vec![answer("200 OK", "", b"ok"); 7]);
    send(Request::new(Method::Post, &s.url).form(&[("a", "b c")])).unwrap();
    let (head, body) = s.next();
    assert!(head.starts_with("POST / "), "{head}");
    assert_eq!(
        (header(&head, "content-type"), body.as_slice()),
        (Some("application/x-www-form-urlencoded"), b"a=b+c".as_slice())
    );
    assert_eq!(header(&head, "expect"), None);

    send(Request::new(Method::Patch, &s.url).json(&serde_json::json!({ "n": "ї" }))).unwrap();
    let (head, body) = s.next();
    assert!(head.starts_with("PATCH / "), "{head}");
    assert_eq!(body, "{\"n\":\"ї\"}".as_bytes());

    for (method, name) in [(Method::Delete, "DELETE"), (Method::Mkcol, "MKCOL")] {
        send(Request::new(method, &s.url)).unwrap();
        assert!(s.next().0.starts_with(&format!("{name} / ")));
    }
    send(Request::new(Method::Propfind, &s.url).bytes("application/xml", b"<x/>".to_vec())).unwrap();
    let (head, body) = s.next();
    assert!(head.starts_with("PROPFIND / ") && body == b"<x/>", "{head}");

    // how an unfinished upload is asked about: an empty PUT says that it is empty
    send(Request::new(Method::Put, &s.url).header("Content-Range", "bytes */9")).unwrap();
    let (head, _) = s.next();
    assert!(head.starts_with("PUT / "), "{head}");
    assert_eq!((header(&head, "content-length"), header(&head, "content-range")), (Some("0"), Some("bytes */9")));

    let video: Vec<u8> = (0..600_000u32).map(|i| i as u8).collect();
    let mut reader = video.as_slice();
    send(Request::new(Method::Post, &s.url).header("Content-Type", "video/mp4").stream(&mut reader, 500_000)).unwrap();
    let (head, body) = s.next();
    assert!(head.starts_with("POST / "), "{head}");
    assert_eq!(header(&head, "content-length"), Some("500000"));
    assert!(body == video[..500_000] && reader.len() == 100_000, "exactly the chunk is read");
}

#[test]
fn redirects_are_followed_only_when_asked() {
    let target = serve(vec![answer("200 OK", "X-Last: 1\r\n", b"video")]);
    let s = serve(vec![
        answer("302 Found", &format!("Location: {}/file\r\nX-First: 1\r\n", target.url), b"moved"),
        answer("308 Resume Incomplete", "Range: bytes=0-4\r\n", b""),
    ]);
    let (r, body) = send(Request::new(Method::Get, &s.url)).unwrap();
    assert_eq!((r.status, body.as_slice()), (200, b"video".as_slice()));
    assert_eq!((r.header("x-last"), r.header("x-first")), (Some("1"), None));
    let mut chunk = b"hello".as_slice();
    let (r, _) = send(Request::new(Method::Put, &s.url).stream(&mut chunk, 5).no_redirects()).unwrap();
    assert_eq!((r.status, r.header("range")), (308, Some("bytes=0-4")));
}

#[test]
fn failures_are_errors() {
    // the clip ends before the promised length
    let s = serve(vec![answer("200 OK", "", b"")]);
    let mut short = b"abc".as_slice();
    let mut r = Request::new(Method::Put, &s.url);
    r.body = Body::Stream { reader: &mut short, len: 10 };
    assert_eq!(send(r).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    // the disk is full
    struct Full;
    impl Write for Full {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::StorageFull.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let s = serve(vec![answer("200 OK", "", b"video")]);
    let e = NativeHttp::new().unwrap().send(Request::new(Method::Get, &s.url), &mut Full).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::StorageFull);
    // the connection breaks in the middle of the file
    let s = serve(vec![b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nhalf".to_vec()]);
    assert!(send(Request::new(Method::Get, &s.url)).is_err());
    let s = serve(vec![b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n64\r\nhalf".to_vec()]);
    assert!(send(Request::new(Method::Get, &s.url)).is_err());
    // the user cancelled the download
    struct Cancelled;
    impl Write for Cancelled {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::Interrupted.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let s = serve(vec![answer("200 OK", "", b"video")]);
    let e = NativeHttp::new().unwrap().send(Request::new(Method::Get, &s.url), &mut Cancelled).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::Interrupted);
    // nobody listens
    let gone = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    assert!(send(Request::new(Method::Get, format!("http://{gone}/"))).is_err());
}
