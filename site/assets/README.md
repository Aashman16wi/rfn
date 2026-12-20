# assets for the rfn site

The page picks these up on the next push — nothing else needs editing.

| file | where it shows up | notes |
|------|-------------------|-------|
| `demo.mp4` | the demo frame above the terminal mockup (first choice) | a live kitty recording, true colors (1920×1080, ~12s, ~573KB). Re-record with `bash site/assets/record-mp4.sh` (Hyprland + kitty + wf-recorder). Autoplays, muted, looping. |
| `demo.gif` | same frame, fallback | the VHS tape recording (1240×560, ~11s). Re-record with `vhs site/assets/demo.tape` from the repo root. Used if the mp4 is missing. |
| `gallery/themes.mp4` | "More clips" grid, cell 1 | two theme switches in 9s via `Ctrl+t` (tokyo-night → light → gruvbox-dark). |
| `gallery/previews.mp4` | "More clips" grid, cell 2 | cursor walking over a zip, Rust source, PDF and PNG in a scratch dir — the preview pane follows. |
| `gallery/search.mp4` | "More clips" grid, cell 3 | `/` filter typed live, list narrows to README.md, `Esc` clears. |
| `og-preview.png` | OpenGraph / Twitter share cards | 1200×630 PNG, frame at 4.5s of `demo.mp4`, referenced as `https://aashman16wi.github.io/rfn/assets/og-preview.png` |

The three gallery clips were recorded in the same workspace-9 kitty session as
`record-mp4.sh` (same launch, fullscreen, `wf-recorder` and encode steps) —
only the typed keys differ; each clip's keys are named in its caption above.

If `demo.mp4` is deleted, the demo frame falls back to `demo.gif`; if both are
gone it shows a placeholder note, and shared links render without an image.
