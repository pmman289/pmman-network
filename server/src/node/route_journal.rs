//! Ownership of peer return paths survives both node and master restarts.
//! A recorded destination is permission to clean up, never to grant traffic.
use super::{
    destination, direct_route, dump, host, kernel_peers, tagged, wg_addresses, ReturnInventory,
};
use crate::{remove_return_host, sha256_hex, validate_route_table, ActiveNodePeer, NodeConfig};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{BufReader, ErrorKind, Write},
    net::IpAddr,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::PathBuf,
};

const MAX_JOURNAL_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Path {
    table: String,
    host: IpAddr,
    legacy: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RouteJournal {
    version: u8,
    node: String,
    interface: String,
    public_key_sha256: String,
    paths: BTreeSet<Path>,
}

fn file(config: &NodeConfig) -> PathBuf {
    PathBuf::from(format!("{}.peer-routes.json", config.version_path))
}

// Use the same administrative and distribution locations as iproute2. Only
// the requested alias matters. Reject conflicting definitions instead of
// depending on directory enumeration order. Tests use their own state root.
fn physical_id(_config: &NodeConfig, name: &str) -> Result<String, String> {
    validate_route_table(name)?;
    if name.parse::<u32>().is_ok() {
        return Ok(name.into());
    }
    #[cfg(not(test))]
    let root = PathBuf::from("/");
    #[cfg(test)]
    let root = file(_config).with_file_name("table-fixture");
    let admin = root.join("etc/iproute2");
    let vendor = root.join("usr/lib/iproute2");
    let mut files = Vec::new();
    for directory in [&admin, &vendor] {
        let path = directory.join("rt_tables");
        if path.try_exists().map_err(|e| e.to_string())? {
            files.push(path);
            break;
        }
    }
    let mut seen = HashSet::new();
    for directory in [admin, vendor] {
        let entries = match fs::read_dir(directory.join("rt_tables.d")) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("cannot inspect routing table aliases: {e}")),
        };
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            let filename = entry.file_name();
            if filename
                .to_str()
                .is_some_and(|s| !s.starts_with('.') && s.ends_with(".conf"))
                && seen.insert(filename)
            {
                files.push(entry.path());
            }
        }
    }
    let mut ids = HashSet::new();
    for path in files {
        let content = fs::read_to_string(path)
            .map_err(|e| format!("cannot read routing table aliases: {e}"))?;
        for line in content.lines() {
            let mut words = line
                .split('#')
                .next()
                .unwrap_or_default()
                .split_whitespace();
            let Some(number) = words.next() else { continue };
            if words.next() != Some(name) {
                continue;
            }
            let id = match number.strip_prefix("0x") {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => number.parse::<u32>(),
            }
            .map_err(|_| "invalid routing table alias")?;
            ids.insert(validate_route_table(&id.to_string())?);
        }
    }
    if ids.len() != 1 {
        return Err(format!("unknown or ambiguous routing table alias {name}"));
    }
    Ok(ids.into_iter().next().unwrap())
}

impl RouteJournal {
    pub(crate) fn physical_table(
        config: &NodeConfig,
        table: Option<&str>,
    ) -> Result<Option<String>, String> {
        table.map(|name| physical_id(config, name)).transpose()
    }
    // A rollback may have run an older binary that left this journal
    // untouched, even if our previous shutdown committed an empty set.
    // Recheck the verified link before DOWN erases its runtime table evidence.
    pub(crate) fn before_quarantine(config: &NodeConfig) -> Result<(), String> {
        Self::load(config, &kernel_peers(config)?, true).map(|_| ())
    }

    pub(crate) fn open(
        config: &NodeConfig,
        peers: &HashMap<String, String>,
    ) -> Result<Self, String> {
        Self::load(config, peers, false)
    }

