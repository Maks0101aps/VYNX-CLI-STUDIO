use std::fmt;

use serde::{Deserialize, Serialize};

use crate::config::TeamStepConfig;
use crate::model::{AccessMode, ProviderId};

/// Общий бюджет символов ответов, передаваемых
/// следующим шагам команды. Полные ответы всегда сохраняются в истории.
pub const CONTEXT_LIMIT_CHARS: usize = 8000;

/// Роль шага команды. Роль — это сохранённая инструкция для агента,
/// а не отдельная модель и не магическая интеграция.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleKind {
    Planner,
    Builder,
    Reviewer,
    Fixer,
    Custom,
}

impl RoleKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RoleKind::Planner => "planner",
            RoleKind::Builder => "builder",
            RoleKind::Reviewer => "reviewer",
            RoleKind::Fixer => "fixer",
            RoleKind::Custom => "custom",
        }
    }
}

impl fmt::Display for RoleKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Режим доступа по умолчанию для роли: планировщик и ревьюер не меняют
/// файлы, исполнитель и фиксер меняют рабочую копию проекта.
pub fn default_access_for_role(role: RoleKind) -> AccessMode {
    match role {
        RoleKind::Planner | RoleKind::Reviewer | RoleKind::Custom => AccessMode::ReadOnly,
        RoleKind::Builder | RoleKind::Fixer => AccessMode::WorkspaceWrite,
    }
}

/// Команда по умолчанию: план → реализация → ревью.
pub fn default_team() -> Vec<TeamStepConfig> {
    vec![
        TeamStepConfig::new(RoleKind::Planner, ProviderId::Gemini, AccessMode::ReadOnly),
        TeamStepConfig::new(
            RoleKind::Builder,
            ProviderId::Codex,
            AccessMode::WorkspaceWrite,
        ),
        TeamStepConfig::new(
            RoleKind::Reviewer,
            ProviderId::Opencode,
            AccessMode::ReadOnly,
        ),
    ]
}

const PLANNER_INSTRUCTIONS: &str = "\
Ты — Planner в команде VYNX. Изучи проект и задачу пользователя и составь \
короткий пошаговый план реализации: какие файлы и модули нужно изменить, \
в каком порядке и как проверить результат. Не изменяй файлы и не запускай \
команды, которые что-то меняют. В ответе дай только план.";

const BUILDER_INSTRUCTIONS: &str = "\
Ты — Builder в команде VYNX. Реализуй задачу пользователя по плану из \
предыдущих этапов. Изучи текущее состояние проекта, внеси необходимые \
изменения в файлы и, если это уместно и безопасно, проверь результат \
доступными тестами или сборкой. Работай только внутри папки проекта. \
В ответе кратко перечисли, что сделано, какие файлы изменены и что \
показала проверка.";

const REVIEWER_INSTRUCTIONS: &str = "\
Ты — Reviewer в команде VYNX. Проверь изменения, сделанные на предыдущих \
этапах: изучи git diff и изменённые файлы. Не изменяй файлы и не запускай \
команды, которые что-то меняют. Найди ошибки, риски и недочёты. В ответе \
перечисли замечания по важности; если всё в порядке, так и напиши.";

const FIXER_INSTRUCTIONS: &str = "\
Ты — Fixer в команде VYNX. Исправь подтверждённые замечания из ревью. \
Вноси минимальные точечные изменения и не переделывай остальную работу. \
Если уместно, проверь исправления доступными тестами или сборкой. В ответе \
перечисли, что исправлено и что показала проверка.";

/// Инструкция шага: своя из конфига или встроенная для роли.
pub fn instructions_for(step: &TeamStepConfig) -> String {
    if let Some(text) = step.instructions.as_deref() {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    match step.role {
        RoleKind::Planner => PLANNER_INSTRUCTIONS.to_string(),
        RoleKind::Builder => BUILDER_INSTRUCTIONS.to_string(),
        RoleKind::Reviewer => REVIEWER_INSTRUCTIONS.to_string(),
        RoleKind::Fixer => FIXER_INSTRUCTIONS.to_string(),
        RoleKind::Custom => String::new(),
    }
}

/// Итог предыдущего шага, который передаётся дальше по цепочке.
#[derive(Debug, Clone, Copy)]
pub struct PreviousOutput<'a> {
    pub index: usize,
    pub role: &'a str,
    pub agent: ProviderId,
    pub response: Option<&'a str>,
}

/// Обрезать текст до лимита по символам (не по байтам) и пометить обрезку.
pub fn truncate_for_context(text: &str, limit: usize) -> String {
    let total = text.chars().count();
    if total <= limit {
        return text.to_string();
    }
    let head: String = text.chars().take(limit - limit / 4).collect();
    let tail = &text[text
        .char_indices()
        .nth(total - limit / 4)
        .map_or(text.len(), |(i, _)| i)..];
    format!("{head}\n…[сокращено: показано {limit} из {total} символов]{tail}")
}

