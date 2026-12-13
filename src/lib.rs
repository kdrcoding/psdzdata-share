//! One PSdZData for E-Sys and ISTA: pick the full pack, point ISTA's programming data path at it (registry,
//! both views, and every .reg file that would set it back), give E-Sys a C:\Data\psdzdata link when needed,
//! and undo all of it from one admin-only record. PSdZData itself is never copied, moved or deleted.

pub mod ui;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The ISTA setting that names the folder holding psdzdata (the parent, not psdzdata itself).
pub const VALUE: &str = "BMW.Rheingold.Programming.PsdzDataPath";
/// ISTA's own default, relative to ISTA\TesterGUI\bin\Release: ISTA\PSdZ\data.
pub const ISTA_DEFAULT: &str = r"..\..\..\PSdZ\data";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    R64,
    R32,
}

impl View {
    pub fn tag(self) -> &'static str {
        match self {
            View::R64 => "64",
            View::R32 => "32",
        }
    }
    fn from_tag(s: &str) -> Option<View> {
        match s {
            "64" => Some(View::R64),
            "32" => Some(View::R32),
            _ => None,
        }
    }
}

/// ISTA's Rheingold key, in the 64-bit and the 32-bit registry view.
pub trait Reg {
    /// The views that already have the Rheingold key (empty when ISTA never made one).
    fn views(&self) -> Vec<View>;
    fn get(&self, view: View) -> io::Result<Option<String>>;
    fn set(&mut self, view: View, value: &str) -> io::Result<()>;
    fn delete(&mut self, view: View) -> io::Result<()>;
}

/// Where the undo record lives. The real tool keeps it in HKLM (only administrators can write there),
/// never in a file a normal user could plant.
pub trait State {
    fn load(&self) -> io::Result<Option<String>>;
    fn save(&mut self, text: &str) -> io::Result<()>;
    fn clear(&mut self) -> io::Result<()>;
}

#[derive(Debug, Clone)]
pub struct Data {
    pub dir: PathBuf,
    pub real: PathBuf,
    pub version: Option<String>,
    pub full: bool,
    pub link: bool,
}

/// A psdzdata folder, or None when it has no mainseries folder.
pub fn inspect(dir: &Path) -> Option<Data> {
    if !dir.join("mainseries").is_dir() {
        return None;
    }
    Some(Data {
        dir: dir.to_path_buf(),
        real: canon(dir),
        version: sdp_version(dir),
        full: has_flash(dir),
        link: is_link(dir),
    })
}

/// What a person picked: the psdzdata folder itself, or the folder that holds it.
pub fn inspect_pick(p: &Path) -> Option<Data> {
    inspect(p).or_else(|| inspect(&p.join("psdzdata")))
}

/// "4.61.30" from the "SDP 4.61.30.ver" file.
pub fn sdp_version(dir: &Path) -> Option<String> {
    fs::read_dir(dir).ok()?.flatten().find_map(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        let low = name.to_ascii_lowercase();
        (low.starts_with("sdp ") && low.ends_with(".ver") && name.len() > 8)
            .then(|| name[4..name.len() - 4].trim().to_string())
    })
}

/// Full pack = real flash files in swe\swfl; lite packs ship without them.
fn has_flash(dir: &Path) -> bool {
    let Ok(rd) = fs::read_dir(dir.join("swe").join("swfl")) else { return false };
    rd.flatten()
        .filter(|e| e.metadata().map(|m| m.is_file() && m.len() > 1 << 20).unwrap_or(false))
        .take(20)
        .count()
        == 20
}

pub fn is_link(p: &Path) -> bool {
    fs::symlink_metadata(p).map(|m| m.file_type().is_symlink()).unwrap_or(false)
}

/// Drop the \\?\ prefix canonicalize adds, so paths read normally and work in the registry.
pub fn plain(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\UNC\") {
        Some(rest) => PathBuf::from(format!(r"\\{rest}")),
        None => PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()),
    }
}

fn canon(p: &Path) -> PathBuf {
    plain(&fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()))
}

fn same(a: &Path, b: &Path) -> bool {
    canon(a).to_string_lossy().eq_ignore_ascii_case(&canon(b).to_string_lossy())
}

fn named_psdzdata(p: &Path) -> bool {
    p.file_name().map(|n| n.to_string_lossy().eq_ignore_ascii_case("psdzdata")).unwrap_or(false)
}

#[derive(Debug, Clone)]
pub struct Ista {
    pub dir: PathBuf,
    pub version: Option<String>,
}

pub struct Machine {
    pub ista: Option<Ista>,
    /// Where E-Sys looks: C:\Data\psdzdata.
    pub esys_dir: PathBuf,
    pub esys_installed: bool,
    /// Other places a full pack may sit (other internal drives).
    pub extra: Vec<PathBuf>,
    /// .reg files that set ISTA's data path (found by find_files).
    pub reg_files: Vec<PathBuf>,
    /// .bat/.cmd/.ps1 files that set it: reported, never edited.
    pub scripts: Vec<PathBuf>,
    /// Folders only administrators can change (Program Files). .reg files are edited only in here.
    pub protected: Vec<PathBuf>,
}

