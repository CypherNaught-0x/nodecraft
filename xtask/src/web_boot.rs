//! `cargo xtask web-boot [SITE] [--shots DIR]`: starts the packaged browser app in headless Chrome
//! and fails if it doesn't come up. A build that compiles can still panic at start or draw nothing,
//! and the browser can't unwind a panic, so nothing in the app would save it.
//!
//! 1. The page loads: `#nodecraft_status` empties (`apps/nodecraft-web`), the canvas shows a
//!    picture, and the console has no error.
//! 2. Unsaved work survives a crash: a card is added with the pointer and the keyboard, the tab's
//!    process is killed once the edit is in IndexedDB, and the next load asks about it.
//!
//! Chrome is driven over its own DevTools protocol, so the check needs Chrome but no WebDriver and
//! no script. It has a throwaway profile and can't resolve any host name: only this machine's own
//! server answers.

pub(crate) mod chrome;
mod picture;
pub(crate) mod site;
#[cfg(test)]
mod tests;

use chrome::{Chrome, Page};
use picture::Picture;
use serde_json::json;
use site::Site;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const USAGE: &str = "usage: cargo xtask web-boot [SITE] [--shots DIR]";

/// The element of `apps/nodecraft-web/index.html` that is emptied once the app draws, and the class
/// it gets after a panic.
const STATUS: &str = "#nodecraft_status";
const STOPPED: &str = "stopped";
/// What the app logs when it asks about unsaved work (`web_journal.rs`).
const RECOVERY_ASKED: &str = "recovery: asking about unsaved work";
/// Where the app keeps unsaved work: one object store, a frame's key being `<slot>/f/<number>`.
const DATABASE: &str = "nodecraft-recovery";
const STORE: &str = "journal";

/// How long each part may take. Generous: CI draws in software, on two cores.
#[derive(Clone, Copy)]
struct Limits {
    start: Duration,
    /// For the first picture, an edit reaching the storage, and the recovery question.
    step: Duration,
    /// Watched after the first picture, for a panic a few frames in.
    settle: Duration,
}

const LIMITS: Limits = Limits { start: Duration::from_secs(180), step: Duration::from_secs(45), settle: Duration::from_secs(3) };

pub fn run(root: &Path, args: &[&str]) -> Result<(), String> {
    let (site, shots) = arguments(args)?;
    let site = match site {
        Some(site) => site,
        None => packaged(root)?,
    };
    if !site.join("index.html").is_file() {
        return Err(format!("no web build in {}: make one with packaging/web/package.sh", site.display()));
    }
    let served = Site::serve(&site)?;
    let mut chrome = Chrome::launch()?;
    eprintln!("web-boot: {} in {}", site.display(), chrome.version);
    let result = check(&mut chrome, &served, LIMITS, shots.as_deref());
    if result.is_err() {
        eprintln!("The page's console:");
        for line in chrome.console() {
            eprintln!("  {line}");
        }
    }
    result
}

fn arguments(args: &[&str]) -> Result<(Option<PathBuf>, Option<PathBuf>), String> {
    let (mut site, mut shots) = (None, None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match *arg {
            "--shots" => shots = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            flag if flag.starts_with('-') => return Err(format!("unknown argument {flag}\n{USAGE}")),
            path if site.is_none() => site = Some(PathBuf::from(path)),
            _ => return Err(USAGE.into()),
        }
    }
    Ok((site, shots))
}

/// Where `packaging/web/package.sh` leaves the site.
fn packaged(root: &Path) -> Result<PathBuf, String> {
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).map_err(|e| format!("can't read Cargo.toml: {e}"))?;
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), |dir| root.join(dir));
    Ok(target.join("web-package").join(format!("nodecraft-web-{}", crate::version::read(&manifest)?)))
}

fn check(chrome: &mut Chrome, site: &Site, limits: Limits, shots: Option<&Path>) -> Result<(), String> {
    let shoot = |chrome: &mut Chrome, page: &Page, name: &str| -> Result<(), String> {
        let Some(dir) = shots else { return Ok(()) };
        let file = dir.join(format!("{name}.png"));
        let png = chrome.screenshot(page)?;
        std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&file, png)).map_err(|e| format!("can't write {}: {e}", file.display()))
    };
    let page = chrome.open()?;
    let started = Instant::now();
    let booted = boot(chrome, &page, &site.url, limits);
    let shot = shoot(chrome, &page, "started");
    let picture = booted?;
    shot?;
    println!("ok  the app started in {:.1} s: {picture}", started.elapsed().as_secs_f32());

    let kept = edit(chrome, &page, site, limits);
    let shot = shoot(chrome, &page, "edited");
    kept?;
    shot?;
    chrome.crash(&page, limits.step)?;

    let page = chrome.open()?;
    let asked = boot(chrome, &page, &site.url, limits).and_then(|_| {
        chrome
            .until(limits.step, |chrome| {
                healthy(chrome, &page)?;
                Ok(chrome.logged(&page, RECOVERY_ASKED).then_some(()))
            })?
            .ok_or_else(|| "after a crash with unsaved work, the app didn't offer it back".to_owned())
    });
    let shot = shoot(chrome, &page, "recovery");
    asked?;
    shot?;
    println!("ok  an edit survived a crash of the tab: the next load asked about it");
    Ok(())
}

