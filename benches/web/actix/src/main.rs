use actix_web::{App, HttpResponse, HttpServer, Responder, get, post, web};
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

#[get("/api/plaintext")]
async fn plaintext() -> impl Responder {
    "Hello, World!"
}

#[get("/api/json")]
async fn json() -> impl Responder {
    web::Json(Message { message: "Hello, World!" })
}

#[post("/api/users/{id}/orders")]
async fn create_order(id: web::Path<u64>, order: web::Json<Order>) -> HttpResponse {
    if let Err(e) = order.validate() {
        return HttpResponse::UnprocessableEntity().body(e.to_string());
    }
    HttpResponse::Ok().json(Receipt { user_id: *id, lines: order.items.len(), total_cents: total(&order) })
}

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    let port: u16 = std::env::var("PORT").unwrap().parse().unwrap();
    let workers = std::env::var("WORKERS").unwrap().parse().unwrap();
    HttpServer::new(|| App::new().service(plaintext).service(json).service(create_order))
        .workers(workers)
        .bind(("127.0.0.1", port))?
        .run()
        .await
}
