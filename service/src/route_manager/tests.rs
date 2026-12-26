use super::*;

fn peer_routes() -> [RouteSpec; 2] {
    [
        RouteSpec::parse("10.23.4.1/32", 5).unwrap(),
        RouteSpec::parse("fd20::1/128", 5).unwrap(),
    ]
}

#[test]
fn second_family_failure_rolls_back_only_newly_created_entries() {
    let [v4, v6] = peer_routes();
    for preexisting in [false, true] {
        let mut ledger = OwnedRoutes::default();
        let mut deletions = Vec::new();
        let result = ledger.install(
            Owner::Tunnel,
            &[v4.clone(), v6.clone()],
            Instant::now() + Duration::from_secs(1),
            |spec| {
                if spec == &v4 {
                    Ok((!preexisting).then_some(17))
                } else {
                    Err("IPv6 denied".into())
                }
            },
            |luid, spec| {
                deletions.push((luid, spec.clone()));
                Ok(())
            },
        );
        assert!(result.unwrap_err().contains("IPv6 denied"));
        assert!(ledger.0.is_empty());
        if preexisting {
            assert!(deletions.is_empty());
        } else {
            assert_eq!(deletions, vec![(17, v4.clone())]);
        }
    }
}

#[test]
fn failed_rollback_remains_owned_and_retries_the_original_interface() {
    let routes = peer_routes();
    let mut ledger = OwnedRoutes::default();
    let owner = Owner::Peer(uuid::Uuid::new_v4());
    let result = ledger.install(
        owner,
        &routes,
        Instant::now() + Duration::from_secs(1),
        |spec| {
            if spec.destination.is_ipv4() {
                Ok(Some(71))
            } else {
                Err("failed".into())
            }
        },
        |_, _| Err("busy".into()),
    );
    assert!(result.unwrap_err().contains("busy"));
    assert_eq!(ledger.0.len(), 1);
    let mut calls = 0;
    for _ in 0..2 {
        ledger
            .remove(Some(owner), &routes, |luid, route| {
                calls += 1;
                assert_eq!(luid, 71);
                assert_eq!(route, &routes[0]);
                Ok(())
            })
            .unwrap();
    }
    assert_eq!(calls, 1);
    assert!(ledger.0.is_empty());
}

#[test]
fn repeated_installs_and_peer_removal_preserve_base_routes() {
    let routes = peer_routes();
    let mut ledger = OwnedRoutes::default();
    let peer = Owner::Peer(uuid::Uuid::new_v4());
    let deadline = Instant::now() + Duration::from_secs(1);
    ledger
        .install(
            Owner::Tunnel,
            &routes[..1],
            deadline,
            |_| Ok(Some(11)),
            |_, _| panic!(),
        )
        .unwrap();
    for _ in 0..2 {
        ledger
            .install(
                peer,
                &routes,
                deadline,
                |route| {
                    assert_eq!(route, &routes[1]);
                    Ok(Some(11))
                },
                |_, _| panic!(),
            )
            .unwrap();
    }
    assert_eq!(ledger.0.len(), 2);
    ledger
        .remove(
            Some(Owner::Peer(uuid::Uuid::new_v4())),
            &routes,
            |_, _| panic!(),
        )
        .unwrap();
    ledger
        .remove(Some(peer), &routes, |_, route| {
            assert_eq!(route, &routes[1]);
            Ok(())
        })
        .unwrap();
    assert_eq!(ledger.0.len(), 1);
    assert_eq!(ledger.0[&routes[0]].owner, Owner::Tunnel);
}

#[test]
fn cleanup_continues_after_first_failure_and_deadline_precedes_syscalls() {
    let routes = peer_routes();
    let mut ledger = OwnedRoutes::default();
    assert!(ledger
        .install(
            Owner::Tunnel,
            &routes,
            Instant::now(),
            |_| panic!(),
            |_, _| panic!()
        )
        .is_err());
    ledger
        .install(
            Owner::Tunnel,
            &routes,
            Instant::now() + Duration::from_secs(1),
            |_| Ok(Some(53)),
            |_, _| panic!(),
        )
        .unwrap();
    let result = ledger.remove(None, &routes, |_, route| {
        if route.destination.is_ipv4() {
            Err("busy".into())
        } else {
            Ok(())
        }
    });
    assert!(result.unwrap_err().contains("busy"));
    assert_eq!(ledger.0.len(), 1);
    assert!(ledger.0.contains_key(&routes[0]));
}

#[test]
fn plan_adds_gateways_and_low_priority_ipv6_fallback() {
    let routes = plan(
        &["10.20.0.0/16".into(), "fd20:1000::/48".into()],
        Some("10.88.0.1/24"),
        Some("fd88:1000::1/64"),
        "internal",
    )
    .unwrap();
    assert!(routes
        .iter()
        .any(|r| r.cidr() == "10.88.0.1/32" && r.metric == 5));
    assert!(routes
        .iter()
        .any(|r| r.cidr() == "fd88:1000::1/128" && r.metric == 5));
    assert!(routes
        .iter()
        .any(|r| r.cidr() == "::/0" && r.metric == 5000));
}

#[test]
fn plan_deduplicates_routes_but_preserves_metric_identity() {
    let routes = plan(
        &["fd20::/48".into(), "fd20::/48".into()],
        None,
        None,
        "internal",
    )
    .unwrap();
    assert_eq!(routes.iter().filter(|r| r.cidr() == "fd20::/48").count(), 1);
}

#[test]
fn global_mode_does_not_add_fallback_default() {
    let routes = plan(&["::/1".into(), "8000::/1".into()], None, None, "global").unwrap();
    assert!(!routes.iter().any(|r| r.cidr() == "::/0"));
}

#[test]
fn internal_and_split_modes_install_low_priority_ipv6_fallback() {
    for mode in ["internal", "split"] {
        let routes = plan(&["fd20:1000::/48".into()], None, None, mode).unwrap();
        assert!(routes
            .iter()
            .any(|route| route.cidr() == "::/0" && route.metric == 5000));
    }
}
