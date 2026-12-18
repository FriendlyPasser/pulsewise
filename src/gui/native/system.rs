//! Login items, the Trash and Reduce Motion, through the system frameworks.

use objc2::msg_send;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject};
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSError, NSFileManager, NSProcessInfo, NSString, NSURL};

use super::super::loginitem::{LaunchStatus, LoginError, LoginItemDriver};

#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

// ServiceManagement's SMErrors.h
const SM_ERROR_JOB_NOT_FOUND: isize = 6;
const SM_ERROR_LAUNCH_DENIED_BY_USER: isize = 11;
const SM_ERROR_ALREADY_REGISTERED: isize = 12;

// SMAppServiceStatus
const NOT_REGISTERED: isize = 0;
const ENABLED: isize = 1;
const REQUIRES_APPROVAL: isize = 2;
const NOT_FOUND: isize = 3;

/// SMAppService.mainAppService, from macOS 13.
pub struct SmDriver;

fn macos_13() -> bool {
    NSProcessInfo::processInfo().operatingSystemVersion().majorVersion >= 13
}

fn main_app_service() -> Option<Retained<AnyObject>> {
    if !macos_13() {
        return None;
    }
    let class = AnyClass::get(c"SMAppService")?;
    unsafe { msg_send![class, mainAppService] }
}

fn service_status(service: &AnyObject) -> isize {
    unsafe { msg_send![service, status] }
}

fn error_text(err: &NSError) -> String {
    err.localizedDescription().to_string()
}

impl LoginItemDriver for SmDriver {
    fn available(&self) -> bool {
        macos_13()
    }

    fn status(&self) -> Result<LaunchStatus, LoginError> {
        if !macos_13() {
            return Err(LoginError::Unsupported);
        }
        autoreleasepool(|_| {
            let Some(service) = main_app_service() else { return Ok(LaunchStatus::Unavailable) };
            Ok(match service_status(&service) {
                NOT_REGISTERED => LaunchStatus::Disabled,
                ENABLED => LaunchStatus::Enabled,
                REQUIRES_APPROVAL => LaunchStatus::RequiresApproval,
                _ => LaunchStatus::Unavailable,
            })
        })
    }

    fn set_enabled(&mut self, enabled: bool) -> Result<(), LoginError> {
        if !macos_13() {
            return Err(LoginError::Unsupported);
        }
        autoreleasepool(|_| {
            let Some(service) = main_app_service() else {
                return Err(LoginError::Other("ServiceManagement operation failed".into()));
            };
            let current = service_status(&service);
            let mut err: *mut NSError = std::ptr::null_mut();
            if enabled {
                if current == ENABLED {
                    return Ok(());
                }
                if current == REQUIRES_APPROVAL {
                    return Err(LoginError::RequiresApproval);
                }
                let ok: bool = unsafe { msg_send![&*service, registerAndReturnError: &mut err] };
                if ok {
                    return Ok(());
                }
                if let Some(err) = unsafe { err.as_ref() } {
                    if err.code() == SM_ERROR_ALREADY_REGISTERED {
                        return Ok(());
                    }
                    if err.code() == SM_ERROR_LAUNCH_DENIED_BY_USER {
                        return Err(LoginError::RequiresApproval);
                    }
                    return Err(LoginError::Other(error_text(err)));
                }
                return Err(LoginError::Other("ServiceManagement operation failed".into()));
            }
            if current == NOT_REGISTERED || current == NOT_FOUND {
                return Ok(());
            }
            let ok: bool = unsafe { msg_send![&*service, unregisterAndReturnError: &mut err] };
            if ok {
                return Ok(());
            }
            if let Some(err) = unsafe { err.as_ref() } {
                if err.code() == SM_ERROR_JOB_NOT_FOUND {
                    return Ok(());
                }
                return Err(LoginError::Other(error_text(err)));
            }
            Err(LoginError::Other("ServiceManagement operation failed".into()))
        })
    }

    fn open_system_settings(&mut self) -> Result<(), LoginError> {
        if !macos_13() {
            return Err(LoginError::Unsupported);
        }
        let Some(class) = AnyClass::get(c"SMAppService") else { return Err(LoginError::Unsupported) };
        autoreleasepool(|_| unsafe {
            let () = msg_send![class, openSystemSettingsLoginItems];
        });
        Ok(())
    }
}

/// Moves a file to the Trash; it is never deleted, so stays recoverable.
pub fn move_to_trash(path: &str) -> Result<(), String> {
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        let manager = NSFileManager::defaultManager();
        match manager.trashItemAtURL_resultingItemURL_error(&url, None) {
            Ok(()) => Ok(()),
            Err(err) => Err(error_text(&err)),
        }
    })
}

pub fn reduce_motion() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}
