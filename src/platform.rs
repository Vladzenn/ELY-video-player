//! Platform integration (Windows shell associations, notifications).

const EXTENSIONS: &[&str] = &[
    ".mp4", ".mkv", ".avi", ".mov", ".webm", ".flv", ".wmv", ".m4v", ".ts", ".ogv", ".mp3",
    ".flac", ".wav", ".m4a", ".aac", ".ogg",
];

#[cfg(windows)]
pub fn register_file_associations() -> Result<(), String> {
    use winreg::RegKey;
    use winreg::enums::*;

    let current_exe =
        std::env::current_exe().map_err(|e| format!("Failed to get executable path: {e}"))?;
    let exe_str = current_exe
        .to_str()
        .ok_or_else(|| "Invalid executable path".to_owned())?;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let classes = hkcu
        .open_subkey_with_flags("Software\\Classes", KEY_WRITE)
        .map_err(|e| format!("Failed to open HKCU\\Software\\Classes: {e}"))?;

    // 1. Register ProgID: Ely.Video
    let (prog_id, _) = classes
        .create_subkey("Ely.Video")
        .map_err(|e| format!("Failed to create ProgID key: {e}"))?;
    prog_id
        .set_value("", &"ELY Video File")
        .map_err(|e| format!("Failed to set ProgID default value: {e}"))?;

    let (icon_key, _) = prog_id
        .create_subkey("DefaultIcon")
        .map_err(|e| format!("Failed to create DefaultIcon key: {e}"))?;
    icon_key
        .set_value("", &format!("{},0", exe_str))
        .map_err(|e| format!("Failed to set DefaultIcon value: {e}"))?;

    let (cmd_key, _) = prog_id
        .create_subkey("shell\\open\\command")
        .map_err(|e| format!("Failed to create shell command key: {e}"))?;
    cmd_key
        .set_value("", &format!("\"{}\" \"%1\"", exe_str))
        .map_err(|e| format!("Failed to set shell command value: {e}"))?;

    // 2. Associate extensions
    for ext in EXTENSIONS {
        let (ext_key, _) = classes
            .create_subkey(ext)
            .map_err(|e| format!("Failed to create extension key {ext}: {e}"))?;
        ext_key
            .set_value("", &"Ely.Video")
            .map_err(|e| format!("Failed to set extension value for {ext}: {e}"))?;
    }

    // 3. Notify Windows shell of association change
    unsafe {
        SHChangeNotify(0x0800_0000, 0x0000, std::ptr::null(), std::ptr::null());
    }

    // 4. Open Windows Default Apps settings page (Windows 10/11 requires UserChoice confirmation)
    let _ = std::process::Command::new("cmd")
        .args(["/c", "start", "ms-settings:defaultapps"])
        .spawn();

    Ok(())
}

#[cfg(windows)]
pub fn is_file_association_registered() -> bool {
    use winreg::RegKey;
    use winreg::enums::*;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(classes) = hkcu.open_subkey_with_flags("Software\\Classes", KEY_READ)
        && let Ok(ext_key) = classes.open_subkey(".mp4")
        && let Ok(val) = ext_key.get_value::<String, _>("")
    {
        return val == "Ely.Video";
    }
    false
}

#[cfg(not(windows))]
pub fn register_file_associations() -> Result<(), String> {
    Err("File association registration is only supported on Windows.".to_owned())
}

#[cfg(not(windows))]
pub fn is_file_association_registered() -> bool {
    false
}

#[cfg(windows)]
#[link(name = "shell32")]
unsafe extern "system" {
    fn SHChangeNotify(
        wEventId: i32,
        uFlags: u32,
        dwItem1: *const std::ffi::c_void,
        dwItem2: *const std::ffi::c_void,
    );
}
