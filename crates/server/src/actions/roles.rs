//! Roles. Nobody touches a role that isn't below their own highest, or passes on what they can't do.
use super::*;
use purrlor_protocol::{Permissions, Role};

const MAX_ROLES: usize = 100;

/// `#rrggbb` or nothing.
pub(super) fn color(text: &str) -> Result<()> {
    let good = text.is_empty() || (text.len() == 7 && text.starts_with('#') && text[1..].bytes().all(|byte| byte.is_ascii_hexdigit()));
    if good { Ok(()) } else { Err(Code::BadRequest.into()) }
}

impl Here {
    /// A role they may touch.
    fn below(&self, role: Id) -> Result<&Role> {
        let role = self.roles.iter().find(|there| there.id == role).ok_or(Code::NotFound)?;
        if role.position < self.standing().rank() { Ok(role) } else { Err(Code::Forbidden.into()) }
    }

    /// Refuses permissions they don't have themselves, in the Space or in a channel.
    pub(super) fn has_all(&self, permissions: &Permissions, channel: Option<&Channel>) -> Result<()> {
        permissions.iter().try_for_each(|permission| self.need(permission, channel))
    }

    /// The same for a rule of a channel, which also has to be about something channels decide.
    pub(super) fn may_rule(&self, role: Id, permissions: [&Permissions; 3], channel: Option<&Channel>) -> Result<()> {
        self.below(role)?;
        for permissions in permissions {
            if !permissions.iter().all(Permission::per_channel) {
                return Err(Code::BadRequest.into());
            }
            self.has_all(permissions, channel)?;
        }
        Ok(())
    }
}