/// `p` exists, no part of its path is a link, and it sits inside one of the admin-only `roots`.
/// A file a normal user can swap or redirect is never written by this (administrator) tool.
pub fn is_protected(p: &Path, roots: &[PathBuf]) -> bool {
    let Ok(c) = fs::canonicalize(p) else { return false };
    let c = plain(&c);
    if !eq_path(&c, p) {
        return false; // some part of the path is a link (or a short name): refuse
    }
    let low = PathBuf::from(c.to_string_lossy().to_ascii_lowercase());
    roots.iter().any(|r| {
        let r = PathBuf::from(canon(r).to_string_lossy().to_ascii_lowercase());
        low.starts_with(&r) && low != r
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    SetIsta { view: View, from: Option<String>, to: String },
    FixRegFile { path: PathBuf, from: String, to: String },
    MoveAside { from: PathBuf, to: PathBuf },
    Link { at: PathBuf, to: PathBuf },
}

#[derive(Debug)]
pub struct Plan {
    pub data: Data,
    pub ista_now: Option<String>,
    pub steps: Vec<Step>,
    pub notes: Vec<String>,
}

pub fn candidates(m: &Machine) -> Vec<PathBuf> {
    let mut v = vec![m.esys_dir.clone()];
    if let Some(i) = &m.ista {
        v.push(i.dir.join(r"PSdZ\data\psdzdata"));
        v.push(i.dir.join(r"PSdZ\data_swi\psdzdata"));
    }
    v.extend(m.extra.iter().cloned());
    v
}

/// Every full pack found, best first (a real folder before a link to it), each real folder once.
pub fn all_full(m: &Machine) -> Vec<Data> {
    let mut found: Vec<Data> = candidates(m).iter().filter_map(|p| inspect(p)).filter(|d| d.full).collect();
    found.sort_by_key(|d| d.link); // stable: keeps place order within real folders and within links
    let mut out: Vec<Data> = Vec::new();
    for d in found {
        if !out.iter().any(|o| o.real.to_string_lossy().eq_ignore_ascii_case(&d.real.to_string_lossy())) {
            out.push(d);
        }
    }
    out
}

fn major_minor(v: &str) -> String {
    v.split('.').take(2).collect::<Vec<_>>().join(".")
}

/// psdzdata -> psdzdata_before_share (then _2, _3 ...): never overwrite anything.
fn aside_name(p: &Path) -> PathBuf {
    let base = format!("{}_before_share", p.file_name().unwrap_or_default().to_string_lossy());
    numbered(p, &base)
}

fn reg_backup_name(p: &Path) -> PathBuf {
    let base = format!("{}.before_share", p.file_name().unwrap_or_default().to_string_lossy());
    numbered(p, &base)
}

fn numbered(p: &Path, base: &str) -> PathBuf {
    let mut n = 1;
    loop {
        let name = if n == 1 { base.to_string() } else { format!("{base}_{n}") };
        let cand = p.with_file_name(name);
        if fs::symlink_metadata(&cand).is_err() {
            return cand;
        }
        n += 1;
    }
}

/// The plan for this machine. `pick` is the folder the person chose; None = the best full pack found.
pub fn plan(m: &Machine, reg: &dyn Reg, pick: Option<&Path>) -> Result<Plan, String> {
    let data = match pick {
        Some(p) => {
            let d = inspect_pick(p).ok_or_else(|| {
                format!("{} is not a PSdZData folder (it has no mainseries folder).", p.display())
            })?;
            if !d.full {
                return Err(format!(
                    "{} is a lite PSdZData (no flash files in swe\\swfl). ISTA and E-Sys need the full pack to program.",
                    d.dir.display()
                ));
            }
            d
        }
        None => all_full(m).into_iter().next().ok_or_else(|| {
            let list: Vec<String> = candidates(m).iter().map(|p| format!("  {}", p.display())).collect();
            format!(
                "No full PSdZData found (a full pack has flash files in swe\\swfl). Looked in:\n{}",
                list.join("\n")
            )
        })?,
    };

    let mut steps = Vec::new();
    let mut notes = Vec::new();
    let esys = &m.esys_dir;
    let esys_is_data = same(esys, &data.real);
    let esys_full_other = !esys_is_data && inspect(esys).map(|d| d.full).unwrap_or(false);

    // ISTA (PSdZ) wants the folder that holds a folder named exactly "psdzdata".
    let mut need_esys_link = false;
    let holder = if named_psdzdata(&data.real) {
        data.real.parent().map(Path::to_path_buf)
    } else if named_psdzdata(&data.dir) {
        data.dir.parent().map(Path::to_path_buf)
    } else if esys_is_data {
        esys.parent().map(Path::to_path_buf)
    } else if esys_full_other {
        return Err(format!(
            "ISTA needs the data in a folder named psdzdata, and {} already holds another full PSdZData. \
             Rename {} to psdzdata, or pick {}.",
            esys.display(),
            data.dir.display(),
            esys.display()
        ));
    } else {
        need_esys_link = true;
        esys.parent().map(Path::to_path_buf)
    }
    .unwrap_or_default();

    let mut ista_now = None;
    if let Some(ista) = &m.ista {
        let want = if same(&holder, &ista.dir.join(r"PSdZ\data")) {
            ISTA_DEFAULT.to_string()
        } else {
            holder.to_string_lossy().into_owned()
        };
        let mut views = reg.views();
        if views.is_empty() {
            views.push(View::R64);
        }
        for (i, view) in views.into_iter().enumerate() {
            let now = reg.get(view).map_err(|e| format!("Cannot read ISTA's setting: {e}"))?;
            if i == 0 {
                ista_now = now.clone();
            }
            if now.as_deref().map(|n| n.eq_ignore_ascii_case(&want)) != Some(true) {
                steps.push(Step::SetIsta { view, from: now, to: want.clone() });
            }
        }
        for path in &m.reg_files {
            if let Some((from, _)) = read_reg_file(path).ok().and_then(|(text, _)| fix_reg_text(&text, &want)) {
                if is_protected(path, &m.protected) {
                    steps.push(Step::FixRegFile { path: path.clone(), from, to: want.clone() });
                } else {
                    notes.push(format!(
                        "{} sets ISTA's data path to {from} and can undo this fix when it is imported. It is in a folder \
                         other users can change, so the tool does not edit it: change that value to {want} yourself, or delete the file.",
                        path.display()
                    ));
                }
            }
        }
        for s in &m.scripts {
            notes.push(format!(
                "{} also sets ISTA's data path and can undo this fix when it runs. Edit that line or do not run it.",
                s.display()
            ));
        }
        if let (Some(iv), Some(dv)) = (&ista.version, &data.version) {
            if major_minor(iv) != major_minor(dv) {
                notes.push(format!(
                    "ISTA is {iv} but the PSdZData is {dv}. ISTA works best with data of its own version ({}.x).",
                    major_minor(iv)
                ));
            }
        }
    }

    if esys_is_data {
        // E-Sys already reads this pack.
    } else if !need_esys_link && !m.esys_installed {
        notes.push("E-Sys not found: no link made for E-Sys.".into());
    } else if esys_full_other {
        notes.push(format!("E-Sys keeps its own full copy at {}: left as it is.", esys.display()));
    } else {
        if fs::symlink_metadata(esys).is_ok() {
            steps.push(Step::MoveAside { from: esys.clone(), to: aside_name(esys) });
        }
        steps.push(Step::Link { at: esys.clone(), to: data.real.clone() });
    }

    Ok(Plan { data, ista_now, steps, notes })
}

// ---------- .reg files ----------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Enc {
    Utf16,
    Utf8 { bom: bool },
    Latin1,
}

pub fn decode(bytes: &[u8]) -> (String, Enc) {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        return (String::from_utf16_lossy(&units), Enc::Utf16);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        if let Ok(s) = std::str::from_utf8(rest) {
            return (s.to_string(), Enc::Utf8 { bom: true });
        }
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => (s.to_string(), Enc::Utf8 { bom: false }),
        // ANSI .reg (REGEDIT4): keep every byte as it was.
        Err(_) => (bytes.iter().map(|&b| b as char).collect(), Enc::Latin1),
    }
}

