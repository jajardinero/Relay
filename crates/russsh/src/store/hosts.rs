//! Saved hosts and groups (`hosts.toml` in the config folder). Passwords are never stored here.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{load_toml, paths, save_toml};

pub const DEFAULT_PORT: u16 = 22;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Host {
    pub id: Uuid,
    /// Display name; the address is shown when empty.
    pub label: String,
    pub address: String,
    pub port: u16,
    /// Empty means "inherit from the group".
    pub username: String,
    pub group: Option<Uuid>,
    pub tags: Vec<String>,
    /// Keychain entry used for public-key authentication; `None` inherits from the group.
    pub key: Option<Uuid>,
    pub use_agent: bool,
    /// A password for this host is stored in the system keyring.
    pub save_password: bool,
    pub last_connected: Option<DateTime<Utc>>,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            label: String::new(),
            address: String::new(),
            port: DEFAULT_PORT,
            username: String::new(),
            group: None,
            tags: Vec::new(),
            key: None,
            use_agent: true,
            save_password: false,
            last_connected: None,
        }
    }
}

impl Host {
    pub fn display_name(&self) -> &str {
        if self.label.trim().is_empty() {
            &self.address
        } else {
            &self.label
        }
    }

    fn matches(&self, query: &str) -> bool {
        let query = query.to_lowercase();
        self.label.to_lowercase().contains(&query)
            || self.address.to_lowercase().contains(&query)
            || self.username.to_lowercase().contains(&query)
            || self.tags.iter().any(|t| t.to_lowercase().contains(&query))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Group {
    pub id: Uuid,
    pub label: String,
    pub parent: Option<Uuid>,
    /// Default username for hosts in this group (and its subgroups).
    pub username: String,
    /// Default keychain key for hosts in this group (and its subgroups).
    pub key: Option<Uuid>,
}

impl Default for Group {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            label: String::new(),
            parent: None,
            username: String::new(),
            key: None,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct HostsFile {
    #[serde(rename = "group", default)]
    groups: Vec<Group>,
    #[serde(rename = "host", default)]
    hosts: Vec<Host>,
}

/// Connection settings after group inheritance has been applied.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub username: String,
    pub key: Option<Uuid>,
}

pub struct HostStore {
    path: Option<PathBuf>,
    file: HostsFile,
}

/// Guards against a hand-edited file whose groups form a cycle.
const MAX_DEPTH: usize = 32;

impl HostStore {
    pub fn load() -> Self {
        let path = paths::config_dir().join("hosts.toml");
        let store = Self {
            file: load_toml(&path),
            path: Some(path.clone()),
        };
        // Entries written by hand may lack ids; persist the generated ones so they stay stable.
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let missing = store
            .file
            .hosts
            .iter()
            .map(|h| h.id)
            .chain(store.file.groups.iter().map(|g| g.id))
            .any(|id| !text.contains(&id.to_string()));
        if missing
            && !text.is_empty()
            && let Err(error) = store.save()
        {
            tracing::warn!(%error, "couldn't save generated host ids");
        }
        store
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self {
            path: None,
            file: HostsFile::default(),
        }
    }

    fn save(&self) -> anyhow::Result<()> {
        match &self.path {
            Some(path) => save_toml(path, &self.file),
            None => Ok(()),
        }
    }

    pub fn hosts(&self) -> &[Host] {
        &self.file.hosts
    }

    pub fn groups(&self) -> &[Group] {
        &self.file.groups
    }

    pub fn host(&self, id: Uuid) -> Option<&Host> {
        self.file.hosts.iter().find(|h| h.id == id)
    }

    pub fn group(&self, id: Uuid) -> Option<&Group> {
        self.file.groups.iter().find(|g| g.id == id)
    }

    pub fn upsert_host(&mut self, host: Host) -> anyhow::Result<()> {
        match self.file.hosts.iter_mut().find(|h| h.id == host.id) {
            Some(existing) => *existing = host,
            None => self.file.hosts.push(host),
        }
        self.save()
    }

    pub fn remove_host(&mut self, id: Uuid) -> anyhow::Result<Option<Host>> {
        let index = self.file.hosts.iter().position(|h| h.id == id);
        let removed = index.map(|i| self.file.hosts.remove(i));
        self.save()?;
        Ok(removed)
    }

    /// Copies a host under a new id. The copy never inherits a saved password.
    pub fn duplicate_host(&mut self, id: Uuid) -> anyhow::Result<Option<Uuid>> {
        let Some(original) = self.host(id).cloned() else {
            return Ok(None);
        };
        let copy = Host {
            id: Uuid::new_v4(),
            label: format!("{} (copy)", original.display_name()),
            save_password: false,
            last_connected: None,
            ..original
        };
        let new_id = copy.id;
        self.file.hosts.push(copy);
        self.save()?;
        Ok(Some(new_id))
    }

    pub fn mark_connected(&mut self, id: Uuid) -> anyhow::Result<()> {
        if let Some(host) = self.file.hosts.iter_mut().find(|h| h.id == id) {
            host.last_connected = Some(Utc::now());
            self.save()?;
        }
        Ok(())
    }

    pub fn set_password_saved(&mut self, id: Uuid, saved: bool) -> anyhow::Result<()> {
        if let Some(host) = self.file.hosts.iter_mut().find(|h| h.id == id)
            && host.save_password != saved
        {
            host.save_password = saved;
            self.save()?;
        }
        Ok(())
    }

    /// Rejects a parent that would make the group its own ancestor.
    pub fn upsert_group(&mut self, group: Group) -> anyhow::Result<()> {
        if let Some(parent) = group.parent
            && (parent == group.id || self.is_ancestor(group.id, parent))
        {
            anyhow::bail!("A group can't be placed inside itself");
        }
        match self.file.groups.iter_mut().find(|g| g.id == group.id) {
            Some(existing) => *existing = group,
            None => self.file.groups.push(group),
        }
        self.save()
    }

    /// Removes a group; its hosts and subgroups move up to the removed group's parent.
    pub fn remove_group(&mut self, id: Uuid) -> anyhow::Result<()> {
        let Some(index) = self.file.groups.iter().position(|g| g.id == id) else {
            return Ok(());
        };
        let removed = self.file.groups.remove(index);
        for host in self.file.hosts.iter_mut().filter(|h| h.group == Some(id)) {
            host.group = removed.parent;
        }
        for group in self.file.groups.iter_mut().filter(|g| g.parent == Some(id)) {
            group.parent = removed.parent;
        }
        self.save()
    }

    /// Whether `ancestor` is somewhere above `group` in the parent chain.
    pub fn is_ancestor(&self, ancestor: Uuid, group: Uuid) -> bool {
        let mut current = self.group(group).and_then(|g| g.parent);
        for _ in 0..MAX_DEPTH {
            match current {
                Some(id) if id == ancestor => return true,
                Some(id) => current = self.group(id).and_then(|g| g.parent),
                None => return false,
            }
        }
        false
    }

    /// The chain of groups from the top level down to `id` (for breadcrumbs).
    pub fn group_path(&self, id: Uuid) -> Vec<&Group> {
        let mut path = Vec::new();
        let mut current = self.group(id);
        while let Some(group) = current {
            if path.len() >= MAX_DEPTH {
                break;
            }
            path.push(group);
            current = group.parent.and_then(|p| self.group(p));
        }
        path.reverse();
        path
    }

    /// The full "Parent / Child" name of a group, for pickers.
    pub fn group_title(&self, id: Uuid) -> String {
        self.group_path(id)
            .iter()
            .map(|g| g.label.as_str())
            .collect::<Vec<_>>()
            .join(" / ")
    }

    pub fn child_groups(&self, parent: Option<Uuid>) -> Vec<&Group> {
        let mut groups: Vec<_> = self
            .file
            .groups
            .iter()
            .filter(|g| g.parent == parent)
            .collect();
        groups.sort_by_key(|g| g.label.to_lowercase());
        groups
    }

    /// Hosts directly inside `group` (`None` = hosts not in any group), sorted by name.
    pub fn hosts_in(&self, group: Option<Uuid>) -> Vec<&Host> {
        let mut hosts: Vec<_> = self
            .file
            .hosts
            .iter()
            .filter(|h| h.group == group)
            .collect();
        hosts.sort_by_key(|h| h.display_name().to_lowercase());
        hosts
    }

    /// Number of hosts in a group, including its subgroups.
    pub fn count_hosts(&self, group: Uuid) -> usize {
        self.file
            .hosts
            .iter()
            .filter(|h| {
                h.group
                    .is_some_and(|g| g == group || self.is_ancestor(group, g))
            })
            .count()
    }

    /// Every host whose name, address, username or tags contain `query`.
    pub fn search(&self, query: &str) -> Vec<&Host> {
        let mut hosts: Vec<_> = self
            .file
            .hosts
            .iter()
            .filter(|h| h.matches(query))
            .collect();
        hosts.sort_by_key(|h| h.display_name().to_lowercase());
        hosts
    }

    /// Fills the host's empty username and key from its groups, nearest group first.
    pub fn resolve(&self, host: &Host) -> Resolved {
        let mut resolved = Resolved {
            username: host.username.trim().to_string(),
            key: host.key,
        };
        let mut current = host.group.and_then(|g| self.group(g));
        for _ in 0..MAX_DEPTH {
            let Some(group) = current else { break };
            if resolved.username.is_empty() {
                resolved.username = group.username.trim().to_string();
            }
            if resolved.key.is_none() {
                resolved.key = group.key;
            }
            current = group.parent.and_then(|p| self.group(p));
        }
        resolved
    }

    /// Clears references to a keychain key that has been deleted.
    pub fn forget_key(&mut self, key: Uuid) -> anyhow::Result<()> {
        for host in self.file.hosts.iter_mut().filter(|h| h.key == Some(key)) {
            host.key = None;
        }
        for group in self.file.groups.iter_mut().filter(|g| g.key == Some(key)) {
            group.key = None;
        }
        self.save()
    }
}

/// A quick-connect target such as `root@10.0.0.5:2222` or `ssh -p 2222 deploy@web`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
}

pub fn parse_target(input: &str) -> Option<Target> {
    let mut tokens = input.split_whitespace().peekable();
    if tokens.peek() == Some(&"ssh") {
        tokens.next();
    }

    let mut port_flag = None;
    let mut user_flag = None;
    let mut destination = None;
    while let Some(token) = tokens.next() {
        match token {
            "-p" => port_flag = Some(tokens.next()?.parse::<u16>().ok().filter(|&p| p > 0)?),
            "-l" => user_flag = Some(tokens.next()?.to_string()),
            _ if token.starts_with('-') => return None,
            _ if destination.is_none() => destination = Some(token),
            _ => return None,
        }
    }

    let destination = destination?.strip_prefix("ssh://").unwrap_or(destination?);
    let (user, endpoint) = match destination.rsplit_once('@') {
        Some((user, endpoint)) if !user.is_empty() => (Some(user.to_string()), endpoint),
        Some(_) => return None,
        None => (None, destination),
    };
    let (host, port) = parse_endpoint(endpoint)?;
    if port.is_some() && port_flag.is_some() && port != port_flag {
        return None;
    }

    Some(Target {
        user: user.or(user_flag),
        host,
        port: port.or(port_flag),
    })
}

/// Splits `host`, `host:port`, `[v6]:port` or a bare IPv6 address.
fn parse_endpoint(input: &str) -> Option<(String, Option<u16>)> {
    let input = input.trim().trim_end_matches('/');
    if input.is_empty() {
        return None;
    }

    if let Some(rest) = input.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(port) => Some(port.parse::<u16>().ok().filter(|&p| p > 0)?),
            None if after.is_empty() => None,
            None => return None,
        };
        return (!host.is_empty()).then(|| (host.to_string(), port));
    }

    // More than one colon and no brackets: a bare IPv6 address without a port.
    if input.matches(':').count() > 1 {
        return input
            .parse::<std::net::Ipv6Addr>()
            .ok()
            .map(|_| (input.to_string(), None));
    }

    match input.split_once(':') {
        Some((host, port)) if !host.is_empty() && valid_hostname(host) => Some((
            host.to_string(),
            Some(port.parse::<u16>().ok().filter(|&p| p > 0)?),
        )),
        Some(_) => None,
        None => valid_hostname(input).then(|| (input.to_string(), None)),
    }
}

