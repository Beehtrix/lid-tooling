//! End-to-end: every `lidc check` finding is published as a diagnostic on
//! its file, open or not, and stays in step with saves, load errors and the
//! per-buffer producers.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(30);

fn frame(body: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let _ = write!(out, "Content-Length: {}\r\n\r\n", body.len());
    out.extend_from_slice(body.as_bytes());
    out
}

/// One framed message, or `None` at EOF.
fn read_framed_message<R: Read>(reader: &mut R) -> Option<String> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        if reader.read(&mut byte).ok()? == 0 {
            return None;
        }
        buf.push(byte[0]);
        if buf.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let headers = String::from_utf8_lossy(&buf).to_string();
    let length: usize = headers
        .lines()
        .find_map(|l| l.strip_prefix("Content-Length:").map(str::trim))?
        .parse()
        .ok()?;
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).ok()?;
    String::from_utf8(body).ok()
}

fn uri(path: &Path) -> String {
    tower_lsp::lsp_types::Url::from_file_path(path)
        .unwrap_or_else(|()| panic!("not an absolute path: {}", path.display()))
        .to_string()
}

/// A running server, with every message it sends parsed onto `rx`.
struct Session {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Value>,
    /// The last diagnostics published for each URI.
    latest: RefCell<HashMap<String, Vec<Value>>>,
    /// Every `lid/checkSummary` received, in order.
    summaries: RefCell<Vec<Value>>,
}

impl Session {
    /// Start the server and initialize it with `root` as the workspace.
    fn start(root: &Path) -> Self {
        Self::start_with(root, &Value::Null)
    }

    /// Like [`Self::start`], with `options` as `initializationOptions`.
    fn start_with(root: &Path, options: &Value) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_lid-lsp"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn lid-lsp");
        let stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            while let Some(msg) = read_framed_message(&mut stdout) {
                if tx.send(serde_json::from_str(&msg).unwrap()).is_err() {
                    break;
                }
            }
        });
        let mut s = Self {
            child,
            stdin,
            rx,
            latest: RefCell::new(HashMap::new()),
            summaries: RefCell::new(Vec::new()),
        };
        s.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"capabilities": {}, "rootUri": uri(root),
                "initializationOptions": options}}));
        // The server drops notifications that arrive before `initialize`
        // has been answered.
        loop {
            let msg = s.rx.recv_timeout(TIMEOUT).expect("initialize response");
            if msg["id"] == 1 {
                break;
            }
        }
        s.notify("initialized", &json!({}));
        s
    }

    fn send(&mut self, msg: &Value) {
        self.stdin.write_all(&frame(&msg.to_string())).unwrap();
        self.stdin.flush().unwrap();
    }

    fn notify(&mut self, method: &str, params: &Value) {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    /// Wait for a `publishDiagnostics` on `path` whose diagnostics satisfy
    /// `want`, and return them.
    fn wait_publish(&self, path: &Path, what: &str, want: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let target = uri(path);
        let deadline = Instant::now() + TIMEOUT;
        let mut last = None;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok(msg) = self.rx.recv_timeout(left) else {
                panic!("timeout waiting for {what} on {target}; last publish: {last:?}");
            };
            let Some(diags) = self.record(&msg) else {
                continue;
            };
            if msg["params"]["uri"] != target.as_str() {
                continue;
            }
            if want(&diags) {
                return diags;
            }
            last = Some(diags);
        }
    }

    /// Remember a `publishDiagnostics`, and return its diagnostics.
    fn record(&self, msg: &Value) -> Option<Vec<Value>> {
        if msg["method"] == "lid/checkSummary" {
            self.summaries.borrow_mut().push(msg["params"].clone());
            return None;
        }
        if msg["method"] != "textDocument/publishDiagnostics" {
            return None;
        }
        let diags = msg["params"]["diagnostics"].as_array()?.clone();
        let uri = msg["params"]["uri"].as_str()?.to_owned();
        self.latest.borrow_mut().insert(uri, diags.clone());
        Some(diags)
    }

    /// Like [`Self::wait_publish`], but satisfied by a publish already seen.
    fn wait_state(&self, path: &Path, what: &str, want: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let seen = self.latest.borrow().get(&uri(path)).cloned();
        if let Some(diags) = seen.filter(|d| want(d)) {
            return diags;
        }
        self.wait_publish(path, what, want)
    }

    /// Every `publishDiagnostics` on `path` within `window`.
    fn publishes_within(&self, path: &Path, window: Duration) -> usize {
        let target = uri(path);
        let deadline = Instant::now() + window;
        let mut n = 0;
        while let Ok(msg) = self
            .rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            if self.record(&msg).is_some() && msg["params"]["uri"] == target.as_str() {
                n += 1;
            }
        }
        n
    }

    /// Wait for a `lid/checkSummary` satisfying `want` that arrives after
    /// the `skip` summaries already seen, and return it.
    fn wait_summary(&self, skip: usize, what: &str, want: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let found = self
                .summaries
                .borrow()
                .iter()
                .skip(skip)
                .find(|v| want(v))
                .cloned();
            if let Some(v) = found {
                return v;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok(msg) = self.rx.recv_timeout(left) else {
                panic!(
                    "timeout waiting for a summary: {what}; got {:?}",
                    self.summaries.borrow()
                );
            };
            self.record(&msg);
        }
    }

    /// Wait for a `client/registerCapability` request registering `id`,
    /// and return that registration.
    fn wait_registration(&self, id: &str) -> Value {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok(msg) = self.rx.recv_timeout(left) else {
                panic!("timeout waiting for the registration of {id}");
            };
            if msg["method"] == "client/registerCapability"
                && let Some(reg) = msg["params"]["registrations"]
                    .as_array()
                    .and_then(|regs| regs.iter().find(|r| r["id"] == id))
            {
                return reg.clone();
            }
            self.record(&msg);
        }
    }

    /// Wait for the next `client/registerCapability` or
    /// `client/unregisterCapability` request about `id`, answer it, and
    /// return it. `None` when none arrives within `window`.
    fn next_watcher_request(&mut self, id: &str, window: Duration) -> Option<Value> {
        let deadline = Instant::now() + window;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let msg = self.rx.recv_timeout(left).ok()?;
            let list = match msg["method"].as_str() {
                Some("client/registerCapability") => "registrations",
                // Sic: the LSP spelling.
                Some("client/unregisterCapability") => "unregisterations",
                _ => {
                    self.record(&msg);
                    continue;
                }
            };
            // The server waits for the answer before it changes them again.
            self.send(&json!({"jsonrpc": "2.0", "id": msg["id"], "result": null}));
            let about = msg["params"][list]
                .as_array()
                .is_some_and(|regs| regs.iter().any(|r| r["id"] == id));
            if about {
                return Some(msg);
            }
        }
    }

    /// Drain messages for `window`, recording them.
    fn drain(&self, window: Duration) {
        let deadline = Instant::now() + window;
        while let Ok(msg) = self
            .rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            self.record(&msg);
        }
    }

    fn save(&mut self, path: &Path) {
        self.notify(
            "textDocument/didSave",
            &json!({"textDocument": {"uri": uri(path)}}),
        );
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn codes(diags: &[Value]) -> Vec<&str> {
    diags.iter().filter_map(|d| d["code"].as_str()).collect()
}

fn has(code: &str) -> impl Fn(&[Value]) -> bool + '_ {
    move |d| codes(d).contains(&code)
}

