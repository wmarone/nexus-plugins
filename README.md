# nexus-plugins

Plugins for `nexus-cli`, built against the C ABI in
[`nexus-plugin-api`](../nexus-plugin-api).

| Crate | Plugin name | Kind | What it does |
|---|---|---|---|
| `winbuttons` | `winbuttons` | button | Windows-styled push button that runs a program |
| `histogram` | `histogram` | visual | One data series over time, as bars or a smooth area |
| `winscroll` | `winscroll` | scroll bar | Windows-styled horizontal scroll bar (no effect outside itself yet) |
| `common` | | library | Shared ABI glue, drawing and config parsing. All `unsafe` code is here |

## Building

```
cargo build --release
cargo test
```

For Windows, from Linux or WSL:

```
cargo xwin build --release --target x86_64-pc-windows-msvc
```

Copy the libraries (`winbuttons.dll`, `histogram.dll`, `winscroll.dll`, or
`lib*.so` on Linux) into the `plugins` folder next to the executable.

## Configuration

Each block below goes in the instance's `config` key. Unknown keys are errors.
Colors are `"#RRGGBB"` or `"#RGB"`. All three plugins draw 10 to 48 px tall.

```yaml
screens:
  main:
    sections:
      - name: notepad
        width: 160
        plugin: winbuttons
        config:
          target: notepad.exe
          text: Notepad
      - name: scroll
        width: 240
        plugin: winscroll
        config:
          style: win7
      - name: cpu
        width: 240
        plugin: histogram
        source: cpu.total   # needs a data source named `cpu`
        config:
          style: smooth
```

### winbuttons

Width 10 to 640 px.

| Key | Default | Meaning |
|---|---|---|
| `style` | `win95` | `win30`, `win31`, `win95` or `win7` |
| `verb` | `run` | `run` is the only verb so far |
| `target` | required | Command line. Double quotes group words; there are no escapes |
| `text` | empty | Caption |
| `font` | system UI font | Font family |
| `size` | `30` | Text height, 6 to 48 px |
| `color` | `#000000` | Text color |

A bare program name is looked up on `PATH`. A relative path containing a folder
is relative to the config file's folder.

The button fires when the finger lifts over it. Sliding off or a lost touch
cancels. If the program cannot start, `touch` returns an error, and the host
decides whether to keep the instance.

### histogram

Width 10 to 640 px. `source` must select exactly one series. The newest sample
is at the right edge, older ones that do not fit are dropped, and the area with
no data stays transparent.

| Key | Default | Meaning |
|---|---|---|
| `style` | `bars` | `bars` or `smooth` |
| `color` | `#40c860` | Bar or line color |
| `bar-width` | `4` | `bars` only, px |
| `gap` | `2` | `bars` only, px between bars |
| `step` | `8` | `smooth` only, px between samples |
| `min`, `max` | see below | Ends of the scale |

Each end of the scale comes from the config, else from the series description,
else from the visible data (the bottom is zero unless the data goes below it).
Values off the scale are clamped. NaN and infinity leave a hole.

### winscroll

Width 64 to 640 px.

| Key | Default | Meaning |
|---|---|---|
| `style` | `win95` | `win30`, `win31`, `win95` or `win7` |
| `range` | `100` | Positions run from 0 to this (at most 1000000) |
| `page` | `10` | Distance for a tap on the track; also sizes the thumb |
| `line` | `1` | Distance for a tap on an arrow |
| `position` | `0` | Starting position |

Arrows and the track repeat while held, and the thumb can be dragged. The
position is held in the instance only: it drives nothing and resets on restart.

## Adding a plugin

Add a `cdylib` crate, implement `nexus_plugin_common::Plugin`, and call
`export_plugin!`. Tests can drive it through the C ABI with
`nexus_plugin_common::testing::Harness` (feature `testing`). Data sources are
not covered yet: the glue has no `get_series` or `poll`.
