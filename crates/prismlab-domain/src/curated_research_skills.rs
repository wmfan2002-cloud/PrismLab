//! Policy-enforced metadata for the audited, built-in research skill catalog.

use std::collections::BTreeSet;

pub const VERIFIED_AUDIT_DATE: &str = "2026-11-28";

const PERMISSIVE_SPDX_ALLOWLIST: [&str; 7] = [
    "MIT",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "CC0-1.0",
    "0BSD",
];

const EXCLUDED_REPOSITORIES: [&str; 3] = [
    "academic-research-skills",
    "awesome-ai-research-writing",
    "oral-paper-skill",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpdxLicenseStatus {
    Allowed,
    RejectedNonCommercial,
    RejectedCopyleft,
    RejectedIncompatible,
    Unknown,
}

/// Classify an SPDX identifier against the curated catalog's permissive policy.
pub fn validate_skill_license(spdx_license: &str) -> SpdxLicenseStatus {
    if PERMISSIVE_SPDX_ALLOWLIST.contains(&spdx_license) {
        SpdxLicenseStatus::Allowed
    } else if spdx_license.starts_with("CC-BY-NC-") {
        SpdxLicenseStatus::RejectedNonCommercial
    } else if spdx_license.starts_with("GPL-") || spdx_license.starts_with("AGPL-") {
        SpdxLicenseStatus::RejectedCopyleft
    } else if matches!(spdx_license, "LPPL-1.3c" | "UNLICENSED") {
        SpdxLicenseStatus::RejectedIncompatible
    } else {
        SpdxLicenseStatus::Unknown
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResearchSkillCategory {
    Literature,
    ExperimentDesign,
    DataAndFigures,
    PaperWriting,
    PeerReview,
    Reproducibility,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuratedSkillEntry {
    pub id: String,
    pub name: String,
    pub category: ResearchSkillCategory,
    pub spdx_license: String,
    /// Repository slug or `PrismLab` for a native built-in pack.
    pub source_repo: String,
    /// Repository-relative path selected for the catalog entry.
    pub source_path: String,
    pub summary: String,
    pub tags: Vec<String>,
    /// Repository-relative paths deliberately kept out of the catalog entry.
    pub excluded_subpaths: Vec<String>,
    pub verified_audit_date: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogPolicyViolation {
    EmptyId,
    DuplicateId(String),
    RejectedLicense {
        id: String,
        spdx_license: String,
        status: SpdxLicenseStatus,
    },
    ExcludedRepository {
        id: String,
        source_repo: String,
    },
    MissingCcfaEcoopExclusion,
}

/// Return only entries matching the optional category and case-insensitive query.
///
/// Queries search the entry identity, source location, summary and tags.
pub fn filter_curated_skills<'a>(
    catalog: &'a [CuratedSkillEntry],
    category: Option<ResearchSkillCategory>,
    query: &str,
) -> Vec<&'a CuratedSkillEntry> {
    let query = query.trim().to_lowercase();
    catalog
        .iter()
        .filter(|entry| category.is_none_or(|category| entry.category == category))
        .filter(|entry| {
            query.is_empty()
                || [
                    entry.id.as_str(),
                    entry.name.as_str(),
                    entry.source_repo.as_str(),
                    entry.source_path.as_str(),
                    entry.summary.as_str(),
                ]
                .into_iter()
                .chain(entry.tags.iter().map(String::as_str))
                .any(|field| field.to_lowercase().contains(&query))
        })
        .collect()
}

/// Check licenses, unique IDs, excluded repositories and the CCFA subpath rule.
pub fn validate_catalog_compliance(
    catalog: &[CuratedSkillEntry],
) -> Result<(), Vec<CatalogPolicyViolation>> {
    let mut violations = Vec::new();
    let mut ids = BTreeSet::new();

    for entry in catalog {
        if entry.id.trim().is_empty() {
            violations.push(CatalogPolicyViolation::EmptyId);
        } else if !ids.insert(entry.id.clone()) {
            violations.push(CatalogPolicyViolation::DuplicateId(entry.id.clone()));
        }

        let status = validate_skill_license(&entry.spdx_license);
        if status != SpdxLicenseStatus::Allowed {
            violations.push(CatalogPolicyViolation::RejectedLicense {
                id: entry.id.clone(),
                spdx_license: entry.spdx_license.clone(),
                status,
            });
        }

        let id = entry.id.to_lowercase();
        let source_repo = entry.source_repo.to_lowercase();
        let excluded = EXCLUDED_REPOSITORIES
            .iter()
            .any(|repository| id.contains(repository) || source_repo.contains(repository));
        if excluded {
            violations.push(CatalogPolicyViolation::ExcludedRepository {
                id: entry.id.clone(),
                source_repo: entry.source_repo.clone(),
            });
        }

        if entry.id.eq_ignore_ascii_case("CCFA-Skills")
            && !entry
                .excluded_subpaths
                .iter()
                .any(|path| path == "ECOOP/2027")
        {
            violations.push(CatalogPolicyViolation::MissingCcfaEcoopExclusion);
        }
    }

    if violations.is_empty() {
        Ok(())
    } else {
        Err(violations)
    }
}

/// The built-in catalog contains only the sources admitted by the 2026-11-28 audit.
pub fn curated_research_skill_catalog() -> Vec<CuratedSkillEntry> {
    vec![
        entry(
            "academic-paper-skills",
            "Academic Paper Skills",
            ResearchSkillCategory::PaperWriting,
            "academic-paper-skills",
            ".",
            "Two-skill paper planning and composition workflow with literature-gap analysis and structured review checkpoints.",
            &["paper-planning", "paper-writing", "review-checkpoints"],
            &[],
        ),
        entry(
            "anti-defensive-writing-Skill",
            "Anti-Defensive Writing",
            ResearchSkillCategory::PaperWriting,
            "anti-defensive-writing-Skill",
            "skills/",
            "Bilingual revision guidance for direct, evidence-led academic prose.",
            &["academic-writing", "revision", "bilingual"],
            &[],
        ),
        entry(
            "CCFA-Skills",
            "CCFA Research Skills",
            ResearchSkillCategory::ExperimentDesign,
            "CCFA-Skills",
            ".",
            "Research ideation, experiment planning, integrity review and rebuttal skills; the LPPL-1.3c ECOOP/2027 subtree is excluded.",
            &["research-design", "experiment-design", "handoff"],
            &["ECOOP/2027"],
        ),
        entry(
            "paper-review.skill",
            "Paper Review",
            ResearchSkillCategory::PeerReview,
            "paper-review.skill",
            "SKILL.md",
            "Structured academic paper review with reviewer-facing evidence and actionable revision feedback.",
            &["peer-review", "review-report", "revision"],
            &[],
        ),
        entry(
            "Research-Paper-Writing-Skills",
            "Research Paper Writing Skills",
            ResearchSkillCategory::PaperWriting,
            "Research-Paper-Writing-Skills",
            "research-paper-writing/",
            "Focused guidance for drafting and improving research papers.",
            &["academic-writing", "paper-structure"],
            &[],
        ),
        entry(
            "research-writing-skill",
            "Research Writing Skills",
            ResearchSkillCategory::PaperWriting,
            "research-writing-skill",
            "skills/",
            "A multi-discipline research writing toolkit with ideation, drafting and revision support.",
            &["academic-writing", "research-workflow", "disciplines"],
            &[],
        ),
        entry(
            "academic-figure-generator",
            "Academic Figure Generator",
            ResearchSkillCategory::DataAndFigures,
            "academic-figure-generator",
            "academic-figure-prompt/",
            "Figure-pipeline reference companion for turning paper content into publication-oriented figure prompts and outputs.",
            &[
                "figures",
                "visualization",
                "reference-companion-app",
                "figure-pipeline",
            ],
            &[],
        ),
        entry(
            "PaperSkills-core",
            "PaperSkills Core",
            ResearchSkillCategory::Literature,
            "paperskills",
            "skills/paperskills-core/",
            "The nine locally maintained PaperSkills Core research skills; the mixed-license external 340-skill bundle is excluded.",
            &["core-only", "literature", "citation", "research-gap"],
            &["registry/academicforge-skills.json", "registry/skills.json"],
        ),
        entry(
            "prismlab-dual-review-pack",
            "PrismLab Dual Review Pack",
            ResearchSkillCategory::PeerReview,
            "PrismLab",
            "skills/prismlab-dual-review-pack/",
            "Native standalone academic review pack: an independent methodology-and-evidence verifier paired with a rebuttal-and-revision planner.",
            &["peer-review", "evidence-verification", "rebuttal", "native"],
            &[],
        ),
    ]
}

#[allow(clippy::too_many_arguments)]
fn entry(
    id: &str,
    name: &str,
    category: ResearchSkillCategory,
    source_repo: &str,
    source_path: &str,
    summary: &str,
    tags: &[&str],
    excluded_subpaths: &[&str],
) -> CuratedSkillEntry {
    CuratedSkillEntry {
        id: id.into(),
        name: name.into(),
        category,
        spdx_license: "MIT".into(),
        source_repo: source_repo.into(),
        source_path: source_path.into(),
        summary: summary.into(),
        tags: tags.iter().map(|tag| (*tag).into()).collect(),
        excluded_subpaths: excluded_subpaths
            .iter()
            .map(|path| (*path).into())
            .collect(),
        verified_audit_date: VERIFIED_AUDIT_DATE.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permits_only_the_explicit_permissive_spdx_allowlist() {
        for license in PERMISSIVE_SPDX_ALLOWLIST {
            assert_eq!(validate_skill_license(license), SpdxLicenseStatus::Allowed);
        }
    }

    #[test]
    fn classifies_noncommercial_copyleft_incompatible_and_unknown_licenses() {
        assert_eq!(
            validate_skill_license("CC-BY-NC-4.0"),
            SpdxLicenseStatus::RejectedNonCommercial
        );
        assert_eq!(
            validate_skill_license("LPPL-1.3c"),
            SpdxLicenseStatus::RejectedIncompatible
        );
        assert_eq!(
            validate_skill_license("GPL-3.0-only"),
            SpdxLicenseStatus::RejectedCopyleft
        );
        assert_eq!(
            validate_skill_license("AGPL-3.0-or-later"),
            SpdxLicenseStatus::RejectedCopyleft
        );
        assert_eq!(
            validate_skill_license("UNLICENSED"),
            SpdxLicenseStatus::RejectedIncompatible
        );
        assert_eq!(
            validate_skill_license("UNKNOWN"),
            SpdxLicenseStatus::Unknown
        );
    }

    #[test]
    fn audited_builtin_catalog_complies_and_keeps_only_approved_entries() {
        let catalog = curated_research_skill_catalog();
        assert_eq!(catalog.len(), 9);
        assert!(validate_catalog_compliance(&catalog).is_ok());
        assert!(catalog.iter().all(|entry| {
            entry.spdx_license == "MIT" && entry.verified_audit_date == VERIFIED_AUDIT_DATE
        }));
        let ccfa = catalog
            .iter()
            .find(|entry| entry.id == "CCFA-Skills")
            .unwrap();
        assert!(
            ccfa.excluded_subpaths
                .iter()
                .any(|path| path == "ECOOP/2027")
        );
        let paperskills = catalog
            .iter()
            .find(|entry| entry.id == "PaperSkills-core")
            .unwrap();
        assert_eq!(paperskills.source_path, "skills/paperskills-core/");
        assert!(paperskills.summary.contains("340-skill"));
    }

    #[test]
    fn catalog_validation_reports_duplicate_ids_licenses_exclusions_and_ccfa_gap() {
        let mut catalog = curated_research_skill_catalog();
        let mut duplicate = catalog[0].clone();
        duplicate.spdx_license = "CC-BY-NC-4.0".into();
        duplicate.source_repo = "academic-research-skills".into();
        catalog.push(duplicate);
        catalog
            .iter_mut()
            .find(|entry| entry.id == "CCFA-Skills")
            .unwrap()
            .excluded_subpaths
            .clear();

        let violations = validate_catalog_compliance(&catalog).unwrap_err();
        assert!(
            violations
                .iter()
                .any(|violation| matches!(violation, CatalogPolicyViolation::DuplicateId(_)))
        );
        assert!(violations.iter().any(|violation| matches!(
            violation,
            CatalogPolicyViolation::RejectedLicense {
                status: SpdxLicenseStatus::RejectedNonCommercial,
                ..
            }
        )));
        assert!(violations.iter().any(|violation| matches!(
            violation,
            CatalogPolicyViolation::ExcludedRepository { .. }
        )));
        assert!(violations.contains(&CatalogPolicyViolation::MissingCcfaEcoopExclusion));
    }

    #[test]
    fn filter_applies_category_and_case_insensitive_query() {
        let catalog = curated_research_skill_catalog();
        let matches = filter_curated_skills(
            &catalog,
            Some(ResearchSkillCategory::PeerReview),
            "METHODOLOGY",
        );
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].id, "prismlab-dual-review-pack");
        assert_eq!(
            filter_curated_skills(&catalog, None, " ").len(),
            catalog.len()
        );
    }
}
