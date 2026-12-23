//! The app's part of the Spending view: what it reads, and saving it as a CSV file. The person
//! chooses the file, so this is no command; `usage.summary` answers the same questions elsewhere.
use super::*;
use crate::spending::{Action, Source, SpendingPanel};
use nodecraft_engine::usage_summary_cmds::usage_log;
use nodecraft_exec::cost::{Period, UsageLog};

#[cfg(not(target_arch = "wasm32"))]
type Chosen = std::pin::Pin<Box<dyn std::future::Future<Output = Option<std::path::PathBuf>>>>;

/// A CSV file on its way: the person chooses where, then a thread writes it.
#[cfg(not(target_arch = "wasm32"))]
enum Saving {
    /// The log is the one that was shown when the person asked.
    Choosing(Chosen, Arc<UsageLog>, Period),
    Writing(std::sync::mpsc::Receiver<std::io::Result<()>>, String),
}

#[derive(Default)]
pub(super) struct Spending {
    panel: SpendingPanel,
    #[cfg(not(target_arch = "wasm32"))]
    saving: Option<Saving>,
    /// Tests answer the dialog with this path instead of opening one.
    #[cfg(test)]
    pub(super) answer: Option<std::path::PathBuf>,
}

impl Spending {
    pub(super) fn open(&self) -> bool {
        self.panel.open
    }
    pub(super) fn open_panel(&mut self) {
        self.panel.open = true;
    }
    pub(super) fn toggle(&mut self) {
        self.panel.open = !self.panel.open;
    }
}

impl NodeCraftApp {
    pub(super) fn spending_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        #[cfg(not(target_arch = "wasm32"))]
        let (busy, review) = {
            self.poll_spending_save(ctx);
            (self.spending.saving.is_some().then_some("A file is being saved"), true)
        };
        #[cfg(target_arch = "wasm32")]
        let (busy, review) = (None, false);
        let catalog = self.session.generation_catalog().ok().map(|catalog| catalog.run_catalog());
        let source = usage_log(&self.session).map(|log| Source {
            log,
            catalog: catalog.as_ref().map(|catalog| catalog.catalog()),
            project: self.session.document().id(),
        });
        let action = self.spending.panel.show(ctx, source.as_ref(), busy, review, t);
        match action {
            #[cfg(not(target_arch = "wasm32"))]
            Some(Action::Review) => {
                self.open_ownership_review();
            }
            #[cfg(target_arch = "wasm32")]
            Some(Action::Review) => {}
            Some(Action::SaveCsv(period)) => {
                let name = format!("NodeCraft spending {}.csv", self.spending.panel.today());
                if let Some(log) = source.map(|source| Arc::clone(source.log)) {
                    self.save_spending(ctx, &name, log, period);
                }
            }
            None => {}
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn save_spending(&mut self, _: &egui::Context, name: &str, log: Arc<UsageLog>, period: Period) {
        let mut bytes = Vec::new();
        let written = log.write_period_csv(&mut bytes, period).map_err(|_| "The file couldn't be made.".to_owned());
        self.notice = match written.and_then(|()| super::web_files::download(name, &bytes)) {
            Ok(()) => self.notices.success(format!("Downloaded {name}.")),
            Err(why) => self.notices.error(why),
        };
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn save_spending(&mut self, ctx: &egui::Context, name: &str, log: Arc<UsageLog>, period: Period) {
        // The dialog is made on this thread, where the system wants it. It asks before replacing.
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.choose_spending_file(name))) {
            Ok(chosen) => {
                self.spending.saving = Some(Saving::Choosing(chosen, log, period));
                ctx.request_repaint();
            }
            Err(_) => self.notice = self.notices.error("The save dialog failed; nothing was saved."),
        }
    }

    #[cfg(all(not(test), not(target_arch = "wasm32")))]
    fn choose_spending_file(&self, name: &str) -> Chosen {
        let future = rfd::AsyncFileDialog::new().add_filter("CSV", &["csv"]).set_title("Save spending as").set_file_name(name).save_file();
        Box::pin(async move { future.await.map(|file| file.path().to_path_buf()) })
    }
    #[cfg(test)]
    fn choose_spending_file(&self, _: &str) -> Chosen {
        Box::pin(std::future::ready(self.spending.answer.clone()))
    }

