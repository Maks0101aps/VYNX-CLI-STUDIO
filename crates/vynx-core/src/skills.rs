//! Reusable agent Skills (`SKILL.md`) discovery and management.
//!
//! Skills live in `$VYNX_HOME/skills/<name>/SKILL.md` (global) and
//! `<project>/.vynx/skills/<name>/SKILL.md` (project, overriding global).
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::VynxError;
use crate::store::state_home;

/// Scope where a skill was discovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkillScope {
    Global,
    Project,
}

impl SkillScope {
    pub fn as_str(self) -> &'static str {
        match self {
            SkillScope::Global => "global",
            SkillScope::Project => "project",
        }
    }
}

/// Parsed `SKILL.md` descriptor and instructions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillEntry {
    pub name: String,
    pub description: String,
    pub scope: SkillScope,
    pub path: PathBuf,
    pub body: String,
}

pub fn global_skills_dir() -> PathBuf {
    state_home().join("skills")
}

pub fn project_skills_dir(project: &Path) -> PathBuf {
    project.join(".vynx").join("skills")
}

pub fn validate_skill_name(name: &str) -> Result<(), VynxError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(VynxError::message(format!(
            "invalid skill name '{name}' (use letters, digits, '-', '_')"
        )));
    }
    Ok(())
}

/// Parse optional YAML frontmatter (`---` ... `---`) and markdown body from a `SKILL.md` file.
pub fn parse_skill_markdown(fallback_name: &str, raw: &str) -> (String, String, String) {
    let trimmed = raw.trim_start_matches('\u{feff}');
    if let Some(rest) = trimmed.strip_prefix("---") {
        let rest = rest
            .strip_prefix("\r\n")
            .or_else(|| rest.strip_prefix('\n'))
            .unwrap_or(rest);
        if let Some(end_idx) = rest.find("\n---") {
            let fm = &rest[..end_idx];
            let after = &rest[end_idx + 4..];
            let body = after.trim().to_string();
            let mut name = fallback_name.to_string();
            let mut description = String::new();
            for line in fm.lines() {
                if let Some((k, v)) = line.split_once(':') {
                    let key = k.trim().to_ascii_lowercase();
                    let val = v.trim().trim_matches('"').trim_matches('\'').to_string();
                    match key.as_str() {
                        "name" if !val.is_empty() => name = val,
                        "description" => description = val,
                        _ => {}
                    }
                }
            }
            return (name, description, body);
        }
    }
    (
        fallback_name.to_string(),
        String::new(),
        trimmed.trim().to_string(),
    )
}

fn scan_dir(dir: &Path, scope: SkillScope, out: &mut BTreeMap<String, SkillEntry>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let skill_md = path.join("SKILL.md");
        if !skill_md.is_file() {
            continue;
        }
        let folder_name = entry.file_name().to_string_lossy().into_owned();
        if let Ok(raw) = fs::read_to_string(&skill_md) {
            let (name, description, body) = parse_skill_markdown(&folder_name, &raw);
            out.insert(
                name.clone(),
                SkillEntry {
                    name,
                    description,
                    scope,
                    path: skill_md,
                    body,
                },
            );
        }
    }
}

/// Discover all global and project skills (project skills override global skills of the same name).
pub fn discover_skills(project: &Path) -> Vec<SkillEntry> {
    let mut map = BTreeMap::new();
    scan_dir(&global_skills_dir(), SkillScope::Global, &mut map);
    scan_dir(&project_skills_dir(project), SkillScope::Project, &mut map);
    map.into_values().collect()
}

/// Create or overwrite `<base>/<name>/SKILL.md`.
pub fn write_skill(
    base_dir: &Path,
    name: &str,
    description: &str,
    body: &str,
) -> Result<PathBuf, VynxError> {
    validate_skill_name(name)?;
    let skill_dir = base_dir.join(name);
    fs::create_dir_all(&skill_dir)?;
    let path = skill_dir.join("SKILL.md");
    let content = format!(
        "---\nname: {name}\ndescription: {description}\n---\n\n{}\n",
        body.trim()
    );
    fs::write(&path, content)?;
    Ok(path)
}

/// Remove `<base>/<name>` directory if it exists.
pub fn remove_skill(base_dir: &Path, name: &str) -> Result<(), VynxError> {
    validate_skill_name(name)?;
    let skill_dir = base_dir.join(name);
    if !skill_dir.exists() {
        return Err(VynxError::message(format!(
            "skill '{name}' not found in {}",
            base_dir.display()
        )));
    }
    fs::remove_dir_all(&skill_dir)?;
    Ok(())
}

/// Render a compact prompt section summarizing active skills.
pub fn format_skills_prompt(skills: &[SkillEntry]) -> String {
    if skills.is_empty() {
        return String::new();
    }
    let mut out = String::from("Available VYNX skills:\n");
    for s in skills {
        if s.description.is_empty() {
            out.push_str(&format!("- {} ({})\n", s.name, s.path.display()));
        } else {
            out.push_str(&format!("- {}: {}\n", s.name, s.description));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_discovers_parses_and_removes_skills() {
        let root = std::env::temp_dir().join(format!("vynx-skills-test-{}", crate::new_run_id()));
        let dir = project_skills_dir(&root);
        let path = write_skill(
            &dir,
            "rust-review",
            "Strict Rust code review checklist",
            "# Steps\n1. Check unwrap() calls.",
        )
        .unwrap();
        assert!(path.is_file());

        let mut map = BTreeMap::new();
        scan_dir(&dir, SkillScope::Project, &mut map);
        let entry = map.get("rust-review").unwrap();
        assert_eq!(entry.description, "Strict Rust code review checklist");
        assert!(entry.body.contains("Check unwrap()"));
        assert!(format_skills_prompt(std::slice::from_ref(entry)).contains("rust-review"));

        remove_skill(&dir, "rust-review").unwrap();
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&root);
    }
}
