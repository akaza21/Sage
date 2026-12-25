use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub(crate) struct McpClient {
    stream: TcpStream,
    reader: BufReader<TcpStream>,
}

impl McpClient {
    pub(crate) fn connect(addr: &str, token: &str) -> Self {
        let stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let reader = BufReader::new(stream.try_clone().unwrap());
        let mut client = Self { stream, reader };
        client.write(format!("{token}\n").as_bytes());
        client
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) {
        let _ = self.stream.write_all(bytes);
    }

    pub(crate) fn send(&mut self, message: &Value) {
        self.write(format!("{message}\n").as_bytes());
    }

    pub(crate) fn receive(&mut self) -> Value {
        self.try_receive().expect("a JSON-RPC reply line")
    }

    pub(crate) fn try_receive(&mut self) -> Option<Value> {
        let mut line = String::new();
        self.reader.read_line(&mut line).ok()?;
        serde_json::from_str(&line).ok()
    }

    pub(crate) fn request(&mut self, message: &Value) -> Value {
        self.send(message);
        self.receive()
    }
}

pub(crate) fn method(id: u64, method: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method })
}

pub(crate) fn tool_call(id: u64, name: &str, args: Value) -> Value {
    let mut call = method(id, "tools/call");
    call["params"] = json!({ "name": name, "arguments": args });
    call
}

pub(crate) fn time_until_closed(addr: &str, sent: &str) -> Duration {
    let started = Instant::now();
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let _ = stream.write_all(sent.as_bytes());
    let read = BufReader::new(stream).read_line(&mut String::new());
    let closed = match &read {
        Ok(bytes) => *bytes == 0,
        Err(error) => matches!(
            error.kind(),
            ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe
        ),
    };
    assert!(closed, "the peer must close without a reply: {read:?}");
    started.elapsed()
}
