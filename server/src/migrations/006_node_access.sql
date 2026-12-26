CREATE TABLE IF NOT EXISTS node_access_entries (
    entry_id TEXT PRIMARY KEY,
    node_id TEXT NOT NULL,
    name TEXT NOT NULL,
    region TEXT,
    wireguard_endpoint TEXT NOT NULL,
    probe_endpoint TEXT NOT NULL,
    probe_mode TEXT NOT NULL DEFAULT 'udp',
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    sort_order INTEGER NOT NULL DEFAULT 0,
    is_default BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT node_access_entries_distinct_ports CHECK (
        wireguard_endpoint <> probe_endpoint
    )
);
CREATE INDEX IF NOT EXISTS node_access_entries_node_id
    ON node_access_entries(node_id);
CREATE UNIQUE INDEX IF NOT EXISTS node_access_entries_one_default
    ON node_access_entries(node_id) WHERE is_default;
ALTER TABLE node_access_entries
    ADD COLUMN IF NOT EXISTS probe_mode TEXT NOT NULL DEFAULT 'udp';
