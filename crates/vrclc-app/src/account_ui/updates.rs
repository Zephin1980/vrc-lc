//! Applying what the account task reports (`Update`) to the window and the UI state.

use super::*;

pub(super) fn apply(ui: &MainWindow, update: Update) {
    // Pages showing friends, favorites, notifications… follow along.
    let touches_pages = matches!(
        update,
        Update::Friends(_)
            | Update::FriendChange { .. }
            | Update::FriendLog(_)
            | Update::Favorites(_)
            | Update::Notifications(_)
            | Update::Notification(_)
            | Update::MyAvatars(_)
            | Update::SearchResults { .. }
            | Update::Me(_)
            | Update::Picture(_)
            | Update::WorldInfo(_)
            | Update::WorldSizes { .. }
    );
    if let Update::Notifications(list) = &update {
        crate::pages_ui::store_notifications(list);
    }
    if let Update::Notification(n) = &update {
        crate::pages_ui::store_notifications(std::slice::from_ref(n));
        crate::shell_ui::mark_new(ui, "notifications");
    }
    // Menu dots for pages with something new (item 11).
    match &update {
        Update::FriendChange { .. } => crate::shell_ui::mark_new(ui, "feed"),
        Update::FriendLog(list) if !list.is_empty() => crate::shell_ui::mark_new(ui, "social-log"),
        _ => {}
    }
    apply_update(ui, update);
    if touches_pages {
        crate::pages_ui::refresh_soon(ui);
    }
}

