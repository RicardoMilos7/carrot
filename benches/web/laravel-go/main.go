package main

import (
	laravel "go.laravel.com"
	"go.laravel.com/config"
	"go.laravel.com/routing"
	"go.laravel.com/validation"
	"go.laravel.com/validation/rule"
	"go.laravel.com/web"
)

type Item struct {
	SKU        string `json:"sku"`
	Quantity   int64  `json:"quantity"`
	PriceCents int64  `json:"price_cents"`
}

type Order struct {
	Email string `json:"email"`
	Note  string `json:"note"`
	Items []Item `json:"items"`
}

type Message struct {
	Message string `json:"message"`
}

type Receipt struct {
	UserID     int64 `json:"user_id"`
	Lines      int   `json:"lines"`
	TotalCents int64 `json:"total_cents"`
}

func total(o *Order) (sum int64) {
	for i := range o.Items {
		sum += o.Items[i].Quantity * o.Items[i].PriceCents
	}
	return
}

func (i *Item) Rules() validation.Rules {
	return validation.For(i,
		rule.Field(&i.SKU, rule.Required, rule.Max(20)),
		rule.Field(&i.Quantity, rule.Required, rule.Between(1, 100)),
		rule.Field(&i.PriceCents, rule.Required, rule.Min(1)),
	)
}

func (o *Order) Rules() validation.Rules {
	return validation.For(o,
		rule.Field(&o.Email, rule.Required, rule.Email),
		rule.Field(&o.Note, rule.Max(200)),
		rule.Field(&o.Items, rule.Required, rule.Max(50)),
	)
}

func order(r *web.Request) *web.Response {
	id, err := r.PathInt("id")
	if err != nil {
		return web.Fail(err)
	}
	order, err := r.Validate[Order]()
	if err != nil {
		return web.Fail(err)
	}
	return web.JSON(Receipt{id, len(order.Items), total(&order)})
}

func api(route *routing.Router, _ *config.Config) {
	route.Get("/plaintext", func(*web.Request) *web.Response { return web.Text("Hello, World!") })
	route.Get("/json", func(*web.Request) *web.Response { return web.JSON(Message{"Hello, World!"}) })
	route.Post("/users/{id}/orders", order)
}

func main() {
	laravel.Run(laravel.Options{Routes: laravel.Routes{API: api}})
}
