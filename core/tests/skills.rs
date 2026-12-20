use std::fs;
use std::path::Path;

use tempfile::tempdir;

use moros_core::skills::{
    ListSkillsOptions, SkillDraft, SkillScope, SkillSummary, create_user_skill, delete_user_skill,
    import_skill_from_folder, list_skills, project_skills_directory, read_skill_body,
    read_skill_document, scan_skills, update_user_skill, user_skill_directories,
    user_skills_directory,
};

const INVALID_NAME_MESSAGE: &str =
    "技能名只能使用小写字母、数字和连字符（kebab-case，最长 64 字符）";
const OUTSIDE_USER_SKILLS_MESSAGE: &str = "只能操作用户技能目录 ~/.moros/skills 内的技能";

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn write_skill(directory: &Path, content: &str) {
    write_file(&directory.join("SKILL.md"), content);
}

fn draft(description: &str, body: &str) -> SkillDraft {
    SkillDraft {
        description: description.to_owned(),
        body: body.to_owned(),
    }
}

fn names(skills: &[SkillSummary]) -> Vec<&str> {
    skills.iter().map(|skill| skill.name.as_str()).collect()
}

#[tokio::test]
async fn scans_user_skill_directories_sorted_and_ignores_invalid_entries() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    write_skill(
        &home.join(".moros").join("skills").join("zeta"),
        "---\nname: zeta-skill\ndescription: \"  Moros 技能  \"\n---\nbody\n",
    );
    write_skill(
        &home.join(".agents").join("skills").join("alpha"),
        "---\ndescription: agents\n---\n",
    );
    write_skill(
        &home.join(".codex").join("skills").join("beta"),
        "---\nname: beta-skill\ndescription: codex\n---\n",
    );
    write_skill(
        &home.join(".claude").join("skills").join("gamma"),
        "---\nname: gamma-skill\ndescription: claude\n---\n",
    );
    write_skill(
        &home.join(".moros").join("skills").join(".hidden"),
        "---\nname: hidden\ndescription: hidden\n---\n",
    );
    write_file(
        &home
            .join(".moros")
            .join("skills")
            .join("no-manifest")
            .join("readme.md"),
        "no manifest\n",
    );
    write_file(
        &home.join(".moros").join("skills").join("loose-file.md"),
        "loose\n",
    );

    let expected_directories = vec![
        home.join(".moros").join("skills"),
        home.join(".agents").join("skills"),
        home.join(".codex").join("skills"),
        home.join(".claude").join("skills"),
    ];
    assert_eq!(user_skill_directories(&home), expected_directories);
    assert_eq!(
        user_skills_directory(&home),
        home.join(".moros").join("skills")
    );

    let options = ListSkillsOptions {
        home_dir: home.clone(),
        ..ListSkillsOptions::default()
    };
    let skills = list_skills(&options).await;
    assert_eq!(
        names(&skills),
        vec!["alpha", "beta-skill", "gamma-skill", "zeta-skill"]
    );
    assert!(skills.iter().all(|skill| skill.scope == SkillScope::User));
    assert_eq!(skills[0].description, "agents");
    assert_eq!(
        skills[0].path,
        home.join(".agents")
            .join("skills")
            .join("alpha")
            .join("SKILL.md")
    );
    assert_eq!(skills[3].description, "Moros 技能");
}

#[tokio::test]
async fn scan_skills_does_not_recurse() {
    let temp = tempdir().unwrap();
    let skills_root = temp.path().join("skills");
    write_skill(
        &skills_root.join("one"),
        "---\nname: one\ndescription: first\n---\n",
    );
    write_skill(
        &skills_root.join("container").join("deep"),
        "---\nname: deep\ndescription: nested\n---\n",
    );
    write_file(
        &skills_root.join("plain").join("SKILL.md"),
        "no frontmatter\n",
    );
    write_file(
        &skills_root.join("plain").join("nested").join("SKILL.md"),
        "nested\n",
    );

    let scanned = scan_skills(&skills_root, SkillScope::User).await;
    assert_eq!(names(&scanned), vec!["one", "plain"]);
    assert!(
        scan_skills(&temp.path().join("missing"), SkillScope::User)
            .await
            .is_empty()
    );

    let messy_project = temp.path().join("project").join(".").join("sub").join("..");
    assert_eq!(
        project_skills_directory(&messy_project),
        temp.path().join("project").join(".moros").join("skills")
    );
}