pub(super) fn apply_update(ui: &MainWindow, update: Update) {
    match update {
        Update::Busy(text) => {
            if ui.get_account_state() == 2 {
                toast(ui, &text);
            } else {
                ui.set_account_busy_text(text.into());
                ui.set_account_state(3);
            }
        }
        Update::SignedOut { message } => {
            ui.set_account_state(0);
            ui.set_account_message(message.unwrap_or_default().into());
            // Signing in happens on the Account page.
            ui.set_menu_settings_open(true);
            ui.set_page("account".into());
            ui.set_notices(ModelRc::default());
            with_state(|st| {
                st.me = None;
                st.notices.clear();
                st.profile = None;
                st.world = None;
                st.avatar = None;
            });
            ui.global::<Details>().set_kind(0);
        }
        Update::NeedsTwoFactor { mut methods, message } => {
            // Offer the usual methods first; recovery codes last.
            methods.sort_by_key(|m| matches!(m, TwoFactorMethod::RecoveryCode));
            let labels: Vec<SharedString> = methods.iter().map(|m| method_label(*m).into()).collect();
            with_state(|st| st.two_factor_methods = methods);
            ui.set_two_factor_options(ModelRc::new(VecModel::from(labels)));
            ui.set_account_state(1);
            ui.set_account_message(message.unwrap_or_default().into());
            ui.set_menu_settings_open(true);
            ui.set_page("account".into());
        }
        Update::SignedIn { user, storage } => {
            ui.set_account_state(2);
            ui.set_account_message(SharedString::new());
            ui.set_signed_in_name(user.display_name.clone().into());
            ui.set_sign_in_storage(storage.into());
            show_me(ui, &user);
            with_state(|st| st.me = Some(user));
            show_friends(ui);
            send(Command::LoadNotifications);
            send(Command::LoadFavorites);
            send(Command::LoadMyAvatars);
            send(Command::LoadMyGroups);
            send(Command::LoadSavedMessages);
        }
        Update::Me(user) => {
            show_me(ui, &user);
            // An open profile of yourself shows the new status straight away (UI-OWN-02).
            let own_open = with_state(|st| match st.profile.as_mut().filter(|p| p.user.id == user.id) {
                Some(p) => {
                    p.user.status = user.status.clone();
                    p.user.status_description = user.status_description.clone();
                    true
                }
                None => false,
            })
            .unwrap_or(false);
            with_state(|st| st.me = Some(user));
            show_friends(ui);
            if own_open {
                crate::details_ui::refresh(ui);
            }
        }
        Update::Done(text) => toast(ui, &text),
        Update::Friends(list) => {
            with_state(|st| {
                // Keep an open friend profile in step with the list.
                if let Some(p) = st.profile.as_mut().filter(|p| p.is_friend) {
                    if let Some(v) = list.iter().find(|v| v.friend.user.id == p.user.id) {
                        p.user.refresh_from(&v.friend.user);
                        p.presence = Some(v.friend.presence.clone());
                        p.world_name = v.world_name.clone();
                    }
                }
                st.friends = list;
            });
            show_friends(ui);
            crate::details_ui::refresh(ui);
        }
        Update::Picture(result) => show_picture(ui, result),
        Update::Health(h) => crate::shell_ui::set_health(h),
        Update::FriendChange { time, change } => push_feed(time, describe_change(&change)),
        Update::Notification(n) => {
            push_feed(Local::now().naive_local(), describe_notification(&n));
            send(Command::LoadNotifications);
        }
        Update::Notifications(list) => {
            with_state(|st| st.notices = list);
            show_notices(ui);
        }
        Update::SearchResults { query, users, worlds } => {
            if !is_current_search(&query) {
                return;
            }
            toast(ui, &format!("{} people and {} worlds match \"{query}\"", users.len(), worlds.len()));
            with_state(|st| {
                st.people = users;
                st.worlds = worlds;
            });
            ui.global::<crate::Pages>().set_search_scroll(0.0);
        }
        Update::WorldInfo(world) => {
            with_state(|st| {
                st.world_briefs.insert(world.id.clone(), (*world).clone());
                if st.world.as_ref().is_some_and(|w| w.id == world.id) {
                    st.world = Some(*world);
                }
            });
            crate::details_ui::refresh(ui);
        }
        Update::AvatarInfo(avatar) => {
            with_state(|st| {
                if st.avatar.as_ref().is_some_and(|a| a.id == avatar.id) {
                    st.avatar = Some(*avatar);
                }
            });
            crate::details_ui::refresh(ui);
        }
        Update::InstanceCreated { location } => join_location(ui, location),
        Update::Json { id, json } => {
            with_state(|st| st.json.insert(id, json));
            crate::details_ui::refresh(ui);
        }
        Update::PublicProfile { user_id, profile } => {
            with_state(|st| st.public_profiles.insert(user_id, *profile));
            crate::details_ui::refresh_soon(ui);
        }
        Update::Represented { user_id, group } => {
            with_state(|st| st.represented.insert(user_id, group));
            crate::details_ui::refresh(ui);
        }
        Update::UserTab { user_id, tab, items } => {
            with_state(|st| st.user_tabs.insert((user_id, crate::details_ui::tab_number(tab)), items));
            crate::details_ui::refresh(ui);
        }
        Update::WorldSizes { world_id, sizes } => {
            with_state(|st| st.world_sizes.insert(world_id, sizes));
            crate::details_ui::refresh(ui);
        }
        Update::WorldBrief(w) => {
            with_state(|st| st.world_briefs.insert(w.id.clone(), *w));
            crate::details_ui::refresh(ui);
            crate::pages_ui::refresh_soon(ui);
        }
        Update::GroupName { group_id, name } => {
            with_state(|st| st.group_names.insert(group_id, name));
            crate::details_ui::refresh(ui);
        }
        Update::GroupResults { query, groups } => {
            if !is_current_search(&query) {
                return;
            }
            with_state(|st| st.group_results = groups);
            ui.global::<crate::Pages>().set_search_scroll(0.0);
            crate::pages_ui::refresh_soon(ui);
        }
        Update::Moderations(list) => {
            with_state(|st| st.moderations = list);
            crate::pages_ui::refresh_soon(ui);
        }
        Update::UserBrief(u) => {
            with_state(|st| st.user_cache.insert(u.id.clone(), *u));
            crate::pages_ui::refresh_soon(ui);
        }
        Update::MutualCount { user_id, count } => {
            with_state(|st| st.mutual_counts.insert(user_id, count));
            crate::pages_ui::refresh_soon(ui);
        }
        Update::Progress { what, done, total } => crate::pages_ui::progress(ui, &what, done, total),
        Update::AvatarWorn { avatar_id } => crate::pages_ui::avatar_worn(ui, &avatar_id),
        Update::InstanceInfo(info) => {
            with_state(|st| st.instance_infos.insert(info.location.clone(), *info));
            crate::details_ui::refresh(ui);
        }
        Update::Favorites(favs) => {
            with_state(|st| st.favorites = *favs);
            show_friends(ui);
            crate::details_ui::refresh(ui);
        }
        Update::SavedMessages { invite, request } => {
            let options = |list: &[SavedMessage]| {
                let mut v: Vec<SharedString> = vec!["No message".into()];
                v.extend(list.iter().map(|m| SharedString::from(m.message.as_str())));
                ModelRc::new(VecModel::from(v))
            };
            let rows = |list: &[SavedMessage]| {
                let v: Vec<MessageRow> = list
                    .iter()
                    .map(|m| MessageRow {
                        slot: m.slot as i32,
                        text: m.message.clone().into(),
                        can_edit: m.can_be_updated || m.remaining_cooldown_minutes == 0,
                        note: if m.remaining_cooldown_minutes > 0 { format!("in {} min", m.remaining_cooldown_minutes).into() } else { SharedString::new() },
                    })
                    .collect();
                ModelRc::new(VecModel::from(v))
            };
            ui.set_invite_message_options(options(&invite));
            ui.set_request_message_options(options(&request));
            ui.set_invite_messages(rows(&invite));
            ui.set_request_messages(rows(&request));
            with_state(|st| {
                st.invite_messages = invite;
                st.request_messages = request;
            });
        }
        Update::MyGroups(list) => {
            let items: Vec<Item> = list
                .iter()
                .enumerate()
                .map(|(i, g)| {
                    let mut detail = format!("{}.{} · {} members", g.short_code, g.discriminator, thousands(g.member_count as u64));
                    if g.is_representing {
                        detail.push_str(" · on your profile");
                    }
                    Item {
                        row: RichRow { title: g.name.clone().into(), detail: detail.into(), round: true, initial: lists::initial(&g.name), ..Default::default() },
                        target: Target::Group(i),
                        picture_url: g.icon_url.clone(),
                    }
                })
                .collect();
            ui.set_groups_tab_title(format!("Groups ({})", list.len()).into());
            with_state(|st| st.my_groups = list);
            ui.set_my_groups(set_list("my-groups", items));
            crate::details_ui::refresh(ui);
        }
        Update::GroupDetail(detail) => {
            // Loads run side by side: a slower one for a group you've since left mustn't
            // replace the one now open.
            if !crate::details_ui::is_open_group(&detail.group.id) {
                return;
            }
            with_state(|st| {
                st.more_members = detail.members.len() >= 100;
                st.group = Some(*detail);
            });
            crate::details_ui::refresh(ui);
        }
        Update::GroupMembers { group_id, offset, members } => {
            with_state(|st| {
                if let Some(g) = st.group.as_mut().filter(|g| g.group.id == group_id && g.members.len() == offset) {
                    st.more_members = members.len() >= 100;
                    g.members.extend(members);
                }
            });
            crate::details_ui::refresh(ui);
        }
        Update::MemberRoles { group_id, user_id, role_ids } => crate::group_admin_ui::member_roles(ui, &group_id, &user_id, role_ids),
        Update::GroupBans { group_id, bans } => {
            with_state(|st| {
                if let Some(g) = st.group.as_mut().filter(|g| g.group.id == group_id) {
                    g.bans = bans;
                }
            });
            crate::details_ui::refresh(ui);
        }
        Update::MyAvatars(list) => {
            with_state(|st| st.my_avatars = list);
        }
        Update::UserProfile(user) => {
            with_state(|st| {
                if let Some(p) = st.profile.as_mut().filter(|p| p.user.id == user.id) {
                    p.is_friend |= user.is_friend;
                    let mut user = *user;
                    // The user record no longer has the bio; keep the one already shown until
                    // the profile page brings it.
                    if user.bio.is_empty() && user.bio_links.is_empty() {
                        user.bio = std::mem::take(&mut p.user.bio);
                        user.bio_links = std::mem::take(&mut p.user.bio_links);
                    }
                    p.user = user;
                }
            });
            crate::details_ui::refresh(ui);
        }
        // The Friend Log page reads the history database itself.
        Update::FriendLog(_) => {}
        Update::Problem(text) => {
            vrclc_core::applog::warn(&text);
            ui.set_account_message(text.clone().into());
            toast(ui, &text);
        }
    }
}

pub(super) fn show_me(ui: &MainWindow, me: &CurrentUser) {
    if let Some(status) = Status::from_api(&me.status) {
        ui.global::<MyStatus>().set_index(Status::ALL.iter().position(|s| *s == status).unwrap_or(1) as i32);
    }
    ui.global::<MyStatus>().set_text(me.status_description.clone().into());
}

pub(super) fn show_presets(ui: &MainWindow) {
    let labels: Vec<SharedString> = with_state(|st| {
        st.settings
            .lock()
            .unwrap()
            .status_presets
            .iter()
            .map(|p| {
                let label = Status::from_api(&p.status).map(Status::label).unwrap_or("Online");
                if p.description.is_empty() { label.into() } else { format!("{label} · {}", p.description).into() }
            })
            .collect()
    })
    .unwrap_or_default();
    ui.global::<MyStatus>().set_presets(ModelRc::new(VecModel::from(labels)));
}
