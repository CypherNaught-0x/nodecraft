## 2026-12-23 · One frame around the canvas: project bar, rail and one source of geometry

The top bar held a dozen entries of the same weight, from the file menu to plugins, and what stood where
was worked out in several places: the bar measured itself, panels read its last rectangle, the free canvas
added a button's, and a window that got narrower was wrong for a frame.

- **Things stand by how often they are used.** The project (its name, whether it is saved, everything about
  the file and what is set up once) is one bar with one menu. Tools are a rail at the left. What runs and who
  is there is a bar at the right. The menu costs one more click for keys, budgets and servers.
- **`shell::Frame::lay` is the only place that knows where a piece is.** It is a pure function of the
  window and the widths the pieces want, so it can be tested at every size without drawing. Panels, the free canvas,
  sheets and the pieces ask it in the same frame. Only measured widths are remembered between frames.
- **What matters is said without opening the menu.** "Not saved" and storage nearly full are in the
  project bar at every size (as dots in the smallest), and an active tag filter is a chip beside it.
- **An entry is one line in `shell::entries`, and its name never depends on its place.** "File" is still what
  the project menu answers to, for screen readers, tests and habits. A window too small for the rail
  shows the same entries in the menu.
- **Every panel has a `view.*` command**, so the palette finds all of them. Each is a host service under the
  command's own id: a frontend registers those it has, and the headless CLI, which has none, refuses
  them as unsupported. They open and never close, so asking twice is safe; the agent's shows or hides it, as its key
  does. They are the person's alone, like `view.palette`: an agent has no business opening menus over
  someone's work.
- **The agent stays the app's.** The shell draws its button only for a host that says it has one
  (`set_agent_open`) and passes the wish on (`take_agent_toggle`); it knows nothing else about it.
- **The map goes while a panel reaches it**, at any window size and not only in short ones: it is drawn over panels
  and hid the last button of one that a pinned panel had pushed down.

This replaces the row described in [2026-10-27](2026-10-27-unified-top-bar.md) and the order in which it gave
way in [2026-11-08](2026-11-08-small-window-layout.md); what those say about focus, editors and
floating panels still holds.
