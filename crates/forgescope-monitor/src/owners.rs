//! Who an address belongs to, from a list that is part of ForgeScope.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::LazyLock;

/// The first address of a range and the number of its fixed bits.
type Range = (IpAddr, u8);

/// A name, followed by the ranges that belong to it.
const LIST: &str = include_str!("owners.txt");

static OWNERS: LazyLock<HashMap<Range, &'static str>> = LazyLock::new(|| read(LIST));

/// The company whose network contains the address, if it is in the list. Its
/// customers can use the address as well.
pub fn owner(address: IpAddr) -> Option<&'static str> {
    let address = address.to_canonical();
    if address.is_loopback() {
        return Some("this computer");
    }
    let (bits, is_local) = match address {
        IpAddr::V4(ip) => (32, ip.is_private() || ip.is_link_local()),
        IpAddr::V6(ip) => (128, ip.is_unique_local() || ip.is_unicast_link_local()),
    };
    if is_local {
        return Some("local network");
    }
    // A company can use a part of a range that belongs to another one.
    (0..=bits)
        .rev()
        .find_map(|length| OWNERS.get(&(start(address, length), length)).copied())
}

/// The first address of the range with this many fixed bits.
fn start(address: IpAddr, length: u8) -> IpAddr {
    let length = u32::from(length);
    match address {
        IpAddr::V4(ip) => {
            let mask = u32::MAX.checked_shl(32 - length).unwrap_or(0);
            Ipv4Addr::from_bits(ip.to_bits() & mask).into()
        }
        IpAddr::V6(ip) => {
            let mask = u128::MAX.checked_shl(128 - length).unwrap_or(0);
            Ipv6Addr::from_bits(ip.to_bits() & mask).into()
        }
    }
}

fn read(list: &'static str) -> HashMap<Range, &'static str> {
    let mut owner = "";
    let mut ranges = HashMap::new();
    for line in list.lines().filter(|line| !line.starts_with('#')) {
        match line.split_once('/') {
            // The tests read the whole list, so nothing is skipped here.
            Some((address, length)) => {
                if let (Ok(address), Ok(length)) = (address.parse(), length.parse()) {
                    ranges.insert((address, length), owner);
                }
            }
            None => owner = line,
        }
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(address: &str) -> Option<&'static str> {
        owner(address.parse().unwrap())
    }

    #[test]
    fn known_addresses_have_an_owner() {
        assert_eq!(of("128.116.97.3"), Some("Roblox"));
        assert_eq!(of("8.8.8.8"), Some("Google"));
        assert_eq!(of("1.1.1.1"), Some("Cloudflare"));
        assert_eq!(of("2606:4700:4700::1111"), Some("Cloudflare"));
        // The same address in an IPv6 socket.
        assert_eq!(of("::ffff:1.1.1.1"), Some("Cloudflare"));
        // These are only for documentation.
        assert_eq!(of("203.0.113.7"), None);
        assert_eq!(of("2001:db8::1"), None);
    }

    #[test]
    fn near_addresses_are_told_apart() {
        for address in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            assert_eq!(of(address), Some("this computer"));
        }
        for address in ["192.168.1.20", "10.0.0.1", "fe80::1", "fd00::1"] {
            assert_eq!(of(address), Some("local network"));
        }
    }

    #[test]
    fn the_smallest_range_counts() {
        let ranges = read("# A comment\nBig\n10.0.0.0/8\n2001:db8::/32\nSmall One\n10.1.0.0/16\n");
        assert_eq!(ranges.len(), 3);
        assert_eq!(ranges[&("10.1.0.0".parse().unwrap(), 16)], "Small One");
        let inside = "10.1.2.3".parse().unwrap();
        assert_eq!(start(inside, 16), "10.1.0.0".parse::<IpAddr>().unwrap());
        assert_eq!(start(inside, 0), "0.0.0.0".parse::<IpAddr>().unwrap());
        assert_eq!(start(inside, 32), inside);
    }

    #[test]
    fn the_whole_list_is_valid() {
        let is_range = |line: &&str| line.contains('/') && !line.starts_with('#');
        assert_eq!(OWNERS.len(), LIST.lines().filter(is_range).count());
        for (&(address, length), owner) in OWNERS.iter() {
            assert!(!owner.is_empty());
            assert_eq!(start(address, length), address, "{address}/{length}");
        }
    }
}
