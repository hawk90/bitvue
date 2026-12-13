// Lock Check module tests

// ============================================================================
// Fixtures
// ============================================================================
#[allow(dead_code)]
fn create_test_result() -> LockCheckResult {
    LockCheckResult::Pass
}

#[allow(dead_code)]
fn create_test_item() -> LockCheckItem {
    LockCheckItem {
        id: "TEST-1".to_string(),
        category: LockCheckCategory::Workspace,
        description: "Test check".to_string(),
        result: LockCheckResult::Pass,
        message: "Passed".to_string(),
        contract_ref: Some("TEST_CONTRACT".to_string()),
    }
}

#[allow(dead_code)]
fn create_test_report() -> LockCheckReport {
    LockCheckReport::new("v14".to_string(), 1000)
}

#[allow(dead_code)]
fn create_test_executor() -> LockCheckExecutor {
    LockCheckExecutor::new("v14".to_string())
}

// ============================================================================
// LockCheckResult Tests
// ============================================================================
#[cfg(test)]
mod result_tests {
#[allow(unused_imports)]
    use super::*;

    #[test]
    fn test_is_passing() {
        assert!(LockCheckResult::Pass.is_passing());
        assert!(LockCheckResult::Warning.is_passing());
        assert!(LockCheckResult::Skip.is_passing());
        assert!(!LockCheckResult::Fail.is_passing());
    }

    #[test]
    fn test_display_symbol() {
        assert_eq!(LockCheckResult::Pass.display_symbol(), "✓");
        assert_eq!(LockCheckResult::Fail.display_symbol(), "✗");
        assert_eq!(LockCheckResult::Warning.display_symbol(), "⚠");
        assert_eq!(LockCheckResult::Skip.display_symbol(), "○");
    }
}

// ============================================================================
// LockCheckCategory Tests
// ============================================================================
#[cfg(test)]
mod category_tests {
#[allow(unused_imports)]
    use super::*;

    #[test]
    fn test_display_name() {
        assert_eq!(LockCheckCategory::Workspace.display_name(), "Workspace Architecture");
        assert_eq!(LockCheckCategory::LodCache.display_name(), "LOD & Cache Keys");
    }
}

// ============================================================================
// LockCheckReport Tests
// ============================================================================
#[cfg(test)]
mod report_tests {
#[allow(unused_imports)]
    use super::*;

    #[test]
    fn test_new_creates_report() {
        let report = LockCheckReport::new("v14".to_string(), 1000);
        assert_eq!(report.version, "v14");
        assert_eq!(report.timestamp_ms, 1000);
    }

    #[test]
    fn test_add_check() {
        let mut report = create_test_report();
        report.add_check(create_test_item());
        assert_eq!(report.checks.len(), 1);
    }

    #[test]
    fn test_calculate_summary() {
        let mut report = create_test_report();
        report.add_check(LockCheckItem {
            id: "1".to_string(),
            category: LockCheckCategory::Workspace,
            description: "x".to_string(),
            result: LockCheckResult::Pass,
            message: "x".to_string(),
            contract_ref: None,
        });
        report.calculate_summary();
        assert_eq!(report.summary.total_checks, 1);
        assert_eq!(report.summary.passed, 1);
    }

    #[test]
    fn test_get_checks_by_category() {
        let mut report = create_test_report();
        report.add_check(LockCheckItem {
            id: "1".to_string(),
            category: LockCheckCategory::Workspace,
            description: "x".to_string(),
            result: LockCheckResult::Pass,
            message: "x".to_string(),
            contract_ref: None,
        });
        let checks = report.get_checks_by_category(LockCheckCategory::Workspace);
        assert_eq!(checks.len(), 1);
    }

    #[test]
    fn test_is_critical_pass() {
        let mut report = create_test_report();
        report.add_check(LockCheckItem {
            id: "1".to_string(),
            category: LockCheckCategory::Workspace,
            description: "x".to_string(),
            result: LockCheckResult::Pass,
            message: "x".to_string(),
            contract_ref: None,
        });
        report.calculate_summary();
        assert!(report.is_critical_pass());
    }

