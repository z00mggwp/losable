mod docker;
mod look;

use docker::{seconds, Docker};
use look::{Change, Kind};
use serde_json::{json, Value};
use std::io::IsTerminal;
use std::process::exit;
use std::time::{SystemTime, UNIX_EPOCH};

const HELP: &str = "losable: which data do my containers lose when they are recreated?

  losable              look at all containers
  losable NAME...      look at these
  losable --all        also show caches, logs and temporary files
  losable --json       for other programs
  losable --version

It only reads. Exit code: 0 nothing to lose, 1 something to lose, 2 it did not work.";

/// Asking for the size of every file takes a while when there are very many
const MOST_FILES: usize = 5000;

struct Loss {
    path: String,
    bytes: u64,
    files: usize,
    counted_all: bool,
    newest: i64,
    /// The name of the volume, if it lies in one without a name
    volume: Option<String>,
    near: Option<String>,
}

struct Container {
    name: String,
    image: String,
    service: Option<String>,
    removed_when_stopped: bool,
    installed: bool,
    losses: Vec<Loss>,
}

impl Container {
    fn would_lose_something(&self) -> bool {
        self.installed || !self.losses.is_empty()
    }
}

fn main() {
    let (mut names, mut all, mut as_json) = (Vec::new(), false, false);
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--all" | "-a" => all = true,
            "--json" => as_json = true,
            "--help" | "-h" => return println!("{HELP}"),
            "--version" | "-V" => return println!("losable {}", env!("CARGO_PKG_VERSION")),
            a if a.starts_with('-') => fail(&format!("I don't know {a}. See losable --help")),
            _ => names.push(arg),
        }
    }
    let containers = look_at_all(&names, all).unwrap_or_else(|e| fail(&e));
    if as_json {
        println!("{:#}", to_json(&containers));
    } else {
        tell(&containers);
    }
    exit(containers.iter().any(Container::would_lose_something) as i32);
}

fn fail(why: &str) -> ! {
    eprintln!("losable: {why}");
    exit(2)
}

fn look_at_all(names: &[String], all: bool) -> Result<Vec<Container>, String> {
    let docker = Docker::find()?;
    let list = docker.get("/containers/json?all=1")?;
    let mut ids = Vec::new();
    for c in list.as_array().ok_or("Docker gave no list of containers.")? {
        let own: Vec<&str> = c["Names"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|n| n.as_str())
            .map(|n| n.trim_start_matches('/'))
            .collect();
        let id = c["Id"].as_str().unwrap_or("");
        if names.is_empty()
            || names
                .iter()
                .any(|n| own.contains(&n.as_str()) || (n.len() >= 4 && id.starts_with(n.as_str())))
        {
            ids.push(id.to_string());
        }
    }
    if ids.len() < names.len() {
        return Err("Not all of these containers exist. See docker ps -a".into());
    }
    let mut found = Vec::new();
    for id in ids {
        match look_at(&docker, &id, all) {
            Ok(c) => found.push(c),
            // It may be gone by now
            Err(e) if e.contains("No such container") => continue,
            Err(e) => return Err(e),
        }
    }
    add_sizes_of_volumes(&docker, &mut found)?;
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

fn look_at(docker: &Docker, id: &str, all: bool) -> Result<Container, String> {
    let info = docker.get(&format!("/containers/{id}/json"))?;
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    let mounts: Vec<(String, String, bool)> = info["Mounts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            (
                text(&m["Destination"]).trim_end_matches('/').to_string(),
                text(&m["Name"]),
                m["Type"] == "volume",
            )
        })
        .collect();
    let mut places: Vec<String> = mounts.iter().map(|m| m.0.clone()).collect();
    places.extend(info["HostConfig"]["Tmpfs"].as_object().into_iter().flat_map(|t| t.keys().cloned()));
    let on_purpose: Vec<String> = mounts
        .iter()
        .filter(|m| !(m.2 && look::is_anonymous(&m.1)))
        .map(|m| m.0.clone())
        .collect();

    let raw = docker.get(&format!("/containers/{id}/changes"))?;
    let changes: Vec<Change> = raw
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| Change {
            path: text(&c["Path"]),
            kind: match c["Kind"].as_u64() {
                Some(1) => Kind::Added,
                Some(2) => Kind::Deleted,
                _ => Kind::Modified,
            },
        })
        .collect();

    let installed = look::installed_by_hand(&changes);
    let changes: Vec<Change> = changes.into_iter().filter(|c| all || !installed || !look::is_software(&c.path)).collect();
    let started = info["State"]["StartedAt"].as_str().and_then(seconds).unwrap_or(0);
    let mut losses = Vec::new();
    let mut left = MOST_FILES;
    for folder in look::folders(&changes, &places, all) {
        let (mut bytes, mut files, mut newest) = (0, 0, 0);
        let looked = folder.files.len().min(left);
        left -= looked;
        for path in &folder.files[..looked] {
            let Some(stat) = docker.stat(id, path) else { continue };
            // The start script of the image writes its settings again in the next container
            let by_start = path.starts_with("/etc/") && (stat.modified - started).abs() <= 10;
            if stat.is_dir || (by_start && !all) {
                continue;
            }
            bytes += stat.size;
            files += 1;
            newest = newest.max(stat.modified);
        }
        let counted_all = looked == folder.files.len();
        if files > 0 || !counted_all {
            let near = look::near_miss(&folder.path, &on_purpose, false).cloned();
            losses.push(Loss {
                path: folder.path,
                bytes,
                files: files + folder.files.len() - looked,
                counted_all,
                newest,
                volume: None,
                near,
            });
        }
    }
    for (path, name, is_volume) in &mounts {
        if *is_volume && look::is_anonymous(name) {
            let near = look::near_miss(path, &on_purpose, true).cloned();
            losses.push(Loss {
                path: path.clone(),
                bytes: 0,
                files: 0,
                counted_all: true,
                newest: 0,
                volume: Some(name.clone()),
                near,
            });
        }
    }
    Ok(Container {
        name: text(&info["Name"]).trim_start_matches('/').to_string(),
        image: text(&info["Config"]["Image"]),
        service: info["Config"]["Labels"]["com.docker.compose.service"].as_str().map(String::from),
        removed_when_stopped: info["HostConfig"]["AutoRemove"] == true,
        installed,
        losses,
    })
}