#[tokio::test]
async fn lists_project_skills_only_when_trusted_and_dedupes_roots() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    write_skill(
        &home.join(".moros").join("skills").join("user-skill"),
        "---\nname: user-skill\ndescription: user\n---\n",
    );
    let project_root = temp.path().join("project");
    write_skill(
        &project_root.join(".moros").join("skills").join("proj-a"),
        "---\nname: project-skill\ndescription: project\n---\n",
    );
    let extra_root = temp.path().join("root2");
    write_skill(
        &extra_root.join(".moros").join("skills").join("root2-b"),
        "---\nname: root2-skill\ndescription: extra\n---\n",
    );

    let untrusted = ListSkillsOptions {
        home_dir: home.clone(),
        project_root: Some(project_root.clone()),
        roots: vec![extra_root.clone()],
        trusted: false,
    };
    assert_eq!(names(&list_skills(&untrusted).await), vec!["user-skill"]);

    let trusted = ListSkillsOptions {
        home_dir: home.clone(),
        project_root: Some(project_root.clone()),
        roots: vec![
            project_root.join("."),
            extra_root.clone(),
            extra_root.clone(),
        ],
        trusted: true,
    };
    let skills = list_skills(&trusted).await;
    assert_eq!(
        names(&skills),
        vec!["project-skill", "root2-skill", "user-skill"]
    );
    let project = skills
        .iter()
        .find(|skill| skill.name == "project-skill")
        .unwrap();
    assert_eq!(project.scope, SkillScope::Project);
    assert_eq!(
        project.path,
        project_root
            .join(".moros")
            .join("skills")
            .join("proj-a")
            .join("SKILL.md")
    );
    assert_eq!(
        skills
            .iter()
            .filter(|skill| skill.name == "root2-skill")
            .count(),
        1
    );

    let only_roots = ListSkillsOptions {
        home_dir: home,
        project_root: None,
        roots: vec![extra_root],
        trusted: true,
    };
    let skills = list_skills(&only_roots).await;
    assert_eq!(names(&skills), vec!["root2-skill", "user-skill"]);
}

#[tokio::test]
async fn read_skill_body_strips_bom_frontmatter_and_falls_back_for_unclosed_or_plain() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("skills");
    let with_bom = root.join("demo").join("SKILL.md");
    write_file(
        &with_bom,
        "\u{feff}---\nname: demo\ndescription: desc\n---\n\n第一行\n第二行\n",
    );
    let summary = SkillSummary {
        name: "demo".to_owned(),
        description: "desc".to_owned(),
        scope: SkillScope::User,
        path: with_bom.clone(),
    };
    assert_eq!(
        read_skill_body(&summary).await.unwrap(),
        "\n第一行\n第二行\n"
    );
    let document = read_skill_document(&with_bom).await.unwrap();
    assert_eq!(document.name, "demo");
    assert_eq!(document.description, "desc");
    assert_eq!(document.body, "\n第一行\n第二行\n");

    let unclosed_path = root.join("unclosed").join("SKILL.md");
    let unclosed = "---\nname: raw\nbody\n";
    write_file(&unclosed_path, unclosed);
    let unclosed_summary = SkillSummary {
        name: "raw".to_owned(),
        description: String::new(),
        scope: SkillScope::User,
        path: unclosed_path,
    };
    assert_eq!(read_skill_body(&unclosed_summary).await.unwrap(), unclosed);

    let plain_path = root.join("plain").join("SKILL.md");
    let plain = "# 标题\n内容\n";
    write_file(&plain_path, plain);
    let plain_summary = SkillSummary {
        name: "plain".to_owned(),
        description: String::new(),
        scope: SkillScope::User,
        path: plain_path,
    };
    assert_eq!(read_skill_body(&plain_summary).await.unwrap(), plain);
}

