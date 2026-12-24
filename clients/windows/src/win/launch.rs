//! `open` on Windows (Drive only, checked by the core first): a Start menu
//! app or a link. Apps come from the Start menu: a shortcut (.lnk) counts
//! only when it points at an existing local .exe that does not run scripts;
//! the .exe starts on its own, or, when the shortcut adds options, the
//! shortcut opens as a Start menu click would; a Store app (Notepad and Calculator on
//! Windows 11) is started by its app id. Links go to the default browser.
//! Nothing the model wrote ever becomes a path, a program or an argument.

use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use freefall_client_core::open::{self, OpenTarget};
use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, GetDriveTypeW};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    IPersistFile, STGM_READ,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::WindowsProgramming::DRIVE_FIXED;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellLinkW, KF_FLAG_DEFAULT,
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHGetKnownFolderItem, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVEPARSING, ShellExecuteExW, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, Interface, PCWSTR, w};

use super::update::real_path;

/// One Start menu entry: a shortcut file, or a Store app's id.
#[derive(Debug, Clone, PartialEq)]
enum Entry {
    Shortcut(PathBuf),
    Packaged(String),
}

/// Runs on a thread of its own with a single-threaded COM apartment, as the
/// shell expects; the session's thread keeps its own apartment.
pub fn open(target: &OpenTarget) -> Result<String, String> {
    let target = target.clone();
    std::thread::spawn(move || {
        // SAFETY: this thread's own apartment, released before it ends.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr.is_err() {
            return Err(format!("open: COM: {}", windows::core::Error::from(hr)));
        }
        let done = run(&target);
        // SAFETY: pairs the CoInitializeEx above.
        unsafe { CoUninitialize() };
        done
    })
    .join()
    .map_err(|_| "open: the launcher stopped".to_string())?
}

fn run(target: &OpenTarget) -> Result<String, String> {
    match target {
        OpenTarget::Link { url, host } => {
            shell_open(url, None)?;
            Ok(host.clone())
        }
        OpenTarget::App(want) => {
            let entries = start_menu();
            let (name, entry) = match open::pick(&entries, want) {
                Ok(found) => found,
                Err(why) => {
                    // Not in the Start menu (Chrome can be missing there): where
                    // Windows itself looks up a program by its file name.
                    let missing = !entries
                        .iter()
                        .any(|(n, _)| n.to_lowercase().contains(&want.trim().to_lowercase()));
                    let path = open::program_file(want)
                        .filter(|_| missing)
                        .and_then(|file| app_path(&file));
                    let (exe, _locked) =
                        locked_program(&path.ok_or(why)?).map_err(|why| format!("bad_command: \"{want}\" {why}"))?;
                    shell_open(&exe.to_string_lossy(), exe.parent())?;
                    return Ok(want.clone());
                }
            };
            match entry {
                Entry::Packaged(id) => shell_open(&format!("shell:AppsFolder\\{id}"), None)?,
                Entry::Shortcut(lnk) => {
                    // Both files stay locked until Windows has started the program.
                    let (exe, with_options, _locked) =
                        plain_program(lnk).map_err(|why| format!("bad_command: \"{name}\" {why}"))?;
                    if let Some(lnk) = with_options {
                        // shortcut: Windows finds the program again from the shortcut's own path,
                        // so a folder link in that path could still be turned in between.
                        // The shortcut itself, as a click in the Start menu: its
                        // own options and folder, which Freefall does not judge.
                        shell_open(&lnk.to_string_lossy(), None)?;
                    } else {
                        shell_open(&exe.to_string_lossy(), exe.parent())?;
                    }
                }
            }
            Ok(name.clone())
        }
    }
}