/// Docker has to add up the files of all volumes for this, so only ask when it is needed
fn add_sizes_of_volumes(docker: &Docker, found: &mut [Container]) -> Result<(), String> {
    if !found.iter().any(|c| c.losses.iter().any(|l| l.volume.is_some())) {
        return Ok(());
    }
    let usage = docker.get("/system/df?type=volume")?;
    // Newer versions of Docker have a second name for the list
    let list = usage["Volumes"]
        .as_array()
        .or(usage["VolumeUsage"]["Items"].as_array())
        .cloned()
        .unwrap_or_default();
    for c in found.iter_mut() {
        for l in c.losses.iter_mut().filter(|l| l.volume.is_some()) {
            if let Some(v) = list.iter().find(|v| v["Name"].as_str() == l.volume.as_deref()) {
                l.bytes = v["UsageData"]["Size"].as_u64().unwrap_or(0);
            }
        }
        // An empty volume has nothing to lose
        c.losses.retain(|l| l.volume.is_none() || l.bytes > 0);
        c.losses.sort_by_key(|l| std::cmp::Reverse(l.bytes));
    }
    Ok(())
}

fn tell(containers: &[Container]) {
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let paint = |code: &str, text: &str| if color { format!("\x1b[{code}m{text}\x1b[0m") } else { text.to_string() };
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let bad: Vec<&Container> = containers.iter().filter(|c| c.would_lose_something()).collect();

    for c in &bad {
        println!("{}  {}", paint("1", &c.name), paint("2", &look::printable(&c.image)));
        for l in &c.losses {
            let what = match &l.volume {
                Some(v) => format!("in a volume without a name ({})", &v[..12]),
                None => format!(
                    "{}{} file{} in the container itself, newest {}",
                    if l.counted_all { "" } else { "up to " },
                    l.files,
                    if l.files == 1 { "" } else { "s" },
                    look::ago(now - l.newest)
                ),
            };
            let size = format!("{}{}", if l.counted_all { "" } else { ">" }, look::size(l.bytes));
            println!("  {}  {}", paint("33;1", &format!("{size:>7}")), look::printable(&l.path));
            println!("           {}", paint("2", &what));
            if let Some(near) = &l.near {
                println!(
                    "           You mounted {}, but the data is in {}.",
                    look::printable(near),
                    look::printable(&l.path)
                );
            }
        }
        if c.installed {
            println!("           Software was installed in the running container. That is gone too.");
        }
        if c.removed_when_stopped {
            println!(
                "           {}",
                paint("31;1", "It was started with --rm: all this is gone as soon as it stops.")
            );
        }
        for l in &c.losses {
            if l.path != "/" {
                println!("  save it  docker cp {}:{} .", c.name, look::quote(&look::printable(&l.path)));
            }
        }
        println!();
    }
    match (bad.len(), containers.len()) {
        (_, 0) => println!("There are no containers here."),
        (0, 1) => println!("Nothing to lose: everything that this container wrote is in a volume or on the host."),
        (0, n) => println!("Nothing to lose: everything that these {n} containers wrote is in a volume or on the host."),
        (b, n) => {
            println!(
                "{b} of {n} container{} would lose data when recreated, for example by an update.",
                if n == 1 { "" } else { "s" }
            );
            let paths = bad.iter().flat_map(|c| c.losses.iter().map(move |l| (c, l)));
            if let Some((c, l)) = paths.filter(|(_, l)| l.path != "/").max_by_key(|(_, l)| l.bytes) {
                println!("Save it first. Then give the path a volume with a name in your compose file:");
                println!("\n  services:\n    {}:\n      volumes:", c.service.as_ref().unwrap_or(&c.name));
                println!("        - data:{}\n  volumes:\n    data:", look::printable(&l.path));
            }
        }
    }
}

fn to_json(containers: &[Container]) -> Value {
    let list = |c: &Container| -> Vec<Value> {
        c.losses
            .iter()
            .map(|l| {
                json!({"path": l.path, "bytes": l.bytes, "files": if l.volume.is_some() { Value::Null } else { l.files.into() },
                       "complete": l.counted_all, "anonymous_volume": l.volume, "mounted_instead": l.near})
            })
            .collect()
    };
    containers
        .iter()
        .map(|c| {
            json!({"container": c.name, "image": c.image, "service": c.service, "removed_when_stopped": c.removed_when_stopped,
                   "software_installed": c.installed, "losable": list(c)})
        })
        .collect()
}
