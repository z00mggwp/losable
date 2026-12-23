//! Decides what is lost. Knows nothing about sockets.
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Modified,
    Added,
    Deleted,
}

pub struct Change {
    pub path: String,
    pub kind: Kind,
}

/// Files that were written into the container itself, by folder
#[derive(Debug, PartialEq)]
pub struct Folder {
    pub path: String,
    pub files: Vec<String>,
}

/// Written again at every start, or worth nothing
pub fn is_noise(path: &str) -> bool {
    const FOLDERS: [&str; 15] = [
        "/tmp/",
        "/var/tmp/",
        "/run/",
        "/var/run/",
        "/dev/",
        "/proc/",
        "/sys/",
        "/var/cache/",
        "/var/log/",
        "/root/.cache/",
        "/var/lib/apt/",
        "/var/lib/dpkg/",
        "/lib/apk/",
        "/usr/lib/apk/",
        "/etc/apk/",
    ];
    const FILES: [&str; 11] = [
        "/.dockerenv",
        "/etc/hosts",
        "/etc/hostname",
        "/etc/resolv.conf",
        "/etc/mtab",
        "/etc/ld.so.cache",
        "/etc/passwd",
        "/etc/passwd-",
        "/etc/group",
        "/etc/group-",
        "/etc/shadow",
    ];
    const HISTORY: [&str; 6] = [
        ".bash_history",
        ".ash_history",
        ".sh_history",
        ".python_history",
        ".psql_history",
        ".viminfo",
    ];
    let name = path.rsplit('/').next().unwrap_or("");
    FOLDERS.iter().any(|f| path.starts_with(f))
        || FILES.contains(&path)
        || HISTORY.contains(&name)
        || name == "docker-init"
        || path.contains("/__pycache__/")
        || path.contains("/.cache/")
        || name.ends_with(".pid")
        || name.ends_with(".sock")
        || name.ends_with(".pyc")
}

/// Somebody used the package manager in the running container
pub fn installed_by_hand(changes: &[Change]) -> bool {
    const LISTS: [&str; 5] = [
        "/var/lib/dpkg/status",
        "/lib/apk/db/installed",
        "/usr/lib/apk/db/installed",
        "/var/lib/rpm/rpmdb.sqlite",
        "/usr/lib/sysimage/rpm/rpmdb.sqlite",
    ];
    changes.iter().any(|c| c.kind != Kind::Deleted && LISTS.contains(&c.path.as_str()))
}

/// Where a package manager puts its files. When it was used, they say nothing more than that.
pub fn is_software(path: &str) -> bool {
    const FOLDERS: [&str; 9] = [
        "/usr/bin/",
        "/usr/sbin/",
        "/usr/lib/",
        "/usr/libexec/",
        "/usr/share/",
        "/usr/include/",
        "/lib/",
        "/bin/",
        "/sbin/",
    ];
    FOLDERS.iter().any(|f| path.starts_with(f))
}

fn parent(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) | None => "/",
        Some(i) => &path[..i],
    }
}

/// Everything that has nothing below it. Empty folders are still among them.
/// `mounts` are the places where a volume or a folder of the host lies.
pub fn folders(changes: &[Change], mounts: &[String], noise_too: bool) -> Vec<Folder> {
    let mut has_children: HashSet<&str> = HashSet::new();
    let mut added: HashSet<&str> = HashSet::new();
    for c in changes.iter().filter(|c| c.kind != Kind::Deleted) {
        let mut p = parent(&c.path);
        while p != "/" && has_children.insert(p) {
            p = parent(p);
        }
        if c.kind == Kind::Added {
            added.insert(&c.path);
        }
    }
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for c in changes {
        let path = c.path.as_str();
        if c.kind == Kind::Deleted || has_children.contains(path) || (!noise_too && is_noise(path)) {
            continue;
        }
        // A folder that was only made to put a volume there
        if mounts
            .iter()
            .any(|m| m == path || m.starts_with(&format!("{path}/")) || path.starts_with(&format!("{m}/")))
        {
            continue;
        }
        // The outermost folder that did not come with the image says best what this is
        let mut folder = parent(path);
        let mut up = folder;
        while up != "/" {
            if added.contains(up) && !holds_a_mount(up, mounts) {
                folder = up;
            }
            up = parent(up);
        }
        found.entry(folder.to_string()).or_default().push(path.to_string());
    }
    found.into_iter().map(|(path, files)| Folder { path, files }).collect()
}

fn holds_a_mount(folder: &str, mounts: &[String]) -> bool {
    mounts.iter().any(|m| m.starts_with(&format!("{folder}/")))
}

/// Docker gives a volume without a name 64 hexadecimal digits
pub fn is_anonymous(volume: &str) -> bool {
    volume.len() == 64 && volume.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A mount that is close to the right place, but not there: inside of it, or with almost the same name
pub fn near_miss<'a>(wanted: &str, mounts: &'a [String], look_inside: bool) -> Option<&'a String> {
    let similar = |m: &str| {
        let (a, b) = (&m[parent(m).len()..], &wanted[parent(wanted).len()..]);
        parent(m) == parent(wanted) && a.len() > 4 && b.len() > 4 && (a.starts_with(b) || b.starts_with(a) || typos(a, b) <= 2)
    };
    let inside = format!("{wanted}/");
    mounts.iter().find(|m| (look_inside && m.starts_with(&inside)) || similar(m))
}

/// How many letters have to change to make one word from the other
fn typos(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let new = (corner + (x != *y) as usize).min(row[j] + 1).min(row[j + 1] + 1);
            corner = row[j + 1];
            row[j + 1] = new;
        }
    }
    row[b.len()]
}

