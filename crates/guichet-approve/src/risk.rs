//! Which changed files deserve a closer look.
//!
//! This goes by names only and rather points out too much. It can't know every
//! file that matters, and the page says so.

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    Workflows,
    Release,
    Dependencies,
}

impl Risk {
    pub fn label(self) -> &'static str {
        match self {
            Self::Workflows => "workflows",
            Self::Release => "release setup",
            Self::Dependencies => "dependencies",
        }
    }
}

const WORKFLOW_DIRS: &[&str] = &[".github", ".buildkite", ".circleci", ".gitlab", ".forgejo"];
const WORKFLOW_FILES: &[&str] = &[
    ".gitlab-ci.yml",
    "action.yml",
    "action.yaml",
    "azure-pipelines.yml",
    "codeowners",
    "jenkinsfile",
];

const RELEASE_WORDS: &[&str] = &[
    "release",
    "publish",
    "deploy",
    "packaging",
    "changeset",
    "codesign",
    "notariz",
    "entitlements",
    "dockerfile",
    "containerfile",
    "wrangler",
];
const RELEASE_FILES: &[&str] = &[
    ".npmrc",
    "build.rs",
    "cliff.toml",
    "dist-workspace.toml",
    "install.sh",
    "install.ps1",
];

const DEPENDENCY_FILES: &[&str] = &[
    ".gitmodules",
    ".tool-versions",
    "bun.lockb",
    "bunfig.toml",
    "deno.json",
    "flake.nix",
    "gemfile",
    "go.mod",
    "go.sum",
    "npm-shrinkwrap.json",
    "package.json",
    "package.resolved",
    "package.swift",
    "pipfile",
    "pnpm-workspace.yaml",
    "podfile",
    "pom.xml",
    "pyproject.toml",
    "rust-toolchain",
    "rust-toolchain.toml",
    "setup.cfg",
    "setup.py",
];

/// Everything that `path` touches. Paths are compared in lower case.
pub fn risks(path: &str) -> Vec<Risk> {
    let path = path.to_lowercase();
    let parts: Vec<&str> = path.split('/').collect();
    let name = parts.last().copied().unwrap_or_default();
    let mut risks = Vec::new();
    if parts.iter().any(|p| WORKFLOW_DIRS.contains(p)) || WORKFLOW_FILES.contains(&name) {
        risks.push(Risk::Workflows);
    }
    if RELEASE_WORDS.iter().any(|word| path.contains(word)) || RELEASE_FILES.contains(&name) {
        risks.push(Risk::Release);
    }
    if DEPENDENCY_FILES.contains(&name)
        || name.contains("lock")
        || name.starts_with("cargo.")
        || name.starts_with("requirements")
        || name.contains("gradle")
        || path.contains(".cargo/")
        || path.contains("mise.")
        || path.contains("mise/")
        || path.contains("vendor/")
    {
        risks.push(Risk::Dependencies);
    }
    risks
}

#[cfg(test)]
mod tests {
    use super::{Risk::*, *};

    #[test]
    fn points_out_files_by_name() {
        for (path, expected) in [
            ("src/main.rs", vec![]),
            ("docs/index.md", vec![]),
            (".github/workflows/ci.yml", vec![Workflows]),
            (".GitHub/Workflows/ci.yml", vec![Workflows]),
            ("tools/setup/action.yml", vec![Workflows]),
            (".github/workflows/release.yml", vec![Workflows, Release]),
            ("scripts/publish.sh", vec![Release]),
            ("crates/widget/build.rs", vec![Release]),
            ("Cargo.lock", vec![Dependencies]),
            ("crates/widget/Cargo.toml", vec![Dependencies]),
            ("web/package.json", vec![Dependencies]),
            ("requirements-dev.txt", vec![Dependencies]),
            ("mise.toml", vec![Dependencies]),
        ] {
            assert_eq!(risks(path), expected, "{path}");
        }
    }
}
