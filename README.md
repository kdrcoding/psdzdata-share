# PSdZData Share

One PSdZData for E-Sys and ISTA on the same Windows PC. No second copy, no 300 GB twice.

Many ISTA installs read programming data from their small `PSdZ\data_swi` folder, so ISTA never sees the full PSdZData you already have for E-Sys (Administration > Programming data stays empty). This tool fixes that in one step.

## What it does

1. Finds your full PSdZData (the one with flash files): `C:\Data\psdzdata`, ISTA's `PSdZ\data\psdzdata`, or `X:\Data\psdzdata` on another internal drive (never a USB stick).
2. **ISTA:** sets ISTA's programming data path (`BMW.Rheingold.Programming.PsdzDataPath` in `HKLM\SOFTWARE\BMWGroup\ISPI\Rheingold`) to that pack. The old value is saved first.
3. **E-Sys:** if the full pack sits in the ISTA folder and E-Sys has none, it makes `C:\Data\psdzdata` a folder link to it. A lite or empty `C:\Data\psdzdata` is renamed to `psdzdata_before_share`, never deleted.
4. Warns when ISTA and the data are different versions (ISTA 4.61 wants PSdZData 4.61.x).

It never deletes, moves or copies PSdZData. Everything it changes is recorded in `HKLM\SOFTWARE\PSdZData Share` (only administrators can write there), and undo only accepts the exact paths the tool itself makes.

## Use

1. Close ISTA and E-Sys.
2. Download `psdzdata-share.exe` from [Releases](../../releases) and double-click it (it asks for administrator rights: ISTA's setting is in HKLM).
3. Read what it found and what it will do, type `Y`, press Enter.
4. Start ISTA and check Administration > Programming data.

Windows may show "Windows protected your PC": click **More info > Run anyway**.

**Undo:** run it again and type `U`. Links it made are removed, renamed folders get their name back, ISTA's setting goes back to the old value.

Command line: `psdzdata-share.exe --scan` (show only), `--yes` (no questions), `--undo`.

## Build

```
cargo test
cargo build --release
```

Made by [E-Sys MAX](https://esysmax.com), the E-Sys launcher for BMW F and G series coding. Not made by or connected to BMW. ISTA and E-Sys are BMW software; use them under your own licence.