pub fn shell_open(file: &str, dir: Option<&Path>) -> Result<(), String> {
    let file = HSTRING::from(file);
    let dir = dir.map(|d| HSTRING::from(d.as_os_str()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // Finish the hand-off before this thread's apartment goes; no shell
        // error boxes, the error comes back as text.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        lpDirectory: dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: the strings outlive the call; no parameters are ever passed.
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| format!("open failed: {}", e.message()))
}

/// Every Start menu entry: the shortcuts of all users and of this user, and
/// the Store apps. Names as the Start menu shows them.
fn start_menu() -> Vec<(String, Entry)> {
    let mut out = Vec::new();
    for root in [
        std::env::var_os("ProgramData").map(|p| PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs")),
        std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs")),
    ]
    .into_iter()
    .flatten()
    {
        shortcuts(&root, 0, &mut out);
    }
    for (name, id) in packaged() {
        // The shown name is translated (Notepad is "Bloc-notes" in French);
        // the package name is not, so both find the app.
        if let Some(package) = package_name(&id) {
            out.push((package.to_string(), Entry::Packaged(id.clone())));
        }
        out.push((name, Entry::Packaged(id)));
    }
    out
}

/// Where `file` is installed, from the App Paths list that installers fill in.
fn app_path(file: &str) -> Option<String> {
    let key = HSTRING::from(format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{file}"));
    [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER].into_iter().find_map(|root| {
        let mut buf = [0u16; 1024];
        let mut bytes = size_of_val(&buf) as u32;
        // SAFETY: reads one string into a buffer of the size given.
        let read = unsafe {
            RegGetValueW(
                root,
                &key,
                None,
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        let path = wide_str(&buf).trim().trim_matches('"').to_string();
        (read.is_ok() && !path.is_empty()).then_some(path)
    })
}

/// `Microsoft.WindowsNotepad` from `Microsoft.WindowsNotepad_8wekyb3d8bbwe!App`.
fn package_name(id: &str) -> Option<&str> {
    id.split_once('!')?.0.split_once('_').map(|(name, _)| name)
}

fn shortcuts(dir: &Path, depth: u32, out: &mut Vec<(String, Entry)>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    for e in read.flatten() {
        let path = e.path();
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() && depth < 4 {
            shortcuts(&path, depth + 1, out);
        } else if kind.is_file()
            && path.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk"))
            && let Some(stem) = path.file_stem()
        {
            out.push((stem.to_string_lossy().into_owned(), Entry::Shortcut(path)));
        }
    }
}

/// Store apps in the Start menu's app list (shell:AppsFolder): an id with
/// a `!` (package family!app). Desktop programs there come from shortcuts.
fn packaged() -> Vec<(String, String)> {
    let mut out = Vec::new();
    // SAFETY: COM calls on objects this function owns; strings are freed.
    unsafe {
        let Ok(folder) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) else {
            return out;
        };
        let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else {
            return out;
        };
        loop {
            let mut one = [None];
            let mut got = 0u32;
            if items.Next(&mut one, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            let Some(item) = one[0].take() else { break };
            let text = |kind| {
                item.GetDisplayName(kind).ok().map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                })
            };
            if let (Some(name), Some(id)) = (text(SIGDN_NORMALDISPLAY), text(SIGDN_PARENTRELATIVEPARSING))
                && app_id(&id)
            {
                out.push((name, id));
            }
        }
    }
    out
}

/// A Store app id: `Package.Family_hash!App`, nothing else.
fn app_id(id: &str) -> bool {
    let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    matches!(id.split_once('!'), Some((family, app)) if ok(family) && ok(app))
}

/// Open so that no one can change, replace or move the file meanwhile.
fn lock(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).share_mode(FILE_SHARE_READ.0).open(path)
}

/// The program really there, locked: what `target` leads to through any link
/// must itself be a plain program on this computer's own disk.
fn locked_program(target: &str) -> Result<(PathBuf, File), String> {
    shortcut_ok(target)?;
    let file = lock(Path::new(target)).map_err(|_| "points at a program that is not there or is being changed")?;
    let real = real_path(&file).ok_or("is not on this computer's own disk")?;
    shortcut_ok(&real)?;
    let root = HSTRING::from(&real[..3]);
    // SAFETY: a plain string; asks only what kind of drive it is.
    if unsafe { GetDriveTypeW(&root) } != DRIVE_FIXED {
        return Err("is not on this computer's own disk".into());
    }
    Ok((real.into(), file))
}

/// The .exe a shortcut starts, when it is an existing local plain program,
/// the shortcut itself when it adds options, and the locks on both files. Why not, otherwise.
fn plain_program(lnk: &Path) -> Result<(PathBuf, Option<PathBuf>, [File; 2]), String> {
    let unread = || "is a shortcut Freefall cannot read".to_string();
    let link_lock = lock(lnk).map_err(|_| unread())?;
    // The locked one, wherever a link in its path leads by now.
    let lnk = PathBuf::from(real_path(&link_lock).ok_or_else(unread)?);
    // SAFETY: a ShellLink object of our own, loaded read-only.
    let (target, args) = unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.to_string())?;
        link.cast::<IPersistFile>()
            .and_then(|f| f.Load(&HSTRING::from(lnk.as_os_str()), STGM_READ))
            .map_err(|_| unread())?;
        let mut path = [0u16; 1024];
        let mut args = [0u16; 1024];
        link.GetPath(&mut path, std::ptr::null_mut(), 0)
            .map_err(|_| "is not a program on this computer".to_string())?;
        link.GetArguments(&mut args).map_err(|e| e.to_string())?;
        // A full buffer may be a cut-off value: refuse rather than guess.
        if path.last() != Some(&0) || args[args.len() - 2] != 0 {
            return Err(unread());
        }
        (wide_str(&path), wide_str(&args))
    };
    let (exe, exe_lock) = locked_program(&target)?;
    Ok((exe, (!args.is_empty()).then_some(lnk), [link_lock, exe_lock]))
}

