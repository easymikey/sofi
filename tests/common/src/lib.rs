//! Integration fixtures for Sofi and its CLI.
pub mod fixture;

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};

/// Starts a loopback server that replies to its first request with `answer` and yields the request head.
///
/// # Errors
///
/// Returns an error if the listener cannot bind or its port cannot be determined.
///
/// # Panics
///
/// Panics if the server thread cannot be spawned.
///
/// # Examples
///
/// `let (port, head) = serve_once(response)?;` lets a test inspect the request via `head.recv()?`.
pub fn serve_once(answer: String) -> io::Result<(u16, mpsc::Receiver<String>)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let (head_tx, head_rx) = mpsc::channel();
    std::thread::spawn(move || drop(capture_request_and_reply(&listener, &answer, &head_tx)));
    Ok((port, head_rx))
}

fn capture_request_and_reply(
    listener: &TcpListener,
    response: &str,
    head_tx: &mpsc::Sender<String>,
) -> io::Result<()> {
    let (mut stream, _) = listener.accept()?;
    let request_head = BufReader::new(stream.try_clone()?)
        .lines()
        .map_while(Result::ok)
        .take_while(|line| !line.is_empty())
        .collect::<Vec<_>>();
    drop(head_tx.send(request_head.join("\n").to_lowercase()));
    stream.write_all(response.as_bytes())
}

/// Serves registry requests on loopback until exit and returns the base URL.
///
/// # Errors
///
/// Returns an error if the listener cannot bind or its local address cannot be determined.
///
/// # Panics
///
/// Panics if the server thread cannot be spawned.
///
/// # Examples
///
/// `serve_registry(|_, _, _| ("404 Not Found", vec![]))?` simulates a missing package.
pub fn serve_registry(
    answer: impl Fn(&str, &str, Option<&str>) -> (&'static str, Vec<u8>) + Send + 'static,
) -> io::Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}", listener.local_addr()?);
    let base_url = url.clone();
    // A client that hangs up early only loses its own answer.
    std::thread::spawn(move || {
        listener
            .incoming()
            .flatten()
            .for_each(|stream| drop(serve_registry_request(stream, &base_url, &answer)));
    });
    Ok(url)
}

fn serve_registry_request(
    mut stream: TcpStream,
    base_url: &str,
    respond: &impl Fn(&str, &str, Option<&str>) -> (&'static str, Vec<u8>),
) -> io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let request_head: Vec<String> =
        reader.by_ref().lines().map_while(Result::ok).take_while(|line| !line.is_empty()).collect();
    // The body of a POST is read and dropped: closing on it would reset the client.
    let content_length = request_head
        .iter()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<u64>().ok())
        .unwrap_or(0);
    io::copy(&mut reader.take(content_length), &mut io::sink())?;
    let path = request_head.first().and_then(|line| line.split_whitespace().nth(1)).unwrap_or("/");
    let authorization = request_head
        .iter()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        .map(|(_, value)| value.trim());
    let (status, body) = respond(base_url, path, authorization);
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(&body)
}
