use super::*;
use base64::Engine;
use std::cell::{Cell, RefCell};

fn public_key(value: u8) -> String {
    base64::engine::general_purpose::STANDARD.encode([value; 32])
}

fn peer(id: u8) -> Peer {
    Peer {
        device_id: Uuid::from_u128(id.into()),
        username: format!("test-{id}"),
        public_key: public_key(id),
        ipv4: format!("10.88.0.{id}"),
        ipv6: format!("fd88::{id}"),
        enabled: true,
        candidates: vec!["192.0.2.100:9000".parse().unwrap()],
        secret: "a".repeat(64),
    }
}

fn build(peers: Vec<Peer>) -> Result<Snapshot, String> {
    let device_id = Uuid::from_u128(2);
    let config: DeviceConfig = serde_json::from_value(serde_json::json!({
        "ipv4": "10.88.0.2/32",
        "ipv6": "fd88::2/128",
        "routes": [],
        "gateway_ipv4": "10.88.0.1/24",
        "gateway_ipv6": "fd88::1/64",
        "config_version": 3,
        "device_id": device_id,
        "server_public_key": public_key(1),
        "endpoint": "192.0.2.1:51820"
    }))
    .unwrap();
    let directory = Directory {
        node_id: "test-node".into(),
        rate_limit: Default::default(),
        relay_node_id: "test-relay".into(),
        relay_rate_limit: NodeRateLimit {
            upload_mbps: 2,
            download_mbps: 3,
        },
        device_id,
        relay_endpoint: "192.0.2.20:51840".parse().unwrap(),
        relay_token: "test-token".into(),
        peers,
        refresh_ms: 1000,
    };
    Snapshot::new(directory, &config, &public_key(2))
}

#[derive(Default)]
struct FakeBackend {
    calls: RefCell<Vec<&'static str>>,
    failures: RefCell<VecDeque<&'static str>>,
    published: RefCell<Vec<Uuid>>,
    fail_after_staging: Cell<bool>,
}

impl FakeBackend {
    fn call(&self, name: &'static str) -> Result<(), String> {
        self.calls.borrow_mut().push(name);
        let mut failures = self.failures.borrow_mut();
        if failures.front() == Some(&name) {
            failures.pop_front();
            return Err(format!("{name} failed"));
        }
        Ok(())
    }
    fn fail(&self, names: &[&'static str]) {
        self.failures.borrow_mut().extend(names);
    }

    fn sync(&self, state: &mut Installed, snapshot: Option<&Snapshot>) -> Result<(), String> {
        state.reconcile(
            snapshot,
            self,
            &AtomicBool::new(false),
            Instant::now() + MUTATION_BUDGET,
        )
    }
}

impl Backend for FakeBackend {
    fn publish(
        &self,
        snapshot: Option<&Snapshot>,
        active: &HashMap<Uuid, Active>,
    ) -> Result<(), String> {
        self.call("publish")?;
        if !active.is_empty() && self.fail_after_staging.replace(false) {
            return Err("transport disconnected".into());
        }
        for id in active.keys() {
            assert!(snapshot.unwrap().bindings.contains_key(id));
        }
        *self.published.borrow_mut() = active.keys().copied().collect();
        Ok(())
    }