    fn load(
        config: &NodeConfig,
        peers: &HashMap<String, String>,
        inspect_existing_link: bool,
    ) -> Result<Self, String> {
        let mut journal = Self {
            version: 1,
            node: config.node_id.clone(),
            interface: config.interface.clone(),
            public_key_sha256: sha256_hex(config.server_public_key.as_bytes()),
            paths: BTreeSet::new(),
        };
        match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(file(config))
        {
            Ok(reader) => {
                let meta = reader.metadata().map_err(|e| e.to_string())?;
                if !meta.is_file()
                    || meta.len() > MAX_JOURNAL_BYTES
                    || meta.permissions().mode() & 0o022 != 0
                {
                    return Err("unsafe peer return journal".into());
                }
                let mut saved: Self = serde_json::from_reader(BufReader::new(reader))
                    .map_err(|_| "invalid peer return journal")?;
                if saved.version != journal.version
                    || saved.node != journal.node
                    || saved.interface != journal.interface
                    || saved.public_key_sha256 != journal.public_key_sha256
                    || saved
                        .paths
                        .iter()
                        .any(|path| validate_route_table(&path.table).is_err())
                {
                    return Err("peer return journal identity or table mismatch".into());
                }
                // A name saved by an earlier release may already point to a
                // new table. Only a unique device route + matching policy can
                // prove the original numeric ID. Never guess from today's map.
                if saved.paths.iter().any(|p| p.table.parse::<u32>().is_err()) {
                    journal.adopt(config, &HashMap::new())?;
                    let mut pinned = BTreeSet::new();
                    for mut path in saved.paths {
                        if path.table.parse::<u32>().is_err() {
                            let mut matches = journal
                                .paths
                                .iter()
                                .filter(|p| p.host == path.host && p.legacy == path.legacy);
                            let Some(proven) = matches.next() else {
                                return Err("cannot verify historical return table".into());
                            };
                            if matches.next().is_some() {
                                return Err("ambiguous historical return table".into());
                            }
                            path.table.clone_from(&proven.table);
                        }
                        pinned.insert(path);
                    }
                    saved.paths = pinned;
                    saved.save(config)?;
                }
                if !inspect_existing_link {
                    return Ok(saved);
                }
                journal = saved;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot open peer return journal: {e}")),
        }
        let previous = journal.paths.len();
        journal.adopt(config, peers)?;
        if journal.paths.len() != previous {
            journal.save(config)?;
        }
        Ok(journal)
    }

    fn save(&self, config: &NodeConfig) -> Result<(), String> {
        let path = file(config);
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or("peer return journal requires a node state directory")?;
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_JOURNAL_BYTES {
            return Err("peer return journal capacity exceeded".into());
        }
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        let mut writer = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("cannot create peer return journal: {e}"))?;
        let result = writer
            .write_all(&bytes)
            .and_then(|_| writer.sync_all())
            .and_then(|_| fs::rename(&tmp, &path))
            .and_then(|_| File::open(dir)?.sync_all());
        if let Err(e) = result {
            let _ = fs::remove_file(tmp);
            return Err(format!("cannot commit peer return journal: {e}"));
        }
        Ok(())
    }

