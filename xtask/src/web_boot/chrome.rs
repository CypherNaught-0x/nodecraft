//! Headless Chrome over its DevTools protocol (<https://chromedevtools.github.io/devtools-protocol/>):
//! JSON messages on a WebSocket of this machine.

use base64::Engine as _;
use serde_json::{Value, json};
use std::net::{Ipv4Addr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

pub const WIDTH: i32 = 1280;
pub const HEIGHT: i32 = 800;

/// How long Chrome may take to start.
const LAUNCH: Duration = Duration::from_secs(60);
/// How long one answer may take: compiling the app holds the page's thread for a while.
const ANSWER: Duration = Duration::from_secs(120);
/// Between two looks at the page.
const POLL: Duration = Duration::from_millis(250);

/// A tab: the target, and the session its messages carry.
pub struct Page {
    target: String,
    session: String,
}

pub struct Element {
    pub classes: String,
    pub text: String,
}

pub struct Chrome {
    pub version: String,
    child: Child,
    socket: WebSocket<TcpStream>,
    last_id: u64,
    /// Everything Chrome said that wasn't an answer, oldest first.
    events: Vec<Value>,
    /// Removed when this drops, after Chrome has gone.
    _profile: tempfile::TempDir,
}

/// `CHROME`, or Chrome or Chromium where each platform installs it.
fn executable() -> Result<PathBuf, String> {
    if let Some(chosen) = std::env::var_os("CHROME") {
        return Ok(PathBuf::from(chosen));
    }
    let mut candidates: Vec<PathBuf> =
        vec!["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome".into(), "/Applications/Chromium.app/Contents/MacOS/Chromium".into()];
    for folder in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"].into_iter().filter_map(std::env::var_os) {
        candidates.push(Path::new(&folder).join("Google/Chrome/Application/chrome.exe"));
    }
    for folder in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        candidates.extend(["google-chrome", "google-chrome-stable", "chromium", "chromium-browser"].map(|name| folder.join(name)));
    }
    candidates.into_iter().find(|candidate| candidate.is_file()).ok_or_else(|| "Chrome isn't installed; install it, or set CHROME to a Chromium".into())
}

fn text(value: &Value, pointer: &str) -> String {
    value.pointer(pointer).and_then(Value::as_str).unwrap_or_default().to_owned()
}

