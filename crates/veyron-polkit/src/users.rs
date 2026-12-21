//! Who may answer: polkitd names identities by number (`unix-user` uid,
//! `unix-group` gid); the dialog shows login names, the current user first
//! when allowed.

use std::fs;

/// An identity as polkitd sends it, reduced to what matters here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Identity {
    User(u32),
    Group(u32),
}

/// The login names the identities stand for, in order and without
/// repeats, with `current` moved to the front when it is among them.
pub fn names(
    identities: &[Identity],
    passwd: &str,
    group: &str,
    current: Option<u32>,
) -> Vec<String> {
    let mut uids: Vec<u32> = Vec::new();
    for identity in identities {
        match identity {
            Identity::User(uid) => uids.push(*uid),
            Identity::Group(gid) => uids.extend(members(group, passwd, *gid)),
        }
    }
    let mut seen = Vec::new();
    uids.retain(|uid| {
        let new = !seen.contains(uid);
        seen.push(*uid);
        new
    });
    if let Some(at) = current.and_then(|current| uids.iter().position(|&uid| uid == current)) {
        let uid = uids.remove(at);
        uids.insert(0, uid);
    }
    uids.iter()
        .filter_map(|&uid| user_name(passwd, uid))
        .collect()
}

/// The same, read from this system.
pub fn names_here(identities: &[Identity]) -> Vec<String> {
    let passwd = fs::read_to_string("/etc/passwd").unwrap_or_default();
    let group = fs::read_to_string("/etc/group").unwrap_or_default();
    names(identities, &passwd, &group, current_uid())
}

/// The real uid of this process.
fn current_uid() -> Option<u32> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn user_name(passwd: &str, uid: u32) -> Option<String> {
    passwd.lines().find_map(|line| {
        let mut fields = line.split(':');
        let name = fields.next()?;
        let number: u32 = fields.nth(1)?.parse().ok()?;
        (number == uid).then(|| name.to_string())
    })
}

/// Users in group `gid`: those listed in `/etc/group` and those whose
/// primary group it is.
fn members(group: &str, passwd: &str, gid: u32) -> Vec<u32> {
    let mut names: Vec<&str> = group
        .lines()
        .find_map(|line| {
            let fields: Vec<&str> = line.split(':').collect();
            let number: u32 = fields.get(2)?.parse().ok()?;
            (number == gid).then(|| {
                fields
                    .get(3)
                    .map(|list| list.split(',').filter(|name| !name.is_empty()).collect())
                    .unwrap_or_default()
            })
        })
        .unwrap_or_default();
    let mut uids = Vec::new();
    for line in passwd.lines() {
        let fields: Vec<&str> = line.split(':').collect();
        let (Some(name), Some(uid), Some(primary)) = (fields.first(), fields.get(2), fields.get(3))
        else {
            continue;
        };
        let (Ok(uid), Ok(primary)) = (uid.parse::<u32>(), primary.parse::<u32>()) else {
            continue;
        };
        if primary == gid || names.contains(name) {
            uids.push(uid);
            names.retain(|other| other != name);
        }
    }
    uids
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWD: &str = "root:x:0:0::/root:/bin/bash\n\
                          pablo:x:1000:1000:Pablo:/home/pablo:/bin/bash\n\
                          ana:x:1001:1001::/home/ana:/bin/bash\n";
    const GROUP: &str = "root:x:0:root\nwheel:x:998:pablo,ana\npablo:x:1000:\n";

    #[test]
    fn a_group_becomes_its_members_with_the_current_user_first() {
        assert_eq!(
            names(&[Identity::Group(998)], PASSWD, GROUP, Some(1001)),
            ["ana", "pablo"]
        );
        assert_eq!(
            names(&[Identity::Group(998)], PASSWD, GROUP, Some(1000)),
            ["pablo", "ana"]
        );
    }

    #[test]
    fn users_are_named_once_and_unknown_numbers_dropped() {
        assert_eq!(
            names(
                &[
                    Identity::User(0),
                    Identity::User(4242),
                    Identity::User(0),
                    Identity::Group(0)
                ],
                PASSWD,
                GROUP,
                None
            ),
            ["root"]
        );
    }
}