    #[test]
    fn test_to_markdown() {
        let report = create_test_report();
        let md = report.to_markdown();
        assert!(md.contains("# V14 Lock Check Report"));
    }
}

// ============================================================================
// PerfSmokeReport Tests
// ============================================================================
#[cfg(test)]
mod perf_report_tests {
#[allow(unused_imports)]
    use super::*;

    #[test]
    fn test_new_creates_perf_report() {
        let report = PerfSmokeReport::new("v14".to_string(), 1000);
        assert_eq!(report.version, "v14");
    }

    #[test]
    fn test_add_test() {
        let mut report = PerfSmokeReport::new("v14".to_string(), 1000);
        report.add_test(PerfSmokeTest {
            test_name: "Test".to_string(),
            metric: "Metric".to_string(),
            measured_value: 100.0,
            threshold: 200.0,
            unit: "ms".to_string(),
            passed: true,
            message: "OK".to_string(),
        });
        assert_eq!(report.tests.len(), 1);
    }

    #[test]
    fn test_calculate_summary() {
        let mut report = PerfSmokeReport::new("v14".to_string(), 1000);
        report.add_test(PerfSmokeTest {
            test_name: "x".to_string(),
            metric: "x".to_string(),
            measured_value: 100.0,
            threshold: 200.0,
            unit: "x".to_string(),
            passed: true,
            message: "x".to_string(),
        });
        report.calculate_summary();
        assert_eq!(report.summary.total_tests, 1);
    }
}

// ============================================================================
// LockCheckExecutor Tests
// ============================================================================
#[cfg(test)]
mod executor_tests {
#[allow(unused_imports)]
    use super::*;

    #[test]
    fn test_new_creates_executor() {
        let executor = create_test_executor();
        assert_eq!(executor.version, "v14");
    }

    #[test]
    fn test_run_lockcheck() {
        let executor = create_test_executor();
        let report = executor.run_lockcheck(1000);
        assert!(!report.checks.is_empty());
    }

    #[test]
    fn test_run_perf_smoke() {
        let executor = create_test_executor();
        let report = executor.run_perf_smoke(1000);
        assert!(!report.tests.is_empty());
    }
}

// ============================================================================
// Audit U02 (#776): golden reports, summary arithmetic, every-variant tables
// ============================================================================

/// `LockCheckExecutor::new("v14").run_lockcheck(42).to_markdown()`, pinned before the
/// table-driven rewrite of the `check_*` functions: every id, category, text and contract.
const GOLDEN_LOCKCHECK_MD: &str = r#"# V14 Lock Check Report

Version: v14
Timestamp: 42

## Summary

- **Total Checks**: 17
- **Passed**: 17 ✓
- **Failed**: 0 ✗
- **Warnings**: 0 ⚠
- **Skipped**: 0 ○
- **Pass Rate**: 100.0%

**Status**: ✓ All critical checks passed

## Checks by Category

### Workspace Architecture

- ✓ **WS-1**: Component tree follows v9 architecture - SelectionState, Command/Event bus, Worker runtime verified
  - Contract: MONSTER_PACK_V9_ARCHITECTURE
- ✓ **WS-2**: No direct panel-to-panel calls - All communication through Command/Event bus
  - Contract: MONSTER_PACK_V9_ARCHITECTURE

### LOD & Cache Keys

- ✓ **LC-1**: Cache keys follow LOD_PERF_CACHE_SPEC - QP, MV, Partition, Diff cache keys validated
  - Contract: LOD_PERF_CACHE_SPEC
- ✓ **LC-2**: Frame change invalidates frame-bound overlays - Cache invalidation triggers verified
  - Contract: CACHE_INVALIDATION_TABLE

### Player Overlays

- ✓ **PO-1**: QP heatmap follows implementation spec - Half-res, 4-stop ramp, hover/freeze verified
  - Contract: T3-1: QP_HEATMAP_IMPLEMENTATION_SPEC
- ✓ **PO-2**: MV overlay follows implementation spec - Viewport culling, LOD, arrow rendering verified
  - Contract: T3-2: MV_OVERLAY_IMPLEMENTATION_SPEC
