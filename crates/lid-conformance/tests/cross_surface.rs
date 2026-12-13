//! The same project must produce the same findings on every surface.
//!
//! lid-core is the reference. The `*_exact` properties also compare line
//! numbers and Info findings.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lid_conformance::generate::{arb_project, write_project};
use lid_conformance::norm::{Bag, diff, without_lines};
use lid_conformance::surfaces::{self, mcp::Mcp};
use proptest::prelude::*;

fn cases() -> u32 {
    std::env::var("LID_SURFACE_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(24)
}

fn check(name: &str, expected: &Bag, actual: &Bag) -> Result<(), TestCaseError> {
    prop_assert!(
        expected == actual,
        "lid-core vs {name}:\n{}",
        diff("lid-core", expected, name, actual)
    );
    Ok(())
}

/// Findings that carry a path; the LSP can only publish those.
fn located(b: &Bag) -> Bag {
    b.iter()
        .filter(|((_, _, p, _), _)| p.is_some())
        .map(|(k, v)| (k.clone(), *v))
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    // @spec XS-001
    #[test]
    fn cli_matches_core(project in arb_project()) {
        let dir = tempfile::tempdir().unwrap();
        write_project(dir.path(), &project);
        check("lidc", &surfaces::core::findings(dir.path()), &surfaces::cli::findings(dir.path()))?;
    }

    // @spec XS-002
    #[test]
    fn mcp_matches_core_ignoring_lines(project in arb_project()) {
        let dir = tempfile::tempdir().unwrap();
        write_project(dir.path(), &project);
        let core = without_lines(&surfaces::core::findings(dir.path()));
        let mcp = without_lines(&Mcp::start().findings(dir.path()));
        check("lid-mcp", &core, &mcp)?;
    }

    // @spec XS-003
    #[test]
    fn mcp_matches_core_exact(project in arb_project()) {
        let dir = tempfile::tempdir().unwrap();
        write_project(dir.path(), &project);
        let core = surfaces::core::findings(dir.path());
        let mcp = Mcp::start().findings(dir.path());
        check("lid-mcp", &core, &mcp)?;
    }

    // @spec XS-004
    #[test]
    fn lsp_matches_core_located(project in arb_project()) {
        let dir = tempfile::tempdir().unwrap();
        write_project(dir.path(), &project);
        let core = without_lines(&located(&surfaces::core::findings(dir.path())));
        let lsp = without_lines(&surfaces::lsp::findings(dir.path()).diagnostics);
        check("lid-lsp", &core, &lsp)?;
    }
}