    fn install_peer(&self, _: &Binding, port: u16) -> Result<(), String> {
        assert_ne!(port, 0);
        self.call("install_peer")
    }
    fn remove_peer(&self, _: &Binding) -> Result<(), String> {
        self.call("remove_peer")
    }
    fn install_routes(&self, _: &Binding) -> Result<(), String> {
        self.call("install_routes")
    }
    fn remove_routes(&self, _: &Binding) -> Result<(), String> {
        self.call("remove_routes")
    }
}

#[test]
fn directory_rejects_gateway_local_duplicate_and_invalid_bindings_before_wg() {
    let good = peer(3);
    assert!(build(vec![good.clone()]).is_ok());
    for bad in [
        Peer {
            device_id: Uuid::from_u128(2),
            ..good.clone()
        },
        Peer {
            public_key: public_key(1),
            ..good.clone()
        },
        Peer {
            public_key: public_key(2),
            ..good.clone()
        },
        Peer {
            public_key: public_key(0),
            ..good.clone()
        },
        Peer {
            ipv4: "10.88.0.1".into(),
            ..good.clone()
        },
        Peer {
            ipv6: "fd88::2".into(),
            ..good.clone()
        },
        Peer {
            ipv6: "fd88::3/64".into(),
            ..good.clone()
        },
        Peer {
            ipv4: "0.0.0.0/0".into(),
            ..good.clone()
        },
        Peer {
            ipv6: "::ffff:127.0.0.1".into(),
            ..good.clone()
        },
        Peer {
            candidates: vec!["[::ffff:127.0.0.1]:8000".parse().unwrap()],
            ..good.clone()
        },
        Peer {
            secret: String::new(),
            ..good.clone()
        },
    ] {
        assert!(build(vec![bad]).is_err());
    }
    for bad in [
        Peer {
            ipv4: good.ipv4.clone(),
            ..peer(4)
        },
        Peer {
            ipv6: good.ipv6.clone(),
            ..peer(4)
        },
        Peer {
            device_id: good.device_id,
            ..peer(4)
        },
        Peer {
            public_key: good.public_key.clone(),
            ..peer(4)
        },
    ] {
        assert!(build(vec![good.clone(), bad]).is_err());
    }
}

#[test]
fn rejected_publication_rolls_back_both_resources_and_retries_failed_cleanup() {
    let backend = FakeBackend::default();
    let snapshot = build(vec![peer(3)]).unwrap();
    let mut state = Installed::default();
    backend.fail_after_staging.set(true);
    backend.fail(&["remove_routes"]);
    let error = backend.sync(&mut state, Some(&snapshot)).unwrap_err();
    assert!(error.contains("transport disconnected"));
    assert!(state.active.is_empty());
    assert!(backend.published.borrow().is_empty());
    assert_eq!(state.retiring.len(), 1);
    assert!(!state.retiring[0].wireguard);
    assert!(state.retiring[0].routes);
    assert_eq!(
        backend.calls.take(),
        [
            "publish",
            "install_peer",
            "install_routes",
            "publish",
            "remove_peer",
            "remove_routes"
        ]
    );
    backend.sync(&mut state, Some(&snapshot)).unwrap();
    assert_eq!(
        backend.calls.take(),
        [
            "publish",
            "remove_routes",
            "install_peer",
            "install_routes",
            "publish"
        ]
    );
    assert!(state.retiring.is_empty());
    assert_eq!(state.active.len(), 1);
}

#[test]
fn partial_install_failure_never_publishes_a_broken_peer() {
    for failed in ["install_peer", "install_routes"] {
        let backend = FakeBackend::default();
        let mut state = Installed::default();
        backend.fail(&[failed, "remove_peer", "remove_routes"]);
        let snapshot = build(vec![peer(3), peer(4)]).unwrap();
        assert!(backend.sync(&mut state, Some(&snapshot)).is_err());
        assert_eq!(*backend.published.borrow(), vec![peer(4).device_id]);
        assert_eq!(state.retiring.len(), 1);
        assert!(state.retiring[0].wireguard && state.retiring[0].routes);
        backend.sync(&mut state, Some(&snapshot)).unwrap();
        assert_eq!(state.active.len(), 2);
        assert!(state.retiring.is_empty());
    }
}

#[test]
fn revoked_peer_remains_tracked_after_transport_and_wireguard_failure() {
    let backend = FakeBackend::default();
    let mut state = Installed::default();
    let snapshot = build(vec![peer(3)]).unwrap();
    backend.sync(&mut state, Some(&snapshot)).unwrap();
    backend.calls.take();
    backend.fail(&["publish", "remove_peer"]);
    assert!(backend.sync(&mut state, None).is_err());
    assert_eq!(
        backend.calls.take(),
        ["publish", "remove_peer", "remove_routes"]
    );
    assert!(state.active.is_empty());
    assert_eq!(state.retiring.len(), 1);
    let item = &state.retiring[0];
    assert!(item.transport && item.wireguard && !item.routes);
    backend.sync(&mut state, None).unwrap();
    assert_eq!(backend.calls.take(), ["publish", "remove_peer"]);
    assert!(backend.published.borrow().is_empty() && state.retiring.is_empty());
}

#[test]
fn rotation_blocks_only_a_conflicting_binding_and_preserves_toggles() {
    let backend = FakeBackend::default();
    let mut state = Installed::default();
    let mut old = peer(3);
    backend
        .sync(&mut state, Some(&build(vec![old.clone()]).unwrap()))
        .unwrap();
    let original = Arc::clone(&state.active[&old.device_id].bridge);
    old.enabled = false;
    old.candidates.clear();
    backend.calls.take();
    backend
        .sync(&mut state, Some(&build(vec![old.clone()]).unwrap()))
        .unwrap();
    assert!(Arc::ptr_eq(&original, &state.active[&old.device_id].bridge));
    assert_eq!(backend.calls.take(), ["publish"]);

    old.secret = "b".repeat(64);
    let next = build(vec![old.clone(), peer(4)]).unwrap();
    backend.fail(&["remove_peer"]);
    assert!(backend.sync(&mut state, Some(&next)).is_err());
    assert!(!state.active.contains_key(&old.device_id));
    assert_eq!(*backend.published.borrow(), vec![peer(4).device_id]);
    backend.sync(&mut state, Some(&next)).unwrap();
    assert!(!Arc::ptr_eq(
        &original,
        &state.active[&old.device_id].bridge
    ));

    old.ipv4 = "10.88.0.9".into();
    let next = build(vec![old.clone(), peer(4)]).unwrap();
    backend.sync(&mut state, Some(&next)).unwrap();
    assert_eq!(
        state.active[&old.device_id].binding.routes[0].cidr(),
        "10.88.0.9/32"
    );
}

#[test]
fn deadline_stops_new_mutations_and_expiry_retires_existing_bindings() {
    let backend = FakeBackend::default();
    let mut state = Installed::default();
    let mut snapshot = build(vec![peer(3)]).unwrap();
    assert!(state
        .reconcile(
            Some(&snapshot),
            &backend,
            &AtomicBool::new(false),
            Instant::now()
        )
        .is_err());
    assert_eq!(backend.calls.take(), ["publish"]);
    backend.sync(&mut state, Some(&snapshot)).unwrap();
    snapshot.valid_until = Instant::now();
    backend.sync(&mut state, Some(&snapshot)).unwrap();
    assert!(backend.published.borrow().is_empty());
    assert!(state.active.is_empty() && state.retiring.is_empty());
}
