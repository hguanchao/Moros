use super::*;

impl SessionService {
    /// 在源会话租约保护下分叉会话：复制事件前缀后，再把前缀内 `user.input` /
    /// `tool.result` 引用的图片附件复制到新会话目录；附件复制失败时删除已创建
    /// 的分叉会话并返回原错误。无长期租约时临时获取、刷新源快照并在结束后释放。
    pub async fn fork_session(
        &self,
        source: &mut Session,
        upto_seq: Option<u64>,
    ) -> Result<ForkResult, SessionServiceError> {
        self.with_session_lease(source, false, async |source| {
            let events = source.events().load().await?;
            let last_seq = events.last().map_or(0, |record| record.seq);
            let limit = upto_seq.map_or(last_seq, |seq| seq.min(last_seq));
            let mut attachment_ids = BTreeSet::new();
            for record in events
                .iter()
                .filter(|record| record.seq > 1 && record.seq <= limit)
            {
                let images = match &record.event {
                    Event::UserInput { payload } => payload.images.as_deref(),
                    Event::ToolResult { payload } => payload.images.as_deref(),
                    _ => None,
                };
                if let Some(images) = images {
                    for image in images {
                        attachment_ids.insert(image.attachment_id.clone());
                    }
                }
            }
            let ForkResult {
                session: forked,
                copied,
            } = self.sessions.fork(source, upto_seq).await?;
            let store = AttachmentStore::new();
            let copy_result: Result<(), AttachmentStoreError> = async {
                for attachment_id in &attachment_ids {
                    let content = store.get(source.directory(), attachment_id).await?;
                    store
                        .put(forked.directory(), attachment_id, content)
                        .await?;
                }
                Ok(())
            }
            .await;
            if let Err(error) = copy_result {
                let _ = self.sessions.delete(&forked.meta().id).await;
                return Err(SessionServiceError::AttachmentStore(error));
            }
            Ok(ForkResult {
                session: forked,
                copied,
            })
        })
        .await
    }

    /// 同会话管理操作串行执行：排队获取按会话 FIFO 锁，复用或临时获取租约，
    /// 在租约内刷新会话快照后调用闭包；错误和取消自动释放锁与临时租约。
    pub(super) async fn with_session_management<T, F>(
        &self,
        session: &mut Session,
        force: bool,
        operation: F,
    ) -> Result<T, SessionServiceError>
    where
        F: AsyncFnOnce(&mut Session) -> Result<T, SessionServiceError>,
    {
        let session_id = session.meta().id.clone();
        let gate = self.management.lock(&session_id);
        let _guard = gate.lock().await;
        let _active = self.activity.enter_management(&session_id)?;
        self.with_session_management_locked(session, force, operation)
            .await
    }

    /// 已持有同会话管理锁时执行租约保护、刷新快照与闭包。
    pub(super) async fn with_session_management_locked<T, F>(
        &self,
        session: &mut Session,
        force: bool,
        operation: F,
    ) -> Result<T, SessionServiceError>
    where
        F: AsyncFnOnce(&mut Session) -> Result<T, SessionServiceError>,
    {
        let session_id = session.meta().id.clone();
        self.with_session_lease(session, force, async |current| {
            // 取租约期间别的入口可能启动了回合，落盘前再确认一次。
            self.activity.assert_idle(&session_id)?;
            self.ensure_no_running_tasks(&session_id)?;
            self.sessions.refresh(current).await?;
            self.leases.sync_session(current);
            let outcome = operation(current).await;
            self.leases.sync_session(current);
            outcome
        })
        .await
    }

    /// 按完整会话 ID 串行执行管理操作：取得同会话管理锁后优先复用租约表中登记的句柄，
    /// 未持长期租约时轻量打开会话并校验精确 ID，在租约内刷新快照后调用闭包，
    /// 返回已打开会话句柄与闭包结果。
    pub(super) async fn with_session_management_by_id<T, F>(
        &self,
        session_id: &str,
        force: bool,
        operation: F,
    ) -> Result<(Session, T), SessionServiceError>
    where
        F: AsyncFnOnce(&mut Session) -> Result<T, SessionServiceError>,
    {
        let gate = self.management.lock(session_id);
        let _guard = gate.lock().await;
        self.activity.assert_idle(session_id)?;
        let mut session = match self.leases.session(session_id) {
            Some(session) => {
                if session.meta().id != session_id {
                    return Err(SessionServiceError::FullSessionIdRequired);
                }
                session
            }
            None => self.open_session_for_mutation(session_id).await?,
        };
        let _active = self.activity.enter_management(session_id)?;
        let outcome = self
            .with_session_management_locked(&mut session, force, operation)
            .await?;
        Ok((session, outcome))
    }

    /// 修改会话标题：在同会话管理队列与租约保护下刷新快照，追加
    /// `session.renamed` 事件并更新 `state.json` 与调用方句柄元数据。
    pub async fn rename_session(
        &self,
        session: &mut Session,
        title: &str,
    ) -> Result<(), SessionServiceError> {
        self.with_session_management(session, false, async |current| {
            self.sessions.rename(current, title).await?;
            Ok(())
        })
        .await
    }

