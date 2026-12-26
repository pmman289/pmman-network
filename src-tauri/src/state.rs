//! A status poll may overlap a mutation, but can never overwrite the result
//! of a later command. Keep the last known tunnel state across IPC outages.
use pmman_protocol::ClientSnapshot;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Mutex,
};

pub(super) struct AppState {
    current: Mutex<ClientSnapshot>,
    revision: AtomicU64,
    busy: AtomicBool,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            current: Mutex::new(ClientSnapshot {
                state: "disconnected".into(),
                message: "正在读取后台服务状态".into(),
                auth_restore_pending: true,
                ..Default::default()
            }),
            revision: AtomicU64::new(0),
            busy: AtomicBool::new(false),
        }
    }
}

pub(super) struct Mutation<'a>(&'a AppState);
impl Drop for Mutation<'_> {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::Release);
    }
}

impl AppState {
    pub(super) fn command(&self) -> Result<Mutation<'_>, String> {
        if self.busy.swap(true, Ordering::AcqRel) {
            return Err("正在处理其他操作，请稍后重试".into());
        }
        self.revision.fetch_add(1, Ordering::AcqRel);
        Ok(Mutation(self))
    }

    pub(super) fn value(&self) -> ClientSnapshot {
        self.current
            .lock()
            .expect("desktop snapshot poisoned")
            .clone()
    }

    pub(super) fn begin_read(&self) -> u64 {
        self.revision.fetch_add(1, Ordering::AcqRel).wrapping_add(1)
    }

    pub(super) fn finish(
        &self,
        read: Option<u64>,
        result: Result<ClientSnapshot, String>,
    ) -> ClientSnapshot {
        let mut current = self.current.lock().expect("desktop snapshot poisoned");
        if read.is_some_and(|id| self.revision.load(Ordering::Acquire) != id) {
            return current.clone();
        }
        self.revision.fetch_add(1, Ordering::AcqRel);
        match result {
            Ok(mut snapshot) => {
                // A one-time invitation must never reach status or tray caches.
                snapshot.invitation_result = None;
                snapshot.service_unavailable = false;
                *current = snapshot;
            }
            Err(error) => {
                current.service_unavailable = true;
                current.message = format!("后台服务暂时不可达，当前显示上次已知状态：{error}");
            }
        }
        current.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn connected() -> ClientSnapshot {
        ClientSnapshot {
            state: "connected".into(),
            authenticated: true,
            tunnel_mode: Some("wireguard".into()),
            ..Default::default()
        }
    }
    #[test]
    fn old_status_cannot_restore_a_logged_out_account() {
        let state = AppState::default();
        let old = state.begin_read();
        let _guard = state.command().unwrap();
        assert!(state.command().is_err());
        let progress = state.begin_read();
        state.finish(None, Ok(ClientSnapshot::default()));
        assert!(!state.finish(Some(old), Ok(connected())).authenticated);
        assert!(!state.finish(Some(progress), Ok(connected())).authenticated);
    }
    #[test]
    fn lost_service_is_not_a_disconnect_and_recovery_clears_staleness() {
        let state = AppState::default();
        state.finish(None, Ok(connected()));
        let stale = state.finish(Some(state.begin_read()), Err("timeout".into()));
        assert_eq!(stale.state, "connected");
        assert!(stale.service_unavailable && stale.authenticated);
        let live = state.finish(Some(state.begin_read()), Ok(connected()));
        assert!(!live.service_unavailable);
    }

    #[test]
    fn only_the_newest_outstanding_read_can_publish() {
        let state = AppState::default();
        let old = state.begin_read();
        let next = state.begin_read();
        assert!(!state.finish(Some(old), Ok(connected())).authenticated);
        assert!(state.finish(Some(next), Ok(connected())).authenticated);
        let op = state.command().unwrap();
        drop(op);
        assert!(state.command().is_ok());
    }
}
