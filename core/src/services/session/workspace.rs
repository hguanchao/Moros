use super::*;

impl SessionService {
    /// 读取会话最近一个可恢复检查点（最后一条非 `Before` 快照记录）；无记录返回 `None`。
    pub async fn latest_checkpoint(
        &self,
        session: &Session,
    ) -> Result<Option<CheckpointInfo>, SessionServiceError> {
        let records = self.read_checkpoint_records(session).await?;
        Ok(records
            .into_iter()
            .rev()
            .find(|record| record.phase != SnapshotPhase::Before)
            .map(|record| checkpoint_info(record, false)))
    }

    /// 列出会话全部可恢复检查点（按事件顺序，过滤 `Before` 记录）。
    pub async fn list_checkpoints(
        &self,
        session: &Session,
    ) -> Result<Vec<CheckpointInfo>, SessionServiceError> {
        let records = self.read_checkpoint_records(session).await?;
        Ok(records
            .into_iter()
            .filter(|record| record.phase != SnapshotPhase::Before)
            .map(|record| checkpoint_info(record, true))
            .collect())
    }

    /// 回滚会话最近一次文件变更（单步回滚）；回滚会追加反向快照，可再次回滚。
    pub async fn rollback_step(
        &self,
        session: &mut Session,
        dry_run: bool,
    ) -> Result<RollbackPlan, SessionServiceError> {
        self.with_session_lease(session, false, async |current| {
            let pipeline = self.checkpoint_pipeline(current);
            pipeline
                .rollback_step(dry_run)
                .await
                .map_err(SessionServiceError::Snapshot)
        })
        .await
    }

    /// 回滚会话全部文件变更（任务级回滚）；回滚会追加反向快照，可再次回滚。
    pub async fn rollback_task(
        &self,
        session: &mut Session,
        dry_run: bool,
    ) -> Result<RollbackPlan, SessionServiceError> {
        self.with_session_lease(session, false, async |current| {
            let pipeline = self.checkpoint_pipeline(current);
            pipeline
                .rollback_task(dry_run)
                .await
                .map_err(SessionServiceError::Snapshot)
        })
        .await
    }

    /// 恢复到指定检查点：把该记录涉及文件的 `before` 状态写回，并追加反向快照与事件。
    pub async fn restore_checkpoint(
        &self,
        session: &mut Session,
        id: &str,
        dry_run: bool,
    ) -> Result<CheckpointRestore, SessionServiceError> {
        self.with_session_lease(session, false, async |current| {
            let pipeline = self.checkpoint_pipeline(current);
            pipeline
                .restore_checkpoint(id, dry_run)
                .await
                .map_err(SessionServiceError::Snapshot)
        })
        .await
    }

    /// 读取指定 `seq` 的 `file.changed` 快照内容，供端侧渲染 Diff 预览。
    /// `seq` 不存在或对应事件不是 `file.changed` 时返回 `FileChange`；快照对象缺失/损坏返回 `Snapshot`。
    pub async fn read_file_change(
        &self,
        session: &Session,
        seq: u64,
    ) -> Result<FileChangeContent, SessionServiceError> {
        let events = session.events().load().await?;
        // 事件流按连续递增 `seq` 落盘与加载，二分查找 O(log n)（不再线性扫描整条事件流）。
        let payload = events
            .binary_search_by_key(&seq, |record| record.seq)
            .ok()
            .and_then(|index| events.get(index))
            .and_then(|record| match &record.event {
                Event::FileChanged { payload } => Some(payload),
                _ => None,
            })
            .ok_or_else(|| {
                SessionServiceError::FileChange(format!("No file change event at seq {seq}"))
            })?;
        let before = match payload.before.as_deref() {
            Some(hash) => Some(
                self.snapshots
                    .get(hash)
                    .await
                    .map_err(|error| SessionServiceError::Snapshot(error.to_string()))?,
            ),
            None => None,
        };
        let after = match payload.after.as_deref() {
            Some(hash) => Some(
                self.snapshots
                    .get(hash)
                    .await
                    .map_err(|error| SessionServiceError::Snapshot(error.to_string()))?,
            ),
            None => None,
        };
        Ok(FileChangeContent {
            seq,
            path: payload.path.clone(),
            op: payload.op,
            before,
            after,
        })
    }

