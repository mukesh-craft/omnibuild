use crate::target;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    pub project: ProjectConfig,
    pub build: BuildConfig,
    pub targets: Vec<String>,
    pub toolchains: ToolchainConfig,
    pub workers: WorkerConfig,
    pub verification: VerificationConfig,
    pub cache: CacheConfig,
    pub artifacts: ArtifactConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectConfig {
    pub name: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BuildConfig {
    pub system: String,
    pub mode: String,
    pub timeout_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ToolchainConfig {
    pub strategy: String,
    pub pin_versions: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkerConfig {
    pub strategy: String,
    pub allow_remote: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VerificationConfig {
    pub inspect_binary: bool,
    pub check_dependencies: bool,
    pub run_tests: bool,
    /// Smoke-run the produced artifact when a runtime is available.
    /// Set to `false` (or pass `--no-run`) to inspect without executing,
    /// e.g. for GUI apps in headless CI. `run_tests` is the legacy gate;
    /// both must be true for a run to happen.
    pub run_artifact: bool,
    /// Run the project's own test suite (cargo test, go test, ctest, ...)
    /// after a successful build+inspect; passing tests upgrade the
    /// verification level to `tested`. Also via --project-tests.
    pub run_project_tests: bool,
    pub require_target_execution: bool,
}

impl VerificationConfig {
    /// Whether a smoke-run of the artifact should be attempted at all.
    pub fn should_run_artifact(&self) -> bool {
        self.run_tests && self.run_artifact
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CacheConfig {
    pub enabled: bool,
    pub directory: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ArtifactConfig {
    pub directory: String,
    pub generate_manifest: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            project: ProjectConfig::default(),
            build: BuildConfig::default(),
            targets: Vec::new(),
            toolchains: ToolchainConfig::default(),
            workers: WorkerConfig::default(),
            verification: VerificationConfig::default(),
            cache: CacheConfig::default(),
            artifacts: ArtifactConfig::default(),
        }
    }
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            name: "auto".to_string(),
            source: ".".to_string(),
        }
    }
}

impl Default for BuildConfig {
    fn default() -> Self {
        Self {
            system: "auto".to_string(),
            mode: "release".to_string(),
            timeout_secs: 1800,
        }
    }
}

impl Default for ToolchainConfig {
    fn default() -> Self {
        Self {
            strategy: "auto".to_string(),
            pin_versions: true,
        }
    }
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self {
            strategy: "auto".to_string(),
            allow_remote: true,
        }
    }
}

impl Default for VerificationConfig {
    fn default() -> Self {
        Self {
            inspect_binary: true,
            check_dependencies: true,
            run_tests: true,
            run_artifact: true,
            run_project_tests: false,
            require_target_execution: false,
        }
    }
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            directory: ".omnibuild-cache".to_string(),
        }
    }
}

impl Default for ArtifactConfig {
    fn default() -> Self {
        Self {
            directory: "dist/".to_string(),
            generate_manifest: true,
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)
            .with_context(|| format!("failed to read configuration {}", path.display()))?;
        let config: Config = serde_yaml_ng::from_str(&text)
            .with_context(|| format!("failed to parse {}", path.display()))?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        if self.version != 1 {
            bail!(
                "unsupported configuration version {}; this build understands version 1",
                self.version
            );
        }
        for id in &self.targets {
            if target::by_id(id).is_none() {
                bail!("unknown target `{id}`; run `omnibuild targets` for the list");
            }
        }
        if self.cache.enabled && self.cache.directory.trim().is_empty() {
            bail!("cache.directory must not be empty when caching is enabled");
        }
        if self.artifacts.directory.trim().is_empty() {
            bail!("artifacts.directory must not be empty");
        }
        if self.verification.require_target_execution && !self.verification.should_run_artifact() {
            bail!(
                "verification.require_target_execution is true but artifact execution is disabled; set run_tests/run_artifact to true (and do not pass --no-run) or set require_target_execution to false"
            );
        }
        Ok(())
    }

    pub fn sample(name: &str) -> String {
        format!(
            "version: 1\n\nproject:\n  name: {name}\n  source: .\n\nbuild:\n  system: auto\n  mode: release\n  timeout_secs: 1800\n\ntargets: []\n\ntoolchains:\n  strategy: auto\n  pin_versions: true\n\nworkers:\n  strategy: auto\n  allow_remote: true\n\nverification:\n  inspect_binary: true\n  check_dependencies: true\n  run_tests: true\n  run_artifact: true\n  run_project_tests: false\n  require_target_execution: false\n\ncache:\n  enabled: true\n\nartifacts:\n  directory: dist/\n  generate_manifest: true\n"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        Config::default().validate().expect("default config");
    }

    #[test]
    fn sample_round_trips() {
        let text = Config::sample("demo");
        let config: Config = serde_yaml_ng::from_str(&text).expect("sample parses");
        config.validate().expect("sample validates");
        assert_eq!(config.project.name, "demo");
        assert_eq!(config.version, 1);
    }

    #[test]
    fn unknown_target_is_rejected() {
        let mut config = Config::default();
        config.targets.push("mips-unknown".to_string());
        assert!(config.validate().is_err());
    }

    #[test]
    fn run_artifact_defaults_to_enabled_and_can_be_disabled() {
        let config = Config::default();
        assert!(config.verification.run_artifact);
        assert!(config.verification.should_run_artifact());

        let text = "version: 1\nverification:\n  run_tests: true\n  run_artifact: false\n";
        let parsed: Config = serde_yaml_ng::from_str(text).expect("yaml parses");
        assert!(!parsed.verification.run_artifact);
        assert!(!parsed.verification.should_run_artifact());
        parsed.validate().expect("run_artifact opt-out is valid");

        let sample: Config =
            serde_yaml_ng::from_str(&Config::sample("demo")).expect("sample parses");
        assert!(sample.verification.run_artifact);
    }

    #[test]
    fn unknown_fields_are_rejected() {
        // Battle-test finding: a typo like `run_artefact:` used to be
        // silently ignored, so the opt-out never applied.
        let typo = "version: 1\nverification:\n  run_artefact: false\n";
        assert!(serde_yaml_ng::from_str::<Config>(typo).is_err());
        let bogus = "version: 1\nbogus_key: hello\n";
        assert!(serde_yaml_ng::from_str::<Config>(bogus).is_err());
        // The generated sample must still parse under the strict schema.
        let sample: Config =
            serde_yaml_ng::from_str(&Config::sample("demo")).expect("sample parses");
        sample.validate().expect("sample validates");
    }

    #[test]
    fn require_target_execution_conflicts_with_run_opt_out() {
        let mut config = Config::default();
        config.verification.require_target_execution = true;
        config.verification.run_artifact = false;
        let error = config.validate().unwrap_err().to_string();
        assert!(
            error.contains("require_target_execution"),
            "unexpected error: {error}"
        );

        let mut config = Config::default();
        config.verification.require_target_execution = true;
        config.verification.run_tests = false;
        assert!(config.validate().is_err());
    }
}
