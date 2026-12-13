#![windows_subsystem = "windows"] // a window app; the command line (--scan, --yes, --undo) still prints when piped

use psdzdata_share::ui::{App, Backend, Scan};
use psdzdata_share::*;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use winreg::enums::*;
use winreg::RegKey;

const RHEINGOLD: &str = r"SOFTWARE\BMWGroup\ISPI\Rheingold";
const ISTA_KEY: &str = r"SOFTWARE\BMWGroup\ISPI\ISTA";
const BUSY: [&str; 4] = ["istagui.exe", "istaoperation.exe", "psdzservicehost.exe", "e-sys.exe"];
const STATE_KEY: &str = r"SOFTWARE\PSdZData Share";

/// PSDZ_SHARE_SANDBOX=<folder>: test run on fake folders and HKCU, never the real ISTA or E-Sys.
fn sandbox() -> Option<PathBuf> {
    std::env::var_os("PSDZ_SHARE_SANDBOX").map(PathBuf::from)
}

fn hive() -> RegKey {
    RegKey::predef(if sandbox().is_some() { HKEY_CURRENT_USER } else { HKEY_LOCAL_MACHINE })
}

fn flag(view: View) -> u32 {
    match view {
        View::R64 => KEY_WOW64_64KEY,
        View::R32 => KEY_WOW64_32KEY,
    }
}

fn missing(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound
}

struct RealReg;