- ✓ **PO-3**: Partition grid follows implementation spec - Hierarchical rendering, zoom tiers verified
  - Contract: T3-3: PARTITION_GRID_IMPLEMENTATION_SPEC
- ✓ **PO-4**: Diff heatmap follows implementation spec - A/B diff modes, alignment policy verified
  - Contract: T3-4: DIFF_HEATMAP_IMPLEMENTATION_SPEC

### MCP Resources

- ✓ **MCP-1**: MCP resources follow JSON schema - All MCP resources serialize correctly
  - Contract: T7-2: MCP_INTEGRATION_SPEC
- ✓ **MCP-2**: Read-only data surface enforced - No mutation through MCP interface
  - Contract: T7-2: MCP_INTEGRATION_SPEC

### Degradation Rules

- ✓ **DEG-1**: Degradation modes defined - Available/Degraded/Unavailable modes verified
  - Contract: T8-2: EDGE_CASES_AND_DEGRADE_BEHAVIOR
- ✓ **DEG-2**: Clear messaging when degraded - Disable reasons and diagnostics verified
  - Contract: T8-2: EDGE_CASES_AND_DEGRADE_BEHAVIOR

### Cache Caps

- ✓ **CC-1**: Decode cache cap enforced (64 frames) - Default cap: 64MB
  - Contract: CACHE_LEVELS_SPEC
- ✓ **CC-2**: Texture cache cap enforced (256MB per stream) - Default cap: 256MB
  - Contract: CACHE_LEVELS_SPEC
- ✓ **CC-3**: QP heatmap cache cap enforced (128MB per stream) - Default cap: 128MB
  - Contract: CACHE_LEVELS_SPEC
- ✓ **CC-4**: Diff heatmap cache cap enforced (128MB for AB) - Default cap: 128MB
  - Contract: CACHE_LEVELS_SPEC
- ✓ **CC-5**: Aggressive eviction at 80% usage - Eviction policy verified
  - Contract: CACHE_LEVELS_SPEC

"#;

/// `LockCheckExecutor::new("v14").run_perf_smoke(43).to_markdown()`, pinned the same way.
const GOLDEN_PERF_SMOKE_MD: &str = r#"# V14 Performance Smoke Report

Version: v14
Timestamp: 43

## Summary

- **Total Tests**: 6
- **Passed**: 6 ✓
- **Failed**: 0 ✗
- **Pass Rate**: 100.0%

**Status**: ✓ All performance tests passed

## Test Results

| Test | Metric | Measured | Threshold | Unit | Status |
|------|--------|----------|-----------|------|--------|
| Open File Total | OpenFileTotal | 250.00 | 500.00 | ms | ✓ Pass |
| Index Build | IndexBuild | 800.00 | 1000.00 | ms | ✓ Pass |
| Decode Frame | Decode | 35.00 | 50.00 | ms | ✓ Pass |
| QP Overlay Render | OverlayQp | 8.50 | 10.00 | ms | ✓ Pass |
| MV Overlay Render | OverlayMv | 12.00 | 15.00 | ms | ✓ Pass |
| Cache Hit Rate | CacheHitRate | 85.00 | 70.00 | % | ✓ Pass |

## Details

### ✓ Open File Total - OpenFileTotal

- **Measured**: 250.00 ms
- **Threshold**: 500.00 ms
- **Message**: File open within threshold

### ✓ Index Build - IndexBuild

- **Measured**: 800.00 ms
- **Threshold**: 1000.00 ms
- **Message**: Index build within threshold

### ✓ Decode Frame - Decode

- **Measured**: 35.00 ms
- **Threshold**: 50.00 ms
- **Message**: Frame decode within threshold

### ✓ QP Overlay Render - OverlayQp

- **Measured**: 8.50 ms
- **Threshold**: 10.00 ms
- **Message**: QP overlay render within threshold

### ✓ MV Overlay Render - OverlayMv

- **Measured**: 12.00 ms
- **Threshold**: 15.00 ms
- **Message**: MV overlay render within threshold

### ✓ Cache Hit Rate - CacheHitRate

- **Measured**: 85.00 %
- **Threshold**: 70.00 %
- **Message**: Cache performance acceptable