pub fn size(bytes: u64) -> String {
    let mut n = bytes as f64;
    for unit in ["B", "kB", "MB", "GB"] {
        if n < 999.5 {
            return if unit == "B" || n >= 9.95 {
                format!("{n:.0} {unit}")
            } else {
                format!("{n:.1} {unit}")
            };
        }
        n /= 1000.0;
    }
    format!("{n:.1} TB")
}

pub fn ago(seconds: i64) -> String {
    let (n, unit) = match seconds {
        s if s < 60 => return "just now".into(),
        s if s < 3600 => (s / 60, "minute"),
        s if s < 86400 => (s / 3600, "hour"),
        s => (s / 86400, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

/// For a shell, so that the command can be copied
pub fn quote(text: &str) -> String {
    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-:=@%+".contains(&b)) {
        return text.to_string();
    }
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Names in a container are chosen by whoever is in there. None of them may move the cursor.
pub fn printable(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { '?' } else { c }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changes(list: &[&str]) -> Vec<Change> {
        list.iter()
            .map(|l| {
                let kind = match &l[..1] {
                    "A" => Kind::Added,
                    "C" => Kind::Modified,
                    _ => Kind::Deleted,
                };
                Change {
                    path: l[2..].to_string(),
                    kind,
                }
            })
            .collect()
    }

    fn look(list: &[&str], mounts: &[&str]) -> Vec<(String, usize)> {
        let mounts: Vec<String> = mounts.iter().map(|m| m.to_string()).collect();
        folders(&changes(list), &mounts, false)
            .into_iter()
            .map(|f| (f.path, f.files.len()))
            .collect()
    }

    #[test]
    fn new_folder() {
        let list = [
            "C /srv",
            "A /srv/app",
            "A /srv/app/data",
            "A /srv/app/data/a",
            "A /srv/app/data/b",
            "A /srv/app/log.txt",
        ];
        assert_eq!(look(&list, &[]), [("/srv/app".to_string(), 3)]);
    }

    #[test]
    fn file_in_a_folder_of_the_image() {
        assert_eq!(
            look(&["C /opt", "C /opt/app", "C /opt/app/settings.json"], &[]),
            [("/opt/app".to_string(), 1)]
        );
        assert_eq!(look(&["A /dump.sql"], &[]), [("/".to_string(), 1)]);
    }

    #[test]
    fn places_for_volumes_are_not_data() {
        let list = ["C /srv", "A /srv/data", "A /srv/other", "A /srv/other/deep", "A /srv/file"];
        assert_eq!(look(&list, &["/srv/data", "/srv/other/deep"]), [("/srv".to_string(), 1)]);
    }

    #[test]
    fn a_folder_with_a_volume_inside_is_not_the_answer() {
        // Copying or mounting /srv/app would take the volume with it
        let list = ["C /srv", "A /srv/app", "A /srv/app/db", "A /srv/app/cfg", "A /srv/app/cfg/x"];
        assert_eq!(look(&list, &["/srv/app/db"]), [("/srv/app/cfg".to_string(), 1)]);
    }

    #[test]
    fn noise_and_deleted_files() {
        let list = [
            "C /etc",
            "C /etc/hosts",
            "A /tmp/x",
            "A /run/nginx.pid",
            "D /srv/gone",
            "C /var",
            "C /var/log",
            "A /var/log/x.log",
        ];
        assert_eq!(look(&list, &[]), []);
        assert!(!is_noise("/srv/tmp/x") && !is_noise("/tmpfiles"));
    }

    #[test]
    fn packages() {
        assert!(installed_by_hand(&changes(&["C /var/lib/dpkg/status"])));
        assert!(!installed_by_hand(&changes(&["A /srv/x"])));
        assert!(is_software("/usr/bin/curl") && !is_software("/usr/local/bin/mine") && !is_software("/library/x"));
    }

    #[test]
    fn names_of_volumes() {
        assert!(is_anonymous(&"0a".repeat(32)));
        assert!(!is_anonymous("shop_db") && !is_anonymous(&"g".repeat(64)));
    }

    #[test]
    fn almost_the_right_place() {
        let near = |wanted: &str, mount: &str, inside: bool| near_miss(wanted, &["/etc/x".to_string(), mount.to_string()], inside).is_some();
        assert!(near("/var/lib/postgresql", "/var/lib/postgresql/data", true));
        assert!(!near("/srv/app", "/srv/app/db", false));
        assert!(near("/var/lib/mysql", "/var/lib/mysqll", true) && near("/var/lib/mysql", "/var/lib/mysq", false));
        assert!(near("/var/lib/postgresql", "/var/lib/postgres", true));
        assert!(!near("/srv/notes/drafts", "/srv/notes/kept", true) && !near("/data", "/config", true) && !near("/srv/db", "/srv/dx", true));
        assert_eq!([typos("mysql", "mysqll"), typos("abc", "abc"), typos("", "ab"), typos("kitten", "sitting")], [1, 0, 2, 3]);
    }

    #[test]
    fn words() {
        assert_eq!(
            [size(0), size(999), size(1500), size(48_200_000), size(999_999)],
            ["0 B", "999 B", "1.5 kB", "48 MB", "1.0 MB"]
        );
        assert_eq!(
            [ago(5), ago(60), ago(7300), ago(200000)],
            ["just now", "1 minute ago", "2 hours ago", "2 days ago"]
        );
        assert_eq!(
            [quote("/a/b-1"), quote("/my data"), quote("it's")],
            ["/a/b-1", "'/my data'", "'it'\\''s'"]
        );
        assert_eq!(printable("a\x1b[2Jb\n"), "a?[2Jb?");
    }
}
