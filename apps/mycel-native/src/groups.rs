use super::*;

pub struct Group {
    pub name: String,
    pub invite: String,
    pub peers: Vec<Id>,
}
pub struct Created {
    pub id: String,
    pub password: Zeroizing<String>,
    pub warning: Option<String>,
}
impl Session {
    pub(super) fn restore_contact(&self, peer: Id) -> Result<()> {
        let mut l = list(&self.root)?;
        let space = l
            .spaces
            .iter_mut()
            .find(|s| s.id == self.id)
            .context("Профиль удалён")?;
        let key = short(&self.node.account_of(&peer));
        if space.hidden.contains(&key) || space.removed.contains(&key) {
            space.hidden.retain(|d| *d != key);
            space.removed.retain(|d| *d != key);
            save_index(&self.root, &l)?;
        }
        Ok(())
    }
    pub(super) async fn create_group(&self, group: Group) -> Result<Created> {
        ensure!(!self.readonly, "Архив доступен только для чтения");
        let joining = !group.invite.is_empty();
        let name = group.name.trim();
        ensure!(
            !name.is_empty() && name.chars().count() <= 96,
            "Введите название группы"
        );
        if joining {
            ensure!(
                group.invite.trim().starts_with("mycel://join/") && group.peers.is_empty(),
                "Неверная ссылка на группу"
            );
        }
        let pw = self.secret.lock().unwrap().clone();
        let mut peers = group.peers;
        peers.sort_unstable();
        peers.dedup();
        let l = list(&self.root)?;
        let opts = Opts {
            n0: l.n0,
            extra_relays: l.relays,
            mailbox: l.mailbox,
            ..Default::default()
        };
        let dir = tempfile::Builder::new()
            .prefix("group-")
            .tempdir_in(self.root.join("spaces"))?;
        let id = dir
            .path()
            .file_name()
            .context("Нет имени группы")?
            .to_string_lossy()
            .to_string();
        let (g, _events) = Node::open(dir.path(), &pw, &opts).await?;
        let result = async {
            if joining {
                if let Err(e) = g.join(group.invite.trim()).await {
                    let reason = e.to_string();
                    if reason.starts_with(mycel_core::JOIN_UNREACHABLE) {
                        anyhow::bail!("Создатель группы сейчас не в сети. Попробуйте позже");
                    }
                    if reason.starts_with(mycel_core::JOIN_USED) {
                        anyhow::bail!("Приглашение уже использовано");
                    }
                    return Err(e);
                }
            } else {
                g.create_space()?;
                g.set_group_name(name)?;
            }
            if let Some((name, avatar, color, _)) = self
                .node
                .profiles()
                .ok()
                .and_then(|mut profiles| profiles.remove(&self.node.device_id()))
            {
                let _ = g.set_profile(&name, &avatar, color);
            }
            if joining {
                g.sync_now().await;
            }
            let mut links = vec![];
            for _ in &peers {
                links.push(g.invite().await?);
            }
            Ok(links)
        }
        .await;
        g.close().await;
        let links = result?;
        let mut l = list(&self.root)?;
        l.spaces.push(Space {
            id: id.clone(),
            name: name.into(),
            archive_only: false,
            muted: vec![],
            pinned: vec![],
            archived: vec![],
            hidden: vec![],
            removed: vec![],
        });
        save_index(&self.root, &l)?;
        let _ = dir.keep();
        let mut warnings = Vec::new();
        if vault::load(&self.root, &self.id).is_some() && vault::save(&self.root, &id, &pw).is_err()
        {
            warnings.push("Пароль новой группы не удалось сохранить".to_owned());
        }
        let mut failed = 0;
        for (peer, link) in peers.iter().zip(links) {
            let chat = Some(self.node.account_of(peer));
            let _ = self.node.open_dm(*peer);
            if self
                .node
                .send_text(&chat, &format!("Приглашаю в группу «{name}»\n{link}"), None)
                .is_err()
            {
                failed += 1;
            }
        }
        if failed > 0 {
            warnings.push(format!(
                "Не доставлено приглашений · {failed}. Ссылки можно создать в группе"
            ));
        }
        if !peers.is_empty() {
            for _ in 0..15 {
                if !self.node.awaiting_receipt() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        Ok(Created {
            id,
            password: pw,
            warning: (!warnings.is_empty()).then(|| warnings.join(". ")),
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn login(root: &Path, id: Option<String>) -> Login {
        Login {
            root: root.into(),
            credentials: Default::default(),
            network: None,
            id,
            name: "Профиль".into(),
            password: Zeroizing::new("local".into()),
            remember: false,
            invite: String::new(),
        }
    }
    #[tokio::test]
    async fn side_group_preserves_current_history() {
        let t = tempfile::tempdir().unwrap();
        let one = login(t.path(), None).open().await.unwrap();
        one.node.send_text(&None, "история", None).unwrap();
        let group = one
            .create_group(Group {
                name: "Команда".into(),
                invite: String::new(),
                peers: vec![],
            })
            .await
            .unwrap();
        let l = list(t.path()).unwrap();
        assert_eq!(l.last.as_deref(), Some(one.id.as_str()));
        assert_eq!(l.spaces.len(), 2);
        let two = login(t.path(), Some(group.id)).open().await.unwrap();
        assert_eq!(
            inbox(&two.node, l.space(&two.id).unwrap(), false)
                .unwrap()
                .rows[0]
                .title,
            "Команда"
        );
        assert_eq!(
            inbox(&one.node, l.space(&one.id).unwrap(), false)
                .unwrap()
                .rows[0]
                .messages[0]
                .text,
            "история"
        );
        two.node.close().await;
        one.node.close().await;
    }
}
