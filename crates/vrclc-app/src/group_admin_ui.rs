//! Running a group you have rights in (UI-DET-GROUP-ADMIN-01): fills the `GroupAdmin`
//! global from the open group and turns its callbacks into `Command::GroupAdmin`.

use std::cell::RefCell;

use chrono::{Duration, Local, NaiveDate, NaiveTime, TimeZone, Timelike};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use vrclc_core::account::{Command, GroupAction, GroupDetail};
use vrclc_core::api::{EVENT_CATEGORIES, GROUP_PERMISSIONS, GroupRole, has_permission};

use crate::account_ui::{UiState, send, toast, with_state};
use crate::{CheckRow, GroupAdmin, GroupEventRow, MainWindow, RichRow, RoleRow};

/// What the editors hold between refreshes.
#[derive(Default)]
struct Editing {
    /// The role being edited (empty for a new one) and its permission ticks.
    role_id: String,
    role_permissions: Vec<bool>,
    /// The member being managed: (group, user, name), and their role IDs once loaded.
    member: Option<(String, String, String)>,
    member_roles: Option<Vec<String>>,
}

thread_local! {
    static EDITING: RefCell<Editing> = RefCell::new(Editing::default());
}

fn with_e<R>(f: impl FnOnce(&mut Editing) -> R) -> R {
    EDITING.with(|e| f(&mut e.borrow_mut()))
}

/// Your permissions in the open group.
fn permissions(st: &UiState) -> Vec<String> {
    st.group.as_ref().map(|g| g.permissions.clone()).unwrap_or_default()
}

fn group_id() -> Option<String> {
    with_state(|st| st.group.as_ref().map(|g| g.group.id.clone())).flatten()
}

fn act(action: GroupAction) {
    if let Some(group_id) = group_id() {
        send(Command::GroupAdmin { group_id, action });
    }
}

/// Whether the Manage tab has anything for you.
pub fn can_manage(st: &UiState) -> bool {
    let p = permissions(st);
    ["group-data-manage", "group-announcement-manage", "group-calendar-manage", "group-roles-manage", "group-members-manage"].iter().any(|w| has_permission(&p, w))
}

/// Whether member rows get a "Manage" button.
pub fn can_manage_members(st: &UiState) -> bool {
    let p = permissions(st);
    has_permission(&p, "group-roles-assign") || has_permission(&p, "group-members-remove")
}

/// Fills the `GroupAdmin` global from the open group.
pub fn refresh(ui: &MainWindow) {
    let g = ui.global::<GroupAdmin>();
    let Some(Some((p, d))) = with_state(|st| st.group.as_ref().map(|d| (d.permissions.clone(), d.clone()))) else { return };
    let can = |w: &str| has_permission(&p, w);
    g.set_can_info(can("group-data-manage"));
    g.set_can_announce(can("group-announcement-manage"));
    g.set_can_events(can("group-calendar-manage"));
    g.set_can_roles(can("group-roles-manage"));
    g.set_can_assign(can("group-roles-assign"));
    g.set_can_kick(can("group-members-remove"));
    g.set_can_requests(d.requests.is_some());
    let info = &d.group;
    g.set_name(info.name.clone().into());
    g.set_description(info.description.clone().into());
    g.set_rules(info.rules.clone().into());
    let link = |i: usize| SharedString::from(info.links.get(i).cloned().unwrap_or_default());
    g.set_link1(link(0));
    g.set_link2(link(1));
    g.set_link3(link(2));
    g.set_languages(info.languages.join(" ").into());
    g.set_join_index(match info.join_state.as_str() {
        "request" => 1,
        "invite" => 2,
        "closed" => 3,
        _ => 0,
    });
    g.set_has_announcement(d.announcement.is_some());
    g.set_events(ModelRc::new(VecModel::from(d.events.iter().map(event_row).collect::<Vec<_>>())));
    g.set_roles(ModelRc::new(VecModel::from(d.roles.iter().map(role_row).collect::<Vec<_>>())));
    let requests: Vec<RichRow> = d
        .requests
        .iter()
        .flatten()
        .map(|m| RichRow { title: m.display_name.clone().into(), round: true, ..Default::default() })
        .collect();
    g.set_requests(ModelRc::new(VecModel::from(requests)));
    g.set_categories(ModelRc::new(VecModel::from(EVENT_CATEGORIES.iter().map(|(_, l)| SharedString::from(*l)).collect::<Vec<_>>())));
    if g.get_event_date().is_empty() {
        let start = Local::now() + Duration::hours(1);
        let start = start.with_minute(0).unwrap_or(start);
        let end = start + Duration::hours(2);
        g.set_event_date(start.format("%Y-%m-%d").to_string().into());
        g.set_event_start(start.format("%H:%M").to_string().into());
        g.set_event_end(end.format("%H:%M").to_string().into());
    }
    show_member(ui, &d);
}