#[tokio::test]
async fn read_skill_body_and_document_errors_on_size_limit_and_missing() {
    let temp = tempdir().unwrap();
    let big_path = temp.path().join("big").join("SKILL.md");
    write_file(&big_path, &"a".repeat(64 * 1024 + 1));

    let summary = SkillSummary {
        name: "big-skill".to_owned(),
        description: String::new(),
        scope: SkillScope::User,
        path: big_path.clone(),
    };
    assert_eq!(
        read_skill_body(&summary).await.unwrap_err(),
        "SKILL.md 超过 64 KB: big-skill"
    );
    assert_eq!(
        read_skill_document(&big_path).await.unwrap_err(),
        format!("SKILL.md 超过 64 KB: {}", big_path.to_string_lossy())
    );

    let boundary_path = temp.path().join("boundary").join("SKILL.md");
    let content = "a".repeat(64 * 1024);
    write_file(&boundary_path, &content);
    assert_eq!(
        read_skill_document(&boundary_path).await.unwrap().body,
        content
    );

    assert!(
        read_skill_document(&temp.path().join("missing").join("SKILL.md"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn read_skill_document_parses_quoted_frontmatter_and_crlf() {
    let temp = tempdir().unwrap();
    let path = temp.path().join("crlf").join("SKILL.md");
    write_file(
        &path,
        "---\r\nname: \"  crlf-skill  \"\r\ndescription: \"line1\\nline2 \\\"quoted\\\"\"\r\n---\r\n\r\n第一行\r\n第二行\r\n",
    );
    let document = read_skill_document(&path).await.unwrap();
    assert_eq!(document.name, "crlf-skill");
    assert_eq!(document.description, "line1\nline2 \"quoted\"");
    assert_eq!(document.body, "\n第一行\n第二行\n");

    let single = temp.path().join("single").join("SKILL.md");
    write_file(
        &single,
        "---\nname: single\ndescription: 'single: value'\n---\nbody",
    );
    let document = read_skill_document(&single).await.unwrap();
    assert_eq!(document.description, "single: value");
    assert_eq!(document.body, "body");
}

#[tokio::test]
async fn creates_reads_updates_and_deletes_user_skill() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let created = create_user_skill(&home, "demo", &draft("  说明  ", "初始正文\n"))
        .await
        .unwrap();
    assert_eq!(created.name, "demo");
    assert_eq!(created.description, "说明");
    assert_eq!(created.scope, SkillScope::User);
    let skill_path = home
        .join(".moros")
        .join("skills")
        .join("demo")
        .join("SKILL.md");
    assert_eq!(created.path, skill_path);
    assert!(skill_path.exists());

    let document = read_skill_document(&created.path).await.unwrap();
    assert_eq!(document.name, "demo");
    assert_eq!(document.description, "说明");
    assert_eq!(document.body, "初始正文\n");

    let options = ListSkillsOptions {
        home_dir: home.clone(),
        ..ListSkillsOptions::default()
    };
    let skills = list_skills(&options).await;
    assert_eq!(names(&skills), vec!["demo"]);
    assert_eq!(skills[0].description, "说明");

    let updated = update_user_skill(&home, &created.path, &draft("更新后", "新正文"))
        .await
        .unwrap();
    assert_eq!(updated.name, "demo");
    assert_eq!(updated.description, "更新后");
    assert_eq!(updated.path, created.path);
    let document = read_skill_document(&created.path).await.unwrap();
    assert_eq!(document.description, "更新后");
    assert_eq!(document.body, "新正文");

    delete_user_skill(&home, &created.path).await.unwrap();
    assert!(!home.join(".moros").join("skills").join("demo").exists());
    assert!(user_skills_directory(&home).exists());
    delete_user_skill(&home, &created.path).await.unwrap();
}

#[tokio::test]
async fn rejects_invalid_or_duplicate_skill_names() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    for invalid in ["Bad_Name", "-bad", "bad-", "bad--name"] {
        assert_eq!(
            create_user_skill(&home, invalid, &draft("d", "b")).await,
            Err(INVALID_NAME_MESSAGE.to_owned())
        );
    }
    assert!(!user_skills_directory(&home).exists());

    create_user_skill(&home, "demo", &draft("first", "body"))
        .await
        .unwrap();
    assert_eq!(
        create_user_skill(&home, "demo", &draft("second", "body")).await,
        Err("技能 demo 已存在".to_owned())
    );
    let document = read_skill_document(
        &home
            .join(".moros")
            .join("skills")
            .join("demo")
            .join("SKILL.md"),
    )
    .await
    .unwrap();
    assert_eq!(document.description, "first");
}

#[tokio::test]
async fn refuses_updates_and_deletes_outside_user_skills_and_root_delete() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    fs::create_dir_all(user_skills_directory(&home)).unwrap();
    let outside = temp.path().join("outside").join("SKILL.md");
    write_file(&outside, "---\nname: outside\ndescription: old\n---\nold\n");
    let outside_before = fs::read_to_string(&outside).unwrap();

    assert_eq!(
        update_user_skill(&home, &outside, &draft("new", "new")).await,
        Err(OUTSIDE_USER_SKILLS_MESSAGE.to_owned())
    );
    assert_eq!(fs::read_to_string(&outside).unwrap(), outside_before);
    assert_eq!(
        delete_user_skill(&home, &outside).await,
        Err(OUTSIDE_USER_SKILLS_MESSAGE.to_owned())
    );
    assert!(outside.exists());

    assert_eq!(
        delete_user_skill(&home, &user_skills_directory(&home).join("SKILL.md")).await,
        Err("拒绝删除技能根目录".to_owned())
    );
    assert!(user_skills_directory(&home).exists());

    let traversal = home
        .join(".moros")
        .join("skills")
        .join("..")
        .join("outside")
        .join("SKILL.md");
    assert_eq!(
        delete_user_skill(&home, &traversal).await,
        Err(OUTSIDE_USER_SKILLS_MESSAGE.to_owned())
    );
}

#[tokio::test]
async fn description_special_characters_round_trip_via_create_and_update() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let description = "含 \"双引号\"、\\ 反斜杠、\n换行 和 中文";
    let created = create_user_skill(&home, "quoted", &draft(description, "正文"))
        .await
        .unwrap();
    assert_eq!(created.description, description);
    let document = read_skill_document(&created.path).await.unwrap();
    assert_eq!(document.description, description);
    assert_eq!(document.body, "正文");

    let updated_description = "更新 \"x\" \\ y\nz";
    update_user_skill(
        &home,
        &created.path,
        &draft(updated_description, "更新正文"),
    )
    .await
    .unwrap();
    let document = read_skill_document(&created.path).await.unwrap();
    assert_eq!(document.description, updated_description);
    assert_eq!(document.body, "更新正文");
}

