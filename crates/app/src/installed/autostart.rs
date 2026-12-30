//! Starting when someone signs in to the computer, in the tray.

/// An XDG autostart entry, which GNOME, KDE and the rest all read.
#[cfg_attr(windows, allow(dead_code))]
pub fn entry(program: &str) -> String {
    let program = if program.chars().any(|letter| letter.is_whitespace() || "\"'\\$`".contains(letter)) {
        let inside: String = program.chars().flat_map(|letter| if "\"\\$`".contains(letter) { vec!['\\', letter] } else { vec![letter] }).collect();
        format!("\"{inside}\"")
    } else {
        program.to_owned()
    };
    format!("[Desktop Entry]\nType=Application\nName=Purrlor\nComment=Start Purrlor in the tray\nExec={program} --tray\nIcon=purrlor\nTerminal=false\nX-GNOME-Autostart-enabled=true\n")
}

#[cfg(target_os = "linux")]
pub fn set(on: bool) -> std::io::Result<()> {
    use std::{env, fs, path::PathBuf};
    let config = env::var_os("XDG_CONFIG_HOME").filter(|there| !there.is_empty()).map(PathBuf::from).or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
    let Some(folder) = config.map(|config| config.join("autostart")) else { return Ok(()) };
    let file = folder.join("purrlor.desktop");
    if !on {
        return match fs::remove_file(file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    fs::create_dir_all(folder)?;
    fs::write(file, entry(&env::current_exe()?.to_string_lossy()))
}

#[cfg(windows)]
pub fn set(on: bool) -> std::io::Result<()> {
    let key = windows_registry::CURRENT_USER.create(r"Software\Microsoft\Windows\CurrentVersion\Run").map_err(std::io::Error::other)?;
    if on {
        let program = std::env::current_exe()?;
        key.set_string("Purrlor", format!("\"{}\" --tray", program.display())).map_err(std::io::Error::other)
    } else {
        // Not there is as good as removed.
        let _ = key.remove_value("Purrlor");
        Ok(())
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn set(_: bool) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_starts_it_in_the_tray() {
        assert!(entry("/opt/Purrlor/purrlor").contains("\nExec=/opt/Purrlor/purrlor --tray\n"));
        assert!(entry("/home/a b/pur$r").contains("\nExec=\"/home/a b/pur\\$r\" --tray\n"));
    }
}
