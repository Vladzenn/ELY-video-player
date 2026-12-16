//! Platform integration (Windows shell associations, notifications, OpenAs_RunDLL).

const EXTENSIONS: &[&str] = &[
    ".mp4", ".mkv", ".avi", ".mov", ".webm", ".flv", ".wmv", ".m4v", ".ts", ".ogv", ".mp3",
    ".flac", ".wav", ".m4a", ".aac", ".ogg",
];

#[cfg(windows)]
pub fn register_file_associations(sample_file: Option<&std::path::Path>) -> Result<(), String> {
    use winreg::RegKey;
    use winreg::enums::*;

    let current_exe =
        std::env::current_exe().map_err(|e| format!("Failed to get executable path: {e}"))?;
    let exe_str = current_exe
        .to_str()
        .ok_or_else(|| "Invalid executable path".to_owned())?;
    let exe_dir = current_exe.parent().and_then(|p| p.to_str()).unwrap_or("");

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

    // 2. Associate extensions in Classes
    for ext in EXTENSIONS {
        let (ext_key, _) = classes
            .create_subkey(ext)
            .map_err(|e| format!("Failed to create extension key {ext}: {e}"))?;
        ext_key
            .set_value("", &"Ely.Video")
            .map_err(|e| format!("Failed to set extension value for {ext}: {e}"))?;
    }

    // 3. Register App Paths so Windows shell can locate the exe
    let app_paths = hkcu
        .create_subkey(
            "Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\ely-video-player.exe",
        )
        .map(|(k, _)| k)
        .or_else(|_| {
            hkcu.open_subkey_with_flags(
                "Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\ely-video-player.exe",
                KEY_WRITE,
            )
        });
    if let Ok(app_path_key) = app_paths {
        let _ = app_path_key.set_value("", &exe_str);
        let _ = app_path_key.set_value("Path", &exe_dir);
    }

    // 4. Register Capabilities for Windows Default Apps selector
    let caps_path = "Software\\Clients\\Media\\ELY Video Player\\Capabilities";
    let (caps_key, _) = hkcu
        .create_subkey(caps_path)
        .map_err(|e| format!("Failed to create Capabilities key: {e}"))?;
    let _ = caps_key.set_value("ApplicationName", &"ELY Video Player");
    let _ = caps_key.set_value(
        "ApplicationDescription",
        &"A fast, native video player built on Rust and mpv.",
    );

    let (fa_key, _) = caps_key
        .create_subkey("FileAssociations")
        .map_err(|e| format!("Failed to create FileAssociations key: {e}"))?;
    for ext in EXTENSIONS {
        let _ = fa_key.set_value(ext, &"Ely.Video");
    }

    let reg_apps = hkcu
        .create_subkey("Software\\RegisteredApplications")
        .map(|(k, _)| k)
        .or_else(|_| hkcu.open_subkey_with_flags("Software\\RegisteredApplications", KEY_WRITE));
    if let Ok(reg_apps_key) = reg_apps {
        let _ = reg_apps_key.set_value("ELY Video Player", &caps_path);
    }

    // 5. Create Start Menu shortcut
    if let Some(app_data) = directories::BaseDirs::new().and_then(|b| {
        b.config_dir()
            .parent()
            .map(|p| p.join("Roaming\\Microsoft\\Windows\\Start Menu\\Programs"))
    }) {
        let shortcut_path = app_data.join("ELY Video Player.lnk");
        let ps_script = format!(
            "$ws = New-Object -ComObject WScript.Shell; $sc = $ws.CreateShortcut('{}'); $sc.TargetPath = '{}'; $sc.WorkingDirectory = '{}'; $sc.Save()",
            shortcut_path.display(),
            exe_str,
            exe_dir
        );
        let _ = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &ps_script])
            .spawn();
    }

    // 6. Notify Windows shell of association change
    unsafe {
        SHChangeNotify(0x0800_0000, 0x0000, std::ptr::null(), std::ptr::null());
    }

    // 7. Invoke Windows "Open With" dialog on sample file or open Default Programs control panel
    if let Some(path) = sample_file
        && path.exists()
    {
        let path_str = path.to_string_lossy();
        let _ = std::process::Command::new("rundll32.exe")
            .args(["shell32.dll,OpenAs_RunDLL", &path_str])
            .spawn();
        return Ok(());
    }
    let _ = std::process::Command::new("control")
        .arg("/name")
        .arg("Microsoft.DefaultPrograms")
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
pub fn register_file_associations(_sample_file: Option<&std::path::Path>) -> Result<(), String> {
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
