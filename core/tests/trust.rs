use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use tempfile::tempdir;

use moros_core::config::AppConfig;
use moros_core::session::normalize_project_root;
use moros_core::trust::{
    WorkspaceTrustResources, requires_workspace_trust, resolve_workspace_trust,
    resolve_workspace_trust_for_roots, stored_trust_decision, trust_prompt_skill_files,
    workspace_trust_resources,
};

fn config_with(trusts: Option<BTreeMap<String, bool>>) -> AppConfig {
    AppConfig {
        trusts,
        ..AppConfig::default()
    }
}

fn trust_key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn write_agents(root: &Path) {
    std::fs::create_dir_all(root).unwrap();
    std::fs::write(root.join("AGENTS.md"), "# agents\n").unwrap();
}

#[tokio::test]
async fn workspace_resources_detect_each_entry() {
    let temp = tempdir().unwrap();
    let base = temp.path();

    let empty = base.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    assert_eq!(
        workspace_trust_resources(&empty).await,
        WorkspaceTrustResources::default()
    );
    assert!(!requires_workspace_trust(&empty).await);

    let with_config = base.join("with-config");
    std::fs::create_dir_all(with_config.join(".moros")).unwrap();
    std::fs::write(with_config.join(".moros").join("project.toml"), "").unwrap();
    let resources = workspace_trust_resources(&with_config).await;
    assert_eq!(
        resources.project_config,
        Some(with_config.join(".moros").join("project.toml"))
    );
    assert_eq!(resources.skills_directory, None);
    assert_eq!(resources.agents_file, None);
    assert!(requires_workspace_trust(&with_config).await);

    let with_skills = base.join("with-skills");
    std::fs::create_dir_all(with_skills.join(".moros").join("skills")).unwrap();
    let resources = workspace_trust_resources(&with_skills).await;
    assert_eq!(resources.project_config, None);
    assert_eq!(
        resources.skills_directory,
        Some(with_skills.join(".moros").join("skills"))
    );
    assert_eq!(resources.agents_file, None);
    assert!(requires_workspace_trust(&with_skills).await);

    let with_agents = base.join("with-agents");
    write_agents(&with_agents);
    let resources = workspace_trust_resources(&with_agents).await;
    assert_eq!(resources.project_config, None);
    assert_eq!(resources.skills_directory, None);
    assert_eq!(resources.agents_file, Some(with_agents.join("AGENTS.md")));
    assert!(requires_workspace_trust(&with_agents).await);

    let with_all = base.join("with-all");
    std::fs::create_dir_all(with_all.join(".moros").join("skills")).unwrap();
    std::fs::write(with_all.join(".moros").join("project.toml"), "").unwrap();
    write_agents(&with_all);
    assert_eq!(
        workspace_trust_resources(&with_all).await,
        WorkspaceTrustResources {
            project_config: Some(with_all.join(".moros").join("project.toml")),
            skills_directory: Some(with_all.join(".moros").join("skills")),
            agents_file: Some(with_all.join("AGENTS.md")),
        }
    );
    assert!(requires_workspace_trust(&with_all).await);
}

