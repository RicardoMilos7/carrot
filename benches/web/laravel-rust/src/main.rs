use laravel::Application;
use laravel::prelude::*;
use serde::Serialize;
use std::process::ExitCode;

// As the official application template does.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(Serialize)]
struct Message {
    message: &'static str,
}

#[laravel::input]
pub struct Item {
    #[validate(required, max_length(20))]
    sku: String,
    #[validate(required, between(1, 100))]
    quantity: u32,
    #[validate(required, min_value(1))]
    price_cents: u64,
}

#[laravel::input]
#[validate(anyone)]
pub struct Order {
    #[validate(required, email)]
    email: String,
    #[validate(max_length(200))]
    note: Option<String>,
    #[validate(required, max_items(50))]
    items: Vec<Item>,
}

#[derive(Serialize)]
pub struct Receipt {
    user_id: u64,
    lines: usize,
    total_cents: u64,
}

async fn order(Params(id): Params<u64>, Valid(order): Valid<Order>) -> Json<Receipt> {
    let total_cents = order.items.iter().map(|i| u64::from(i.quantity) * i.price_cents).sum();
    Json(Receipt { user_id: id, lines: order.items.len(), total_cents })
}

fn routes(route: &mut Router) {
    route.get("/plaintext", async || "Hello, World!");
    route.get("/json", async || Json(Message { message: "Hello, World!" }));
    route.post("/users/{id}/orders", order);
}

fn main() -> ExitCode {
    Application::configure()
        .with_routing(|routing, _| {
            routing.api(routes);
        })
        .run()
}