fn event_row(e: &vrclc_core::api::GroupEvent) -> GroupEventRow {
    let local = |t: &str| chrono::DateTime::parse_from_rfc3339(t).ok().map(|t| t.with_timezone(&Local));
    let when = match (local(&e.starts_at), local(&e.ends_at)) {
        (Some(s), Some(en)) if s.date_naive() == en.date_naive() => format!("{} – {}", s.format("%a %b %-d, %-I:%M %p"), en.format("%-I:%M %p")),
        (Some(s), Some(en)) => format!("{} – {}", s.format("%a %b %-d, %-I:%M %p"), en.format("%a %b %-d, %-I:%M %p")),
        (Some(s), None) => s.format("%a %b %-d, %-I:%M %p").to_string(),
        _ => String::new(),
    };
    let mut detail = Vec::new();
    if let Some((_, label)) = EVENT_CATEGORIES.iter().find(|(k, _)| *k == e.category) {
        detail.push(label.to_string());
    }
    detail.push(if e.access_type == "group" { "Group members".into() } else { "Everyone".into() });
    if e.interested_user_count > 0 {
        detail.push(format!("{} interested", e.interested_user_count));
    }
    if e.is_draft {
        detail.push("Draft".into());
    }
    GroupEventRow { title: e.title.clone().into(), when: when.into(), detail: detail.join(" · ").into(), description: e.description.clone().into() }
}

/// VRChat's own roles can't be deleted: the owner's and the one everyone gets.
fn role_locked(r: &GroupRole) -> bool {
    r.is_management_role || r.default_role
}

fn role_row(r: &GroupRole) -> RoleRow {
    let mut detail = Vec::new();
    if r.permissions.iter().any(|p| p == "*") {
        detail.push("every permission".to_string());
    } else if !r.permissions.is_empty() {
        detail.push(format!("{} permission{}", r.permissions.len(), if r.permissions.len() == 1 { "" } else { "s" }));
    }
    if r.is_self_assignable {
        detail.push("self-assignable".into());
    }
    if r.is_added_on_join {
        detail.push("given on join".into());
    }
    if r.default_role {
        detail.push("everyone".into());
    }
    RoleRow { name: r.name.clone().into(), detail: detail.join(" · ").into(), locked: role_locked(r) }
}

fn show_role_permissions(ui: &MainWindow, editable: bool) {
    let ticks = with_e(|e| e.role_permissions.clone());
    let rows: Vec<CheckRow> = GROUP_PERMISSIONS
        .iter()
        .zip(ticks)
        .map(|((_, label), on)| CheckRow { label: (*label).into(), on, enabled: editable })
        .collect();
    ui.global::<GroupAdmin>().set_role_permissions(ModelRc::new(VecModel::from(rows)));
}

fn show_member(ui: &MainWindow, d: &GroupDetail) {
    let g = ui.global::<GroupAdmin>();
    let (member, roles) = with_e(|e| (e.member.clone(), e.member_roles.clone()));
    let Some((group, _, name)) = member.filter(|(gid, _, _)| *gid == d.group.id) else {
        g.set_member_open(false);
        return;
    };
    let _ = group;
    g.set_member_name(name.to_uppercase().into());
    g.set_member_loading(roles.is_none());
    let have = roles.unwrap_or_default();
    let rows: Vec<CheckRow> = d
        .roles
        .iter()
        .map(|r| CheckRow { label: r.name.clone().into(), on: have.contains(&r.id) || r.default_role, enabled: !r.default_role && !r.is_management_role })
        .collect();
    g.set_member_roles(ModelRc::new(VecModel::from(rows)));
}

/// One member's roles arrived.
pub fn member_roles(ui: &MainWindow, group_id: &str, user_id: &str, role_ids: Vec<String>) {
    let ours = with_e(|e| {
        let ours = e.member.as_ref().is_some_and(|(g, u, _)| g == group_id && u == user_id);
        if ours {
            e.member_roles = Some(role_ids);
        }
        ours
    });
    if ours && let Some(Some(d)) = with_state(|st| st.group.clone()) {
        show_member(ui, &d);
    }
}

