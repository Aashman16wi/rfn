# Demo recording for https://aashman16wi.github.io/rfn/
# Re-record with:  vhs site/assets/demo.tape   (from the repo root)
#
# Uses a throwaway HOME so the recording always starts the same way:
# default theme (tokyo-night), no restored tabs, no saved sort order.

Output "/home/aashmanr/rfn/site/assets/demo.gif"

Set FontFamily "JetBrainsMono Nerd Font Mono"
Set FontSize 16
Set Width 1240
Set Height 560
Set Framerate 15
# enough columns for all three panes: 1240 - 2*24 padding = ~1190px = ~124 cols
Set Padding 24

Env HOME "/tmp/rfn-demo-home"

# rfn opens on the project itself: three columns, parent · files · preview
Type "rfn ."
Enter
Sleep 1400ms

# walk down the list, the preview follows the cursor
Type "j"
Sleep 450ms
Type "j"
Sleep 550ms

# step into src/ and put some Rust on the preview pane
Type "l"
Sleep 900ms
Type "j"
Sleep 750ms

# and back out to the project root
Type "h"
Sleep 750ms

# Ctrl+t opens the theme picker — six presses down lands on gruvbox-dark
Ctrl+t
Sleep 750ms
Down
Sleep 220ms
Down
Sleep 220ms
Down
Sleep 220ms
Down
Sleep 220ms
Down
Sleep 220ms
Down
Sleep 350ms
Enter
Sleep 350ms
# a keypress clears the "saved to ..." notice, so the temp path stays out of the recording
Type "j"
Sleep 500ms

# ? toggles the help overlay
Type "?"
Sleep 1200ms
Type "?"
Sleep 500ms

# quit back to the shell
Type "q"
Sleep 900ms
