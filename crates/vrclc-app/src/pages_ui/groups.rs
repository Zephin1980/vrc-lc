//! Group tables: your groups (Groups page), and the open group's members and bans.

use super::*;

/// The Groups page: the groups you belong to (UI-DET-GROUP-01).
pub(super) fn my_groups(ui: &MainWindow) {
    let mut wanted = Vec::new();
    let rows = with_state(|st| {
        st.my_groups
            .iter()
            .map(|g| {
                let icon = picture(st, &g.icon_url, ICON_PX, &mut wanted);
                let code = format!("{}.{}", g.short_code, g.discriminator);
                Row {
                    keys: vec![n(0), t(&g.name), t(&code), n(g.member_count as i64), n(g.is_representing as i64), t(visible_to(&g.member_visibility))],
                    cells: vec![
                        pic(icon),
                        name(g.name.clone()),
                        dim(code),
                        text(crate::account_ui::thousands(g.member_count as u64)),
                        text(if g.is_representing { "Yes" } else { "" }),
                        text(visible_to(&g.member_visibility)),
                    ],
                    dim: false,
                    expand: None,
                    payload: Payload::Group { id: g.group_id.clone(), name: g.name.clone() },
                }
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    let cols = [col("Icon", 40.0, false), stretch("Name", 220.0, true), col("Code", 110.0, true), col("Members", 90.0, true), col("On profile", 90.0, true), col("Visible to", 100.0, true)];
    show_table(ui, "mygroups", &cols, rows, 1);
    finish(wanted);
}

/// Who can see you're a member, in words.
fn visible_to(v: &str) -> &'static str {
    match v {
        "friends" => "Friends",
        "hidden" => "No one",
        _ => "Everyone",
    }
}

/// The open group's Members tab and ban list, rebuilt with the details page.
pub(crate) fn group_tables(ui: &MainWindow) {
    let icons = ui.global::<Icons>();
    let mut wanted = Vec::new();
    let tables = with_state(|st| {
        let d = st.group.as_ref()?;
        let manage = crate::group_admin_ui::can_manage_members(st);
        let rows = |list: &[vrclc_core::api::GroupMember], button: Option<(Image, &str)>, wanted: &mut Vec<PictureRequest>| -> Vec<Row> {
            list.iter()
                .map(|m| {
                    let icon = picture(st, &m.picture_url, ICON_PX, wanted);
                    let since = chrono::DateTime::parse_from_rfc3339(&m.since).ok().map(|t| t.timestamp());
                    let mut keys = vec![n(0), t(&m.display_name), n(since.unwrap_or(i64::MIN))];
                    let mut cells = vec![pic(icon), name(m.display_name.clone()), text(crate::account_ui::short_date(&m.since).unwrap_or_default())];
                    if let Some((img, tip)) = &button {
                        keys.push(n(0));
                        cells.push(self::button(img.clone(), tip));
                    }
                    Row { keys, cells, dim: false, expand: None, payload: Payload::Person { id: m.user_id.clone(), name: m.display_name.clone() } }
                })
                .collect()
        };
        let members = rows(&d.members, manage.then(|| (icons.get_gear(), "Manage member…")), &mut wanted);
        let bans = rows(d.bans.as_deref().unwrap_or_default(), Some((icons.get_close(), "Unban")), &mut wanted);
        Some((members, bans, manage))
    })
    .flatten();
    let Some((members, bans, manage)) = tables else { return };
    // A different group starts both tables on their first page.
    let id = with_state(|st| st.group.as_ref().map(|g| g.group.id.clone())).flatten().unwrap_or_default();
    with_p(|p| {
        if p.group_tables_for != id {
            for t in ["group-members", "group-bans"] {
                if let Some(s) = p.tables.get_mut(t) {
                    s.page = 1;
                }
            }
            p.group_tables_for = id;
        }
    });
    let mut member_cols = vec![col("Avatar", 40.0, false), stretch("Name", 200.0, true), col("Joined", 120.0, true)];
    if manage {
        member_cols.push(col("", 36.0, false));
    }
    show_table(ui, "group-members", &member_cols, members, 2);
    show_table(ui, "group-bans", &[col("Avatar", 40.0, false), stretch("Name", 200.0, true), col("Banned", 120.0, true), col("", 36.0, false)], bans, 2);
    finish(wanted);
}

/// A click in the members or bans table: the button column acts, anything else opens the
/// person (with a way back to the group).
pub(super) fn group_cell(ui: &MainWindow, table: &str, c: i32, id: String, name: String) {
    let button = c == 3;
    match table {
        "group-members" if button => {
            let i = with_state(|st| st.group.as_ref()?.members.iter().position(|m| m.user_id == id)).flatten();
            if let Some(i) = i {
                ui.global::<crate::GroupAdmin>().invoke_member_manage(i as i32);
            }
        }
        "group-bans" if button => {
            if let Some(Some(group_id)) = with_state(|st| st.group.as_ref().map(|g| g.group.id.clone())) {
                send(Command::UnbanFromGroup { group_id, user_id: id });
            }
        }
        _ => open(ui, Nav::Person { id, name }, true),
    }
}