/// Собрать задание для шага команды: инструкция роли, задача пользователя и
/// итоги предыдущих шагов (с ограничением объёма).
pub fn build_step_prompt(
    step: &TeamStepConfig,
    task: &str,
    previous: &[PreviousOutput<'_>],
) -> String {
    let mut prompt = String::new();
    let instructions = instructions_for(step);
    if !instructions.is_empty() {
        prompt.push_str(&instructions);
        prompt.push_str("\n\n");
    }
    prompt.push_str("## Задача пользователя\n\n");
    prompt.push_str(task.trim());
    if !previous.is_empty() {
        prompt.push_str("\n\n## Результаты предыдущих этапов\n");
        // Reserve room for recent steps. Never truncate the user's task.
        let recent = &previous[previous.len().saturating_sub(8)..];
        let limit = CONTEXT_LIMIT_CHARS / recent.len();
        for item in recent {
            prompt.push_str(&format!(
                "\n### Шаг {} · {} · {}\n\n",
                item.index,
                item.role,
                item.agent.title()
            ));
            match item.response.map(str::trim).filter(|text| !text.is_empty()) {
                Some(response) => {
                    prompt.push_str(&truncate_for_context(response, limit));
                }
                None => prompt.push_str("(текстового ответа нет)"),
            }
            prompt.push('\n');
        }
    }
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TeamStepConfig;

    #[test]
    fn default_team_matches_product_example() {
        let team = default_team();
        let names: Vec<String> = team.iter().map(TeamStepConfig::effective_name).collect();
        let agents: Vec<ProviderId> = team.iter().map(|step| step.agent).collect();
        let access: Vec<AccessMode> = team.iter().map(TeamStepConfig::effective_access).collect();
        assert_eq!(names, ["planner", "builder", "reviewer"]);
        assert_eq!(
            agents,
            [ProviderId::Gemini, ProviderId::Codex, ProviderId::Opencode]
        );
        assert_eq!(
            access,
            [
                AccessMode::ReadOnly,
                AccessMode::WorkspaceWrite,
                AccessMode::ReadOnly
            ]
        );
    }

    #[test]
    fn planner_prompt_contains_instruction_and_task_without_previous() {
        let step = default_team().remove(0);
        let prompt = build_step_prompt(&step, "  Добавь ретраи  ", &[]);
        assert!(prompt.contains("Ты — Planner"));
        assert!(prompt.contains("## Задача пользователя\n\nДобавь ретраи"));
        assert!(!prompt.contains("Результаты предыдущих этапов"));
    }

    #[test]
    fn builder_prompt_includes_plan_and_reviewer_gets_both() {
        let team = default_team();
        let plan = "1. Изменить клиент\n2. Добавить тест";
        let previous = [PreviousOutput {
            index: 1,
            role: "planner",
            agent: ProviderId::Gemini,
            response: Some(plan),
        }];
        let builder_prompt = build_step_prompt(&team[1], "Задача", &previous);
        assert!(builder_prompt.contains("Ты — Builder"));
        assert!(builder_prompt.contains("### Шаг 1 · planner · Gemini"));
        assert!(builder_prompt.contains(plan));

        let previous = [
            previous[0],
            PreviousOutput {
                index: 2,
                role: "builder",
                agent: ProviderId::Codex,
                response: None,
            },
        ];
        let reviewer_prompt = build_step_prompt(&team[2], "Задача", &previous);
        assert!(reviewer_prompt.contains("Ты — Reviewer"));
        assert!(reviewer_prompt.contains("(текстового ответа нет)"));
        assert!(reviewer_prompt.contains(plan));
    }

    #[test]
    fn previous_output_is_truncated_by_chars() {
        let long = "я".repeat(CONTEXT_LIMIT_CHARS + 50);
        let truncated = truncate_for_context(&long, CONTEXT_LIMIT_CHARS);
        assert!(truncated.contains("сокращено"));
        assert_eq!(
            truncated.chars().count(),
            CONTEXT_LIMIT_CHARS
                + "\n…[сокращено: показано 8000 из 8050 символов]"
                    .chars()
                    .count()
        );
        assert_eq!(truncate_for_context("коротко", 100), "коротко");

        let step = TeamStepConfig::new(
            RoleKind::Reviewer,
            ProviderId::Opencode,
            AccessMode::ReadOnly,
        );
        let prompt = build_step_prompt(
            &step,
            "Задача",
            &[PreviousOutput {
                index: 1,
                role: "builder",
                agent: ProviderId::Codex,
                response: Some(&long),
            }],
        );
        assert!(prompt.contains("сокращено: показано 8000 из 8050"));
    }

    #[test]
    fn custom_instructions_override_defaults() {
        let step = TeamStepConfig {
            role: RoleKind::Planner,
            name: None,
            agent: ProviderId::Codex,
            access: None,
            instructions: Some("Своя инструкция".into()),
        };
        assert_eq!(instructions_for(&step), "Своя инструкция");
        assert!(
            build_step_prompt(&step, "Задача", &[]).starts_with("Своя инструкция\n\n## Задача")
        );
    }
}
