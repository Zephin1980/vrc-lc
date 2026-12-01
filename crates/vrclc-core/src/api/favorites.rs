//! Favorites (friends, worlds, avatars in VRChat's favorite groups) and avatars.
//! Endpoints follow the community API documentation.

use percent_encoding::utf8_percent_encode;
use reqwest::Method;
use serde::{Deserialize, Serialize};

use super::{ApiClient, ApiResult, URI_COMPONENT, decode};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FavoriteKind {
    Friend,
    World,
    Avatar,
}

impl FavoriteKind {
    pub fn api_name(self) -> &'static str {
        match self {
            FavoriteKind::Friend => "friend",
            FavoriteKind::World => "world",
            FavoriteKind::Avatar => "avatar",
        }
    }
}

/// One favorited thing.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Favorite {
    /// The favorite's own ID (`fvrt_…`), used to remove it.
    pub id: String,
    /// What's favorited: `usr_…`, `wrld_…` or `avtr_…`.
    pub favorite_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    /// The favorite group(s) it's in, by group `name` (e.g. `worlds1`).
    pub tags: Vec<String>,
}

/// One of the user's favorite groups ("Favorites 1", "Worlds 2", …).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FavoriteGroup {
    pub id: String,
    /// The tag favorites carry, e.g. `group_0` or `worlds1`.
    pub name: String,
    pub display_name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub visibility: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Avatar {
    pub id: String,
    pub name: String,
    pub author_id: String,
    pub author_name: String,
    pub description: String,
    pub image_url: String,
    pub thumbnail_image_url: String,
    /// `public` or `private`.
    pub release_status: String,
    #[serde(rename = "created_at")]
    pub created_at: String,
    #[serde(rename = "updated_at")]
    pub updated_at: String,
    pub version: u32,
    pub tags: Vec<String>,
    pub unity_packages: Vec<super::UnityPackage>,
}

/// A world or avatar as the "favorites" listings return it, with the favorite's group.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FavoritedThing {
    pub id: String,
    pub name: String,
    pub author_name: String,
    pub favorite_id: String,
    pub favorite_group: String,
    pub occupants: u32,
    pub capacity: u32,
    pub thumbnail_image_url: String,
    pub image_url: String,
    pub release_status: String,
}

const PAGE: usize = 100;

impl ApiClient {
    async fn pages<T: serde::de::DeserializeOwned>(&self, path: &str, extra: &[(&str, String)]) -> ApiResult<Vec<T>> {
        let mut all = Vec::new();
        loop {
            let mut q: Vec<(&str, String)> = extra.to_vec();
            q.push(("n", PAGE.to_string()));
            q.push(("offset", all.len().to_string()));
            let page: Vec<T> = decode(self.send(|| self.request(Method::GET, path).query(&q)).await?).await?;
            let done = page.len() < PAGE;
            all.extend(page);
            if done || all.len() >= 2000 {
                return Ok(all);
            }
        }
    }

    /// Every favorite of one kind.
    pub async fn favorites(&self, kind: FavoriteKind) -> ApiResult<Vec<Favorite>> {
        self.pages("favorites", &[("type", kind.api_name().to_string())]).await
    }

    pub async fn favorite_groups(&self) -> ApiResult<Vec<FavoriteGroup>> {
        self.pages("favorite/groups", &[]).await
    }

    /// Favorited worlds with their names.
    pub async fn favorite_worlds(&self) -> ApiResult<Vec<FavoritedThing>> {
        self.pages("worlds/favorites", &[]).await
    }

    /// Favorited avatars with their names.
    pub async fn favorite_avatars(&self) -> ApiResult<Vec<FavoritedThing>> {
        self.pages("avatars/favorites", &[]).await
    }

    /// Adds `thing_id` to the favorite group named `group` (e.g. `worlds1`).
    pub async fn add_favorite(&self, kind: FavoriteKind, thing_id: &str, group: &str) -> ApiResult<Favorite> {
        let body = serde_json::json!({ "type": kind.api_name(), "favoriteId": thing_id, "tags": [group] });
        decode(self.send(|| self.request(Method::POST, "favorites").json(&body)).await?).await
    }

    /// Removes a favorite by its own ID (`fvrt_…`).
    pub async fn remove_favorite(&self, favorite_id: &str) -> ApiResult<()> {
        let path = format!("favorites/{}", utf8_percent_encode(favorite_id, URI_COMPONENT));
        self.send(|| self.request(Method::DELETE, &path)).await?;
        Ok(())
    }

    /// Your own uploaded avatars, public and private.
    pub async fn my_avatars(&self) -> ApiResult<Vec<Avatar>> {
        self.pages("avatars", &[("user", "me".into()), ("releaseStatus", "all".into())]).await
    }

    /// One avatar's details. Others' private avatars can't be looked up.
    pub async fn avatar(&self, avatar_id: &str) -> ApiResult<Avatar> {
        let path = format!("avatars/{}", utf8_percent_encode(avatar_id, URI_COMPONENT));
        decode(self.send(|| self.request(Method::GET, &path)).await?).await
    }

    /// Switches your avatar.
    pub async fn select_avatar(&self, avatar_id: &str) -> ApiResult<()> {
        let path = format!("avatars/{}/select", utf8_percent_encode(avatar_id, URI_COMPONENT));
        self.send(|| self.request(Method::PUT, &path)).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ApiConfig;
    use serde_json::json;
    use std::time::Duration;
    use wiremock::matchers::{body_json, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn favorites_and_avatars() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/1/favorites"))
            .and(query_param("type", "friend"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "id": "fvrt_1", "favoriteId": "usr_a", "type": "friend", "tags": ["group_0"] }])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/1/worlds/favorites"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "id": "wrld_c", "name": "Cozy Cabin", "favoriteId": "fvrt_2", "favoriteGroup": "worlds1" }])))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/1/favorites"))
            .and(body_json(json!({ "type": "avatar", "favoriteId": "avtr_x", "tags": ["avatars1"] })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "fvrt_3", "favoriteId": "avtr_x", "type": "avatar", "tags": ["avatars1"] })))
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/api/1/favorites/fvrt_2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "success": { "message": "ok" } })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/1/avatars"))
            .and(query_param("user", "me"))
            .and(query_param("releaseStatus", "all"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "id": "avtr_mine", "name": "Retro Me", "releaseStatus": "private" }])))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/api/1/avatars/avtr_mine/select"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "usr_me" })))
            .expect(1)
            .mount(&server)
            .await;

        let api = ApiClient::new(ApiConfig { base_url: format!("{}/api/1", server.uri()), min_interval: Duration::ZERO, ..ApiConfig::default() }).unwrap();
        assert_eq!(api.favorites(FavoriteKind::Friend).await.unwrap()[0].favorite_id, "usr_a");
        let worlds = api.favorite_worlds().await.unwrap();
        assert_eq!((worlds[0].name.as_str(), worlds[0].favorite_group.as_str()), ("Cozy Cabin", "worlds1"));
        assert_eq!(api.add_favorite(FavoriteKind::Avatar, "avtr_x", "avatars1").await.unwrap().id, "fvrt_3");
        api.remove_favorite("fvrt_2").await.unwrap();
        let mine = api.my_avatars().await.unwrap();
        assert_eq!(mine[0].name, "Retro Me");
        api.select_avatar("avtr_mine").await.unwrap();
    }
}
