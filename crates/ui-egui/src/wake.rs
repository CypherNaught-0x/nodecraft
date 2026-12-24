//! How work done outside a frame asks for one.

/// Asks for a frame that takes in what a thread or a task has finished.
///
/// In tests it asks for one in a second, which no test waits for: a thread is done whenever it is done,
/// so a frame asked for at once would, on a slow machine, come in the middle of a `Harness::run` that
/// counts on being still in a few frames. Tests that need a result show frames until it is there.
pub(crate) fn wake(ctx: &egui::Context) {
    #[cfg(not(test))]
    ctx.request_repaint();
    #[cfg(test)]
    ctx.request_repaint_after(std::time::Duration::from_secs(1));
}