    /// Moves an open save dialog and the write after it along, without waiting for either.
    #[cfg(not(target_arch = "wasm32"))]
    fn poll_spending_save(&mut self, ctx: &egui::Context) {
        use std::sync::mpsc::TryRecvError;
        use std::task::{Context, Poll};
        match self.spending.saving.take() {
            None => {}
            Some(Saving::Choosing(mut chosen, log, period)) => {
                let waker = std::task::Waker::from(Arc::new(super::export::Repaint(ctx.clone())));
                let polled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| chosen.as_mut().poll(&mut Context::from_waker(&waker))));
                match polled {
                    Ok(Poll::Pending) => self.spending.saving = Some(Saving::Choosing(chosen, log, period)),
                    Ok(Poll::Ready(None)) => {}
                    Ok(Poll::Ready(Some(path))) => self.write_spending(ctx, path, log, period),
                    Err(_) => self.notice = self.notices.error("The save dialog failed; nothing was saved."),
                }
            }
            Some(Saving::Writing(written, name)) => match written.try_recv() {
                Err(TryRecvError::Empty) => self.spending.saving = Some(Saving::Writing(written, name)),
                Ok(Ok(())) => self.notice = self.notices.success(format!("Saved {name}.")),
                Ok(Err(error)) => {
                    log::warn!("saving spending: {}", error.kind());
                    self.notice = self.notices.error(not_saved(&name, &error));
                }
                Err(TryRecvError::Disconnected) => self.notice = self.notices.error(format!("Couldn't save {name}. Try again.")),
            },
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn write_spending(&mut self, ctx: &egui::Context, path: std::path::PathBuf, log: Arc<UsageLog>, period: Period) {
        let name: String = path.file_name().map(|name| name.to_string_lossy().chars().take(80).collect()).unwrap_or_default();
        let (done, written) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let started = std::thread::Builder::new().name("nodecraft-spending-csv".into()).spawn(move || {
            // Whoever waited is gone when the window closed meanwhile; the file is whole either way.
            let _ = done.send(write_whole(&path, |file| log.write_period_csv(file, period)));
            ctx.request_repaint();
        });
        match started {
            Ok(_) => self.spending.saving = Some(Saving::Writing(written, name)),
            Err(_) => self.notice = self.notices.error(format!("Couldn't save {name}. Try again.")),
        }
    }
}

/// Why `name` wasn't saved and what helps against that.
#[cfg(not(target_arch = "wasm32"))]
fn not_saved(name: &str, error: &std::io::Error) -> String {
    use std::io::ErrorKind as K;
    // Windows' own numbers for a file another program has open or locked; they have no kind.
    if cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33)) {
        return format!("Couldn't save {name}: it may be open in another program. Close it there or choose another name.");
    }
    let help = match error.kind() {
        K::StorageFull | K::QuotaExceeded => "Free some space or choose another folder.",
        K::PermissionDenied | K::ResourceBusy => "If it is open in another program, close it there. Otherwise choose another name or folder.",
        _ => "Choose another name or folder.",
    };
    format!("Couldn't save {name}: {}. {help}", error.kind())
}

/// Writes `path` through a file beside it, so that a failure leaves what was there.
#[cfg(not(target_arch = "wasm32"))]
fn write_whole(path: &std::path::Path, write: impl FnOnce(&mut std::io::BufWriter<std::fs::File>) -> std::io::Result<()>) -> std::io::Result<()> {
    use std::io::Write;
    let name = path.file_name().ok_or(std::io::ErrorKind::InvalidInput)?;
    let mut beside = std::ffi::OsString::from(".");
    beside.push(name);
    beside.push(format!(".{}.part", std::process::id()));
    let beside = path.with_file_name(beside);
    let mut file = std::io::BufWriter::new(std::fs::OpenOptions::new().write(true).create_new(true).open(&beside)?);
    let written = write(&mut file).and_then(|()| file.flush()).and_then(|()| file.get_ref().sync_all());
    drop(file);
    let written = written.and_then(|()| std::fs::rename(&beside, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    written
}

#[cfg(test)]
#[path = "spending_tests.rs"]
mod tests;
