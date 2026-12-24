use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

const MAX_FRAME_LEN: usize = 256 * 1024 * 1024;
const WELCOME_TIMEOUT: Duration = Duration::from_secs(5);

type Reply = Result<Value, String>;
type Callback = Box<dyn FnOnce(Reply) + Send + 'static>;

struct Request {
    id: u64,
    op: Value,
}

struct Running {
    child: Child,
    outgoing: mpsc::Sender<Request>,
    next_id: u64,
    pending: HashMap<u64, Callback>,
}

type Connection = Mutex<Result<Running, String>>;

pub(super) struct Host {
    pid: u32,
    connection: Arc<Connection>,
}

impl Host {
    pub(super) fn shared() -> Result<Arc<Self>, String> {
        // Keep the engine (and its shared website data store) alive between browser tabs.
        static SHARED: Mutex<Option<Arc<Host>>> = Mutex::new(None);
        let mut shared = SHARED.lock();
        if let Some(host) = shared.as_ref()
            && host.connection.lock().is_ok()
        {
            return Ok(Arc::clone(host));
        }

        let executable = executable()?;
        let data_dir = dirs::data_dir()
            .ok_or("Cannot locate Emu's application data directory")?
            .join("term-emu/abkit");
        let host = Arc::new(Self::start(&executable, &data_dir)?);
        *shared = Some(Arc::clone(&host));
        Ok(host)
    }

    pub(super) fn pid(&self) -> u32 {
        self.pid
    }

    fn start(executable: &Path, data_dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(data_dir).map_err(|error| {
            format!(
                "Cannot create ABKit data directory {}: {error}",
                data_dir.display()
            )
        })?;
        let mut child = Command::new(executable)
            .env_remove("TERMEMU_BRIDGE_TOKEN")
            .env_remove("TERM_EMU_BROWSER_TOKEN")
            .arg("--data-dir")
            .arg(data_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| format!("Cannot start ABHost at {}: {error}", executable.display()))?;
        let stdin = child.stdin.take().expect("piped ABHost stdin");
        let stdout = child.stdout.take().expect("piped ABHost stdout");
        let pid = child.id();
        let (outgoing, requests) = mpsc::channel();
        let host = Self {
            pid,
            connection: Arc::new(Mutex::new(Ok(Running {
                child,
                outgoing,
                next_id: 1,
                pending: HashMap::new(),
            }))),
        };
        let (welcome, ready) = mpsc::channel();
        let connection = Arc::clone(&host.connection);
        thread::Builder::new()
            .name("abhost-reader".into())
            .spawn(move || {
                if let Err(error) = read_replies(&connection, BufReader::new(stdout), welcome) {
                    disconnect(&connection, error);
                }
            })
            .map_err(|error| format!("Cannot start ABHost reader: {error}"))?;
        let connection = Arc::clone(&host.connection);
        thread::Builder::new()
            .name("abhost-writer".into())
            .spawn(move || {
                if let Err(error) = write_requests(&connection, stdin, requests, ready) {
                    disconnect(&connection, error);
                }
            })
            .map_err(|error| format!("Cannot start ABHost writer: {error}"))?;
        Ok(host)
    }

    pub(super) fn request(&self, op: Value, callback: impl FnOnce(Reply) + Send + 'static) {
        self.enqueue(op, Some(Box::new(callback)));
    }

    pub(super) fn send(&self, op: Value) {
        self.enqueue(op, None);
    }

