//! Best-effort UPnP IGD support for the P2P UDP socket.
//!
//! UPnP is only an acceleration path. The service never maps the WireGuard
//! tunnel port, never exposes a control endpoint, and continues to use the
//! node relay when an IGD is absent, disabled, or rejects the request.

use super::Candidates;
use igd::{search_gateway, PortMappingProtocol, SearchOptions};
use pmman_protocol::p2p::valid_candidate;
use std::{
    net::{SocketAddr, SocketAddrV4},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, TryLockError,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

const LEASE_SECONDS: u32 = 300;
const REFRESH_AFTER: Duration = Duration::from_secs(120);
const RETRY_AFTER: Duration = Duration::from_secs(30);
const DESCRIPTION: &str = "Pmman Network P2P";

trait Gateway: Sized {
    fn discover(local: SocketAddrV4) -> Result<(Self, SocketAddrV4), ()>;
    fn renew(&self, local: SocketAddrV4, port: u16) -> Result<SocketAddrV4, ()>;
    fn remove(&self, port: u16) -> Result<(), ()>;
}

impl Gateway for igd::Gateway {
    fn discover(local: SocketAddrV4) -> Result<(Self, SocketAddrV4), ()> {
        let gateway = search_gateway(SearchOptions {
            bind_addr: SocketAddr::V4(SocketAddrV4::new(*local.ip(), 0)),
            timeout: Some(Duration::from_secs(3)),
            ..Default::default()
        })
        .map_err(|_| ())?;
        if !valid_candidate(gateway.addr.into()) || gateway.addr.ip() == local.ip() {
            return Err(());
        }
        let external = gateway.get_external_ip().map_err(|_| ())?;
        if !valid_candidate((external, 1).into()) {
            return Err(());
        }
        let port = gateway
            .add_any_port(PortMappingProtocol::UDP, local, LEASE_SECONDS, DESCRIPTION)
            .map_err(|_| ())?;
        Ok((gateway, SocketAddrV4::new(external, port)))
    }

    fn renew(&self, local: SocketAddrV4, port: u16) -> Result<SocketAddrV4, ()> {
        let external = self.get_external_ip().map_err(|_| ())?;
        if !valid_candidate((external, port).into()) {
            return Err(());
        }
        self.add_port(
            PortMappingProtocol::UDP,
            port,
            local,
            LEASE_SECONDS,
            DESCRIPTION,
        )
        .map_err(|_| ())?;
        Ok(SocketAddrV4::new(external, port))
    }

    fn remove(&self, port: u16) -> Result<(), ()> {
        self.remove_port(PortMappingProtocol::UDP, port)
            .map_err(|_| ())
    }
}

struct Mapping<G: Gateway> {
    gateway: G,
    local: SocketAddrV4,
    external: SocketAddrV4,
    valid_until: Instant,
}

impl<G: Gateway> Drop for Mapping<G> {
    fn drop(&mut self) {
        // Once expired, a router can already have assigned the port to a
        // different device. Never delete such an unowned mapping.
        if self.external.port() != 0
            && self.valid_until > Instant::now()
            && self.gateway.remove(self.external.port()).is_err()
        {
            crate::diagnostics::log("upnp", "mapping_remove_failed_waiting_for_expiry");
        }
    }
}

struct Worker {
    enabled: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    candidates: Arc<Mutex<Candidates>>,
    status: Arc<Mutex<String>>,
}

impl Worker {
    fn desired(&self) -> Option<SocketAddrV4> {
        if self.stop.load(Ordering::Acquire) || !self.enabled.load(Ordering::Acquire) {
            return None;
        }
        self.candidates.lock().unwrap().local_v4()
    }

    fn unpublish(&self, message: &str) {
        self.candidates.lock().unwrap().mapped = None;
        *self.status.lock().unwrap() = message.into();
    }

    fn reconcile<G: Gateway>(&self, mapping: &mut Option<Mapping<G>>, next: &mut Instant) {
        let desired = self.desired();
        if mapping
            .as_ref()
            .is_some_and(|m| Some(m.local) != desired || m.valid_until <= Instant::now())
        {
            self.unpublish("");
            *mapping = None;
            *next = Instant::now();
        }
        let Some(local) = desired else {
            self.unpublish("");
            *next = Instant::now();
            return;
        };
        if Instant::now() < *next {
            return;
        }
        let started = Instant::now();
        let valid_until = started + Duration::from_secs(LEASE_SECONDS.into());
        if let Some(current) = mapping.as_mut() {
            match current.gateway.renew(local, current.external.port()) {
                Ok(external) => {
                    current.external = external;
                    current.valid_until = valid_until;
                }
                Err(()) => {
                    self.unpublish("UPnP 续租失败，继续使用 UDP 打洞和节点中转");
                    *mapping = None;
                    *next = Instant::now() + RETRY_AFTER;
                    return;
                }
            }
        } else {
            match G::discover(local) {
                Ok((gateway, external)) => {
                    *mapping = Some(Mapping {
                        gateway,
                        local,
                        external,
                        valid_until,
                    });
                }
                Err(()) => {
                    self.unpublish("未发现可用 UPnP 网关，继续使用 UDP 打洞和节点中转");
                    *next = Instant::now() + RETRY_AFTER;
                    return;
                }
            }
        }
        // Discovery/renewal performs blocking SOAP calls. Check the current
        // interface and both switches *after* the final response, while the
        // candidate list is locked. Never do router I/O under that lock.
        let mut candidates = self.candidates.lock().unwrap();
        let external = SocketAddr::V4(mapping.as_ref().expect("IGD mapping").external);
        if self.stop.load(Ordering::Acquire)
            || !self.enabled.load(Ordering::Acquire)
            || candidates.local_v4() != Some(local)
        {
            drop(candidates);
            self.unpublish("");
            *mapping = None;
            *next = Instant::now();
        } else if !valid_candidate(external) || valid_until <= Instant::now() {
            drop(candidates);
            self.unpublish("UPnP 地址不可用，继续使用 UDP 打洞和节点中转");
            *mapping = None;
            *next = Instant::now() + RETRY_AFTER;
        } else {
            candidates.mapped = Some((external, valid_until));
            drop(candidates);
            *self.status.lock().unwrap() = "UPnP 已启用，正在进行 UDP 直连探测".into();
            *next = started + REFRESH_AFTER;
        }
    }

    fn run(&self) {
        // IGD uses blocking HTTP. Even on rapid reconnect there must never
        // be an unbounded set of stale discovery or SOAP calls in flight.
        static IGD: Mutex<()> = Mutex::new(());
        let _owner = loop {
            if self.stop.load(Ordering::Acquire) {
                return;
            }
            match IGD.try_lock() {
                Ok(guard) => break guard,
                Err(TryLockError::Poisoned(error)) => break error.into_inner(),
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(100)),
            }
        };
        let mut mapping = None;
        let mut next = Instant::now();
        while !self.stop.load(Ordering::Acquire) {
            self.reconcile::<igd::Gateway>(&mut mapping, &mut next);
            for _ in 0..10 {
                if self.stop.load(Ordering::Acquire) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        self.unpublish("");
        drop(mapping);
    }
}

pub(super) fn start(
    enabled: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    candidates: Arc<Mutex<Candidates>>,
    status: Arc<Mutex<String>>,
) -> Option<JoinHandle<()>> {
    let worker = Worker {
        enabled,
        stop,
        candidates,
        status: Arc::clone(&status),
    };
    match std::thread::Builder::new()
        .name("p2p-igd".into())
        .spawn(move || worker.run())
    {
        Ok(handle) => Some(handle),
        Err(_) => {
            *status.lock().unwrap() = "UPnP 线程不可用，继续使用节点中转".into();
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static RELEASES: Cell<usize> = const { Cell::new(0) };
    }

    #[derive(Default)]
    struct FakeGateway {
        fail: bool,
        stop_on_renew: Option<Arc<AtomicBool>>,
    }

    impl Gateway for FakeGateway {
        fn discover(local: SocketAddrV4) -> Result<(Self, SocketAddrV4), ()> {
            let mut external: SocketAddrV4 = "192.0.2.3:8000".parse().unwrap();
            external.set_port(local.port());
            Ok((Self::default(), external))
        }

        fn renew(&self, _: SocketAddrV4, port: u16) -> Result<SocketAddrV4, ()> {
            if let Some(stop) = &self.stop_on_renew {
                stop.store(true, Ordering::Release);
            }
            if self.fail {
                return Err(());
            }
            Ok(SocketAddrV4::new("192.0.2.4".parse().unwrap(), port))
        }

        fn remove(&self, _: u16) -> Result<(), ()> {
            RELEASES.set(RELEASES.get() + 1);
            Ok(())
        }
    }

    fn worker() -> Worker {
        RELEASES.set(0);
        Worker {
            enabled: Arc::new(AtomicBool::new(true)),
            stop: Arc::new(AtomicBool::new(false)),
            candidates: Arc::new(Mutex::new(Candidates::default())),
            status: Arc::new(Mutex::new(String::new())),
        }
    }

    #[test]
    fn later_interface_availability_and_replacement_use_only_real_local_addresses() {
        let worker = worker();
        let mut mapping = None;
        let mut next = Instant::now();
        let reflected = "192.0.2.9:4000".parse().unwrap();
        worker.candidates.lock().unwrap().reflected = Some(reflected);
        worker.reconcile::<FakeGateway>(&mut mapping, &mut next);
        assert!(mapping.is_none());
        for port in [4001, 4002] {
            let local: SocketAddrV4 = format!("10.20.1.2:{port}").parse().unwrap();
            worker
                .candidates
                .lock()
                .unwrap()
                .refresh(vec![local.into()]);
            assert!(worker.candidates.lock().unwrap().mapped.is_none());
            worker.reconcile(&mut mapping, &mut next);
            assert_eq!(mapping.as_ref().unwrap().local, local);
            assert_eq!(
                worker.candidates.lock().unwrap().mapped.unwrap().0.port(),
                port
            );
        }
        assert_eq!(RELEASES.get(), 1);
        worker.enabled.store(false, Ordering::Release);
        worker.reconcile(&mut mapping, &mut next);
        assert!(mapping.is_none());
        assert!(worker.candidates.lock().unwrap().mapped.is_none());
        assert!(worker.status.lock().unwrap().is_empty());
        assert_eq!(RELEASES.get(), 2);
    }

    #[test]
    fn renewal_failure_and_late_response_unpublish_and_release() {
        for late_stop in [false, true] {
            let worker = worker();
            let mut mapping = None;
            let mut next = Instant::now();
            worker
                .candidates
                .lock()
                .unwrap()
                .refresh(vec!["10.20.1.2:9000".parse().unwrap()]);
            worker.reconcile::<FakeGateway>(&mut mapping, &mut next);
            worker.reconcile(&mut mapping, &mut Instant::now());
            assert_eq!(
                mapping.as_ref().unwrap().external.ip().to_string(),
                "192.0.2.4"
            );
            if late_stop {
                mapping.as_mut().unwrap().gateway.stop_on_renew = Some(Arc::clone(&worker.stop));
            } else {
                mapping.as_mut().unwrap().gateway.fail = true;
            }
            worker.reconcile(&mut mapping, &mut Instant::now());
            assert!(mapping.is_none());
            assert!(worker.candidates.lock().unwrap().mapped.is_none());
            assert_eq!(RELEASES.get(), 1);
        }
    }

    #[test]
    fn expired_map_is_neither_advertised_nor_deleted_after_possible_reassignment() {
        let worker = worker();
        let mut mapping = None;
        let local = "10.20.1.2:9000".parse().unwrap();
        worker.candidates.lock().unwrap().refresh(vec![local]);
        worker.reconcile::<FakeGateway>(&mut mapping, &mut Instant::now());
        let mut candidates = worker.candidates.lock().unwrap();
        candidates.mapped.as_mut().unwrap().1 = Instant::now();
        assert_eq!(candidates.advertised(), vec![local]);
        mapping.as_mut().unwrap().valid_until = Instant::now();
        drop(mapping);
        assert_eq!(RELEASES.get(), 0);
    }
}
