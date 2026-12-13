//! Strategy registry for automatic platform detection and strategy selection

use std::sync::OnceLock;

/// Strategy type identifiers for explicit selection
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrategyType {
    /// Scalar baseline (always available)
    Scalar,
    /// AVX2 SIMD on x86_64
    Avx2,
    /// NEON SIMD on ARM/Apple Silicon
    Neon,
    /// Metal GPU on macOS (future)
    Metal,
    /// Auto-detect best available
    Auto,
}

impl StrategyType {
    /// Get the name of this strategy type
    pub fn name(&self) -> &'static str {
        match self {
            StrategyType::Scalar => "Scalar",
            StrategyType::Avx2 => "AVX2",
            StrategyType::Neon => "NEON",
            StrategyType::Metal => "Metal",
            StrategyType::Auto => "Auto",
        }
    }

    /// Check if this strategy type is available on the current platform
    pub fn is_available(&self) -> bool {
        match self {
            StrategyType::Scalar => true,
            #[cfg(target_arch = "x86_64")]
            StrategyType::Avx2 => is_x86_feature_detected!("avx2"),
            #[cfg(target_arch = "aarch64")]
            StrategyType::Neon => std::arch::is_aarch64_feature_detected!("neon"),
            #[cfg(target_os = "macos")]
            StrategyType::Metal => false, // Not implemented yet
            #[cfg(not(target_os = "macos"))]
            StrategyType::Metal => false, // Not available on this platform
            StrategyType::Auto => true,
            #[cfg(not(target_arch = "x86_64"))]
            StrategyType::Avx2 => false,
            #[cfg(not(target_arch = "aarch64"))]
            StrategyType::Neon => false,
        }
    }
}

impl std::fmt::Display for StrategyType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name())
    }
}

/// Global strategy registry with automatic platform detection
pub struct StrategyRegistry {
    current_strategy: OnceLock<StrategyType>,
}

impl StrategyRegistry {
    /// Create a new strategy registry
    pub const fn new() -> Self {
        Self {
            current_strategy: OnceLock::new(),
        }
    }

    /// Get or initialize the current strategy type
    pub fn get_type(&self) -> StrategyType {
        *self
            .current_strategy
            .get_or_init(Self::detect_best_strategy_type)
    }

    /// Get the current strategy type
    pub fn current_type(&self) -> StrategyType {
        self.get_type()
    }

    /// Force a specific strategy (useful for testing or benchmarking)
    ///
    /// Returns an error if the requested strategy is not available.
    pub fn set_strategy(&self, strategy_type: StrategyType) -> Result<(), String> {
        match strategy_type {
            StrategyType::Auto => {
                // Re-detect best strategy - we need to clear and reinitialize
                // Since OnceLock doesn't support take(), we just set the detected type
                let detected = Self::detect_best_strategy_type();
                let _ = self.current_strategy.set(detected);
                abseil::LOG!(INFO, "Strategy set to Auto (selected: {})", detected.name());
            }
            StrategyType::Scalar => {
                self.current_strategy.set(StrategyType::Scalar).ok();
                abseil::LOG!(INFO, "Strategy manually set to Scalar");
            }
            StrategyType::Avx2 => {
                if !StrategyType::Avx2.is_available() {
                    return Err("AVX2 not available on this CPU".to_string());
                }
                self.current_strategy.set(StrategyType::Avx2).ok();
                abseil::LOG!(INFO, "Strategy manually set to AVX2");
            }
            StrategyType::Neon => {
                if !StrategyType::Neon.is_available() {
                    return Err("NEON not available on this CPU".to_string());
                }
                self.current_strategy.set(StrategyType::Neon).ok();
                abseil::LOG!(INFO, "Strategy manually set to NEON");
            }
            StrategyType::Metal => {
                if !StrategyType::Metal.is_available() {
                    return Err("Metal not available or not implemented yet".to_string());
                }
                self.current_strategy.set(StrategyType::Metal).ok();
                abseil::LOG!(INFO, "Strategy manually set to Metal");
            }
        }
        Ok(())
    }

    /// Detect and return the best available strategy type for this platform
    fn detect_best_strategy_type() -> StrategyType {
        // Priority order for auto-detection:
        // 1. Metal (macOS GPU) - when implemented
        // 2. AVX2 (x86_64 CPU) - scalar code for now (strategy/avx2.rs)
        // 3. NEON (ARM CPU) - ~3.5x speedup
        // 4. Scalar (fallback)

        #[cfg(target_os = "macos")]
        {
            if StrategyType::Metal.is_available() {
                abseil::LOG!(INFO, "Auto-detected strategy: Metal (GPU acceleration)");
                return StrategyType::Metal;
            }
        }

        #[cfg(target_arch = "x86_64")]
        {
            if StrategyType::Avx2.is_available() {
                abseil::LOG!(INFO, "Auto-detected strategy: AVX2 (x86_64 SIMD)");
                return StrategyType::Avx2;
            }
        }

        #[cfg(target_arch = "aarch64")]
        {
            if StrategyType::Neon.is_available() {
                abseil::LOG!(INFO, "Auto-detected strategy: NEON (ARM SIMD)");
                return StrategyType::Neon;
            }
        }

        abseil::LOG!(INFO, "Auto-detected strategy: Scalar (baseline)");
        StrategyType::Scalar
    }