    fn enqueue(&self, op: Value, callback: Option<Callback>) {
        let error = match &mut *self.connection.lock() {
            Ok(running) => {
                let id = running.next_id;
                running.next_id += 1;
                // The reader uses the same lock, so it cannot see the reply before we register it.
                if running.outgoing.send(Request { id, op }).is_ok() {
                    if let Some(callback) = callback {
                        running.pending.insert(id, callback);
                    }
                    return;
                }
                "ABHost request stream closed".into()
            }
            Err(error) => error.clone(),
        };
        if let Some(callback) = callback {
            callback(Err(error));
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        disconnect(&self.connection, "ABHost connection closed".into());
    }
}

fn executable() -> Result<PathBuf, String> {
    let path = match std::env::var_os("TERMEMU_ABHOST") {
        Some(path) => PathBuf::from(path),
        None => dirs::home_dir()
            .ok_or("Cannot locate the ABKit installation; set TERMEMU_ABHOST")?
            .join(".o2/lib/abkit/ABHost"),
    };
    // Tern can move the installation symlink during a session. Keep helpers on the same build.
    path.canonicalize()
        .map_err(|error| format!("Cannot locate ABHost at {}: {error}", path.display()))
}

fn write_requests(
    connection: &Connection,
    mut stdin: impl Write,
    requests: mpsc::Receiver<Request>,
    ready: mpsc::Receiver<()>,
) -> Result<(), String> {
    let mut frame = Vec::new();
    encode(&mut frame, &json!({"hello": {"clipboard": "system"}}))?;
    stdin.write_all(&frame).map_err(write_error)?;
    match ready.recv_timeout(WELCOME_TIMEOUT) {
        Ok(()) => {}
        // The reader reports the actual handshake error and tears down the connection.
        Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        Err(mpsc::RecvTimeoutError::Timeout) => return Err("ABHost did not send welcome".into()),
    }

    for Request { id, op } in requests {
        let mut envelope = json!({"id": id, "browser": null});
        envelope["browser"] = op;
        match encode(&mut frame, &envelope) {
            Ok(()) => stdin.write_all(&frame).map_err(write_error)?,
            Err(error) => complete(connection, id, Err(error)),
        }
    }
    Ok(())
}

fn write_error(error: std::io::Error) -> String {
    format!("Cannot write ABHost frame: {error}")
}

fn encode(frame: &mut Vec<u8>, value: &Value) -> Result<(), String> {
    frame.clear();
    frame.extend_from_slice(&[0; 4]);
    serde_json::to_writer(&mut *frame, value)
        .map_err(|error| format!("Cannot encode ABHost frame: {error}"))?;
    let len = frame.len() - 4;
    if len > MAX_FRAME_LEN {
        return Err(format!("ABHost request frame is too large ({len} bytes)"));
    }
    frame[..4].copy_from_slice(&(len as u32).to_le_bytes());
    Ok(())
}

fn read_replies(
    connection: &Connection,
    mut stdout: impl Read,
    welcome: mpsc::Sender<()>,
) -> Result<(), String> {
    let mut payload = Vec::new();
    let hello = read_frame(&mut stdout, &mut payload)?;
    let ops = hello["welcome"]["ops"]
        .as_array()
        .ok_or("Expected ABHost welcome frame")?;
    for capability in ["systemClipboard", "present"] {
        if !ops.iter().any(|op| op.as_str() == Some(capability)) {
            return Err(format!(
                "ABHost does not support {capability}; update ABKit"
            ));
        }
    }
    if welcome.send(()).is_err() {
        return Ok(());
    }
    drop(welcome);

    loop {
        let mut envelope = read_frame(&mut stdout, &mut payload)?;
        let id = envelope["id"]
            .as_u64()
            .ok_or("ABHost reply has no request ID")?;
        let reply = envelope["browser"]
            .as_object_mut()
            .ok_or("ABHost reply has no browser result")?;
        let result = if let Some(value) = reply.remove("ok") {
            Ok(value)
        } else if let Some(error) = reply.get("error") {
            let kind = error["kind"].as_str().unwrap_or("failed");
            let message = error["message"].as_str().unwrap_or("Unknown ABHost error");
            Err(format!("{kind}: {message}"))
        } else {
            return Err("ABHost reply has no success or error result".into());
        };
        complete(connection, id, result);
    }
}

fn read_frame(stdout: &mut impl Read, payload: &mut Vec<u8>) -> Result<Value, String> {
    let mut header = [0; 4];
    stdout.read_exact(&mut header).map_err(|error| {
        if error.kind() == std::io::ErrorKind::UnexpectedEof {
            "ABHost closed its reply stream".into()
        } else {
            format!("Cannot read ABHost frame header: {error}")
        }
    })?;
    let len = u32::from_le_bytes(header) as usize;
    if !(1..=MAX_FRAME_LEN).contains(&len) {
        return Err(format!("Invalid ABHost frame length ({len} bytes)"));
    }
    payload.resize(len, 0);
    stdout
        .read_exact(payload)
        .map_err(|error| format!("Cannot read ABHost frame payload: {error}"))?;
    serde_json::from_slice(payload).map_err(|error| format!("Invalid ABHost JSON frame: {error}"))
}

fn complete(connection: &Connection, id: u64, result: Reply) {
    let callback = connection
        .lock()
        .as_mut()
        .ok()
        .and_then(|running| running.pending.remove(&id));
    if let Some(callback) = callback {
        callback(result);
    } else if let Err(error) = result {
        tracing::debug!(id, %error, "ABHost operation failed");
    }
}

fn disconnect(connection: &Connection, error: String) {
    let Running {
        mut child,
        outgoing,
        pending,
        ..
    } = {
        let mut connection = connection.lock();
        if connection.is_err() {
            return;
        }
        std::mem::replace(&mut *connection, Err(error.clone())).expect("running ABHost")
    };
    drop(outgoing);
    let _ = child.kill();
    let _ = child.wait();
    for (_, callback) in pending {
        callback(Err(error.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempProfile(PathBuf);

    impl Drop for TempProfile {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    #[ignore = "requires a compatible installed ABHost"]
    fn installed_abhost_smoke() {
        let executable = executable().expect("install ABKit or set TERMEMU_ABHOST");
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let data_dir =
            std::env::temp_dir().join(format!("term-emu-abhost-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&data_dir).unwrap();
        let profile = TempProfile(data_dir);
        let host = Host::start(&executable, &profile.0).unwrap();
        let queue = |op| {
            let (reply, response) = mpsc::channel();
            host.request(op, move |result| {
                let _ = reply.send(result);
            });
            response
        };
        let receive = |response: mpsc::Receiver<Reply>| {
            response
                .recv_timeout(Duration::from_secs(5))
                .expect("ABHost reply")
        };

        let opened = receive(queue(json!({
            "op": "open", "url": "about:blank", "width": 360, "height": 240, "profile": "emu-smoke"
        })))
        .unwrap();
        let block = opened["block"].as_u64().expect("ABHost block ID");
        let state = receive(queue(json!({"op": "state", "block": block}))).unwrap();
        assert_eq!(state["url"], "about:blank");
        assert_eq!(state["width"], 360);
        assert_eq!(state["height"], 240);
        receive(queue(json!({
            "op": "goto", "block": block, "url": "data:text/html,<title>Emu</title><p>Test</p>"
        })))
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let state = receive(queue(json!({"op":"state", "block":block}))).unwrap();
            if state["title"] == "Emu" && state["loading"] == false {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "page did not load: {state}"
            );
            thread::sleep(Duration::from_millis(25));
        }
        let value = receive(queue(json!({
            "op":"eval", "block":block, "function":"() => document.querySelector('p').textContent"
        })))
        .unwrap();
        assert_eq!(value["value"], "Test");
        let image = receive(queue(
            json!({"op":"capture", "block":block, "format":"png"}),
        ))
        .unwrap();
        assert!(image["data"].as_str().unwrap().starts_with("iVBORw0KGgo"));
        assert_eq!(image["width"], 360);
        assert_eq!(image["height"], 240);

        // This earlier request cannot complete until close, but later requests should still reply.
        let events =
            queue(json!({"op": "events", "block": block, "wait": true, "after": u32::MAX}));
        let state = receive(queue(json!({"op":"state", "block":block}))).unwrap();
        assert_eq!(state["title"], "Emu");
        assert_eq!(events.try_recv(), Err(mpsc::TryRecvError::Empty));
        receive(queue(json!({"op": "close", "block": block}))).unwrap();
        assert!(receive(events).unwrap_err().starts_with("not_found:"));
    }
}
