//! Measures real idle CPU% and RAM usage of the `vertex-remote` TLS WebSocket server.
//! Run with: `cargo run --release --example measure_idle`

use std::time::{Duration, Instant};
use vertex_remote::{start_lan_server, CommandEngine};

fn main() {
    let engine = CommandEngine::open_in_memory("BenchPC".to_string()).expect("open engine");
    let mut handle = start_lan_server(engine, 18449).expect("start TLS server");
    println!(
        "READY addr={} cert_sha256={}",
        handle.lan_addr, handle.tls_cert_sha256
    );
    let started = Instant::now();
    // Stay completely idle for 8 seconds so an external script can sample CPU & WorkingSet RAM.
    while started.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(500));
    }
    handle.stop();
    println!("STOPPED");
}
