//! The socket's thread against a server on this machine, without TLS: the system's certificate
//! check can't be satisfied here, only shown to refuse.
use super::*;
use futures::executor::block_on;
use std::net::TcpListener;

/// The client's end of a connection a server on this machine handles with `server`.
fn open(server: impl FnOnce(TcpStream) + Send + 'static) -> Result<Box<dyn Socket>, ProviderError> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || server(listener.accept().unwrap().0));
    block_on(start(move || {
        let tcp = TcpStream::connect(address).unwrap();
        let closer = tcp.try_clone().unwrap();
        let request = format!("ws://{address}/").into_client_request().unwrap();
        Ok((shake(request, tcp)?, closer))
    }))
}

#[test]
fn messages_go_both_ways_and_a_closed_connection_is_an_error() {
    let mut socket = open(|tcp| {
        let mut server = tungstenite::accept(tcp).unwrap();
        server.send(Message::Ping("still there?".into())).unwrap();
        server.send(Message::text("hello")).unwrap();
        // The client's answer to the ping comes first.
        let asked = loop {
            match server.read().unwrap() {
                Message::Text(asked) => break asked,
                other => assert!(matches!(other, Message::Pong(_)), "{other:?}"),
            }
        };
        server.send(Message::text(format!("you said {asked}"))).unwrap();
        server.close(None).unwrap();
        let _ = server.flush();
    })
    .unwrap();
    assert_eq!(block_on(socket.receive()).unwrap(), "hello");
    block_on(socket.send("read this".into())).unwrap();
    let answer = block_on(socket.receive());
    assert_eq!(answer.unwrap(), "you said read this");
    let end = block_on(socket.receive()).err().unwrap();
    assert_eq!((end.kind, end.message.as_str()), (ErrorKind::Network, "The connection to OpenAI was closed"));
    assert!(block_on(socket.receive()).is_err(), "and stays closed");
}

#[test]
fn a_dropped_socket_stops_waiting_for_a_silent_server() {
    let (gone_tx, gone_rx) = mpsc::channel();
    let mut socket = open(move |tcp| {
        let mut server = tungstenite::accept(tcp).unwrap();
        // Says nothing; ends when the client's connection does.
        let _ = server.read();
        gone_tx.send(()).unwrap();
    })
    .unwrap();
    let waiting = socket.receive();
    drop(waiting);
    drop(socket);
    gone_rx.recv_timeout(Duration::from_secs(20)).expect("the connection was closed, not left waiting a minute");
}

#[test]
fn a_refused_handshake_says_what_kind_of_refusal_it_was() {
    let refused = |status: &'static str, body: &'static str| {
        open(move |mut tcp| {
            let mut seen = Vec::new();
            let mut chunk = [0u8; 1024];
            while !seen.windows(4).any(|end| end == b"\r\n\r\n") {
                let n = tcp.read(&mut chunk).unwrap();
                seen.extend_from_slice(&chunk[..n]);
            }
            write!(tcp, "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n", body.len()).unwrap();
            // The reason comes in a packet of its own.
            std::thread::sleep(Duration::from_millis(50));
            tcp.write_all(body.as_bytes()).unwrap();
        })
        .err()
        .unwrap()
    };
    let error = refused("401 Unauthorized", r#"{"error":{"type":"invalid_request_error","code":"invalid_api_key","message":"Incorrect key fixture-key"}}"#);
    assert_eq!(error.kind, ErrorKind::Auth);
    assert_eq!(error.message, "OpenAI refused the connection (HTTP 401); check the key and the account");
    assert_eq!(refused("429 Too Many Requests", r#"{"error":{"code":"insufficient_quota"}}"#).kind, ErrorKind::Budget);
    assert_eq!(refused("503 Service Unavailable", "busy").kind, ProviderError::from_status(503, b"").kind);
}

#[test]
fn only_a_secure_address_with_a_usable_key_is_connected_to() {
    let open = |url: &str, key: &str| block_on(NativeSockets.open(url.into(), vec![("Authorization".into(), key.into())])).err().unwrap();
    let error = open("ws://127.0.0.1:9/v1/realtime", "Bearer fixture");
    assert_eq!((error.kind, error.message.as_str()), (ErrorKind::UnsupportedInput, "The connection to OpenAI couldn't be set up"));
    let error = open("wss://127.0.0.1:9/v1/realtime", "Bearer fixture\nkey");
    assert_eq!(error.kind, ErrorKind::Auth);
    assert!(!error.message.contains("fixture"), "{}", error.message);
    // A server that doesn't speak TLS.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let (mut tcp, _) = listener.accept().unwrap();
        let _ = tcp.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
    });
    let error = open(&format!("wss://{address}/v1/realtime"), "Bearer fixture");
    assert_eq!((error.kind, error.message.as_str()), (ErrorKind::Network, "The connection to OpenAI isn't secure or was refused"));
}
