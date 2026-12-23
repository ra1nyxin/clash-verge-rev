use super::{Error, Result, VerifiedPackage};
use std::process::Command;

pub(super) async fn install(package: VerifiedPackage) -> Result<()> {
    tokio::task::spawn_blocking(move || handoff(package))
        .await
        .map_err(|_| Error::Install)??;
    #[cfg(windows)]
    {
        if matches!(crate::feat::quit().await, clash_verge_signal::ShutdownOutcome::Canceled) {
            return Err(Error::Install);
        }
    }
    #[cfg(not(windows))]
    {
        crate::feat::restart_app().await;
        // restart_app returns only if controlled shutdown was cancelled.
        return Err(Error::Restart);
    }
    #[cfg(windows)]
    Ok(())
}

#[cfg(windows)]
fn handoff(package: VerifiedPackage) -> Result<()> {
    use std::{
        io::{BufRead as _, BufReader},
        os::windows::process::CommandExt as _,
        process::Stdio,
    };
    // The unprivileged launcher outlives this process to remove the NSIS
    // package. UAC cancellation happens before we receive the ready signal.
    let shell = std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or(Error::Install)?)
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut launcher = Command::new(shell)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("launch.ps1"),
        ])
        .env("CV_INSTALLER", &package.path)
        .creation_flags(0x08000000)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| Error::Install)?;
    let mut response = String::new();
    let stdout = launcher.stdout.take().ok_or(Error::Install)?;
    BufReader::new(stdout)
        .read_line(&mut response)
        .map_err(|_| Error::Install)?;
    if response.trim() != "started" {
        let _ = launcher.wait();
        return Err(Error::Install);
    }
    let _ = package._dir.keep();
    Ok(())
}

#[cfg(target_os = "linux")]
fn handoff(package: VerifiedPackage) -> Result<()> {
    use std::env::consts::ARCH;
    let deb = package.path.extension().is_some_and(|s| s == "deb");
    let (manager, expected) = match (deb, ARCH) {
        (true, "x86_64") => ("/usr/bin/dpkg", "amd64"),
        (true, "aarch64") => ("/usr/bin/dpkg", "arm64"),
        (true, "arm") => ("/usr/bin/dpkg", "armhf"),
        (false, "x86_64") => ("/usr/bin/rpm", "x86_64"),
        (false, "aarch64") => ("/usr/bin/rpm", "aarch64"),
        (false, "arm") => ("/usr/bin/rpm", "armhfp"),
        _ => return Err(Error::Target),
    };
    let info = if deb {
        Command::new("/usr/bin/dpkg-deb")
            .arg("--field")
            .arg(&package.path)
            .arg("Architecture")
            .output()
    } else {
        Command::new(manager)
            .args(["-qp", "--queryformat", "%{ARCH}"])
            .arg(&package.path)
            .output()
    }
    .map_err(|_| Error::Target)?;
    if !info.status.success() || String::from_utf8_lossy(&info.stdout).trim() != expected {
        return Err(Error::Target);
    }
    let old = package.rollback.as_ref().ok_or(Error::Install)?;
    // One authorization covers failure recovery too. The script is fixed at build time.
    // Never interpolate file paths or other input into privileged shell code.
    let status = Command::new("/usr/bin/pkexec")
        .args([
            "/bin/bash",
            "--noprofile",
            "--norc",
            "-c",
            include_str!("linux.sh"),
            "cv-update",
        ])
        .arg(if deb { "deb" } else { "rpm" })
        .arg(&package.path)
        .arg(&package.digest)
        .arg(&old.path)
        .arg(&old.digest)
        .status()
        .map_err(|_| Error::Install)?;
    match status.code() {
        Some(0) => Ok(()),
        Some(21) => Err(Error::Rollback),
        _ => Err(Error::Install),
    }
}

#[cfg(target_os = "macos")]
fn handoff(package: VerifiedPackage) -> Result<()> {
    use std::{ffi::CString, io::Read as _, os::unix::ffi::OsStrExt as _};
    let exe = tauri::utils::platform::current_exe().map_err(|_| Error::Target)?;
    let app = exe
        .ancestors()
        .nth(3)
        .filter(|p| p.extension().is_some_and(|s| s == "app"))
        .ok_or(Error::Target)?;
    let binary = exe.strip_prefix(app).map_err(|_| Error::Target)?;
    if !binary.starts_with("Contents/MacOS") {
        return Err(Error::Target);
    }
    let dir = tempfile::tempdir_in(app.parent().ok_or(Error::Target)?).map_err(|_| Error::Install)?;
    let unpack = Command::new("/usr/bin/tar")
        .arg("-xzf")
        .arg(&package.path)
        .arg("-C")
        .arg(dir.path())
        .status()
        .map_err(|_| Error::Install)?;
    if !unpack.success() {
        return Err(Error::Install);
    }
    let staged = dir.path().join("Clash Verge.app");
    if staged.is_symlink()
        || !Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict", "--deep"])
            .arg(&staged)
            .status()
            .map_err(|_| Error::Signature)?
            .success()
    {
        return Err(Error::Signature);
    }
    // Autobuild ships a thin, little-endian 64-bit Mach-O for each architecture.
    let mut header = [0; 8];
    std::fs::File::open(staged.join(binary))
        .and_then(|mut f| f.read_exact(&mut header))
        .map_err(|_| Error::Target)?;
    let cpu = if cfg!(target_arch = "aarch64") { 12 } else { 7 };
    if header != [0xcf, 0xfa, 0xed, 0xfe, cpu, 0, 0, 1] {
        return Err(Error::Target);
    }
    let old = CString::new(app.as_os_str().as_bytes()).map_err(|_| Error::Install)?;
    let new = CString::new(staged.as_os_str().as_bytes()).map_err(|_| Error::Install)?;
    // SAFETY: both C strings are live. RENAME_SWAP is atomic on the same volume.
    if unsafe { libc::renamex_np(old.as_ptr(), new.as_ptr(), libc::RENAME_SWAP) } != 0 {
        return Err(Error::Install);
    }
    Ok(())
}
