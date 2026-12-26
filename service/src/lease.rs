//! Keep the device generation authorized during slow setup and while online.
//! Waiting on an HTTP request must not suspend expiry or steal the status lock.
use super::*;
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_secs(10);
const AUTH_LEASE: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub(super) struct DeviceLease {
    pub master_url: String,
    pub device_id: String,
    pub public_key: String,
    pub config_version: u64,
    pub auth: session::ConnectionAuth,
}

impl DeviceLease {
    fn renew(&mut self, traffic: TrafficStats) -> Result<HeartbeatResult, String> {
        self.auth.call(|session| {
            control_plane_heartbeat(
                &self.master_url,
                &session.token,
                &self.device_id,
                &self.public_key,
                self.config_version,
                traffic,
            )
        })
    }

    pub fn during_setup<T>(
        &self,
        install: impl FnOnce() -> Result<T, String>,
    ) -> Result<(T, NodeRateLimit), String> {
        let mut lease = self.clone();
        with_renewal(install, || lease.renew(TrafficStats::default()), INTERVAL)
    }

    #[cfg(windows)]
    pub fn supervise(
        mut self,
        manager: &Arc<TunnelManager>,
        stop: Arc<AtomicBool>,
        server_key: String,
    ) {
        let clock = Arc::new(Mutex::new(Instant::now()));
        let watchdog_clock = Arc::clone(&clock);
        let watchdog_stop = Arc::clone(&stop);
        let weak = Arc::downgrade(manager);
        std::thread::spawn(move || {
            while !watchdog_stop.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(500));
                if watchdog_clock
                    .lock()
                    .expect("lease clock poisoned")
                    .elapsed()
                    >= AUTH_LEASE
                {
                    if let Some(manager) = weak.upgrade() {
                        manager.end_revoked(&watchdog_stop, "heartbeat_expired", false);
                    }
                    break;
                }
            }
        });
        let weak = Arc::downgrade(manager);
        std::thread::spawn(move || {
            let mut last_attempt = Instant::now();
            while !stop.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_secs(1));
                let Some(manager) = weak.upgrade() else { break };
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let sample = collect_traffic_stats(&manager.tunnel_name, &server_key, &manager.p2p);
                let traffic = {
                    let Some(_guard) = live_session(&manager.session_gate, &stop) else {
                        break;
                    };
                    let mut traffic = manager.traffic.lock().expect("traffic state poisoned");
                    traffic.retain_max(sample);
                    *traffic
                };
                if last_attempt.elapsed() < INTERVAL {
                    continue;
                }
                last_attempt = Instant::now();
                let refresh = {
                    let Some(_guard) = live_session(&manager.session_gate, &stop) else {
                        break;
                    };
                    let proxy = manager.node_proxy.lock().expect("proxy state poisoned");
                    proxy.as_ref().map(|p| p.underlay_refresh())
                };
                // Global routes can carry the master's HTTPS connection
                // through this proxy. Rebind it even after a failed renewal.
                let Some(result) = refresh_then_renew(&stop, refresh, || self.renew(traffic))
                else {
                    break;
                };
                match result {
                    Ok(HeartbeatResult::Active(limit)) => {
                        let Some(_guard) = live_session(&manager.session_gate, &stop) else {
                            break;
                        };
                        *clock.lock().expect("lease clock poisoned") = Instant::now();
                        if let Some(proxy) = manager
                            .node_proxy
                            .lock()
                            .expect("proxy state poisoned")
                            .as_ref()
                        {
                            proxy.set_limits(limit);
                        }
                    }
                    Ok(HeartbeatResult::Revoked) => {
                        manager.end_revoked(&stop, "peer_revoked", false);
                        break;
                    }
                    Err(error) if session::is_permanent_auth_error(&error) => {
                        manager.end_revoked(&stop, "credentials_rejected", true);
                        break;
                    }
                    Err(_) => diagnostics::log("heartbeat", "renewal_failed_retrying"),
                }
            }
        });
    }
}

