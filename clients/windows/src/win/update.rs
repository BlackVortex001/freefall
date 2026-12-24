//! Start the downloaded installer. Python proved it (its SHA-256 is in a
//! manifest signed by Freefall's key), but it lies in a folder any program of
//! this person can write to, and Windows then runs it with more rights. So it
//! is opened again so that no one can change, replace or move it, hashed
//! through that handle, and the installer inherits the handle: it stays
//! locked until msiexec ends.
//!
//! shortcut: a program of this person that can already change other processes
//! can still get round this, as it can Windows' own permission question; an
//! installed helper with admin rights would be needed to stop it.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::process::Command;

use windows::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, GETFINALPATHNAMEBYHANDLE_FLAGS, GetFinalPathNameByHandleW};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

use crate::update::Update;

pub fn install(u: &Update) -> Result<(), String> {
    let (_file, path) = open_checked(u)?;
    let mut buf = [0u16; 1024];
    // SAFETY: a valid buffer.
    let n = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    let system = buf.get(..n).filter(|s| !s.is_empty());
    let system = system.ok_or("the Windows folder is not found")?;
    Command::new(PathBuf::from(OsString::from_wide(system)).join("msiexec.exe"))
        .arg("/i")
        .arg(path)
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

/// The proved file, locked and inheritable, and where it really is.
fn open_checked(u: &Update) -> Result<(File, String), String> {
    let path = u.file.as_deref().ok_or("the download is missing")?;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(path)
        .map_err(|e| e.to_string())?;
    let mut data = Vec::new();
    (&file)
        .take(u.size + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() as u64 != u.size || sha256(&data)? != u.sha256 {
        return Err("the downloaded file changed on this computer, so it was not installed.".into());
    }
    let real = real_path(&file).ok_or("the download is not on a disk of this computer")?;
    let handle = HANDLE(file.as_raw_handle());
    // SAFETY: our own handle. The installer is the last program this app starts.
    unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }.map_err(|e| e.message())?;
    Ok((file, real))
}

/// `X:\...`: where an open file is, whatever links its path went through.
/// None on another computer, or when that name, written the usual way, leads
/// to another file: Windows drops the last dot of a folder's name, say.
pub fn real_path(file: &File) -> Option<String> {
    let full = final_name(file)?;
    // msiexec does not take the \\?\ form.
    let real = full.strip_prefix(r"\\?\")?;
    if real.as_bytes().get(1) != Some(&b':') {
        return None;
    }
    let again = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(real)
        .ok()?;
    (final_name(&again)? == full).then(|| real.to_string())
}

fn final_name(file: &File) -> Option<String> {
    let mut buf = [0u16; 1024];
    // SAFETY: a handle of the caller's open file and a valid buffer.
    let n = unsafe {
        GetFinalPathNameByHandleW(
            HANDLE(file.as_raw_handle()),
            &mut buf,
            GETFINALPATHNAMEBYHANDLE_FLAGS(0),
        )
    } as usize;
    // Exact or refused: a changed name could be another file.
    String::from_utf16(buf.get(..n)?).ok()
}

fn sha256(data: &[u8]) -> Result<String, String> {
    let mut out = [0u8; 32];
    // SAFETY: a Windows pseudo-handle and valid buffers.
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) }
        .ok()
        .map_err(|e| e.message())?;
    Ok(out.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn the_file_is_proved_and_stays_locked_while_the_child_runs() {
        let dir = std::env::temp_dir().join(format!("freefall-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("é x.msi");
        std::fs::write(&path, b"abc").unwrap();
        let mut u = Update {
            version: "1.0.0".into(),
            size: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
            file: Some(path.to_str().unwrap().into()),
        };
        let (file, real) = open_checked(&u).unwrap();
        assert!(real.ends_with("é x.msi"), "{real}");
        let mut child = Command::new("ping").args(["-n", "30", "127.0.0.1"]).spawn().unwrap();
        drop(file);
        // Only the child holds it now.
        assert!(std::fs::write(&path, b"abd").is_err());
        assert!(std::fs::remove_file(&path).is_err());
        assert!(std::fs::rename(&dir, dir.with_extension("moved")).is_err());
        assert!(std::fs::read(&path).is_ok());
        child.kill().unwrap();
        child.wait().unwrap();
        // Programs that other tests start meanwhile inherit the lock too.
        let until = Instant::now() + Duration::from_secs(20);
        while let Err(e) = std::fs::write(&path, b"abd") {
            assert!(Instant::now() < until, "{e}");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(open_checked(&u).is_err(), "changed");
        u.size = 2;
        assert!(open_checked(&u).is_err(), "longer");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
