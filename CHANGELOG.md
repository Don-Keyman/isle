# Changelog

What changed for the people who use Isle, newest first.

## 0.3.2

- **Move the island with the mouse.** Hold Ctrl and Alt and drag the pill: it stays where you let go. It
  hangs from the nearer edge of the screen and aligns to the nearer side, so that what opens from it has
  room. Let go close to a place that Settings offers (left, middle or right of the top or bottom edge) and
  it is exactly there. While Ctrl and Alt are down, resting on the pill opens nothing.
- **A right-click is Home on the open island too.** With "Expand on hover", the pill often opened a moment
  before a right-click got there, and the click then did nothing. Now it opens Home from whatever is open.
- Picking a Screen edge or an Alignment in Settings now puts the island exactly there: what a drag, or
  `offset_x` and `offset_y` in the settings file, had added in that direction is cleared.
- **Less memory after Home or Settings was open.** What they were drawn into is given back when they close. On
  a screen at 150%, Isle held 31 MB of its own afterwards instead of 43; the larger the scale, the more it saves.
- **Fixed:** on a screen scaled above 100%, the picture that App progress shows of an older program's window, one
  that ignores the scale, sat small in the upper left corner with black around it. It fills its place now.

## 0.3.1

- **Claude Code on the island.** A plugin shows what Claude Code is working on, puts its permission requests on
  the island as questions with Allow and Deny, and says when it is done. Install it with
  `claude plugin marketplace add Don-Keyman/isle` and `claude plugin install isle@isle`;
  `integrations/claude-code/README.md` has the rest.
- **Buttons that are only there under a question shown whole.** Over the pipe, `buttons_if_whole` takes the
  place of `buttons`: where the island has to cut the title or the text, it shows a note and no button, so
  that nobody answers what they could not read. The plugin asks this way.
- **What runs comes back after a restart.** Activities and questions that scripts posted are back when Isle
  starts again in the same Windows login, after an update say, with their clocks going on. `isle ask` waits up
  to 30 seconds for Isle to come back instead of ending at once. For this, Isle now keeps the running
  activities, with their texts, in `activities.json` in its data folder until they end.
- **Fixed:** `isle` and `isle-app` ended with a Rust error on an argument that is not valid Unicode.
- **Fixed:** while `isle ask` waited for a click, the island drew itself again four times a second.
- **Fixed:** the README in the download pointed at files the download does not have. Its links now lead to
  this version on GitHub.
- **Fixed:** if the Devices part of Isle could not start its second thread, the first stayed behind, once more
  with every new try.
- Scripts in the repository keep the line endings they need on every PC that clones it.

## 0.3.0

The first version with a download.

- **Questions.** A script or a coding agent can put up to three buttons on an activity and wait for your click.
  `isle ask "Agent" "Delete 14 files in the build folder?" --button Allow --button Deny` prints the label of the
  button you clicked. The island opens its list to show the question, unless you have a view open.
- **Keyboard.** An open view can be worked without the mouse. Tab and Shift+Tab move a ring from control to
  control, Enter or Space presses the one it is on, and the arrows move a slider.
- **A download.** Each version comes as a zip with both programs, built on GitHub from the published source,
  with a checksum beside it. The programs now carry Isle's icon, name and version.
- **Fixed:** text on the island could stay slightly dim after it changed, until something else moved.
- The README shows the island in motion.

## 0.2.0

The first version of the source. It had no download.
