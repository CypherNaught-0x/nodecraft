## 2026-12-22 · Side panels are one width, and a thing with buttons of its own is an Entry

The panels for setting up and for libraries (API keys, Plugins, Automation, the servers, Techniques,
Elements, Workflow fields, Project storage) each had a width, a way to list what they hold and a place
for their main action. The [three rows](2026-12-22-rows-and-the-bare-widget-count.md) don't fit most of
what they list: a stored key can be checked, tested and removed, so its row can't be one button.

- **A line with buttons of its own is `controls::Entry`** (or `entry_row`, where the line isn't a name
  and a hint). It looks like an object row, with the icon square, the name and what it is, but it isn't
  pressed: its buttons are. `ChoiceRow` and `ObjectRow` stay for lists where choosing the row is the
  whole point.
- **A panel at the right is `side_panel_width` (360) wide.** They open at the same corner, one over the
  other, so different widths read as disorder. What doesn't fit wraps; nothing is made wider for one
  long line.
- **The main action is in the footer** when a panel has one for all it shows (Save, Import…, Apply
  fields). What can be done with several ticked things is there too, with their number, and only while
  something is ticked: a row of buttons that are all off says nothing. A footer is two lines at most,
  or the panel would grow under the map. In a small window a footer or pinned tabs scroll with the
  rest, because the list needs the room.
- **Words that were only in a tooltip and matter before pressing are a `note` now**: what a server's
  address is used for, what removing takes with it. A tooltip that only repeated its button is gone.
