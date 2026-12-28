//! Linux Chromium-family browser discovery and Native Messaging directories.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Browser {
    Chrome,
    Chromium,
    Edge,
    Yandex,
    Brave,
}

impl Browser {
    pub(crate) const ALL: [Self; 5] = [
        Self::Chrome,
        Self::Chromium,
        Self::Edge,
        Self::Yandex,
        Self::Brave,
    ];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Chrome => "google-chrome",
            Self::Chromium => "chromium",
            Self::Edge => "microsoft-edge",
            Self::Yandex => "yandex-browser",
            Self::Brave => "brave-browser",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Chrome => "Chrome",
            Self::Chromium => "Chromium",
            Self::Edge => "Edge",
            Self::Yandex => "Яндекс Браузер",
            Self::Brave => "Brave",
        }
    }

    fn candidate_paths(self) -> &'static [&'static str] {
        match self {
            Self::Chrome => &[
                "/opt/google/chrome/chrome",
                "/usr/bin/google-chrome-stable",
                "/usr/bin/google-chrome",
            ],
            Self::Chromium => &[
                "/usr/lib/chromium/chromium",
                "/usr/lib/chromium-browser/chromium-browser",
                "/usr/bin/chromium",
                "/usr/bin/chromium-browser",
            ],
            Self::Edge => &[
                "/opt/microsoft/msedge/msedge",
                "/usr/bin/microsoft-edge-stable",
                "/usr/bin/microsoft-edge",
            ],
            Self::Yandex => &[
                "/opt/yandex/browser/yandex_browser",
                "/opt/yandex/browser/yandex-browser",
                "/usr/bin/yandex-browser-stable",
                "/usr/bin/yandex-browser",
            ],
            Self::Brave => &[
                "/opt/brave.com/brave/brave",
                "/usr/bin/brave-browser-stable",
                "/usr/bin/brave-browser",
            ],
        }
    }

    pub(crate) fn installations(self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for raw in self.candidate_paths() {
            let path = PathBuf::from(raw);
            if fs::metadata(&path).is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0) {
                let canon = fs::canonicalize(&path).unwrap_or(path);
                if !out.contains(&canon) {
                    out.push(canon);
                }
            }
        }
        out
    }

    pub(crate) fn nmh_dir(self) -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|h| PathBuf::from(h).join(".config"))
            })?;
        let rel = match self {
            Self::Chrome => "google-chrome/NativeMessagingHosts",
            Self::Chromium => "chromium/NativeMessagingHosts",
            Self::Edge => "microsoft-edge/NativeMessagingHosts",
            Self::Yandex => "yandex-browser/NativeMessagingHosts",
            Self::Brave => "BraveSoftware/Brave-Browser/NativeMessagingHosts",
        };
        Some(base.join(rel))
    }

    pub(crate) fn for_image(image: &Path) -> Option<Self> {
        let canon = fs::canonicalize(image).unwrap_or_else(|_| image.to_path_buf());
        let text = canon.to_string_lossy();
        if cfg!(debug_assertions) && text.ends_with("chrome-linux64/chrome") {
            return Some(Self::Chrome);
        }
        for browser in Self::ALL {
            if browser.installations().iter().any(|p| p == &canon) {
                return Some(browser);
            }
            if browser.candidate_paths().iter().any(|raw| {
                Path::new(raw) == image
                    || fs::canonicalize(raw).ok().as_deref() == Some(canon.as_path())
            }) {
                return Some(browser);
            }
        }
        // Fallback for distro wrapper scripts pointing at `/usr/lib/.../chrome` or `msedge`.
        let lower = text.to_ascii_lowercase();
        if lower.contains("/google/chrome/") {
            Some(Self::Chrome)
        } else if lower.contains("/microsoft/msedge/") {
            Some(Self::Edge)
        } else if lower.contains("/yandex/browser") {
            Some(Self::Yandex)
        } else if lower.contains("/brave.com/brave/") || lower.contains("/brave-browser/") {
            Some(Self::Brave)
        } else if lower.contains("/chromium") && lower.ends_with("/chromium") {
            Some(Self::Chromium)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_ids_and_nmh_dirs_are_distinct() {
        let ids: Vec<_> = Browser::ALL.iter().map(|b| b.id()).collect();
        assert_eq!(
            ids,
            [
                "google-chrome",
                "chromium",
                "microsoft-edge",
                "yandex-browser",
                "brave-browser"
            ]
        );
        for b in Browser::ALL {
            let dir = b.nmh_dir().unwrap();
            assert!(dir.ends_with("NativeMessagingHosts"));
        }
        assert_eq!(
            Browser::for_image(Path::new("/opt/google/chrome/chrome")),
            Some(Browser::Chrome)
        );
        assert_eq!(
            Browser::for_image(Path::new("/opt/microsoft/msedge/msedge")),
            Some(Browser::Edge)
        );
        assert_eq!(
            Browser::for_image(Path::new("/opt/yandex/browser/yandex_browser")),
            Some(Browser::Yandex)
        );
        assert_eq!(
            Browser::for_image(Path::new("/opt/brave.com/brave/brave")),
            Some(Browser::Brave)
        );
        assert_eq!(Browser::for_image(Path::new("/usr/bin/curl")), None);
    }
}