/// Loads `url` and waits for the app to draw; the picture it settled on.
fn boot(chrome: &mut Chrome, page: &Page, url: &str, limits: Limits) -> Result<Picture, String> {
    chrome.navigate(page, url)?;
    let mut says = None;
    let ready = chrome.until(limits.start, |chrome| {
        says = healthy(chrome, page)?;
        Ok(says.as_deref().is_some_and(str::is_empty).then_some(()))
    })?;
    if ready.is_none() {
        let seconds = limits.start.as_secs();
        return Err(match says {
            Some(text) => format!("the app hadn't started after {seconds} s: the page still says {text:?}"),
            None => format!("the page has no {STATUS} after {seconds} s: is this the browser app?"),
        });
    }
    let mut seen = Picture::default();
    let drawn = chrome.until(limits.step, |chrome| {
        healthy(chrome, page)?;
        seen = Picture::read(&chrome.screenshot(page)?)?;
        Ok((!seen.blank()).then_some(()))
    })?;
    if drawn.is_none() {
        return Err(format!("the app says it started, but the page is blank: {seen}"));
    }
    // The pointer crossing the window makes the app draw more frames than its first.
    let until = Instant::now() + limits.settle;
    let mut step = 0;
    while Instant::now() < until {
        step += 1;
        chrome.pointer(page, "mouseMoved", 100 + 40 * (step % 25), 100 + 20 * (step % 25), 0)?;
        chrome.wait(Duration::from_millis(100))?;
        healthy(chrome, page)?;
    }
    let settled = Picture::read(&chrome.screenshot(page)?)?;
    if settled.blank() {
        return Err(format!("the app drew, then the page went blank: {settled}"));
    }
    Ok(settled)
}

/// Fails on anything that went wrong on `page` so far; otherwise what its status line says, once it
/// has one.
fn healthy(chrome: &mut Chrome, page: &Page) -> Result<Option<String>, String> {
    let status = chrome.element(page, STATUS)?;
    // Read after the status, so that what made the app stop is reported rather than that it did.
    let problems = chrome.problems(page);
    if !problems.is_empty() {
        return Err(format!("the page reported an error:\n  {}", problems.join("\n  ")));
    }
    let Some(status) = status else { return Ok(None) };
    if status.classes.split_whitespace().any(|class| class == STOPPED) {
        return Err(format!("the app stopped: {}", status.text));
    }
    Ok(Some(status.text))
}

/// Adds a text card as a person would (double-click, type, Enter) and waits until the browser keeps
/// the edit. The double-click is left of and below the starter card in the middle of the window.
fn edit(chrome: &mut Chrome, page: &Page, site: &Site, limits: Limits) -> Result<(), String> {
    let (x, y) = (chrome::WIDTH / 4, chrome::HEIGHT / 4 * 3);
    for clicks in 1..=2 {
        chrome.pointer(page, "mousePressed", x, y, clicks)?;
        chrome.pointer(page, "mouseReleased", x, y, clicks)?;
    }
    chrome.wait(Duration::from_millis(500))?;
    chrome.type_text(page, "text")?;
    chrome.wait(Duration::from_millis(500))?;
    chrome.press_enter(page)?;
    let query = json!({
        "securityOrigin": site.origin, "databaseName": DATABASE, "objectStoreName": STORE,
        "skipCount": 0, "pageSize": 100,
    });
    let mut refused = String::new();
    chrome
        .until(limits.step, |chrome| {
            healthy(chrome, page)?;
            // Refused until the app has made its database.
            let stored = chrome.call(Some(page), "IndexedDB.requestData", query.clone());
            refused = stored.as_ref().err().map(|why| format!(" ({why})")).unwrap_or_default();
            let stored = stored.unwrap_or_default();
            let entries = stored.get("objectStoreDataEntries").and_then(serde_json::Value::as_array);
            let frame = entries.into_iter().flatten().filter_map(|entry| entry.pointer("/key/value")?.as_str()).any(|key| key.contains("/f/"));
            Ok(frame.then_some(()))
        })?
        .ok_or_else(|| format!("a card added with the pointer and the keyboard didn't reach the browser's recovery storage{refused}"))
}
