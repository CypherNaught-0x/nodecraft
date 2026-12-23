## 2026-12-23 · One described list of settings, and only a person sets what matters (#1229)

Theme and interface size had a submenu, the scroll action and the paths of FFmpeg could only be changed in the settings file, and update
checks had a banner button and two commands. The Settings panel now shows all of them, and `settings.get` and
`settings.set` reach the same list.

- **The list is data** (`engine::settings::schema`): name, section, label, sentence, control, default, and how to
  read and write it. The panel, both commands and what the browser keeps are made from it.
- **Everything has a decision.** A setting stands in `AGENTS_MAY_SET`, or in `PERSON_ONLY` with the reason; a key of the
  file that is in no panel row stands in `ELSEWHERE` with the place that changes it. Tests compare these lists with the settings
  themselves, and a key added to the settings structs doesn't compile until the store lists it. One without a decision is the person's.
- **Agents may set how the window looks and scrolls.** Not whether exports hold the prompt, not updates, and
  never a program: a path that is set is run. Money, keys, servers, sharing and the automation settings aren't in the list at all, so no
  mistake in it can open them.
- **The command refuses, not the caller.** The panel dispatches the same `settings.set` within `Desk::as_person`, a switch in
  the shell that no command and no parameter can turn. MCP, the control channel, the in-canvas agent and the palette
  have no way round it. `settings.get` leaves out the values of the person's own settings, since a path can hold an account name.
- **Appearance stays in the project menu as the quick way** to theme, motion and size. It and the panel change the same
  `Look` and `UiScale`; there is no second copy.
- **Project storage moved to Copies and backups** to make room for Settings in a window 720 high, as
  [the menu's rule](2026-12-23-rare-file-actions-and-help-in-menus-of-their-own.md) asks. From 80 % full it stands in the menu
  itself, as it did, and there the menu may scroll in a window that low.
- **A window writes only what it changed.** `settings::SettingsStore` wraps the shared store: under a lock file it reads the
  file, takes over every key it didn't change itself, and then replaces the file atomically. Before, the last window to save won with all its old
  values, a raised spending limit included. Lists of recent projects and key accounts are merged item by item. Another window's change is used
  when a window comes to the front, opens Settings or saves, and then everywhere at once: where a provider address, a ComfyUI server or the
  key accounts changed, the adapters built the old way, what was read from the old server and an open price question go too, so a window never
  shows one address and sends to another. An empty file counts as damaged, not as every setting taken back. A lock held for a second is ignored: one hung window must not
  keep the others from saving.
- **What is cleared leaves the file.** The shared store never removes a key, so a cleared path, address or limit came back at the next start.
  The wrapper takes it out first. Both belong upstream in `craft-settings` one day.
- **Nothing here needs a restart.** The media tools are looked for again on a worker thread and handed to the players and the run host. That
  runs both programs, so it happens only when the paths change or a person presses Check, never because a window opens.

*Rejected:* a flag in the command's parameters that says a person asked (anyone could send it), and leaving it to each caller's list
of commands (a new caller would forget it).
