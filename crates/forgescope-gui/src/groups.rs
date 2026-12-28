//! Sorts what is open into groups for the map. Nothing in here draws anything.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::env;
use std::path::Path;

use forgescope_monitor::{Connection, Open};

/// Only the last ones of each group are kept.
const MOST_CLOSED: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Files,
    Servers,
}

/// What the members of a group have in common, in the order of the map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Folder(Folder),
    /// A company, this computer or the local network.
    Owner(&'static str),
    UnknownOwner,
    Udp,
    Listening,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Folder {
    Program,
    Data,
    User,
    Temporary,
    Windows,
    Other,
}

impl Kind {
    pub fn side(self) -> Side {
        match self {
            Self::Folder(_) => Side::Files,
            _ => Side::Servers,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Folder(Folder::Program) => "Program folder",
            Self::Folder(Folder::Data) => "App data",
            Self::Folder(Folder::User) => "User folder",
            Self::Folder(Folder::Temporary) => "Temporary files",
            Self::Folder(Folder::Windows) => "Windows",
            Self::Folder(Folder::Other) => "Other places",
            Self::Owner("this computer") => "This computer",
            Self::Owner("local network") => "Local network",
            Self::Owner(name) => name,
            Self::UnknownOwner => "Unknown owner",
            Self::Udp => "UDP",
            Self::Listening => "Waiting",
        }
    }

    pub fn explanation(self) -> &'static str {
        match self {
            Self::Folder(Folder::Program) => "Where the program itself is.",
            Self::Folder(Folder::Data) => "Where programs keep settings and data.",
            Self::Folder(Folder::User) => "Documents, downloads and other files of the user.",
            Self::Folder(Folder::Temporary) => "Files that are not needed for long.",
            Self::Folder(Folder::Windows) => "Files that belong to Windows.",
            Self::Folder(Folder::Other) => "All other files.",
            Self::Owner("this computer") => "Connections between programs on this computer.",
            Self::Owner("local network") => "Devices nearby, such as the router.",
            Self::Owner(_) => "The network is theirs. The service can belong to a customer.",
            Self::UnknownOwner => "ForgeScope only knows large companies.",
            Self::Udp => "Windows does not tell who is on the other side.",
            Self::Listening => "Ready for others to connect.",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Item {
    pub text: String,
    pub pid: u32,
}

#[derive(Debug, Default)]
pub struct Group {
    pub open: BTreeSet<Item>,
    /// With the time in seconds, oldest first.
    pub closed: VecDeque<(f64, Item)>,
    /// When something was opened or closed.
    pub changed: Option<f64>,
}

#[derive(Debug, Default)]
pub struct Groups {
    groups: BTreeMap<Kind, Group>,
    connections: bool,
    files: bool,
}

impl Groups {
    /// Groups stay when all of their members are closed.
    pub fn update(&mut self, time: f64, open: Open, folders: &Folders) {
        let was_followed = [self.files, self.connections];
        self.files = open.files.is_some();
        self.connections = open.connections.is_some();

        let mut now: BTreeMap<Kind, BTreeSet<Item>> = BTreeMap::new();
        for (pid, connection) in open.connections.unwrap_or_default() {
            let (kind, text) = sort(&connection);
            now.entry(kind).or_default().insert(Item { text, pid });
        }
        for (pid, file) in open.files.unwrap_or_default() {
            let kind = Kind::Folder(folders.find(&file.path));
            let text = file.describe();
            now.entry(kind).or_default().insert(Item { text, pid });
        }

        let (files, connections) = (self.files, self.connections);
        self.groups.retain(|kind, _| match kind.side() {
            Side::Files => files,
            Side::Servers => connections,
        });
        for kind in now.keys() {
            self.groups.entry(*kind).or_default();
        }
        for (kind, group) in &mut self.groups {
            let next = now.remove(kind).unwrap_or_default();
            // What was already open at the beginning is not a change.
            let is_first = !was_followed[kind.side() as usize];
            if next != group.open && !is_first {
                group.changed = Some(time);
            }
            let closed = group.open.difference(&next).cloned();
            group.closed.extend(closed.map(|item| (time, item)));
            let excess = group.closed.len().saturating_sub(MOST_CLOSED);
            group.closed.drain(..excess);
            group.open = next;
        }
    }

    pub fn is_followed(&self, side: Side) -> bool {
        match side {
            Side::Files => self.files,
            Side::Servers => self.connections,
        }
    }

    pub fn of(&self, side: Side) -> Vec<(Kind, &Group)> {
        let groups = self.groups.iter().map(|(kind, group)| (*kind, group));
        groups.filter(|(kind, _)| kind.side() == side).collect()
    }

    pub fn get(&self, kind: Kind) -> Option<&Group> {
        self.groups.get(&kind)
    }
}

/// The group of a connection, and what to say about it there.
fn sort(connection: &Connection) -> (Kind, String) {
    let Connection {
        protocol, local, ..
    } = connection;
    match (&connection.remote, connection.owner) {
        (Some(remote), owner) => (
            owner.map_or(Kind::UnknownOwner, Kind::Owner),
            format!("{protocol} to {remote} from {local}"),
        ),
        (None, _) if connection.state == "listening" => {
            (Kind::Listening, format!("{protocol} on {local}"))
        }
        (None, _) => (Kind::Udp, format!("{protocol} on {local}")),
    }
}

/// Where well-known folders are. The first that contains a file counts.
#[derive(Debug, Default)]
pub struct Folders(Vec<(String, Folder)>);

impl Folders {
    /// `program` is the path of the followed program.
    pub fn new(program: Option<&Path>) -> Self {
        let variable = |name: &str| env::var(name).ok();
        let below_user = |name: &str| variable("USERPROFILE").map(|user| format!(r"{user}\{name}"));
        let own = program.and_then(Path::parent);
        Self::from(vec![
            // Many programs of Windows are right in there.
            (variable("SystemRoot"), Folder::Windows),
            (
                own.map(|own| own.to_string_lossy().into_owned()),
                Folder::Program,
            ),
            (variable("TEMP"), Folder::Temporary),
            (below_user("AppData"), Folder::Data),
            (variable("ProgramData"), Folder::Data),
            (variable("USERPROFILE"), Folder::User),
        ])
    }

    fn from(folders: Vec<(Option<String>, Folder)>) -> Self {
        let folders = folders.into_iter().filter_map(|(path, folder)| {
            let path = path?.to_lowercase();
            let path = path.trim_end_matches('\\');
            // So that `C:\Win` does not contain `C:\Windows`.
            (!path.is_empty()).then(|| (format!(r"{path}\"), folder))
        });
        Self(folders.collect())
    }

    fn find(&self, path: &str) -> Folder {
        let path = path.to_lowercase();
        let mut folders = self.0.iter();
        let found = folders.find(|(folder, _)| path.starts_with(folder));
        found.map_or(Folder::Other, |(_, folder)| *folder)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection(remote: Option<&str>, owner: Option<&'static str>) -> Connection {
        Connection {
            protocol: "TCP",
            state: "connected",
            local: "192.168.1.20:50114".into(),
            remote: remote.map(str::to_owned),
            owner,
        }
    }

    fn open(connections: Vec<Connection>) -> Open {
        Open {
            connections: Some(connections.into_iter().map(|c| (7, c)).collect()),
            files: None,
        }
    }

    #[test]
    fn closed_connections_stay_in_their_group() {
        let folders = Folders::default();
        let mut groups = Groups::default();
        let roblox = || connection(Some("128.116.97.3:443"), Some("Roblox"));
        groups.update(0.0, open(vec![roblox()]), &folders);
        let kind = Kind::Owner("Roblox");
        assert_eq!(groups.get(kind).unwrap().open.len(), 1);
        assert_eq!(groups.get(kind).unwrap().changed, None);

        let other = connection(Some("203.0.113.7:443"), None);
        groups.update(1.0, open(vec![roblox(), other]), &folders);
        assert_eq!(groups.get(kind).unwrap().changed, None);
        let unknown = groups.get(Kind::UnknownOwner).unwrap();
        assert_eq!(unknown.changed, Some(1.0));

        groups.update(2.0, open(Vec::new()), &folders);
        let group = groups.get(kind).unwrap();
        assert!(group.open.is_empty());
        assert_eq!(group.changed, Some(2.0));
        assert_eq!(group.closed[0].0, 2.0);
        assert_eq!(group.closed[0].1.pid, 7);
        assert_eq!(groups.of(Side::Servers).len(), 2);
        assert!(groups.of(Side::Files).is_empty());

        // Nothing is known anymore if they are not followed.
        groups.update(3.0, Open::default(), &folders);
        assert!(groups.of(Side::Servers).is_empty());
        assert!(!groups.is_followed(Side::Servers));
    }

    #[test]
    fn a_group_does_not_grow_forever() {
        let folders = Folders::default();
        let mut groups = Groups::default();
        for port in 0..300 {
            let remote = format!("203.0.113.7:{port}");
            let connections = vec![connection(Some(&remote), None)];
            groups.update(f64::from(port), open(connections), &folders);
        }
        let group = groups.get(Kind::UnknownOwner).unwrap();
        assert_eq!(group.closed.len(), MOST_CLOSED);
        assert_eq!(group.closed.back().unwrap().0, 299.0);
    }

    #[test]
    fn files_belong_to_the_nearest_folder() {
        let folder = |path: &str, folder| (Some(path.to_owned()), folder);
        let folders = Folders::from(vec![
            folder(r"C:\Windows", Folder::Windows),
            folder(r"C:\Users\me\AppData\Local\Chat", Folder::Program),
            folder(r"C:\Users\me\AppData\Local\Temp\", Folder::Temporary),
            folder(r"C:\Users\me\AppData", Folder::Data),
            (None, Folder::Data),
            folder(r"C:\Users\me", Folder::User),
        ]);
        let find = |path: &str| folders.find(path);
        assert_eq!(find(r"c:\windows\Fonts\a.ttf"), Folder::Windows);
        assert_eq!(find(r"C:\Windows.old\a.dll"), Folder::Other);
        assert_eq!(
            find(r"C:\Users\me\AppData\Local\chat\a.pak"),
            Folder::Program
        );
        assert_eq!(find(r"C:\Users\me\AppData\Local\Temp\a"), Folder::Temporary);
        assert_eq!(find(r"C:\Users\me\AppData\Roaming\a.db"), Folder::Data);
        assert_eq!(find(r"C:\Users\me\a.txt"), Folder::User);
        assert_eq!(find(r"D:\a.txt"), Folder::Other);
    }
}
