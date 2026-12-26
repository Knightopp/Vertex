use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[cfg(target_os = "windows")]
#[link(name = "powrprof")]
extern "system" {
    fn SetSuspendState(hibernate: i32, force_critical: i32, disable_wake_event: i32) -> i32;
}

fn local_lan_ip() -> String {
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                return addr.ip().to_string();
            }
        }
    }
    "unknown".to_string()
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn handle_client(mut stream: TcpStream, started: Instant) {
    let mut buf = [0u8; 4096];
    let n = match stream.read(&mut buf) {
        Ok(n) if n > 0 => n,
        _ => return,
    };
    let req = String::from_utf8_lossy(&buf[..n]);
    let first_line = req.lines().next().unwrap_or("");
    let now_ms = unix_ms();
    let uptime_s = started.elapsed().as_secs();

    let (status, body) = if first_line.starts_with("GET /ping") {
        println!("[{}] PING from {:?}", now_ms, stream.peer_addr().ok());
        (
            "200 OK",
            format!(
                r#"{{"ok":true,"ts_ms":{},"uptime_s":{},"note":"phase0-spike"}}"#,
                now_ms, uptime_s
            ),
        )
    } else if first_line.starts_with("POST /cmd") {
        let payload = req.split("\r\n\r\n").nth(1).unwrap_or("").trim();
        println!(
            "[{}] CMD from {:?}: {}",
            now_ms,
            stream.peer_addr().ok(),
            payload
        );
        (
            "200 OK",
            format!(
                r#"{{"ok":true,"ts_ms":{},"received":{:?}}}"#,
                now_ms, payload
            ),
        )
    } else {
        ("404 Not Found", r#"{"ok":false,"error":"not_found"}"#.to_string())
    };

    let resp = format!(
        "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        status,
        body.len(),
        body
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    if args.iter().any(|a| a == "--test-sleep") {
        #[cfg(target_os = "windows")]
        {
            println!("Calling Win32 SetSuspendState(0, 0, 0) in 3 seconds...");
            std::thread::sleep(std::time::Duration::from_secs(3));
            let ok = unsafe { SetSuspendState(0, 0, 0) };
            println!("SetSuspendState returned: {}", ok);
            return;
        }
        #[cfg(not(target_os = "windows"))]
        {
            eprintln!("--test-sleep is Windows-only");
            return;
        }
    }

    let port = args
        .get(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(18443);

    let bind = format!("0.0.0.0:{}", port);
    let listener = TcpListener::bind(&bind).expect("Failed to bind TCP listener");
    let started = Instant::now();

    println!("=== Vertex Remote Phase 0 Spike Listener ===");
    println!("Listening on: http://{}:{}  (LAN spike — no TLS/auth yet)", local_lan_ip(), port);
    println!("Endpoints: GET /ping, POST /cmd");
    println!("Sleep test: run with `--test-sleep` (manual only)");
    println!("--------------------------------------------");

    for conn in listener.incoming() {
        match conn {
            Ok(stream) => {
                let s = started;
                std::thread::spawn(move || handle_client(stream, s));
            }
            Err(e) => eprintln!("Accept error: {}", e),
        }
    }
}