const CYCLIC_INDEX: &str = "\
schema_version: 2
arrows:
  a:
    status: MAPPED
    detail: a.md
    blocks: [b]
    blockedBy: [b]
  b:
    status: MAPPED
    detail: b.md
    blocks: [a]
    blockedBy: [a]
";

const ACYCLIC_INDEX: &str = "\
schema_version: 2
arrows:
  a:
    status: MAPPED
    detail: a.md
    blocks: [b]
    blockedBy: []
  b:
    status: MAPPED
    detail: b.md
    blocks: []
    blockedBy: [a]
";

/// Write the files of [`repo_with_problems`] under `root`.
fn write_problems(root: &Path) {
    fs::create_dir_all(root.join("docs/arrows")).unwrap();
    fs::write(root.join("docs/arrows/index.yaml"), CYCLIC_INDEX).unwrap();
    fs::write(
        root.join("docs/arrows/a.md"),
        "# Arrow: a\n\n## References\n\n### LLD\n- docs/intent/a/missing-design.md\n",
    )
    .unwrap();
    fs::write(
        root.join("docs/arrows/b.md"),
        "# Arrow: b\n\n## References\n",
    )
    .unwrap();
}

/// A repo whose index has a `blocks` cycle and whose arrow doc `a.md`
/// references a missing file.
fn repo_with_problems() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    write_problems(&root);
    (dir, root)
}

