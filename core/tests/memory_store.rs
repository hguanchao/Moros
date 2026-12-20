use std::fs;
use std::path::Path;
use std::sync::Arc;

use moros_core::memory::{
    FileMemoryStore, MemoryEntry, MemoryStore, MemoryType, MemoryUpdateInput, MemoryWriteInput,
};
use moros_core::session::project_dir_name;

fn write_input(
    memory_type: MemoryType,
    title: &str,
    summary: &str,
    body: &str,
) -> MemoryWriteInput {
    MemoryWriteInput {
        id: None,
        memory_type,
        title: title.to_owned(),
        summary: summary.to_owned(),
        body: body.to_owned(),
        related: None,
    }
}

fn topic_file(directory: &Path, id: &str, title: &str, summary: &str, body: &str, updated: &str) {
    fs::create_dir_all(directory.join("topics")).unwrap();
    let content = format!(
        "---\nid: {id}\ntype: project\nsummary: {summary}\nupdated: {updated}\n---\n\n# {title}\n\n## Current\n{body}\n\n## History\n\n## Related\n"
    );
    fs::write(directory.join("topics").join(format!("{id}.md")), content).unwrap();
}

#[tokio::test]
async fn writes_updates_searches_and_soft_deletes_with_consistent_index() {
    let home = tempfile::tempdir().unwrap();
    let storage_project = tempfile::tempdir().unwrap();
    let project_root = storage_project
        .path()
        .join("project")
        .to_string_lossy()
        .into_owned();
    let store = FileMemoryStore::new(home.path());

    let expected_directory = home
        .path()
        .join(".moros")
        .join("memory")
        .join(project_dir_name(Path::new(&project_root)));
    assert_eq!(store.directory(&project_root), expected_directory);
    assert!(store.list(&project_root).await.unwrap().is_empty());

    let entry = store
        .write(
            &project_root,
            write_input(
                MemoryType::User,
                "包管理器",
                "偏好 pnpm",
                "始终使用 pnpm，不要使用 npm。",
            ),
        )
        .await
        .unwrap();
    assert_eq!(entry.id, "包管理器");
    assert!(entry.history.is_empty());
    assert!(entry.related.is_empty());
    assert_eq!(entry.updated_at.len(), 24);
    assert!(entry.updated_at.ends_with('Z'));
    assert!(entry.updated_at.contains('T'));
    assert!(entry.updated_at.contains('.'));

    let topics_directory = expected_directory.join("topics");
    assert!(topics_directory.join("包管理器.md").is_file());
    assert_eq!(
        fs::read_to_string(expected_directory.join("MEMORY.md")).unwrap(),
        "# Memory Index\n- [user] 包管理器 — 偏好 pnpm (包管理器)\n"
    );
    assert_eq!(
        store.list(&project_root).await.unwrap(),
        vec![entry.clone()]
    );
    assert_eq!(
        store.search(&project_root, "PNPM", 8).await.unwrap()[0].id,
        "包管理器"
    );
    assert_eq!(
        store.search(&project_root, "  pnpm  ", 8).await.unwrap()[0].id,
        "包管理器"
    );
    assert!(
        store
            .search(&project_root, "", 8)
            .await
            .unwrap()
            .iter()
            .any(|item| item.id == "包管理器")
    );
    assert!(
        store
            .search(&project_root, "missing", 8)
            .await
            .unwrap()
            .is_empty()
    );

    assert_eq!(store.get_last_seq(&project_root).await.unwrap(), 0);
    store.set_last_seq(&project_root, 7).await.unwrap();
    assert_eq!(store.get_last_seq(&project_root).await.unwrap(), 7);
    assert_eq!(
        fs::read_to_string(expected_directory.join("state.json")).unwrap(),
        "{\n  \"lastSeq\": 7\n}\n"
    );

    let updated = store
        .update(
            &project_root,
            &entry.id,
            MemoryUpdateInput {
                summary: Some("仅用 pnpm".to_owned()),
                body: Some("测试通过。".to_owned()),
                ..MemoryUpdateInput::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.summary, "仅用 pnpm");
    assert_eq!(updated.body, "测试通过。");
    assert_eq!(updated.title, "包管理器");
    assert_eq!(updated.memory_type, MemoryType::User);
    assert_eq!(
        updated.history,
        vec![format!("偏好 pnpm ({})", entry.updated_at)]
    );
    assert_eq!(store.read(&project_root, &entry.id).await.unwrap(), updated);
    let index = fs::read_to_string(expected_directory.join("MEMORY.md")).unwrap();
    assert_eq!(
        index,
        "# Memory Index\n- [user] 包管理器 — 仅用 pnpm (包管理器)\n"
    );

    store.forget(&project_root, &entry.id).await.unwrap();
    assert!(store.list(&project_root).await.unwrap().is_empty());
    assert_eq!(
        fs::read_to_string(expected_directory.join("MEMORY.md")).unwrap(),
        "# Memory Index\n"
    );
    assert!(store.read(&project_root, &entry.id).await.is_err());
    assert!(!topics_directory.join("包管理器.md").exists());
    let trash_files: Vec<_> = fs::read_dir(expected_directory.join(".trash"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(trash_files.len(), 1);
    assert!(trash_files[0].ends_with("-包管理器.md"));
    let trashed =
        fs::read_to_string(expected_directory.join(".trash").join(&trash_files[0])).unwrap();
    assert!(trashed.contains("id: 包管理器"));
    assert!(trashed.contains("summary: 仅用 pnpm"));
    assert!(trashed.contains("## History\n- 偏好 pnpm ("));
}

#[tokio::test]
async fn rejects_duplicates_and_redacts_clips_fields() {
    let home = tempfile::tempdir().unwrap();
    let store = FileMemoryStore::new(home.path());
    let project_root = home.path().join("project").to_string_lossy().into_owned();

    let entry = store
        .write(
            &project_root,
            MemoryWriteInput {
                id: None,
                memory_type: MemoryType::Project,
                title: "部署细节".to_owned(),
                summary: "API_KEY=secret123".to_owned(),
                body: "token=abcdefghijklmnop".to_owned(),
                related: Some(vec!["sk-abcdefghijklmnop".to_owned()]),
            },
        )
        .await
        .unwrap();
    assert_eq!(entry.summary, "API_KEY=***");
    assert_eq!(entry.body, "token=***");
    assert_eq!(entry.related, vec!["***".to_owned()]);

    let duplicate = store
        .write(
            &project_root,
            write_input(MemoryType::Project, "部署细节", "changed", "changed"),
        )
        .await
        .unwrap_err();
    assert_eq!(
        duplicate,
        "Memory 部署细节 already exists; use update_memory"
    );
    assert_eq!(
        store.read(&project_root, "部署细节").await.unwrap().summary,
        "API_KEY=***"
    );

    let mut clipped_input = write_input(
        MemoryType::Project,
        &"t".repeat(121),
        &"s".repeat(241),
        &"b".repeat(8_193),
    );
    clipped_input.id = Some("clipped".to_owned());
    clipped_input.related = Some(vec!["r".repeat(241); 21]);
    let clipped = store.write(&project_root, clipped_input).await.unwrap();
    assert_eq!(clipped.id, "clipped");
    assert_eq!(clipped.title.chars().count(), 120);
    assert!(clipped.title.starts_with(&"t".repeat(119)));
    assert!(clipped.title.ends_with('…'));
    assert_eq!(clipped.summary.chars().count(), 240);
    assert!(clipped.summary.ends_with('…'));
    assert_eq!(clipped.body.chars().count(), 8_192);
    assert!(clipped.body.ends_with('…'));
    assert_eq!(clipped.related.len(), 20);
    assert_eq!(clipped.related[0].chars().count(), 240);
    assert!(clipped.related[0].ends_with('…'));

    let updated = store
        .update(
            &project_root,
            "部署细节",
            MemoryUpdateInput {
                summary: Some("secret = new-value".to_owned()),
                related: Some(vec!["a".to_owned()]),
                ..MemoryUpdateInput::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.summary, "secret=***");
    assert_eq!(updated.related, vec!["a".to_owned()]);
    assert_eq!(updated.body, "token=***");

    for index in 0..10 {
        store
            .update(
                &project_root,
                "部署细节",
                MemoryUpdateInput {
                    summary: Some(format!("summary {index}")),
                    ..MemoryUpdateInput::default()
                },
            )
            .await
            .unwrap();
    }
    let final_entry = store.read(&project_root, "部署细节").await.unwrap();
    assert_eq!(final_entry.history.len(), 8);
    assert!(final_entry.history[0].starts_with("summary 8 ("));
}

#[tokio::test]
async fn derives_slugged_ids_and_guards_paths() {
    let home = tempfile::tempdir().unwrap();
    let store = FileMemoryStore::new(home.path());
    let project_root = home.path().join("project").to_string_lossy().into_owned();

    let mut input = write_input(MemoryType::Project, "Whatever", "s", "b");
    input.id = Some("Deploy Notes!".to_owned());
    let slugged = store.write(&project_root, input).await.unwrap();
    assert_eq!(slugged.id, "deploy-notes");

    let mut input = write_input(MemoryType::Project, "Ops Runbook!", "s", "b");
    input.id = Some(String::new());
    let from_title = store.write(&project_root, input).await.unwrap();
    assert_eq!(from_title.id, "ops-runbook");

    let mut input = write_input(MemoryType::Project, "Fallback Title", "s", "b");
    input.id = Some("!!!".to_owned());
    let generated = store.write(&project_root, input).await.unwrap();
    assert!(generated.id.starts_with("memory-"));
    assert_eq!(generated.id.len(), 15);

    let traversal = "///.. 非法 id";
    assert_eq!(
        store.read(&project_root, "../escape").await.unwrap_err(),
        "Invalid memory id"
    );
    assert_eq!(
        store
            .update(&project_root, "../escape", MemoryUpdateInput::default())
            .await
            .unwrap_err(),
        "Invalid memory id"
    );
    assert_eq!(
        store.forget(&project_root, "../escape").await.unwrap_err(),
        "Invalid memory id"
    );
    assert_eq!(
        store.read(&project_root, "foo bar").await.unwrap_err(),
        "Invalid memory id"
    );
    assert_eq!(
        store.read(&project_root, traversal).await.unwrap_err(),
        "Invalid memory id"
    );

    let mut input = write_input(MemoryType::Project, "Safe", "s", "b");
    input.id = Some("../escape".to_owned());
    let escaped = store.write(&project_root, input).await.unwrap();
    assert_eq!(escaped.id, "escape");
    let parent = store.directory(&project_root);
    assert!(parent.join("topics").join("escape.md").is_file());
    assert!(!parent.parent().unwrap().join("escape.md").exists());
}

#[tokio::test]
async fn search_scores_fields_and_breaks_ties_by_updated_at() {
    let home = tempfile::tempdir().unwrap();
    let store = FileMemoryStore::new(home.path());
    let project_root = home.path().join("project").to_string_lossy().into_owned();
    let directory = store.directory(&project_root);

    topic_file(
        &directory,
        "a",
        "Needle A",
        "none",
        "none",
        "2026-01-01T00:00:00.000Z",
    );
    topic_file(
        &directory,
        "b",
        "Other B",
        "needle summary",
        "none",
        "2026-01-03T00:00:00.000Z",
    );
    topic_file(
        &directory,
        "c",
        "Other C",
        "none",
        "contains needle body",
        "2026-01-02T00:00:00.000Z",
    );
    topic_file(
        &directory,
        "d",
        "Other D",
        "needle summary",
        "none",
        "2026-01-05T00:00:00.000Z",
    );
    topic_file(
        &directory,
        "e",
        "Other E",
        "needle summary",
        "none",
        "2026-01-04T00:00:00.000Z",
    );
    fs::write(
        directory.join("topics").join("f.md"),
        "---\ntype: weird\n---\n# F\n",
    )
    .unwrap();

    let ids = |entries: Vec<MemoryEntry>| -> Vec<String> {
        entries.into_iter().map(|entry| entry.id).collect()
    };
    assert_eq!(
        ids(store.search(&project_root, "  NEEDLE ", 10).await.unwrap()),
        vec!["a", "d", "e", "b", "c"]
    );
    assert_eq!(
        ids(store.search(&project_root, "needle", 2).await.unwrap()),
        vec!["a", "d"]
    );
    assert!(
        store
            .search(&project_root, "needle", 0)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        ids(store.search(&project_root, "   ", 3).await.unwrap()),
        vec!["a", "b", "c"]
    );

    let fallback = store.read(&project_root, "f").await.unwrap();
    assert_eq!(fallback.memory_type, MemoryType::Project);
    assert_eq!(fallback.title, "F");
    assert_eq!(fallback.summary, "");
    assert_eq!(fallback.updated_at, "1970-01-01T00:00:00.000Z");

    fs::write(directory.join("topics").join("g.md"), "broken").unwrap();
    assert_eq!(
        store.list(&project_root).await.unwrap_err(),
        "Invalid memory file: g"
    );
    assert_eq!(
        store.read(&project_root, "g").await.unwrap_err(),
        "Invalid memory file: g"
    );
}

#[tokio::test]
async fn handles_invalid_state_and_lossy_topic_utf8() {
    let home = tempfile::tempdir().unwrap();
    let store = FileMemoryStore::new(home.path());
    let project_root = home.path().join("project").to_string_lossy().into_owned();
    let directory = store.directory(&project_root);

    assert_eq!(store.get_last_seq(&project_root).await.unwrap(), 0);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("state.json"), "not json").unwrap();
    assert!(store.get_last_seq(&project_root).await.is_err());
    fs::write(directory.join("state.json"), r#"{"lastSeq":"x"}"#).unwrap();
    assert_eq!(store.get_last_seq(&project_root).await.unwrap(), 0);
    fs::write(directory.join("state.json"), r#"{"lastSeq":-3}"#).unwrap();
    assert_eq!(store.get_last_seq(&project_root).await.unwrap(), 0);
    fs::write(directory.join("state.json"), r#"{"lastSeq":12}"#).unwrap();
    assert_eq!(store.get_last_seq(&project_root).await.unwrap(), 12);

    fs::create_dir_all(directory.join("topics")).unwrap();
    fs::write(
        directory.join("topics").join("lossy.md"),
        b"---\nsummary: ok\xff\n---\n\n# Lossy\n",
    )
    .unwrap();
    let lossy = store.read(&project_root, "lossy").await.unwrap();
    assert_eq!(lossy.summary, "ok\u{FFFD}");
}

#[tokio::test]
async fn trait_object_delegates_all_store_operations() {
    let home = tempfile::tempdir().unwrap();
    let store: Arc<dyn MemoryStore> = Arc::new(FileMemoryStore::new(home.path()));
    let project_root = home.path().join("project").to_string_lossy().into_owned();

    let entry = store
        .write(
            &project_root,
            write_input(MemoryType::Reference, "Docs", "API docs", "Read the guide."),
        )
        .await
        .unwrap();
    assert_eq!(store.read(&project_root, "docs").await.unwrap(), entry);
    assert_eq!(
        store.search(&project_root, "guide", 8).await.unwrap()[0].id,
        "docs"
    );
    let updated = store
        .update(
            &project_root,
            "docs",
            MemoryUpdateInput {
                summary: Some("Updated docs".to_owned()),
                ..MemoryUpdateInput::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.summary, "Updated docs");
    store.forget(&project_root, "docs").await.unwrap();
    assert!(store.read(&project_root, "docs").await.is_err());
}
