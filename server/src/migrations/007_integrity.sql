-- Preserve the old document envelopes while enforcing invariants also used
-- by the Rust allocators. Reject invalid historical data transactionally.
ALTER TABLE pmman_documents ADD CONSTRAINT document_revision CHECK (revision > 0);
ALTER TABLE node_access_entries ADD CONSTRAINT supported_probe_mode
    CHECK (lower(trim(probe_mode)) IN ('udp', 'icmp'));
ALTER TABLE forward_entries ADD CONSTRAINT forward_family
    CHECK (family IN ('ipv4', 'ipv6'));
ALTER TABLE forward_entry_ranges ADD CONSTRAINT forward_range_bounds
    CHECK (start_port BETWEEN 1 AND 65535 AND end_port BETWEEN start_port AND 65535);
ALTER TABLE forward_entry_reserved_ports ADD CONSTRAINT reserved_port_bounds
    CHECK (port BETWEEN 1 AND 65535);
ALTER TABLE user_forward_policies ADD CONSTRAINT forward_quota
    CHECK (max_active_forwards BETWEEN 0 AND 1024);
ALTER TABLE port_forward_allocations
    ADD CONSTRAINT allocation_ports
        CHECK (public_port BETWEEN 1 AND 65535 AND target_port BETWEEN 1 AND 65535),
    ADD CONSTRAINT allocation_version CHECK (config_version > 0),
    ADD CONSTRAINT allocation_state
        CHECK (state IN ('pending','applying','active','error','releasing','released','expired'));
ALTER TABLE address_pool_defaults ADD CONSTRAINT defaults_revision CHECK (revision > 0);
ALTER TABLE user_address_policies
    ADD CONSTRAINT policy_v4 CHECK (
        (ipv4_address IS NULL) = (ipv4_mode = 'automatic')
        AND (ipv4_mode <> 'manual' OR ipv4_pool_id IS NULL)
        AND (ipv4_address IS NULL OR (family(ipv4_address) = 4 AND masklen(ipv4_address) = 32))
    ),
    ADD CONSTRAINT policy_v6 CHECK (
        (ipv6_address IS NULL) = (ipv6_mode = 'automatic')
        AND (ipv6_mode <> 'manual' OR ipv6_pool_id IS NULL)
        AND (ipv6_address IS NULL OR (family(ipv6_address) = 6 AND masklen(ipv6_address) = 128))
    );
CREATE INDEX IF NOT EXISTS idx_pf_alloc_device_live
    ON port_forward_allocations(device_id) WHERE state NOT IN ('released','expired');
CREATE INDEX IF NOT EXISTS idx_pf_alloc_expiration
    ON port_forward_allocations(expires_at) WHERE state='error' AND expires_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_pf_alloc_user_time
    ON port_forward_allocations(user_id,created_at DESC,forward_id);
CREATE INDEX IF NOT EXISTS idx_pf_events_forward
    ON port_forward_events(forward_id,created_at DESC);
CREATE INDEX IF NOT EXISTS idx_cleanup_pending_node
    ON address_forward_cleanup(node_id) WHERE NOT acknowledged;
CREATE INDEX IF NOT EXISTS idx_audit_event_time ON pmman_audit_events(created_at DESC);
CREATE INDEX IF NOT EXISTS idx_invitations_created ON invitations(created_at DESC,id DESC);
CREATE INDEX IF NOT EXISTS idx_registrations_created ON invitation_registrations(created_at DESC,id DESC);

-- Historical allocations retain their entry FK after an administrator removes
-- the address. An archived ID cannot accidentally re-enable an old grant.
ALTER TABLE forward_entries ADD COLUMN archived_at TIMESTAMPTZ;