    /// 计算指定 `file.changed` 事件的行级 Diff；二进制/超大内容按 `line_diff` 规则降级，不抛错。
    pub async fn diff_change(
        &self,
        session: &Session,
        seq: u64,
    ) -> Result<FileChangeDiff, SessionServiceError> {
        let change = self.read_file_change(session, seq).await?;
        let before = decode_diff_text(change.before.as_deref(), None);
        let after = decode_diff_text(change.after.as_deref(), None);
        let diff = diff_lines(
            before.text.as_deref(),
            after.text.as_deref(),
            DiffOptions {
                binary: before.binary || after.binary,
                before_bytes: Some(before.bytes),
                after_bytes: Some(after.bytes),
            },
        );
        Ok(FileChangeDiff {
            seq: change.seq,
            path: change.path,
            op: change.op,
            diff,
        })
    }

    /// 会话级文件变更汇总：只读一次事件流，按路径去重取首个 `before` 与末个 `after` 计算净增删行；
    /// 单个文件快照缺失/损坏时跳过，最终内容回到原样的文件不计入。
    pub async fn change_stats(
        &self,
        session: &Session,
    ) -> Result<ChangeSummary, SessionServiceError> {
        let events = session.events().load().await?;
        let entries: Vec<FileChangeEntry> = events
            .iter()
            .filter_map(|record| match &record.event {
                Event::FileChanged { payload } => Some(FileChangeEntry {
                    path: payload.path.clone(),
                    before: payload.before.clone(),
                    after: payload.after.clone(),
                }),
                _ => None,
            })
            .collect();
        let snapshots = &self.snapshots;
        Ok(summarize_change_stats(&entries, |hash| {
            Box::pin(async move {
                snapshots
                    .get(hash)
                    .await
                    .map_err(|error| std::io::Error::other(error.to_string()))
            })
        })
        .await)
    }

    /// 手动触发生命周期 hooks；CLI 用它包住会话启动与结束。
    ///
    /// `cwd` 缺省为 `project_root`，`timestamp` 缺省为当前 UTC ISO8601（毫秒）时间戳；
    /// 钩子失败、超时或输出非法只走告警回调并忽略，不返回错误（fail-open）。
    pub async fn run_hooks(
        &self,
        event: HookEventName,
        input: HookTriggerInput,
        signal: Option<CancellationToken>,
    ) -> HookOutcome {
        let input = input.into_input(event, current_iso8601());
        self.hooks.run(event, input, signal).await
    }

    /// 校验并读取本地图片为会话附件输入；不缩放、不转码。
    ///
    /// 相对路径基于 `project_root` 解析；文件缺失、格式不支持、边长超过 2000
    /// 或体积超过 8 MiB 时返回 `ImageFile` 错误。
    pub async fn prepare_image(
        &self,
        project_root: &Path,
        path: &Path,
    ) -> Result<SessionImageInput, SessionServiceError> {
        prepare_image_file(project_root, path)
            .await
            .map_err(SessionServiceError::ImageFile)
    }

    /// 抓取网络图片并校验（仅由用户显式粘贴/拖入 URL 时调用）。
    pub async fn prepare_image_url(
        &self,
        url: &str,
    ) -> Result<SessionImageInput, SessionServiceError> {
        fetch_image_url(url)
            .await
            .map_err(SessionServiceError::ImageUrl)
    }

    /// 校验内存图片字节（粘贴/拖拽），与文件入口共用格式与尺寸规则。
    pub fn prepare_image_bytes(
        &self,
        bytes: &[u8],
    ) -> Result<SessionImageInput, SessionServiceError> {
        prepare_image_buffer(bytes).map_err(SessionServiceError::ImageFile)
    }

    /// 读取历史输入图片附件，供界面渲染对话记录。
    ///
    /// 按事件流顺序查找首个引用该附件 ID 的 `user.input` / `tool.result` 元数据，
    /// 未找到返回 `Attachment`；附件缺失或 ID 非法由 `AttachmentStore` 透传。
    pub async fn read_attachment(
        &self,
        session: &Session,
        attachment_id: &str,
    ) -> Result<AttachmentContent, SessionServiceError> {
        let events = session.events().load().await?;
        let (media_type, width, height) = events
            .iter()
            .filter_map(|record| match &record.event {
                Event::UserInput { payload } => payload.images.as_deref(),
                Event::ToolResult { payload } => payload.images.as_deref(),
                _ => None,
            })
            .find_map(|images| {
                images
                    .iter()
                    .find(|image| image.attachment_id == attachment_id)
            })
            .map(|image| (image.media_type, image.width, image.height))
            .ok_or_else(|| {
                SessionServiceError::Attachment(format!("Unknown attachment: {attachment_id}"))
            })?;
        let bytes = AttachmentStore::new()
            .get(session.directory(), attachment_id)
            .await?;
        Ok(AttachmentContent {
            attachment_id: attachment_id.to_owned(),
            media_type,
            width,
            height,
            data: encode_base64(&bytes),
        })
    }

