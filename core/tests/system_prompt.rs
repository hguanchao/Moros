use std::path::PathBuf;

use moros_core::instructions::{WorkspaceInstructionFile, WorkspaceInstructions};
use moros_core::prompt::{
    REVIEW_INSTRUCTION, SpecPrompt, SystemPromptInput, ToolSummary, build_system_message,
    format_constraint_section, format_mcp_section, format_skills_section, format_spec_section,
    format_tools_section,
};
use moros_core::skills::{SkillScope, SkillSummary};
use moros_core::specs::SpecStage;

fn skill(name: &str, description: &str, scope: SkillScope, path: &str) -> SkillSummary {
    SkillSummary {
        name: name.to_owned(),
        description: description.to_owned(),
        scope,
        path: PathBuf::from(path),
    }
}

fn instruction_file(path: &str, content: &str, truncated: bool) -> WorkspaceInstructionFile {
    WorkspaceInstructionFile {
        path: PathBuf::from(path),
        content: content.to_owned(),
        truncated,
    }
}

#[test]
fn static_body_is_stable_and_contains_identity_and_six_steps() {
    let message = build_system_message(&SystemPromptInput::default());
    assert!(message.starts_with(
        "You are Moros.\n\na coding and knowledge-work assistant running inside Moros Harness, an agent harness. Help users inspect files, run commands, modify code, and work with documents and data.\n\n## Working\n1. Clarify the outcome."
    ));
    for step in [
        "\n2. Investigate before acting.",
        "\n3. Break work into steps.",
        "\n4. Keep the change minimal.",
        "\n5. Verify before reporting.",
        "\n6. Close with a handoff. Report what changed, where, and what you checked; stop once the request is satisfied.",
    ] {
        assert!(message.contains(step), "missing step: {step}");
    }
    for omitted in [
        "## Plan mode",
        "## Spec mode",
        "## Tools",
        "## MCP Server",
        "## Skills",
        "## Memory",
        "## Workspace",
        "## Constraint",
    ] {
        assert!(!message.contains(omitted), "unexpected section: {omitted}");
    }

    let extended = build_system_message(&SystemPromptInput {
        plan: true,
        skills_section: Some("## Skills\n- demo".to_owned()),
        memory_section: Some("## Memory\n- note".to_owned()),
        working_directory: Some("E:\\Projects\\Moros".to_owned()),
        ..SystemPromptInput::default()
    });
    assert!(extended.starts_with(&format!("{message}\n\n")));
    assert_eq!(build_system_message(&SystemPromptInput::default()), message);
}

#[test]
fn skills_section_lists_name_scope_and_description_without_paths() {
    let skills = vec![
        skill(
            "alpha",
            "First skill",
            SkillScope::User,
            "C:/Users/alice/.moros/skills/alpha/SKILL.md",
        ),
        skill(
            "beta",
            "",
            SkillScope::Project,
            "E:/repo/.moros/skills/beta/SKILL.md",
        ),
    ];
    let section =
        format_skills_section(&skills).expect("non-empty skills should produce a section");
    assert_eq!(
        section,
        concat!(
            "## Skills\n",
            "Use the skill tool with a skill's name to load its full instructions before following it.\n",
            "- alpha (user): First skill\n",
            "- beta (project): no description"
        )
    );
    assert!(section.contains("skill tool"));
    assert!(!section.contains("SKILL.md"));
    assert!(!section.contains(".moros"));
    assert!(!section.contains("alice"));
    assert_eq!(format_skills_section(&[]), None);
}

#[test]
fn tool_and_mcp_sections_keep_only_the_first_sentence() {
    let tools = vec![
        ToolSummary {
            name: "read".to_owned(),
            description: "Read a project file. Images return a description.".to_owned(),
        },
        ToolSummary {
            name: "bash".to_owned(),
            description: "Run a shell command.\nCommands require approval.".to_owned(),
        },
        ToolSummary {
            name: "search".to_owned(),
            description: "[MCP github] Search repositories.".to_owned(),
        },
        ToolSummary {
            name: "version".to_owned(),
            description: "Use v1.2 tools. Then stop.".to_owned(),
        },
        ToolSummary {
            name: "lower".to_owned(),
            description: "Hello. world. Next".to_owned(),
        },
        ToolSummary {
            name: "none".to_owned(),
            description: "  Just   text\nwith spaces  ".to_owned(),
        },
        ToolSummary {
            name: "question".to_owned(),
            description: "Really? Yes.".to_owned(),
        },
        ToolSummary {
            name: "exclaim".to_owned(),
            description: "Done! Next".to_owned(),
        },
    ];
    assert_eq!(
        format_tools_section(&tools).as_deref(),
        Some(concat!(
            "## Tools\n",
            "- read: Read a project file.\n",
            "- bash: Run a shell command.\n",
            "- search: [MCP github] Search repositories.\n",
            "- version: Use v1.2 tools.\n",
            "- lower: Hello. world.\n",
            "- none: Just text with spaces\n",
            "- question: Really?\n",
            "- exclaim: Done!"
        ))
    );

    let mcp = vec![ToolSummary {
        name: "github_search".to_owned(),
        description: "Search repositories. Supports queries.".to_owned(),
    }];
    assert_eq!(
        format_mcp_section(&mcp).as_deref(),
        Some("## MCP Server\n- github_search: Search repositories.")
    );
    assert_eq!(format_tools_section(&[]), None);
    assert_eq!(format_mcp_section(&[]), None);
}