impl Doing<'_> {
    /// False if the ID is taken.
    pub(super) async fn store_role(&mut self, space: Id, role: &Role) -> Result<()> {
        let made = sqlx::query("insert into roles (id, space, name, color, position, can) values ($1, $2, $3, $4, $5, $6) on conflict do nothing")
            .bind(role.id.0).bind(space.0).bind(&role.name).bind(&role.color).bind(role.position).bind(role.can.names()).execute(self.write.db()).await?;
        if made.rows_affected() == 0 { Err(Code::Conflict.into()) } else { Ok(()) }
    }

    pub(super) async fn role_create(&mut self, space: Id, id: Id, text: &str, tint: String, can: Permissions) -> Done {
        let name = name(text)?;
        color(&tint)?;
        let (here, last) = self.enter(space).await?;
        here.need(Permission::RoleManage, None)?;
        // It goes in at 1, which has to be below them.
        if here.standing().rank() < 1 {
            return Err(Code::Forbidden.into());
        }
        here.has_all(&can, None)?;
        if let Some(there) = here.roles.iter().find(|role| role.id == id) {
            return if there.name == name { Ok((LogId::Space(space), last)) } else { Err(Code::Conflict.into()) };
        }
        if here.roles.len() >= MAX_ROLES {
            return Err(Code::TooLarge.into());
        }
        let role = Role { id, name: name.into(), color: tint, position: 1, can };
        self.store_role(space, &role).await?;
        self.note(space, "role.create", name, &role.can.names().join(", ")).await?;
        self.tell(space, Change::RoleChanged(role)).await?;
        let order = [id].into_iter().chain(here.roles.iter().map(|role| role.id).filter(|role| *role != space)).collect();
        let done = self.put_in_order(space, order).await?;
        self.still_fits(space).await?;
        Ok(done)
    }

    pub(super) async fn role_change(&mut self, space: Id, id: Id, text: Option<String>, tint: Option<String>, add: &Permissions, remove: &Permissions) -> Done {
        let (here, last) = self.enter(space).await?;
        here.need(Permission::RoleManage, None)?;
        let old = here.below(id)?;
        here.has_all(add, None)?;
        here.has_all(remove, None)?;
        let mut role = old.clone();
        if let Some(text) = &text {
            role.name = name(text)?.into();
        }
        if let Some(tint) = tint {
            color(&tint)?;
            role.color = tint;
        }
        role.can.0.extend(add.iter());
        role.can.0.retain(|permission| !remove.has(*permission));
        if role == *old {
            return Ok((LogId::Space(space), last));
        }
        sqlx::query("update roles set name = $2, color = $3, can = $4 where id = $1").bind(id.0).bind(&role.name).bind(&role.color).bind(role.can.names()).execute(self.write.db()).await?;
        let changed = role.can.iter().filter(|permission| !old.can.has(*permission)).map(|permission| format!("+{}", permission.name()))
            .chain(old.can.iter().filter(|permission| !role.can.has(*permission)).map(|permission| format!("-{}", permission.name())));
        let detail = changed.collect::<Vec<_>>().join(", ");
        self.note(space, "role.change", &role.name, &detail).await?;
        let done = self.tell(space, Change::RoleChanged(role)).await?;
        self.still_fits(space).await?;
        Ok(done)
    }

    pub(super) async fn role_order(&mut self, space: Id, order: Vec<Id>) -> Done {
        let (here, last) = self.enter(space).await?;
        here.need(Permission::RoleManage, None)?;
        let now: Vec<&Role> = here.roles.iter().filter(|role| role.id != space).collect();
        let ids: Vec<Id> = now.iter().map(|role| role.id).collect();
        if order == ids {
            return Ok((LogId::Space(space), last));
        }
        // Someone else may have added or deleted one meanwhile.
        let sorted = |ids: &[Id]| {
            let mut ids = ids.to_vec();
            ids.sort();
            ids
        };
        if sorted(&order) != sorted(&ids) {
            return Err(Code::Conflict.into());
        }
        // Their own highest role and what is above it stays where it is.
        let below = now.iter().filter(|role| role.position < here.standing().rank()).count();
        if order[below..] != ids[below..] {
            return Err(Code::Forbidden.into());
        }
        self.note(space, "role.order", "", "").await?;
        self.put_in_order(space, order).await
    }

    async fn put_in_order(&mut self, space: Id, roles: Vec<Id>) -> Done {
        let ids: Vec<Uuid> = roles.iter().map(|role| role.0).collect();
        sqlx::query("update roles set position = place from unnest($1::uuid[]) with ordinality as new (role, place) where id = role").bind(ids).execute(self.write.db()).await?;
        self.tell(space, Change::RoleOrdered { roles }).await
    }

    pub(super) async fn role_delete(&mut self, space: Id, id: Id) -> Done {
        let (here, last) = self.enter(space).await?;
        here.need(Permission::RoleManage, None)?;
        if id == space {
            return Err(Code::BadRequest.into());
        }
        if !here.roles.iter().any(|role| role.id == id) {
            return Ok((LogId::Space(space), last));
        }
        let name = here.below(id)?.name.clone();
        sqlx::query("delete from roles where id = $1").bind(id.0).execute(self.write.db()).await?;
        self.note(space, "role.delete", &name, "").await?;
        self.tell(space, Change::RoleDeleted { role: id }).await
    }

    pub(super) async fn member_role(&mut self, space: Id, account: Id, id: Id, has: bool) -> Done {
        let (here, last) = self.enter(space).await?;
        here.need(Permission::RoleManage, None)?;
        if id == space {
            return Err(Code::BadRequest.into());
        }
        let role = here.below(id)?;
        if has {
            here.has_all(&role.can, None)?;
        }
        let mut member = self.beneath(&here, account, true).await?.ok_or(Code::NotFound)?;
        if member.roles.contains(&id) == has {
            return Ok((LogId::Space(space), last));
        }
        if has {
            member.roles.push(id);
            member.roles.sort();
            sqlx::query("insert into member_roles (space, account, role) values ($1, $2, $3)").bind(space.0).bind(account.0).bind(id.0).execute(self.write.db()).await?;
        } else {
            member.roles.retain(|role| *role != id);
            sqlx::query("delete from member_roles where space = $1 and account = $2 and role = $3").bind(space.0).bind(account.0).bind(id.0).execute(self.write.db()).await?;
        }
        self.note(space, "member.role", &member.name, &format!("{}{}", if has { "+" } else { "-" }, role.name)).await?;
        self.member_changed(space, member).await
    }
}
