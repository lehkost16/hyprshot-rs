use anyhow::{Context, Result};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, RegCloseKey, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};

const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "Hyshot";

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn is_autostart_enabled() -> bool {
    let subkey = to_wide(RUN_SUBKEY);
    let val = to_wide(VALUE_NAME);
    let mut hkey: HKEY = std::ptr::null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_READ,
            &raw mut hkey,
        )
    };
    if status != 0 || hkey.is_null() {
        return false;
    }
    let mut ty: u32 = 0;
    let mut size: u32 = 0;
    let exists = unsafe {
        RegQueryValueExW(
            hkey,
            val.as_ptr(),
            std::ptr::null_mut(),
            &raw mut ty,
            std::ptr::null_mut(),
            &raw mut size,
        )
    } == 0;
    unsafe {
        RegCloseKey(hkey);
    }
    exists && size > 0
}

pub fn set_autostart_enabled(enabled: bool) -> Result<()> {
    let subkey = to_wide(RUN_SUBKEY);
    let val = to_wide(VALUE_NAME);
    let mut hkey: HKEY = std::ptr::null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_WRITE,
            &raw mut hkey,
        )
    };
    anyhow::ensure!(
        status == 0 && !hkey.is_null(),
        "无法打开 Windows 注册表启动项 (code={status})"
    );
    let res = if enabled {
        let exe = std::env::current_exe().context("Cannot resolve hyshot.exe path")?;
        let cmd = format!("\"{}\" tray", exe.to_string_lossy());
        let wide = to_wide(&cmd);
        let rc = unsafe {
            RegSetValueExW(
                hkey,
                val.as_ptr(),
                0,
                REG_SZ,
                wide.as_ptr().cast::<u8>(),
                (wide.len() * 2) as u32,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(anyhow::anyhow!("写入开机自启注册表失败 (code={rc})"))
        }
    } else {
        let rc = unsafe { RegDeleteValueW(hkey, val.as_ptr()) };
        // ERROR_FILE_NOT_FOUND (2) means already disabled.
        if rc == 0 || rc == 2 {
            Ok(())
        } else {
            Err(anyhow::anyhow!("删除开机自启注册表失败 (code={rc})"))
        }
    };
    unsafe {
        RegCloseKey(hkey);
    }
    res
}