pub fn encode(text: &str, enc: Enc) -> Vec<u8> {
    match enc {
        Enc::Utf16 => {
            let mut out = vec![0xFF, 0xFE];
            for u in text.encode_utf16() {
                out.extend_from_slice(&u.to_le_bytes());
            }
            out
        }
        Enc::Utf8 { bom } => {
            let mut out = if bom { vec![0xEF, 0xBB, 0xBF] } else { vec![] };
            out.extend_from_slice(text.as_bytes());
            out
        }
        Enc::Latin1 => text.chars().map(|c| c as u32 as u8).collect(),
    }
}

pub fn read_reg_file(p: &Path) -> io::Result<(String, Enc)> {
    Ok(decode(&fs::read(p)?))
}

fn reg_unquote(s: &str) -> Option<String> {
    let inner = s.trim().strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            out.push(chars.next()?);
        } else {
            out.push(c);
        }
    }
    Some(out)
}

fn reg_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', r"\\").replace('"', "\\\""))
}

/// In a .reg file's Rheingold section(s), set PsdzDataPath to `want`. Returns (old value, new text),
/// or None when the file does not set it or already sets it to `want`.
pub fn fix_reg_text(text: &str, want: &str) -> Option<(String, String)> {
    let name = format!("\"{}\"", VALUE.to_ascii_lowercase());
    let mut in_rheingold = false;
    let mut old = None;
    let mut out = String::with_capacity(text.len() + 32);
    for line in text.split_inclusive('\n') {
        let t = line.trim();
        if t.starts_with('[') {
            let low = t.to_ascii_lowercase().replace(r"\wow6432node", "");
            in_rheingold = !t.starts_with("[-") && low.ends_with(r"\software\bmwgroup\ispi\rheingold]");
        } else if in_rheingold && t.to_ascii_lowercase().starts_with(&name) {
            if let Some(v) = t[name.len()..].trim_start().strip_prefix('=').and_then(reg_unquote) {
                if !v.eq_ignore_ascii_case(want) {
                    let eol = &line[line.trim_end_matches(['\r', '\n']).len()..];
                    out.push_str(&format!("\"{VALUE}\"={}{eol}", reg_quote(want)));
                    old = Some(v);
                    continue;
                }
            }
        }
        out.push_str(line);
    }
    old.map(|o| (o, out))
}

