/// A supported UI language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locale {
    ZhCn,
    En,
}

impl Locale {
    pub fn is_zh(self) -> bool {
        self == Locale::ZhCn
    }
}

/// Resolves the best supported locale from a preference list.
pub fn match_locale<S: AsRef<str>>(preferred: &[S]) -> Locale {
    for raw in preferred {
        let tag = raw.as_ref().trim().replace('_', "-").to_lowercase();
        if tag.is_empty() {
            continue;
        }
        let parts: Vec<&str> = tag.split('-').collect();
        match parts[0] {
            "zh" => {
                if parts.len() > 1 && matches!(parts[1], "hans" | "cn" | "sg") {
                    return Locale::ZhCn;
                }
                if !parts[1..].iter().any(|p| matches!(*p, "hant" | "tw" | "hk" | "mo")) {
                    return Locale::ZhCn;
                }
            }
            "en" => return Locale::En,
            _ => {}
        }
    }
    Locale::En
}

fn env_locale() -> Locale {
    for name in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        let v = std::env::var(name).unwrap_or_default();
        let mut v = v.trim();
        if v.is_empty() {
            continue;
        }
        if let Some(i) = v.find(['.', '@']) {
            v = &v[..i];
        }
        if v.is_empty() || v.eq_ignore_ascii_case("C") || v.eq_ignore_ascii_case("POSIX") {
            continue;
        }
        return match_locale(&[v]);
    }
    Locale::En
}

/// The UI locale matched against macOS preferred languages.
#[cfg(target_os = "macos")]
pub fn system_locale() -> Locale {
    use core_foundation_sys::array::{CFArrayGetCount, CFArrayGetValueAtIndex};
    use core_foundation_sys::base::{CFRelease, CFTypeRef};
    use core_foundation_sys::locale::CFLocaleCopyPreferredLanguages;
    use core_foundation_sys::string::{
        CFStringGetCString, CFStringGetLength, CFStringGetMaximumSizeForEncoding, CFStringRef, kCFStringEncodingUTF8,
    };
    // SAFETY: the copied array is released once; items are borrowed from it.
    unsafe {
        let langs = CFLocaleCopyPreferredLanguages();
        if langs.is_null() {
            return env_locale();
        }
        let mut preferred = Vec::new();
        for i in 0..CFArrayGetCount(langs) {
            let item = CFArrayGetValueAtIndex(langs, i) as CFStringRef;
            if item.is_null() {
                continue;
            }
            let max = CFStringGetMaximumSizeForEncoding(CFStringGetLength(item), kCFStringEncodingUTF8) + 1;
            let mut buf = vec![0u8; max as usize];
            if CFStringGetCString(item, buf.as_mut_ptr() as *mut _, max, kCFStringEncodingUTF8) != 0 {
                let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
                preferred.push(String::from_utf8_lossy(&buf[..end]).into_owned());
            }
        }
        CFRelease(langs as CFTypeRef);
        if preferred.is_empty() {
            return env_locale();
        }
        match_locale(&preferred)
    }
}

/// The UI locale matched from POSIX locale environment variables.
#[cfg(not(target_os = "macos"))]
pub fn system_locale() -> Locale {
    env_locale()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_locales() {
        let cases: &[(&[&str], Locale)] = &[
            (&["zh-Hans-CN", "en-US"], Locale::ZhCn),
            (&["en-US", "zh-Hans-CN"], Locale::En),
            (&["zh-Hant-TW", "zh-Hans"], Locale::ZhCn),
            (&["zh-Hant-TW", "en-US"], Locale::En),
            (&["zh-Hant-TW"], Locale::En),
            (&["zh-HK"], Locale::En),
            (&["zh-MO"], Locale::En),
            (&["zh-SG"], Locale::ZhCn),
            (&["zh"], Locale::ZhCn),
            (&["ja-JP", "zh-Hans-CN"], Locale::ZhCn),
            (&["fr-FR", "de-DE"], Locale::En),
            (&["zh_CN"], Locale::ZhCn),
            (&[], Locale::En),
        ];
        for (preferred, want) in cases {
            assert_eq!(match_locale(preferred), *want, "{preferred:?}");
        }
    }

    #[test]
    fn env_locales() {
        let _guard = crate::panel::tests::ENV.lock().unwrap_or_else(|e| e.into_inner());
        let set = |all: &str, msgs: &str, lang: &str| {
            // SAFETY: tests that touch the environment hold ENV.
            unsafe {
                std::env::set_var("LC_ALL", all);
                std::env::set_var("LC_MESSAGES", msgs);
                std::env::set_var("LANG", lang);
            }
        };
        set("en_US.UTF-8", "", "zh_CN.UTF-8");
        assert_eq!(env_locale(), Locale::En);
        set("C", "POSIX", "zh_CN.UTF-8");
        assert_eq!(env_locale(), Locale::ZhCn);
        set("", "", "");
        assert_eq!(env_locale(), Locale::En);
    }
}
