use psdzdata_share::*;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use winreg::enums::*;
use winreg::RegKey;

const RHEINGOLD: &str = r"SOFTWARE\BMWGroup\ISPI\Rheingold";
const ISTA_KEY: &str = r"SOFTWARE\BMWGroup\ISPI\ISTA";
const ISTA_FALLBACK: &str = r"C:\Program Files\BMW\ISPI\TRIC\ISTA";
const BUSY: [&str; 4] = ["istagui.exe", "istaoperation.exe", "psdzservicehost.exe", "e-sys.exe"];

/// PSDZ_SHARE_SANDBOX=<folder>: test run on fake folders and HKCU, never the real ISTA or E-Sys.
fn sandbox() -> Option<PathBuf> {
    std::env::var_os("PSDZ_SHARE_SANDBOX").map(PathBuf::from)
}

fn hive() -> RegKey {
    RegKey::predef(if sandbox().is_some() { HKEY_CURRENT_USER } else { HKEY_LOCAL_MACHINE })
}

struct RealReg(u32);

impl RealReg {
    /// The registry view ISTA uses: the one that already has the Rheingold key, 64-bit first.
    fn pick() -> Self {
        let hk = hive();
        let has = |f| hk.open_subkey_with_flags(RHEINGOLD, KEY_READ | f).is_ok();
        RealReg(if !has(KEY_WOW64_64KEY) && has(KEY_WOW64_32KEY) { KEY_WOW64_32KEY } else { KEY_WOW64_64KEY })
    }
}

fn missing(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound
}

