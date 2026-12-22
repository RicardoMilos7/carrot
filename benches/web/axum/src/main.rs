use axum::{
    Json, Router,
    extract::Path,
    http::StatusCode,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use validator::Validate;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(Serialize)]
struct Message {
    message: &'static str,
}

#[derive(Deserialize, Serialize, Validate)]
struct Item {
    #[validate(length(min = 1, max = 20))]
    sku: String,
    #[validate(range(min = 1, max = 100))]
    quantity: u32,
    #[validate(range(min = 1))]
    price_cents: u64,
}

#[derive(Deserialize, Validate)]
struct Order {
    #[validate(email)]
    email: String,
    #[validate(length(max = 200))]
    note: Option<String>,
    #[validate(length(min = 1, max = 50), nested)]
    items: Vec<Item>,
}

#[derive(Serialize)]
struct Receipt {
    user_id: u64,
    lines: usize,
    total_cents: u64,
}

fn total(order: &Order) -> u64 {
    order.items.iter().map(|i| u64::from(i.quantity) * i.price_cents).sum()
}

async fn order(Path(id): Path<u64>, Json(order): Json<Order>) -> Result<Json<Receipt>, (StatusCode, String)> {
    order.validate().map_err(|e| (StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
    Ok(Json(Receipt { user_id: id, lines: order.items.len(), total_cents: total(&order) }))
}

fn main() {
    let port = std::env::var("PORT").unwrap();
    let workers = std::env::var("WORKERS").unwrap().parse().unwrap();
    let app = Router::new()
        .route("/api/plaintext", get(async || "Hello, World!"))
        .route("/api/json", get(async || Json(Message { message: "Hello, World!" })))
        .route("/api/users/{id}/orders", post(order));
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(workers).enable_all().build().unwrap();
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}")).await.unwrap();
        axum::serve(listener, app).await.unwrap();
    });
}
