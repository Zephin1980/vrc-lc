//! Favorites (VRChat's groups of friends, worlds and avatars) and your avatars.

use super::*;

/// Commands about favorites; the account loop hands them over.
pub(super) async fn handle(st: &mut State, cmd: Command, send: &impl Fn(Update)) {
    match cmd {
        Command::LoadFavorites => load_favorites(st, send).await,
        Command::AddFavorite { kind, thing_id } => {
            let groups = match st.api.favorite_groups().await {
                Ok(g) => g,
                Err(e) => return report(st, e, "Couldn't load your favorite groups", send).await,
            };
            let Some(group) = groups.iter().find(|g| g.kind == kind.api_name()) else {
                return send(Update::Problem("You have no favorite group for that yet.".into()));
            };
            match st.api.add_favorite(kind, &thing_id, &group.name).await {
                Ok(_) => {
                    send(Update::Done(format!("Added to {}.", if group.display_name.is_empty() { &group.name } else { &group.display_name })));
                    load_favorites(st, send).await;
                }
                // A full group comes back as an error from VRChat; show what it said.
                Err(e) => report(st, e, "Couldn't add the favorite", send).await,
            }
        }
        Command::RemoveFavorite { favorite_id } => match st.api.remove_favorite(&favorite_id).await {
            Ok(()) => {
                send(Update::Done("Removed from favorites.".into()));
                load_favorites(st, send).await;
            }
            Err(e) => report(st, e, "Couldn't remove the favorite", send).await,
        },
        Command::ImportFavorites { kind, ids } => {
            let groups = match st.api.favorite_groups().await {
                Ok(g) => g,
                Err(e) => return report(st, e, "Couldn't load your favorite groups", send).await,
            };
            let names: Vec<String> = groups.iter().filter(|g| g.kind == kind.api_name()).map(|g| g.name.clone()).collect();
            if names.is_empty() {
                return send(Update::Problem("You have no favorite group for that yet.".into()));
            }
            let (mut added, mut failed) = (0, 0);
            // Fill the groups in order; VRChat refuses a favorite once a group is full.
            let mut group = 0;
            for (i, id) in ids.iter().enumerate() {
                send(Update::Busy(format!("Adding {} of {}…", i + 1, ids.len())));
                loop {
                    match st.api.add_favorite(kind, id, &names[group]).await {
                        Ok(_) => {
                            added += 1;
                            break;
                        }
                        Err(ApiError::Unauthorized(_)) => return session_expired(st, send).await,
                        Err(_) if group + 1 < names.len() => group += 1,
                        Err(_) => {
                            failed += 1;
                            break;
                        }
                    }
                }
            }
            send(Update::Done(format!("Import finished: {added} added, {failed} not added (already a favorite, or your groups are full).")));
            load_favorites(st, send).await;
        }
        Command::LoadMyAvatars => match st.api.my_avatars().await {
            Ok(list) => send(Update::MyAvatars(list)),
            Err(e) => report(st, e, "Couldn't load your avatars", send).await,
        },
        Command::SelectAvatar { avatar_id } => match st.api.select_avatar(&avatar_id).await {
            Ok(()) => {
                send(Update::Done("Avatar changed.".into()));
                send(Update::AvatarWorn { avatar_id });
            }
            Err(e) => report(st, e, "Couldn't change your avatar", send).await,
        },
        Command::UpdateFavoriteGroup { kind, name, display_name, visibility } => {
            let Some(me) = st.me.as_ref().map(|m| m.id.clone()) else { return };
            match st.api.update_favorite_group(kind.api_name(), &name, &me, display_name.as_deref(), visibility.as_deref()).await {
                Ok(()) => {
                    send(Update::Done("Favorite group saved.".into()));
                    load_favorites(st, send).await;
                }
                Err(e) => report(st, e, "Couldn't change the favorite group", send).await,
            }
        }
        Command::SetFavoriteGroup { kind, thing_id, group } => {
            let existing = match st.api.favorites(kind).await {
                Ok(list) => list.into_iter().find(|f| f.favorite_id == thing_id),
                Err(e) => return report(st, e, "Couldn't load your favorites", send).await,
            };
            if existing.as_ref().is_some_and(|f| group.as_ref().is_some_and(|g| f.tags.contains(g))) {
                return;
            }
            if let Some(f) = existing {
                if let Err(e) = st.api.remove_favorite(&f.id).await {
                    return report(st, e, "Couldn't change the favorite", send).await;
                }
            }
            match group {
                Some(g) => match st.api.add_favorite(kind, &thing_id, &g).await {
                    Ok(_) => send(Update::Done("Favorite saved.".into())),
                    // A full group comes back as an error from VRChat; show what it said.
                    Err(e) => report(st, e, "Couldn't add the favorite", send).await,
                },
                None => send(Update::Done("Removed from favorites.".into())),
            }
            load_favorites(st, send).await;
        }
        _ => unreachable!("not a favorites command"),
    }
}

pub(super) async fn load_favorites(st: &mut State, send: &impl Fn(Update)) {
    let groups = st.api.favorite_groups().await;
    let friends = st.api.favorites(FavoriteKind::Friend).await;
    let worlds = st.api.favorite_worlds().await;
    let avatars = st.api.favorite_avatars().await;
    match (groups, friends, worlds, avatars) {
        (Ok(groups), Ok(friends), Ok(worlds), Ok(avatars)) => {
            let limits = st.api.favorite_limits().await.map(|l| l.max_favorites_per_group).unwrap_or_default();
            send(Update::Favorites(Box::new(FavoritesView { groups, friends, worlds, avatars, limits })));
        }
        (Err(e), ..) | (_, Err(e), ..) | (_, _, Err(e), _) | (.., Err(e)) => report(st, e, "Couldn't load favorites", send).await,
    }
}