#[test]
fn findings_are_published_on_their_files_without_opening_them() {
    let (_dir, root) = repo_with_problems();
    let index = root.join("docs/arrows/index.yaml");
    let arrow = root.join("docs/arrows/a.md");
    let mut s = Session::start(&root);

    let diags = s.wait_publish(&index, "a dag finding", has("dag"));
    let dag = diags.iter().find(|d| d["code"] == "dag").unwrap();
    assert_eq!(dag["source"], "lid-lsp");
    s.wait_state(
        &arrow,
        "a reference-coherence finding",
        has("reference-coherence"),
    );

    // The cycle is fixed on disk: the index is republished without it.
    fs::write(&index, ACYCLIC_INDEX).unwrap();
    s.save(&index);
    s.wait_publish(&index, "the dag finding cleared", |d| !has("dag")(d));

    // The index no longer loads: one load error replaces every finding.
    fs::write(
        &index,
        ACYCLIC_INDEX.replacen("arrows:\n", "arrows: [a]\nunused:\n", 1),
    )
    .unwrap();
    s.save(&index);
    let diags = s.wait_publish(&index, "a load error", has("load"));
    assert_eq!(codes(&diags), vec!["load"], "{diags:?}");
    assert_eq!(diags[0]["severity"], 1);
    assert!(
        diags[0]["range"]["start"]["line"].as_u64().unwrap() > 0,
        "{diags:?}"
    );
    s.wait_state(&arrow, "the arrow doc cleared", <[Value]>::is_empty);
}

#[test]
fn an_open_buffer_owns_its_reverse_orphan_findings() {
    let (_dir, root) = repo_with_problems();
    let src = root.join("src/x.rs");
    fs::create_dir_all(src.parent().unwrap()).unwrap();
    let text = "// @spec UNKNOWN-1\n";
    fs::write(&src, text).unwrap();
    let mut s = Session::start(&root);

    // Closed: the full check's finding.
    s.wait_publish(&src, "the on-disk reverse orphan", has("reverse-orphan"));

    // Open: the buffer producer's, exactly once.
    s.notify(
        "textDocument/didOpen",
        &json!({"textDocument": {"uri": uri(&src), "languageId": "rust", "version": 1, "text": text}}),
    );
    let diags = s.wait_publish(&src, "the buffer reverse orphan", has("reverse-orphan"));
    assert_eq!(codes(&diags), vec!["reverse-orphan"], "{diags:?}");

    // Fixed in the buffer but not on disk: nothing, despite the full check.
    s.notify(
        "textDocument/didChange",
        &json!({"textDocument": {"uri": uri(&src), "version": 2}, "contentChanges": [{"text": "// fixed\n"}]}),
    );
    s.wait_publish(&src, "no diagnostics while edited", <[Value]>::is_empty);

    // Closed again: back to the saved file's finding.
    s.notify(
        "textDocument/didClose",
        &json!({"textDocument": {"uri": uri(&src)}}),
    );
    let diags = s.wait_publish(
        &src,
        "the on-disk reverse orphan again",
        has("reverse-orphan"),
    );
    assert_eq!(codes(&diags), vec!["reverse-orphan"], "{diags:?}");
}

#[test]
fn a_burst_of_saves_reloads_once() {
    let (_dir, root) = repo_with_problems();
    let index = root.join("docs/arrows/index.yaml");
    let mut s = Session::start(&root);
    s.wait_publish(&index, "the first load", has("dag"));
    // Let anything else from the first load go by.
    s.publishes_within(&index, Duration::from_millis(500));

    // All three at once, so a slow runner cannot spread them past the
    // debounce window.
    let save = json!({"jsonrpc": "2.0", "method": "textDocument/didSave",
        "params": {"textDocument": {"uri": uri(&index)}}})
    .to_string();
    let burst: Vec<u8> = (0..3).flat_map(|_| frame(&save)).collect();
    s.stdin.write_all(&burst).unwrap();
    s.stdin.flush().unwrap();
    assert_eq!(s.publishes_within(&index, Duration::from_millis(5000)), 1);
}

#[test]
fn files_are_published_as_the_client_spells_the_root() {
    // On macOS the temp dir is `/var/...`, which resolves to
    // `/private/var/...`; elsewhere both spellings may be the same.
    let dir = tempfile::tempdir().unwrap();
    let spelled = dir.path().to_path_buf();
    let resolved = fs::canonicalize(&spelled).unwrap();
    write_problems(&spelled);
    let index = spelled.join("docs/arrows/index.yaml");
    let mut s = Session::start(&spelled);

    s.wait_publish(
        &index,
        "a dag finding under the client's spelling",
        has("dag"),
    );

    // Open the arrow doc as the client spells it: it stays one file.
    let arrow = spelled.join("docs/arrows/a.md");
    let text = fs::read_to_string(&arrow).unwrap();
    s.notify(
        "textDocument/didOpen",
        &json!({"textDocument": {"uri": uri(&arrow), "languageId": "markdown", "version": 1, "text": text}}),
    );
    s.wait_state(
        &arrow,
        "the arrow doc's finding",
        has("reference-coherence"),
    );
    s.publishes_within(&arrow, Duration::from_millis(500));
    if resolved != spelled {
        let latest = s.latest.borrow();
        let stray: Vec<&String> = latest
            .keys()
            .filter(|u| u.starts_with(&uri(&resolved)))
            .collect();
        assert!(
            stray.is_empty(),
            "published under the resolved root: {stray:?}"
        );
    }
}