    /// 归档或取消归档会话：在同会话管理队列与租约保护下刷新快照，追加
    /// `session.archived` 事件并更新 `state.json` 与调用方句柄元数据。
    pub async fn archive_session(
        &self,
        session: &mut Session,
        archived: bool,
    ) -> Result<(), SessionServiceError> {
        self.with_session_management(session, false, async |current| {
            self.sessions.archive(current, archived).await?;
            Ok(())
        })
        .await
    }

    /// 恢复已归档会话：接受完整 ID 或唯一前缀，在同会话管理队列与租约内刷新快照，
    /// 确认仍处于归档状态后追加 `session.archived(false)` 并返回更新后的会话句柄。
    pub async fn restore_archived_session(
        &self,
        session_spec: &str,
    ) -> Result<Session, SessionServiceError> {
        let session_id = self.resolve_session_id(session_spec).await?;
        let (session, ()) = self
            .with_session_management_by_id(&session_id, false, async |current| {
                if !current.meta().archived {
                    return Err(SessionServiceError::SessionNotArchived);
                }
                self.sessions.archive(current, false).await?;
                Ok(())
            })
            .await?;
        Ok(session)
    }

    /// 删除已归档会话：接受完整 ID 或唯一前缀，在同会话管理队列与租约内刷新快照，
    /// 确认仍处于归档状态后销毁会话目录、释放租约，并返回删除前的会话句柄。
    pub async fn delete_archived_session(
        &self,
        session_spec: &str,
    ) -> Result<Session, SessionServiceError> {
        let session_id = self.resolve_session_id(session_spec).await?;
        let (session, ()) = self
            .with_session_management_by_id(&session_id, false, async |current| {
                if !current.meta().archived {
                    return Err(SessionServiceError::SessionNotArchived);
                }
                current.events().close().await;
                self.sessions.delete(&session_id).await?;
                self.forget_approved_scopes(&session_id);
                self.forget_session_overlays(&session_id);
                self.forget_session_tasks(&session_id);
                Ok(())
            })
            .await?;
        self.release_session_lease(&session_id).await;
        Ok(session)
    }

    /// 在同会话管理队列与租约内关闭事件句柄、销毁会话目录，并在成功后释放租约。
    pub(super) async fn delete_managed_session(
        &self,
        session_id: &str,
        force: bool,
    ) -> Result<(), SessionServiceError> {
        self.with_session_management_by_id(session_id, force, async |current| {
            current.events().close().await;
            self.sessions.delete(session_id).await?;
            self.forget_approved_scopes(session_id);
            self.forget_session_overlays(session_id);
            self.forget_session_tasks(session_id);
            Ok(())
        })
        .await?;
        self.release_session_lease(session_id).await;
        Ok(())
    }

    /// 删除会话：按完整会话 ID 排队、获取租约并刷新快照，关闭事件句柄后销毁目录，
    /// 成功后释放租约。空会话清理等调用方前置检查不在本方法内。
    pub async fn delete_session(&self, session_id: &str) -> Result<(), SessionServiceError> {
        self.delete_managed_session(session_id, false).await
    }

    /// 批量删除会话：按输入顺序逐个删除，单个失败不阻断其余删除；
    /// 返回成功 ID 与失败 ID/错误文案清单。`force` 透传给租约抢占逻辑。
    pub async fn delete_sessions(
        &self,
        session_ids: &[String],
        force: bool,
    ) -> DeleteSessionsResult {
        let mut result = DeleteSessionsResult::default();
        for session_id in session_ids {
            match self.delete_managed_session(session_id, force).await {
                Ok(()) => result.deleted.push(session_id.clone()),
                Err(error) => result.failed.push(DeleteSessionFailure {
                    id: session_id.clone(),
                    error: error.to_string(),
                }),
            }
        }
        result
    }

    /// 清理从未产生对话活动的新建会话：仅含 `session.created` / `mode.switched`
    /// 事件时在同会话管理队列与租约内关闭事件句柄、销毁目录并释放租约，返回 `true`；
    /// 出现其他事件（用户输入、改名、归档等）返回 `false` 并保留会话与原有长期租约。
    pub async fn discard_empty_session(
        &self,
        session_id: &str,
    ) -> Result<bool, SessionServiceError> {
        let (_, removed) = self
            .with_session_management_by_id(session_id, false, async |current| {
                let events = current.events().load().await?;
                let has_activity = events.iter().any(|record| {
                    !matches!(
                        record.event,
                        Event::SessionCreated { .. } | Event::ModeSwitched { .. }
                    )
                });
                if has_activity {
                    return Ok(false);
                }
                current.events().close().await;
                self.sessions.delete(session_id).await?;
                self.forget_approved_scopes(session_id);
                self.forget_session_overlays(session_id);
                self.forget_session_tasks(session_id);
                Ok(true)
            })
            .await?;
        if removed {
            self.release_session_lease(session_id).await;
        }
        Ok(removed)
    }

