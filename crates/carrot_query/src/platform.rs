//! Target platforms: the plain platform name of a `[target.<platform>.<kind>]` table (`spec/packages.md`, PKG27).
//!
//! The platform is evaluated for the requested build target, or otherwise for the host. The names are
//! `windows`, `linux`, `macos`, `wasi`, `browser`, `android`, `ios`, and `unix`. Unknown names are errors, so a typo
//! does not silently drop a dependency.

/// A target platform of a manifest table (`spec/packages.md`, PKG27).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    /// `unix`: Linux, macOS, Android, and iOS.
    Unix,
    /// `linux`.
    Linux,
    /// `macos`.
    Macos,
    /// `windows`.
    Windows,
    /// `wasi`: WebAssembly with WASI.
    Wasi,
    /// `browser`: freestanding WebAssembly.
    Browser,
    /// `android`: Android NDK.
    Android,
    /// `ios`: iOS device and Simulator.
    Ios,
}

/// The platform a target table is evaluated for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Host {
    /// The OS name from `carrot_tir::target_os`.
    pub os: &'static str,
}

impl Host {
    /// The build target, defaulting to the machine this compiler runs on.
    pub fn current() -> Host {
        Host { os: carrot_tir::target_os() }
    }
}

impl Platform {
    /// Parses the platform segment of a `[target.<platform>.<kind>]` header. The error is a message without its line;
    /// the manifest parser adds the line.
    pub fn parse(name: &str) -> Result<Platform, String> {
        match name {
            "windows" => Ok(Platform::Windows),
            "linux" => Ok(Platform::Linux),
            "macos" => Ok(Platform::Macos),
            "unix" => Ok(Platform::Unix),
            "wasi" => Ok(Platform::Wasi),
            "browser" => Ok(Platform::Browser),
            "android" => Ok(Platform::Android),
            "ios" => Ok(Platform::Ios),
            other => Err(format!(
                "unknown target platform `{other}`: a target table takes `windows`, `linux`, `macos`, `wasi`, `browser`, `android`, `ios`, or `unix`"
            )),
        }
    }

    /// The canonical platform key used in `[target.<platform>.<kind>]` headers.
    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Unix => "unix",
            Platform::Linux => "linux",
            Platform::Macos => "macos",
            Platform::Windows => "windows",
            Platform::Wasi => "wasi",
            Platform::Browser => "browser",
            Platform::Android => "android",
            Platform::Ios => "ios",
        }
    }

    /// Whether the platform holds on `host`.
    pub fn matches(&self, host: Host) -> bool {
        match self {
            Platform::Unix => matches!(host.os, "linux" | "macos" | "android" | "ios"),
            Platform::Linux => host.os == "linux",
            Platform::Macos => host.os == "macos",
            Platform::Windows => host.os == "windows",
            Platform::Wasi => host.os == "wasi",
            Platform::Browser => host.os == "browser",
            Platform::Android => host.os == "android",
            Platform::Ios => host.os == "ios",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINUX: Host = Host { os: "linux" };
    const WINDOWS: Host = Host { os: "windows" };
    const MAC: Host = Host { os: "macos" };
    const WASI: Host = Host { os: "wasi" };
    const BROWSER: Host = Host { os: "browser" };

    #[test]
    fn the_platforms_match_their_hosts() {
        assert_eq!(Platform::parse("unix"), Ok(Platform::Unix));
        assert_eq!(Platform::parse("linux"), Ok(Platform::Linux));
        assert_eq!(Platform::parse("macos"), Ok(Platform::Macos));
        assert_eq!(Platform::parse("windows"), Ok(Platform::Windows));
        assert_eq!(Platform::parse("wasi"), Ok(Platform::Wasi));
        assert!(Platform::Wasi.matches(WASI) && !Platform::Wasi.matches(LINUX));
        assert!(!Platform::Unix.matches(WASI));
        assert_eq!(Platform::parse("browser"), Ok(Platform::Browser));
        for name in ["unix", "linux", "macos", "windows", "wasi", "browser", "android", "ios"] {
            assert_eq!(Platform::parse(name).unwrap().as_str(), name);
        }
        for mobile in ["android", "ios"] {
            let host = Host { os: mobile };
            assert!(Platform::Unix.matches(host));
            assert!(Platform::parse(mobile).unwrap().matches(host));
            assert!(!Platform::Linux.matches(host) && !Platform::Macos.matches(host));
        }
        assert!(Platform::Browser.matches(BROWSER) && !Platform::Browser.matches(WASI));
        assert!(!Platform::Unix.matches(BROWSER) && !Platform::Wasi.matches(BROWSER));
        assert!(Platform::Unix.matches(LINUX) && Platform::Unix.matches(MAC) && !Platform::Unix.matches(WINDOWS));
        assert!(Platform::Linux.matches(LINUX) && !Platform::Linux.matches(MAC) && !Platform::Linux.matches(WINDOWS));
        assert!(Platform::Macos.matches(MAC) && !Platform::Macos.matches(LINUX) && !Platform::Macos.matches(WINDOWS));
        assert!(
            Platform::Windows.matches(WINDOWS) && !Platform::Windows.matches(LINUX) && !Platform::Windows.matches(MAC)
        );
    }

    #[test]
    fn unknown_platforms_are_errors() {
        let error = Platform::parse("wasm").unwrap_err();
        assert!(error.contains("unknown target platform `wasm`"), "{error}");
        assert!(error.contains("`android`, `ios`, or `unix`"), "{error}");
        assert!(Platform::parse("Windows").is_err());
        assert!(Platform::parse("").is_err());
    }
}