impl Reg for RealReg {
    fn get(&self) -> io::Result<Option<String>> {
        let hk = hive();
        match hk.open_subkey_with_flags(RHEINGOLD, KEY_READ | self.0) {
            Ok(k) => match k.get_value::<String, _>(VALUE) {
                Ok(v) => Ok(Some(v)),
                Err(e) if missing(&e) => Ok(None),
                Err(e) => Err(e),
            },
            Err(e) if missing(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn set(&mut self, value: &str) -> io::Result<()> {
        let hk = hive();
        let (k, _) = hk.create_subkey_with_flags(RHEINGOLD, KEY_READ | KEY_WRITE | self.0)?;
        k.set_value(VALUE, &value.to_string())
    }
    fn delete(&mut self) -> io::Result<()> {
        let hk = hive();
        match hk.open_subkey_with_flags(RHEINGOLD, KEY_READ | KEY_WRITE | self.0).and_then(|k| k.delete_value(VALUE)) {
            Err(e) if missing(&e) => Ok(()),
            r => r,
        }
    }
}

fn ista_value(name: &str) -> Option<String> {
    let hk = hive();
    [KEY_WOW64_64KEY, KEY_WOW64_32KEY].iter().find_map(|f| {
        hk.open_subkey_with_flags(ISTA_KEY, KEY_READ | f).ok()?.get_value::<String, _>(name).ok()
    })
}

fn find_ista() -> Option<Ista> {
    let dir = ista_value("InstallLocation")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .or_else(|| Some(sandbox().map(|s| s.join("ISTA")).unwrap_or_else(|| PathBuf::from(ISTA_FALLBACK))).filter(|p| p.is_dir()))?;
    Some(Ista { dir, version: ista_value("ProductVersion") })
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
fn has_esys(root: &std::path::Path) -> bool {
    std::fs::read_dir(root).map(|rd| {
        rd.flatten().any(|e| {
            let p = e.path();
            e.file_name().to_string_lossy().to_ascii_lowercase().starts_with("e-sys")
                && (p.join("E-Sys.exe").is_file() || p.join("E-Sys.bat").is_file())
        })
    }).unwrap_or(false)
}

fn machine() -> Machine {
    if let Some(s) = sandbox() {
        let esys_installed = has_esys(&s.join(r"EC-Apps\ESG"));
        return Machine { ista: find_ista(), esys_dir: s.join(r"Data\psdzdata"), esys_installed, extra: vec![] };
    }
    let drives = drives();
    let esys_installed = drives.iter().any(|d| has_esys(&d.join(r"EC-Apps\ESG")) || has_esys(&d.join("EC-Apps")));
    let mut extra = vec![PathBuf::from(r"C:\EC-Apps\ESG\Data\psdzdata")];
    extra.extend(drives.iter().filter(|d| !d.starts_with("C:")).map(|d| d.join(r"Data\psdzdata")));
    Machine { ista: find_ista(), esys_dir: PathBuf::from(r"C:\Data\psdzdata"), esys_installed, extra }
}

const STATE_KEY: &str = r"SOFTWARE\PSdZData Share";

/// The undo record, in HKLM: only administrators can write it (a file in ProgramData could be planted).
struct RegState;

impl State for RegState {
    fn load(&self) -> io::Result<Option<String>> {
        match hive().open_subkey_with_flags(STATE_KEY, KEY_READ | KEY_WOW64_64KEY).and_then(|k| k.get_value::<String, _>("Undo")) {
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
        Step::SetIsta { from, to } => format!(
            "ISTA: read programming data from {to}\n     (now: {})",
            from.as_deref().unwrap_or("not set, ISTA default")
        ),
        Step::MoveAside { from, to } => format!(
            "E-Sys: rename {} to {} (lite or empty data, kept, not deleted)",
            from.display(),
            to.file_name().unwrap_or_default().to_string_lossy()
        ),
        Step::Link { at, to } => format!("E-Sys: make {} a link to {} (no copy, no extra space)", at.display(), to.display()),
    }
}

fn ask(question: &str) -> bool {
    print!("{question} ");
    io::stdout().flush().ok();
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line).ok();
    line.trim().eq_ignore_ascii_case("y")
}

fn run(args: &[String]) -> Result<(), String> {
    let yes = args.iter().any(|a| a == "--yes");
    let mut reg = RealReg::pick();
    let mut state = RegState;
    let has_state = state.load().map(|s| s.is_some()).unwrap_or(false);

    let mut undo_now = args.iter().any(|a| a == "--undo");
    if !undo_now && !yes && has_state {
        print!("This tool changed this PC before. Type U and press Enter to put it back, or just press Enter to check again: ");
        io::stdout().flush().ok();
        let mut line = String::new();
        io::stdin().lock().read_line(&mut line).ok();
        undo_now = line.trim().eq_ignore_ascii_case("u");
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
        for line in undo(&mut reg, &mut state, &machine().esys_dir).map_err(|e| format!("Undo stopped: {e}"))? {
            println!("  done: {line}");
        }
        println!("\nAll back as before.");
        return Ok(());
    }

    let m = machine();
    match &m.ista {
        Some(i) => println!("ISTA {} at {}", i.version.as_deref().unwrap_or("(version unknown)"), i.dir.display()),
        None => println!("ISTA: not found"),
    }
    println!("E-Sys: {}", if m.esys_installed { "found" } else { "not found" });
    let p = plan(&m, &reg)?;
    if m.ista.is_some() {
        println!("ISTA reads programming data from: {}", p.ista_now.as_deref().unwrap_or("not set (ISTA default)"));
    }
    println!(
        "Full PSdZData {} at {}{}",
        p.data.version.as_deref().unwrap_or("(version unknown)"),
        p.data.dir.display(),
        if p.data.link { format!(" (link to {})", p.data.real.display()) } else { String::new() }
    );
    for n in &p.notes {
        println!("Note: {n}");
    }
    if p.steps.is_empty() {
        if m.ista.is_none() {
            println!("\nISTA is not installed on this PC, so there is nothing to do. Run this tool on the PC that has ISTA.");
        } else {
            println!("\nNothing to change: ISTA already reads this PSdZData{}.", if m.esys_installed { ", and so does E-Sys" } else { "" });
        }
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
    apply(&p, &mut reg, &mut state).map_err(|e| format!("Stopped: {e}. Run with --undo to put back what was done."))?;
    println!("\nDone. Start ISTA, then check Administration > Programming data.");
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("psdzdata-share [--scan] [--yes] [--undo]\n  --scan  show what would change, change nothing\n  --yes   no questions\n  --undo  put everything back");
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