    /// Get information about all available strategies
    pub fn available_strategies(&self) -> Vec<(StrategyType, bool, String)> {
        let mut strategies = Vec::new();

        // Scalar is always available
        strategies.push((StrategyType::Scalar, true, "Baseline (1.0x)".to_string()));

        // AVX2
        #[cfg(target_arch = "x86_64")]
        {
            let available = StrategyType::Avx2.is_available();
            strategies.push((
                StrategyType::Avx2,
                available,
                format!(
                    "scalar code for now{}",
                    if available { "" } else { " (not available)" }
                ),
            ));
        }

        // NEON
        #[cfg(target_arch = "aarch64")]
        {
            let available = StrategyType::Neon.is_available();
            strategies.push((
                StrategyType::Neon,
                available,
                format!(
                    "~3.5x speedup{}",
                    if available { "" } else { " (not available)" }
                ),
            ));
        }

        // Metal
        #[cfg(target_os = "macos")]
        {
            let available = StrategyType::Metal.is_available();
            strategies.push((
                StrategyType::Metal,
                available,
                format!(
                    "~9.0x speedup (GPU){}",
                    if available { "" } else { " (not implemented)" }
                ),
            ));
        }

        strategies
    }
}

impl Default for StrategyRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// Global strategy registry instance
static GLOBAL_REGISTRY: StrategyRegistry = StrategyRegistry::new();

/// Get the best available strategy type for the current platform
pub fn best_strategy_type() -> StrategyType {
    GLOBAL_REGISTRY.get_type()
}

/// Get the current strategy type
pub fn current_strategy_type() -> StrategyType {
    GLOBAL_REGISTRY.current_type()
}

/// Set a specific strategy (for testing/benchmarking)
pub fn set_strategy(strategy_type: StrategyType) -> Result<(), String> {
    GLOBAL_REGISTRY.set_strategy(strategy_type)
}