/// Files with one of `exts` under each root (to its depth) whose text names ISTA's data path setting.
/// Links are not followed; the walk stops after `max` entries so a huge disk cannot hang it.
pub fn find_files(roots: &[(PathBuf, usize)], exts: &[&str], max: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = 0usize;
    let mut stack: Vec<(PathBuf, usize)> = roots.to_vec();
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > max {
                return out;
            }
            let Ok(ft) = e.file_type() else { continue };
            let p = e.path();
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                if depth > 0 {
                    stack.push((p, depth - 1));
                }
                continue;
            }
            let ext = p.extension().map(|x| x.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if !exts.contains(&ext.as_str()) || e.metadata().map(|m| m.len() > 4 << 20).unwrap_or(true) {
                continue;
            }
            if let Ok(bytes) = fs::read(&p) {
                if decode(&bytes).0.to_ascii_lowercase().contains(&VALUE.to_ascii_lowercase())
                    && !out.iter().any(|o: &PathBuf| same(o, &p))
                {
                    out.push(p);
                }
            }
        }
    }
    out
}

// ---------- apply / undo ----------

/// Run the steps; each one is recorded as soon as it is done, so undo works after a half run.
pub fn apply(plan: &Plan, reg: &mut dyn Reg, state: &mut dyn State, protected: &[PathBuf]) -> io::Result<()> {
    for step in &plan.steps {
        let line = match step {
            Step::SetIsta { view, from, to } => {
                reg.set(*view, to)?;
                let old = from.as_ref().map(|v| format!("={v}")).unwrap_or_else(|| "-".into());
                format!("reg\t{}\t{old}", view.tag())
            }
            Step::FixRegFile { path, to, .. } => {
                if !is_protected(path, protected) {
                    return Err(io::Error::other(format!("{} is no longer in a protected folder", path.display())));
                }
                let (text, enc) = read_reg_file(path)?;
                let (_, fixed) = fix_reg_text(&text, to)
                    .ok_or_else(|| io::Error::other(format!("{} changed while running", path.display())))?;
                let backup = reg_backup_name(path);
                fs::copy(path, &backup)?;
                fs::write(path, encode(&fixed, enc))?;
                format!("regfile\t{}\t{}", path.display(), backup.display())
            }
            Step::MoveAside { from, to } => {
                fs::rename(from, to)?;
                format!("moved\t{}\t{}", from.display(), to.display())
            }
            Step::Link { at, to } => {
                if let Some(dir) = at.parent() {
                    fs::create_dir_all(dir)?;
                }
                junction::create(to, at)?;
                format!("link\t{}", at.display())
            }
        };
        let mut text = state.load()?.unwrap_or_default();
        text.push_str(&line);
        text.push('\n');
        state.save(&text)?;
    }
    Ok(())
}

fn eq_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