    /// 读取工作区信任状态与需要展示的资源清单。
    ///
    /// `decision` 为 `Some(true)` 已信任、`Some(false)` 明确拒绝、`None` 待询问；
    /// 多根按主根在前去重，资源与技能文件保持根顺序。
    pub async fn get_workspace_trust(
        &self,
        project_root: &Path,
        roots: Option<&[PathBuf]>,
    ) -> Result<WorkspaceTrustStatus, SessionServiceError> {
        let all_roots = unique_workspace_roots(Some(project_root), roots);
        let mut tasks = JoinSet::new();
        for (index, root) in all_roots.iter().cloned().enumerate() {
            tasks.spawn(async move {
                let resources = workspace_trust_resources(&root).await;
                let skill_files = match &resources.skills_directory {
                    Some(directory) => trust_prompt_skill_files(directory).await,
                    None => Vec::new(),
                };
                (index, resources, skill_files)
            });
        }
        let mut entries: Vec<Option<(WorkspaceTrustResources, Vec<PathBuf>)>> =
            (0..all_roots.len()).map(|_| None).collect();
        while let Some(joined) = tasks.join_next().await {
            if let Ok((index, resources, skill_files)) = joined {
                entries[index] = Some((resources, skill_files));
            }
        }

        let mut status = WorkspaceTrustStatus {
            required: false,
            decision: None,
            files: Vec::new(),
            skill_directories: Vec::new(),
        };
        for (resources, skill_files) in entries.into_iter().flatten() {
            status.required |= resources.project_config.is_some()
                || resources.skills_directory.is_some()
                || resources.agents_file.is_some();
            if let Some(path) = resources.project_config {
                status.files.push(path);
            }
            if let Some(path) = resources.agents_file {
                status.files.push(path);
            }
            status.files.extend(skill_files);
            if let Some(directory) = resources.skills_directory {
                status.skill_directories.push(directory);
            }
        }
        let global = self.load_raw_config(None).await?;
        let session_trusted = lock_unpoisoned(&self.session_trust).clone();
        status.decision =
            resolve_workspace_trust_for_roots(&global.config, &all_roots, Some(&session_trusted))
                .await;
        Ok(status)
    }

    /// 授予工作区信任：`remember == false` 仅当前服务进程有效，`true` 写入全局
    /// `config.toml` 的 `[trusts]` 表；成功后失效配置缓存。
    pub async fn accept_workspace_trust(
        &self,
        project_root: &Path,
        remember: bool,
        roots: Option<&[PathBuf]>,
    ) -> Result<(), SessionServiceError> {
        let all_roots = unique_workspace_roots(Some(project_root), roots);
        if !remember {
            let mut session_trust = lock_unpoisoned(&self.session_trust);
            for root in &all_roots {
                session_trust.insert(normalize_project_root(root));
            }
            drop(session_trust);
            self.invalidate_config_cache();
            return Ok(());
        }
        self.with_settings_write(async || self.persist_workspace_trust(&all_roots, true).await)
            .await
    }

    /// 拒绝工作区信任并持久化 `false`（下次启动不再询问）；成功后失效配置缓存。
    pub async fn deny_workspace_trust(
        &self,
        project_root: &Path,
        roots: Option<&[PathBuf]>,
    ) -> Result<(), SessionServiceError> {
        let all_roots = unique_workspace_roots(Some(project_root), roots);
        self.with_settings_write(async || self.persist_workspace_trust(&all_roots, false).await)
            .await
    }

    /// 列出可用技能：用户级技能总是可见；项目级技能仅在已信任时可见。
    ///
    /// `project_root` 为 `None` 且未提供 `roots` 时只列用户级技能；
    /// 项目根与会话级临时信任/持久信任共同决定是否扫描项目 `.moros/skills`。
    pub async fn list_skills(
        &self,
        project_root: Option<&Path>,
        roots: Option<&[PathBuf]>,
    ) -> Result<Vec<SkillSummary>, SessionServiceError> {
        let all_roots = unique_workspace_roots(project_root, roots);
        let trusted = if all_roots.is_empty() {
            false
        } else {
            let global = self.load_raw_config(None).await?;
            let session_trusted = lock_unpoisoned(&self.session_trust).clone();
            resolve_workspace_trust_for_roots(&global.config, &all_roots, Some(&session_trusted))
                .await
                == Some(true)
        };
        let options = ListSkillsOptions {
            home_dir: self.home_dir.clone(),
            project_root: None,
            roots: all_roots,
            trusted,
        };
        Ok(collect_skills(&options).await)
    }

