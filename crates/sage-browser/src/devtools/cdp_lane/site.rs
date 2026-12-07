use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const REQUEST_BYTES: usize = 8192;
const BIG_PAGE_ROWS: usize = 2_500;

pub(crate) type PageLookup = fn(&str) -> Option<&'static str>;

pub struct Site {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Site {
    pub fn start(lookup: PageLookup) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture site");
        let address = listener.local_addr().expect("fixture site address");
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = thread::spawn(move || {
            for stream in listener.incoming() {
                if worker_stop.load(Ordering::SeqCst) {
                    return;
                }
                if let Ok(stream) = stream {
                    respond(stream, &worker_stop, lookup);
                }
            }
        });
        Self {
            address,
            stop,
            worker: Some(worker),
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.address);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn respond(mut stream: TcpStream, stop: &AtomicBool, lookup: PageLookup) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut request = Vec::new();
    let mut chunk = [0u8; 1024];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(read) if request.len() + read > REQUEST_BYTES => return,
            Ok(read) => request.extend_from_slice(&chunk[..read]),
        }
    }
    let request = String::from_utf8_lossy(&request);
    let path = request.split_whitespace().nth(1).unwrap_or("/");
    if let Some(delay) = delay(path) {
        let started = Instant::now();
        while started.elapsed() < delay && !stop.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(20));
        }
    }
    let body = if path == "/big.html" {
        Some(big_page())
    } else {
        lookup(path).map(str::to_owned)
    };
    let (status, body) = match body {
        Some(body) => ("200 OK", body),
        None => ("404 Not Found", String::from("not found")),
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

fn delay(path: &str) -> Option<Duration> {
    match path {
        "/shared-new.html" => Some(Duration::from_secs(5)),
        "/hang.png" => Some(Duration::from_secs(10)),
        _ => None,
    }
}

fn big_page() -> String {
    let mut body = String::from(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Big list</title></head><body><ul>",
    );
    for row in 0..BIG_PAGE_ROWS {
        body.push_str(&format!(
            "<li><a href=\"#row-{row}\">Row {row} link</a> detail text for row {row}</li>"
        ));
    }
    body.push_str("</ul></body></html>");
    body
}