"#;

fn audit_item(id: &str, category: LockCheckCategory, result: LockCheckResult) -> LockCheckItem {
    LockCheckItem {
        id: id.to_string(),
        category,
        description: format!("{id} description"),
        result,
        message: format!("{id} message"),
        contract_ref: None,
    }
}

fn audit_perf_test(name: &str, passed: bool) -> PerfSmokeTest {
    PerfSmokeTest {
        test_name: name.to_string(),
        metric: format!("{name}Metric"),
        measured_value: 1.234,
        threshold: 5.678,
        unit: "ms".to_string(),
        passed,
        message: format!("{name} message"),
    }
}

const ALL_RESULTS: [LockCheckResult; 4] = [
    LockCheckResult::Pass,
    LockCheckResult::Fail,
    LockCheckResult::Warning,
    LockCheckResult::Skip,
];

const ALL_CATEGORIES: [LockCheckCategory; 6] = [
    LockCheckCategory::Workspace,
    LockCheckCategory::LodCache,
    LockCheckCategory::PlayerOverlays,
    LockCheckCategory::McpResources,
    LockCheckCategory::Degradation,
    LockCheckCategory::CacheCaps,
];

#[cfg(test)]
mod audit_lockcheck_tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn run_lockcheck_matches_the_golden_report() {
        let report = LockCheckExecutor::new("v14".into()).run_lockcheck(42);
        assert_eq!(report.to_markdown(), GOLDEN_LOCKCHECK_MD);
        let ids: Vec<&str> = report.checks.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "WS-1", "WS-2", "LC-1", "LC-2", "PO-1", "PO-2", "PO-3", "PO-4", "MCP-1",
                "MCP-2", "DEG-1", "DEG-2", "CC-1", "CC-2", "CC-3", "CC-4", "CC-5"
            ]
        );
        assert_eq!((report.version.as_str(), report.timestamp_ms), ("v14", 42));
    }

    #[test]
    fn run_perf_smoke_matches_the_golden_report() {
        let report = LockCheckExecutor::new("v14".into()).run_perf_smoke(43);
        assert_eq!(report.to_markdown(), GOLDEN_PERF_SMOKE_MD);
        assert_eq!((report.version.as_str(), report.timestamp_ms), ("v14", 43));
    }

    #[test]
    fn result_symbols_and_passing_cover_every_variant() {
        let table: Vec<(&str, bool)> =
            ALL_RESULTS.iter().map(|r| (r.display_symbol(), r.is_passing())).collect();
        assert_eq!(table, [("✓", true), ("✗", false), ("⚠", true), ("○", true)]);
    }

    #[test]
    fn category_names_cover_every_variant() {
        let names: Vec<&str> = ALL_CATEGORIES.iter().map(LockCheckCategory::display_name).collect();
        assert_eq!(
            names,
            [
                "Workspace Architecture",
                "LOD & Cache Keys",
                "Player Overlays",
                "MCP Resources",
                "Degradation Rules",
                "Cache Caps"
            ]
        );
    }

    #[test]
    fn an_empty_report_summarises_to_a_full_pass_rate() {
        let mut report = LockCheckReport::new("v".into(), 0);
        report.calculate_summary();
        assert_eq!(report.summary.total_checks, 0);
        assert_eq!(report.summary.pass_rate, 1.0);
        assert!(report.is_critical_pass());
        let md = report.to_markdown();
        assert!(md.contains("- **Pass Rate**: 100.0%\n"));
        assert!(md.ends_with("## Checks by Category\n\n"), "no empty category sections:\n{md}");

        let mut perf = PerfSmokeReport::new("v".into(), 0);
        perf.calculate_summary();
        assert_eq!((perf.summary.total_tests, perf.summary.pass_rate), (0, 1.0));
        assert!(perf.all_passed());
    }

    #[test]
    fn a_failed_check_without_contract_renders_as_a_critical_failure() {
        let mut report = LockCheckReport::new("v".into(), 7);
        report.add_check(audit_item("X-1", LockCheckCategory::CacheCaps, LockCheckResult::Fail));
        report.add_check(audit_item("X-2", LockCheckCategory::CacheCaps, LockCheckResult::Warning));
        report.calculate_summary();
        assert!(!report.is_critical_pass());
        assert_eq!(report.summary.pass_rate, 0.5);
        let md = report.to_markdown();
        assert!(md.contains("**Status**: ✗ Critical failures detected\n"));
        assert!(md.contains("### Cache Caps\n\n- ✗ **X-1**: X-1 description - X-1 message\n- ⚠ **X-2**"));
        assert!(!md.contains("Contract:"), "no contract line without a contract_ref");
        assert!(!md.contains("### Workspace"), "categories without checks are skipped");
    }

    #[test]
    fn a_failed_perf_test_renders_as_a_regression() {
        let mut report = PerfSmokeReport::new("v".into(), 7);
        report.add_test(audit_perf_test("Slow", false));
        report.add_test(audit_perf_test("Fast", true));
        report.calculate_summary();
        assert!(!report.all_passed());
        assert_eq!((report.summary.passed, report.summary.failed), (1, 1));
        assert_eq!(report.summary.pass_rate, 0.5);
        let md = report.to_markdown();
        assert!(md.contains("**Status**: ✗ Performance regressions detected\n"));
        assert!(md.contains("| Slow | SlowMetric | 1.23 | 5.68 | ms | ✗ Fail |\n"));
        assert!(md.contains("### ✗ Slow - SlowMetric\n"));
        assert!(md.contains("### ✓ Fast - FastMetric\n"));
    }

    fn result() -> impl Strategy<Value = LockCheckResult> {
        prop::sample::select(ALL_RESULTS.to_vec())
    }

    fn category() -> impl Strategy<Value = LockCheckCategory> {
        prop::sample::select(ALL_CATEGORIES.to_vec())
    }

    proptest! {
        #[test]
        fn lockcheck_summary_partitions_the_checks(
            items in prop::collection::vec((category(), result()), 0..40),
        ) {
            let mut report = LockCheckReport::new("v".into(), 0);
            for (i, (c, r)) in items.iter().enumerate() {
                report.add_check(audit_item(&format!("I-{i}"), *c, r.clone()));
            }
            report.calculate_summary();
            let s = &report.summary;
            let count = |want: LockCheckResult| items.iter().filter(|(_, r)| *r == want).count();
            prop_assert_eq!(s.total_checks, items.len());
            prop_assert_eq!(s.passed, count(LockCheckResult::Pass));
            prop_assert_eq!(s.failed, count(LockCheckResult::Fail));
            prop_assert_eq!(s.warnings, count(LockCheckResult::Warning));
            prop_assert_eq!(s.skipped, count(LockCheckResult::Skip));
            prop_assert_eq!(s.passed + s.failed + s.warnings + s.skipped, s.total_checks);
            let passing = items.iter().filter(|(_, r)| r.is_passing()).count();
            let expected = if items.is_empty() { 1.0 } else { passing as f64 / items.len() as f64 };
            prop_assert_eq!(s.pass_rate, expected);
            prop_assert_eq!(report.is_critical_pass(), s.failed == 0);
            let by_category: usize = ALL_CATEGORIES
                .iter()
                .map(|c| report.get_checks_by_category(*c).len())
                .sum();
            prop_assert_eq!(by_category, items.len());
        }

        #[test]
        fn perf_summary_partitions_the_tests(passed in prop::collection::vec(any::<bool>(), 0..40)) {
            let mut report = PerfSmokeReport::new("v".into(), 0);
            for (i, p) in passed.iter().enumerate() {
                report.add_test(audit_perf_test(&format!("T{i}"), *p));
            }
            report.calculate_summary();
            let ok = passed.iter().filter(|p| **p).count();
            prop_assert_eq!(report.summary.total_tests, passed.len());
            prop_assert_eq!((report.summary.passed, report.summary.failed), (ok, passed.len() - ok));
            let expected = if passed.is_empty() { 1.0 } else { ok as f64 / passed.len() as f64 };
            prop_assert_eq!(report.summary.pass_rate, expected);
            prop_assert_eq!(report.all_passed(), ok == passed.len());
        }
    }
}