#[test]
fn an_edit_during_a_reload_is_not_overwritten_by_the_reload() {
    let (_dir, root) = repo_with_problems();
    // Enough files that each reload takes a while, so edits land inside one.
    for i in 0..300 {
        let file = root.join(format!("src/gen/f{i}.rs"));
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, format!("// @spec GEN-{i}\nfn f{i}() {{}}\n")).unwrap();
    }
    let src = root.join("src/x.rs");
    let broken = "// @spec UNKNOWN-1\n";
    fs::write(&src, broken).unwrap();
    let mut s = Session::start(&root);
    s.notify(
        "textDocument/didOpen",
        &json!({"textDocument": {"uri": uri(&src), "languageId": "rust", "version": 1, "text": broken}}),
    );
    s.wait_state(&src, "the buffer reverse orphan", has("reverse-orphan"));

    // Save, then edit at a range of delays around the reload debounce, so
    // some edits arrive while a reload is reading the buffers.
    let mut version = 1;
    let mut text = broken;
    for delay_ms in (250..450).step_by(10) {
        s.save(&src);
        s.publishes_within(&src, Duration::from_millis(delay_ms));
        version += 1;
        text = if text == broken { "// fixed\n" } else { broken };
        s.notify(
            "textDocument/didChange",
            &json!({"textDocument": {"uri": uri(&src), "version": version}, "contentChanges": [{"text": text}]}),
        );
    }
    s.publishes_within(&src, Duration::from_secs(2));

    let latest = s
        .latest
        .borrow()
        .get(&uri(&src))
        .cloned()
        .unwrap_or_default();
    let want_orphan = text == broken;
    assert_eq!(
        has("reverse-orphan")(&latest),
        want_orphan,
        "the last publish does not match the last edit ({text:?}): {latest:?}"
    );
}

fn opt_in() -> Value {
    json!({"checkSummary": true})
}

/// The per-file entry of `summary` for `path`.
fn file_entry<'a>(summary: &'a Value, path: &Path) -> Option<&'a Value> {
    summary["files"]
        .as_array()?
        .iter()
        .find(|f| f["uri"] == uri(path).as_str())
}

#[test]
fn the_check_summary_follows_saves_and_load_errors() {
    let (_dir, root) = repo_with_problems();
    let index = root.join("docs/arrows/index.yaml");
    let arrow = root.join("docs/arrows/a.md");
    let mut s = Session::start_with(&root, &opt_in());

    let first = s.wait_summary(0, "the startup check", |v| v["status"] == "checked");
    // The totals are the sum of the per-file counts, and both broken files are listed.
    for key in ["errors", "warnings", "infos"] {
        let sum: u64 = first["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f[key].as_u64().unwrap())
            .sum();
        assert_eq!(first[key].as_u64().unwrap(), sum, "{key}: {first}");
    }
    let index_errors = file_entry(&first, &index).expect("index.yaml listed")["errors"]
        .as_u64()
        .unwrap();
    assert!(index_errors > 0, "{first}");
    assert!(file_entry(&first, &arrow).is_some(), "{first}");
    assert!(first.get("message").is_none(), "{first}");
    // It comes after the diagnostics it counts.
    assert!(s.latest.borrow().contains_key(&uri(&index)));

    // The cycle is fixed on disk: the index's errors drop.
    let seen = s.summaries.borrow().len();
    fs::write(&index, ACYCLIC_INDEX).unwrap();
    s.save(&index);
    let fixed = s.wait_summary(seen, "the cycle fixed", |v| {
        file_entry(v, &index).map_or(0, |f| f["errors"].as_u64().unwrap()) < index_errors
    });
    assert_eq!(fixed["status"], "checked");

    // The index no longer loads.
    let seen = s.summaries.borrow().len();
    fs::write(
        &index,
        ACYCLIC_INDEX.replacen("arrows:\n", "arrows: [a]\nunused:\n", 1),
    )
    .unwrap();
    s.save(&index);
    let broken = s.wait_summary(seen, "a load error", |v| v["status"] == "loadError");
    assert_eq!(broken["errors"], 1, "{broken}");
    assert_eq!(broken["warnings"], 0, "{broken}");
    assert!(!broken["message"].as_str().unwrap().is_empty(), "{broken}");
    assert!(file_entry(&broken, &index).is_some(), "{broken}");
}

#[test]
fn no_summary_is_sent_without_the_opt_in() {
    let (_dir, root) = repo_with_problems();
    let index = root.join("docs/arrows/index.yaml");
    let mut s = Session::start(&root);
    s.wait_publish(&index, "a dag finding", has("dag"));
    fs::write(&index, ACYCLIC_INDEX).unwrap();
    s.save(&index);
    s.wait_publish(&index, "the dag finding cleared", |d| !has("dag")(d));
    s.drain(Duration::from_millis(500));
    assert!(
        s.summaries.borrow().is_empty(),
        "{:?}",
        s.summaries.borrow()
    );
}

#[test]
fn a_repo_that_fails_to_load_at_startup_shows_the_load_error() {
    let (_dir, root) = repo_with_problems();
    let index = root.join("docs/arrows/index.yaml");
    fs::write(
        &index,
        ACYCLIC_INDEX.replacen("arrows:\n", "arrows: [a]\nunused:\n", 1),
    )
    .unwrap();
    let s = Session::start(&root);
    let diags = s.wait_publish(&index, "the startup load error", has("load"));
    assert_eq!(codes(&diags), vec!["load"], "{diags:?}");
}

#[test]
fn a_workspace_without_an_index_is_no_project() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let s = Session::start_with(&root, &opt_in());
    let v = s.wait_summary(0, "no project", |v| v["status"] == "noProject");
    assert_eq!(
        v,
        json!({"status": "noProject", "errors": 0, "warnings": 0, "infos": 0, "files": []})
    );
}

