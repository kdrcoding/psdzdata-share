//! One PSdZData for E-Sys and ISTA: find the full pack, point ISTA's programming data path at it,
//! give E-Sys a C:\Data\psdzdata link when it has none, and undo all of it from one state file.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The ISTA setting that names the folder holding psdzdata (the parent, not psdzdata itself).
pub const VALUE: &str = "BMW.Rheingold.Programming.PsdzDataPath";
/// ISTA's own default, relative to ISTA\TesterGUI\bin\Release: ISTA\PSdZ\data.
pub const ISTA_DEFAULT: &str = r"..\..\..\PSdZ\data";

pub trait Reg {
    fn get(&self) -> io::Result<Option<String>>;
    fn set(&mut self, value: &str) -> io::Result<()>;
    fn delete(&mut self) -> io::Result<()>;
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
        real: plain(&fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())),
        version: sdp_version(dir),
        full: has_flash(dir),
        link: is_link(dir),
    })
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

fn same(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| plain(&fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
    canon(a).to_string_lossy().eq_ignore_ascii_case(&canon(b).to_string_lossy())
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
    /// Other places a full pack may sit (other drives).
    pub extra: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    SetIsta { from: Option<String>, to: String },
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

fn major_minor(v: &str) -> String {
    v.split('.').take(2).collect::<Vec<_>>().join(".")
}

pub fn plan(m: &Machine, reg: &dyn Reg) -> Result<Plan, String> {
    let looked = candidates(m);
    let found: Vec<Data> = looked.iter().filter_map(|p| inspect(p)).filter(|d| d.full).collect();
    // A real folder beats a link to it; earlier places beat later ones.
    let data = found
        .iter()
        .find(|d| !d.link)
        .or(found.first())
        .cloned()
        .ok_or_else(|| {
            let list: Vec<String> = looked.iter().map(|p| format!("  {}", p.display())).collect();
            format!("No full PSdZData found (a full pack has flash files in swe\\swfl). Looked in:\n{}", list.join("\n"))
        })?;

    let mut steps = Vec::new();
    let mut notes = Vec::new();
    let mut ista_now = None;

    if let Some(ista) = &m.ista {
        let now = reg.get().map_err(|e| format!("Cannot read ISTA's setting: {e}"))?;
        let parent = data.real.parent().map(Path::to_path_buf).unwrap_or_default();
        let want = if same(&parent, &ista.dir.join(r"PSdZ\data")) {
            ISTA_DEFAULT.to_string()
        } else {
            parent.to_string_lossy().into_owned()
        };
        if now.as_deref().map(|n| n.eq_ignore_ascii_case(&want)) != Some(true) {
            steps.push(Step::SetIsta { from: now.clone(), to: want });
        }
        ista_now = now;
        if let (Some(iv), Some(dv)) = (&ista.version, &data.version) {
            if major_minor(iv) != major_minor(dv) {
                notes.push(format!(
                    "ISTA is {iv} but the PSdZData is {dv}. ISTA works best with data of its own version ({}.x).",
                    major_minor(iv)
                ));
            }
        }
    } else {
        notes.push("ISTA not found: nothing to change for ISTA.".into());
    }

    let esys = &m.esys_dir;
    if same(esys, &data.real) {
        // E-Sys already reads this pack.
    } else if !m.esys_installed {
        notes.push("E-Sys not found: no link made for E-Sys.".into());
    } else if inspect(esys).map(|d| d.full).unwrap_or(false) {
        notes.push(format!("E-Sys keeps its own full copy at {}: left as it is.", esys.display()));
    } else {
        if fs::symlink_metadata(esys).is_ok() {
            steps.push(Step::MoveAside { from: esys.clone(), to: aside_name(esys) });
        }
        steps.push(Step::Link { at: esys.clone(), to: data.real.clone() });
    }

    Ok(Plan { data, ista_now, steps, notes })
}

/// psdzdata -> psdzdata_before_share (then _2, _3 ...): never overwrite anything.
fn aside_name(p: &Path) -> PathBuf {
    let base = format!("{}_before_share", p.file_name().unwrap_or_default().to_string_lossy());
    let mut n = 1;
    loop {
        let name = if n == 1 { base.clone() } else { format!("{base}_{n}") };
        let cand = p.with_file_name(name);
        if fs::symlink_metadata(&cand).is_err() {
            return cand;
        }
        n += 1;
    }
}

/// Where the undo record lives. The real tool keeps it in HKLM (only administrators can write there),
/// never in a file a normal user could plant.
pub trait State {
    fn load(&self) -> io::Result<Option<String>>;
    fn save(&mut self, text: &str) -> io::Result<()>;
    fn clear(&mut self) -> io::Result<()>;
}

/// Run the steps; each one is recorded as soon as it is done, so undo works after a half run.
pub fn apply(plan: &Plan, reg: &mut dyn Reg, state: &mut dyn State) -> io::Result<()> {
    for step in &plan.steps {
        let line = match step {
            Step::SetIsta { from, to } => {
                reg.set(to)?;
                format!("reg\t{}", from.as_ref().map(|v| format!("={v}")).unwrap_or_else(|| "-".into()))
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

/// Only the paths this tool makes: the E-Sys folder itself and its _before_share names next to it.
fn allowed(esys_dir: &Path, p: &Path, aside: bool) -> bool {
    let eq = |a: &Path, b: &Path| a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy());
    if !aside {
        return eq(p, esys_dir);
    }
    let base = format!("{}_before_share", esys_dir.file_name().unwrap_or_default().to_string_lossy()).to_ascii_lowercase();
    let name = p.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    let suffix_ok = name == base
        || name.strip_prefix(&format!("{base}_")).map(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).unwrap_or(false);
    suffix_ok && p.parent().zip(esys_dir.parent()).map(|(a, b)| eq(a, b)).unwrap_or(false)
}

/// Put everything back in reverse order. The whole record is checked first; anything this tool could not
/// have written stops the undo before it changes a thing. Only a link is ever removed, never a real folder.
pub fn undo(reg: &mut dyn Reg, state: &mut dyn State, esys_dir: &Path) -> io::Result<Vec<String>> {
    let text = state.load()?.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "nothing to undo"))?;
    let lines: Vec<Vec<&str>> =
        text.lines().filter(|l| !l.trim().is_empty()).map(|l| l.split('\t').collect()).collect();
    for p in &lines {
        let ok = match p.as_slice() {
            ["reg", v] => *v == "-" || v.starts_with('='),
            ["link", at] => allowed(esys_dir, Path::new(at), false),
            ["moved", from, to] => allowed(esys_dir, Path::new(from), false) && allowed(esys_dir, Path::new(to), true),
            _ => false,
        };
        if !ok {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("undo record not made by this tool: {}", p.join(" "))));
        }
    }
    let mut done = Vec::new();
    for p in lines.iter().rev() {
        match p.as_slice() {
            ["reg", "-"] => {
                reg.delete()?;
                done.push("ISTA setting removed (it had none before).".into());
            }
            ["reg", v] => {
                reg.set(&v[1..])?;
                done.push(format!("ISTA setting back to {}", &v[1..]));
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

    #[derive(Default)]
    struct FakeReg(Option<String>);
    impl Reg for FakeReg {
        fn get(&self) -> io::Result<Option<String>> { Ok(self.0.clone()) }
        fn set(&mut self, v: &str) -> io::Result<()> { self.0 = Some(v.into()); Ok(()) }
        fn delete(&mut self) -> io::Result<()> { self.0 = None; Ok(()) }
    }

    #[derive(Default)]
    struct Mem(Option<String>);
    impl State for Mem {
        fn load(&self) -> io::Result<Option<String>> { Ok(self.0.clone()) }
        fn save(&mut self, t: &str) -> io::Result<()> { self.0 = Some(t.into()); Ok(()) }
        fn clear(&mut self) -> io::Result<()> { self.0 = None; Ok(()) }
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

    struct World { _t: tempfile::TempDir, root: PathBuf, m: Machine, state: Mem }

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
        };
        World { state: Mem::default(), _t: t, root, m }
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
        let mut reg = FakeReg(Some(r"..\..\..\PSdZ\data_swi".into()));
        let p = plan(&w.m, &reg).unwrap();
        let want = w.root.join("Data").to_string_lossy().into_owned();
        assert_eq!(p.steps, vec![Step::SetIsta { from: reg.0.clone(), to: want.clone() }]);
        assert!(p.notes.is_empty(), "{:?}", p.notes);
        apply(&p, &mut reg, &mut w.state).unwrap();
        assert_eq!(reg.0.as_deref(), Some(want.as_str()));
        // Second run: nothing left to do.
        assert!(plan(&w.m, &reg).unwrap().steps.is_empty());
        undo(&mut reg, &mut w.state, &w.m.esys_dir).unwrap();
        assert_eq!(reg.0.as_deref(), Some(r"..\..\..\PSdZ\data_swi"));
        assert!(w.state.0.is_none());
    }

    #[test]
    fn data_in_ista_gets_default_path_and_esys_link() {
        let mut w = world("4.61.30.1");
        let ista_pack = w.m.ista.as_ref().unwrap().dir.join(r"PSdZ\data\psdzdata");
        pack(&ista_pack, "4.61.30", true);
        let mut reg = FakeReg(None);
        let p = plan(&w.m, &reg).unwrap();
        assert_eq!(p.steps[0], Step::SetIsta { from: None, to: ISTA_DEFAULT.into() });
        assert!(matches!(&p.steps[1], Step::Link { at, .. } if at == &w.m.esys_dir));
        apply(&p, &mut reg, &mut w.state).unwrap();
        assert!(is_link(&w.m.esys_dir));
        assert_eq!(sdp_version(&w.m.esys_dir).as_deref(), Some("4.61.30"));
        undo(&mut reg, &mut w.state, &w.m.esys_dir).unwrap();
        assert_eq!(reg.0, None);
        assert!(!w.m.esys_dir.exists());
        assert!(ista_pack.join(r"swe\swfl\f0.bin").is_file(), "undo must never touch the data");
    }

    #[test]
    fn lite_pack_in_c_data_is_moved_aside_not_deleted() {
        let mut w = world("4.61.30.1");
        pack(&w.m.esys_dir, "4.61.30", false);
        let ista_pack = w.m.ista.as_ref().unwrap().dir.join(r"PSdZ\data\psdzdata");
        pack(&ista_pack, "4.61.30", true);
        let mut reg = FakeReg(Some(ISTA_DEFAULT.into()));
        let p = plan(&w.m, &reg).unwrap();
        assert_eq!(p.steps.len(), 2, "{:?}", p.steps); // ISTA already right: move aside + link
        apply(&p, &mut reg, &mut w.state).unwrap();
        let aside = w.root.join(r"Data\psdzdata_before_share");
        assert!(aside.join("SDP 4.61.30.ver").is_file());
        undo(&mut reg, &mut w.state, &w.m.esys_dir).unwrap();
        assert!(!is_link(&w.m.esys_dir) && w.m.esys_dir.join(r"swe\swfl\f0.bin").is_file());
        assert!(!aside.exists());
    }

    #[test]
    fn link_already_there_counts_as_done() {
        let w = world("4.61.30.1");
        let ista_pack = w.m.ista.as_ref().unwrap().dir.join(r"PSdZ\data\psdzdata");
        pack(&ista_pack, "4.61.30", true);
        fs::create_dir_all(w.root.join("Data")).unwrap();
        junction::create(&ista_pack, &w.m.esys_dir).unwrap();
        let reg = FakeReg(Some(ISTA_DEFAULT.into()));
        let p = plan(&w.m, &reg).unwrap();
        assert!(p.steps.is_empty(), "{:?}", p.steps);
        assert!(!p.data.link, "the real folder is chosen, not the link");
    }

    #[test]
    fn no_full_pack_is_an_error_and_version_gap_is_a_note() {
        let w = world("4.62.11.1");
        pack(&w.m.esys_dir, "4.61.30", false);
        assert!(plan(&w.m, &FakeReg(None)).unwrap_err().contains("No full PSdZData"));
        pack(&w.m.esys_dir, "4.61.30", true);
        let p = plan(&w.m, &FakeReg(None)).unwrap();
        assert!(p.notes.iter().any(|n| n.contains("ISTA is 4.62.11.1 but the PSdZData is 4.61.30")));
    }

    #[test]
    fn no_esys_no_link() {
        let mut w = world("4.61.30.1");
        w.m.esys_installed = false;
        let ista_pack = w.m.ista.as_ref().unwrap().dir.join(r"PSdZ\data\psdzdata");
        pack(&ista_pack, "4.61.30", true);
        let p = plan(&w.m, &FakeReg(Some(ISTA_DEFAULT.into()))).unwrap();
        assert!(p.steps.is_empty());
        assert!(p.notes.iter().any(|n| n.contains("E-Sys not found")));
    }

    #[test]
    fn planted_undo_record_is_refused_and_changes_nothing() {
        let w = world("4.61.30.1");
        let victim = w.root.join("victim");
        fs::create_dir_all(&victim).unwrap();
        let mut reg = FakeReg(Some("keep".into()));
        for bad in [
            format!("reg\t=x\nmoved\t{}\t{}\n", victim.display(), w.root.join("stolen").display()),
            format!("link\t{}\n", victim.display()),
            format!("moved\t{}\t{}\n", w.m.esys_dir.display(), w.root.join(r"Data\psdzdata_before_share_x").display()),
            format!("moved\t{}\t{}\n", w.m.esys_dir.display(), w.root.join(r"Other\psdzdata_before_share").display()),
            "run\tcalc.exe\n".to_string(),
        ] {
            let mut st = Mem(Some(bad.clone()));
            assert!(undo(&mut reg, &mut st, &w.m.esys_dir).is_err(), "accepted: {bad}");
            assert_eq!(reg.0.as_deref(), Some("keep"), "reg touched by: {bad}");
            assert!(victim.is_dir() && st.0.is_some());
        }
    }
}