#[test]
fn spec_section_matches_each_stage_and_directory() {
    let requirements = format_spec_section("dark-mode", SpecStage::Requirements);
    assert_eq!(
        requirements,
        concat!(
            "## Spec mode\n",
            "Spec mode is active: you are authoring a spec document for review, not implementing changes. This turn is read-only — do not edit files or run mutating commands; shell commands are blocked in this mode. Explore with the read, glob, and grep tools instead.\n",
            "Spec directory: .moros/specs/dark-mode/ (current stage: requirements).\n",
            "Produce the requirements document: the goal, scope in and out, and numbered requirements with acceptance criteria. Do not design the solution yet.\n",
            "Ask with the ask_user tool when a missing fact would change the document, and write the document in the language the user is using. Submit it with the spec tool, then end your turn; the user reviews it and either approves it or asks for changes."
        )
    );

    let design = format_spec_section("dark-mode", SpecStage::Design);
    assert!(design.contains("Spec directory: .moros/specs/dark-mode/ (current stage: design)."));
    assert!(design.contains(
        "The approved requirements are at .moros/specs/dark-mode/requirements.md — read them first. Produce the design document: the technical approach, interfaces and data changes, a file-level change plan, risks, and the test strategy."
    ));

    let tasks = format_spec_section("dark-mode", SpecStage::Tasks);
    assert!(tasks.contains("Spec directory: .moros/specs/dark-mode/ (current stage: tasks)."));
    assert!(tasks.contains(
        "The approved design is at .moros/specs/dark-mode/design.md — read them first. Produce the task list: ordered, independently verifiable implementation tasks; each states what to change, where, and how to verify it."
    ));
}

#[test]
fn constraint_section_fences_truncates_and_labels_each_source() {
    let instructions = WorkspaceInstructions {
        user: Some(instruction_file(
            "C:/Users/alice/.moros/AGENTS.md",
            "Prefer tabs.",
            true,
        )),
        project: None,
        projects: Some(vec![
            instruction_file("E:/repo/AGENTS.md", "Use ``` fences.", false),
            instruction_file("E:/other/AGENTS.md", "Nested ```` run.", false),
        ]),
    };
    let section = format_constraint_section(&instructions).expect("instructions present");
    assert_eq!(
        section,
        concat!(
            "## Constraint\n",
            "Project constraints are more specific than user-global ones and take precedence when they conflict; neither overrides harness policy or what the user says in conversation.\n",
            "- From C:/Users/alice/.moros/AGENTS.md (truncated):\n",
            "  ```\n",
            "  Prefer tabs.\n",
            "  ```\n",
            "- From AGENTS.md in the project root:\n",
            "  ````\n",
            "  Use ``` fences.\n",
            "  ````\n",
            "- From AGENTS.md in workspace root E:/other/AGENTS.md:\n",
            "  `````\n",
            "  Nested ```` run.\n",
            "  `````"
        )
    );
}

#[test]
fn constraint_section_falls_back_to_project_and_respects_empty_projects() {
    let project = instruction_file("E:/repo/AGENTS.md", "Rule one.\n\nRule two.", false);

    let fallback = format_constraint_section(&WorkspaceInstructions {
        user: None,
        project: Some(project.clone()),
        projects: None,
    })
    .expect("project fallback should render");
    assert!(fallback.starts_with(
        "## Constraint\nProject constraints are more specific than user-global ones and take precedence when they conflict; neither overrides harness policy or what the user says in conversation.\n- From AGENTS.md in the project root:\n  ```\n  Rule one.\n  \n  Rule two.\n  ```"
    ));

    assert_eq!(
        format_constraint_section(&WorkspaceInstructions {
            user: None,
            project: Some(project),
            projects: Some(Vec::new()),
        }),
        None
    );
    assert_eq!(
        format_constraint_section(&WorkspaceInstructions::default()),
        None
    );

    let user_only = format_constraint_section(&WorkspaceInstructions {
        user: Some(instruction_file("E:/home/AGENTS.md", "Only user.", false)),
        project: None,
        projects: None,
    })
    .expect("user instructions should render");
    assert!(user_only.contains("- From E:/home/AGENTS.md:\n"));
    assert!(!user_only.contains("project root"));
}