/// "2026-12-12" and "20:00" in your time zone, as the ISO time VRChat wants.
fn event_time(date: &str, time: &str) -> Option<chrono::DateTime<Local>> {
    let d = NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d").ok()?;
    let t = NaiveTime::parse_from_str(time.trim(), "%H:%M").ok()?;
    Local.from_local_datetime(&d.and_time(t)).earliest()
}

/// The create-event body, or what's wrong with the form.
pub fn event_body(title: &str, description: &str, date: &str, start: &str, end: &str, category: usize, public: bool, notify: bool) -> Result<serde_json::Value, &'static str> {
    let starts = event_time(date, start).ok_or("Use a date like 2026-12-31 and times like 20:00.")?;
    let mut ends = event_time(date, end).ok_or("Use a date like 2026-12-31 and times like 20:00.")?;
    if ends <= starts {
        ends += Duration::days(1);
    }
    if title.chars().count() > 64 {
        return Err("Event titles can be up to 64 characters.");
    }
    let utc = |t: chrono::DateTime<Local>| t.with_timezone(&chrono::Utc).format("%Y-%m-%dT%H:%M:%S.000Z").to_string();
    Ok(serde_json::json!({
        "title": title.trim(),
        "description": description.trim(),
        "startsAt": utc(starts),
        "endsAt": utc(ends),
        "category": EVENT_CATEGORIES.get(category).map(|(k, _)| *k).unwrap_or("other"),
        "accessType": if public { "public" } else { "group" },
        "sendCreationNotification": notify,
        "isDraft": false,
    }))
}

/// Asks the desktop for a picture file. Runs off the UI thread.
fn pick_picture_file(banner: bool) -> Option<std::path::PathBuf> {
    let title = if banner { "Choose a group banner" } else { "Choose a group icon" };
    let home = std::env::var("HOME").unwrap_or_default();
    let tries: [(&str, Vec<String>); 2] = [
        ("kdialog", vec!["--title".into(), title.into(), "--getopenfilename".into(), home.clone(), "Pictures (*.png *.jpg *.jpeg *.webp)".into()]),
        ("zenity", vec!["--file-selection".into(), format!("--title={title}"), "--file-filter=Pictures | *.png *.jpg *.jpeg *.webp".into()]),
    ];
    for (program, args) in tries {
        match std::process::Command::new(program).args(&args).output() {
            Ok(out) if out.status.success() => {
                let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
                return (!path.is_empty()).then(|| path.into());
            }
            // Cancelled: don't fall through to the other dialog.
            Ok(_) => return None,
            Err(_) => continue,
        }
    }
    None
}

