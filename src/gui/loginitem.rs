//! Open at Login: the menu item, and what clicking it does.

use super::messages::GuiMessages;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchStatus {
    Disabled,
    Enabled,
    RequiresApproval,
    Unavailable,
}

impl LaunchStatus {
    pub fn enabled(self) -> bool {
        self == LaunchStatus::Enabled
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginError {
    RequiresApproval,
    Unsupported,
    Other(String),
}

impl std::fmt::Display for LoginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoginError::RequiresApproval => f.write_str("launch at login requires approval in System Settings"),
            LoginError::Unsupported => f.write_str("launch at login is not supported on this platform"),
            LoginError::Other(msg) => f.write_str(msg),
        }
    }
}

pub trait LoginItemDriver {
    fn available(&self) -> bool;
    fn status(&self) -> Result<LaunchStatus, LoginError>;
    fn set_enabled(&mut self, enabled: bool) -> Result<(), LoginError>;
    fn open_system_settings(&mut self) -> Result<(), LoginError>;
}

pub trait LoginPrompt {
    fn confirm_open_settings(&mut self);
    fn show_error(&mut self, title: &str, message: &str);
}

/// The menu item's checkmark and tooltip.
pub trait CheckItem {
    fn set_checked(&mut self, checked: bool);
    fn set_tooltip(&mut self, tooltip: &str);
}

pub fn apply_login_item_presentation(item: Option<&mut dyn CheckItem>, status: LaunchStatus, msg: &GuiMessages) {
    let Some(item) = item else { return };
    let tooltip = if status == LaunchStatus::RequiresApproval {
        msg.login_tooltip_requires_approval
    } else {
        msg.login_tooltip_default
    };
    item.set_checked(status.enabled());
    item.set_tooltip(tooltip);
}

pub fn sync_login_item(
    item: Option<&mut dyn CheckItem>,
    driver: &dyn LoginItemDriver,
    msg: &GuiMessages,
) -> LaunchStatus {
    let Some(item) = item else { return LaunchStatus::Unavailable };
    let status = driver.status().unwrap_or_else(|err| {
        crate::log::logf!("pulsewise: login item status: {err}");
        LaunchStatus::Unavailable
    });
    apply_login_item_presentation(Some(item), status, msg);
    status
}