#[test]
fn an_unchanged_summary_is_not_resent() {
    let (_dir, root) = repo_with_problems();
    let index = root.join("docs/arrows/index.yaml");
    let mut s = Session::start_with(&root, &opt_in());
    let first = s.wait_summary(0, "the startup check", |v| v["status"] == "checked");
    let seen = s.summaries.borrow().len();

    // A save that changes nothing reloads to the same result.
    s.save(&index);
    s.drain(Duration::from_millis(1500));
    // A save that changes the result: its summary must be the next one.
    fs::write(&index, ACYCLIC_INDEX).unwrap();
    s.save(&index);
    let next = s.wait_summary(seen, "the cycle fixed", |v| *v != first);
    assert_eq!(
        s.summaries.borrow()[seen],
        next,
        "an unchanged summary was resent: {:?}",
        s.summaries.borrow()
    );
}

#[test]
fn deleting_the_index_sends_no_project() {
    let (_dir, root) = repo_with_problems();
    let index = root.join("docs/arrows/index.yaml");
    let mut s = Session::start_with(&root, &opt_in());
    s.wait_summary(0, "the startup check", |v| v["status"] == "checked");
    let seen = s.summaries.borrow().len();

    fs::remove_file(&index).unwrap();
    s.save(&index);
    let v = s.wait_summary(seen, "no project", |v| v["status"] != "checked");
    assert_eq!(
        v,
        json!({"status": "noProject", "errors": 0, "warnings": 0, "infos": 0, "files": []})
    );
}

#[test]
fn a_clean_repo_gets_a_summary_too() {
    // The first discovery of a repo without findings stores the same empty
    // map it started from; the summary must be sent anyway.
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(root.join("docs/arrows")).unwrap();
    fs::write(
        root.join("docs/arrows/index.yaml"),
        "schema_version: 2\narrows: {}\n",
    )
    .unwrap();
    let s = Session::start_with(&root, &opt_in());
    let v = s.wait_summary(0, "a clean check", |v| v["status"] == "checked");
    assert_eq!(
        v,
        json!({"status": "checked", "errors": 0, "warnings": 0, "infos": 0, "files": []})
    );
}

#[test]
fn an_unreadable_baseline_is_an_error_on_its_setting() {
    // `lidc check` stops on it; the editor shows every finding, and says why.
    let (_dir, root) = repo_with_problems();
    let index = root.join("docs/arrows/index.yaml");
    fs::write(
        &index,
        format!("{CYCLIC_INDEX}settings:\n  fail_on: error\n  baseline: missing.json\n"),
    )
    .unwrap();
    let s = Session::start(&root);
    let diags = s.wait_publish(&index, "a schema error", has("schema"));
    let schema = diags.iter().find(|d| d["code"] == "schema").unwrap();
    assert_eq!(schema["severity"], 1);
    assert!(
        schema["message"].as_str().unwrap().contains("missing.json"),
        "{schema:?}"
    );
    let baseline_line = CYCLIC_INDEX.lines().count() + 2;
    assert_eq!(
        schema["range"]["start"]["line"],
        u64::try_from(baseline_line).unwrap(),
        "{schema:?}"
    );
    // Every finding is still shown.
    assert!(has("dag")(&diags), "{diags:?}");
}