/// Get information about available strategies
pub fn available_strategies() -> Vec<(StrategyType, bool, String)> {
    GLOBAL_REGISTRY.available_strategies()
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_registry_creation() {
        let registry = StrategyRegistry::new();
        let strategy_type = registry.get_type();
        // Should return a valid strategy type
        match strategy_type {
            StrategyType::Scalar
            | StrategyType::Avx2
            | StrategyType::Neon
            | StrategyType::Metal => {
                // Valid
            }
            StrategyType::Auto => {
                panic!("Auto should not be returned by get_type");
            }
        }
    }

    #[test]
    fn test_best_strategy_type() {
        let strategy_type = best_strategy_type();
        // Should return a valid strategy type
        match strategy_type {
            StrategyType::Scalar
            | StrategyType::Avx2
            | StrategyType::Neon
            | StrategyType::Metal => {
                // Valid
            }
            StrategyType::Auto => {
                panic!("Auto should not be returned by best_strategy_type");
            }
        }
    }

    #[test]
    fn test_current_strategy_type() {
        let strategy_type = current_strategy_type();
        // Should return a valid strategy type
        match strategy_type {
            StrategyType::Scalar
            | StrategyType::Avx2
            | StrategyType::Neon
            | StrategyType::Metal => {
                // Valid
            }
            StrategyType::Auto => {
                panic!("Auto should not be returned by current_strategy_type");
            }
        }
    }

    #[test]
    fn test_set_strategy_scalar() {
        // The global registry has chosen by now (or chooses here); a later Scalar is accepted
        // but changes nothing (#1057), and Auto does not re-detect either.
        let before = current_strategy_type();
        assert_ne!(before, StrategyType::Auto);
        assert_eq!(set_strategy(StrategyType::Scalar), Ok(()));
        assert_eq!(current_strategy_type(), before);
        assert_eq!(set_strategy(StrategyType::Auto), Ok(()));
        assert_eq!(current_strategy_type(), before);
    }

    #[test]
    fn test_available_strategies() {
        let strategies = available_strategies();
        // Should always have at least Scalar
        assert!(!strategies.is_empty());
        assert!(strategies
            .iter()
            .any(|(t, _, _)| *t == StrategyType::Scalar));
    }

    #[test]
    fn test_strategy_type_display() {
        assert_eq!(StrategyType::Scalar.to_string(), "Scalar");
        assert_eq!(StrategyType::Avx2.to_string(), "AVX2");
        assert_eq!(StrategyType::Neon.to_string(), "NEON");
        assert_eq!(StrategyType::Metal.to_string(), "Metal");
        assert_eq!(StrategyType::Auto.to_string(), "Auto");
    }

    #[test]
    fn test_registry_default() {
        let registry = StrategyRegistry::default();
        let _ = registry.get_type(); // Should not panic
    }

    #[test]
    fn test_set_unavailable_strategy() {
        // Try to set a strategy that's not available on this platform
        let result = set_strategy(StrategyType::Metal); // Not implemented yet
        assert!(result.is_err());

        // Reset to auto
        let _ = set_strategy(StrategyType::Auto);
    }

    #[test]
    fn test_strategy_type_is_available() {
        // Scalar should always be available
        assert!(StrategyType::Scalar.is_available());
    }
    #[test]
    fn a_fresh_registry_takes_the_first_strategy_it_is_given() {
        let registry = StrategyRegistry::new();
        assert_eq!(registry.set_strategy(StrategyType::Scalar), Ok(()));
        assert_eq!(registry.get_type(), StrategyType::Scalar);
        assert_eq!(registry.current_type(), StrategyType::Scalar);
    }

    /// Once a strategy is chosen a later `set_strategy` still answers `Ok` but changes nothing
    /// (`OnceLock` cannot be set twice): the "force a strategy" contract only holds before the
    /// first conversion (#1057). This pins today's behaviour.
    #[test]
    fn a_second_choice_is_accepted_but_ignored_today() {
        let registry = StrategyRegistry::new();
        let best = registry.get_type();
        assert_eq!(registry.set_strategy(StrategyType::Scalar), Ok(()));
        assert_eq!(registry.get_type(), best);
        assert_eq!(registry.set_strategy(StrategyType::Auto), Ok(()));
        assert_eq!(registry.get_type(), best);
    }

    #[test]
    fn auto_on_a_fresh_registry_is_the_detected_best() {
        let registry = StrategyRegistry::new();
        assert_eq!(registry.set_strategy(StrategyType::Auto), Ok(()));
        assert_eq!(
            registry.get_type(),
            StrategyRegistry::detect_best_strategy_type()
        );
        assert_ne!(registry.get_type(), StrategyType::Auto);
    }

    #[test]
    fn strategies_this_platform_lacks_are_refused_and_leave_the_registry_unset() {
        let refused: &[(StrategyType, &str)] = &[
            (
                StrategyType::Metal,
                "Metal not available or not implemented yet",
            ),
            #[cfg(not(target_arch = "x86_64"))]
            (StrategyType::Avx2, "AVX2 not available on this CPU"),
            #[cfg(not(target_arch = "aarch64"))]
            (StrategyType::Neon, "NEON not available on this CPU"),
        ];
        for &(t, message) in refused {
            let registry = StrategyRegistry::new();
            assert!(!t.is_available(), "{t}");
            assert_eq!(registry.set_strategy(t), Err(message.to_string()), "{t}");
            // nothing was stored: the next choice still takes
            assert_eq!(registry.set_strategy(StrategyType::Scalar), Ok(()));
            assert_eq!(registry.get_type(), StrategyType::Scalar, "{t}");
        }
    }

    #[cfg(target_arch = "aarch64")]
    #[test]
    fn on_aarch64_neon_is_available_chosen_by_default_and_settable() {
        assert!(StrategyType::Neon.is_available());
        assert!(!StrategyType::Avx2.is_available());
        assert!(!StrategyType::Metal.is_available());
        assert!(StrategyType::Auto.is_available());
        assert_eq!(
            StrategyRegistry::detect_best_strategy_type(),
            StrategyType::Neon
        );
        let registry = StrategyRegistry::new();
        assert_eq!(registry.set_strategy(StrategyType::Neon), Ok(()));
        assert_eq!(registry.get_type(), StrategyType::Neon);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn on_x86_64_avx2_is_chosen_when_the_cpu_has_it() {
        assert!(!StrategyType::Neon.is_available());
        let want = if StrategyType::Avx2.is_available() {
            StrategyType::Avx2
        } else {
            StrategyType::Scalar
        };
        assert_eq!(StrategyRegistry::detect_best_strategy_type(), want);
        let registry = StrategyRegistry::new();
        let set = registry.set_strategy(StrategyType::Avx2);
        assert_eq!(set.is_ok(), StrategyType::Avx2.is_available());
    }

    #[test]
    fn the_strategy_list_names_every_strategy_built_for_this_platform() {
        let list = StrategyRegistry::new().available_strategies();
        assert_eq!(
            list[0],
            (StrategyType::Scalar, true, "Baseline (1.0x)".to_string())
        );
        #[cfg(target_arch = "aarch64")]
        assert!(list.contains(&(StrategyType::Neon, true, "~3.5x speedup".to_string())));
        #[cfg(target_arch = "x86_64")]
        assert!(list
            .iter()
            .any(|(t, available, text)| *t == StrategyType::Avx2
                && *available == StrategyType::Avx2.is_available()
                && text.starts_with("scalar code for now")));
        #[cfg(target_os = "macos")]
        assert!(list.contains(&(
            StrategyType::Metal,
            false,
            "~9.0x speedup (GPU) (not implemented)".to_string()
        )));
        // each type at most once, and never Auto
        for t in [
            StrategyType::Scalar,
            StrategyType::Avx2,
            StrategyType::Neon,
            StrategyType::Metal,
            StrategyType::Auto,
        ] {
            let n = list.iter().filter(|(x, _, _)| *x == t).count();
            assert!(n <= 1 && (t != StrategyType::Auto || n == 0), "{t}: {n}");
        }
    }
}
