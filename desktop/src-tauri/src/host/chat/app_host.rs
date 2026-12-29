use super::*;

impl AppHost {
    pub(super) fn lock_prepared_images(
        &self,
    ) -> MutexGuard<'_, crate::host::images::PreparedImageStore> {
        self.prepared_images
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) async fn verify_chat_session(&self, session_id: &str) -> Result<(), RpcError> {
        let active = self.active_session().await?;
        if active != session_id {
            return Err(RpcError::new("The active session changed; send again"));
        }
        if self.is_read_only(session_id) {
            return Err(RpcError::new(
                "Session is read-only: it is open in another window",
            ));
        }
        let root = self.active_root().await;
        let roots = self.active_roots().await;
        if let Ok(status) = self
            .service
            .get_workspace_trust(std::path::Path::new(&root), Some(&roots))
            .await
            && status.required
            && status.decision.is_none()
        {
            return Err(RpcError::new(
                "Workspace trust is required before sending a message",
            ));
        }
        Ok(())
    }

    pub(super) fn take_entry(&self, input: ChatSendInput) -> Result<QueueEntry, RpcError> {
        let mut store = self.lock_prepared_images();
        let mut images = Vec::new();
        for id in &input.image_ids {
            let Some(prepared) = store.take(id) else {
                return Err(RpcError::new(
                    "An attached image has expired; attach it again",
                ));
            };
            images.push(QueueImage {
                id: Uuid::new_v4().to_string(),
                input: prepared,
            });
        }
        Ok(QueueEntry {
            id: Uuid::new_v4().to_string(),
            text: input.text,
            images,
            sending: false,
            retry: false,
        })
    }

    pub async fn chat_send(&self, input: &Value) -> Result<Value, RpcError> {
        let (parsed, _) = parse_chat_send(input, false)?;
        self.verify_chat_session(&parsed.session_id).await?;
        let session_id = parsed.session_id.clone();
        let entry = self.take_entry(parsed)?;
        let queued = self.chat.is_running(&session_id);
        if queued {
            if !self.chat.enqueue(&session_id, entry) {
                return Err(RpcError::new("Queue is full (32)"));
            }
            let items = self.chat.queue_snapshot(&session_id);
            self.emit(PushMessage::Queue { session_id, items });
            return Ok(json!({ "queued": true }));
        }
        self.chat
            .launch(
                self.service.clone(),
                self.push.clone(),
                self.task_root.clone(),
                session_id,
                entry.clone(),
                None,
                None,
            )
            .await?;
        Ok(json!({ "queued": false }))
    }

    pub async fn chat_replace_user_message(&self, input: &Value) -> Result<(), RpcError> {
        let (parsed, seq) = parse_chat_send(input, true)?;
        self.verify_chat_session(&parsed.session_id).await?;
        if self.chat.is_running(&parsed.session_id)
            || self.chat.queued_count(&parsed.session_id) > 0
        {
            return Err(RpcError::new("Session is running or has queued messages"));
        }
        let session_id = parsed.session_id.clone();
        let mut backup_images = Vec::new();
        for image_id in &parsed.image_ids {
            let image = self
                .lock_prepared_images()
                .peek(image_id)
                .ok_or_else(|| RpcError::new("An attached image has expired; attach it again"))?;
            backup_images.push((image_id.clone(), image));
        }
        let entry = self.take_entry(parsed)?;
        let (commit_tx, commit_rx) = tokio::sync::oneshot::channel();
        let result = match self
            .chat
            .launch(
                self.service.clone(),
                self.push.clone(),
                self.task_root.clone(),
                session_id.clone(),
                entry,
                seq,
                Some(commit_tx),
            )
            .await
        {
            Ok(()) => match commit_rx.await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(message)) => Err(RpcError::new(message)),
                Err(_) => Err(RpcError::new("Run ended before the message was committed")),
            },
            Err(error) => Err(error),
        };
        if result.is_err() {
            let mut store = self.lock_prepared_images();
            for (id, image) in backup_images {
                store.restore(id, image);
            }
        }
        result
    }

    pub async fn chat_abort(&self) -> Result<(), RpcError> {
        let session_id = self.active_session().await?;
        let _ = self
            .service
            .abort_session(&session_id, Some(AbortReason::User));
        if let Some(cancel) = self.chat.cancel_token(&session_id) {
            cancel.cancel();
        }
        Ok(())
    }

    pub async fn chat_retry(&self) -> Result<(), RpcError> {
        let session_id = self.active_session().await?;
        self.verify_chat_session(&session_id).await?;
        if self.chat.is_running(&session_id) || self.chat.queued_count(&session_id) > 0 {
            return Err(RpcError::new("Session is running or has queued messages"));
        }
        let entry = QueueEntry {
            id: Uuid::new_v4().to_string(),
            text: String::new(),
            images: Vec::new(),
            sending: false,
            retry: true,
        };
        self.chat
            .launch(
                self.service.clone(),
                self.push.clone(),
                self.task_root.clone(),
                session_id,
                entry,
                None,
                None,
            )
            .await
    }

    pub async fn chat_live(&self, session_id: Option<&str>) -> Result<Value, RpcError> {
        let id = match session_id {
            Some(id) => id.to_owned(),
            None => self.active_session().await?,
        };
        Ok(json!({
            "sessionId": id,
            "live": self.chat.live_state(&id),
            "queued": self.chat.queue_snapshot(&id),
        }))
    }

    pub async fn chat_clear_queue(&self) -> Result<(), RpcError> {
        let session_id = self.active_session().await?;
        self.chat.clear_queue(&session_id);
        let items = self.chat.queue_snapshot(&session_id);
        self.emit(PushMessage::Queue { session_id, items });
        Ok(())
    }

    pub async fn chat_queue_item_get(&self, session_id: &str, id: &str) -> Result<Value, RpcError> {
        self.verify_queue_session(session_id).await?;
        let entry = self
            .chat
            .queued_entry(session_id, id)
            .ok_or_else(|| RpcError::new("Queued message is no longer available"))?;
        Ok(json!({
            "id": entry.id,
            "text": entry.text,
            "images": entry.images.iter().map(|image| json!({
                "id": image.id,
                "mediaType": mime(&image.input.media_type),
                "width": image.input.width,
                "height": image.input.height,
                "bytes": base64_bytes(&image.input.data),
                "dataUrl": format!("data:{};base64,{}", mime(&image.input.media_type), image.input.data),
            })).collect::<Vec<_>>(),
        }))
    }

    pub async fn chat_queue_item_edit(&self, input: &Value) -> Result<(), RpcError> {
        let object = input
            .as_object()
            .ok_or_else(|| RpcError::invalid_request("Invalid input: expected object"))?;
        for key in object.keys() {
            if !matches!(key.as_str(), "sessionId" | "id" | "text" | "images") {
                return Err(RpcError::invalid_request(format!(
                    "Unrecognized key: \"{key}\""
                )));
            }
        }
        let session_id = object
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                RpcError::invalid_request("Invalid input: expected string at sessionId")
            })?;
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_request("Invalid input: expected string at id"))?;
        let text = object
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_request("Invalid input: expected string at text"))?
            .trim()
            .to_owned();
        self.verify_queue_session(session_id).await?;
        let existing = self
            .chat
            .queued_entry(session_id, id)
            .ok_or_else(|| RpcError::new("Queued message is no longer editable"))?;
        if existing.sending {
            return Err(RpcError::new("Queued message is already being sent"));
        }
        let references = object
            .get("images")
            .and_then(Value::as_array)
            .ok_or_else(|| RpcError::invalid_request("Invalid input: expected array at images"))?;
        let mut images = Vec::new();
        let mut used = std::collections::HashSet::new();
        for reference in references {
            let ref_object = reference
                .as_object()
                .ok_or_else(|| RpcError::invalid_request("Invalid image reference"))?;
            let kind = ref_object
                .get("type")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_request("Invalid image reference"))?;
            let image_id = ref_object
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_request("Invalid image reference"))?;
            if !used.insert(format!("{kind}:{image_id}")) {
                return Err(RpcError::new("Duplicate image in queued message"));
            }
            match kind {
                "existing" => {
                    let found = existing
                        .images
                        .iter()
                        .find(|image| image.id == image_id)
                        .cloned()
                        .ok_or_else(|| RpcError::new("Queued image is no longer available"))?;
                    images.push(found);
                }
                "prepared" => {
                    let prepared = self.lock_prepared_images().take(image_id).ok_or_else(|| {
                        RpcError::new("An attached image has expired; attach it again")
                    })?;
                    images.push(QueueImage {
                        id: Uuid::new_v4().to_string(),
                        input: prepared,
                    });
                }
                _ => return Err(RpcError::invalid_request("Invalid image reference type")),
            }
        }
        if text.is_empty() && images.is_empty() {
            return Err(RpcError::new("Message is empty"));
        }
        self.chat.replace_queued(
            session_id,
            id,
            QueueEntry {
                id: id.to_owned(),
                text,
                images,
                sending: false,
                retry: existing.retry,
            },
        )?;
        let items = self.chat.queue_snapshot(session_id);
        self.emit(PushMessage::Queue {
            session_id: session_id.to_owned(),
            items,
        });
        Ok(())
    }

    pub async fn chat_queue_item_delete(&self, session_id: &str, id: &str) -> Result<(), RpcError> {
        self.verify_queue_session(session_id).await?;
        if self
            .chat
            .queued_entry(session_id, id)
            .is_some_and(|entry| entry.sending)
        {
            return Err(RpcError::new("Queued message is already being sent"));
        }
        if self.chat.remove_queued(session_id, id).is_none() {
            return Err(RpcError::new("Queued message is no longer deletable"));
        }
        let items = self.chat.queue_snapshot(session_id);
        self.emit(PushMessage::Queue {
            session_id: session_id.to_owned(),
            items,
        });
        Ok(())
    }

    pub async fn chat_queue_reorder(
        &self,
        session_id: &str,
        ids: &[String],
    ) -> Result<(), RpcError> {
        self.verify_queue_session(session_id).await?;
        self.chat.reorder(session_id, ids)?;
        let items = self.chat.queue_snapshot(session_id);
        self.emit(PushMessage::Queue {
            session_id: session_id.to_owned(),
            items,
        });
        Ok(())
    }

    pub async fn chat_queue_send_now(&self, session_id: &str, id: &str) -> Result<Value, RpcError> {
        self.verify_queue_session(session_id).await?;
        let entry = self
            .chat
            .queued_entry(session_id, id)
            .ok_or_else(|| RpcError::new("Queued message is no longer available"))?;
        if self.chat.is_running(session_id) {
            if entry.sending {
                return Err(RpcError::new("Queued message is already being sent"));
            }
            let accepted = self.service.enqueue_session_input(
                session_id,
                AgentLoopInput {
                    id: entry.id.clone(),
                    text: entry.text.clone(),
                    images: entry
                        .images
                        .iter()
                        .map(|image| image.input.clone())
                        .collect(),
                },
            );
            if accepted {
                self.chat.mark_sending(session_id, id);
            } else {
                self.chat.move_to_front(session_id, id);
            }
            let items = self.chat.queue_snapshot(session_id);
            self.emit(PushMessage::Queue {
                session_id: session_id.to_owned(),
                items,
            });
            return Ok(json!({ "state": if accepted { "inserted" } else { "queued" } }));
        }
        let Some(index) = self.chat.queued_index(session_id, id) else {
            return Err(RpcError::new("Queued message is no longer available"));
        };
        let Some(entry) = self.chat.remove_queued(session_id, id) else {
            return Err(RpcError::new("Queued message is no longer available"));
        };
        let backup = entry.clone();
        let items = self.chat.queue_snapshot(session_id);
        self.emit(PushMessage::Queue {
            session_id: session_id.to_owned(),
            items,
        });
        if let Err(error) = self
            .chat
            .launch(
                self.service.clone(),
                self.push.clone(),
                self.task_root.clone(),
                session_id.to_owned(),
                entry,
                None,
                None,
            )
            .await
        {
            self.chat.insert_queued_at(session_id, index, backup);
            let items = self.chat.queue_snapshot(session_id);
            self.emit(PushMessage::Queue {
                session_id: session_id.to_owned(),
                items,
            });
            return Err(error);
        }
        Ok(json!({ "state": "started" }))
    }

    pub(super) async fn verify_queue_session(&self, session_id: &str) -> Result<(), RpcError> {
        let active = self.active_session().await?;
        if active != session_id {
            return Err(RpcError::new("The active session changed; try again"));
        }
        Ok(())
    }

    pub fn approval_respond(&self, id: &str, decision: &str) -> Result<(), RpcError> {
        let decision = match decision {
            "allow" => ApprovalDecision::Allow,
            "deny" => ApprovalDecision::Deny,
            "allow-session" => ApprovalDecision::AllowSession,
            _ => return Err(RpcError::invalid_request("Invalid approval decision")),
        };
        self.approvals
            .respond(id, decision)
            .map_err(|error| RpcError::new(error.to_string()))?;
        self.emit(PushMessage::ApprovalCleared { id: id.to_owned() });
        Ok(())
    }

    pub fn user_question_respond(&self, id: &str, answers: Vec<Value>) -> Result<(), RpcError> {
        let parsed = answers
            .into_iter()
            .map(|value| {
                serde_json::from_value(value)
                    .map_err(|error| RpcError::invalid_request(error.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.questions.respond(id, parsed);
        self.emit(PushMessage::QuestionCleared { id: id.to_owned() });
        Ok(())
    }

    pub fn user_question_decline(&self, id: &str) {
        self.questions.decline(id);
        self.emit(PushMessage::QuestionCleared { id: id.to_owned() });
    }
}