    /// 用户级与项目级技能目录（供技能页展示实际扫描路径）。
    pub fn skills_directories(&self, project_root: Option<&Path>) -> SkillsDirectories {
        SkillsDirectories {
            user: user_skills_directory(&self.home_dir),
            all_user: user_skill_directories(&self.home_dir),
            project: project_root.map(project_skills_directory),
        }
    }

    /// 新建用户技能（仅 `~/.moros/skills` 可写）。
    pub async fn create_skill(
        &self,
        name: &str,
        draft: &SkillDraft,
    ) -> Result<SkillSummary, SessionServiceError> {
        create_user_skill(&self.home_dir, name, draft)
            .await
            .map_err(SessionServiceError::Skill)
    }

    /// 更新用户技能；路径由调用方从 `SkillSummary.path` 传入，底层校验目录约束。
    pub async fn update_skill(
        &self,
        skill_path: &Path,
        draft: &SkillDraft,
    ) -> Result<SkillSummary, SessionServiceError> {
        update_user_skill(&self.home_dir, skill_path, draft)
            .await
            .map_err(SessionServiceError::Skill)
    }

    /// 删除用户技能整个目录；目标不存在视为成功，拒绝越界与删除根目录。
    pub async fn delete_skill(&self, skill_path: &Path) -> Result<(), SessionServiceError> {
        delete_user_skill(&self.home_dir, skill_path)
            .await
            .map_err(SessionServiceError::Skill)
    }

    /// 读取技能完整文档，供编辑表单回填。
    pub async fn get_skill_document(
        &self,
        skill_path: &Path,
    ) -> Result<SkillDocument, SessionServiceError> {
        read_skill_document(skill_path)
            .await
            .map_err(SessionServiceError::Skill)
    }

    /// 从本地目录导入技能到 `~/.moros/skills`，复制源目录全部内容。
    pub async fn import_skill(
        &self,
        source_dir: &Path,
    ) -> Result<SkillSummary, SessionServiceError> {
        import_skill_from_folder(&self.home_dir, source_dir)
            .await
            .map_err(SessionServiceError::Skill)
    }

    pub(super) async fn persist_workspace_trust(
        &self,
        roots: &[PathBuf],
        trusted: bool,
    ) -> Result<(), SessionServiceError> {
        let set = roots
            .iter()
            .map(|root| {
                (
                    normalize_project_root(root).to_string_lossy().into_owned(),
                    trusted,
                )
            })
            .collect();
        let patch = TrustsPatch {
            set,
            remove: Vec::new(),
        };
        update_global_trusts(&patch, &self.home_dir).await?;
        self.invalidate_config_cache();
        Ok(())
    }

    pub(super) async fn read_checkpoint_records(
        &self,
        session: &Session,
    ) -> Result<Vec<SnapshotRecord>, SessionServiceError> {
        self.snapshots
            .read_records(&session.meta().id)
            .await
            .map_err(|error| SessionServiceError::Snapshot(error.to_string()))
    }

    /// 回滚/检查点恢复只使用快照、事件与工作区根，不装配工具或解析模型配置，
    /// 因而配置损坏时仍可回滚；审批档位是未被回滚路径读取的占位值。
    pub(super) fn checkpoint_pipeline(&self, session: &Session) -> ToolPipeline {
        let meta = session.meta();
        let project_root = meta.workspace_root.as_deref().unwrap_or(&meta.project_root);
        let events: Arc<dyn PipelineEventSink> = Arc::new(session.events().clone());
        let snapshots: Arc<dyn SnapshotStore> = Arc::new(self.snapshots.clone());
        let mut options = PipelineOptions::new(
            meta.id.clone(),
            PathBuf::from(project_root),
            meta.mode,
            ApprovalMode::Ask,
            events,
            snapshots,
            Vec::new(),
        );
        options.roots = meta
            .roots
            .as_ref()
            .map(|roots| roots.iter().map(PathBuf::from).collect());
        ToolPipeline::new(options)
    }
}
