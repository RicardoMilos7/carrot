//! An intentionally small boundary for Axum's generic and asynchronous APIs.

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::StatusCode,
    routing::get,
};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};

unsafe extern "C" {
    fn carrot_axum_accept_lengths(author_bytes: usize, body_bytes: usize) -> u8;
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Post {
    author: String,
    body: String,
}

type Feed = Arc<Mutex<Vec<Post>>>;

async fn list(State(feed): State<Feed>) -> Result<Json<Vec<Post>>, StatusCode> {
    let posts = feed.lock().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(posts.clone()))
}

async fn insert(
    State(feed): State<Feed>,
    input: Result<Json<Post>, JsonRejection>,
) -> Result<(StatusCode, Json<Post>), StatusCode> {
    let Json(post) = input.map_err(|_| StatusCode::BAD_REQUEST)?;
    // SAFETY: the Carrot executable exports exactly this C-ABI function. It
    // receives two lengths by value; no pointers, borrow, or callback data.
    let accepted = unsafe { carrot_axum_accept_lengths(post.author.len(), post.body.len()) };
    if accepted == 0 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut posts = feed.lock().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if posts.len() >= 128 {
        return Err(StatusCode::CONFLICT);
    }
    posts.push(post.clone());
    Ok((StatusCode::CREATED, Json(post)))
}

/// Start a loopback social-feed service until terminated; zero means success.
pub fn run(port: u16) -> i32 {
    if port == 0 {
        return 1;
    }
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_io().build() else {
        return 2;
    };
    runtime.block_on(async move {
        let Ok(listener) = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await else {
            return 3;
        };
        let app = Router::new()
            .route("/health", get(|| async { "ok" }))
            .route("/posts", get(list).post(insert))
            .layer(DefaultBodyLimit::max(8 * 1024))
            .with_state(Feed::default());
        if axum::serve(listener, app).await.is_ok() { 0 } else { 4 }
    })
}
