//! Teardown is idempotent and scoped to a session. A failed SCM or route
//! operation must remain visible until a subsequent sweep actually succeeds.
use super::*;
use std::{thread, time::Duration};

impl TunnelManager {
    #[cfg(windows)]
    pub(super) fn cleanup_system(&self) -> Result<(), String> {
        let mut failures = Vec::new();
        if let Err(e) = self.uninstall_and_wait() {
            failures.push(format!("隧道清理失败：{e}"))
        }
        if let Err(e) = self.routes.clear() {
            failures.push(format!("路由清理失败：{e}"))
        }
        self.cleanup_pending
            .store(!failures.is_empty(), Ordering::Release);
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("；"))
        }
    }

    #[cfg(windows)]
    pub(super) fn retry_cleanup(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        thread::spawn(move || {
            for delay in [1, 2, 4, 8, 16, 30] {
                thread::sleep(Duration::from_secs(delay));
                let Some(manager) = weak.upgrade() else {
                    return;
                };
                let _session = manager.session_gate.lock().expect("session gate poisoned");
                if !manager.cleanup_pending.load(Ordering::Acquire)
                    || manager
                        .active_config
                        .lock()
                        .expect("tunnel state poisoned")
                        .is_some()
                {
                    return;
                }
                if manager.cleanup_system().is_ok() {
                    diagnostics::log("connection", "cleanup_recovered");
                    return;
                }
            }
            diagnostics::log("connection", "cleanup_needs_manual_retry");
        });
    }

    #[cfg(windows)]
    fn teardown_locked(self: &Arc<Self>, revoke: bool) -> Result<(), String> {
        let started = std::time::Instant::now();
        if let Some(stop) = self
            .heartbeat_stop
            .lock()
            .expect("heartbeat state poisoned")
            .take()
        {
            stop.store(true, Ordering::Release);
        }
        let active = self
            .active_config
            .lock()
            .expect("tunnel state poisoned")
            .take();
        // Stop relay/underlay traffic even if Windows cannot delete the
        // interface yet. Drop joins outside locks used by status readers.
        let proxy = self.node_proxy.lock().expect("proxy state poisoned").take();
        let dns = self
            .dns_forwarder
            .lock()
            .expect("DNS state poisoned")
            .take();
        let p2p = self.p2p.lock().expect("p2p state poisoned").take();
        drop((proxy, dns, p2p));
        let result = self.cleanup_system();
        if let Some(ActiveConfig {
            file,
            public_key,
            device_id,
            mut auth,
            master_url,
        }) = active
        {
            drop(file);
            if revoke {
                let notice = Arc::clone(&self.revoke_notice);
                let job = thread::spawn(move || {
                    let result = auth.call(|session| {
                        revoke_on_master(&master_url, &session.token, &device_id, &public_key)
                    });
                    if let Err(message) = &result {
                        *notice.lock().expect("notice state poisoned") =
                            Some((device_id, message.clone()));
                    }
                    diagnostics::log(
                        "connection",
                        if result.is_ok() {
                            "disconnect_revoke_confirmed"
                        } else {
                            "disconnect_revoke_unconfirmed"
                        },
                    );
                    result
                });
                let mut jobs = self.pending_revokes.lock().expect("revoke jobs poisoned");
                jobs.retain(|job| !job.is_finished());
                jobs.push(job);
            }
        }
        spawn_idle_firewall_cleanup(
            self.tunnel_name.clone(),
            Arc::clone(&self.session_gate),
            Arc::clone(&self.active_config),
        );
        if result.is_err() {
            self.retry_cleanup()
        }
        diagnostics::log(
            "connection",
            &format!(
                "local_teardown elapsed_ms={} complete={}",
                started.elapsed().as_millis(),
                result.is_ok()
            ),
        );
        result
    }

    #[cfg(windows)]
    pub(super) fn end_revoked(
        self: &Arc<Self>,
        stop: &AtomicBool,
        cause: &'static str,
        expired_auth: bool,
    ) {
        let Some(_guard) = live_session(&self.session_gate, stop) else {
            return;
        };
        if expired_auth {
            if let Some(active) = self
                .active_config
                .lock()
                .expect("tunnel state poisoned")
                .as_ref()
            {
                active.auth.invalidate();
            }
            self.auth_expired.store(true, Ordering::Release);
        }
        self.authorization_lost
            .store(cause == "heartbeat_expired", Ordering::Release);
        self.cleanup_pending.store(true, Ordering::Release);
        self.remote_revoked.store(true, Ordering::Release);
        diagnostics::log("connection", &format!("revocation_started cause={cause}"));
        let result = self.teardown_locked(false);
        diagnostics::log(
            "connection",
            if result.is_ok() {
                "remote_revocation_cleanup_complete"
            } else {
                "remote_revocation_cleanup_pending"
            },
        );
    }

    pub(super) fn remove(self: &Arc<Self>) -> Result<(), String> {
        #[cfg(not(windows))]
        {
            Err("真实 WireGuard 客户端仅支持 Windows；没有可断开的本地隧道".into())
        }
        #[cfg(windows)]
        {
            let _guard = self.session_gate.lock().expect("session gate poisoned");
            self.teardown_locked(true)
        }
    }
}
