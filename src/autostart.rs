//! Start with Windows.
//!
//! Normally a value under HKCU\...\Run. When Tug runs as administrator that would start it
//! un-elevated next time, so an elevated logon task is registered instead (Windows offers no
//! other way to start an elevated program at logon without a prompt).

use crate::win::{exe_path, is_elevated, wide};
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::ptr::null_mut;
use windows_sys::Win32::System::Registry::*;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "Tug";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn run_value_exists() -> bool {
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(RUN_KEY).as_ptr(),
            wide(NAME).as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            null_mut(),
        ) == 0
    }
}

fn set_run_value(on: bool) -> Result<(), String> {
    unsafe {
        let rc = if on {
            let data = wide(&format!("\"{}\"", exe_path()));
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                wide(RUN_KEY).as_ptr(),
                wide(NAME).as_ptr(),
                REG_SZ,
                data.as_ptr() as *const _,
                (data.len() * 2) as u32,
            )
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), wide(NAME).as_ptr())
        };
        if rc == 0 || (!on && rc == 2) {
            Ok(())
        } else {
            Err(format!("registry error {rc}"))
        }
    }
}

fn schtasks(args: &[&str]) -> bool {
    Command::new("schtasks.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn task_exists() -> bool {
    schtasks(&["/query", "/tn", NAME])
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn create_task() -> Result<(), String> {
    let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
        (Ok(d), Ok(u)) => format!("{d}\\{u}"),
        (_, Ok(u)) => u,
        _ => return Err("cannot tell which user to register the logon task for".into()),
    };
    // Written out in full because the schtasks defaults would stop Tug after 72 hours and
    // refuse to start it on battery power.
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Enabled>true</Enabled>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command></Exec></Actions>
</Task>
"#,
        user = xml_escape(&user),
        exe = xml_escape(&exe_path()),
    );
    let file = std::env::temp_dir().join("tug-logon-task.xml");
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(|u| u.to_le_bytes()));
    std::fs::write(&file, bytes).map_err(|e| e.to_string())?;
    let ok = schtasks(&["/create", "/tn", NAME, "/xml", &file.display().to_string(), "/f"]);
    let _ = std::fs::remove_file(&file);
    if ok {
        Ok(())
    } else {
        Err("Windows refused to register the logon task".into())
    }
}

pub fn is_enabled() -> bool {
    run_value_exists() || task_exists()
}

pub fn set(on: bool) -> Result<(), String> {
    if on {
        if is_elevated() {
            create_task()?;
            set_run_value(false)
        } else {
            set_run_value(true)
        }
    } else {
        set_run_value(false)?;
        if task_exists() && !schtasks(&["/delete", "/tn", NAME, "/f"]) {
            return Err("The elevated logon task can only be removed while Tug runs as administrator.".into());
        }
        Ok(())
    }
}