#[test]
fn the_files_settings_results_and_base_read_are_watched() {
    // Re-running the tests or moving the base revision changes no watched
    // source file; the server asks to be told about those files too.
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(root.join("docs/arrows")).unwrap();
    fs::create_dir_all(root.join("reports")).unwrap();
    fs::write(root.join("reports/junit.xml"), "<testsuite name=\"t\"/>\n").unwrap();
    fs::write(
        root.join("docs/arrows/index.yaml"),
        "schema_version: 2\narrows: {}\nsettings:\n  results: [reports/*.xml]\n  base: HEAD\n",
    )
    .unwrap();
    let s = Session::start(&root);
    let reg = s.wait_registration("lid-evidence-watcher");
    assert_eq!(reg["method"], "workspace/didChangeWatchedFiles");
    let globs: Vec<&str> = reg["registerOptions"]["watchers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["globPattern"].as_str().unwrap())
        .collect();
    assert_eq!(
        globs,
        [
            "**/reports/*.xml",
            "**/.git/HEAD",
            "**/.git/refs/**",
            "**/.git/packed-refs"
        ]
    );
}

/// The globs of a `client/registerCapability` request's first registration.
fn registered_globs(msg: &Value) -> Vec<String> {
    msg["params"]["registrations"][0]["registerOptions"]["watchers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["globPattern"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn changing_the_settings_replaces_the_evidence_watchers() {
    const ID: &str = "lid-evidence-watcher";
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(root.join("docs/arrows")).unwrap();
    let index = root.join("docs/arrows/index.yaml");
    let with_results =
        |p: &str| format!("schema_version: 2\narrows: {{}}\nsettings:\n  results: [{p}]\n");
    fs::write(&index, with_results("reports/*.xml")).unwrap();
    let mut s = Session::start(&root);
    let first = s.next_watcher_request(ID, TIMEOUT).expect("a registration");
    assert_eq!(first["method"], "client/registerCapability");
    assert_eq!(registered_globs(&first), ["**/reports/*.xml"]);

    fs::write(&index, with_results("out/*.xml")).unwrap();
    s.notify(
        "workspace/didChangeWatchedFiles",
        &json!({"changes": [{"uri": uri(&index), "type": 2}]}),
    );
    let gone = s
        .next_watcher_request(ID, TIMEOUT)
        .expect("an unregistration");
    assert_eq!(gone["method"], "client/unregisterCapability", "{gone}");
    let again = s.next_watcher_request(ID, TIMEOUT).expect("a registration");
    assert_eq!(again["method"], "client/registerCapability", "{again}");
    assert_eq!(registered_globs(&again), ["**/out/*.xml"]);

    // A reload that leaves the settings alone asks nothing.
    let unrelated = root.join("notes.md");
    fs::write(&unrelated, "# notes\n").unwrap();
    s.save(&unrelated);
    let none = s.next_watcher_request(ID, Duration::from_secs(2));
    assert!(none.is_none(), "{none:?}");

    // Nothing left to watch: unregistered, not registered again.
    fs::write(&index, "schema_version: 2\narrows: {}\n").unwrap();
    s.save(&index);
    let gone = s
        .next_watcher_request(ID, TIMEOUT)
        .expect("an unregistration");
    assert_eq!(gone["method"], "client/unregisterCapability", "{gone}");
    let none = s.next_watcher_request(ID, Duration::from_secs(2));
    assert!(none.is_none(), "{none:?}");
}

/// Run git in `dir`, ignoring a repository the environment names (git
/// sets `GIT_DIR` in hooks).
#[cfg(unix)]
fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_COMMON_DIR")
        .arg("-C")
        .arg(dir)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

// Unix paths.
#[cfg(unix)]
#[test]
fn the_refs_of_a_checkout_whose_git_dir_is_elsewhere_are_watched() {
    // In a linked worktree or a submodule `.git` is a file and HEAD and
    // the refs sit outside the workspace, where `**/.git/HEAD` matches
    // nothing.
    let dir = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(dir.path()).unwrap();
    let (work, store) = (top.join("work"), top.join("store"));
    let separate = format!("--separate-git-dir={}", store.display());
    git(&top, &["init", "-q", &separate, work.to_str().unwrap()]);
    assert!(work.join(".git").is_file());
    fs::create_dir_all(work.join("docs/arrows")).unwrap();
    fs::write(
        work.join("docs/arrows/index.yaml"),
        "schema_version: 2\narrows: {}\nsettings:\n  base: HEAD\n",
    )
    .unwrap();
    let s = Session::start(&work);
    let reg = s.wait_registration("lid-evidence-watcher");
    let globs: Vec<&str> = reg["registerOptions"]["watchers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["globPattern"].as_str().unwrap())
        .collect();
    let store = store.to_str().unwrap();
    assert_eq!(
        globs,
        [
            format!("{store}/HEAD"),
            format!("{store}/refs/**"),
            format!("{store}/packed-refs")
        ]
    );
}

// @spec CORE-016
#[test]
fn completion_never_offers_an_id_below_the_recorded_high_water_mark() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(root.join("docs/arrows/auth")).unwrap();
    fs::create_dir_all(root.join("docs/intent/auth")).unwrap();
    fs::write(
        root.join("docs/arrows/index.yaml"),
        "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth/overview.md\n",
    )
    .unwrap();
    fs::write(root.join("docs/arrows/auth/overview.md"), "# auth\n").unwrap();
    let specs = root.join("docs/intent/auth/auth-specs.md");
    let saved = "---\nprefix: AUTH\nnext: 9\n---\n\n# auth\n\n- [ ] **AUTH-001**: The system shall log in.\n";
    fs::write(&specs, saved).unwrap();

    let mut s = Session::start_with(&root, &opt_in());
    s.wait_summary(0, "the project loaded", |v| v["status"] == "checked");
    let text = format!("{saved}- [ ] **");
    let line = text.lines().count() - 1;
    s.notify(
        "textDocument/didOpen",
        &json!({"textDocument": {"uri": uri(&specs), "languageId": "markdown", "version": 1, "text": text}}),
    );
    s.send(
        &json!({"jsonrpc": "2.0", "id": 2, "method": "textDocument/completion",
        "params": {"textDocument": {"uri": uri(&specs)},
            "position": {"line": line, "character": "- [ ] **".len()}}}),
    );

    let deadline = Instant::now() + TIMEOUT;
    let result = loop {
        let msg =
            s.rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("completion response");
        if msg["id"] == 2 {
            break msg["result"].clone();
        }
    };
    let items = result
        .as_array()
        .or_else(|| result["items"].as_array())
        .cloned()
        .unwrap_or_default();
    let labels: Vec<&str> = items.iter().filter_map(|i| i["label"].as_str()).collect();
    assert!(labels.contains(&"AUTH-009"), "{labels:?}");
    assert!(!labels.contains(&"AUTH-002"), "{labels:?}");
}

/// A project with one stamped spec, AUTH-001, cited above `fn a` in
/// `tests/a.rs`.
fn stamped_project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let w = |rel: &str, text: &str| {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    };
    w(
        "docs/arrows/index.yaml",
        "schema_version: 2\narrows:\n  auth:\n    status: MAPPED\n    detail: auth.md\n",
    );
    w(
        "docs/arrows/auth.md",
        "# auth\n\n## References\n\n### EARS\n- docs/intent/auth/auth-specs.md\n",
    );
    w(
        "docs/intent/auth/auth-specs.md",
        "# auth\n\n- [x] **AUTH-001**: The system shall log in.\n",
    );
    w(
        "tests/a.rs",
        "// @spec AUTH-001\n#[test]\nfn a() {\n    assert!(true);\n}\n",
    );
    let repo = lid_core::LidRepo::discover(&root).unwrap();
    lid_core::stamp::stamp(&repo, None, "ok").unwrap();
    (dir, root)
}

// @spec XS-013
#[test]
fn staleness_follows_unsaved_buffers() {
    let (_dir, root) = stamped_project();
    let specs = root.join("docs/intent/auth/auth-specs.md");
    let test = root.join("tests/a.rs");
    let saved = fs::read_to_string(&test).unwrap();
    let mut s = Session::start(&root);
    s.drain(Duration::from_millis(500));

    // The cited block edited, not saved: the spec shows as stale.
    s.notify(
        "textDocument/didOpen",
        &json!({"textDocument": {"uri": uri(&test), "languageId": "rust", "version": 1, "text": saved}}),
    );
    s.notify(
        "textDocument/didChange",
        &json!({"textDocument": {"uri": uri(&test), "version": 2}, "contentChanges": [{"text": saved.replace("assert!(true)", "assert!(false)")}]}),
    );
    s.wait_publish(
        &specs,
        "a staleness warning from the edited buffer",
        has("staleness"),
    );

    // Undone: it clears, still unsaved.
    s.notify(
        "textDocument/didChange",
        &json!({"textDocument": {"uri": uri(&test), "version": 3}, "contentChanges": [{"text": saved.clone()}]}),
    );
    s.wait_publish(&specs, "the warning cleared", |d| !has("staleness")(d));

    // Edited again, then closed without saving: back to the file on disk.
    s.notify(
        "textDocument/didChange",
        &json!({"textDocument": {"uri": uri(&test), "version": 4}, "contentChanges": [{"text": saved.replace("assert!(true)", "assert!(false)")}]}),
    );
    s.wait_publish(&specs, "stale again", has("staleness"));
    s.notify(
        "textDocument/didClose",
        &json!({"textDocument": {"uri": uri(&test)}}),
    );
    s.wait_publish(&specs, "fresh once the test buffer closed", |d| {
        !has("staleness")(d)
    });

    // The spec's own text edited in its open buffer.
    let spec_text = fs::read_to_string(&specs).unwrap();
    s.notify(
        "textDocument/didOpen",
        &json!({"textDocument": {"uri": uri(&specs), "languageId": "markdown", "version": 1, "text": spec_text}}),
    );
    s.notify(
        "textDocument/didChange",
        &json!({"textDocument": {"uri": uri(&specs), "version": 2}, "contentChanges": [{"text": spec_text.replace("log in", "log in quickly")}]}),
    );
    s.wait_publish(
        &specs,
        "a staleness warning on the edited spec",
        has("staleness"),
    );

    // Closed without saving: back to the files on disk, which are fresh.
    s.notify(
        "textDocument/didClose",
        &json!({"textDocument": {"uri": uri(&specs)}}),
    );
    s.wait_publish(&specs, "fresh again once closed", |d| !has("staleness")(d));
}

#[test]
fn a_failed_load_shows_no_staleness_from_buffers() {
    let (_dir, root) = stamped_project();
    let index = root.join("docs/arrows/index.yaml");
    let specs = root.join("docs/intent/auth/auth-specs.md");
    let test = root.join("tests/a.rs");
    let saved = fs::read_to_string(&test).unwrap();
    let mut s = Session::start(&root);
    s.drain(Duration::from_millis(500));

    let good = fs::read_to_string(&index).unwrap();
    fs::write(
        &index,
        good.replacen("arrows:\n", "arrows: [a]\nunused:\n", 1),
    )
    .unwrap();
    s.save(&index);
    s.wait_publish(&index, "the load error", has("load"));

    // The cited block edited while the project fails to load: the one load
    // error stands for every finding, so the spec gets no staleness.
    s.notify(
        "textDocument/didOpen",
        &json!({"textDocument": {"uri": uri(&test), "languageId": "rust", "version": 1,
            "text": saved.replace("assert!(true)", "assert!(false)")}}),
    );
    // The edited file is published after every file its edit moved.
    s.wait_publish(&test, "the edited test file", |_| true);
    let target = uri(&specs);
    let deadline = Instant::now() + Duration::from_millis(500);
    while let Ok(msg) =
        s.rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        if let Some(diags) = s.record(&msg)
            && msg["params"]["uri"] == target.as_str()
        {
            assert!(!has("staleness")(&diags), "{diags:?}");
        }
    }
    let latest = s.latest.borrow().get(&target).cloned().unwrap_or_default();
    assert!(!has("staleness")(&latest), "{latest:?}");
}