pub fn connect(ui: &MainWindow) {
    let g = ui.global::<GroupAdmin>();
    let weak = ui.as_weak();
    g.on_save_info(move |name, description, rules, l1, l2, l3, languages, join| {
        let Some(ui) = weak.upgrade() else { return };
        if description.chars().count() > 250 {
            toast(&ui, "The description can be up to 250 characters.");
            return;
        }
        let links: Vec<String> = [l1, l2, l3].iter().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        let codes: Vec<String> = languages.split([' ', ',']).map(|c| c.trim().to_lowercase()).filter(|c| c.len() == 3 && c.chars().all(|ch| ch.is_ascii_lowercase())).take(3).collect();
        let join = ["open", "request", "invite", "closed"][join.clamp(0, 3) as usize];
        let changes = serde_json::json!({
            "name": name.trim(),
            "description": description.as_str(),
            "rules": rules.as_str(),
            "links": links,
            "languages": codes,
            "joinState": join,
        });
        act(GroupAction::UpdateInfo(changes));
    });
    let weak = ui.as_weak();
    g.on_pick_picture(move |banner| {
        let weak = weak.clone();
        std::thread::spawn(move || {
            let path = pick_picture_file(banner);
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = weak.upgrade() else { return };
                match path {
                    Some(path) => {
                        toast(&ui, "Uploading…");
                        act(GroupAction::SetPicture { banner, path });
                    }
                    None if which("kdialog").is_none() && which("zenity").is_none() => toast(&ui, "VRC-LC needs kdialog or zenity to pick a file."),
                    None => {}
                }
            });
        });
    });
    g.on_announce(|title, text, notify| act(GroupAction::Announce { title: title.trim().into(), text: text.trim().into(), notify }));
    let weak = ui.as_weak();
    g.on_remove_announcement(move || {
        let Some(ui) = weak.upgrade() else { return };
        crate::details_ui::ask(&ui, "Remove the announcement?", "Members will no longer see it.", "Remove", |_| act(GroupAction::RemoveAnnouncement));
    });
    g.on_post(|title, text, public, notify| {
        act(GroupAction::Post { title: title.trim().into(), text: text.trim().into(), visibility: if public { "public" } else { "group" }.into(), notify })
    });
    let weak = ui.as_weak();
    g.on_delete_post(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let Some(Some((id, title))) = with_state(|st| st.group.as_ref().and_then(|g| g.posts.get(i.max(0) as usize)).map(|p| (p.id.clone(), p.title.clone()))) else { return };
        if id.is_empty() {
            toast(&ui, "VRChat didn't say which post this is, so VRC-LC can't delete it.");
            return;
        }
        crate::details_ui::ask(&ui, "Delete this post?", &format!("\"{title}\" will be removed for everyone."), "Delete", move |_| act(GroupAction::DeletePost { post_id: id }));
    });
    let weak = ui.as_weak();
    g.on_create_event(move |title, description, date, start, end, category, public, notify| {
        let Some(ui) = weak.upgrade() else { return };
        match event_body(&title, &description, &date, &start, &end, category.max(0) as usize, public, notify) {
            Ok(body) => act(GroupAction::CreateEvent(body)),
            Err(why) => toast(&ui, why),
        }
    });
    let weak = ui.as_weak();
    g.on_delete_event(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let Some(Some((id, title))) = with_state(|st| st.group.as_ref().and_then(|g| g.events.get(i.max(0) as usize)).map(|e| (e.id.clone(), e.title.clone()))) else { return };
        crate::details_ui::ask(&ui, "Delete this event?", &format!("\"{title}\" will be taken off the group's calendar."), "Delete", move |_| act(GroupAction::DeleteEvent { event_id: id }));
    });
    let weak = ui.as_weak();
    g.on_edit_role(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let role = if i < 0 { None } else { with_state(|st| st.group.as_ref().and_then(|g| g.roles.get(i as usize).cloned())).flatten() };
        let r = role.clone().unwrap_or_default();
        let all = r.permissions.iter().any(|p| p == "*");
        with_e(|e| {
            e.role_id = r.id.clone();
            e.role_permissions = GROUP_PERMISSIONS.iter().map(|(k, _)| all || r.permissions.iter().any(|p| p == k)).collect();
        });
        let g = ui.global::<GroupAdmin>();
        g.set_role_index(if role.is_some() { i } else { -1 });
        g.set_role_name(r.name.clone().into());
        g.set_role_description(r.description.clone().into());
        g.set_role_self(r.is_self_assignable);
        g.set_role_on_join(r.is_added_on_join);
        g.set_role_two_factor(r.requires_two_factor);
        // The owner's role has every permission and stays that way.
        show_role_permissions(&ui, !all);
        g.set_role_open(true);
    });
    g.on_role_permission(|i, on| {
        with_e(|e| {
            if let Some(t) = e.role_permissions.get_mut(i.max(0) as usize) {
                *t = on;
            }
        })
    });
    let weak = ui.as_weak();
    g.on_save_role(move |name, description, self_assign, on_join, two_factor| {
        let Some(ui) = weak.upgrade() else { return };
        let (role_id, ticks) = with_e(|e| (e.role_id.clone(), e.role_permissions.clone()));
        let mut role = serde_json::json!({
            "name": name.trim(),
            "description": description.trim(),
            "isSelfAssignable": self_assign,
            "isAddedOnJoin": on_join,
            "requiresTwoFactor": two_factor,
        });
        // Leave the owner's "*" alone: sending the list would narrow it.
        let all = with_state(|st| st.group.as_ref().and_then(|g| g.roles.iter().find(|r| r.id == role_id).map(|r| r.permissions.iter().any(|p| p == "*")))).flatten().unwrap_or(false);
        if !all {
            let perms: Vec<&str> = GROUP_PERMISSIONS.iter().zip(ticks).filter(|(_, on)| *on).map(|((k, _), _)| *k).collect();
            role["permissions"] = perms.into();
        }
        ui.global::<GroupAdmin>().set_role_open(false);
        act(GroupAction::SaveRole { role_id, role });
    });
    let weak = ui.as_weak();
    g.on_delete_role(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let Some(Some((id, name))) = with_state(|st| st.group.as_ref().and_then(|g| g.roles.get(i.max(0) as usize)).map(|r| (r.id.clone(), r.name.clone()))) else { return };
        crate::details_ui::ask(&ui, "Delete this role?", &format!("\"{name}\" will be taken from everyone who has it."), "Delete", move |_| act(GroupAction::DeleteRole { role_id: id }));
    });
    let weak = ui.as_weak();
    g.on_member_manage(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let Some(Some((group_id, user_id, name))) = with_state(|st| {
            let g = st.group.as_ref()?;
            let m = g.members.get(i.max(0) as usize)?;
            Some((g.group.id.clone(), m.user_id.clone(), m.display_name.clone()))
        }) else {
            return;
        };
        with_e(|e| {
            e.member = Some((group_id.clone(), user_id.clone(), name));
            e.member_roles = None;
        });
        send(Command::LoadMemberRoles { group_id, user_id });
        if let Some(Some(d)) = with_state(|st| st.group.clone()) {
            show_member(&ui, &d);
        }
        ui.global::<GroupAdmin>().set_member_open(true);
    });
    g.on_member_role(|i, on| {
        let Some((group_id, user_id, _)) = with_e(|e| e.member.clone()) else { return };
        let Some(Some(role_id)) = with_state(|st| st.group.as_ref().and_then(|g| g.roles.get(i.max(0) as usize)).map(|r| r.id.clone())) else { return };
        with_e(|e| {
            if let Some(have) = e.member_roles.as_mut() {
                have.retain(|r| *r != role_id);
                if on {
                    have.push(role_id.clone());
                }
            }
        });
        send(Command::GroupAdmin { group_id, action: GroupAction::SetMemberRole { user_id, role_id, on } });
    });
    let weak = ui.as_weak();
    g.on_kick_member(move || {
        let Some(ui) = weak.upgrade() else { return };
        let Some((_, user_id, name)) = with_e(|e| e.member.clone()) else { return };
        crate::details_ui::ask(&ui, "Remove from the group?", &format!("{name} will be removed from the group. They can join again unless you ban them."), "Remove", move |ui| {
            with_e(|e| e.member = None);
            ui.global::<GroupAdmin>().set_member_open(false);
            act(GroupAction::Kick { user_id });
        });
    });
    g.on_answer_request(|i, accept, block| {
        let Some(Some(user_id)) = with_state(|st| st.group.as_ref().and_then(|g| g.requests.as_ref()?.get(i.max(0) as usize).map(|m| m.user_id.clone()))) else { return };
        act(GroupAction::AnswerJoinRequest { user_id, accept, block });
    });
}

