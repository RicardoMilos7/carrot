package main

import (
	"os"

	"github.com/go-playground/validator/v10"
	"github.com/gofiber/fiber/v3"
)

type Item struct {
	SKU        string `json:"sku" validate:"required,max=20"`
	Quantity   int64  `json:"quantity" validate:"min=1,max=100"`
	PriceCents int64  `json:"price_cents" validate:"min=1"`
}

type Order struct {
	Email string `json:"email" validate:"required,email"`
	Note  string `json:"note" validate:"max=200"`
	Items []Item `json:"items" validate:"min=1,max=50,dive"`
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

type structValidator struct{ validate *validator.Validate }

func (v *structValidator) Validate(out any) error { return v.validate.Struct(out) }

func main() {
	app := fiber.New(fiber.Config{StructValidator: &structValidator{validator.New()}})
	app.Get("/api/plaintext", func(c fiber.Ctx) error { return c.SendString("Hello, World!") })
	app.Get("/api/json", func(c fiber.Ctx) error { return c.JSON(Message{"Hello, World!"}) })
	app.Post("/api/users/:id/orders", func(c fiber.Ctx) error {
		id := fiber.Params[int64](c, "id")
		var order Order
		if err := c.Bind().JSON(&order); err != nil {
			return c.Status(422).JSON(fiber.Map{"error": err.Error()})
		}
		return c.JSON(Receipt{id, len(order.Items), total(&order)})
	})
	if err := app.Listen("127.0.0.1:"+os.Getenv("PORT"), fiber.ListenConfig{DisableStartupMessage: true}); err != nil {
		panic(err)
	}
}