#[cfg(any(windows, test))]
fn refresh_then_renew<T>(
    stop: &AtomicBool,
    refresh: Option<impl FnOnce() -> Result<(), String>>,
    renew: impl FnOnce() -> T,
) -> Option<T> {
    if stop.load(Ordering::Acquire) {
        return None;
    }
    if refresh.is_some_and(|run| run().is_err()) {
        diagnostics::log("heartbeat", "underlay_refresh_failed");
    }
    (!stop.load(Ordering::Acquire)).then(renew)
}

/// A transient timeout may recover while installation progresses. Every setup,
/// even one shorter than a polling interval, requires a final exact renewal.
fn with_renewal<T>(
    install: impl FnOnce() -> Result<T, String>,
    mut renew: impl FnMut() -> Result<HeartbeatResult, String> + Send,
    interval: Duration,
) -> Result<(T, NodeRateLimit), String> {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|scope| {
        let worker = scope.spawn(move || {
            let mut last = Instant::now();
            while matches!(
                rx.recv_timeout(interval),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ) {
                match renew() {
                    Ok(HeartbeatResult::Active(_)) => last = Instant::now(),
                    Ok(HeartbeatResult::Revoked) => {
                        return Err("连接授权已撤销，请重新连接".to_string())
                    }
                    Err(error) if session::is_permanent_auth_error(&error) => return Err(error),
                    Err(_) if last.elapsed() >= AUTH_LEASE => return Err("主控授权已过期".into()),
                    Err(_) => diagnostics::log("heartbeat", "setup_renewal_retry"),
                }
            }
            Ok(renew)
        });
        let result = install();
        drop(tx);
        let mut renew = worker.join().map_err(|_| "连接授权检查异常")??;
        let ready = result?;
        match renew()? {
            HeartbeatResult::Active(limit) => Ok((ready, limit)),
            HeartbeatResult::Revoked => Err("主控未确认本次连接授权，请重新连接".into()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn route_change_can_restore_renewal_after_a_failed_heartbeat() {
        let stop = AtomicBool::new(false);
        let online = AtomicBool::new(false);
        let renew = || online.load(Ordering::Acquire);
        assert_eq!(
            refresh_then_renew(&stop, Some(|| Err("no adapter".into())), renew),
            Some(false)
        );
        assert_eq!(
            refresh_then_renew(
                &stop,
                Some(|| {
                    online.store(true, Ordering::Release);
                    Ok(())
                }),
                renew
            ),
            Some(true)
        );
        assert_eq!(
            refresh_then_renew(
                &stop,
                Some(|| {
                    stop.store(true, Ordering::Release);
                    Ok(())
                }),
                renew
            ),
            None
        );
    }
    #[test]
    fn local_handshake_alone_cannot_publish_an_expired_device() {
        let rejected = with_renewal(
            || Ok(()),
            || Ok(HeartbeatResult::Revoked),
            Duration::from_secs(1),
        );
        assert!(rejected.is_err());
        let unreachable = with_renewal(
            || Ok(()),
            || Err("unavailable".into()),
            Duration::from_secs(1),
        );
        assert!(unreachable.is_err());
    }
    #[test]
    fn slow_install_keeps_lease_and_checks_one_last_time() {
        let count = std::sync::atomic::AtomicUsize::new(0);
        let (sent, waiting) = std::sync::mpsc::channel();
        let (value, _) = with_renewal(
            || {
                waiting.recv_timeout(Duration::from_secs(2)).unwrap();
                Ok(7)
            },
            || {
                count.fetch_add(1, Ordering::Relaxed);
                let _ = sent.send(());
                Ok(HeartbeatResult::Active(NodeRateLimit::default()))
            },
            Duration::from_millis(1),
        )
        .unwrap();
        assert_eq!(value, 7);
        assert!(count.load(Ordering::Relaxed) >= 2);
    }
    #[test]
    fn failed_install_does_not_send_a_final_renewal() {
        let result = with_renewal(
            || Err::<(), String>("routes".into()),
            || panic!("unexpected renewal"),
            Duration::from_secs(1),
        );
        assert_eq!(result.unwrap_err(), "routes");
    }
}