#[test]
fn build_appends_all_sections_in_fixed_order() {
    let skills_section = format_skills_section(&[skill(
        "demo",
        "Demo skill",
        SkillScope::User,
        "C:/Users/alice/.moros/skills/demo/SKILL.md",
    )]);
    let constraint_section = format_constraint_section(&WorkspaceInstructions {
        user: None,
        project: Some(instruction_file(
            "E:/repo/AGENTS.md",
            "Keep changes small.",
            false,
        )),
        projects: None,
    });
    let input = SystemPromptInput {
        tools: vec![ToolSummary {
            name: "read".to_owned(),
            description: "Read a project file. Extra detail.".to_owned(),
        }],
        mcp_tools: vec![ToolSummary {
            name: "github_search".to_owned(),
            description: "Search repositories. Extra detail.".to_owned(),
        }],
        plan: true,
        spec: Some(SpecPrompt {
            slug: "dark-mode".to_owned(),
            stage: SpecStage::Design,
        }),
        skills_section,
        memory_section: Some("## Memory\n- remembered fact".to_owned()),
        working_directory: None,
        working_directories: Some(vec!["E:\\Projects\\Moros".to_owned()]),
        constraint_section,
    };
    let message = build_system_message(&input);
    let base = build_system_message(&SystemPromptInput::default());
    assert!(message.starts_with(&format!("{base}\n\n## Plan mode\n")));

    let positions: Vec<usize> = [
        "## Plan mode",
        "## Spec mode",
        "## Tools",
        "## MCP Server",
        "## Skills",
        "## Memory",
        "## Workspace",
        "## Constraint",
    ]
    .into_iter()
    .map(|heading| {
        message
            .find(&format!("\n\n{heading}"))
            .unwrap_or_else(|| panic!("missing appended section: {heading}"))
    })
    .collect();
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(message.contains("\n\n## Tools\n- read: Read a project file.\n\n## MCP Server\n- github_search: Search repositories."));
    assert!(message.contains("\n\n## Workspace\nRoot: E:/Projects/Moros\n\n## Constraint\n"));
    assert!(message.contains("- From AGENTS.md in the project root:"));
    assert_eq!(
        build_system_message(&SystemPromptInput {
            plan: true,
            ..SystemPromptInput::default()
        }),
        format!(
            "{base}\n\n## Plan mode\nPlan mode is active. This turn is read-only: inspect the workspace, but do not edit files or run mutating commands. Shell commands are blocked in this mode — do not try bash or powershell. Explore with the read, glob, and grep tools instead. Submit the complete plan with the plan tool, covering the goal, steps, files, risks, and how you will verify."
        )
    );
}

#[test]
fn workspace_section_handles_single_multi_and_override_directories() {
    let base = build_system_message(&SystemPromptInput::default());

    let single = build_system_message(&SystemPromptInput {
        working_directory: Some("E:\\Projects\\Moros".to_owned()),
        ..SystemPromptInput::default()
    });
    assert_eq!(
        single,
        format!("{base}\n\n## Workspace\nRoot: E:/Projects/Moros")
    );

    let multiple = build_system_message(&SystemPromptInput {
        working_directory: Some("E:\\ignored".to_owned()),
        working_directories: Some(vec![
            "E:\\one".to_owned(),
            String::new(),
            "C:\\two\\nested".to_owned(),
        ]),
        ..SystemPromptInput::default()
    });
    assert_eq!(
        multiple,
        format!("{base}\n\n## Workspace\nRoots:\n- E:/one\n- C:/two/nested")
    );
    assert!(!multiple.contains("ignored"));

    let empty_override = build_system_message(&SystemPromptInput {
        working_directory: Some("E:\\ignored".to_owned()),
        working_directories: Some(Vec::new()),
        ..SystemPromptInput::default()
    });
    assert_eq!(empty_override, base);

    let empty_single = build_system_message(&SystemPromptInput {
        working_directory: Some(String::new()),
        ..SystemPromptInput::default()
    });
    assert_eq!(empty_single, base);
}

#[test]
fn empty_optional_sections_are_omitted() {
    let base = build_system_message(&SystemPromptInput::default());
    let message = build_system_message(&SystemPromptInput {
        skills_section: Some(String::new()),
        memory_section: Some(String::new()),
        constraint_section: Some(String::new()),
        ..SystemPromptInput::default()
    });
    assert_eq!(message, base);
}

#[test]
fn review_instruction_is_the_single_source_of_review_text() {
    assert_eq!(
        REVIEW_INSTRUCTION,
        concat!(
            "You are running a read-only review. Inspect the workspace with the read tools; make no edits and run no mutating commands. ",
            "Report only defects you can tie to specific code: severity, file and line, the concrete failure, and the smallest fix. ",
            "Do not report style preferences or speculative concerns. If the evidence is incomplete, say what is missing. Be concise."
        )
    );
}
