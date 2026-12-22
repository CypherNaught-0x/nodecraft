## 2026-12-22 · Starting the browser app before a release does

`cargo xtask web-boot` starts the packaged site in headless Chrome
([how to run it](../development.md#starting-the-packaged-browser-app)). Its first run found that
unsaved work was never offered back in a browser that already held a recovery record: the tests of
that code use a stand-in for IndexedDB.

- **It drives Chrome over the DevTools protocol, not through a WebDriver.** `chromedriver` has to
  match the installed Chrome, so few people have it, and a WebDriver can't kill a tab, read IndexedDB
  or report what a page puts in its console. The protocol is JSON on a WebSocket, and the crates for
  that are already locked. `cargo xtask browser` keeps its `chromedriver`, which wasm-bindgen's test
  runner needs.
- **It tests the packaged site**, after wasm-opt and as it is uploaded. A debug build would be
  quicker and could run on every pull request, but it isn't what people get. So the check runs where
  the package is built already: every night, and in the release before the upload. By hand, *Nightly*
  can be started on any branch.
- **Blank is measured, not compared.** The screenshot has to show at least 32 colours, on at least 1%
  of the page. There is no reference picture to update when the design changes.
- **An error in the console fails it.** The app logs an error when something is broken and a warning
  when a person can go on, so a new error at start is a bug, or should be a warning.
- **The app says when it asks about unsaved work**, in one log line. The page is one canvas, and
  egui has no accessibility tree in the browser yet, so nothing outside can read the question.
