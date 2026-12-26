//! M5.3 linker flag validation and normalization for build/run.

use crate::ast::{Diagnostic, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Subsystem {
    #[default]
    Console,
    Windows,
}

impl Subsystem {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "console" => Ok(Subsystem::Console),
            "windows" => Ok(Subsystem::Windows),
            other => Err(format!(
                "invalid --subsystem value '{}': expected 'console' or 'windows'",
                other
            )),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct LinkOptions {
    pub link_libs: Vec<String>,
    pub lib_dirs: Vec<String>,
    pub include_dirs: Vec<String>,
    pub subsystem: Subsystem,
}

impl LinkOptions {
    /// Base library name with an optional trailing `.lib`/`.a` removed.
    pub fn lib_base(name: &str) -> &str {
        if name.len() > 4 && name[name.len() - 4..].eq_ignore_ascii_case(".lib") {
            &name[..name.len() - 4]
        } else if name.len() > 2 && name[name.len() - 2..].eq_ignore_ascii_case(".a") {
            &name[..name.len() - 2]
        } else {
            name
        }
    }

    pub fn msvc_lib_arg(name: &str) -> String {
        format!("{}.lib", Self::lib_base(name))
    }

    pub fn gnu_lib_arg(name: &str) -> String {
        format!("-l{}", Self::lib_base(name))
    }
}

fn valid_link_lib(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphanumeric() || matches!(first, '_' | '.' | '+')) {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '+' | '-'))
}

fn valid_dir_arg(value: &str) -> bool {
    if value.is_empty() {
        return false;
    }
    value.chars().all(|c| {
        !c.is_control()
            && !matches!(
                c,
                '"' | '&'
                    | '|'
                    | '<'
                    | '>'
                    | '^'
                    | '%'
                    | '!'
                    | ';'
                    | '`'
                    | '$'
                    | '('
                    | ')'
                    | '\''
                    | '*'
                    | '?'
            )
    })
}

fn e0604(message: impl Into<String>, file: &str) -> Diagnostic {
    Diagnostic::new("E0604", message, file, Span { line: 1, col: 1 })
}

pub fn validate_link_options(
    link_libs: &[String],
    lib_dirs: &[String],
    include_dirs: &[String],
    subsystem: Subsystem,
    file: &str,
) -> Result<LinkOptions, Diagnostic> {
    for name in link_libs {
        if !valid_link_lib(name) {
            return Err(e0604(
                format!("invalid --link-lib value '{}'", name),
                file,
            ));
        }
    }
    for dir in lib_dirs {
        if !valid_dir_arg(dir) {
            return Err(e0604(
                format!("invalid --lib-dir value '{}'", dir),
                file,
            ));
        }
    }
    for dir in include_dirs {
        if !valid_dir_arg(dir) {
            return Err(e0604(
                format!("invalid --include-dir value '{}'", dir),
                file,
            ));
        }
    }
    if subsystem == Subsystem::Windows && !cfg!(windows) {
        return Err(e0604(
            "--subsystem windows is only supported on Windows hosts",
            file,
        ));
    }
    Ok(LinkOptions {
        link_libs: link_libs.to_vec(),
        lib_dirs: lib_dirs.to_vec(),
        include_dirs: include_dirs.to_vec(),
        subsystem,
    })
}

pub fn validate_subsystem_for_compiler(
    opts: &LinkOptions,
    is_msvc: bool,
    file: &str,
) -> Result<(), Diagnostic> {
    if opts.subsystem == Subsystem::Windows && !is_msvc {
        return Err(e0604(
            "--subsystem windows requires MSVC cl.exe on Windows",
            file,
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_lib_validation() {
        assert!(valid_link_lib("kernel32"));
        assert!(valid_link_lib("foo.bar+1-2_lib"));
        assert!(valid_link_lib("foo.lib"));
        assert!(!valid_link_lib(""));
        assert!(!valid_link_lib("-lfoo"));
        assert!(!valid_link_lib("/foo"));
        assert!(!valid_link_lib("\\foo"));
        assert!(!valid_link_lib("kernel32&calc"));
        assert!(!valid_link_lib("a b"));
        assert_eq!(LinkOptions::msvc_lib_arg("foo"), "foo.lib");
        assert_eq!(LinkOptions::msvc_lib_arg("foo.lib"), "foo.lib");
        assert_eq!(LinkOptions::msvc_lib_arg("foo.a"), "foo.lib");
        assert_eq!(LinkOptions::gnu_lib_arg("foo"), "-lfoo");
        assert_eq!(LinkOptions::gnu_lib_arg("foo.lib"), "-lfoo");
        assert_eq!(LinkOptions::gnu_lib_arg("foo.a"), "-lfoo");
    }

    #[test]
    fn dir_validation() {
        assert!(valid_dir_arg("C:/tmp/lib dir"));
        assert!(valid_dir_arg("C:\\Program Files\\lib"));
        assert!(!valid_dir_arg(""));
        assert!(!valid_dir_arg("C:/tmp&rem"));
        assert!(!valid_dir_arg("C:/tmp;rem"));
        assert!(!valid_dir_arg("C:/tmp\nrem"));
    }

    #[test]
    fn validate_link_options_reports_e0604() {
        let ok = validate_link_options(
            &["kernel32".to_string(), "foo.lib".to_string(), "bar.a".to_string()],
            &["C:/lib dir".to_string()],
            &["C:\\Program Files\\inc".to_string()],
            Subsystem::Console,
            "main.lm",
        )
        .expect("valid link options");
        assert_eq!(ok.link_libs.len(), 3);
        for (libs, dirs, incs) in [
            (vec!["kernel32&calc"], vec![], vec![]),
            (vec!["-lfoo"], vec![], vec![]),
            (vec!["/DEFAULTLIB:foo"], vec![], vec![]),
            (vec!["foo\\bar"], vec![], vec![]),
            (vec![""], vec![], vec![]),
            (vec![], vec!["C:/tmp&rem"], vec![]),
            (vec![], vec![""], vec![]),
            (vec![], vec![], vec!["a>b"]),
            (vec![], vec![], vec!["a|b"]),
            (vec![], vec![], vec!["a\"b"]),
            (vec![], vec![], vec!["a%PATH%b"]),
            (vec![], vec![], vec!["a(b)"]),
        ] {
            let err = validate_link_options(
                &libs.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                &dirs.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                &incs.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                Subsystem::Console,
                "main.lm",
            )
            .expect_err("metacharacter must be rejected");
            assert_eq!(err.code, "E0604");
        }
    }

    #[test]
    fn subsystem_parse_and_compiler_gate() {
        assert_eq!(Subsystem::parse("console").unwrap(), Subsystem::Console);
        assert_eq!(Subsystem::parse("windows").unwrap(), Subsystem::Windows);
        assert!(Subsystem::parse("gui").is_err());
        let windows = LinkOptions { subsystem: Subsystem::Windows, ..Default::default() };
        let err = validate_subsystem_for_compiler(&windows, false, "main.lm").unwrap_err();
        assert_eq!(err.code, "E0604");
        assert!(validate_subsystem_for_compiler(&windows, true, "main.lm").is_ok());
        let console = LinkOptions::default();
        assert!(validate_subsystem_for_compiler(&console, false, "main.lm").is_ok());
    }
}