fn valid_hostname(host: &str) -> bool {
    host.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(user: Option<&str>, host: &str, port: Option<u16>) -> Option<Target> {
        Some(Target {
            user: user.map(str::to_string),
            host: host.to_string(),
            port,
        })
    }

    #[test]
    fn parses_quick_connect_targets() {
        assert_eq!(parse_target("web-1"), target(None, "web-1", None));
        assert_eq!(
            parse_target("root@10.0.0.5"),
            target(Some("root"), "10.0.0.5", None)
        );
        assert_eq!(
            parse_target("deploy@web:2222"),
            target(Some("deploy"), "web", Some(2222))
        );
        assert_eq!(
            parse_target("ssh -p 2200 me@box"),
            target(Some("me"), "box", Some(2200))
        );
        assert_eq!(
            parse_target("ssh box -l admin"),
            target(Some("admin"), "box", None)
        );
        assert_eq!(parse_target("[::1]:22"), target(None, "::1", Some(22)));
        assert_eq!(
            parse_target("me@fe80::1"),
            target(Some("me"), "fe80::1", None)
        );
        assert_eq!(
            parse_target("ssh://a@b:23"),
            target(Some("a"), "b", Some(23))
        );
        assert_eq!(
            parse_target("user@with@at@host"),
            target(Some("user@with@at"), "host", None)
        );
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(parse_target(""), None);
        assert_eq!(parse_target("host:notaport"), None);
        assert_eq!(parse_target("@host"), None);
        assert_eq!(parse_target("two words"), None);
        assert_eq!(parse_target("ssh -v host"), None);
        assert_eq!(parse_target("hello world!"), None);
        assert_eq!(parse_target("a:b:c"), None);
        assert_eq!(parse_target("bad!host:22"), None);
        assert_eq!(parse_target("host:0"), None);
        assert_eq!(parse_target("ssh -p 0 host"), None);
        assert_eq!(parse_target("[::1]:0"), None);
    }

    #[test]
    fn groups_pass_username_and_key_down() {
        let mut store = HostStore::in_memory();
        let key = Uuid::new_v4();
        let top = Group {
            label: "Production".into(),
            username: "deploy".into(),
            key: Some(key),
            ..Default::default()
        };
        let child = Group {
            label: "Web".into(),
            parent: Some(top.id),
            username: "www".into(),
            ..Default::default()
        };
        store.upsert_group(top.clone()).unwrap();
        store.upsert_group(child.clone()).unwrap();

        let host = Host {
            address: "web-1".into(),
            group: Some(child.id),
            ..Default::default()
        };
        let resolved = store.resolve(&host);
        assert_eq!(resolved.username, "www");
        assert_eq!(resolved.key, Some(key));

        let own = Host {
            username: "root".into(),
            ..host.clone()
        };
        assert_eq!(store.resolve(&own).username, "root");

        assert_eq!(store.group_title(child.id), "Production / Web");
        store.upsert_host(host.clone()).unwrap();
        assert_eq!(store.count_hosts(top.id), 1);
    }

    #[test]
    fn refuses_group_cycles_and_reparents_on_delete() {
        let mut store = HostStore::in_memory();
        let a = Group {
            label: "A".into(),
            ..Default::default()
        };
        let b = Group {
            label: "B".into(),
            parent: Some(a.id),
            ..Default::default()
        };
        store.upsert_group(a.clone()).unwrap();
        store.upsert_group(b.clone()).unwrap();
        let cyclic = Group {
            parent: Some(b.id),
            ..a.clone()
        };
        assert!(store.upsert_group(cyclic).is_err());

        let host = Host {
            address: "h".into(),
            group: Some(b.id),
            ..Default::default()
        };
        store.upsert_host(host.clone()).unwrap();
        store.remove_group(b.id).unwrap();
        assert_eq!(store.host(host.id).unwrap().group, Some(a.id));
    }

    #[test]
    fn duplicates_without_saved_password() {
        let mut store = HostStore::in_memory();
        let host = Host {
            label: "db".into(),
            address: "db".into(),
            save_password: true,
            ..Default::default()
        };
        store.upsert_host(host.clone()).unwrap();
        let copy = store.duplicate_host(host.id).unwrap().unwrap();
        let copy = store.host(copy).unwrap();
        assert_eq!(copy.label, "db (copy)");
        assert!(!copy.save_password);
    }

    #[test]
    fn search_matches_tags_and_users() {
        let mut store = HostStore::in_memory();
        store
            .upsert_host(Host {
                address: "10.1.1.1".into(),
                username: "alice".into(),
                tags: vec!["kubernetes".into()],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(store.search("kube").len(), 1);
        assert_eq!(store.search("ALICE").len(), 1);
        assert!(store.search("bob").is_empty());
    }
}
