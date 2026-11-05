//! VRChat instance locations, e.g. `wrld_…:12345~private(usr_…)~region(us)`.
//!
//! A location is a world ID, a colon, then the instance: a name followed by `~`-separated
//! tags, each either `name` or `name(value)`.

use std::fmt;

/// Who can join an instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Public,
    FriendsPlus,
    Friends,
    InvitePlus,
    Invite,
    Group,
}

impl fmt::Display for Access {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Access::Public => "Public",
            Access::FriendsPlus => "Friends+",
            Access::Friends => "Friends",
            Access::InvitePlus => "Invite+",
            Access::Invite => "Invite",
            Access::Group => "Group",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub world_id: String,
    /// The instance's short name, usually a number such as `12345`.
    pub instance_name: String,
    pub access: Access,
    /// The user or group that owns a non-public instance.
    pub owner_id: Option<String>,
    pub region: Option<String>,
    /// The full location string as VRChat wrote it.
    pub raw: String,
}

impl Location {
    /// Parses `wrld_<id>:<instance>`. Returns `None` for anything else.
    pub fn parse(s: &str) -> Option<Location> {
        let s = s.trim();
        let (world_id, instance) = s.split_once(':')?;
        if !world_id.starts_with("wrld_") || instance.is_empty() {
            return None;
        }
        let mut parts = instance.split('~');
        let instance_name = parts.next()?.to_string();

        let mut access = Access::Public;
        let mut owner_id = None;
        let mut region = None;
        let mut can_request_invite = false;
        for tag in parts {
            let (name, value) = match tag.split_once('(') {
                Some((name, rest)) => (name, rest.strip_suffix(')')),
                None => (tag, None),
            };
            match name {
                "hidden" => access = Access::FriendsPlus,
                "friends" => access = Access::Friends,
                "private" => access = Access::Invite,
                "group" => access = Access::Group,
                "canRequestInvite" => can_request_invite = true,
                "region" => region = value.map(str::to_string),
                _ => {}
            }
            if matches!(name, "hidden" | "friends" | "private" | "group") {
                owner_id = value.map(str::to_string);
            }
        }
        if access == Access::Invite && can_request_invite {
            access = Access::InvitePlus;
        }

        Some(Location {
            world_id: world_id.to_string(),
            instance_name,
            access,
            owner_id,
            region,
            raw: s.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_instance() {
        let loc = Location::parse("wrld_aaaa-1111:68367~private(usr_bbbb-2222)~region(us)").unwrap();
        assert_eq!(loc.world_id, "wrld_aaaa-1111");
        assert_eq!(loc.instance_name, "68367");
        assert_eq!(loc.access, Access::Invite);
        assert_eq!(loc.owner_id.as_deref(), Some("usr_bbbb-2222"));
        assert_eq!(loc.region.as_deref(), Some("us"));
    }

    #[test]
    fn access_types() {
        let access = |s: &str| Location::parse(s).unwrap().access;
        assert_eq!(access("wrld_a:1"), Access::Public);
        assert_eq!(access("wrld_a:1~region(eu)"), Access::Public);
        assert_eq!(access("wrld_a:1~hidden(usr_x)~region(eu)"), Access::FriendsPlus);
        assert_eq!(access("wrld_a:1~friends(usr_x)"), Access::Friends);
        assert_eq!(access("wrld_a:1~private(usr_x)~canRequestInvite"), Access::InvitePlus);
        assert_eq!(access("wrld_a:1~group(grp_x)~groupAccessType(public)"), Access::Group);
    }

    #[test]
    fn rejects_non_locations() {
        assert!(Location::parse("or Creating Room: Some World").is_none());
        assert!(Location::parse("wrld_a").is_none());
        assert!(Location::parse("usr_a:1").is_none());
    }
}
