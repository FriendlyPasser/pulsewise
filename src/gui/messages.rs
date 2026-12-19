//! The menu bar's own words, in each supported language.

use crate::panel::Locale;

pub struct GuiMessages {
    pub admin_update_prompt: &'static str,

    pub menu_display: &'static str,
    pub save_prefs_err_title: &'static str,
    pub save_prefs_err_msg: &'static str,
    pub keep_at_least_one: &'static str,
    pub restore_defaults: &'static str,
    pub open_at_login: &'static str,
    pub check_for_updates: &'static str,
    pub quit_app: &'static str,

    pub tray_separator: &'static str,
    pub tray_unavailable: &'static str,
    pub metric_memory: &'static str,
    pub metric_disk: &'static str,

    pub choose_folder_title: &'static str,
    pub choose_folder_btn: &'static str,

    pub login_tooltip_default: &'static str,
    pub login_tooltip_requires_approval: &'static str,
    pub login_approval_title: &'static str,
    pub login_approval_msg: &'static str,
    pub login_open_settings_btn: &'static str,
    pub login_cancel_btn: &'static str,
    pub login_open_settings_err_title: &'static str,
    pub login_open_settings_err_msg: &'static str,
    pub login_set_err_title: &'static str,
    pub login_read_err_msg: &'static str,
    pub login_change_err_msg: &'static str,
}

pub static GUI_MESSAGES_ZH_CN: GuiMessages = GuiMessages {
    admin_update_prompt: "Pulsewise 正在更新。",

    menu_display: "菜单栏显示",
    save_prefs_err_title: "无法保存显示设置",
    save_prefs_err_msg: "显示设置未保存，请稍后重试。",
    keep_at_least_one: "至少保留一项",
    restore_defaults: "恢复默认",
    open_at_login: "登录时打开",
    check_for_updates: "检查更新",
    quit_app: "退出 Pulsewise",

    tray_separator: "，",
    tray_unavailable: "不可用",
    metric_memory: "内存",
    metric_disk: "硬盘",

    choose_folder_title: "选择要扫描的目录",
    choose_folder_btn: "选择",

    login_tooltip_default: "登录时自动启动 Pulsewise",
    login_tooltip_requires_approval: "已在系统设置中禁用，点击前往开启",
    login_approval_title: "需要在系统设置中允许",
    login_approval_msg: "Pulsewise 的登录启动项已在系统设置中被禁用。请前往“系统设置 > 通用 > 登录项”重新开启。",
    login_open_settings_btn: "打开系统设置",
    login_cancel_btn: "取消",
    login_open_settings_err_title: "无法打开系统设置",
    login_open_settings_err_msg: "请手动前往“系统设置 > 通用 > 登录项”开启 Pulsewise。",
    login_set_err_title: "设置登录启动失败",
    login_read_err_msg: "无法读取当前登录启动状态，请稍后重试。",
    login_change_err_msg: "无法更改登录时打开设置，请稍后重试。",
};

pub static GUI_MESSAGES_EN: GuiMessages = GuiMessages {
    admin_update_prompt: "Pulsewise is updating.",

    menu_display: "Menu Bar Display",
    save_prefs_err_title: "Unable to Save Display Settings",
    save_prefs_err_msg: "Display settings were not saved. Please try again later.",
    keep_at_least_one: "Keep at least one",
    restore_defaults: "Restore Defaults",
    open_at_login: "Open at Login",
    check_for_updates: "Check for Updates",
    quit_app: "Quit Pulsewise",

    tray_separator: ", ",
    tray_unavailable: "unavailable",
    metric_memory: "Memory",
    metric_disk: "Disk",

    choose_folder_title: "Choose a Folder to Scan",
    choose_folder_btn: "Choose",

    login_tooltip_default: "Launch Pulsewise automatically at login",
    login_tooltip_requires_approval: "Disabled in System Settings. Click to enable.",
    login_approval_title: "Allow in System Settings",
    login_approval_msg: "Pulsewise is disabled under Login Items in System Settings. Open System Settings > General > Login Items to enable it.",
    login_open_settings_btn: "Open System Settings",
    login_cancel_btn: "Cancel",
    login_open_settings_err_title: "Unable to Open System Settings",
    login_open_settings_err_msg: "Please open System Settings > General > Login Items to enable Pulsewise manually.",
    login_set_err_title: "Open at Login Error",
    login_read_err_msg: "Unable to check the current Open at Login status. Please try again later.",
    login_change_err_msg: "Unable to change the Open at Login setting. Please try again later.",
};

pub fn messages_for_locale(loc: Locale) -> &'static GuiMessages {
    if loc.is_zh() { &GUI_MESSAGES_ZH_CN } else { &GUI_MESSAGES_EN }
}
