//! `lid-lsp` as a subprocess: the workspace diagnostics it publishes after
//! its first check, collected until `lid/checkSummary` arrives.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use url::Url;

use crate::norm::{Bag, bag, rel};

const TIMEOUT: Duration = Duration::from_secs(30);

fn frame(body: &str) -> Vec<u8> {
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

fn read_framed<R: Read>(r: &mut R) -> Option<String> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        if r.read(&mut byte).ok()? == 0 {
            return None;
        }
        buf.push(byte[0]);
    }
    let len: usize = String::from_utf8_lossy(&buf)
        .lines()
        .find_map(|l| {
            l.strip_prefix("Content-Length:")
                .map(|v| v.trim().to_owned())
        })?
        .parse()
        .ok()?;
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).ok()?;
    String::from_utf8(body).ok()
}

/// The `file://` URI of an absolute path, percent-encoded.
pub fn uri(path: &Path) -> String {
    Url::from_file_path(path)
        .unwrap_or_else(|()| panic!("not an absolute path: {}", path.display()))
        .to_string()
}

/// The path a `file://` URI names: [`uri`] reversed.
fn path_of(u: &str) -> String {
    Url::parse(u)
        .ok()
        .and_then(|u| u.to_file_path().ok())
        .map_or_else(|| u.to_owned(), |p| p.to_string_lossy().into_owned())
}

pub struct Published {
    pub diagnostics: Bag,
    pub summary: Value,
    /// The last diagnostics published per file URI, as sent.
    pub raw: HashMap<String, Vec<Value>>,
}

pub fn findings(root: &Path) -> Published {
    let root = root.canonicalize().unwrap();
    let mut child = Command::new(super::bin("lid-lsp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn lid-lsp");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel::<Value>();
    std::thread::spawn(move || {
        while let Some(m) = read_framed(&mut stdout) {
            if tx.send(serde_json::from_str(&m).unwrap()).is_err() {
                break;
            }
        }
    });
    let mut send = |v: &Value| {
        stdin.write_all(&frame(&v.to_string())).unwrap();
        stdin.flush().unwrap();
    };
    send(&json!({"jsonrpc":"2.0","id":1,"method":"initialize",
        "params":{"capabilities":{},"rootUri":uri(&root),"initializationOptions":{"checkSummary":true}}}));
    let deadline = Instant::now() + TIMEOUT;
    let mut latest: HashMap<String, Vec<Value>> = HashMap::new();
    let mut summary = Value::Null;
    let mut initialized = false;
    while summary.is_null() {
        let left = deadline.saturating_duration_since(Instant::now());
        let msg = rx
            .recv_timeout(left)
            .expect("lid-lsp: no checkSummary before timeout");
        if !initialized && msg["id"] == 1 {
            send(&json!({"jsonrpc":"2.0","method":"initialized","params":{}}));
            initialized = true;
        }
        match msg["method"].as_str() {
            Some("textDocument/publishDiagnostics") => {
                let u = msg["params"]["uri"].as_str().unwrap().to_owned();
                latest.insert(u, msg["params"]["diagnostics"].as_array().unwrap().clone());
            }
            Some("lid/checkSummary") => summary = msg["params"].clone(),
            _ => {}
        }
    }
    // Diagnostics may trail the summary by a moment.
    while let Ok(msg) = rx.recv_timeout(Duration::from_millis(300)) {
        if msg["method"] == "textDocument/publishDiagnostics" {
            let u = msg["params"]["uri"].as_str().unwrap().to_owned();
            latest.insert(u, msg["params"]["diagnostics"].as_array().unwrap().clone());
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    let sev = |n: u64| match n {
        1 => "error",
        2 => "warning",
        3 => "info",
        _ => "hint",
    };
    let diagnostics = bag(latest.iter().flat_map(|(u, ds)| {
        let path = path_of(u);
        let root = root.clone();
        ds.iter()
            .filter(|d| d["source"] == "lid-lsp")
            .map(move |d| {
                (
                    d["code"].as_str().unwrap_or_default().to_owned(),
                    sev(d["severity"].as_u64().unwrap_or(0)).to_owned(),
                    Some(rel(&root, &path)),
                    d["range"]["start"]["line"]
                        .as_u64()
                        .map(|l| usize::try_from(l).unwrap() + 1),
                )
            })
            .collect::<Vec<_>>()
    }));
    Published {
        diagnostics,
        summary,
        raw: latest,
    }
}

#[cfg(test)]
mod tests {
    use super::{path_of, uri};
    use std::path::Path;

    #[test]
    fn uri_of_a_plain_absolute_path() {
        assert_eq!(uri(Path::new("/x/y")), "file:///x/y");
        assert_eq!(path_of("file:///x/y"), "/x/y");
    }

    #[test]
    fn uri_percent_encodes_and_path_of_decodes() {
        assert_eq!(uri(Path::new("/a b/c")), "file:///a%20b/c");
        for p in ["/a b/c", "/x/#y/%z"] {
            assert_eq!(path_of(&uri(Path::new(p))), p);
        }
    }

    #[cfg(unix)]
    #[test]
    fn path_of_keeps_the_root_of_a_dir_that_looks_like_a_drive() {
        assert_eq!(path_of("file:///a:b/x"), "/a:b/x");
    }

    #[cfg(windows)]
    #[test]
    fn uri_round_trips_a_canonical_temp_dir() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let u = uri(&root);
        assert!(u.starts_with("file:///"), "{u}");
        assert!(!u.contains('?'), "{u}");
        assert!(Path::new(&path_of(&u)).ends_with(root.file_name().unwrap()));
    }
}