fn which(program: &str) -> Option<std::path::PathBuf> {
    std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(program)).find(|p| p.is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_form_becomes_a_utc_body() {
        let body = event_body("Meetup", "Come hang out", "2026-12-12", "20:00", "22:00", 0, false, true).unwrap();
        assert_eq!(body["category"], "hangout");
        assert_eq!(body["accessType"], "group");
        assert_eq!(body["sendCreationNotification"], true);
        let starts = chrono::DateTime::parse_from_rfc3339(body["startsAt"].as_str().unwrap()).unwrap();
        let ends = chrono::DateTime::parse_from_rfc3339(body["endsAt"].as_str().unwrap()).unwrap();
        assert_eq!((ends - starts).num_hours(), 2);
    }

    #[test]
    fn an_earlier_end_means_the_next_day() {
        let body = event_body("Late", "x", "2026-12-12", "23:00", "01:00", 1, true, false).unwrap();
        let starts = chrono::DateTime::parse_from_rfc3339(body["startsAt"].as_str().unwrap()).unwrap();
        let ends = chrono::DateTime::parse_from_rfc3339(body["endsAt"].as_str().unwrap()).unwrap();
        assert_eq!((ends - starts).num_hours(), 2);
        assert_eq!(body["accessType"], "public");
    }

    #[test]
    fn bad_dates_are_explained() {
        assert!(event_body("x", "y", "12/12/2026", "20:00", "22:00", 0, false, false).is_err());
        assert!(event_body("x", "y", "2026-12-12", "8pm", "22:00", 0, false, false).is_err());
    }
}