    // Merge older releases' paths. Restrict discovery to exact direct returns
    // on this verified device. A peerless route also needs its matching rule.
    fn adopt(
        &mut self,
        config: &NodeConfig,
        peers: &HashMap<String, String>,
    ) -> Result<(), String> {
        let mut hosts: HashSet<_> = peers
            .values()
            .flat_map(|ips| wg_addresses(ips).filter_map(host))
            .collect();
        let mut policies = HashMap::new();
        for family in ["-4", "-6"] {
            let routes = dump(
                config,
                family,
                &["route", "show", "table", "all", "dev", &config.interface],
            )?;
            for route in routes {
                let Some(ip) = destination(&route) else {
                    continue;
                };
                let Some(table) = route.get("table").and_then(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .or_else(|| v.as_u64().map(|n| n.to_string()))
                }) else {
                    continue;
                };
                if table.parse::<u32>().is_err()
                    || validate_route_table(&table).is_err()
                    || !direct_route(&route)
                    || route.get("dev").is_some_and(|dev| dev != &config.interface)
                    || (route.get("protocol").is_some() && !tagged(&route))
                {
                    continue;
                }
                let legacy = !tagged(&route);
                if !hosts.contains(&ip) || (legacy && config.route_table.as_ref() != Some(&table)) {
                    if !policies.contains_key(&table) {
                        let mut prior = config.clone();
                        prior.route_table = Some(table.clone());
                        policies.insert(table.clone(), ReturnInventory::read(&prior)?);
                    }
                    let inventory = &policies[&table];
                    if !(if legacy {
                        &inventory.legacy_rules
                    } else {
                        &inventory.rules
                    })
                    .contains(&ip)
                    {
                        continue;
                    }
                }
                hosts.remove(&ip);
                self.paths.insert(Path {
                    table,
                    host: ip,
                    legacy,
                });
            }
        }
        // A previous quarantine may have removed only the routes. A recorded
        // host still belongs to its recorded table, never guess that it is
        // an untagged path in the bootstrap table.
        for path in &self.paths {
            hosts.remove(&path.host);
        }
        if let Some(table) = config.route_table.as_ref().filter(|_| !hosts.is_empty()) {
            let table = physical_id(config, table)?;
            let mut prior = config.clone();
            prior.route_table = Some(table.clone());
            let inventory = ReturnInventory::read(&prior)?;
            self.paths.extend(hosts.into_iter().map(|host| Path {
                table: table.clone(),
                host,
                legacy: !inventory.rules.contains(&host) && !inventory.routes.contains(&host),
            }));
        }
        Ok(())
    }

    // Drain old tables before preparing any new ones. Commit partial progress
    // too, so a large expiry batch can make progress across bounded retries.
    pub(crate) fn withdraw(
        &mut self,
        config: &NodeConfig,
        target: Option<&str>,
        retained: &HashMap<String, String>,
    ) -> Result<(), String> {
        let hosts: HashSet<_> = retained
            .values()
            .flat_map(|ips| wg_addresses(ips).filter_map(host))
            .collect();
        let mut inventories = HashMap::new();
        let mut failure = None;
        let previous_len = self.paths.len();
        self.paths.retain(|path| {
            if !path.legacy && Some(path.table.as_str()) == target && hosts.contains(&path.host) {
                return true;
            }
            let (prior, inventory) = inventories.entry(path.table.clone()).or_insert_with(|| {
                let mut prior = config.clone();
                prior.route_table = Some(path.table.clone());
                let inventory = ReturnInventory::read(&prior);
                (prior, inventory)
            });
            let result = inventory
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|inventory| inventory.remove(prior, path));
            match result {
                Ok(()) => false,
                Err(e) => {
                    failure = Some(e);
                    true
                }
            }
        });
        if previous_len != self.paths.len() {
            self.save(config)?;
        }
        failure.map_or(Ok(()), Err)
    }

    // Write all new claims in one transaction, before the first kernel write.
    pub(crate) fn prepare(
        &mut self,
        config: &NodeConfig,
        active: &[ActiveNodePeer],
    ) -> Result<ReturnInventory, String> {
        let Some(table) = config.route_table.as_ref().filter(|_| !active.is_empty()) else {
            return Ok(ReturnInventory::default());
        };
        let inventory = ReturnInventory::read(config)?;
        let before = self.paths.len();
        for peer in active {
            for address in [&peer.ipv4, &peer.ipv6] {
                let ip = host(address).ok_or("invalid peer host route")?;
                let path = Path {
                    table: table.clone(),
                    host: ip,
                    legacy: false,
                };
                if inventory.foreign_routes.contains(&ip)
                    || inventory.legacy_routes.contains(&ip)
                    || inventory.ambiguous_rules.contains(&ip)
                    || (!self.paths.contains(&path)
                        && (inventory.routes.contains(&ip) || inventory.rules.contains(&ip)))
                {
                    return Err(format!("return path ownership conflict for {ip}"));
                }
                self.paths.insert(path);
            }
        }
        if before != self.paths.len() {
            self.save(config)?;
        }
        Ok(inventory)
    }
}

impl ReturnInventory {
    fn remove(&self, config: &NodeConfig, path: &Path) -> Result<(), String> {
        let ip = &path.host;
        // The kernel treats protocol zero as a wildcard. Never issue a legacy
        // rule delete if it could also select e.g. a foreign fwmark policy.
        let policy = !path.legacy || self.legacy_rules.contains(ip);
        if self.foreign_routes.contains(ip)
            || self.ambiguous_rules.contains(ip)
            || (path.legacy
                && (self.rules.contains(ip) || (policy && self.other_rules.contains(ip))))
        {
            return Err(format!("ambiguous peer return path for {ip}"));
        }
        remove_return_host(config, *ip, path.legacy, policy)
    }
}
