//! Talks to Docker through its socket. Only ever reads.
use serde_json::Value;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub struct Docker {
    socket: PathBuf,
}

pub struct Stat {
    pub size: u64,
    pub is_dir: bool,
    pub modified: i64,
}

impl Docker {
    pub fn find() -> Result<Docker, String> {
        if let Ok(host) = std::env::var("DOCKER_HOST") {
            return match host.strip_prefix("unix://") {
                Some(path) => Ok(Docker { socket: path.into() }),
                None => Err(format!(
                    "DOCKER_HOST is {host}. losable can only use a unix:// socket: run it on the machine with the containers."
                )),
            };
        }
        let mut places = vec![PathBuf::from("/var/run/docker.sock")];
        if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
            places.push(Path::new(&dir).join("docker.sock"));
        }
        if let Ok(home) = std::env::var("HOME") {
            places.push(Path::new(&home).join(".docker/run/docker.sock"));
        }
        match places.iter().find(|p| p.exists()) {
            Some(p) => Ok(Docker { socket: p.clone() }),
            None => Err("Docker is not running here: there is no /var/run/docker.sock.".into()),
        }
    }

    /// HTTP 1.0, so that the answer comes in one piece and ends with the connection
    fn ask(&self, method: &str, path: &str) -> Result<(u16, String, Vec<u8>), String> {
        let mut stream = UnixStream::connect(&self.socket).map_err(|e| match e.kind() {
            std::io::ErrorKind::PermissionDenied => format!("You may not use {}. Try it with sudo.", self.socket.display()),
            _ => format!("Docker does not answer at {}: {e}", self.socket.display()),
        })?;
        let broken = |e: std::io::Error| format!("The connection to Docker broke: {e}");
        stream.set_read_timeout(Some(Duration::from_secs(120))).map_err(broken)?;
        write!(stream, "{method} {path} HTTP/1.0\r\nHost: docker\r\n\r\n").map_err(broken)?;
        let mut all = Vec::new();
        stream.read_to_end(&mut all).map_err(broken)?;
        let end = all
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or("Docker gave an answer without a header.")?;
        let header = String::from_utf8_lossy(&all[..end]).into_owned();
        let status = header
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or("Docker gave an answer without a status.")?;
        Ok((status, header, all.split_off(end + 4)))
    }

    pub fn get(&self, path: &str) -> Result<Value, String> {
        let (status, _, body) = self.ask("GET", path)?;
        let value: Value = serde_json::from_slice(&body).map_err(|e| format!("Docker's answer to {path} is not JSON: {e}"))?;
        if status >= 400 {
            return Err(value["message"].as_str().unwrap_or("Docker refused").to_string());
        }
        Ok(value)
    }

    /// Size and time of a file in a container, also when that is stopped
    pub fn stat(&self, container: &str, path: &str) -> Option<Stat> {
        let (status, header, _) = self.ask("HEAD", &format!("/containers/{container}/archive?path={}", escape(path))).ok()?;
        if status != 200 {
            return None;
        }
        let line = header
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("x-docker-container-path-stat:"))?;
        let v: Value = serde_json::from_slice(&base64(line.split_once(':')?.1.trim())).ok()?;
        Some(Stat {
            size: v["size"].as_u64().unwrap_or(0),
            is_dir: v["mode"].as_u64().unwrap_or(0) & (1 << 31) != 0,
            modified: v["mtime"].as_str().and_then(seconds).unwrap_or(0),
        })
    }
}

fn escape(path: &str) -> String {
    path.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'.' | b'-' | b'_' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn base64(text: &str) -> Vec<u8> {
    let (mut out, mut bits, mut have) = (Vec::new(), 0u32, 0);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        bits = bits << 6 | v as u32;
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
        }
    }
    out
}

/// 2026-12-23T08:15:30.5+03:00 as seconds since 1970
pub fn seconds(text: &str) -> Option<i64> {
    let n = |a: usize, b: usize| text.get(a..b)?.parse::<i64>().ok();
    let (y, m, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    // Howard Hinnant's days_from_civil
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468;
    let mut t = days * 86400 + n(11, 13)? * 3600 + n(14, 16)? * 60 + n(17, 19)?;
    let rest = &text[19..];
    if let Some(i) = rest.find(['+', '-']) {
        let zone = &rest[i + 1..];
        let offset = zone.get(0..2)?.parse::<i64>().ok()? * 3600 + zone.get(3..5)?.parse::<i64>().ok()? * 60;
        t -= if rest.as_bytes()[i] == b'+' { offset } else { -offset };
    }
    Some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(seconds("2024-02-29T12:00:00.123456789Z"), Some(1709208000));
        assert_eq!(seconds("2024-02-29T15:00:00.1+03:00"), Some(1709208000));
        assert_eq!(seconds("2024-02-29T06:30:00-05:30"), Some(1709208000));
        assert_eq!(seconds("soon"), None);
    }

    #[test]
    fn words() {
        assert_eq!(base64("eyJzaXplIjo1fQ=="), b"{\"size\":5}");
        assert_eq!(escape("/srv/a b/ü"), "/srv/a%20b/%C3%BC");
    }
}