pub fn toggle_login_item(
    item: &mut dyn CheckItem,
    driver: &mut dyn LoginItemDriver,
    prompt: &mut dyn LoginPrompt,
    msg: &GuiMessages,
) {
    let current = match driver.status() {
        Ok(status) => status,
        Err(err) => {
            crate::log::logf!("pulsewise: login item status: {err}");
            apply_login_item_presentation(Some(item), LaunchStatus::Unavailable, msg);
            prompt.show_error(msg.login_set_err_title, msg.login_read_err_msg);
            return;
        }
    };
    if current == LaunchStatus::RequiresApproval {
        apply_login_item_presentation(Some(item), current, msg);
        prompt.confirm_open_settings();
        return;
    }
    if let Err(err) = driver.set_enabled(!current.enabled()) {
        if err == LoginError::RequiresApproval {
            apply_login_item_presentation(Some(item), LaunchStatus::RequiresApproval, msg);
            prompt.confirm_open_settings();
            return;
        }
        crate::log::logf!("pulsewise: set launch at login: {err}");
        apply_login_item_presentation(Some(item), current, msg);
        prompt.show_error(msg.login_set_err_title, msg.login_change_err_msg);
        return;
    }
    if sync_login_item(Some(item), driver, msg) == LaunchStatus::RequiresApproval {
        prompt.confirm_open_settings();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::messages::messages_for_locale;
    use crate::panel::Locale;

    #[derive(Default)]
    struct Item {
        checked: bool,
        tooltip: String,
    }

    impl Item {
        fn new(checked: bool) -> Item {
            Item { checked, tooltip: String::new() }
        }
    }

    impl CheckItem for Item {
        fn set_checked(&mut self, checked: bool) {
            self.checked = checked;
        }
        fn set_tooltip(&mut self, tooltip: &str) {
            self.tooltip = tooltip.to_string();
        }
    }

    struct Driver {
        live: LaunchStatus,
        status_err: Option<LoginError>,
        set_err: Option<LoginError>,
        next: Option<LaunchStatus>,
        set_calls: Vec<bool>,
    }

    fn driver(live: LaunchStatus) -> Driver {
        Driver { live, status_err: None, set_err: None, next: None, set_calls: Vec::new() }
    }

    impl LoginItemDriver for Driver {
        fn available(&self) -> bool {
            true
        }
        fn status(&self) -> Result<LaunchStatus, LoginError> {
            match &self.status_err {
                Some(e) => Err(e.clone()),
                None => Ok(self.live),
            }
        }
        fn set_enabled(&mut self, enabled: bool) -> Result<(), LoginError> {
            self.set_calls.push(enabled);
            if let Some(e) = &self.set_err {
                return Err(e.clone());
            }
            self.live = self.next.unwrap_or(if enabled { LaunchStatus::Enabled } else { LaunchStatus::Disabled });
            Ok(())
        }
        fn open_system_settings(&mut self) -> Result<(), LoginError> {
            Ok(())
        }
    }

    #[derive(Default)]
    struct Prompt {
        confirms: usize,
        errors: Vec<(String, String)>,
    }

    impl LoginPrompt for Prompt {
        fn confirm_open_settings(&mut self) {
            self.confirms += 1;
        }
        fn show_error(&mut self, title: &str, message: &str) {
            self.errors.push((title.into(), message.into()));
        }
    }

    const LOCALES: [Locale; 2] = [Locale::ZhCn, Locale::En];

    #[test]
    fn sync_reflects_live_status() {
        use LaunchStatus::*;
        for loc in LOCALES {
            let msg = messages_for_locale(loc);
            let cases = [
                (Disabled, None, false, msg.login_tooltip_default, Disabled),
                (Enabled, None, true, msg.login_tooltip_default, Enabled),
                (RequiresApproval, None, false, msg.login_tooltip_requires_approval, RequiresApproval),
                (Unavailable, None, false, msg.login_tooltip_default, Unavailable),
                (
                    Enabled,
                    Some(LoginError::Other("query failed".into())),
                    false,
                    msg.login_tooltip_default,
                    Unavailable,
                ),
            ];
            for (status, err, checked, tooltip, ret) in cases {
                let mut item = Item::new(true);
                let mut d = driver(status);
                d.status_err = err;
                assert_eq!(sync_login_item(Some(&mut item), &d, msg), ret);
                assert_eq!(item.checked, checked);
                assert_eq!(item.tooltip, tooltip);
            }
            assert_eq!(sync_login_item(None, &driver(Enabled), msg), Unavailable);
        }
    }

    #[test]
    fn toggle_transitions() {
        for loc in LOCALES {
            let msg = messages_for_locale(loc);
            let mut item = Item::new(false);
            let mut d = driver(LaunchStatus::Disabled);
            let mut p = Prompt::default();
            toggle_login_item(&mut item, &mut d, &mut p, msg);
            assert_eq!(d.set_calls, [true]);
            assert!(item.checked && item.tooltip == msg.login_tooltip_default);
            assert!(p.confirms == 0 && p.errors.is_empty());
            toggle_login_item(&mut item, &mut d, &mut p, msg);
            assert_eq!(d.set_calls, [true, false]);
            assert!(!item.checked && item.tooltip == msg.login_tooltip_default);
            assert!(p.confirms == 0 && p.errors.is_empty());
        }
    }

    #[test]
    fn toggle_requires_approval() {
        for loc in LOCALES {
            let msg = messages_for_locale(loc);
            // already requires approval
            let mut item = Item::new(true);
            let mut d = driver(LaunchStatus::RequiresApproval);
            let mut p = Prompt::default();
            toggle_login_item(&mut item, &mut d, &mut p, msg);
            assert!(d.set_calls.is_empty());
            assert!(!item.checked && item.tooltip == msg.login_tooltip_requires_approval);
            assert!(p.confirms == 1 && p.errors.is_empty());
            // set_enabled returns the approval error
            let mut item = Item::new(true);
            let mut d = driver(LaunchStatus::Disabled);
            d.set_err = Some(LoginError::RequiresApproval);
            let mut p = Prompt::default();
            toggle_login_item(&mut item, &mut d, &mut p, msg);
            assert!(!item.checked && item.tooltip == msg.login_tooltip_requires_approval);
            assert!(p.confirms == 1 && p.errors.is_empty());
            // the live status needs approval after registering
            let mut item = Item::new(true);
            let mut d = driver(LaunchStatus::Disabled);
            d.next = Some(LaunchStatus::RequiresApproval);
            let mut p = Prompt::default();
            toggle_login_item(&mut item, &mut d, &mut p, msg);
            assert!(!item.checked && item.tooltip == msg.login_tooltip_requires_approval);
            assert!(p.confirms == 1 && p.errors.is_empty());
        }
    }

    #[test]
    fn toggle_restores_state_on_error() {
        for loc in LOCALES {
            let msg = messages_for_locale(loc);
            let change_err = vec![(msg.login_set_err_title.to_string(), msg.login_change_err_msg.to_string())];
            let mut item = Item::new(true);
            let mut d = driver(LaunchStatus::Disabled);
            d.set_err = Some(LoginError::Other("invalid signature".into()));
            let mut p = Prompt::default();
            toggle_login_item(&mut item, &mut d, &mut p, msg);
            assert!(!item.checked);
            assert!(p.confirms == 0 && p.errors == change_err);

            let mut item = Item::new(false);
            let mut d = driver(LaunchStatus::Enabled);
            d.set_err = Some(LoginError::Other("unregister failed".into()));
            let mut p = Prompt::default();
            toggle_login_item(&mut item, &mut d, &mut p, msg);
            assert!(item.checked);
            assert!(p.confirms == 0 && p.errors == change_err);

            let mut item = Item::new(true);
            let mut d = driver(LaunchStatus::Disabled);
            d.status_err = Some(LoginError::Other("status unavailable".into()));
            let mut p = Prompt::default();
            toggle_login_item(&mut item, &mut d, &mut p, msg);
            assert!(d.set_calls.is_empty() && !item.checked);
            let read_err = vec![(msg.login_set_err_title.to_string(), msg.login_read_err_msg.to_string())];
            assert!(p.confirms == 0 && p.errors == read_err);
        }
    }
}
