//! The media tools of the Settings panel: choosing FFmpeg and FFprobe with the system's file dialog,
//! and looking whether they work, on a thread of its own.
//!
//! Only a person gets a path in here, by choosing the file: `settings.set` refuses one from an
//! agent, and a project never names one. What was found is used at once, without a restart.
use crate::controls::{self, Look, Size};
use crate::icons::Icon;
use crate::theme::Tokens;
use nodecraft_engine::settings::MediaSettings;
use nodecraft_engine::settings::schema::{FFMPEG, FFPROBE, Setting};
// For the host that runs them, which has no media crate of its own.
pub use nodecraft_media::video::{Tool as Program, tool_version};
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, mpsc},
    task::{Context, Poll, Wake, Waker},
};

/// Who says where a tool is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// This environment variable, which goes before the settings.
    Environment(&'static str),
    Settings,
    /// Nobody: it is where such programs are.
    Computer,
}

/// A tool there is a path for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tool {
    pub path: PathBuf,
    pub source: Source,
    /// The version it says it is; `None` when it can't run or is another program.
    pub version: Option<String>,
}

/// What a look for the two tools found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub ffmpeg: Option<Tool>,
    pub ffprobe: Option<Tool>,
}

impl Found {
    /// Both, if both work: one is of no use alone.
    pub fn pair(&self) -> Option<(&Path, &Path)> {
        let works = |tool: &'_ Option<Tool>| tool.as_ref().is_some_and(|tool| tool.version.is_some());
        if !works(&self.ffmpeg) || !works(&self.ffprobe) {
            return None;
        }
        Some((&self.ffmpeg.as_ref()?.path, &self.ffprobe.as_ref()?.path))
    }
}

/// Looks for the tools with these settings and asks each its version. It may take a while.
pub type FindTools = Arc<dyn Fn(&MediaSettings) -> Found + Send + Sync>;

type Pick = Pin<Box<dyn Future<Output = Option<PathBuf>>>>;

pub(in crate::app) struct Tools {
    find: Option<FindTools>,
    looking: Option<mpsc::Receiver<Found>>,
    /// The settings changed while a look was under way: look again with these.
    next: Option<MediaSettings>,
    found: Option<Found>,
    picking: Option<(&'static str, Pick)>,
    /// Opens the file dialog.
    pub(super) dialog: fn(&str) -> Pick,
}

impl Default for Tools {
    fn default() -> Self {
        Self { find: None, looking: None, next: None, found: None, picking: None, dialog }
    }
}

#[cfg(not(test))]
fn dialog(tool: &str) -> Pick {
    // Built on the UI thread: AppKit finds its window here.
    let future = rfd::AsyncFileDialog::new().set_title(format!("Choose {tool}")).pick_file();
    Box::pin(async move { future.await.map(|file| file.path().to_path_buf()) })
}

/// Tests never open a real dialog: the pick is cancelled.
#[cfg(test)]
fn dialog(_: &str) -> Pick {
    Box::pin(std::future::ready(None))
}

struct Repaint(egui::Context);
impl Wake for Repaint {
    fn wake(self: Arc<Self>) {
        crate::wake::wake(&self.0);
    }
}

impl Tools {
    pub(super) fn find_with(&mut self, find: FindTools) {
        self.find = Some(find);
    }

    pub(super) fn can_look(&self) -> bool {
        self.find.is_some()
    }

    /// Whether a look is under way.
    #[cfg(test)]
    pub(super) fn looking(&self) -> bool {
        self.looking.is_some()
    }

    pub(super) fn choose(&mut self, setting: &'static Setting) {
        if self.picking.is_none() {
            self.picking = Some((setting.name, (self.dialog)(setting.label)));
        }
    }

    /// Why no other file can be chosen now.
    pub(super) fn busy_with(&self) -> Option<&'static str> {
        self.picking.is_some().then_some("Finish choosing a file first")
    }

