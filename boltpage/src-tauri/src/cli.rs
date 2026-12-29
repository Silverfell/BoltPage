//! Installs the `boltpage` terminal command (Help > Setup CLI Access).

#[cfg(target_os = "macos")]
use std::fs;
#[cfg(target_os = "macos")]
use std::path::Path;

/// First comment line of every `boltpage` command this app has installed.
#[cfg(target_os = "macos")]
const CLI_WRAPPER_MARK: &str = "# BoltPage CLI wrapper";

/// The `boltpage` command. Files go to `open` as documents, which the running
/// app receives; `--args` would only reach a newly started one.
#[cfg(target_os = "macos")]
const CLI_WRAPPER: &str = r#"#!/bin/bash
# BoltPage CLI wrapper - opens files through macOS 'open', so the terminal stays free
files=()
for arg in "$@"; do
    case "$arg" in
        -*) continue ;;
        file://*) files+=("$arg"); continue ;;
    esac
    # A name that does not exist yet becomes an empty file.
    if [ ! -e "$arg" ]; then
        mkdir -p "$(dirname "$arg")" && : > "$arg" || exit 1
    fi
    files+=("$(cd "$(dirname "$arg")" && pwd)/$(basename "$arg")")
done
if [ ${#files[@]} -eq 0 ]; then
    open -a BoltPage
else
    open -a BoltPage "${files[@]}"
fi
"#;

#[cfg(target_os = "macos")]
pub(crate) async fn setup_cli_access() -> Result<String, String> {
    use std::process::Command;

    let script_path = "/usr/local/bin/boltpage";

    // A wrapper from an older version is replaced; anything else found there
    // (a Homebrew link, someone's own script) is left alone.
    let installed = fs::read_to_string(script_path).unwrap_or_default();
    let outdated = installed.contains(CLI_WRAPPER_MARK) && installed != CLI_WRAPPER;
    if Path::new(script_path).exists() && !outdated {
        return Ok("CLI access already configured".to_string());
    }

    // Copied from a temp file, so the script needs no escaping for AppleScript
    // and the shell; the command below holds only single-quoted paths.
    let temp_path = std::env::temp_dir().join(format!("boltpage-cli-{}.sh", uuid::Uuid::new_v4()));
    fs::write(&temp_path, CLI_WRAPPER)
        .map_err(|e| format!("Failed to write temp CLI script: {e}"))?;
    let temp_str = temp_path.to_string_lossy();

    let script = format!(
        r#"do shell script "mkdir -p /usr/local/bin && cp '{temp_str}' '{script_path}' && chmod +x '{script_path}'" with administrator privileges"#
    );

    let output = Command::new("osascript")
        .arg("-e")
        .arg(&script)
        .output()
        .map_err(|e| format!("Failed to execute osascript: {e}"));

    let _ = fs::remove_file(&temp_path);
    let output = output?;

    if output.status.success() {
        Ok(
            "CLI access configured successfully. You can now use 'boltpage' from the terminal."
                .to_string(),
        )
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("User canceled") {
            Err("Setup cancelled by user".to_string())
        } else {
            Err(format!("Failed to create CLI script: {stderr}"))
        }
    }
}

#[cfg(target_os = "windows")]
pub(crate) async fn setup_cli_access() -> Result<String, String> {
    use std::process::Command;
    use winreg::enums::*;
    use winreg::types::{FromRegValue, ToRegValue};
    use winreg::{RegKey, RegValue};

    let exe_path =
        std::env::current_exe().map_err(|e| format!("Failed to get executable path: {e}"))?;
    let exe_dir = exe_path
        .parent()
        .ok_or_else(|| "Failed to get executable directory".to_string())?;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let env = hkcu
        .open_subkey_with_flags("Environment", KEY_READ | KEY_WRITE)
        .map_err(|e| format!("Failed to open registry key: {e}"))?;

    // Read raw: the value is usually REG_EXPAND_SZ, and writing it back as
    // plain text would stop its %VARIABLES% from expanding.
    let (current_path, value_type) = match env.get_raw_value("Path") {
        Ok(value) => (
            String::from_reg_value(&value).map_err(|e| format!("Failed to read PATH: {e}"))?,
            value.vtype,
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (String::new(), REG_EXPAND_SZ),
        Err(e) => return Err(format!("Failed to read PATH: {e}")),
    };

    let exe_dir_str = exe_dir.to_string_lossy().to_string();

    if current_path.split(';').any(|p| p.trim() == exe_dir_str) {
        return Ok("CLI access already configured".to_string());
    }

    let new_path = if current_path.is_empty() {
        exe_dir_str
    } else {
        format!("{current_path};{exe_dir_str}")
    };

    let new_value = RegValue {
        vtype: value_type,
        ..new_path.to_reg_value()
    };
    env.set_raw_value("Path", &new_value)
        .map_err(|e| format!("Failed to update PATH: {e}"))?;

    let _ = Command::new("cmd")
        .args(["/C", "rundll32", "user32.dll,UpdatePerUserSystemParameters"])
        .output();

    Ok("CLI access configured successfully. You may need to restart your terminal.".to_string())
}
