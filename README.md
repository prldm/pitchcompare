<p align="center"><img src="assets/icon-256.png" width="128" alt="pitchcompare icon"></p>

# pitchcompare

Compare the pitch and speed of two audio tracks on an overlaid spectrogram.

![img](assets/image.png)

## What it is for

pitchcompare helps you check whether a dub or any second audio track was resampled (for example a PAL speed-up, where pitch and speed change together) or time-stretched (speed changes, pitch is kept) relative to the original. It draws the spectrograms of both tracks on top of each other:

- red: the original track
- green: the second track
- yellow: both tracks have the same content at that time and frequency, so they match

If the tracks line up and the picture is mostly yellow, the stretch factor and mode you picked are right. If the picture stays red and green, or drifts apart over time, they are not.

It is a GUI (egui/eframe) port of the idea behind `compare2` from hdaudio-tools by A'rpi. Like compare2 with hdcut, it can also cut the second track to the original and export it (see [Cutting and export](#cutting-and-export)).

## Features

- Open files from the File menu or by drag and drop.
- Reads anything ffmpeg can read: MKV, TrueHD, E-AC-3, DTS, FLAC, WAV/W64 and more.
- Stream picker for files with several audio streams.
- Stretch modes: Resample, Time-stretch and Untouched (press R to cycle).
- Stretch factor from input fps to output fps, with presets NTSC (24000/1001), PAL (25), 24, or a manually typed value. The default is PAL to NTSC. The program warns you that 23.976 is not 24000/1001.
- Delay search: S (one column precision), Shift+S (1 ms), Ctrl+S (1 sample).
- Two decoding modes, switchable at any time in the Decoding menu:
  - Upfront: a mono mixdown of the whole file at 16, 32 or 48 kHz is decoded once and cached in the system temp folder (`pitchcompare`, one cache file per rate). Seeking is instant and exact. A progress bar shows the decoding. Memory use is about 115 MB (16 kHz), 230 MB (32 kHz) or 346 MB (48 kHz) per hour of audio. The mixdown covers frequencies up to half its rate, and choosing an upfront rate also sets the frequency axis to 0 to half that rate (8, 16 or 24 kHz).
  - On demand: ffmpeg decodes the visible part at the full sample rate. It starts instantly, but seeking in raw elementary streams can be slightly off. While the picture is still being computed for longer than a moment, a "decoding" label appears at the bottom-left of the spectrogram (on-demand mode only).