    /// The file chosen in the dialog, and which setting it is for.
    pub(super) fn picked(&mut self, ctx: &egui::Context) -> Option<Result<(&'static str, String), &'static str>> {
        let (name, pick) = self.picking.as_mut()?;
        let name = *name;
        let waker = Waker::from(Arc::new(Repaint(ctx.clone())));
        let mut cx = Context::from_waker(&waker);
        let polled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pick.as_mut().poll(&mut cx)));
        if matches!(polled, Ok(Poll::Pending)) {
            return None;
        }
        self.picking = None;
        match polled {
            Ok(Poll::Ready(path)) => {
                Some(path?.to_str().map(|path| (name, path.to_owned())).ok_or("NodeCraft can't keep this file's path: it holds characters that aren't text."))
            }
            _ => Some(Err("The file picker failed; nothing was changed.")),
        }
    }

    /// Looks for the tools with `settings`, after a look that is under way.
    pub(super) fn check(&mut self, settings: MediaSettings, ctx: &egui::Context) {
        let Some(find) = self.find.clone() else { return };
        self.found = None;
        if self.looking.is_some() {
            self.next = Some(settings);
            return;
        }
        let (send, receive) = mpsc::channel();
        let waker = ctx.clone();
        let started = std::thread::Builder::new().name("nodecraft-media-tools".into()).spawn(move || {
            let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| find(&settings))).unwrap_or_default();
            // The window may have closed; then nobody is waiting.
            let _ = send.send(found);
            crate::wake::wake(&waker);
        });
        match started {
            Ok(_) => self.looking = Some(receive),
            Err(error) => log::warn!("the media tools can't be checked: {error}"),
        }
    }

    /// What a finished look found, once.
    pub(super) fn poll(&mut self, ctx: &egui::Context) -> Option<Found> {
        let found = match self.looking.as_ref()?.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return None,
            Ok(found) => found,
            Err(mpsc::TryRecvError::Disconnected) => Found::default(),
        };
        self.looking = None;
        if let Some(settings) = self.next.take() {
            self.check(settings, ctx);
            return None;
        }
        self.found = Some(found.clone());
        Some(found)
    }

    /// The section's last row. Whether **Check** was pressed.
    pub(super) fn check_button(&self, ui: &mut egui::Ui, t: &Tokens) -> bool {
        if self.looking.is_some() {
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), t.card_row_height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                controls::busy(ui, t, "Checking…");
            });
            return false;
        }
        let check = controls::button("Check").look(Look::Secondary).size(Size::Card);
        check.name("Check media tools").show(ui, t).on_hover_text("Looks for both programs and asks them their version").clicked()
    }

    /// Below a tool's row: how it is, after a look, else the file that was chosen.
    pub(super) fn says(&self, ui: &mut egui::Ui, setting: &Setting, chosen: &serde_json::Value, t: &Tokens) {
        let chosen = chosen.as_str();
        let found = self.found.as_ref().map(|found| match setting.name {
            FFMPEG => &found.ffmpeg,
            FFPROBE => &found.ffprobe,
            _ => &None,
        });
        match found.map(|tool| said(setting.label, tool.as_ref())) {
            Some((true, words)) => controls::standing(ui, t, Icon::Success, t.done, &words),
            Some((false, words)) => controls::standing(ui, t, Icon::Warning, t.stale, &words),
            None => match chosen {
                Some(_) => controls::note(ui, t, "You chose this program. Check it to see its version."),
                None => return,
            },
        }
        .on_hover_text(found.and_then(Option::as_ref).map_or_else(|| chosen.unwrap_or("Not found").to_owned(), |tool| tool.path.display().to_string()));
        ui.add_space(t.space_s);
    }
}

/// Whether the tool works, and how it is, in words.
fn said(label: &str, tool: Option<&Tool>) -> (bool, String) {
    let Some(tool) = tool else {
        return (false, format!("Not found on this computer. Install FFmpeg, or choose where {label} is."));
    };
    match (&tool.version, tool.source) {
        (Some(version), Source::Settings) => (true, format!("Version {version}, the program you chose.")),
        (Some(version), Source::Computer) => (true, format!("Version {version}, found on this computer.")),
        (Some(version), Source::Environment(name)) => (true, format!("Version {version}. {name} is set and goes before what you choose here.")),
        (None, Source::Settings) => (false, format!("The file you chose isn't {label}, or it can't run here. Choose another, or reset it.")),
        (None, Source::Computer) => (false, format!("The {label} on this computer doesn't run. Install it again, or choose another.")),
        (None, Source::Environment(name)) => (false, format!("{name} is set, but names no {label} that runs. It goes before what you choose here.")),
    }
}