impl Reg for RealReg {
    fn views(&self) -> Vec<View> {
        let hk = hive();
        [View::R64, View::R32]
            .into_iter()
            .filter(|v| hk.open_subkey_with_flags(RHEINGOLD, KEY_READ | flag(*v)).is_ok())
            .collect()
    }
    fn get(&self, view: View) -> io::Result<Option<String>> {
        match hive().open_subkey_with_flags(RHEINGOLD, KEY_READ | flag(view)) {
            Ok(k) => match k.get_value::<String, _>(VALUE) {
                Ok(v) => Ok(Some(v)),
                Err(e) if missing(&e) => Ok(None),
                Err(e) => Err(e),
            },
            Err(e) if missing(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn set(&mut self, view: View, value: &str) -> io::Result<()> {
        let (k, _) = hive().create_subkey_with_flags(RHEINGOLD, KEY_READ | KEY_WRITE | flag(view))?;
        k.set_value(VALUE, &value.to_string())
    }
    fn delete(&mut self, view: View) -> io::Result<()> {
        match hive()
            .open_subkey_with_flags(RHEINGOLD, KEY_READ | KEY_WRITE | flag(view))
            .and_then(|k| k.delete_value(VALUE))
        {
            Err(e) if missing(&e) => Ok(()),
            r => r,
        }
    }
}

/// The undo record, in HKLM: only administrators can write it (a file in ProgramData could be planted).
struct RegState;

impl State for RegState {
    fn load(&self) -> io::Result<Option<String>> {
        match hive()
            .open_subkey_with_flags(STATE_KEY, KEY_READ | KEY_WOW64_64KEY)
            .and_then(|k| k.get_value::<String, _>("Undo"))
        {
            Ok(v) => Ok(Some(v)),
            Err(e) if missing(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn save(&mut self, text: &str) -> io::Result<()> {
        let (k, _) = hive().create_subkey_with_flags(STATE_KEY, KEY_READ | KEY_WRITE | KEY_WOW64_64KEY)?;
        k.set_value("Undo", &text.to_string())
    }
    fn clear(&mut self) -> io::Result<()> {
        match hive().delete_subkey_with_flags(STATE_KEY, KEY_WOW64_64KEY) {
            Err(e) if missing(&e) => Ok(()),
            r => r,
        }
    }
}

fn ista_value(name: &str) -> Option<String> {
    let hk = hive();
    [KEY_WOW64_64KEY, KEY_WOW64_32KEY]
        .iter()
        .find_map(|f| hk.open_subkey_with_flags(ISTA_KEY, KEY_READ | f).ok()?.get_value::<String, _>(name).ok())
}

fn looks_like_ista(p: &Path) -> bool {
    p.join("PSdZ").is_dir() || p.join("TesterGUI").is_dir()
}

/// ISTA from its own registry entry (either view); else the usual install folders on every internal drive.
fn find_ista(drives: &[PathBuf]) -> Option<Ista> {
    let mut places: Vec<PathBuf> = ista_value("InstallLocation").map(PathBuf::from).into_iter().collect();
    match sandbox() {
        Some(s) => places.push(s.join("ISTA")),
        None => {
            for d in drives {
                places.push(d.join(r"Program Files\BMW\ISPI\TRIC\ISTA"));
                places.push(d.join(r"Program Files (x86)\BMW\ISPI\TRIC\ISTA"));
            }
        }
    }
    let dir = places.into_iter().find(|p| looks_like_ista(p))?;
    Some(Ista { dir, version: ista_value("ProductVersion") })
}

/// ISTA's built-in default from ISTAGUI.exe.config (used only when the registry has no value).
fn config_default(ista: &Path) -> Option<(PathBuf, String)> {
    let cfg = ista.join(r"TesterGUI\bin\Release\ISTAGUI.exe.config");
    let text = decode(&std::fs::read(&cfg).ok()?).0;
    let at = text.find(&format!("\"{VALUE}\""))?;
    let rest = &text[at..];
    let v = rest.find("value=\"")? + 7;
    let end = rest[v..].find('"')?;
    Some((cfg, rest[v..v + end].to_string()))
}

/// Fixed (internal) drives only: a USB stick is never picked as flash data on its own.
fn drives() -> Vec<PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_FIXED: u32 = 3;
    (b'C'..=b'Z')
        .map(|c| PathBuf::from(format!("{}:\\", c as char)))
        .filter(|p| {
            let wide: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
            unsafe { GetDriveTypeW(wide.as_ptr()) == DRIVE_FIXED }
        })
        .collect()
}

/// E-Sys folders are often named by version ("E-Sys 24.06"): any folder here holding E-Sys.exe or E-Sys.bat counts.
fn has_esys(root: &Path) -> bool {
    std::fs::read_dir(root)
        .map(|rd| {
            rd.flatten().any(|e| {
                let p = e.path();
                e.file_name().to_string_lossy().to_ascii_lowercase().starts_with("e-sys")
                    && (p.join("E-Sys.exe").is_file() || p.join("E-Sys.bat").is_file())
            })
        })
        .unwrap_or(false)
}

/// Where ISTA .reg files and start scripts usually sit.
fn search_roots(ista: Option<&Ista>, drives: &[PathBuf]) -> Vec<(PathBuf, usize)> {
    if let Some(s) = sandbox() {
        return vec![(s, 4)];
    }
    let mut roots = Vec::new();
    if let Some(i) = ista {
        // ...\BMW\ISPI holds ISTA and its tools.
        roots.push((i.dir.parent().and_then(Path::parent).unwrap_or(&i.dir).to_path_buf(), 8));
    }
    roots.push((PathBuf::from(r"C:\ProgramData\BMW"), 4));
    if let Ok(users) = std::fs::read_dir(r"C:\Users") {
        for u in users.flatten() {
            for sub in ["Desktop", "Documents", "Downloads", r"OneDrive\Desktop", r"OneDrive\Documents"] {
                roots.push((u.path().join(sub), 3));
            }
        }
    }
    for d in drives {
        roots.push((d.clone(), 1));
    }
    roots
}

/// Admin-only folders: Program Files (both). .reg files are edited only in here.
fn protected_roots() -> Vec<PathBuf> {
    if let Some(s) = sandbox() {
        return vec![s.join("ISTA")];
    }
    ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .chain([PathBuf::from(r"C:\Program Files"), PathBuf::from(r"C:\Program Files (x86)")])
        .collect()
}

fn machine() -> Machine {
    let drives = if sandbox().is_some() { vec![] } else { drives() };
    let ista = find_ista(&drives);
    let roots = search_roots(ista.as_ref(), &drives);
    let reg_files = if ista.is_some() { find_files(&roots, &["reg"], 400_000) } else { vec![] };
    let scripts = if ista.is_some() { find_files(&roots, &["bat", "cmd", "ps1"], 400_000) } else { vec![] };
    if let Some(s) = sandbox() {
        return Machine {
            esys_installed: has_esys(&s.join(r"EC-Apps\ESG")),
            esys_dir: s.join(r"Data\psdzdata"),
            ista,
            extra: vec![],
            reg_files,
            scripts,
            protected: protected_roots(),
        };
    }
    let esys_installed = drives.iter().any(|d| has_esys(&d.join(r"EC-Apps\ESG")) || has_esys(&d.join("EC-Apps")));
    let mut extra = vec![PathBuf::from(r"C:\EC-Apps\ESG\Data\psdzdata")];
    extra.extend(drives.iter().filter(|d| !d.starts_with("C:")).map(|d| d.join(r"Data\psdzdata")));
    Machine { ista, esys_dir: PathBuf::from(r"C:\Data\psdzdata"), esys_installed, extra, reg_files, scripts, protected: protected_roots() }
}

fn running() -> Vec<String> {
    let Ok(out) = Command::new("tasklist").args(["/FO", "CSV", "/NH"]).output() else { return vec![] };
    let mut names: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split(',').next())
        .map(|n| n.trim_matches('"').to_string())
        .filter(|n| BUSY.contains(&n.to_ascii_lowercase().as_str()))
        .collect();
    names.sort();
    names.dedup();
    names
}

fn describe(step: &Step) -> String {
    match step {
        Step::SetIsta { view, from, to } => format!(
            "ISTA ({}-bit registry): read programming data from {to}\n     (now: {})",
            view.tag(),
            from.as_deref().unwrap_or("not set, ISTA default")
        ),
        Step::FixRegFile { path, from, to } => format!(
            "Settings file {}: set the data path to {to} (now: {from}); a backup is kept next to it",
            path.display()
        ),
        Step::MoveAside { from, to } => format!(
            "E-Sys: rename {} to {} (lite or empty data, kept, not deleted)",
            from.display(),
            to.file_name().unwrap_or_default().to_string_lossy()
        ),
        Step::Link { at, to } => format!("Make {} a link to {} (no copy, no extra space)", at.display(), to.display()),
    }
}

fn read_line(prompt: &str) -> String {
    print!("{prompt}");
    io::stdout().flush().ok();
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line).ok();
    line.trim().to_string()
}

fn ask(question: &str) -> bool {
    read_line(&format!("{question} ")).eq_ignore_ascii_case("y")
}

/// The folder to use: --data <path>, or the person's choice from the list, a pasted path or the picker.
/// None = the first full pack found.
fn choose(m: &Machine, args: &[String], yes: bool) -> Result<Option<PathBuf>, String> {
    if let Some(i) = args.iter().position(|a| a == "--data") {
        return args.get(i + 1).map(|p| Some(PathBuf::from(p))).ok_or("--data needs a folder".into());
    }
    let found = all_full(m);
    if yes {
        return Ok(None);
    }
    if found.is_empty() {
        println!("No full PSdZData found where E-Sys and ISTA usually keep it.");
    } else {
        println!("Full PSdZData found:");
        for (i, d) in found.iter().enumerate() {
            println!("  {}. {}  {}", i + 1, d.version.as_deref().unwrap_or("(version unknown)"), d.dir.display());
        }
    }
    let prompt = if found.is_empty() {
        "Type P and press Enter to choose the PSdZData folder, or paste its path: ".to_string()
    } else if found.len() == 1 {
        "Press Enter to use it, type P to choose another folder, or paste a path: ".to_string()
    } else {
        format!("Press Enter to use 1, type a number (1-{}), type P to choose another folder, or paste a path: ", found.len())
    };
    let answer = read_line(&prompt);
    println!();
    let answer = answer.trim_matches('"');
    if answer.is_empty() {
        return if found.is_empty() { Err("Nothing changed.".into()) } else { Ok(None) };
    }
    if answer.eq_ignore_ascii_case("p") {
        return rfd::FileDialog::new()
            .set_title("Choose the PSdZData folder (psdzdata, or the folder that holds it)")
            .pick_folder()
            .map(Some)
            .ok_or("No folder chosen. Nothing changed.".into());
    }
    if let Ok(n) = answer.parse::<usize>() {
        return found.get(n.wrapping_sub(1)).map(|d| Some(d.dir.clone())).ok_or(format!("There is no number {n}."));
    }
    Ok(Some(PathBuf::from(answer)))
}

fn run(args: &[String]) -> Result<(), String> {
    let yes = args.iter().any(|a| a == "--yes");
    let mut reg = RealReg;
    let mut state = RegState;
    let has_state = state.load().map(|s| s.is_some()).unwrap_or(false);

    let mut undo_now = args.iter().any(|a| a == "--undo");
    if !undo_now && !yes && has_state {
        undo_now = read_line(
            "This tool changed this PC before. Type U and press Enter to put it back, or just press Enter to check again: ",
        )
        .eq_ignore_ascii_case("u");
        println!();
    }
    if undo_now {
        if !has_state {
            return Err("Nothing to undo: this tool has not changed anything on this PC.".into());
        }
        let busy = running();
        if !busy.is_empty() {
            return Err(format!("Close these first: {}", busy.join(", ")));
        }
        if !yes && !ask("Put ISTA and E-Sys back as they were? Type Y and press Enter:") {
            return Err("Nothing changed.".into());
        }
        for line in undo(&mut reg, &mut state, &esys_dir(), &protected_roots()).map_err(|e| format!("Undo stopped: {e}"))? {
            println!("  done: {line}");
        }
        println!("\nAll back as before.");
        return Ok(());
    }

    println!("Looking for ISTA, E-Sys and PSdZData...\n");
    let m = machine();
    match &m.ista {
        Some(i) => {
            println!("ISTA {} at {}", i.version.as_deref().unwrap_or("(version unknown)"), i.dir.display());
            if let Some((cfg, v)) = config_default(&i.dir) {
                println!("ISTA's built-in default ({}): {v}", cfg.file_name().unwrap_or_default().to_string_lossy());
            }
        }
        None => println!("ISTA: not found"),
    }
    println!("E-Sys: {}", if m.esys_installed { "found" } else { "not found" });
    if m.ista.is_none() {
        println!("\nISTA is not installed on this PC, so there is nothing to do. Run this tool on the PC that has ISTA.");
        return Ok(());
    }
    println!();
    let pick = choose(&m, args, yes)?;
    let p = plan(&m, &reg, pick.as_deref())?;
    println!("ISTA reads programming data from: {}", p.ista_now.as_deref().unwrap_or("not set (ISTA default)"));
    println!(
        "Using full PSdZData {} at {}{}",
        p.data.version.as_deref().unwrap_or("(version unknown)"),
        p.data.dir.display(),
        if p.data.link { format!(" (link to {})", p.data.real.display()) } else { String::new() }
    );
    for n in &p.notes {
        println!("Note: {n}");
    }
    if p.steps.is_empty() {
        println!(
            "\nNothing to change: ISTA already reads this PSdZData{}.",
            if m.esys_installed { ", and so does E-Sys" } else { "" }
        );
        return Ok(());
    }
    println!("\nThe tool will:");
    for (i, s) in p.steps.iter().enumerate() {
        println!("  {}. {}", i + 1, describe(s));
    }
    println!("To undo later: run the tool again and type U.");
    if args.iter().any(|a| a == "--scan") {
        return Ok(());
    }
    let busy = running();
    if !busy.is_empty() {
        return Err(format!("Close these first, then run the tool again: {}", busy.join(", ")));
    }
    if !yes && !ask("\nDo it? Type Y and press Enter:") {
        return Err("Nothing changed.".into());
    }
    apply(&p, &mut reg, &mut state, &m.protected).map_err(|e| format!("Stopped: {e}. Run the tool again and type U to put back what was done."))?;
    println!("\nDone. Start ISTA, then check Administration > Programming data.");
    Ok(())
}

struct RealBackend;

fn esys_dir() -> PathBuf {
    sandbox().map(|s| s.join(r"Data\psdzdata")).unwrap_or_else(|| PathBuf::from(r"C:\Data\psdzdata"))
}

impl Backend for RealBackend {
    fn scan(&self) -> Scan {
        let machine = machine();
        let config_default = machine.ista.as_ref().and_then(|i| config_default(&i.dir)).map(|(_, v)| v);
        Scan { machine, config_default }
    }
    fn plan(&self, m: &Machine, pick: Option<&Path>) -> Result<Plan, String> {
        plan(m, &RealReg, pick)
    }
    fn apply(&self, m: &Machine, p: &Plan) -> Result<(), String> {
        apply(p, &mut RealReg, &mut RegState, &m.protected).map_err(|e| e.to_string())
    }
    fn undo(&self) -> Result<Vec<String>, String> {
        undo(&mut RealReg, &mut RegState, &esys_dir(), &protected_roots()).map_err(|e| e.to_string())
    }
    fn has_undo(&self) -> bool {
        RegState.load().map(|s| s.is_some()).unwrap_or(false)
    }
    fn running(&self) -> Vec<String> {
        running()
    }
    fn pick_folder(&self) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title("Choose the PSdZData folder (psdzdata, or the folder that holds it)")
            .pick_folder()
    }
}

fn window() -> ExitCode {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("PSdZData Share")
            .with_inner_size([820.0, 680.0])
            .with_min_inner_size([640.0, 480.0]),
        ..Default::default()
    };
    match eframe::run_native("PSdZData Share", options, Box::new(|_| Ok(Box::new(App::new(std::sync::Arc::new(RealBackend)))))) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return window();
    }
    // A window app has no console of its own: print into the one it was started from.
    // Only when output is not already going to a file or pipe.
    unsafe {
        use windows_sys::Win32::System::Console::*;
        let h = GetStdHandle(STD_OUTPUT_HANDLE);
        if h.is_null() || h == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "psdzdata-share [--scan] [--yes] [--undo] [--data <folder>]\n  --scan          show what would change, change nothing\n  --yes           no questions (uses the first full PSdZData found)\n  --undo          put everything back\n  --data <folder> use this PSdZData folder"
        );
        return ExitCode::SUCCESS;
    }
    println!("PSdZData Share {} - one PSdZData for E-Sys and ISTA\n", env!("CARGO_PKG_VERSION"));
    let code = match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            println!("\n{e}");
            ExitCode::FAILURE
        }
    };
    if !args.iter().any(|a| a == "--yes") {
        print!("\nPress Enter to close.");
        io::stdout().flush().ok();
        io::stdin().lock().read_line(&mut String::new()).ok();
    }
    code
}