#[test]
fn an_unsaved_new_test_file_counts_on_a_symlinked_root() {
    let (dir, _root) = stamped_project();
    // As the client spells it: on macOS the temp folder is under the
    // `/var` symlink, while the server resolves the root to `/private/var`.
    let spelled = dir.path();
    let specs = spelled.join("docs/intent/auth/auth-specs.md");
    let new_test = spelled.join("tests/b.rs");
    let mut s = Session::start(spelled);
    s.drain(Duration::from_millis(500));
    s.notify(
        "textDocument/didOpen",
        &json!({"textDocument": {"uri": uri(&new_test), "languageId": "rust", "version": 1,
            "text": "// @spec AUTH-001\n#[test]\nfn b() {}\n"}}),
    );
    s.wait_publish(
        &specs,
        "a staleness warning from the new file",
        has("staleness"),
    );
}

/// Whether a watcher glob of the forms the server registers (`**/*.ext` or
/// `**/name`) matches the file `name`.
fn glob_matches(glob: &str, name: &str) -> bool {
    let tail = glob.strip_prefix("**/").unwrap_or(glob);
    tail.strip_prefix('*')
        .map_or(tail == name, |suffix| name.ends_with(suffix))
}

#[test]
fn the_settings_baseline_file_is_watched() {
    let (_dir, root) = repo_with_problems();
    let s = Session::start(&root);
    let deadline = Instant::now() + TIMEOUT;
    let registration = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let msg = s.rx.recv_timeout(left).expect("a watcher registration");
        if msg["method"] == "client/registerCapability" {
            break msg;
        }
    };
    let globs: Vec<&str> =
        registration["params"]["registrations"][0]["registerOptions"]["watchers"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|w| w["globPattern"].as_str())
            .collect();
    assert!(
        globs.iter().any(|g| glob_matches(g, "lid-baseline.json")),
        "a baseline rewritten by `lidc check --write-baseline` is not watched: {globs:?}"
    );
}
