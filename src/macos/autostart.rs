use anyhow::Result;
use objc2_service_management::{SMAppService, SMAppServiceStatus};

pub fn is_autostart_enabled() -> bool {
    let service = unsafe { SMAppService::mainAppService() };
    unsafe { service.status() == SMAppServiceStatus::Enabled }
}

pub fn set_autostart_enabled(enabled: bool) -> Result<()> {
    let service = unsafe { SMAppService::mainAppService() };
    if enabled {
        unsafe { service.registerAndReturnError() }.map_err(|e| {
            anyhow::anyhow!(
                "开启登录项失败（需从 Hyshot.app 运行）: {}",
                e.localizedDescription()
            )
        })?;
    } else {
        unsafe { service.unregisterAndReturnError() }
            .map_err(|e| anyhow::anyhow!("关闭登录项失败: {}", e.localizedDescription()))?;
    }
    Ok(())
}
