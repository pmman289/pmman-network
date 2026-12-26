CREATE TABLE IF NOT EXISTS forward_entries (
    entry_id TEXT PRIMARY KEY, node_id TEXT NOT NULL, name TEXT NOT NULL,
    public_address TEXT NOT NULL, hostname TEXT, family TEXT NOT NULL,
    protocols TEXT NOT NULL, enabled BOOLEAN NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE TABLE IF NOT EXISTS forward_entry_ranges (
    entry_id TEXT NOT NULL REFERENCES forward_entries(entry_id) ON DELETE CASCADE,
    start_port INTEGER NOT NULL, end_port INTEGER NOT NULL,
    PRIMARY KEY(entry_id, start_port, end_port)
);
CREATE TABLE IF NOT EXISTS forward_entry_reserved_ports (
    entry_id TEXT NOT NULL REFERENCES forward_entries(entry_id) ON DELETE CASCADE,
    port INTEGER NOT NULL, PRIMARY KEY(entry_id, port)
);
CREATE TABLE IF NOT EXISTS user_forward_policies (
    user_id TEXT PRIMARY KEY, enabled BOOLEAN NOT NULL,
    max_active_forwards INTEGER NOT NULL, allowed_entry_ids TEXT NOT NULL,
    allowed_protocols TEXT NOT NULL, allowed_target_ports TEXT,
    allowed_families TEXT NOT NULL, updated_at TIMESTAMPTZ NOT NULL
);
CREATE TABLE IF NOT EXISTS port_forward_allocations (
    forward_id TEXT PRIMARY KEY, user_id TEXT NOT NULL, username TEXT NOT NULL,
    device_id UUID NOT NULL, entry_id TEXT NOT NULL REFERENCES forward_entries(entry_id),
    node_id TEXT NOT NULL, protocols TEXT NOT NULL, public_port INTEGER NOT NULL,
    target_address TEXT NOT NULL, target_port INTEGER NOT NULL, state TEXT NOT NULL,
    config_version BIGINT NOT NULL, created_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL, expires_at TIMESTAMPTZ, error_message TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_pf_alloc_live_port
    ON port_forward_allocations(entry_id, public_port)
    WHERE state NOT IN ('released','expired');
CREATE INDEX IF NOT EXISTS idx_pf_alloc_node_state
    ON port_forward_allocations(node_id, state);
CREATE INDEX IF NOT EXISTS idx_pf_alloc_user_state
    ON port_forward_allocations(user_id, state);
CREATE TABLE IF NOT EXISTS port_forward_events (
    event_id BIGSERIAL PRIMARY KEY, forward_id TEXT,
    event_type TEXT NOT NULL, detail TEXT, created_at TIMESTAMPTZ NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_pf_alloc_live_node_device_target
    ON port_forward_allocations(node_id, device_id, target_port)
    WHERE state NOT IN ('released','expired');