- Time ruler and frequency axis (linear or logarithmic).
- Frequency zoom: minus and plus buttons (steps of a square root of 2, up to 32x) in the control row, and a scrollbar right of the spectrogram to move the visible frequency range. The frequency labels adapt to the visible range.
- Level meter (RMS or peak, in dBFS), below the spectrogram. The split between the spectrogram and the level meter can be resized by dragging the divider.
- View > Normalize tracks: Off, Peak (slider, -20 to 0 dB) or LUFS (slider, -40 to -5 LUFS) brings both tracks' level meters to the same peak or integrated loudness, so their loudness shapes can be compared. Peak and loudness (ITU-R BS.1770 on the mono mixdown) are measured during the upfront decode and stored next to the cached mixdown in a `.peak` file. Not available with on-demand decoding.
- Overview bar below the comparison (spectrogram and level meter): it shows the whole timeline and the visible part of it.
- Layout options in View > Layout. The meter defaults match compare2: Flip level meter, where the bars grow downward (off), level meter above the spectrogram (off). Flip spectrogram puts low frequencies at the top, as in compare2 (off by default: high frequencies at the top).
- Permanent status bar at the bottom: messages (or a shortcut hint), the decoding mode and the search activity.
- View > Reset to defaults restores all settings except the ffmpeg path, the last folder and the window size.
- Dark, Light and System themes. The comparison area follows the theme: the light theme uses the same red, green and yellow on a white background, and the dark theme uses a dark grey background.
- View > Scaling (80% to 150%) and View > Font (Inter + JetBrains Mono by default, IBM Plex Sans + Mono, Geist + Geist Mono, Fira Sans + Fira Code, egui's built-in fonts or the system default fonts). View > Icon colors turns the icon colours off.
- The position line and the search range lines can be hidden in the View menu.
- Zoom and brightness controls (minus and plus buttons) below the overview bar. The row also has 4k, 8k, 16k and 24k frequency presets that show 0 to 4, 8, 16 or 24 kHz at once; in upfront mode, a preset above half the current upfront rate switches the rate up automatically (never down) and re-decodes the files.
- Four comparison colour schemes, chosen in View > Comparison colors. hdaudio-tools: track 1 red, track 2 green, yellow where they match. hdaudio-tools improved: the same with a darker yellow where they match. pitchcompare: track 1 orange, track 2 blue, and neutral grey (the same as the level meter's overlap) where the tracks match; this scheme is colour-blind friendly. Custom...: pick your own colours for track 1, the overlap and track 2 with three colour wheels and brightness sliders; they are remembered when you switch to another scheme.
- Lucide icons.

## Command line

```
pitchcompare [original] [second track]
```

opens the files given, like compare2. Started from a command line, pitchcompare keeps the console until the window is closed and prints a short log there (opened files, cut points, export, errors); Ctrl+C in the console closes the window. If an export is running when the window is closed, the window goes away but the program keeps running in the console until the export is done (Ctrl+C there cancels it), so you can already open the next pair in another console. On Windows 11 24H2 and later no console window opens when it is started from Explorer; on older Windows a console window may flash up briefly.

## Keyboard shortcuts

| Key | Action |
| --- | --- |
| Left / Right | Move by 1 column (picture moves with the arrow) |
| Up / Down | Move by 10 columns |
| PgUp / PgDn | Move by 100 columns |
| [ / ] | Move by 1000 columns |

These are the default steps. The Steps button below the overview bar sets all four, in columns (they follow the time zoom) or in milliseconds (the same at any zoom), e.g. 1 ms for Left / Right to line up the second track finely and a few seconds for PgUp / PgDn to go through a track fast.
| Shift + the above | Move only the second track (same steps) |
| Home / End, 0 | Go to the start / end |
| 1 ... 9 | Go to 10% ... 90% |
| Shift+0 | Reset the delay |
| + / - | Zoom the time axis (around the mouse pointer when it is over the comparison) |
| Ctrl + / Ctrl - | Brighter / darker |
| R | Cycle resample, time-stretch, untouched |
| S | Search the delay (one column precision) |
| Shift+S | Search the delay to 1 ms |
| Ctrl+S | Search the delay to 1 sample |
| E | Cycle the level meter: RMS, peak, off |
| P | Play both tracks from the position line: the original on the left, the second track on the right |
| Shift+P / Ctrl+P | Play only the original / only the second track |
| O / Shift+O | Play only the parts where the tracks differ (both tracks / the original) |
| L / Shift+L / Ctrl+L | Play only the parts where the tracks match (both / original / second) |
| Esc | Stop playing |
| C | Set a cut point at the position line with the current delay |
| Shift+C | Back to the delay of the cut point in effect at the position line |
| Backspace | Jump to the last cut point set, and back |
| Delete | Remove the cut point at the position line |
| Ctrl+E | Export the cut second track |
| Ctrl+O / Ctrl+Shift+O | Open the original / second track |
| F1 | Show the shortcut list |

Mouse: drag moves the timeline, Shift+drag moves the second track, the mouse wheel moves the timeline, Shift+wheel zooms the time axis, centred on the mouse pointer (pinch zoom on trackpads also works). In the overview bar, drag to scroll the timeline and click to jump to that time. Drag the divider between the spectrogram and the level meter to resize them.

The arrow keys follow the compare2 convention: the picture moves in the direction of the arrow.

On layouts where [ and ] need AltGr (for example Hungarian: AltGr+F and AltGr+G), Shift+AltGr+F and Shift+AltGr+G move the second track. The keys right of P (the [ and ] positions on a US keyboard) also work, with or without Shift.

## Reading the delay value

The delay is shown in the toolbar, in milliseconds. It is the delay of the second track after it has been stretched, so that it lines up with the original (the same convention as compare2):

- positive: delay the second track, i.e. add that much silence at its start
- negative: cut that much from the start of the second track

If your tool applies the delay before stretching, multiply it by the speed factor shown next to the frame rates. For example, with PAL to NTSC (x0.959041), a delay of +500 ms after stretching is +479.5 ms on the unstretched 25 fps track.

## Playback

P, O and L play from the position line, like in compare2. The second track is played with the delay and the stretch mode shown (Resample changes its pitch, Time-stretch keeps it), so the sync can be checked by ear. A blue line shows what is playing. O and L compare the two tracks bin by bin and keep only where they differ or match, which helps to tell the dialogue from the music.

The play button and the Playback menu are below the overview bar, next to Steps: length (default 5.46 s, compare2's 512 × 512 samples at 48 kHz), volume, and whether P plays the tracks left and right or both in the middle. In upfront mode the mixdown is played, so a higher upfront rate sounds better; with Normalize tracks on, the playback is normalised too.

## Cutting and export

The workflow is the one of compare2 and hdcut:

1. Line up the second track at the start: press Home (the position line goes to 0), set the delay (Shift + arrows, S) and press C. This first cut point sets the delay from the start; before the first cut point the delay is 0.
2. Go along the track. Where the tracks drift apart, put the position line right before the point where they should be in sync again, line up the part right of the line and press C again. A good place is a pause right before speech or a sudden sound.
3. Press Export (or Ctrl+E) and choose the output file.

What happens at a cut point:

- The delay got smaller (the second track has to move earlier): that much audio is cut out.
- The delay got bigger (there would be a gap): the audio just left of the position line is repeated to fill the gap, so everything right of the line stays in sync. The pause before the line should be at least as long as the gap.
- At the start, a positive delay puts silence before the second track and a negative one cuts its beginning.
- Every join gets a 5 ms equal-power crossfade centred on it, so there are no clicks and the timing stays sample-exact.

While you move the second track, a bar left of the position line shows what a cut point there would do: green for audio that would be repeated, red for audio that would be cut out, with the length in milliseconds. Cut points are drawn as orange lines, also in the overview bar.

The export reads the second track's original file and stream at full quality (all channels, its own sample rate, `-drc_scale 0` for AC-3 and E-AC-3), not the mono mixdown. It stretches it with sox like the stretch mode in the toolbar: Resample uses `sox speed`, Time-stretch uses `sox tempo`, both with the factor shown in the toolbar (output fps / input fps); Untouched does not stretch. Then it applies the cut points and writes a 24-bit PCM WAV (`pcm_s24le`, RF64 if it is over 4 GB). Next to it, `<second track name>_cutlist.txt` lists the cut points (position on the original in ms, delay after stretching in ms). The cut list is only written when you export. Opening another second track, swapping or closing the tracks clears the cut points.

## Requirements

ffmpeg and ffprobe. They are looked up next to the program, then in PATH, or you can set `ffmpeg_path` in `config.toml`. The folder can also be chosen in Decoding > ffmpeg folder….

sox is needed to export with Resample or Time-stretch. It is looked up next to ffmpeg, next to the program, then in PATH.

## Configuration

Settings are stored in `config.toml` next to the binary. Missing keys use the defaults.

| Key | Description | Default |
| --- | --- | --- |
| `theme` | `system`, `dark` or `light` | `system` |
| `ui_scale` | UI scaling in percent: 80 to 150 in steps of 10 | `100` |
| `font` | `inter-jetbrains`, `ibm-plex`, `geist`, `fira` (bundled font pairs), `egui` (Ubuntu and Hack) or `system` (the system's UI and monospace fonts) | `inter-jetbrains` |
| `icon_colors` | Draw the menu and button icons in colour | `true` |
| `decode_mode` | `upfront` or `on-demand` | `upfront` |
| `stretch_mode` | `resample`, `time-stretch` or `untouched` | `resample` |
| `input_fps` | Frame rate the second track was made for | `"25"` |
| `output_fps` | Frame rate to compare against | `"24000/1001"` |
| `zoom` | Each column is 10 ms * 2^-zoom | `0` |
| `brightness` | Average spectrogram brightness | `32.0` |
| `envelope` | Level meter: `off`, `rms` or `peak` | `rms` |
| `normalize` | Level meter normalisation: `off`, `peak` or `lufs` (upfront decoding only) | `off` |
| `normalize_peak_db` | Peak target in dB (-20 to 0) | `0.0` |
| `normalize_lufs` | Loudness target in LUFS (-40 to -5) | `-23.0` |
| `color_scheme` | Comparison colours: `hdaudio-tools`, `hdaudio-tools-improved`, `pitchcompare` or `custom` | `hdaudio-tools` |
| `custom_original` | Track 1 colour of the `custom` scheme, as `"#rrggbb"` | `"#ff0000"` |
| `custom_overlap` | Colour of the `custom` scheme where both tracks match | `"#f2cc00"` |
| `custom_second` | Track 2 colour of the `custom` scheme | `"#00ff00"` |
| `log_frequency` | Logarithmic frequency axis | `false` |
| `upfront_rate` | Sample rate of the upfront mixdown: `16000`, `32000` or `48000` | `16000` |
| `freq_zoom` | Vertical zoom step, 0 to 10 (visible span is 2^(-n/2) of the axis) | `0` |
| `freq_scroll` | Position of the visible frequency window, 0 (low end) to 1 | `0` |
| `max_frequency` | Highest frequency shown, in Hz | `8000` |
| `fft_window_ms` | FFT window length in ms | `43.0` |
| `show_position_line` | Draw the position line at the centre of the comparison area | `true` |
| `show_search_range` | Draw the dashed lines that mark the range searched by the S key | `true` |
| `step_unit` | Unit of `move_steps`: `columns` or `ms` | `columns` |
| `move_steps` | Steps of Left / Right, Up / Down, PgUp / PgDn and [ / ] | `[1, 10, 100, 1000]` |
| `play_seconds` | Length of the playback in seconds (0.5 to 60) | `5.461` |
| `play_volume_db` | Playback volume in dB (-30 to 12) | `0.0` |
| `play_split` | P plays the original left and the second track right | `true` |
| `meter_fraction` | Fraction of the height used by the level meter (0.05 to 0.6) | `0.15` |
| `low_frequencies_at_top` | Low frequencies at the top of the spectrogram | `false` |
| `meter_grows_down` | Level meter bars grow downward from the top edge | `false` |
| `meter_on_top` | Level meter above the spectrogram | `false` |
| `ffmpeg_path` | Path to ffmpeg; empty means next to the program, then PATH (also set by Decoding > ffmpeg folder…) | `""` |
| `last_dir` | Last folder used in the open dialog | `""` |
| `window_width` | Window width | `1400.0` |
| `window_height` | Window height | `820.0` |

## Download

Prebuilt packages are on the [GitHub Releases](https://github.com/pcrlnd/pitchcompare/releases) page:

- Windows x64
- Linux x64
- macOS universal

The macOS app is not signed. On first launch, right-click it and choose Open, or allow it in System Settings > Privacy & Security.

## Building from source

```
cargo build --release
```

On Linux no GTK is needed: file dialogs use the XDG desktop portal, with zenity as a fallback.

## Credits

- Inspired by compare2 from hdaudio-tools by A'rpi.
- Icons: [Lucide](https://lucide.dev) (ISC license, see `assets/fonts/LUCIDE-LICENSE.txt`).
- Fonts: Fira Sans, Fira Code, IBM Plex, Inter, JetBrains Mono, Geist (SIL Open Font License, see `assets/fonts/*-OFL.txt`).