impl Chrome {
    pub fn launch() -> Result<Self, String> {
        let executable = executable()?;
        let profile = tempfile::tempdir().map_err(|e| format!("can't make a profile folder for Chrome: {e}"))?;
        let log = profile.path().join("stderr.txt");
        let stderr = std::fs::File::create(&log).map_err(|e| format!("can't write {}: {e}", log.display()))?;
        let mut command = Command::new(&executable);
        command.arg(format!("--user-data-dir={}", profile.path().display())).arg(format!("--window-size={WIDTH},{HEIGHT}")).args([
            "--headless=new",
            "--remote-debugging-port=0",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-extensions",
            "--disable-sync",
            "--hide-scrollbars",
            "--force-device-scale-factor=1",
            // Never the person's keychain.
            "--password-store=basic",
            "--use-mock-keychain",
            // WebGL drawn in software, as on a CI machine without a GPU, so that every machine
            // checks the same thing.
            "--use-angle=swiftshader",
            "--enable-unsafe-swiftshader",
            // Only this machine's own server answers.
            "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
        ]);
        // CI's containers and runners may not allow Chrome's sandbox, and the only page is ours.
        if cfg!(target_os = "linux") && std::env::var_os("CI").is_some() {
            command.args(["--no-sandbox", "--disable-dev-shm-usage"]);
        }
        let mut child = command
            .arg("about:blank")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr)
            .spawn()
            .map_err(|e| format!("can't start {}: {e}", executable.display()))?;
        match connect(&mut child, profile.path()) {
            Ok(socket) => {
                let mut chrome = Self { version: String::new(), child, socket, last_id: 0, events: Vec::new(), _profile: profile };
                chrome.version = text(&chrome.call(None, "Browser.getVersion", json!({}))?, "/product");
                Ok(chrome)
            }
            Err(why) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(format!("{} didn't start: {why}\n{}", executable.display(), std::fs::read_to_string(&log).unwrap_or_default()))
            }
        }
    }

    fn send(&mut self, page: Option<&Page>, method: &str, params: Value) -> Result<u64, String> {
        self.last_id += 1;
        let mut message = json!({"id": self.last_id, "method": method, "params": params});
        if let (Some(page), Some(message)) = (page, message.as_object_mut()) {
            message.insert("sessionId".into(), page.session.clone().into());
        }
        self.socket.send(Message::text(message.to_string())).map_err(|e| format!("lost Chrome at {method}: {e}"))?;
        Ok(self.last_id)
    }

    /// The next message, or `None` when none comes for a moment.
    fn receive(&mut self) -> Result<Option<Value>, String> {
        match self.socket.read() {
            Ok(Message::Text(message)) => serde_json::from_str(message.as_str()).map(Some).map_err(|e| format!("Chrome sent bad JSON: {e}")),
            Ok(_) => Ok(None),
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => Ok(None),
            Err(e) => Err(format!("lost Chrome: {e}")),
        }
    }

    /// Asks Chrome, or `page`, and waits for the answer.
    pub fn call(&mut self, page: Option<&Page>, method: &str, params: Value) -> Result<Value, String> {
        let id = self.send(page, method, params)?;
        let until = Instant::now() + ANSWER;
        while Instant::now() < until {
            let Some(mut message) = self.receive()? else { continue };
            if message.get("id").and_then(Value::as_u64) == Some(id) {
                return match message.get("error") {
                    Some(error) => Err(format!("Chrome refused {method}: {error}")),
                    None => Ok(message.get_mut("result").map(Value::take).unwrap_or_default()),
                };
            }
            self.events.push(message);
        }
        Err(format!("the page didn't answer {method} within {} s", ANSWER.as_secs()))
    }

    /// Listens for `time`.
    pub fn wait(&mut self, time: Duration) -> Result<(), String> {
        let until = Instant::now() + time;
        while Instant::now() < until {
            if let Some(message) = self.receive()? {
                self.events.push(message);
            }
        }
        Ok(())
    }

    /// Looks until `found` finds something, for at most `limit`.
    pub fn until<T>(&mut self, limit: Duration, mut found: impl FnMut(&mut Self) -> Result<Option<T>, String>) -> Result<Option<T>, String> {
        let until = Instant::now() + limit;
        loop {
            if let Some(found) = found(self)? {
                return Ok(Some(found));
            }
            if Instant::now() >= until {
                return Ok(None);
            }
            self.wait(POLL)?;
        }
    }

    /// Opens an empty tab and starts listening to it.
    pub fn open(&mut self) -> Result<Page, String> {
        let target = text(&self.call(None, "Target.createTarget", json!({"url": "about:blank"}))?, "/targetId");
        let session = text(&self.call(None, "Target.attachToTarget", json!({"targetId": target, "flatten": true}))?, "/sessionId");
        let page = Page { target, session };
        for domain in ["Runtime", "Log", "Page", "Inspector", "DOM"] {
            self.call(Some(&page), &format!("{domain}.enable"), json!({}))?;
        }
        let size = json!({"width": WIDTH, "height": HEIGHT, "deviceScaleFactor": 1, "mobile": false});
        self.call(Some(&page), "Emulation.setDeviceMetricsOverride", size)?;
        Ok(page)
    }

    pub fn navigate(&mut self, page: &Page, url: &str) -> Result<(), String> {
        let answer = self.call(Some(page), "Page.navigate", json!({"url": url}))?;
        match answer.get("errorText").and_then(Value::as_str) {
            Some(why) => Err(format!("can't open {url}: {why}")),
            None => Ok(()),
        }
    }

    /// The first element `selector` matches: its classes and its text.
    pub fn element(&mut self, page: &Page, selector: &str) -> Result<Option<Element>, String> {
        let document = self.call(Some(page), "DOM.getDocument", json!({"depth": 0}))?;
        let root = document.pointer("/root/nodeId").cloned().unwrap_or_default();
        // The document can be replaced between the two questions; the next look finds the new one.
        let Ok(found) = self.call(Some(page), "DOM.querySelector", json!({"nodeId": root, "selector": selector})) else { return Ok(None) };
        let id = found.get("nodeId").and_then(Value::as_u64).unwrap_or_default();
        if id == 0 {
            return Ok(None);
        }
        let Ok(node) = self.call(Some(page), "DOM.describeNode", json!({"nodeId": id, "depth": 1})) else { return Ok(None) };
        Ok(node.get("node").map(element))
    }

    /// The tab as a PNG.
    pub fn screenshot(&mut self, page: &Page) -> Result<Vec<u8>, String> {
        let answer = self.call(Some(page), "Page.captureScreenshot", json!({"format": "png"}))?;
        base64::engine::general_purpose::STANDARD.decode(text(&answer, "/data")).map_err(|e| format!("can't read Chrome's screenshot: {e}"))
    }

    /// A pointer event (`mouseMoved`, `mousePressed` or `mouseReleased`); `clicks` is 0 for a move.
    pub fn pointer(&mut self, page: &Page, kind: &str, x: i32, y: i32, clicks: i32) -> Result<(), String> {
        let button = if clicks > 0 { "left" } else { "none" };
        self.call(Some(page), "Input.dispatchMouseEvent", json!({"type": kind, "x": x, "y": y, "button": button, "clickCount": clicks})).map(|_| ())
    }

    pub fn type_text(&mut self, page: &Page, text: &str) -> Result<(), String> {
        self.call(Some(page), "Input.insertText", json!({"text": text})).map(|_| ())
    }

    pub fn press_enter(&mut self, page: &Page) -> Result<(), String> {
        for kind in ["rawKeyDown", "keyUp"] {
            self.call(Some(page), "Input.dispatchKeyEvent", json!({"type": kind, "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13}))?;
        }
        Ok(())
    }

    /// Kills the tab's process, as a crash would, and closes what is left of it.
    pub fn crash(&mut self, page: &Page, limit: Duration) -> Result<(), String> {
        // Never answered: the process that would is gone.
        self.send(Some(page), "Page.crash", json!({}))?;
        let gone = self.until(limit, |chrome| Ok(chrome.heard(page).any(crashed).then_some(())))?;
        gone.ok_or("the tab didn't crash when told to")?;
        self.call(None, "Target.closeTarget", json!({"targetId": page.target})).map(|_| ())
    }

    fn heard<'a>(&'a self, page: &'a Page) -> impl Iterator<Item = &'a Value> {
        self.events.iter().filter(|event| event.get("sessionId").and_then(Value::as_str) == Some(&page.session))
    }

    /// The errors `page` has reported.
    pub fn problems(&self, page: &Page) -> Vec<String> {
        self.heard(page).filter_map(problem).collect()
    }

    /// Whether `page` has logged a line holding `words`.
    pub fn logged(&self, page: &Page, words: &str) -> bool {
        self.heard(page).filter_map(line).any(|line| line.contains(words))
    }

    /// Every line any tab logged.
    pub fn console(&self) -> Vec<String> {
        self.events.iter().filter_map(line).collect()
    }
}

impl Drop for Chrome {
    /// Asked to close, Chrome takes its helper processes with it; killed only if it doesn't.
    fn drop(&mut self) {
        let _ = self.send(None, "Browser.close", json!({}));
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until && matches!(self.child.try_wait(), Ok(None)) {
            // Its goodbye has to be read, or it waits.
            let _ = self.receive();
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Chrome writes the port it chose, and the path of its socket, to a file in its profile.
fn connect(child: &mut Child, profile: &Path) -> Result<WebSocket<TcpStream>, String> {
    let until = Instant::now() + LAUNCH;
    let (port, path) = loop {
        let written = std::fs::read_to_string(profile.join("DevToolsActivePort")).unwrap_or_default();
        if let Some((port, path)) = written.split_once('\n')
            && let Ok(port) = port.trim().parse::<u16>()
            && !path.trim().is_empty()
        {
            break (port, path.trim().to_owned());
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("it ended with {status}"));
        }
        if Instant::now() >= until {
            return Err(format!("no DevTools port after {} s", LAUNCH.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).map_err(|e| format!("can't reach its DevTools: {e}"))?;
    let config = tungstenite::protocol::WebSocketConfig::default().max_message_size(Some(64 << 20)).max_frame_size(Some(64 << 20));
    let (socket, _) = tungstenite::client::client_with_config(format!("ws://127.0.0.1:{port}{path}"), stream, Some(config))
        .map_err(|e| format!("can't talk to its DevTools: {e}"))?;
    // Only from here on: a read that gives up mid-frame is resumed by the next one.
    socket.get_ref().set_read_timeout(Some(Duration::from_millis(50))).map_err(|e| format!("can't set a timeout: {e}"))?;
    Ok(socket)
}

fn element(node: &Value) -> Element {
    let attributes: Vec<&str> = node.get("attributes").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    let classes = attributes.as_chunks::<2>().0.iter().find_map(|pair| if let ["class", classes] = pair { Some((*classes).to_owned()) } else { None });
    let children = node.get("children").and_then(Value::as_array).into_iter().flatten();
    let text: String = children.filter_map(|child| child.get("nodeValue")?.as_str()).collect();
    Element { classes: classes.unwrap_or_default(), text: text.trim().to_owned() }
}

fn method(event: &Value) -> &str {
    event.get("method").and_then(Value::as_str).unwrap_or_default()
}

fn crashed(event: &Value) -> bool {
    method(event) == "Inspector.targetCrashed"
}

/// The line an event put in the console.
fn line(event: &Value) -> Option<String> {
    match method(event) {
        "Runtime.consoleAPICalled" => {
            let words = event.pointer("/params/args").and_then(Value::as_array).into_iter().flatten().map(|arg| match arg.get("value") {
                Some(Value::String(word)) => word.clone(),
                Some(other) => other.to_string(),
                None => text(arg, "/description"),
            });
            Some(format!("[{}] {}", text(event, "/params/type"), words.collect::<Vec<_>>().join(" ")))
        }
        "Runtime.exceptionThrown" => {
            Some(format!("[exception] {} {}", text(event, "/params/exceptionDetails/text"), text(event, "/params/exceptionDetails/exception/description")))
        }
        "Log.entryAdded" => {
            Some(format!("[{}] {} {}", text(event, "/params/entry/level"), text(event, "/params/entry/text"), text(event, "/params/entry/url")))
        }
        _ => None,
    }
}

/// What an event says went wrong, if it says so.
fn problem(event: &Value) -> Option<String> {
    let bad = match method(event) {
        "Runtime.consoleAPICalled" => matches!(text(event, "/params/type").as_str(), "error" | "assert"),
        "Runtime.exceptionThrown" => true,
        "Log.entryAdded" => text(event, "/params/entry/level") == "error",
        _ if crashed(event) => return Some("the tab crashed".into()),
        _ => false,
    };
    if bad { line(event) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn console(kind: &str, words: &str) -> Value {
        json!({"method": "Runtime.consoleAPICalled", "sessionId": "s", "params": {"type": kind, "args": [{"type": "string", "value": words}, {"type": "number", "value": 2}]}})
    }

    #[test]
    fn errors_exceptions_and_crashes_are_problems_and_the_rest_is_not() {
        assert_eq!(problem(&console("error", "panicked at")).as_deref(), Some("[error] panicked at 2"));
        assert_eq!(problem(&console("info", "NodeCraft")), None);
        assert_eq!(problem(&console("warning", "slow")), None);
        let thrown = json!({"method": "Runtime.exceptionThrown", "params": {"exceptionDetails": {"text": "Uncaught", "exception": {"description": "RuntimeError: unreachable"}}}});
        assert_eq!(problem(&thrown).as_deref(), Some("[exception] Uncaught RuntimeError: unreachable"));
        let entry = |level: &str| json!({"method": "Log.entryAdded", "params": {"entry": {"level": level, "text": "404", "url": "http://x/a.js"}}});
        assert_eq!(problem(&entry("error")).as_deref(), Some("[error] 404 http://x/a.js"));
        assert_eq!(problem(&entry("warning")), None);
        assert!(problem(&json!({"method": "Inspector.targetCrashed", "params": {}})).is_some());
        assert_eq!(problem(&json!({"method": "Page.loadEventFired"})), None);
        // A hostile or changed message is not a panic.
        assert_eq!(problem(&json!([])), None);
        assert!(problem(&json!({"method": "Runtime.exceptionThrown"})).is_some());
    }

    #[test]
    fn an_element_is_read_from_its_description() {
        let read = element(&json!({"attributes": ["id", "class", "class", "stopped big"], "children": [{"nodeValue": " Reload\n"}, {"nodeName": "B"}]}));
        assert_eq!((read.classes.as_str(), read.text.as_str()), ("stopped big", "Reload"));
        let empty = element(&json!({"attributes": ["id", "x"]}));
        assert_eq!((empty.classes.as_str(), empty.text.as_str()), ("", ""));
    }
}