#[tokio::test]
async fn resolve_trust_precedence_and_ancestor_inheritance() {
    let temp = tempdir().unwrap();
    let base = temp.path();
    let root = base.join("project");
    let child = root.join("packages").join("app");
    write_agents(&child);
    let empty = base.join("empty");
    std::fs::create_dir_all(&empty).unwrap();

    assert_eq!(
        resolve_workspace_trust(&config_with(None), &child, None).await,
        None
    );
    assert_eq!(
        resolve_workspace_trust(&config_with(None), &empty, None).await,
        Some(true)
    );

    let trusted_parent = config_with(Some(BTreeMap::from([(trust_key(&root), true)])));
    assert_eq!(stored_trust_decision(&trusted_parent, &child), Some(true));
    assert_eq!(
        resolve_workspace_trust(&trusted_parent, &child, None).await,
        Some(true)
    );
    assert_eq!(
        resolve_workspace_trust(&trusted_parent, &empty, None).await,
        Some(true)
    );

    let untrusted_parent = config_with(Some(BTreeMap::from([(trust_key(&root), false)])));
    assert_eq!(
        resolve_workspace_trust(&untrusted_parent, &child, None).await,
        Some(false)
    );

    let session = HashSet::from([normalize_project_root(&child)]);
    assert_eq!(
        resolve_workspace_trust(&untrusted_parent, &child, Some(&session)).await,
        Some(true)
    );

    let sibling = base.join("project-other").join("deep");
    write_agents(&sibling);
    assert_eq!(
        resolve_workspace_trust(&trusted_parent, &sibling, None).await,
        None
    );

    let messy_key = root
        .join(".")
        .join("packages")
        .join("..")
        .to_string_lossy()
        .into_owned();
    let messy_config = config_with(Some(BTreeMap::from([(messy_key, false)])));
    assert_eq!(
        resolve_workspace_trust(&messy_config, &child, None).await,
        Some(false)
    );

    #[cfg(windows)]
    {
        let upper_key = trust_key(&root).to_uppercase();
        let upper_config = config_with(Some(BTreeMap::from([(upper_key, true)])));
        assert_eq!(
            resolve_workspace_trust(&upper_config, &child, None).await,
            Some(true)
        );
    }
}

#[tokio::test]
async fn resolve_for_roots_aggregates_false_null_and_true() {
    let temp = tempdir().unwrap();
    let base = temp.path();
    let root_a = base.join("a");
    let root_b = base.join("b");
    let root_c = base.join("c");
    write_agents(&root_a);
    write_agents(&root_b);
    std::fs::create_dir_all(&root_c).unwrap();

    let trusted_b = config_with(Some(BTreeMap::from([(trust_key(&root_b), true)])));
    assert_eq!(
        resolve_workspace_trust_for_roots(&trusted_b, &[root_a.clone(), root_b.clone()], None)
            .await,
        None
    );

    let false_a = config_with(Some(BTreeMap::from([
        (trust_key(&root_a), false),
        (trust_key(&root_b), true),
    ])));
    assert_eq!(
        resolve_workspace_trust_for_roots(&false_a, &[root_b.clone(), root_a.clone()], None).await,
        Some(false)
    );

    let session = HashSet::from([normalize_project_root(&root_a)]);
    assert_eq!(
        resolve_workspace_trust_for_roots(
            &false_a,
            &[root_a.clone(), root_b.clone()],
            Some(&session)
        )
        .await,
        Some(true)
    );

    let empty_roots: Vec<PathBuf> = Vec::new();
    assert_eq!(
        resolve_workspace_trust_for_roots(&trusted_b, &empty_roots, None).await,
        Some(true)
    );

    assert_eq!(
        resolve_workspace_trust_for_roots(&trusted_b, &[root_a.clone(), root_c.clone()], None)
            .await,
        None
    );
    assert_eq!(
        resolve_workspace_trust_for_roots(&trusted_b, &[root_b, root_c], None).await,
        Some(true)
    );
}

#[tokio::test]
async fn trust_prompt_skill_files_lists_only_top_level_skill_md_sorted() {
    let temp = tempdir().unwrap();
    let skills = temp.path().join("skills");
    std::fs::create_dir_all(skills.join("b-skill")).unwrap();
    std::fs::create_dir_all(skills.join("a-skill")).unwrap();
    std::fs::create_dir_all(skills.join("empty")).unwrap();
    std::fs::create_dir_all(skills.join("nested").join("deep")).unwrap();
    std::fs::write(skills.join("b-skill").join("SKILL.md"), "b\n").unwrap();
    std::fs::write(skills.join("a-skill").join("SKILL.md"), "a\n").unwrap();
    std::fs::write(
        skills.join("nested").join("deep").join("SKILL.md"),
        "deep\n",
    )
    .unwrap();

    assert_eq!(
        trust_prompt_skill_files(&skills).await,
        vec![
            skills.join("a-skill").join("SKILL.md"),
            skills.join("b-skill").join("SKILL.md"),
        ]
    );
    assert!(
        trust_prompt_skill_files(&temp.path().join("missing"))
            .await
            .is_empty()
    );
}