#[tokio::test]
async fn imports_skill_folder_with_auxiliary_files() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let source = temp.path().join("source");
    write_skill(
        &source,
        "---\nname: imported-skill\ndescription: 来自导入\n---\n导入正文\n",
    );
    write_file(&source.join("extra").join("data.txt"), "extra data");
    write_file(
        &source.join("nested").join("deep").join("file.md"),
        "deep file",
    );
    fs::create_dir_all(source.join("empty")).unwrap();

    let imported = import_skill_from_folder(&home, &source).await.unwrap();
    assert_eq!(imported.name, "imported-skill");
    assert_eq!(imported.description, "来自导入");
    assert_eq!(imported.scope, SkillScope::User);
    let target = user_skills_directory(&home).join("imported-skill");
    assert_eq!(imported.path, target.join("SKILL.md"));
    assert_eq!(
        fs::read_to_string(target.join("SKILL.md")).unwrap(),
        "---\nname: imported-skill\ndescription: 来自导入\n---\n导入正文\n"
    );
    assert_eq!(
        fs::read_to_string(target.join("extra").join("data.txt")).unwrap(),
        "extra data"
    );
    assert_eq!(
        fs::read_to_string(target.join("nested").join("deep").join("file.md")).unwrap(),
        "deep file"
    );
    assert!(target.join("empty").is_dir());

    let options = ListSkillsOptions {
        home_dir: home.clone(),
        ..ListSkillsOptions::default()
    };
    assert_eq!(names(&list_skills(&options).await), vec!["imported-skill"]);
    assert_eq!(
        import_skill_from_folder(&home, &source).await,
        Err("技能 imported-skill 已存在".to_owned())
    );
}

#[tokio::test]
async fn rejects_import_missing_invalid_manifest_and_invalid_name() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let empty = temp.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    assert_eq!(
        import_skill_from_folder(&home, &empty).await,
        Err("所选目录不含可解析的 SKILL.md".to_owned())
    );
    assert_eq!(
        import_skill_from_folder(&home, &temp.path().join("missing")).await,
        Err("所选目录不含可解析的 SKILL.md".to_owned())
    );

    let oversized = temp.path().join("oversized");
    write_file(&oversized.join("SKILL.md"), &"a".repeat(64 * 1024 + 1));
    assert_eq!(
        import_skill_from_folder(&home, &oversized).await,
        Err("所选目录不含可解析的 SKILL.md".to_owned())
    );

    let invalid = temp.path().join("invalid");
    write_skill(
        &invalid,
        "---\nname: Bad_Name\ndescription: invalid\n---\nbody\n",
    );
    assert_eq!(
        import_skill_from_folder(&home, &invalid).await,
        Err(INVALID_NAME_MESSAGE.to_owned())
    );
    assert!(!user_skills_directory(&home).join("Bad_Name").exists());
}

#[tokio::test]
async fn update_skill_without_frontmatter_name_uses_parent_directory() {
    let temp = tempdir().unwrap();
    let home = temp.path().join("home");
    let skill_path = user_skills_directory(&home)
        .join("manual-skill")
        .join("SKILL.md");
    write_file(&skill_path, "---\ndescription: old\n---\nold body\n");

    let updated = update_user_skill(&home, &skill_path, &draft("new", "new body"))
        .await
        .unwrap();
    assert_eq!(updated.name, "manual-skill");
    assert_eq!(updated.scope, SkillScope::User);
    assert_eq!(updated.path, skill_path);

    let document = read_skill_document(&skill_path).await.unwrap();
    assert_eq!(document.name, "manual-skill");
    assert_eq!(document.description, "new");
    assert_eq!(document.body, "new body");
}
