// SPDX-License-Identifier: GPL-2.0-only

//! Command-line argument checking (`m_argv.c`).

/// Owned argument vector with Doom's case-insensitive parameter lookup.
#[derive(Debug, Clone, Default)]
pub struct Argv {
    args: Vec<String>,
}

impl Argv {
    pub fn new(args: Vec<String>) -> Self {
        Self { args }
    }

    pub fn from_env() -> Self {
        Self {
            args: std::env::args().collect(),
        }
    }

    pub fn args(&self) -> &[String] {
        &self.args
    }

    pub fn len(&self) -> usize {
        self.args.len()
    }

    pub fn is_empty(&self) -> bool {
        self.args.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&str> {
        self.args.get(index).map(String::as_str)
    }

    /// `M_CheckParm`: return the index of the first argument matching
    /// `param` case-insensitively. Mirrors the C return convention
    /// (index into the full argv including argv[0]); `None` means absent.
    pub fn check_parm(&self, param: &str) -> Option<usize> {
        self.args
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, arg)| arg.eq_ignore_ascii_case(param))
            .map(|(index, _)| index)
    }

    /// Value following a parameter, e.g. `get_parm_value("-skill")`.
    pub fn parm_value(&self, param: &str) -> Option<&str> {
        let index = self.check_parm(param)?;
        self.get(index + 1)
    }

    /// Collect non-option values after `param` until the next `-` argument
    /// (used by `-file` in `d_main.c`).
    pub fn parm_values_until_dash(&self, param: &str) -> Vec<&str> {
        let Some(index) = self.check_parm(param) else {
            return Vec::new();
        };
        self.args
            .iter()
            .skip(index + 1)
            .take_while(|arg| !arg.starts_with('-'))
            .map(String::as_str)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args() -> Argv {
        Argv::new(
            [
                "doom",
                "-warp",
                "1",
                "2",
                "-file",
                "pwad1.wad",
                "pwad2.wad",
                "-SKILL",
                "3",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        )
    }

    #[test]
    fn check_parm_is_case_insensitive() {
        let a = args();
        assert_eq!(a.check_parm("-warp"), Some(1));
        assert_eq!(a.check_parm("-WARP"), Some(1));
        assert_eq!(a.check_parm("-skill"), Some(7));
        assert_eq!(a.check_parm("-nope"), None);
        assert_eq!(a.parm_value("-warp"), Some("1"));
        assert_eq!(a.parm_value("-skill"), Some("3"));
        assert_eq!(a.parm_value("-nope"), None);
    }

    #[test]
    fn values_until_next_dash() {
        let a = args();
        assert_eq!(
            a.parm_values_until_dash("-file"),
            vec!["pwad1.wad", "pwad2.wad"]
        );
        assert_eq!(a.parm_values_until_dash("-warp"), vec!["1", "2"]);
        assert!(a.parm_values_until_dash("-missing").is_empty());
    }
}