/// `p` sits next to `base` and is named `base` + `suffix` (or that plus _2, _3 ...), as this tool names it.
fn allowed(base: &Path, p: &Path, suffix: &str) -> bool {
    let want = format!("{}{suffix}", base.file_name().unwrap_or_default().to_string_lossy()).to_ascii_lowercase();
    let name = p.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    let name_ok = name == want
        || name
            .strip_prefix(&format!("{want}_"))
            .map(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            .unwrap_or(false);
    name_ok && p.parent().zip(base.parent()).map(|(a, b)| eq_path(a, b)).unwrap_or(false)
}

fn is_reg_path(p: &Path) -> bool {
    p.extension().map(|x| x.eq_ignore_ascii_case("reg")).unwrap_or(false)
}

/// Put everything back in reverse order. The whole record is checked first; anything this tool could not
/// have written stops the undo before it changes a thing. Only a link is ever removed, never a real folder.
pub fn undo(reg: &mut dyn Reg, state: &mut dyn State, esys_dir: &Path, protected: &[PathBuf]) -> io::Result<Vec<String>> {
    let text = state.load()?.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "nothing to undo"))?;
    let lines: Vec<Vec<&str>> =
        text.lines().filter(|l| !l.trim().is_empty()).map(|l| l.split('\t').collect()).collect();
    let old_value = |v: &str| v == "-" || v.starts_with('=');
    for p in &lines {
        let ok = match p.as_slice() {
            ["reg", v] => old_value(v), // 1.0.x record: 64-bit view
            ["reg", view, v] => View::from_tag(view).is_some() && old_value(v),
            ["regfile", path, backup] => {
                let (path, backup) = (Path::new(path), Path::new(backup));
                is_reg_path(path)
                    && allowed(path, backup, ".before_share")
                    && is_protected(backup, protected)
                    && (!path.exists() || is_protected(path, protected))
            }
            ["link", at] => eq_path(Path::new(at), esys_dir),
            ["moved", from, to] => {
                eq_path(Path::new(from), esys_dir) && allowed(esys_dir, Path::new(to), "_before_share")
            }
            _ => false,
        };
        if !ok {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("undo record not made by this tool: {}", p.join(" ")),
            ));
        }
    }
    let mut done = Vec::new();
    for p in lines.iter().rev() {
        let (view, v) = match p.as_slice() {
            ["reg", v] => (Some(View::R64), Some(*v)),
            ["reg", view, v] => (View::from_tag(view), Some(*v)),
            _ => (None, None),
        };
        if let (Some(view), Some(v)) = (view, v) {
            if v == "-" {
                reg.delete(view)?;
                done.push(format!("ISTA setting ({}-bit) removed, it had none before.", view.tag()));
            } else {
                reg.set(view, &v[1..])?;
                done.push(format!("ISTA setting ({}-bit) back to {}", view.tag(), &v[1..]));
            }
            continue;
        }
        match p.as_slice() {
            ["regfile", path, backup] => {
                let (path, backup) = (Path::new(path), Path::new(backup));
                if backup.is_file() {
                    fs::copy(backup, path)?;
                    fs::remove_file(backup)?;
                    done.push(format!("File back as it was: {}", path.display()));
                }
            }
            ["link", at] => {
                let at = Path::new(at);
                if is_link(at) {
                    fs::remove_dir(at)?; // removes the junction only, the data behind it stays
                    done.push(format!("Link removed: {}", at.display()));
                }
            }
            ["moved", from, to] => {
                let (from, to) = (Path::new(from), Path::new(to));
                if fs::symlink_metadata(from).is_err() && fs::symlink_metadata(to).is_ok() {
                    fs::rename(to, from)?;
                    done.push(format!("Folder back: {}", from.display()));
                }
            }
            _ => unreachable!("checked above"),
        }
    }
    state.clear()?;
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    struct FakeReg {
        keys: HashMap<&'static str, Option<String>>, // view tag -> value; key absent = no Rheingold key
    }
    impl FakeReg {
        fn with(view: View, v: Option<&str>) -> Self {
            let mut r = FakeReg::default();
            r.keys.insert(view.tag(), v.map(String::from));
            r
        }
        fn val(&self, view: View) -> Option<String> {
            self.keys.get(view.tag()).cloned().flatten()
        }
    }
    impl Reg for FakeReg {
        fn views(&self) -> Vec<View> {
            [View::R64, View::R32].into_iter().filter(|v| self.keys.contains_key(v.tag())).collect()
        }
        fn get(&self, v: View) -> io::Result<Option<String>> {
            Ok(self.val(v))
        }
        fn set(&mut self, v: View, value: &str) -> io::Result<()> {
            self.keys.insert(v.tag(), Some(value.into()));
            Ok(())
        }
        fn delete(&mut self, v: View) -> io::Result<()> {
            if let Some(x) = self.keys.get_mut(v.tag()) {
                *x = None;
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct Mem(Option<String>);
    impl State for Mem {
        fn load(&self) -> io::Result<Option<String>> {
            Ok(self.0.clone())
        }
        fn save(&mut self, t: &str) -> io::Result<()> {
            self.0 = Some(t.into());
            Ok(())
        }
        fn clear(&mut self) -> io::Result<()> {
            self.0 = None;
            Ok(())
        }
    }

    fn pack(dir: &Path, version: &str, full: bool) {
        fs::create_dir_all(dir.join("mainseries")).unwrap();
        fs::create_dir_all(dir.join(r"swe\swfl")).unwrap();
        fs::write(dir.join(format!("SDP {version}.ver")), "").unwrap();
        let big = vec![0u8; (1 << 20) + 1];
        for i in 0..if full { 20 } else { 3 } {
            fs::write(dir.join(format!(r"swe\swfl\f{i}.bin")), &big).unwrap();
        }
    }

    struct World {
        _t: tempfile::TempDir,
        root: PathBuf,
        m: Machine,
        state: Mem,
    }

    fn world(ista_version: &str) -> World {
        let t = tempfile::tempdir().unwrap();
        let root = plain(&fs::canonicalize(t.path()).unwrap());
        let ista = root.join("ISTA");
        fs::create_dir_all(ista.join(r"PSdZ\data_swi\psdzdata\mainseries")).unwrap();
        let m = Machine {
            ista: Some(Ista { dir: ista, version: Some(ista_version.into()) }),
            esys_dir: root.join(r"Data\psdzdata"),
            esys_installed: true,
            extra: vec![],
            reg_files: vec![],
            scripts: vec![],
            protected: vec![root.join("ISTA")],
        };
        World { state: Mem::default(), _t: t, root, m }
    }

    fn ista_pack(w: &World) -> PathBuf {
        w.m.ista.as_ref().unwrap().dir.join(r"PSdZ\data\psdzdata")
    }

    #[test]
    fn version_from_ver_file() {
        let w = world("4.61.30.1");
        pack(&w.m.esys_dir, "4.61.30", true);
        assert_eq!(sdp_version(&w.m.esys_dir).as_deref(), Some("4.61.30"));
    }

    #[test]
    fn data_in_c_data_points_ista_there_and_undo_restores() {
        let mut w = world("4.61.30.33973");
        pack(&w.m.esys_dir, "4.61.30", true);
        let mut reg = FakeReg::with(View::R64, Some(r"..\..\..\PSdZ\data_swi"));
        let p = plan(&w.m, &reg, None).unwrap();
        let want = w.root.join("Data").to_string_lossy().into_owned();
        assert_eq!(
            p.steps,
            vec![Step::SetIsta { view: View::R64, from: Some(r"..\..\..\PSdZ\data_swi".into()), to: want.clone() }]
        );
        assert!(p.notes.is_empty(), "{:?}", p.notes);
        apply(&p, &mut reg, &mut w.state, &w.m.protected).unwrap();
        assert_eq!(reg.val(View::R64).as_deref(), Some(want.as_str()));
        assert!(plan(&w.m, &reg, None).unwrap().steps.is_empty(), "second run has nothing to do");
        undo(&mut reg, &mut w.state, &w.m.esys_dir, &w.m.protected).unwrap();
        assert_eq!(reg.val(View::R64).as_deref(), Some(r"..\..\..\PSdZ\data_swi"));
        assert!(w.state.0.is_none());
    }

    #[test]
    fn both_registry_views_are_set_and_restored() {
        let mut w = world("4.61.30.1");
        pack(&ista_pack(&w), "4.61.30", true);
        let mut reg = FakeReg::with(View::R64, Some(r"..\..\..\PSdZ\data_swi"));
        reg.keys.insert("32", None);
        let p = plan(&w.m, &reg, None).unwrap();
        assert_eq!(p.steps.iter().filter(|s| matches!(s, Step::SetIsta { .. })).count(), 2);
        apply(&p, &mut reg, &mut w.state, &w.m.protected).unwrap();
        assert_eq!(reg.val(View::R32).as_deref(), Some(ISTA_DEFAULT));
        undo(&mut reg, &mut w.state, &w.m.esys_dir, &w.m.protected).unwrap();
        assert_eq!(reg.val(View::R32), None);
        assert_eq!(reg.val(View::R64).as_deref(), Some(r"..\..\..\PSdZ\data_swi"));
    }

    #[test]
    fn data_in_ista_gets_default_path_and_esys_link() {
        let mut w = world("4.61.30.1");
        let ip = ista_pack(&w);
        pack(&ip, "4.61.30", true);
        let mut reg = FakeReg::default();
        let p = plan(&w.m, &reg, None).unwrap();
        assert_eq!(p.steps[0], Step::SetIsta { view: View::R64, from: None, to: ISTA_DEFAULT.into() });
        assert!(matches!(&p.steps[1], Step::Link { at, .. } if at == &w.m.esys_dir));
        apply(&p, &mut reg, &mut w.state, &w.m.protected).unwrap();
        assert!(is_link(&w.m.esys_dir));
        assert_eq!(sdp_version(&w.m.esys_dir).as_deref(), Some("4.61.30"));
        undo(&mut reg, &mut w.state, &w.m.esys_dir, &w.m.protected).unwrap();
        assert_eq!(reg.val(View::R64), None);
        assert!(!w.m.esys_dir.exists());
        assert!(ip.join(r"swe\swfl\f0.bin").is_file(), "undo must never touch the data");
    }

    #[test]
    fn lite_pack_in_c_data_is_moved_aside_not_deleted() {
        let mut w = world("4.61.30.1");
        pack(&w.m.esys_dir, "4.61.30", false);
        pack(&ista_pack(&w), "4.61.30", true);
        let mut reg = FakeReg::with(View::R64, Some(ISTA_DEFAULT));
        let p = plan(&w.m, &reg, None).unwrap();
        assert_eq!(p.steps.len(), 2, "{:?}", p.steps);
        apply(&p, &mut reg, &mut w.state, &w.m.protected).unwrap();
        let aside = w.root.join(r"Data\psdzdata_before_share");
        assert!(aside.join("SDP 4.61.30.ver").is_file());
        undo(&mut reg, &mut w.state, &w.m.esys_dir, &w.m.protected).unwrap();
        assert!(!is_link(&w.m.esys_dir) && w.m.esys_dir.join(r"swe\swfl\f0.bin").is_file());
        assert!(!aside.exists());
    }

    #[test]
    fn link_already_there_counts_as_done() {
        let w = world("4.61.30.1");
        let ip = ista_pack(&w);
        pack(&ip, "4.61.30", true);
        fs::create_dir_all(w.root.join("Data")).unwrap();
        junction::create(&ip, &w.m.esys_dir).unwrap();
        let reg = FakeReg::with(View::R64, Some(ISTA_DEFAULT));
        let p = plan(&w.m, &reg, None).unwrap();
        assert!(p.steps.is_empty(), "{:?}", p.steps);
        assert!(!p.data.link, "the real folder is chosen, not the link");
        assert_eq!(all_full(&w.m).len(), 1, "one real folder, listed once");
    }

    #[test]
    fn no_full_pack_is_an_error_and_version_gap_is_a_note() {
        let w = world("4.62.11.1");
        pack(&w.m.esys_dir, "4.61.30", false);
        assert!(plan(&w.m, &FakeReg::default(), None).unwrap_err().contains("No full PSdZData"));
        pack(&w.m.esys_dir, "4.61.30", true);
        let p = plan(&w.m, &FakeReg::default(), None).unwrap();
        assert!(p.notes.iter().any(|n| n.contains("ISTA is 4.62.11.1 but the PSdZData is 4.61.30")));
    }

    #[test]
    fn no_esys_no_link() {
        let mut w = world("4.61.30.1");
        w.m.esys_installed = false;
        pack(&ista_pack(&w), "4.61.30", true);
        let p = plan(&w.m, &FakeReg::with(View::R64, Some(ISTA_DEFAULT)), None).unwrap();
        assert!(p.steps.is_empty());
        assert!(p.notes.iter().any(|n| n.contains("E-Sys not found")));
    }

    #[test]
    fn picked_folder_wins_and_parent_or_lite_are_handled() {
        let w = world("4.61.30.1");
        pack(&w.m.esys_dir, "4.63.11", true);
        let other = w.root.join(r"D\BMW\psdzdata");
        pack(&other, "4.61.30", true);
        let reg = FakeReg::with(View::R64, None);
        // Picking the folder that holds psdzdata works too.
        let p = plan(&w.m, &reg, Some(&w.root.join(r"D\BMW"))).unwrap();
        assert_eq!(p.data.version.as_deref(), Some("4.61.30"));
        assert!(matches!(&p.steps[0], Step::SetIsta { to, .. } if to == &w.root.join(r"D\BMW").to_string_lossy()));
        assert!(p.notes.iter().any(|n| n.contains("E-Sys keeps its own full copy")));
        let lite = w.root.join(r"L\psdzdata");
        pack(&lite, "4.61.30", false);
        assert!(plan(&w.m, &reg, Some(&lite)).unwrap_err().contains("lite"));
        assert!(plan(&w.m, &reg, Some(&w.root.join("nothing"))).unwrap_err().contains("not a PSdZData folder"));
    }

    #[test]
    fn folder_not_named_psdzdata_gets_a_psdzdata_link_for_ista() {
        let mut w = world("4.61.30.1");
        w.m.esys_installed = false; // the link is made for ISTA even without E-Sys
        let odd = w.root.join(r"D\psdzdata 4.61.30");
        pack(&odd, "4.61.30", true);
        let mut reg = FakeReg::with(View::R64, Some(r"..\..\..\PSdZ\data_swi"));
        let p = plan(&w.m, &reg, Some(&odd)).unwrap();
        let want = w.root.join("Data").to_string_lossy().into_owned();
        assert!(matches!(&p.steps[0], Step::SetIsta { to, .. } if to == &want));
        assert!(matches!(&p.steps[1], Step::Link { at, .. } if at == &w.m.esys_dir));
        apply(&p, &mut reg, &mut w.state, &w.m.protected).unwrap();
        assert!(w.root.join(r"Data\psdzdata\mainseries").is_dir());
        // ...but never over another full pack in C:\Data\psdzdata.
        let w2 = world("4.61.30.1");
        pack(&w2.m.esys_dir, "4.63.11", true);
        let odd2 = w2.root.join(r"D\pack");
        pack(&odd2, "4.61.30", true);
        assert!(plan(&w2.m, &FakeReg::default(), Some(&odd2)).unwrap_err().contains("Rename"));
    }

    const REG16: &str = "Windows Registry Editor Version 5.00\r\n\r\n[HKEY_LOCAL_MACHINE\\SOFTWARE\\BMWGroup\\ISPI\\Rheingold]\r\n\"BMW.Rheingold.OperationalMode\"=\"ISTA_PLUS\"\r\n\"BMW.Rheingold.Programming.PsdzDataPath\"=\"..\\\\..\\\\..\\\\PSdZ\\\\data_swi\"\r\n\r\n[HKEY_LOCAL_MACHINE\\SOFTWARE\\Other]\r\n\"BMW.Rheingold.Programming.PsdzDataPath\"=\"leave me\"\r\n";

    #[test]
    fn reg_text_fix_only_touches_the_rheingold_value() {
        let (old, new) = fix_reg_text(REG16, r"C:\Data").unwrap();
        assert_eq!(old, r"..\..\..\PSdZ\data_swi");
        assert!(new.contains("\"BMW.Rheingold.Programming.PsdzDataPath\"=\"C:\\\\Data\"\r\n"));
        assert!(new.contains("\"leave me\""), "other keys stay");
        assert!(new.contains("ISTA_PLUS"));
        assert_eq!(new.len(), REG16.len() - r"..\\..\\..\\PSdZ\\data_swi".len() + r"C:\\Data".len());
        assert!(fix_reg_text(&new, r"C:\Data").is_none(), "already right = no change");
        let wow = REG16.replace(r"\SOFTWARE\BMWGroup", r"\SOFTWARE\WOW6432Node\BMWGroup");
        assert!(fix_reg_text(&wow, r"C:\Data").is_some(), "32-bit view section too");
        let del = REG16.replace("[HKEY_LOCAL_MACHINE\\SOFTWARE\\BMWGroup", "[-HKEY_LOCAL_MACHINE\\SOFTWARE\\BMWGroup");
        assert!(fix_reg_text(&del, r"C:\Data").is_none(), "a delete-key section is left alone");
    }

    #[test]
    fn reg_files_utf16_and_ansi_round_trip_and_undo() {
        let mut w = world("4.61.30.1");
        pack(&ista_pack(&w), "4.61.30", true);
        let u16file = w.root.join(r"ISTA\ista settings.reg");
        fs::write(&u16file, encode(REG16, Enc::Utf16)).unwrap();
        let ansi = w.root.join(r"ISTA\old.reg");
        let outside = w.root.join("desktop.reg");
        fs::write(&outside, encode(REG16, Enc::Utf16)).unwrap();
        let ansi_text = REG16.replace("Windows Registry Editor Version 5.00", "REGEDIT4\r\n; caf\u{e9}");
        let ansi_bytes = encode(&ansi_text, Enc::Latin1);
        assert!(std::str::from_utf8(&ansi_bytes).is_err(), "really not UTF-8");
        fs::write(&ansi, &ansi_bytes).unwrap();
        let found = find_files(&[(w.root.clone(), 2)], &["reg"], 10_000);
        assert_eq!(found.len(), 3, "{found:?}");
        w.m.reg_files = found;
        let mut reg = FakeReg::with(View::R64, Some(ISTA_DEFAULT));
        let p = plan(&w.m, &reg, None).unwrap();
        assert_eq!(p.steps.iter().filter(|s| matches!(s, Step::FixRegFile { .. })).count(), 2, "{:?}", p.steps);
        assert!(p.notes.iter().any(|n| n.contains("desktop.reg") && n.contains("does not edit")), "{:?}", p.notes);
        apply(&p, &mut reg, &mut w.state, &w.m.protected).unwrap();
        let (t16, e16) = read_reg_file(&u16file).unwrap();
        assert_eq!(e16, Enc::Utf16);
        assert!(t16.contains(r#""BMW.Rheingold.Programming.PsdzDataPath"="..\\..\\..\\PSdZ\\data""#));
        let (ta, ea) = read_reg_file(&ansi).unwrap();
        assert_eq!(ea, Enc::Latin1);
        assert!(ta.contains("caf\u{e9}") && ta.contains(r#"PSdZ\\data""#));
        assert!(w.root.join(r"ISTA\ista settings.reg.before_share").is_file());
        assert_eq!(fs::read(&outside).unwrap(), encode(REG16, Enc::Utf16), "file outside Program Files untouched");
        undo(&mut reg, &mut w.state, &w.m.esys_dir, &w.m.protected).unwrap();
        assert_eq!(fs::read(&u16file).unwrap(), encode(REG16, Enc::Utf16));
        assert_eq!(fs::read(&ansi).unwrap(), ansi_bytes);
        assert!(!w.root.join(r"ISTA\ista settings.reg.before_share").exists());
    }

    #[test]
    fn scripts_are_reported_not_edited() {
        let mut w = world("4.61.30.1");
        pack(&ista_pack(&w), "4.61.30", true);
        let bat = w.root.join("start ista.bat");
        fs::write(&bat, format!("reg add HKLM\\SOFTWARE\\BMWGroup\\ISPI\\Rheingold /v {VALUE} /d x /f\r\n")).unwrap();
        w.m.scripts = find_files(&[(w.root.clone(), 0)], &["bat", "cmd", "ps1"], 1000);
        let p = plan(&w.m, &FakeReg::with(View::R64, Some(ISTA_DEFAULT)), None).unwrap();
        assert!(p.notes.iter().any(|n| n.contains("start ista.bat")));
    }

    #[test]
    fn planted_undo_record_is_refused_and_changes_nothing() {
        let w = world("4.61.30.1");
        let victim = w.root.join("victim");
        fs::create_dir_all(&victim).unwrap();
        let mut reg = FakeReg::with(View::R64, Some("keep"));
        for bad in [
            format!("reg\t64\t=x\nmoved\t{}\t{}\n", victim.display(), w.root.join("stolen").display()),
            format!("link\t{}\n", victim.display()),
            format!("moved\t{}\t{}\n", w.m.esys_dir.display(), w.root.join(r"Data\psdzdata_before_share_x").display()),
            format!("moved\t{}\t{}\n", w.m.esys_dir.display(), w.root.join(r"Other\psdzdata_before_share").display()),
            format!("regfile\t{}\t{}\n", w.root.join("a.reg").display(), w.root.join("evil.reg").display()),
            format!("regfile\t{}\t{}\n", w.root.join("a.exe").display(), w.root.join("a.exe.before_share").display()),
            "reg\t16\t=x\n".to_string(),
            {
                // Right names, but outside the protected folder: a user could have planted both files.
                let t = w.root.join("user.reg");
                fs::write(&t, "x").unwrap();
                fs::write(w.root.join("user.reg.before_share"), "y").unwrap();
                format!("regfile\t{}\t{}\n", t.display(), w.root.join("user.reg.before_share").display())
            },
            "run\tcalc.exe\n".to_string(),
        ] {
            let mut st = Mem(Some(bad.clone()));
            assert!(undo(&mut reg, &mut st, &w.m.esys_dir, &w.m.protected).is_err(), "accepted: {bad}");
            assert_eq!(reg.val(View::R64).as_deref(), Some("keep"), "reg touched by: {bad}");
            assert!(victim.is_dir() && st.0.is_some());
        }
    }

    #[test]
    fn protected_means_inside_and_no_links() {
        let w = world("4.61.30.1");
        let ista = w.m.ista.as_ref().unwrap().dir.clone();
        let inside = ista.join("a.reg");
        fs::write(&inside, "x").unwrap();
        assert!(is_protected(&inside, &w.m.protected));
        let out = w.root.join("b.reg");
        fs::write(&out, "x").unwrap();
        assert!(!is_protected(&out, &w.m.protected));
        assert!(!is_protected(&ista, &w.m.protected), "the root itself is not a file inside it");
        // A junction inside the protected folder that points outside is refused.
        let away = w.root.join("away");
        fs::create_dir_all(&away).unwrap();
        fs::write(away.join("c.reg"), "x").unwrap();
        junction::create(&away, ista.join("j")).unwrap();
        assert!(!is_protected(&ista.join(r"j\c.reg"), &w.m.protected));
    }

    #[test]
    fn old_1_0_record_still_undoes() {
        let w = world("4.61.30.1");
        let mut reg = FakeReg::with(View::R64, Some("new"));
        let mut st = Mem(Some("reg\t=old\n".into()));
        undo(&mut reg, &mut st, &w.m.esys_dir, &w.m.protected).unwrap();
        assert_eq!(reg.val(View::R64).as_deref(), Some("old"));
    }
}
