//! Fixed-size UDP challenge echo and authenticated relay.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct Probe {
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Drop for Probe {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            if worker.join().is_err() {
                eprintln!("UDP probe worker failed")
            }
        }
    }
}

pub(super) fn start_udp_probe(
    listen: SocketAddr,
    relay: Arc<RwLock<RelayRegistry>>,
) -> Result<Probe, String> {
    let socket = std::net::UdpSocket::bind(listen)
        .map_err(|error| format!("UDP probe bind failed: {error}"))?;
    socket
        .set_read_timeout(Some(Duration::from_millis(250)))
        .map_err(|e| e.to_string())?;
    socket
        .set_write_timeout(Some(Duration::from_millis(250)))
        .map_err(|e| e.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&stop);
    let worker = std::thread::spawn(move || {
        let mut buffer = [0u8; MAX_DATAGRAM + 1];
        let mut window = std::time::Instant::now();
        let mut replies = 0;
        while !stopped.load(Ordering::Acquire) {
            let (length, source) = match socket.recv_from(&mut buffer) {
                Ok(packet) => packet,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    continue
                }
                Err(e) => {
                    eprintln!("UDP probe receive failed: {}", e.kind());
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                }
            };
            if window.elapsed() >= Duration::from_secs(1) {
                window = std::time::Instant::now();
                replies = 0;
            }
            // Fixed-size challenge echo, no credentials, no amplification.
            if let Some(response) = probe_response(&buffer[..length]).filter(|_| replies < 200) {
                let _ = socket.send_to(response, source);
                replies += 1;
            } else if let Some((packet, destination)) = relay
                .write()
                .expect("relay registry poisoned")
                .handle(&buffer[..length], source)
            {
                let _ = socket.send_to(&packet, destination);
            }
        }
    });
    Ok(Probe {
        stop,
        worker: Some(worker),
    })
}

pub(super) fn probe_response(packet: &[u8]) -> Option<&[u8]> {
    (packet.len() == UDP_PING_SIZE && &packet[..8] == UDP_PING_MAGIC).then_some(packet)
}