    /// 订阅会话实时事件流；回调在事件落盘后按追加顺序送达。
    /// 返回的 `EventSubscription` 调用 `unsubscribe()` 或 drop 即退订。
    pub fn subscribe_events<F>(&self, session: &Session, listener: F) -> EventSubscription
    where
        F: Fn(&EventRecord) + Send + Sync + 'static,
    {
        session.events().subscribe(listener)
    }

    /// 按序回读原始事件副本，可按 `seq` 闭区间过滤（`from_seq`/`to_seq`）。
    pub async fn read_events(
        &self,
        session: &Session,
        options: EventReadOptions,
    ) -> Result<Vec<EventRecord>, SessionServiceError> {
        Ok(session.events().read(options).await?)
    }

    /// 向上翻页回读原始事件：`before_seq` 不含该 `seq`，缺省为流末尾；
    /// limit 缺省 200、clamp 到 `1..=500`，返回页按 `seq` 升序。
    pub async fn read_events_page(
        &self,
        session: &Session,
        options: EventPageOptions,
    ) -> Result<Vec<EventRecord>, SessionServiceError> {
        Ok(session.events().read_page(options).await?)
    }

    /// 读取输入替换折叠后的生效对话事件（保留原始 `seq`，不返回水位）。
    pub async fn read_conversation_events(
        &self,
        session: &Session,
    ) -> Result<Vec<EventRecord>, SessionServiceError> {
        Ok(session.events().read_conversation().await?.events)
    }

    /// 先折叠整条对话，再按原始 `seq` 取 `before_seq` 之前最近 `limit` 条，
    /// 返回折叠事件页与 `revision_seq` / `last_seq` 水位；limit 缺省 200、clamp 到 `1..=500`。
    pub async fn read_conversation_events_page(
        &self,
        session: &Session,
        options: EventPageOptions,
    ) -> Result<ConversationEventsPage, SessionServiceError> {
        let folded = session.events().read_conversation().await?;
        let limit = options
            .limit
            .unwrap_or(DEFAULT_CONVERSATION_PAGE_LIMIT)
            .clamp(1, MAX_CONVERSATION_PAGE_LIMIT);
        let before_seq = options
            .before_seq
            .unwrap_or_else(|| folded.last_seq.saturating_add(1));
        let end = folded
            .events
            .partition_point(|record| record.seq < before_seq);
        let start = end.saturating_sub(limit);
        Ok(ConversationEventsPage {
            events: folded.events[start..end].to_vec(),
            revision_seq: folded.revision_seq,
            last_seq: folded.last_seq,
        })
    }

    /// 列出会话元数据；`project_root` 缺省列出所有项目，按 `(updatedAt, id)` 升序。
    pub async fn list_sessions(&self, project_root: Option<&Path>) -> Vec<SessionMeta> {
        self.sessions.list(project_root).await
    }

    /// 返回项目最近活动的会话 ID；没有会话时为 `None`。
    pub async fn latest_session_id(&self, project_root: &Path) -> Option<String> {
        self.list_sessions(Some(project_root))
            .await
            .last()
            .map(|meta| meta.id.clone())
    }

    /// 分页列出项目会话：按最后活动时间倒序，支持关键词与归档过滤。
    pub async fn list_sessions_page(
        &self,
        project_root: &Path,
        options: SessionListPageOptions,
    ) -> SessionListPage {
        let limit = clamp_limit(options.limit);
        let query = normalized_query(options.query.as_deref());
        let mut all = self.sessions.list(Some(project_root)).await;
        all.retain(|meta| {
            (options.include_archived || !meta.archived)
                && (query.is_empty() || meta.title.to_lowercase().contains(&query))
        });
        all.reverse();
        paginate(all, options.cursor, limit)
    }

    /// 分页列出跨项目归档会话：按最后活动时间倒序、同时间按 ID 升序。
    pub async fn list_archived_sessions_page(
        &self,
        options: ArchivedSessionsPageOptions,
    ) -> ArchivedSessionsPage {
        let archived = self
            .sessions
            .list(None)
            .await
            .into_iter()
            .filter(|meta| meta.archived)
            .collect::<Vec<_>>();
        let mut projects = archived
            .iter()
            .map(|meta| meta.project_root.clone())
            .collect::<Vec<_>>();
        projects.sort();
        projects.dedup();

        let query = normalized_query(options.query.as_deref());
        let normalized_project = options.project_root.as_deref().map(normalize_project_root);
        let mut filtered = archived
            .into_iter()
            .filter(|meta| {
                normalized_project.as_ref().is_none_or(|project| {
                    normalize_project_root(Path::new(&meta.project_root)) == *project
                })
            })
            .filter(|meta| query.is_empty() || meta.title.to_lowercase().contains(&query))
            .collect::<Vec<_>>();
        filtered.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        let page = paginate(filtered, options.cursor, clamp_limit(options.limit));
        ArchivedSessionsPage {
            items: page.items,
            projects,
            next_cursor: page.next_cursor,
        }
    }
}