fn wide_str(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Programs that run other programs or scripts: never opened from a name.
const RUNNERS: &[&str] = &[
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "wscript.exe",
    "cscript.exe",
    "mshta.exe",
    "rundll32.exe",
    "regsvr32.exe",
    "msiexec.exe",
    "wsl.exe",
    "bash.exe",
    "conhost.exe",
    "wt.exe",
    "python.exe",
    "pythonw.exe",
    "py.exe",
    "node.exe",
    "java.exe",
    "javaw.exe",
    "regedit.exe",
    "schtasks.exe",
    "msbuild.exe",
    "installutil.exe",
];

/// A plain program: a local `X:\...\name.exe`, not a runner.
fn shortcut_ok(target: &str) -> Result<(), String> {
    let local = target.as_bytes().get(1..3) == Some(b":\\") && target.as_bytes()[0].is_ascii_alphabetic();
    let lower = target.to_ascii_lowercase();
    if !local || !lower.ends_with(".exe") || lower.contains("\\..") || lower.contains('~') {
        return Err("is not a plain program (only .exe shortcuts open)".into());
    }
    let file = lower.rsplit('\\').next().unwrap_or_default();
    if RUNNERS.contains(&file) {
        return Err("runs other programs; open it from the Start menu yourself".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_local_programs_and_store_ids() {
        assert!(shortcut_ok(r"C:\Program Files\Microsoft\Edge\Application\msedge.exe").is_ok());
        assert!(shortcut_ok(r"C:\Windows\System32\cmd.exe").is_err(), "a runner");
        assert!(shortcut_ok(r"C:\Tools\run.bat").is_err(), "a script");
        assert!(shortcut_ok(r"\\server\share\app.exe").is_err(), "a network path");
        assert!(shortcut_ok("").is_err());
        assert!(app_id("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"));
        assert_eq!(
            package_name("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"),
            Some("Microsoft.WindowsNotepad")
        );
        assert_eq!(package_name("NoFamilyHash!App"), None);
        let notepad = || Entry::Packaged("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App".into());
        let menu = [
            ("Microsoft.WindowsNotepad".to_string(), notepad()),
            ("Bloc-notes".to_string(), notepad()),
        ];
        assert!(open::pick(&menu, "notepad").is_ok());
        assert!(open::pick(&menu, "bloc-notes").is_ok());
        assert!(
            !app_id("Microsoft.Windows.Explorer"),
            "a desktop entry comes from its shortcut"
        );
        assert!(!app_id(r"{6D809377-6AF0-444B-8957-A3773F02200E}\x.exe!a"));
    }

    /// A program is started from where it really is, and cannot be swapped once checked.
    #[test]
    fn a_checked_program_stays_the_same_file() {
        let dir = std::env::temp_dir().join(format!("freefall-launch-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("real")).unwrap();
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        std::fs::copy(system.join("where.exe"), dir.join(r"real\tool.exe")).unwrap();
        let link = |to: &Path, name: &str| {
            let made = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(dir.join(name))
                .arg(to)
                .status();
            assert!(made.unwrap().success());
        };
        link(&dir.join("real"), "linked");
        // The temp folder's own name may be a short one (RUNNER~1), which is refused.
        let base = real_path(&lock(&dir.join(r"real\tool.exe")).unwrap()).unwrap();
        let base = PathBuf::from(base.strip_suffix(r"\real\tool.exe").unwrap());
        let through = base.join(r"linked\tool.exe");
        let (exe, held) = locked_program(through.to_str().unwrap()).unwrap();
        assert!(exe.ends_with(r"real\tool.exe"), "{exe:?}");
        assert!(std::fs::write(&exe, b"other").is_err(), "changed");
        assert!(std::fs::rename(&exe, base.join("moved.exe")).is_err(), "moved");
        assert!(
            std::fs::rename(base.join("real"), base.join("away")).is_err(),
            "its folder moved"
        );
        assert!(
            std::process::Command::new(&exe).arg("cmd").status().unwrap().success(),
            "it still runs"
        );
        drop(held);
        std::fs::write(&exe, b"other").unwrap();
        // A folder "real." that the usual way of writing its name takes for "real".
        let dotted = format!(r"\\?\{}\real.", base.display());
        std::fs::create_dir(&dotted).unwrap();
        std::fs::write(format!(r"{dotted}\tool.exe"), b"another").unwrap();
        let other = File::open(format!(r"{dotted}\tool.exe")).unwrap();
        assert_eq!(real_path(&other), None);
        drop(other);
        std::fs::remove_dir_all(&dotted).unwrap();
        // A plain name that leads to a program that runs others.
        if std::os::windows::fs::symlink_file(system.join("cmd.exe"), base.join("notes.exe")).is_ok() {
            assert!(locked_program(base.join("notes.exe").to_str().unwrap()).is_err());
        }
        std::fs::remove_dir(base.join("linked")).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Edge registers itself on every Windows, as Chrome does.
    #[test]
    fn a_registered_program_is_found_and_checked() {
        let path = app_path("msedge.exe").expect("msedge.exe is registered");
        locked_program(&path).unwrap_or_else(|e| panic!("{path} {e}"));
        assert_eq!(app_path("freefall-no-such-app.exe"), None);
    }

    /// The runner's own Start menu: Edge is there, and it opens nothing.
    #[test]
    fn the_start_menu_lists_apps() {
        // SAFETY: this test thread is ours; open() does the same on its own thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let entries = start_menu();
        assert!(!entries.is_empty(), "no Start menu entries found");
        if let Ok((_, Entry::Shortcut(lnk))) = open::pick(&entries, "Microsoft Edge") {
            if let Err(e) = plain_program(lnk) {
                panic!("{lnk:?} {e}");
            }
        }
    }
}
