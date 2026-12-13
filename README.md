# PSdZData Share

One PSdZData for E-Sys and ISTA on the same Windows PC. No second copy, no 300 GB twice.

Many ISTA installs read programming data from their small `PSdZ\data_swi` folder, so ISTA never sees the full PSdZData you already have for E-Sys (Administration > Programming data stays empty). This app fixes that in one click.

![PSdZData Share](tests/snapshots/main.png)

## What it does

1. **Finds ISTA** (ISTA+ 4.x) from its own registry entry, or in `Program Files\BMW\ISPI\TRIC\ISTA` on any internal drive. Shows ISTA's current data path and the default in `ISTAGUI.exe.config`.
2. **Lists every full PSdZData** it finds (the ones with flash files): `C:\Data\psdzdata`, ISTA's `PSdZ\data\psdzdata`, `C:\EC-Apps\ESG\Data\psdzdata`, `X:\Data\psdzdata` on other internal drives (never a USB stick). You pick one: press Enter for the first, type a number, paste a path, or type `P` to choose a folder. A lite pack is refused.
3. **ISTA registry:** sets `BMW.Rheingold.Programming.PsdzDataPath` (in `HKLM\SOFTWARE\BMWGroup\ISPI\Rheingold`, 64-bit and 32-bit view) to your pack. Old values are saved.
4. **ISTA .reg files:** finds `.reg` files that set this value (ISTA folder, Desktop, Documents, Downloads, drive roots), for example a loader that imports `data_swi` at every start. Files inside `Program Files` (where only administrators can write) are fixed too, with a backup `name.reg.before_share`; UTF-16 and ANSI files stay in their format. Files anywhere else are shown with the value to change, not edited: this tool runs as administrator and never writes where another user could swap the file.
5. **Start scripts** (`.bat`, `.cmd`, `.ps1`) that set the value are shown, not edited.
6. **E-Sys:** if E-Sys has no full pack in `C:\Data\psdzdata`, that becomes a folder link to your pack. A lite or empty `C:\Data\psdzdata` is renamed to `psdzdata_before_share`, never deleted. If your folder is not named `psdzdata` (e.g. `D:\BMW\psdzdata 4.61`), the same link gives ISTA the name it needs.
7. Warns when ISTA and the data are different versions (ISTA 4.61 wants PSdZData 4.61.x).

It never deletes, moves or copies PSdZData. Everything it changes is recorded in `HKLM\SOFTWARE\PSdZData Share` (only administrators can write there), and undo only accepts the exact paths the tool itself makes.

## Use

1. Close ISTA and E-Sys.
2. Download `psdzdata-share.exe` from [Releases](../../releases) and double-click it. Windows asks for administrator rights (ISTA's setting is in HKLM). If Windows shows "Windows protected your PC", click **More info > Run anyway**.
3. The app looks at the PC and shows ISTA, E-Sys and every full PSdZData it found. Click the one to use, or **Choose folder...** to pick another.
4. Read **What will change**, then click **Apply changes**.
5. Start ISTA and check Administration > Programming data.

![After Apply](tests/snapshots/done.png)

**Undo:** open the app again and click **Undo previous changes** (click twice to confirm). Links it made are removed, renamed folders get their name back, `.reg` files and ISTA's setting go back exactly as they were.

On a PC without ISTA it says so and changes nothing:

![No ISTA](tests/snapshots/no-ista.png)

Command line (for scripts): `--scan` (show only), `--yes` (no questions, first pack found), `--data <folder>` (use this folder), `--undo`.
## Build

```
cargo test          # also redraws the screenshots in tests/snapshots (UPDATE_SNAPSHOTS=force)
cargo build --release
```

Made by [E-Sys MAX](https://esysmax.com), the E-Sys launcher for BMW F and G series coding. Not made by or connected to BMW. ISTA and E-Sys are BMW software; use them under your own licence.
