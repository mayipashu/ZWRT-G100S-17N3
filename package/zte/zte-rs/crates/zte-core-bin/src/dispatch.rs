// SPDX-License-Identifier: GPL-2.0-only
//! Pure multi-call argv[0] / subcommand dispatcher for `zte-core`.
//!
//! Separated from process I/O (`std::env::args`, `std::process::exit`) so every
//! invocation mode (symlink basename, `zte-core <applet>`, `--list`, `--version`,
//! `--help`, unknown applet) is deterministically unit-testable.

pub const ENGINE_BANNER: &str = "ZTE_RS_ENGINE v2.0.0 (zte-core multi-call Rust engine)";
pub const PROG_NAME: &str = "zte-core";

pub type AppletFn = fn(&[String]) -> i32;

#[derive(Clone, Copy)]
pub struct Applet {
    pub name: &'static str,
    pub entry: AppletFn,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Run {
        applet_index: usize,
        argv: Vec<String>,
    },
    List,
    Version,
    Help {
        exit_code: i32,
        unknown: Option<String>,
    },
}

/// Extract the final path component (basename) from an `argv[0]` string.
pub fn basename(path: &str) -> &str {
    match path.rsplit('/').next() {
        Some(name) if !name.is_empty() => name,
        _ => path,
    }
}

pub fn find_applet(applets: &[Applet], name: &str) -> Option<usize> {
    if name.is_empty() {
        return None;
    }
    applets.iter().position(|ap| ap.name == name)
}

/// Resolve raw process `argv` into a concrete dispatch `Action`.
///
/// ABI contract (#15): every applet receives C-style `argv` where `argv[0]` is
/// ALWAYS the canonical applet basename (e.g. `"cpupin"`, `"zte-pondctl"`),
/// and `argv[1..]` are the CLI flags/arguments after it.
pub fn resolve(applets: &[Applet], raw_args: &[String]) -> Action {
    let prog = raw_args
        .first()
        .map(|s| basename(s.as_str()))
        .unwrap_or(PROG_NAME);

    if let Some(idx) = find_applet(applets, prog) {
        let mut argv = Vec::with_capacity(raw_args.len());
        argv.push(applets[idx].name.to_string());
        if raw_args.len() > 1 {
            argv.extend_from_slice(&raw_args[1..]);
        }
        return Action::Run {
            applet_index: idx,
            argv,
        };
    }

    if prog == PROG_NAME {
        let Some(first) = raw_args.get(1) else {
            return Action::Help {
                exit_code: 2,
                unknown: None,
            };
        };
        match first.as_str() {
            "-h" | "--help" => {
                return Action::Help {
                    exit_code: 0,
                    unknown: None,
                };
            }
            "--list" => return Action::List,
            "-V" | "--version" => return Action::Version,
            sub => {
                if let Some(idx) = find_applet(applets, sub) {
                    let mut argv = Vec::with_capacity(raw_args.len().saturating_sub(1));
                    argv.push(applets[idx].name.to_string());
                    if raw_args.len() > 2 {
                        argv.extend_from_slice(&raw_args[2..]);
                    }
                    return Action::Run {
                        applet_index: idx,
                        argv,
                    };
                }
                return Action::Help {
                    exit_code: 2,
                    unknown: Some(sub.to_string()),
                };
            }
        }
    }

    Action::Help {
        exit_code: 2,
        unknown: Some(prog.to_string()),
    }
}

pub fn format_list(applets: &[Applet]) -> String {
    let mut out = String::new();
    for ap in applets {
        out.push_str(ap.name);
        out.push('\n');
    }
    out
}

pub fn format_usage(applets: &[Applet], unknown: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(name) = unknown {
        out.push_str("zte-core: unknown applet: ");
        out.push_str(name);
        out.push('\n');
    }
    out.push_str(ENGINE_BANNER);
    out.push_str("\nUsage: zte-core <applet> [args...]\n");
    out.push_str("       zte-core --list | --version | --help\n");
    out.push_str("Available applets (");
    out.push_str(&applets.len().to_string());
    out.push_str("):");
    for ap in applets {
        out.push(' ');
        out.push_str(ap.name);
    }
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_a(_args: &[String]) -> i32 {
        11
    }
    fn dummy_b(_args: &[String]) -> i32 {
        22
    }

    const SAMPLE: &[Applet] = &[
        Applet {
            name: "cpupin",
            entry: dummy_a,
        },
        Applet {
            name: "zte-pondctl",
            entry: dummy_b,
        },
    ];

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|v| (*v).to_string()).collect()
    }

    #[test]
    fn resolves_symlink_invocation_with_basename_argv0() {
        let act = resolve(SAMPLE, &s(&["/usr/sbin/cpupin", "--cpu", "0"]));
        assert_eq!(
            act,
            Action::Run {
                applet_index: 0,
                argv: s(&["cpupin", "--cpu", "0"]),
            }
        );
    }

    #[test]
    fn resolves_multicall_subcommand_invocation() {
        let act = resolve(
            SAMPLE,
            &s(&["/usr/sbin/zte-core", "zte-pondctl", "status"]),
        );
        assert_eq!(
            act,
            Action::Run {
                applet_index: 1,
                argv: s(&["zte-pondctl", "status"]),
            }
        );
    }

    #[test]
    fn resolves_list_version_help_and_errors() {
        assert_eq!(resolve(SAMPLE, &s(&["zte-core", "--list"])), Action::List);
        assert_eq!(
            resolve(SAMPLE, &s(&["zte-core", "--version"])),
            Action::Version
        );
        assert_eq!(resolve(SAMPLE, &s(&["zte-core", "-V"])), Action::Version);
        assert_eq!(
            resolve(SAMPLE, &s(&["zte-core", "--help"])),
            Action::Help {
                exit_code: 0,
                unknown: None,
            }
        );
        assert_eq!(
            resolve(SAMPLE, &s(&["zte-core"])),
            Action::Help {
                exit_code: 2,
                unknown: None,
            }
        );
        assert_eq!(
            resolve(SAMPLE, &s(&["zte-core", "bogus"])),
            Action::Help {
                exit_code: 2,
                unknown: Some("bogus".to_string()),
            }
        );
        assert_eq!(
            resolve(SAMPLE, &s(&["/usr/sbin/unknown-link"])),
            Action::Help {
                exit_code: 2,
                unknown: Some("unknown-link".to_string()),
            }
        );
    }

    #[test]
    fn formats_list_and_usage_with_engine_banner() {
        assert_eq!(format_list(SAMPLE), "cpupin\nzte-pondctl\n");
        let usage = format_usage(SAMPLE, Some("nope"));
        assert!(usage.contains("ZTE_RS_ENGINE"));
        assert!(usage.contains("unknown applet: nope"));
        assert!(usage.contains("cpupin"));
        assert!(usage.contains("zte-pondctl"));
    }
}
